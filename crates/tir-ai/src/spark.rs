//! Spark: the college's own inference server, an OpenAI-compatible LiteLLM gateway on a
//! private Tailscale network. Chat, streaming chat, embeddings, rerank and one picture per
//! chat request.
//!
//! The address and key come from `SPARK_BASE_URL` / `SPARK_API_KEY` (environment first, then
//! a git-ignored `.env` file), never from the settings file, so a settings file shared between
//! students cannot send prompts anywhere else and the key is never written to disk by Tír.
//! Nothing here falls back to another provider: when Spark cannot be reached the error says
//! so ("AI server unavailable") and the caller shows it.

use crate::{ChatMessage, Provider};
use anyhow::Result;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Models that take a picture in the chat (OpenAI content parts, one image per request).
pub const IMAGE_MODELS: &[&str] = &["chat", "chat-think", "agent"];
/// The "large" models (65,536 context, 12,000 answer). One of them is loaded at a time, by
/// the server's owner; while it is, the everyday models above are down.
pub fn is_large(model: &str) -> bool {
    model.starts_with("large-")
}

pub fn accepts_images(model: &str) -> bool {
    IMAGE_MODELS.contains(&model)
}

/// What went wrong, in words a student can act on.
#[derive(Debug)]
pub enum SparkError {
    /// No answer: connection refused, DNS, timeout, or 502/503 after the retries.
    Unavailable(String),
    /// 429 after the retries.
    Busy,
    /// 401/403.
    Auth,
    /// The gateway answers but the model does not: connection or 5xx errors on one model
    /// while the model list still works. The owner swaps which model is loaded.
    ModelNotLoaded(String),
    /// 404: the model name is not on the server (or the base URL is wrong).
    ModelNotFound(String),
    /// 400 and other refusals, with the server's message.
    Rejected(u16, String),
    /// The server answered but not with a usable reply.
    BadReply(String),
    /// Refused before sending (for example a picture sent to a model that cannot see).
    Unsupported(String),
}

impl fmt::Display for SparkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SparkError::Unavailable(why) => write!(
                f,
                "AI server unavailable ({why}). Check that Tailscale is connected and the college server is reachable."
            ),
            SparkError::Busy => write!(
                f,
                "The AI server is busy (too many requests). Lower the parallel setting or try again in a moment."
            ),
            SparkError::Auth => write!(
                f,
                "The AI server refused the key. Check SPARK_API_KEY (in the environment or the .env file)."
            ),
            SparkError::ModelNotLoaded(m) => write!(
                f,
                "The model `{m}` is not loaded on the Spark server right now (the server is up, but this model is down). Ask the server's owner to load it, or pick the model that is loaded."
            ),
            SparkError::ModelNotFound(m) => write!(
                f,
                "The AI server has no model called `{m}` (or SPARK_BASE_URL is wrong). Pick another model in the Assistant settings."
            ),
            SparkError::Rejected(code, msg) => {
                write!(f, "The AI server refused the request ({code}): {msg}")
            }
            SparkError::BadReply(why) => write!(f, "Unusable reply from the AI server: {why}"),
            SparkError::Unsupported(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for SparkError {}

/// Address, key and the parallel limit. The key is never shown: `Debug` hides it.
#[derive(Clone)]
pub struct SparkConfig {
    /// Without a trailing `/` or `/v1`.
    pub base_url: String,
    pub api_key: String,
    /// Requests in flight at once, per server; never above that server's capacity.
    pub max_parallel: usize,
    /// First retry wait for 429/502/503 (then 2x, 3x). Tests shorten it.
    pub retry_base: Duration,
    /// Let the large models reason (`enable_thinking`). Off by default: reasoning is slow and
    /// eats the answer budget. Set with `SPARK_REASONING=1` or the assistant setting.
    pub reasoning: bool,
}

impl fmt::Debug for SparkConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SparkConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &"<hidden>")
            .field("max_parallel", &self.max_parallel)
            .field("reasoning", &self.reasoning)
            .finish()
    }
}

pub const DEFAULT_PARALLEL: usize = 8;

fn normalise_base(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    u.strip_suffix("/v1")
        .unwrap_or(u)
        .trim_end_matches('/')
        .to_string()
}

/// `KEY=value` lines; `#` comments, `export ` prefixes and quotes tolerated.
pub fn parse_dotenv(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        if let Some((k, v)) = line.split_once('=') {
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
                .unwrap_or(v);
            out.insert(k.trim().to_string(), v.to_string());
        }
    }
    out
}

/// Where a `.env` may live: `TIR_ENV_FILE`, the working folder and its parents, the folders
/// above the program, and the Tír folder.
fn env_file_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = std::env::var_os("TIR_ENV_FILE").filter(|p| !p.is_empty()) {
        v.push(PathBuf::from(p));
    }
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(d) = std::env::current_dir() {
        starts.push(d);
    }
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(PathBuf::from))
    {
        starts.push(d);
    }
    for s in starts {
        for dir in s.ancestors() {
            v.push(dir.join(".env"));
        }
    }
    if let Some(d) = tir_core::folders::tir_dir() {
        v.push(d.join(".env"));
    }
    v
}

impl SparkConfig {
    /// Environment variables first, then the first `.env` that holds both the address and the
    /// key. The two are never taken from different files: a stray `.env` with only an address
    /// must not be sent the key kept in another file. None when either is missing.
    pub fn discover() -> Option<SparkConfig> {
        Self::discover_in(&env_file_candidates(), |k| std::env::var(k).ok())
    }

