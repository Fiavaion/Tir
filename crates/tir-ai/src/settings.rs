//! The assistant's settings: which provider plans, its models and how replies are shaped.

use crate::{secrets, spark};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use tir_core::Graph;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    #[default]
    Local,
    Claude,
    /// The college's Spark gateway; address and key come from `SPARK_*` (see [`spark`]).
    Spark,
}

/// What a Spark model is used for. Each has its own setting; an empty one uses the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SparkRole {
    /// Planning and building graphs.
    Plan,
    /// Quick answers and the tutor.
    Quick,
    /// Judging renders (needs a model that takes pictures).
    Look,
    Embed,
    Rerank,
}

/// Saved in `~/Documents/Tir/settings.toml` under `[assistant]`, except the Claude API key,
/// which lives in the macOS Keychain (see [`secrets`]).
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub provider: ProviderKind,
    pub ollama_url: String,
    pub ollama_model: String,
    pub claude_model: String,
    /// Claude reasoning effort: low (default, keeps the loop snappy), medium or high.
    pub claude_effort: String,
    /// Held in memory only. Never written to the settings file; a key found there (older
    /// versions stored it in plain text) is moved to the Keychain on load.
    #[serde(skip_serializing)]
    pub claude_api_key: String,
    /// Render the result after a plan and let a vision model judge it.
    pub look: bool,
    /// Ollama model that looks at renders; empty picks one automatically.
    pub vision_model: String,
    /// Ollama model for example retrieval by meaning; empty picks one automatically.
    pub embed_model: String,
    /// Spark models per feature; empty uses the default (see [`AiSettings::spark_model`]).
    /// The address and key are not here: they come from `SPARK_BASE_URL` / `SPARK_API_KEY`.
    pub spark_plan_model: String,
    pub spark_quick_model: String,
    pub spark_look_model: String,
    pub spark_embed_model: String,
    pub spark_rerank_model: String,
    /// Requests in flight at once on Spark (the server's own capacity is the upper bound).
    pub spark_max_parallel: usize,
    /// Let the Spark `large-*` models reason (slower, needs answer room). Off by default.
    pub spark_reasoning: bool,
    /// How the model is asked to answer: an edit list, the whole graph, or chosen per request.
    pub plan_format: PlanFormat,
}

/// Written out so the Claude key can never reach a log or a panic message through `{:?}`.
/// Every field is named: a new one does not compile until it is listed here.
impl std::fmt::Debug for AiSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let AiSettings {
            provider,
            ollama_url,
            ollama_model,
            claude_model,
            claude_effort,
            claude_api_key,
            look,
            vision_model,
            embed_model,
            spark_plan_model,
            spark_quick_model,
            spark_look_model,
            spark_embed_model,
            spark_rerank_model,
            spark_max_parallel,
            spark_reasoning,
            plan_format,
        } = self;
        let key = if claude_api_key.is_empty() {
            "<none>"
        } else {
            "<hidden>"
        };
        f.debug_struct("AiSettings")
            .field("provider", provider)
            .field("ollama_url", ollama_url)
            .field("ollama_model", ollama_model)
            .field("claude_model", claude_model)
            .field("claude_effort", claude_effort)
            .field("claude_api_key", &key)
            .field("look", look)
            .field("vision_model", vision_model)
            .field("embed_model", embed_model)
            .field("spark_plan_model", spark_plan_model)
            .field("spark_quick_model", spark_quick_model)
            .field("spark_look_model", spark_look_model)
            .field("spark_embed_model", spark_embed_model)
            .field("spark_rerank_model", spark_rerank_model)
            .field("spark_max_parallel", spark_max_parallel)
            .field("spark_reasoning", spark_reasoning)
            .field("plan_format", plan_format)
            .finish()
    }
}

/// The reply shape the prompt teaches. Both shapes are always accepted when parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PlanFormat {
    /// The whole graph for a new or empty project on Spark or a local model; the edit list
    /// otherwise (edits to an existing graph, and Claude).
    #[default]
    Auto,
    /// A list of edits (add, set, wire, …) against the current graph.
    Edits,
    /// The whole graph after the change; the harness works out the edits.
    Graph,
}

impl PlanFormat {
    pub fn parse(s: &str) -> Result<PlanFormat> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(PlanFormat::Auto),
            "edits" => Ok(PlanFormat::Edits),
            "graph" => Ok(PlanFormat::Graph),
            other => bail!("plan format must be edits, graph or auto, not {other}"),
        }
    }

    /// Edits or Graph for this request.
    pub fn resolve(self, provider: &ProviderKind, graph: &Graph) -> PlanFormat {
        match self {
            PlanFormat::Auto if graph.nodes.is_empty() && *provider != ProviderKind::Claude => {
                PlanFormat::Graph
            }
            PlanFormat::Auto => PlanFormat::Edits,
            f => f,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PlanFormat::Auto => "auto",
            PlanFormat::Edits => "edits",
            PlanFormat::Graph => "graph",
        }
    }
}

