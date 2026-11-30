//! The model providers (Ollama, Claude, and Spark when it is not configured) and the chat
//! messages they take.

use crate::{AiSettings, ProviderKind, SparkRole, spark};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    /// PNG images attached to this message, base64. Only sent to models that can see.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

impl ChatMessage {
    pub fn user(text: impl Into<String>) -> Self {
        ChatMessage {
            role: "user".into(),
            content: text.into(),
            images: vec![],
        }
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        ChatMessage {
            role: "assistant".into(),
            content: text.into(),
            images: vec![],
        }
    }
    /// Attach a PNG.
    pub fn with_png(mut self, png: &[u8]) -> Self {
        use base64::Engine as _;
        self.images
            .push(base64::engine::general_purpose::STANDARD.encode(png));
        self
    }
}

/// The local model server must be on this machine: a settings file shared between students
/// must not be able to send prompts somewhere else.
pub fn check_local_url(url: &str) -> Result<()> {
    // Ollama on this machine speaks plain http; the HTTP client here is not set up for TLS to a
    // local server, so https is refused with a clear message instead of failing inside the client.
    let rest = url.strip_prefix("http://").ok_or_else(|| {
        if url.starts_with("https://") {
            anyhow!("the Ollama address `{url}` must start with http:// (a local Ollama server does not use https)")
        } else {
            anyhow!("the Ollama address `{url}` must start with http://")
        }
    })?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        bail!("the Ollama address `{url}` must not contain a user name");
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    match host.to_ascii_lowercase().as_str() {
        "localhost" | "127.0.0.1" | "::1" => Ok(()),
        _ => bail!(
            "the Ollama address `{url}` is not on this computer. The local assistant only talks to localhost, 127.0.0.1 or [::1], so nothing leaves the machine; use the Claude option to work in the cloud."
        ),
    }
}

/// TLS settings for every https call (Claude, Spark): the HTTP client is built with native-tls
/// only, so the provider is named and the operating system's certificate store is trusted.
pub(crate) fn https_tls() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}

pub trait Provider {
    /// One JSON reply. `schema` is the reply's JSON schema (used where the API can enforce
    /// it). Images on messages are sent as given; callers only attach them for models that
    /// can see.
    fn chat(
        &self,
        system: &str,
        history: &[ChatMessage],
        schema: &serde_json::Value,
    ) -> Result<String>;
    fn name(&self) -> String;
}

pub struct Ollama {
    pub url: String,
    pub model: String,
}

impl Provider for Ollama {
    fn name(&self) -> String {
        format!("{} (local)", self.model)
    }
    fn chat(
        &self,
        system: &str,
        history: &[ChatMessage],
        _schema: &serde_json::Value,
    ) -> Result<String> {
        check_local_url(&self.url)?;
        let mut messages = vec![serde_json::json!({"role": "system", "content": system})];
        messages.extend(history.iter().map(|m| {
            let mut j = serde_json::json!({"role": m.role, "content": m.content});
            if !m.images.is_empty() {
                j["images"] = serde_json::json!(m.images);
            }
            j
        }));
        let body = serde_json::json!({
            "model": self.model,
            "messages": messages,
            "stream": false,
            "format": "json",
            // Thinking models would spend the reply on reasoning and leave `content` empty.
            "think": false,
            "options": {"temperature": 0.2, "num_ctx": 16384}
        });
        let url = format!("{}/api/chat", self.url.trim_end_matches('/'));
        #[cfg(feature = "film")]
        crate::offline::refuse().with_context(|| format!("talking to Ollama at {url}"))?;
        let resp: serde_json::Value = ureq::post(&url)
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(600)))
            // A local server must not bounce prompts to another address.
            .max_redirects(0)
            .build()
            .send_json(&body)
            .with_context(|| format!("talking to Ollama at {url}"))?
            .body_mut()
            .read_json()
            .context("reading the Ollama reply")?;
        let content = resp["message"]["content"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if content.trim().is_empty() {
            if let Some(err) = resp["error"].as_str() {
                bail!("Ollama: {err}");
            }
            bail!(
                "empty reply from {} (done_reason {})",
                self.model,
                resp["done_reason"]
            );
        }
        Ok(content)
    }
}

/// A model on the local Ollama server and what it can do ("completion", "vision",
/// "embedding", …).
#[derive(Clone, Debug, PartialEq)]
pub struct OllamaModel {
    pub name: String,
    pub capabilities: Vec<String>,
}

impl OllamaModel {
    /// Older Ollama versions do not list capabilities; fall back to well-known names.
    pub fn can(&self, what: &str) -> bool {
        if !self.capabilities.is_empty() {
            return self.capabilities.iter().any(|c| c == what);
        }
        let n = self.name.to_lowercase();
        match what {
            "vision" => [
                "llava",
                "vl",
                "vision",
                "gemma3",
                "gemma4",
                "moondream",
                "minicpm-v",
            ]
            .iter()
            .any(|k| n.contains(k)),
            "embedding" => n.contains("embed"),
            _ => !n.contains("embed"),
        }
    }
}