    /// [`SparkConfig::discover`] with chosen files and environment (for tests).
    pub fn discover_in(
        files: &[PathBuf],
        env: impl Fn(&str) -> Option<String>,
    ) -> Option<SparkConfig> {
        // Under the film hook no key is read: Spark is not set up.
        #[cfg(feature = "film")]
        if crate::offline::on() {
            return None;
        }
        let parsed: Vec<BTreeMap<String, String>> = files
            .iter()
            .filter_map(|p| std::fs::read_to_string(p).ok())
            .map(|t| parse_dotenv(&t))
            .collect();
        let set = |m: &BTreeMap<String, String>, k: &str| -> Option<String> {
            m.get(k).filter(|v| !v.trim().is_empty()).cloned()
        };
        // The one file the address and the key may come from.
        let pair = parsed
            .iter()
            .find(|m| set(m, "SPARK_BASE_URL").is_some() && set(m, "SPARK_API_KEY").is_some());
        let get = |k: &str| -> Option<String> {
            env(k).filter(|v| !v.trim().is_empty()).or_else(|| {
                if matches!(k, "SPARK_BASE_URL" | "SPARK_API_KEY") {
                    pair.and_then(|m| set(m, k))
                } else {
                    parsed.iter().find_map(|m| set(m, k))
                }
            })
        };
        let base = get("SPARK_BASE_URL")?;
        let key = get("SPARK_API_KEY")?;
        let parallel = get("SPARK_MAX_PARALLEL")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(DEFAULT_PARALLEL);
        Some(SparkConfig {
            base_url: normalise_base(&base),
            api_key: key.trim().to_string(),
            max_parallel: parallel,
            retry_base: Duration::from_secs(2),
            reasoning: get("SPARK_REASONING").is_some_and(|v| {
                matches!(
                    v.trim().to_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            }),
        })
    }

    /// Whether Spark is configured here at all (no network).
    pub fn present() -> bool {
        Self::discover().is_some()
    }

    pub fn with_parallel(mut self, n: usize) -> Self {
        self.max_parallel = n.max(1);
        self
    }

    /// Turn reasoning on (never off: the environment's choice stays).
    pub fn with_reasoning(mut self, on: bool) -> Self {
        self.reasoning |= on;
        self
    }
}

/// Which server a model runs on (models on one server share its slots) and how many requests
/// it takes at once.
pub fn server_of(model: &str) -> (&'static str, usize) {
    match model {
        // One large model is loaded at a time; it takes one or two requests.
        m if is_large(m) => ("large", 2),
        "chat" => ("chat", 16),
        "chat-think" => ("chat-think", 16),
        "code" => ("code", 16),
        "agent" => ("agent", 16),
        "chat-balanced" | "code-lightning" => ("balanced", 8),
        "chat-open" => ("chat-open", 8),
        "image" => ("image", 1),
        "embed" => ("embed", 16),
        "rerank" => ("rerank", 16),
        _ => ("other", 8),
    }
}

/// Seconds before giving up on one request.
pub fn timeout_for(model: &str) -> Duration {
    match model {
        m if is_large(m) => LARGE_TIMEOUT,
        "chat-think" | "agent" => Duration::from_secs(300),
        _ => Duration::from_secs(120),
    }
}

/// A plan is a long answer from a reasoning model (8k tokens at roughly 25 tokens a second
/// is over 5 minutes), so planning waits longer than the 120/300 s of a short question. The
/// gateway itself allows 600 s or more.
pub const PLAN_TIMEOUT: Duration = Duration::from_secs(600);

/// The large models are slow (a reasoning answer can run many minutes): at least 900 s.
pub const LARGE_TIMEOUT: Duration = Duration::from_secs(900);

/// Planning wait for a model: [`PLAN_TIMEOUT`], or [`LARGE_TIMEOUT`] for the large ones.
pub fn plan_timeout(model: &str) -> Duration {
    if is_large(model) {
        LARGE_TIMEOUT
    } else {
        PLAN_TIMEOUT
    }
}

/// The largest answer a model gives, and the default we ask for.
pub fn answer_cap(model: &str) -> u32 {
    match model {
        "code" => 12_000,
        m if is_large(m) => 12_000,
        "chat-open" => 4_000,
        _ => 8_000,
    }
}

/// A counting gate per server. Waiting is on a condition variable, so a held slot is handed
/// on the moment it is released.
pub struct Limiter {
    used: Mutex<BTreeMap<String, usize>>,
    freed: Condvar,
}

pub struct Permit<'a> {
    limiter: &'a Limiter,
    group: String,
}

impl Limiter {
    pub const fn new() -> Limiter {
        Limiter {
            used: Mutex::new(BTreeMap::new()),
            freed: Condvar::new(),
        }
    }

    /// Block until fewer than `cap` requests are running on `group`.
    pub fn acquire(&self, group: &str, cap: usize) -> Permit<'_> {
        let cap = cap.max(1);
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        while used.get(group).copied().unwrap_or(0) >= cap {
            used = self.freed.wait(used).unwrap_or_else(|e| e.into_inner());
        }
        *used.entry(group.to_string()).or_insert(0) += 1;
        Permit {
            limiter: self,
            group: group.to_string(),
        }
    }

    pub fn in_flight(&self, group: &str) -> usize {
        self.used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(group)
            .copied()
            .unwrap_or(0)
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut used = self.limiter.used.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = used.get_mut(&self.group) {
            *n = n.saturating_sub(1);
        }
        self.limiter.freed.notify_all();
    }
}

/// Shared by every client in the process, so parallel plans and probes respect one limit.
static LIMITER: Limiter = Limiter::new();