/// The Claude model used when none is chosen.
pub const DEFAULT_CLAUDE_MODEL: &str = "claude-sonnet-5-5";

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings {
            provider: ProviderKind::Local,
            ollama_url: "http://localhost:11434".into(),
            ollama_model: String::new(),
            // Sonnet, not the largest model: Claude is here for comparison runs, and a run that
            // names no model must not start on the most expensive one.
            claude_model: DEFAULT_CLAUDE_MODEL.into(),
            claude_effort: "low".into(),
            claude_api_key: String::new(),
            look: true,
            vision_model: String::new(),
            embed_model: String::new(),
            spark_plan_model: String::new(),
            spark_quick_model: String::new(),
            spark_look_model: String::new(),
            spark_embed_model: String::new(),
            spark_rerank_model: String::new(),
            spark_max_parallel: spark::DEFAULT_PARALLEL,
            spark_reasoning: false,
            plan_format: PlanFormat::Auto,
        }
    }
}

impl AiSettings {
    /// The Spark model for a feature: the setting, else `embed`, `rerank`, and `chat` for
    /// everything else. Planning defaults to `chat` too: in the 2 Nov probe it gave a valid,
    /// cooking plan in 27 s, while `agent` timed out at 600 s on the same brief.
    pub fn spark_model(&self, role: SparkRole) -> String {
        let (set, default) = match role {
            SparkRole::Plan => (&self.spark_plan_model, "chat"),
            SparkRole::Quick => (&self.spark_quick_model, "chat"),
            SparkRole::Look => (&self.spark_look_model, "chat"),
            SparkRole::Embed => (&self.spark_embed_model, "embed"),
            SparkRole::Rerank => (&self.spark_rerank_model, "rerank"),
        };
        if set.trim().is_empty() {
            default.into()
        } else {
            set.trim().into()
        }
    }

    /// The Spark client, when `SPARK_BASE_URL` and `SPARK_API_KEY` are set (environment or
    /// `.env`), with this setting's parallel limit.
    pub fn spark_client(&self) -> Option<spark::SparkClient> {
        spark::SparkConfig::discover().map(|c| {
            spark::SparkClient::new(
                c.with_parallel(self.spark_max_parallel)
                    .with_reasoning(self.spark_reasoning),
            )
        })
    }

    /// Read the `[assistant]` table of a settings file (defaults when absent) and the Claude
    /// key from the Keychain. A file that never chose a provider gets Spark when Spark is
    /// configured on this computer; a chosen provider is never changed.
    pub fn load(path: &std::path::Path) -> AiSettings {
        let mut s = Self::load_with(path, &secrets::Keychain);
        if !provider_is_saved(path) && spark::SparkConfig::present() {
            s.provider = ProviderKind::Spark;
        }
        s
    }

    /// [`AiSettings::load`] with a chosen key store. A plain-text key left in the file by an
    /// older version is moved into the store and removed from the file.
    pub fn load_with(path: &std::path::Path, store: &dyn secrets::SecretStore) -> AiSettings {
        let mut s: AiSettings = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.parse::<toml::Table>().ok())
            .and_then(|t| t.get("assistant").cloned())
            .and_then(|v| v.try_into().ok())
            .unwrap_or_default();
        if !s.claude_api_key.is_empty() {
            match store.set(&s.claude_api_key) {
                // `save` never writes the key, so this rewrite drops it from the file.
                Ok(()) => {
                    if let Err(e) = s.save(path) {
                        eprintln!("assistant settings: could not rewrite {path:?}: {e:#}");
                    }
                }
                Err(e) => eprintln!(
                    "assistant settings: could not move the Claude key to the protected key store ({e:#}); it stays in {path:?}"
                ),
            }
            return s;
        }
        if let Ok(Some(k)) = store.get() {
            s.claude_api_key = k;
        }
        s
    }

    /// Write the `[assistant]` table, keeping whatever else the file holds.
    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        let mut table = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.parse::<toml::Table>().ok())
            .unwrap_or_default();
        table.insert("assistant".into(), toml::Value::try_from(self)?);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Write beside the file, then rename over it: a crash never leaves half a settings file.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string(&table)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

fn provider_is_saved(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
        .and_then(|t| t.get("assistant").and_then(|a| a.get("provider").cloned()))
        .is_some()
}