/// Models on the local Ollama server, with capabilities.
pub fn ollama_model_list(url: &str) -> Result<Vec<OllamaModel>> {
    check_local_url(url)?;
    let u = format!("{}/api/tags", url.trim_end_matches('/'));
    #[cfg(feature = "film")]
    crate::offline::refuse().with_context(|| format!("no Ollama at {u}"))?;
    let v: serde_json::Value = ureq::get(&u)
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .max_redirects(0)
        .build()
        .call()
        .with_context(|| format!("no Ollama at {u}"))?
        .body_mut()
        .read_json()?;
    Ok(v["models"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    Some(OllamaModel {
                        name: m["name"].as_str()?.to_string(),
                        capabilities: m["capabilities"]
                            .as_array()
                            .map(|c| {
                                c.iter()
                                    .filter_map(|x| x.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Chat models on the local Ollama server (embedding-only models left out).
pub fn ollama_models(url: &str) -> Result<Vec<String>> {
    Ok(ollama_model_list(url)?
        .into_iter()
        .filter(|m| m.can("completion"))
        .map(|m| m.name)
        .collect())
}

/// Input and output tokens the Claude client has used in this process (for benchmarks).
static CLAUDE_TOKENS: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

pub fn claude_tokens() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        CLAUDE_TOKENS[0].load(Relaxed),
        CLAUDE_TOKENS[1].load(Relaxed),
    )
}

pub struct Claude {
    pub effort: String,
    pub api_key: String,
    pub model: String,
}

impl Provider for Claude {
    fn name(&self) -> String {
        format!("{} (Claude API)", self.model)
    }
    fn chat(
        &self,
        system: &str,
        history: &[ChatMessage],
        _schema: &serde_json::Value,
    ) -> Result<String> {
        if self.api_key.trim().is_empty() {
            bail!("no Claude API key set (View → Assistant settings)");
        }
        let messages: Vec<_> = history.iter().map(claude_message).collect();
        // The reply schema cannot be sent as structured output: `params` and `value` take
        // arbitrary keys and values, which the API rejects (empty schemas, open objects). The
        // system prompt asks for JSON and `parse_reply` extracts it. Thinking stays at its
        // default (adaptive) and effort low keeps the loop snappy.
        let body = serde_json::json!({
            "model": self.model,
            "max_tokens": 8000,
            "system": system,
            "messages": messages,
            "output_config": {"effort": self.effort}
        });
        #[cfg(feature = "film")]
        crate::offline::refuse().context("talking to the Claude API")?;
        let mut resp = ureq::post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2026-10-21")
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(300)))
            // The key rides in a header: never send it on to wherever a redirect points.
            .max_redirects(0)
            // ureq is built with native-tls only; without this an https call panics.
            // Its default roots are the bundled WebPKI set, which is not compiled in,
            // so trust the operating system's certificate store instead.
            .tls_config(https_tls())
            .http_status_as_error(false)
            .build()
            .send_json(&body)
            .context("talking to the Claude API")?;
        let status = resp.status().as_u16();
        let v: serde_json::Value = resp
            .body_mut()
            .read_json()
            .context("reading the Claude reply")?;
        if status != 200 {
            bail!(
                "Claude API {status}: {}",
                v["error"]["message"].as_str().unwrap_or("unknown error")
            );
        }
        for (i, k) in ["input_tokens", "output_tokens"].iter().enumerate() {
            CLAUDE_TOKENS[i].fetch_add(
                v["usage"][k].as_u64().unwrap_or(0),
                std::sync::atomic::Ordering::Relaxed,
            );
        }
        if v["stop_reason"].as_str() == Some("refusal") {
            bail!("the model declined this request");
        }
        let text: String = v["content"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        if text.is_empty() {
            bail!("empty reply from the Claude API: {v}");
        }
        Ok(text)
    }
}

/// A message in Messages API form: plain text, or image blocks (base64 PNG) followed by the
/// text when pictures are attached.
pub(crate) fn claude_message(m: &ChatMessage) -> serde_json::Value {
    if m.images.is_empty() {
        return serde_json::json!({"role": m.role, "content": m.content});
    }
    let mut blocks: Vec<serde_json::Value> = m
        .images
        .iter()
        .map(|data| {
            serde_json::json!({
                "type": "image",
                "source": {"type": "base64", "media_type": "image/png", "data": data}
            })
        })
        .collect();
    blocks.push(serde_json::json!({"type": "text", "text": m.content}));
    serde_json::json!({"role": m.role, "content": blocks})
}

pub fn provider(settings: &AiSettings) -> Box<dyn Provider + Send> {
    match settings.provider {
        ProviderKind::Local => Box::new(Ollama {
            url: settings.ollama_url.clone(),
            model: settings.ollama_model.clone(),
        }),
        ProviderKind::Claude => Box::new(Claude {
            api_key: settings.claude_api_key.clone(),
            model: settings.claude_model.clone(),
            effort: settings.claude_effort.clone(),
        }),
        ProviderKind::Spark => Box::new(spark_provider(settings, SparkRole::Plan)),
    }
}

/// A chat model on Spark for one feature. Without `SPARK_*` configured the provider's own
/// error says so when it is used; nothing else is tried instead.
pub fn spark_provider(settings: &AiSettings, role: SparkRole) -> UnconfiguredSpark {
    UnconfiguredSpark {
        inner: settings.spark_client().map(|client| spark::Spark {
            client,
            model: settings.spark_model(role),
        }),
        model: settings.spark_model(role),
    }
}

/// [`spark::Spark`], or the plain statement that Spark is not set up on this computer.
pub struct UnconfiguredSpark {
    inner: Option<spark::Spark>,
    model: String,
}

impl Provider for UnconfiguredSpark {
    fn name(&self) -> String {
        format!("{} (Spark)", self.model)
    }
    fn chat(
        &self,
        system: &str,
        history: &[ChatMessage],
        schema: &serde_json::Value,
    ) -> Result<String> {
        match &self.inner {
            Some(s) => s.chat(system, history, schema),
            None => bail!(
                "Spark is not set up on this computer. {}",
                spark::env_hint()
            ),
        }
    }
}