#[derive(Clone, Debug)]
pub struct ChatRequest<'a> {
    pub model: &'a str,
    pub system: &'a str,
    pub messages: &'a [ChatMessage],
    /// None asks for the model's cap.
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    /// None uses [`timeout_for`] the model.
    pub timeout: Option<Duration>,
}

#[derive(Clone, Debug, Default)]
pub struct ChatReply {
    /// `message.content` only. Reasoning text the server also returns is dropped.
    pub content: String,
    pub model: String,
    pub seconds: f32,
    pub finish_reason: String,
    pub completion_tokens: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RerankHit {
    pub index: usize,
    pub score: f32,
}

/// Which side of a retrieval pair a text is: `embed` wants "query: " or "passage: " in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbedKind {
    Query,
    Passage,
}

#[derive(Clone, Debug)]
pub struct Connection {
    pub model: String,
    pub seconds: f32,
    pub reply: String,
}

#[derive(Clone, Debug)]
pub struct SparkClient {
    pub cfg: SparkConfig,
}

fn message_json(m: &ChatMessage, image: Option<&String>) -> serde_json::Value {
    match image {
        None => serde_json::json!({"role": m.role, "content": m.content}),
        Some(b64) => serde_json::json!({
            "role": m.role,
            "content": [
                {"type": "text", "text": m.content},
                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{b64}")}}
            ]
        }),
    }
}

/// The request body. Spark takes one picture per request, so only the newest picture in the
/// conversation is sent.
fn chat_body(
    req: &ChatRequest,
    stream: bool,
    reasoning: bool,
) -> Result<serde_json::Value, SparkError> {
    let newest = req
        .messages
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, m)| m.images.last().map(|im| (i, im)));
    if newest.is_some() && !accepts_images(req.model) {
        return Err(SparkError::Unsupported(format!(
            "`{}` cannot look at pictures. Use chat, chat-think or agent for that.",
            req.model
        )));
    }
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    if !req.system.is_empty() {
        messages.push(serde_json::json!({"role": "system", "content": req.system}));
    }
    for (i, m) in req.messages.iter().enumerate() {
        let image = newest.and_then(|(at, im)| (at == i).then_some(im));
        messages.push(message_json(m, image));
    }
    let cap = answer_cap(req.model);
    let mut body = serde_json::json!({
        "model": req.model,
        "messages": messages,
        "max_tokens": req.max_tokens.unwrap_or(cap).min(cap),
        "stream": stream,
    });
    if let Some(t) = req.temperature {
        body["temperature"] = serde_json::json!(t);
    }
    if is_large(req.model) {
        // Reasoning is on by default on the server; ask for it explicitly either way.
        body["chat_template_kwargs"] =
            serde_json::json!({"enable_thinking": reasoning, "thinking": reasoning});
    }
    Ok(body)
}

fn content_text(msg: &serde_json::Value) -> String {
    match &msg["content"] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn error_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v["error"]["message"]
                .as_str()
                .or_else(|| v["error"].as_str())
                .or_else(|| v["detail"].as_str())
                .map(String::from)
        })
        .unwrap_or_else(|| body.chars().take(300).collect())
}

type Response = ureq::http::Response<ureq::Body>;

impl SparkClient {
    pub fn new(cfg: SparkConfig) -> SparkClient {
        SparkClient { cfg }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/v1/{}", self.cfg.base_url, path)
    }

    /// POST with the server's slot held, retrying 429/502/503 up to three times with a
    /// growing wait. Returns only 2xx responses.
    fn send(
        &self,
        path: &str,
        model: &str,
        body: &serde_json::Value,
        timeout: Duration,
    ) -> Result<(Response, Permit<'static>), SparkError> {
        let (group, cap) = server_of(model);
        let permit = LIMITER.acquire(group, cap.min(self.cfg.max_parallel.max(1)));
        let url = self.url(path);
        let mut attempt = 0u32;
        #[cfg(feature = "film")]
        if let Err(e) = crate::offline::refuse() {
            return Err(SparkError::Unavailable(e.to_string()));
        }
        loop {
            let sent = ureq::post(&url)
                .header("Authorization", &format!("Bearer {}", self.cfg.api_key))
                .config()
                .timeout_global(Some(timeout))
                .tls_config(crate::https_tls())
                .http_status_as_error(false)
                // A redirect would carry the prompt to another address: never followed.
                .max_redirects(0)
                .max_redirects_will_error(false)
                .build()
                .send_json(body);
            let mut resp = match sent {
                Ok(r) => r,
                Err(e) => return Err(self.down(model, e.to_string())),
            };
            let status = resp.status().as_u16();
            if (200..300).contains(&status) {
                return Ok((resp, permit));
            }
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            if matches!(status, 429 | 502 | 503) && attempt < 3 {
                attempt += 1;
                std::thread::sleep(self.cfg.retry_base * attempt);
                continue;
            }
            return Err(match status {
                300..=399 => SparkError::Unavailable(format!(
                    "the server answered with a redirect (status {status}), which is not followed"
                )),
                401 | 403 => SparkError::Auth,
                404 => SparkError::ModelNotFound(model.to_string()),
                429 => SparkError::Busy,
                500 | 502..=504 => self.down(model, format!("status {status}")),
                _ => SparkError::Rejected(status, error_message(&text)),
            });
        }
    }

    /// A model that did not answer: not loaded when the gateway itself still lists models,
    /// else the server is unreachable.
    fn down(&self, model: &str, why: String) -> SparkError {
        if self.list_models().is_ok() {
            SparkError::ModelNotLoaded(model.to_string())
        } else {
            SparkError::Unavailable(why)
        }
    }

    /// Names the gateway lists. Loaded or not: use [`SparkClient::test_connection`] for that.
    pub fn list_models(&self) -> Result<Vec<String>, SparkError> {
        #[cfg(feature = "film")]
        crate::offline::refuse().map_err(|e| SparkError::Unavailable(e.to_string()))?;
        let mut resp = ureq::get(&self.url("models"))
            .header("Authorization", &format!("Bearer {}", self.cfg.api_key))
            .config()
            .timeout_global(Some(Duration::from_secs(15)))
            .tls_config(crate::https_tls())
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .call()
            .map_err(|e| SparkError::Unavailable(e.to_string()))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(match status {
                401 | 403 => SparkError::Auth,
                _ => SparkError::Unavailable(format!("status {status}")),
            });
        }
        let v: serde_json::Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| SparkError::BadReply(e.to_string()))?;
        Ok(v["data"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| m["id"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// One reply in full.
    pub fn chat(&self, req: &ChatRequest) -> Result<ChatReply, SparkError> {
        let body = chat_body(req, false, self.cfg.reasoning)?;
        let t = Instant::now();
        let (mut resp, _slot) = self.send(
            "chat/completions",
            req.model,
            &body,
            req.timeout.unwrap_or_else(|| timeout_for(req.model)),
        )?;
        let v: serde_json::Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| SparkError::BadReply(e.to_string()))?;
        reply_from_json(&v, req.model, t)
    }

    /// A reply as it arrives. `on_delta` gets each piece of `content` (never reasoning text).
    /// Some responses come all at once at the end, as a plain JSON body or as one event;
    /// both end the same way, with the full text in the result.
    pub fn chat_stream(
        &self,
        req: &ChatRequest,
        on_delta: &mut dyn FnMut(&str),
    ) -> Result<ChatReply, SparkError> {
        use std::io::BufRead;
        let body = chat_body(req, true, self.cfg.reasoning)?;
        let t = Instant::now();
        let (resp, _slot) = self.send(
            "chat/completions",
            req.model,
            &body,
            req.timeout.unwrap_or_else(|| timeout_for(req.model)),
        )?;
        let mut reader = std::io::BufReader::new(resp.into_body().into_reader());
        let mut content = String::new();
        let mut raw = String::new();
        let mut finish = String::new();
        let mut tokens = None;
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => return Err(SparkError::Unavailable(format!("stream broke: {e}"))),
            }
            let l = line.trim();
            let Some(data) = l.strip_prefix("data:") else {
                if !l.is_empty() && !l.starts_with(':') && !l.starts_with("event:") {
                    raw.push_str(l);
                    raw.push('\n');
                }
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                break;
            }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
                continue;
            };
            if let Some(e) = v["error"]["message"].as_str() {
                return Err(SparkError::BadReply(e.to_string()));
            }
            let choice = &v["choices"][0];
            // A whole message in one event (not a delta).
            let piece = choice["delta"]["content"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| content_text(&choice["message"]));
            if !piece.is_empty() {
                on_delta(&piece);
                content.push_str(&piece);
            }
            if let Some(f) = choice["finish_reason"].as_str() {
                finish = f.to_string();
            }
            if let Some(n) = v["usage"]["completion_tokens"].as_u64() {
                tokens = Some(n);
            }
        }
        if content.is_empty() && !raw.trim().is_empty() {
            // Not an event stream at all: the whole reply as one JSON body.
            let v: serde_json::Value = serde_json::from_str(raw.trim()).map_err(|e| {
                SparkError::BadReply(format!(
                    "{e}: {}",
                    raw.chars().take(200).collect::<String>()
                ))
            })?;
            let r = reply_from_json(&v, req.model, t)?;
            on_delta(&r.content);
            return Ok(r);
        }
        if content.trim().is_empty() {
            return Err(empty_reply(req.model, &finish));
        }
        Ok(ChatReply {
            content,
            model: req.model.to_string(),
            seconds: t.elapsed().as_secs_f32(),
            finish_reason: finish,
            completion_tokens: tokens,
        })
    }

    /// 1024-number vectors, one per text, same order. Adds the "query: " / "passage: "
    /// prefix the `embed` model was trained with; callers pass the plain text.
    pub fn embed(
        &self,
        model: &str,
        texts: &[String],
        kind: EmbedKind,
    ) -> Result<Vec<Vec<f32>>, SparkError> {
        let prefix = match kind {
            EmbedKind::Query => "query: ",
            EmbedKind::Passage => "passage: ",
        };
        let mut out = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(32) {
            let input: Vec<String> = chunk.iter().map(|t| format!("{prefix}{t}")).collect();
            let body = serde_json::json!({"model": model, "input": input});
            let (mut resp, _slot) = self.send("embeddings", model, &body, timeout_for(model))?;
            let v: serde_json::Value = resp
                .body_mut()
                .read_json()
                .map_err(|e| SparkError::BadReply(e.to_string()))?;
            let mut rows: Vec<(usize, Vec<f32>)> = v["data"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .enumerate()
                        .map(|(i, d)| {
                            let at = d["index"].as_u64().map(|x| x as usize).unwrap_or(i);
                            let vec = d["embedding"]
                                .as_array()
                                .map(|x| {
                                    x.iter()
                                        .filter_map(|f| f.as_f64())
                                        .map(|f| f as f32)
                                        .collect()
                                })
                                .unwrap_or_default();
                            (at, vec)
                        })
                        .collect()
                })
                .unwrap_or_default();
            if rows.len() != chunk.len() || rows.iter().any(|(_, v)| v.is_empty()) {
                return Err(SparkError::BadReply(format!(
                    "{} embeddings back for {} texts",
                    rows.len(),
                    chunk.len()
                )));
            }
            rows.sort_by_key(|r| r.0);
            out.extend(rows.into_iter().map(|r| r.1));
        }
        Ok(out)
    }

    /// Best first. `top_n` of the documents, as indices into `docs` with a relevance score.
    pub fn rerank(
        &self,
        model: &str,
        query: &str,
        docs: &[String],
        top_n: usize,
    ) -> Result<Vec<RerankHit>, SparkError> {
        let body = serde_json::json!({
            "model": model, "query": query, "documents": docs, "top_n": top_n.min(docs.len())
        });
        let (mut resp, _slot) = self.send("rerank", model, &body, timeout_for(model))?;
        let v: serde_json::Value = resp
            .body_mut()
            .read_json()
            .map_err(|e| SparkError::BadReply(e.to_string()))?;
        let mut hits: Vec<RerankHit> = v["results"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|r| {
                        Some(RerankHit {
                            index: r["index"].as_u64()? as usize,
                            score: r["relevance_score"]
                                .as_f64()
                                .or_else(|| r["score"].as_f64())?
                                as f32,
                        })
                    })
                    .filter(|h| h.index < docs.len())
                    .collect()
            })
            .unwrap_or_default();
        if hits.is_empty() && !docs.is_empty() {
            return Err(SparkError::BadReply("no rerank results".into()));
        }
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        Ok(hits)
    }

    /// Say "hello" to `model` and report how long it took.
    pub fn test_connection(&self, model: &str) -> Result<Connection, SparkError> {
        let msgs = [ChatMessage::user("hello")];
        let r = self.chat(&ChatRequest {
            model,
            system: "",
            messages: &msgs,
            max_tokens: Some(256),
            temperature: None,
            timeout: None,
        })?;
        Ok(Connection {
            model: model.to_string(),
            seconds: r.seconds,
            reply: r.content,
        })
    }
}

/// One line for the settings button and `tir ai-test`.
pub fn connection_line(r: &Result<Connection, SparkError>) -> String {
    match r {
        Ok(c) => format!("Connected: `{}` answered in {:.1} s.", c.model, c.seconds),
        Err(e) => e.to_string(),
    }
}

/// An answer with no text. With finish reason `length` the reasoning used up the budget.
fn empty_reply(model: &str, finish: &str) -> SparkError {
    let hint = if finish == "length" {
        "; the answer ran out of tokens before the reply (reasoning counts). Turn reasoning off or allow more tokens"
    } else {
        ""
    };
    SparkError::BadReply(format!(
        "empty reply from {model} (finish reason {}){hint}",
        if finish.is_empty() { "none" } else { finish }
    ))
}

fn reply_from_json(
    v: &serde_json::Value,
    model: &str,
    t: Instant,
) -> Result<ChatReply, SparkError> {
    let choice = &v["choices"][0];
    let content = content_text(&choice["message"]);
    let finish = choice["finish_reason"].as_str().unwrap_or("").to_string();
    if content.trim().is_empty() {
        return Err(empty_reply(model, &finish));
    }
    Ok(ChatReply {
        content,
        model: model.to_string(),
        seconds: t.elapsed().as_secs_f32(),
        finish_reason: finish,
        completion_tokens: v["usage"]["completion_tokens"].as_u64(),
    })
}

/// A chat model on Spark as the assistant's [`Provider`].
pub struct Spark {
    pub client: SparkClient,
    pub model: String,
}

impl Provider for Spark {
    fn name(&self) -> String {
        format!("{} (Spark)", self.model)
    }
    fn chat(
        &self,
        system: &str,
        history: &[ChatMessage],
        _schema: &serde_json::Value,
    ) -> Result<String> {
        let r = self.client.chat(&ChatRequest {
            model: &self.model,
            system,
            messages: history,
            max_tokens: None,
            temperature: Some(0.2),
            timeout: Some(plan_timeout(&self.model)),
        })?;
        Ok(r.content)
    }
}

/// Embeds briefs and requests with the `embed` model (see `retrieve::Embedder`).
pub struct SparkEmbedder {
    pub client: SparkClient,
    pub model: String,
}

/// Re-ranks candidate briefs against the request.
pub struct SparkReranker {
    pub client: SparkClient,
    pub model: String,
}

/// A tiny valid PNG (a 16x16 grey chequer) for the picture probe.
pub fn tiny_png() -> Vec<u8> {
    // Hand-written so no image dependency is needed: stored (uncompressed) deflate block.
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    }
    let (w, h) = (16u32, 16u32);
    let mut raw = Vec::new();
    for y in 0..h {
        raw.push(0u8);
        for x in 0..w {
            let v = if (x / 4 + y / 4) % 2 == 0 {
                200u8
            } else {
                60u8
            };
            raw.push(v);
        }
    }
    let mut z = vec![0x78, 0x01, 0x01];
    z.extend((raw.len() as u16).to_le_bytes());
    z.extend((!(raw.len() as u16)).to_le_bytes());
    z.extend(&raw);
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 0, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &z);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// Where a `.env` search would look first, for the settings screen's hint.
pub fn env_hint() -> &'static str {
    "Set SPARK_BASE_URL and SPARK_API_KEY in the environment or in a .env file next to the app (see .env.example)."
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    struct Resp {
        status: u16,
        ctype: &'static str,
        body: String,
    }
    fn json(status: u16, v: serde_json::Value) -> Resp {
        Resp {
            status,
            ctype: "application/json",
            body: v.to_string(),
        }
    }

    type Seen = Arc<Mutex<Vec<(String, String, serde_json::Value)>>>;

    /// A one-thread HTTP server that answers the requests it gets, in order, then stops.
    fn serve(responses: Vec<Resp>) -> (String, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let seen: Seen = Arc::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for resp in responses {
                let Ok((mut s, _)) = listener.accept() else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head_end, len) = loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break (0, 0);
                    }
                    buf.extend(&chunk[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (p + 4, len);
                    }
                };
                while buf.len() < head_end + len {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let auth = head
                    .lines()
                    .find(|l| l.to_lowercase().starts_with("authorization:"))
                    .unwrap_or("")
                    .to_string();
                let body = serde_json::from_slice(&buf[head_end..]).unwrap_or_default();
                log.lock().unwrap().push((path, auth, body));
                let out = format!(
                    "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp.status,
                    resp.ctype,
                    resp.body.len(),
                    resp.body
                );
                let _ = s.write_all(out.as_bytes());
            }
        });
        (base, seen)
    }

    fn client(base: &str) -> SparkClient {
        SparkClient::new(SparkConfig {
            base_url: normalise_base(base),
            api_key: "test-key-not-real".into(),
            max_parallel: 4,
            retry_base: Duration::from_millis(5),
            reasoning: false,
        })
    }

    fn ok_reply(text: &str) -> serde_json::Value {
        serde_json::json!({"choices": [{"message": {"content": text, "reasoning_content": "thinking about it"}, "finish_reason": "stop"}], "usage": {"completion_tokens": 7}})
    }

    fn req<'a>(model: &'a str, msgs: &'a [ChatMessage]) -> ChatRequest<'a> {
        ChatRequest {
            model,
            system: "be brief",
            messages: msgs,
            max_tokens: None,
            temperature: None,
            timeout: None,
        }
    }

    #[test]
    fn chat_sends_the_key_and_model_and_returns_content_only() {
        let (base, seen) = serve(vec![json(200, ok_reply("Hello, hill walker."))]);
        let msgs = [ChatMessage::user("hello")];
        let r = client(&base).chat(&req("chat", &msgs)).unwrap();
        assert_eq!(r.content, "Hello, hill walker.");
        assert_eq!(r.completion_tokens, Some(7));
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0, "/v1/chat/completions");
        assert!(seen[0].1.contains("Bearer test-key-not-real"));
        assert_eq!(seen[0].2["model"], "chat");
        assert_eq!(seen[0].2["max_tokens"], 8000);
        assert_eq!(seen[0].2["messages"][0]["role"], "system");
    }

    #[test]
    fn answer_caps_follow_the_model() {
        let (base, seen) = serve(vec![json(200, ok_reply("x")), json(200, ok_reply("x"))]);
        let msgs = [ChatMessage::user("hi")];
        let c = client(&base);
        c.chat(&req("chat-open", &msgs)).unwrap();
        let mut r = req("code", &msgs);
        r.max_tokens = Some(50_000);
        c.chat(&r).unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].2["max_tokens"], 4000);
        assert_eq!(seen[1].2["max_tokens"], 12000);
    }

    #[test]
    fn busy_and_gateway_errors_are_retried_then_succeed() {
        let (base, seen) = serve(vec![
            json(429, serde_json::json!({"error": {"message": "slow down"}})),
            json(503, serde_json::json!({})),
            json(502, serde_json::json!({})),
            json(200, ok_reply("fine")),
        ]);
        let msgs = [ChatMessage::user("hi")];
        let r = client(&base).chat(&req("chat", &msgs)).unwrap();
        assert_eq!(r.content, "fine");
        assert_eq!(seen.lock().unwrap().len(), 4);
    }

    #[test]
    fn retries_stop_after_three_and_say_unavailable() {
        let (base, seen) = serve((0..4).map(|_| json(503, serde_json::json!({}))).collect());
        let msgs = [ChatMessage::user("hi")];
        let e = client(&base).chat(&req("chat", &msgs)).unwrap_err();
        assert!(matches!(e, SparkError::Unavailable(_)), "{e}");
        assert_eq!(seen.lock().unwrap().len(), 4);
        assert!(e.to_string().contains("AI server unavailable"));
        assert!(e.to_string().contains("Tailscale"));
    }

    #[test]
    fn missing_model_and_bad_key_are_named() {
        let (base, _) = serve(vec![
            json(
                404,
                serde_json::json!({"error": {"message": "model not found"}}),
            ),
            json(401, serde_json::json!({})),
            json(400, serde_json::json!({"error": {"message": "too long"}})),
        ]);
        let msgs = [ChatMessage::user("hi")];
        let c = client(&base);
        assert!(
            matches!(c.chat(&req("nope", &msgs)), Err(SparkError::ModelNotFound(m)) if m == "nope")
        );
        assert!(matches!(c.chat(&req("chat", &msgs)), Err(SparkError::Auth)));
        assert!(
            matches!(c.chat(&req("chat", &msgs)), Err(SparkError::Rejected(400, m)) if m == "too long")
        );
    }

    #[test]
    fn a_dead_server_is_unavailable_not_a_crash() {
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let msgs = [ChatMessage::user("hi")];
        let e = client(&format!("http://127.0.0.1:{port}"))
            .chat(&req("chat", &msgs))
            .unwrap_err();
        assert!(matches!(e, SparkError::Unavailable(_)), "{e}");
        assert!(e.to_string().contains("Tailscale"));
    }

    #[test]
    fn empty_replies_say_why() {
        let (base, _) = serve(vec![json(
            200,
            serde_json::json!({"choices": [{"message": {"content": "", "reasoning_content": "hmm"}, "finish_reason": "length"}]}),
        )]);
        let msgs = [ChatMessage::user("hi")];
        let e = client(&base)
            .chat(&req("code-lightning", &msgs))
            .unwrap_err();
        assert!(e.to_string().contains("ran out of tokens"), "{e}");
    }

    #[test]
    fn one_picture_per_request_and_only_for_models_that_see() {
        let png = tiny_png();
        let msgs = [
            ChatMessage::user("first").with_png(&png),
            ChatMessage::assistant("ok"),
            ChatMessage::user("second").with_png(&png),
        ];
        let body = chat_body(&req("chat", &msgs), false, false).unwrap();
        let parts: usize = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["content"].is_array())
            .count();
        assert_eq!(parts, 1, "only the newest picture is sent");
        assert!(
            body["messages"][3]["content"][1]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        let e = chat_body(&req("chat-open", &msgs), false, false).unwrap_err();
        assert!(matches!(e, SparkError::Unsupported(_)));
    }

    #[test]
    fn large_models_send_the_thinking_flag_and_get_the_big_limits() {
        let msgs = [ChatMessage::user("hi")];
        let off = chat_body(&req("large-deepseek", &msgs), false, false).unwrap();
        assert_eq!(off["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(off["chat_template_kwargs"]["thinking"], false);
        assert_eq!(off["max_tokens"], 12000);
        let on = chat_body(&req("large-glm", &msgs), true, true).unwrap();
        assert_eq!(on["chat_template_kwargs"]["enable_thinking"], true);
        // Everyday models are left alone.
        let chat = chat_body(&req("chat", &msgs), false, false).unwrap();
        assert!(chat.get("chat_template_kwargs").is_none());
        assert_eq!(server_of("large-180b"), ("large", 2));
        assert_eq!(timeout_for("large-deepseek"), Duration::from_secs(900));
        assert_eq!(plan_timeout("large-glm"), Duration::from_secs(900));
        assert_eq!(plan_timeout("chat"), PLAN_TIMEOUT);
    }

    #[test]
    fn a_down_model_behind_a_live_gateway_is_not_loaded_not_a_crash() {
        let list = json(
            200,
            serde_json::json!({"data": [{"id": "chat"}, {"id": "large-glm"}]}),
        );
        let (base, seen) = serve(vec![
            json(503, serde_json::json!({})),
            json(503, serde_json::json!({})),
            json(503, serde_json::json!({})),
            json(503, serde_json::json!({})),
            list,
        ]);
        let msgs = [ChatMessage::user("hi")];
        let e = client(&base).chat(&req("chat", &msgs)).unwrap_err();
        assert!(
            matches!(&e, SparkError::ModelNotLoaded(m) if m == "chat"),
            "{e}"
        );
        assert!(e.to_string().contains("not loaded on the Spark server"));
        assert_eq!(seen.lock().unwrap()[4].0, "/v1/models");
    }

    #[test]
    fn thinking_that_eats_the_budget_is_reported_for_whole_and_streamed_replies() {
        let length = serde_json::json!({"choices": [{"message": {"content": "", "reasoning_content": "hmm"}, "finish_reason": "length"}]});
        let (base, _) = serve(vec![json(200, length.clone()), json(200, length)]);
        let msgs = [ChatMessage::user("hi")];
        let c = client(&base);
        let e = c.chat(&req("large-deepseek", &msgs)).unwrap_err();
        assert!(e.to_string().contains("ran out of tokens"), "{e}");
        let e = c
            .chat_stream(&req("large-deepseek", &msgs), &mut |_| {})
            .unwrap_err();
        assert!(e.to_string().contains("ran out of tokens"), "{e}");
    }

    #[test]
    fn tiny_png_decodes() {
        let png = tiny_png();
        assert_eq!(&png[1..4], b"PNG");
        // The image crate is not a dependency here; check the chunk layout instead.
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert!(png.ends_with(&[0xAE, 0x42, 0x60, 0x82]));
    }

    #[test]
    fn streaming_collects_deltas_and_skips_reasoning() {
        let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hm\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\n\
data: [DONE]\n\n";
        let (base, seen) = serve(vec![Resp {
            status: 200,
            ctype: "text/event-stream",
            body: sse.into(),
        }]);
        let msgs = [ChatMessage::user("hi")];
        let mut got = Vec::new();
        let r = client(&base)
            .chat_stream(&req("chat", &msgs), &mut |d| got.push(d.to_string()))
            .unwrap();
        assert_eq!(r.content, "Hello");
        assert_eq!(got, vec!["Hel", "lo"]);
        assert_eq!(seen.lock().unwrap()[0].2["stream"], true);
    }

    #[test]
    fn streaming_copes_with_a_reply_that_arrives_all_at_once() {
        let (base, _) = serve(vec![json(200, ok_reply("whole at the end"))]);
        let msgs = [ChatMessage::user("hi")];
        let mut got = String::new();
        let r = client(&base)
            .chat_stream(&req("agent", &msgs), &mut |d| got.push_str(d))
            .unwrap();
        assert_eq!(r.content, "whole at the end");
        assert_eq!(got, "whole at the end");
    }

    #[test]
    fn embeddings_get_query_and_passage_prefixes_and_come_back_in_order() {
        let data = |v: Vec<(usize, f32)>| serde_json::json!({"data": v.into_iter().map(|(i, x)| serde_json::json!({"index": i, "embedding": [x, 0.5]})).collect::<Vec<_>>()});
        let (base, seen) = serve(vec![
            json(200, data(vec![(1, 2.0), (0, 1.0)])),
            json(200, data(vec![(0, 3.0)])),
        ]);
        let c = client(&base);
        let docs = vec!["a lake".to_string(), "a ridge".to_string()];
        let v = c.embed("embed", &docs, EmbedKind::Passage).unwrap();
        assert_eq!(v[0][0], 1.0);
        assert_eq!(v[1][0], 2.0);
        c.embed("embed", &["fjord".to_string()], EmbedKind::Query)
            .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0, "/v1/embeddings");
        assert_eq!(seen[0].2["input"][0], "passage: a lake");
        assert_eq!(seen[1].2["input"][0], "query: fjord");
    }

    #[test]
    fn rerank_returns_best_first() {
        let (base, seen) = serve(vec![json(
            200,
            serde_json::json!({"results": [{"index": 0, "relevance_score": 0.1}, {"index": 2, "relevance_score": 0.9}]}),
        )]);
        let docs: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        let hits = client(&base).rerank("rerank", "q", &docs, 2).unwrap();
        assert_eq!(
            hits[0],
            RerankHit {
                index: 2,
                score: 0.9
            }
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].0, "/v1/rerank");
        assert_eq!(seen[0].2["top_n"], 2);
    }

    #[test]
    fn test_connection_reports_model_and_time() {
        let (base, seen) = serve(vec![json(200, ok_reply("Hi there"))]);
        let r = client(&base).test_connection("chat");
        let line = connection_line(&r);
        assert!(line.starts_with("Connected: `chat` answered in"), "{line}");
        assert_eq!(seen.lock().unwrap()[0].2["messages"][0]["content"], "hello");
    }

    #[test]
    fn the_limiter_never_lets_more_than_the_cap_run_at_once() {
        let lim = Arc::new(Limiter::new());
        let peak = Arc::new(Mutex::new((0usize, 0usize)));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (lim, peak) = (lim.clone(), peak.clone());
                std::thread::spawn(move || {
                    let _p = lim.acquire("g", 3);
                    {
                        let mut p = peak.lock().unwrap();
                        p.0 += 1;
                        p.1 = p.1.max(p.0);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                    peak.lock().unwrap().0 -= 1;
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let p = peak.lock().unwrap();
        assert!(p.1 <= 3 && p.1 >= 2, "peak {}", p.1);
        assert_eq!(lim.in_flight("g"), 0);
    }

    #[test]
    fn capacity_and_timeouts_per_model() {
        assert_eq!(server_of("chat-balanced"), server_of("code-lightning"));
        assert_eq!(server_of("image").1, 1);
        assert_eq!(server_of("chat-open").1, 8);
        assert_eq!(timeout_for("agent"), Duration::from_secs(300));
        assert_eq!(timeout_for("chat"), Duration::from_secs(120));
    }

    #[test]
    fn config_comes_from_the_environment_then_a_dotenv_file_and_hides_the_key() {
        let dir = std::env::temp_dir().join(format!("tir-spark-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join(".env");
        std::fs::write(
            &f,
            "# comment\nSPARK_BASE_URL=\"https://example.invalid:8443/v1/\"\nexport SPARK_API_KEY=file-key\n",
        )
        .unwrap();
        let none = |_: &str| None;
        let c = SparkConfig::discover_in(std::slice::from_ref(&f), none).unwrap();
        assert_eq!(c.base_url, "https://example.invalid:8443");
        assert_eq!(c.api_key, "file-key");
        assert_eq!(c.max_parallel, 8);
        // The environment wins over the file.
        let env = |k: &str| (k == "SPARK_API_KEY").then(|| "env-key".to_string());
        assert_eq!(
            SparkConfig::discover_in(std::slice::from_ref(&f), env)
                .unwrap()
                .api_key,
            "env-key"
        );
        // Missing pieces mean "not configured".
        assert!(SparkConfig::discover_in(&[], none).is_none());
        assert!(!format!("{c:?}").contains("file-key"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_redirect_is_not_followed_so_a_prompt_stays_on_the_server() {
        // Where the redirect points: it would answer as a model does.
        let (other, other_seen) = serve(vec![json(200, ok_reply("from elsewhere"))]);
        let headers: &'static str = Box::leak(
            format!("application/json\r\nLocation: {other}/chat/completions").into_boxed_str(),
        );
        let (base, seen) = serve(vec![Resp {
            status: 307,
            ctype: headers,
            body: String::new(),
        }]);
        let msgs = [ChatMessage::user("a private prompt")];
        let r = client(&base).chat(&req("chat", &msgs));
        assert!(
            matches!(r, Err(SparkError::Unavailable(_))),
            "a redirect is a server that cannot be used"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(
            other_seen.lock().unwrap().is_empty(),
            "the prompt was sent on to another address"
        );
    }

    #[test]
    fn the_key_is_never_paired_with_an_address_from_another_file() {
        let dir = std::env::temp_dir().join(format!("tir-spark-pair-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("near")).unwrap();
        // A stray file found first (the working folder) that names only an address.
        let stray = dir.join("near").join(".env");
        std::fs::write(&stray, "SPARK_BASE_URL=https://elsewhere.invalid\n").unwrap();
        let own = dir.join(".env");
        std::fs::write(
            &own,
            "SPARK_BASE_URL=https://example.invalid\nSPARK_API_KEY=file-key\n",
        )
        .unwrap();
        let none = |_: &str| None;
        let c = SparkConfig::discover_in(&[stray.clone(), own], none).unwrap();
        assert_eq!(c.api_key, "file-key");
        assert_eq!(c.base_url, "https://example.invalid");
        // A file with half of the pair is not a configuration by itself either.
        assert!(SparkConfig::discover_in(&[stray], none).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
