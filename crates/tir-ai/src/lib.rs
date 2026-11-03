//! The Tír assistant: turns plain-language requests into graph edits.
//!
//! The model never touches the graph directly. It answers with a short reply plus a list of
//! edits in JSON; `plan` turns those into ordinary `Action`s that go through the same undo
//! stack as a mouse click. Three providers, chosen in the settings and never swapped for one
//! another automatically: Spark (the college's own inference server, the default when it is
//! configured), a local model through Ollama (nothing leaves the machine), and the Claude API
//! (testing and benchmarking only; needs a key; see PLAN.md amendment A6).

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub mod bench;
pub mod look;
pub mod retrieve;
pub mod spark;

use tir_core::{
    Action, DataKind, Graph, Node, NodeId, ParamKind, ParamValue, PinRef, Registry, Wire,
};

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
#[derive(Clone, Debug, Serialize, Deserialize)]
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
}

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings {
            provider: ProviderKind::Local,
            ollama_url: "http://localhost:11434".into(),
            ollama_model: String::new(),
            claude_model: "claude-opus-5-5".into(),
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
                    "assistant settings: could not move the Claude key to the Keychain ({e:#}); it stays in {path:?}"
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
        std::fs::write(path, toml::to_string(&table)?)?;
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
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .ok_or_else(|| anyhow!("the Ollama address `{url}` must start with http://"))?;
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

/// Storage for the Claude API key, outside the settings file.
pub mod secrets {
    use anyhow::{Result, bail};

    pub trait SecretStore {
        fn get(&self) -> Result<Option<String>>;
        fn set(&self, secret: &str) -> Result<()>;
        fn delete(&self) -> Result<()>;
    }

    const SERVICE: &str = "Tir Claude API key";
    const ACCOUNT: &str = "tir";

    /// The login Keychain, through `/usr/bin/security`. The key goes to the tool on stdin
    /// (its interactive mode), never on the command line where `ps` could see it.
    pub struct Keychain;

    fn security(args: &[&str], stdin: Option<&str>) -> Result<std::process::Output> {
        use std::io::Write;
        use std::process::{Command, Stdio};
        if !cfg!(target_os = "macos") {
            bail!("no Keychain on this system; set ANTHROPIC_API_KEY instead");
        }
        let mut child = Command::new("/usr/bin/security")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(input) = stdin
            && let Some(mut s) = child.stdin.take()
        {
            s.write_all(input.as_bytes())?;
        }
        Ok(child.wait_with_output()?)
    }

    impl SecretStore for Keychain {
        fn get(&self) -> Result<Option<String>> {
            let out = security(
                &["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"],
                None,
            )?;
            if !out.status.success() {
                return Ok(None);
            }
            let k = String::from_utf8_lossy(&out.stdout).trim().to_string();
            Ok((!k.is_empty()).then_some(k))
        }
        fn set(&self, secret: &str) -> Result<()> {
            let secret = secret.trim();
            if secret.is_empty() {
                return self.delete();
            }
            // API keys are letters, digits, '-' and '_'; anything else could break out of
            // the quoted command line `security -i` reads.
            if !secret
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                bail!("that does not look like an API key (letters, digits, - and _ only)");
            }
            let cmd = format!(
                "add-generic-password -U -s \"{SERVICE}\" -a \"{ACCOUNT}\" -w \"{secret}\"\n"
            );
            let out = security(&["-i"], Some(&cmd))?;
            if !out.status.success() || !out.stderr.is_empty() {
                bail!(
                    "Keychain refused the key: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            Ok(())
        }
        fn delete(&self) -> Result<()> {
            // Missing is fine.
            security(
                &["delete-generic-password", "-s", SERVICE, "-a", ACCOUNT],
                None,
            )?;
            Ok(())
        }
    }

    /// In-memory store for tests.
    #[derive(Default)]
    pub struct Memory(pub std::sync::Mutex<Option<String>>);

    impl SecretStore for Memory {
        fn get(&self) -> Result<Option<String>> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn set(&self, secret: &str) -> Result<()> {
            *self.0.lock().unwrap() = Some(secret.to_string());
            Ok(())
        }
        fn delete(&self) -> Result<()> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }
}

/// One edit the model asked for. Node references are either a numeric id from the graph
/// summary ("5") or an alias given to a node added earlier in the same reply ("e1").
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Edit {
    Add {
        id: String,
        #[serde(rename = "type")]
        type_id: String,
        #[serde(default)]
        params: BTreeMap<String, serde_json::Value>,
    },
    Set {
        node: String,
        param: String,
        value: serde_json::Value,
    },
    Wire {
        from: String,
        #[serde(default)]
        out: u16,
        to: String,
        #[serde(default)]
        input: u16,
    },
    Unwire {
        to: String,
        #[serde(default)]
        input: u16,
    },
    Remove {
        node: String,
    },
    Bypass {
        node: String,
        on: bool,
    },
    Output {
        node: String,
    },
    /// Put ungrouped nodes in a named group. `entry` and `exit` are pins ("5.0") on members:
    /// the input the land underneath feeds and the output that is the group's result.
    Group {
        #[serde(default)]
        name: String,
        nodes: Vec<String>,
        #[serde(default)]
        entry: Option<String>,
        #[serde(default)]
        exit: Option<String>,
    },
    /// Ungroup by group id; the nodes stay.
    Ungroup {
        group: serde_json::Value,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
pub struct Reply {
    #[serde(default)]
    pub say: String,
    #[serde(default)]
    pub edits: Vec<Edit>,
}

/// What a pin carries, for the library: nothing for Height (most pins), else its kind.
fn kind_tag(k: DataKind) -> String {
    match k {
        DataKind::Height => String::new(),
        k => format!("({})", k.label()),
    }
}

/// The node library in a compact form the model can plan with.
pub fn library_prompt(registry: &Registry) -> String {
    let mut out = String::new();
    let mut schemas: Vec<_> = registry.schemas().collect();
    schemas.sort_by(|a, b| a.family.cmp(&b.family).then(a.type_id.cmp(&b.type_id)));
    for s in schemas {
        if s.type_id == "note" {
            continue;
        }
        let ins: Vec<String> = s
            .inputs
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let opt = if p.optional { "?" } else { "" };
                let kind = if p.mask_only {
                    "(Mask only)".into()
                } else {
                    kind_tag(p.kind)
                };
                format!("{i}:{}{kind}{opt}", p.name)
            })
            .collect();
        let outs: Vec<String> = s
            .outputs
            .iter()
            .enumerate()
            .map(|(i, p)| format!("{i}:{}{}", p.name, kind_tag(p.kind)))
            .collect();
        let params: Vec<String> = s
            .params
            .iter()
            .map(|p| match &p.kind {
                ParamKind::Float {
                    min, max, default, ..
                } => {
                    format!("{}={default} [{min}..{max} {:?}]", p.name, p.unit)
                }
                ParamKind::Int { min, max, default } => {
                    format!("{}={default} [{min}..{max}]", p.name)
                }
                ParamKind::Bool { default } => format!("{}={default}", p.name),
                ParamKind::Enum { options, default } => {
                    format!("{}={} [{}]", p.name, options[*default], options.join("|"))
                }
                ParamKind::Seed { default } => format!("{}={default} [seed]", p.name),
                ParamKind::Text { default } => format!("{}=\"{default}\"", p.name),
                ParamKind::Strokes => format!("{}=[painted by the student; cannot be set]", p.name),
                ParamKind::Paths => format!("{}=[drawn by the student; cannot be set]", p.name),
            })
            .collect();
        out.push_str(&format!(
            "- {} ({}): {}\n    in [{}] out [{}]\n    params {}\n",
            s.type_id,
            s.family,
            s.help,
            ins.join(", "),
            outs.join(", "),
            params.join("; ")
        ));
    }
    out
}

/// The current graph: one line per node and per wire.
pub fn graph_prompt(graph: &Graph) -> String {
    let mut out = String::new();
    for id in graph.topo_order() {
        let n = &graph.nodes[&id];
        let params: Vec<String> = n
            .params
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    ParamValue::Float(x) => format!("{x}"),
                    ParamValue::Int(x) => format!("{x}"),
                    ParamValue::Bool(x) => format!("{x}"),
                    ParamValue::Enum(s) | ParamValue::Text(s) => format!("{s:?}"),
                    // Strokes are counted, never listed point by point.
                    ParamValue::Strokes(l) => format!("<{}>", l.summary()),
                    // Paths by name and point count, never coordinates.
                    ParamValue::Paths(l) => format!("<{}>", l.summary()),
                };
                format!("{k}={v}")
            })
            .collect();
        // A node in a hidden group cooks as bypassed; a locked one cannot be changed.
        let state = if n.bypass {
            " (bypassed)"
        } else if graph.is_bypassed(id) {
            " (hidden)"
        } else {
            ""
        };
        out.push_str(&format!(
            "node {} {}{}{} {{{}}}\n",
            id.0,
            n.type_id,
            state,
            if graph.is_locked(id) { " (locked)" } else { "" },
            params.join(", ")
        ));
    }
    for w in &graph.wires {
        out.push_str(&format!(
            "wire {}.{} -> {}.{}\n",
            w.from.node.0, w.from.pin, w.to.node.0, w.to.pin
        ));
    }
    match graph.output {
        Some(o) => out.push_str(&format!("output node {}\n", o.0)),
        None => out.push_str("output: none\n"),
    }
    let pin = |p: Option<PinRef>| match p {
        Some(p) => format!("{}.{}", p.node.0, p.pin),
        None => "unset".into(),
    };
    for g in graph.groups.values() {
        let nodes: Vec<String> = g.members.iter().map(|n| n.0.to_string()).collect();
        out.push_str(&format!(
            "group {} {:?}{}{}{} nodes [{}] entry {} exit {}\n",
            g.id.0,
            g.name,
            g.parent
                .map(|p| format!(" inside group {}", p.0))
                .unwrap_or_default(),
            if g.hidden { " (hidden)" } else { "" },
            if g.locked { " (locked)" } else { "" },
            nodes.join(", "),
            pin(g.entry),
            pin(g.exit)
        ));
    }
    out
}

/// The field guide compiled into every prompt: what works, with numbers.
pub const COOKBOOK: &str = include_str!("../../../docs/ai/cookbook.md");

/// A finished scene the model can copy from, in the prompt's compact graph form.
pub struct Example {
    pub name: String,
    pub description: String,
    pub extent_m: f32,
    /// The graph in the prompt's compact form.
    pub graph: String,
    pub graph_obj: Graph,
}

/// The edit list that builds `graph` from an empty project: the reply a model should give to
/// the example's brief. Node ids become aliases `n<id>`.
pub fn edits_for_graph(graph: &Graph) -> Vec<serde_json::Value> {
    let mut edits = Vec::new();
    for id in graph.topo_order() {
        let n = &graph.nodes[&id];
        let params: serde_json::Map<String, serde_json::Value> = n
            .params
            .iter()
            .filter_map(|(k, v)| {
                let v = match v {
                    ParamValue::Float(x) => serde_json::json!(x),
                    ParamValue::Int(x) => serde_json::json!(x),
                    ParamValue::Bool(x) => serde_json::json!(x),
                    ParamValue::Enum(s) | ParamValue::Text(s) => serde_json::json!(s),
                    ParamValue::Strokes(l) => serde_json::to_value(l).unwrap_or_default(),
                    // Paths are drawn by the student; a plan cannot set them, so an example
                    // never shows their coordinates.
                    ParamValue::Paths(_) => return None,
                };
                Some((k.clone(), v))
            })
            .collect();
        edits.push(serde_json::json!({
            "op": "add", "id": format!("n{}", id.0), "type": n.type_id, "params": params
        }));
    }
    for w in &graph.wires {
        edits.push(serde_json::json!({
            "op": "wire", "from": format!("n{}", w.from.node.0), "out": w.from.pin,
            "to": format!("n{}", w.to.node.0), "input": w.to.pin
        }));
    }
    if let Some(o) = graph.output {
        edits.push(serde_json::json!({"op": "output", "node": format!("n{}", o.0)}));
    }
    // Top-level groups only: the edit vocabulary has no nesting.
    for g in graph.groups.values().filter(|g| g.parent.is_none()) {
        let mut e = serde_json::json!({
            "op": "group",
            "name": g.name,
            "nodes": g.members.iter().map(|n| format!("n{}", n.0)).collect::<Vec<_>>(),
        });
        for (key, p) in [("entry", g.entry), ("exit", g.exit)] {
            if let Some(p) = p {
                e[key] = serde_json::json!(format!("n{}.{}", p.node.0, p.pin));
            }
        }
        edits.push(e);
    }
    edits
}

/// Every shipped Scene and Recipe as a worked example.
pub fn examples() -> Vec<Example> {
    let mut out = Vec::new();
    for sc in tir_learn::all_scenes() {
        let Ok(graph) = tir_project::graph_from_toml(sc.graph_toml) else {
            continue;
        };
        let extent = toml::from_str::<tir_project::ProjectMeta>(sc.project_toml)
            .map(|m| m.extent.size_m[0])
            .unwrap_or(6000.0);
        out.push(Example {
            name: sc.name.to_string(),
            description: sc.description.to_string(),
            extent_m: extent,
            graph: graph_prompt(&graph),
            graph_obj: graph,
        });
    }
    for r in tir_learn::all_recipes() {
        let dir = std::env::temp_dir().join(format!("tir-example-{}", r.slug));
        if let Ok(p) = tir_learn::build_recipe(r.slug, &dir) {
            out.push(Example {
                name: r.name.to_string(),
                description: r.description.to_string(),
                extent_m: p.meta.extent.size_m[0],
                graph: graph_prompt(&p.graph),
                graph_obj: p.graph,
            });
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    out
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .map(|w| w.trim_end_matches('s').to_string())
        .collect()
}

/// The `n` examples whose name and description share the most words with `request`
/// (a cheap retrieval with no model involved). Ties keep library order.
pub fn pick_examples<'a>(examples: &'a [Example], request: &str, n: usize) -> Vec<&'a Example> {
    let q = words(request);
    let mut scored: Vec<(usize, &Example)> = examples
        .iter()
        .map(|e| {
            let text = words(&format!("{} {}", e.name, e.description));
            let name = words(&e.name);
            let score = q
                .iter()
                .map(|w| (name.contains(w) as usize) * 3 + (text.contains(w) as usize))
                .sum();
            (score, e)
        })
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().take(n).map(|(_, e)| e).collect()
}

/// The examples section of the prompt (empty when nothing was picked).
pub fn examples_prompt(picked: &[&Example]) -> String {
    if picked.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n\nWORKED EXAMPLES (finished scenes from the library: copy their structure and values when the request is similar; node ids here are only for the example)\n",
    );
    for e in picked.iter() {
        out.push_str(&format!(
            "# {} ({} m across): {}\n{}",
            e.name, e.extent_m, e.description, e.graph
        ));
    }
    out
}

pub fn system_prompt(
    registry: &Registry,
    graph: &Graph,
    extent_m: f32,
    height_range: Option<(f32, f32)>,
    teaching: bool,
) -> String {
    system_prompt_with(registry, graph, extent_m, height_range, teaching, "")
}

/// `examples` is the text from [`examples_prompt`] for the current request.
pub fn system_prompt_with(
    registry: &Registry,
    graph: &Graph,
    extent_m: f32,
    height_range: Option<(f32, f32)>,
    teaching: bool,
    examples: &str,
) -> String {
    let voice = if teaching {
        "The user is a student learning how terrain is made. Explain what each edit does and why, in one or two plain sentences, before listing the edits. Prefer small, understandable steps."
    } else {
        "The user is an experienced artist. Be brief: say what you changed in one sentence."
    };
    format!(
        "You are the assistant inside Tír, a node-based terrain generator. The user asks for terrain changes in plain language; you answer with JSON only, in this exact shape:\n\
{{\"say\": \"<short reply>\", \"edits\": [ ... ]}}\n\
Each edit is one of:\n\
  {{\"op\":\"add\",\"id\":\"<alias>\",\"type\":\"<node type>\",\"params\":{{...}}}}\n\
  {{\"op\":\"set\",\"node\":\"<id or alias>\",\"param\":\"<name>\",\"value\":<number|string|bool>}}\n\
  {{\"op\":\"wire\",\"from\":\"<id or alias>\",\"out\":<pin index>,\"to\":\"<id or alias>\",\"input\":<pin index>}}\n\
  {{\"op\":\"unwire\",\"to\":\"<id or alias>\",\"input\":<pin index>}}\n\
  {{\"op\":\"remove\",\"node\":\"<id or alias>\"}}\n\
  {{\"op\":\"bypass\",\"node\":\"<id or alias>\",\"on\":true|false}}\n\
  {{\"op\":\"output\",\"node\":\"<id or alias>\"}}\n\
  {{\"op\":\"group\",\"name\":\"<name>\",\"nodes\":[\"<id or alias>\", ...],\"entry\":\"<id>.<input pin>\",\"exit\":\"<id>.<output pin>\"}}\n\
  {{\"op\":\"ungroup\",\"group\":<group id>}}\n\
Rules: groups only label nodes for the student (entry is where the land underneath goes in, exit is the group's result); they never change the terrain. Existing nodes are referred to by their numeric id as a string (\"5\"). New nodes get an alias you choose (\"e1\") and may be referred to by it in later edits of the same reply. An input pin holds one wire; wiring to a busy pin replaces the wire. Pins carry Height (untagged in the library), Mask, Colour or Direction; a wire must join pins of the same kind, except that a Height may go into a Mask input (not one tagged Mask only). A Direction (from a path's out 2) says which way the land runs and goes only into a Direction input. Parameters are world units (metres, degrees, years), never pixels. Only use node types and parameter names from the library. To answer a question without changing anything, return an empty edits list. If the request is impossible with these nodes, say so in \"say\" and return no edits.\n\
Terrain practice: keep the base shape low in detail; erosion (type erosion) is what makes land look real, and fine noise goes after erosion; surface_colour takes the erosion's flow (out 1) and deposit (out 3) pins; rivers go after erosion; strata hardness goes into erosion's hardness input; sea needs a level and the viewport draws it.\n\
{voice}\n\n\
The project is {extent_m} m across.{}\n\n\
NODE LIBRARY\n{}\n\nFIELD GUIDE\n{}{}\n\nCURRENT GRAPH\n{}",
        match height_range {
            Some((lo, hi)) => format!(
                " The current output ranges from {lo:.0} m to {hi:.0} m; a sea needs a level inside that range to show."
            ),
            None => String::new(),
        },
        library_prompt(registry),
        COOKBOOK,
        examples,
        graph_prompt(graph)
    )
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
        let resp: serde_json::Value = ureq::post(&url)
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(600)))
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
    let v: serde_json::Value = ureq::get(&u)
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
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
        let mut resp = ureq::post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2026-10-21")
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(300)))
            // ureq is built with native-tls only; without this an https call panics.
            // Its default roots are the bundled WebPKI set, which is not compiled in,
            // so trust the operating system's certificate store instead.
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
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
fn claude_message(m: &ChatMessage) -> serde_json::Value {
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

pub fn reply_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["say", "edits"],
        "properties": {
            "say": {"type": "string"},
            "edits": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["op"],
                    "properties": {
                        "op": {"type": "string", "enum": ["add", "set", "wire", "unwire", "remove", "bypass", "output", "group", "ungroup"]},
                        "name": {"type": "string"},
                        "nodes": {"type": "array", "items": {"type": "string"}},
                        "entry": {"type": "string"},
                        "exit": {"type": "string"},
                        "group": {},
                        "id": {"type": "string"},
                        "type": {"type": "string"},
                        "params": {"type": "object", "additionalProperties": true},
                        "node": {"type": "string"},
                        "param": {"type": "string"},
                        "value": {},
                        "from": {"type": "string"},
                        "out": {"type": "integer"},
                        "to": {"type": "string"},
                        "input": {"type": "integer"},
                        "on": {"type": "boolean"}
                    }
                }
            }
        }
    })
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

/// Parse the model's text into a reply. Tolerates text around the JSON object.
pub fn parse_reply(text: &str) -> Result<Reply> {
    if let Ok(r) = serde_json::from_str::<Reply>(text) {
        return Ok(r);
    }
    let start = text
        .find('{')
        .ok_or_else(|| anyhow!("no JSON in reply: {text}"))?;
    let end = text
        .rfind('}')
        .ok_or_else(|| anyhow!("no JSON in reply: {text}"))?;
    serde_json::from_str::<Reply>(&text[start..=end])
        .with_context(|| format!("reply was not an edit plan: {text}"))
}

/// A planned change: the actions to apply plus the words for the log.
#[derive(Debug, Default)]
pub struct Plan {
    pub actions: Vec<Action>,
    pub warnings: Vec<String>,
}

fn json_to_param(kind: &ParamKind, v: &serde_json::Value) -> Option<ParamValue> {
    match kind {
        ParamKind::Float { .. } => v.as_f64().map(|x| ParamValue::Float(x as f32)),
        ParamKind::Int { .. } | ParamKind::Seed { .. } => v
            .as_i64()
            .or_else(|| v.as_f64().map(|x| x.round() as i64))
            .map(|x| ParamValue::Int(x as i32)),
        ParamKind::Bool { .. } => v.as_bool().map(ParamValue::Bool),
        ParamKind::Enum { options, .. } => v.as_str().and_then(|s| {
            options
                .iter()
                .find(|o| o.eq_ignore_ascii_case(s))
                .map(|o| ParamValue::Enum(o.clone()))
        }),
        ParamKind::Text { .. } => v.as_str().map(|s| ParamValue::Text(s.to_string())),
        // Painting and drawing paths are done by hand in the viewport.
        ParamKind::Strokes | ParamKind::Paths => None,
    }
}

/// Checks that a valid plan still makes sense for this terrain, so the correction round can
/// catch the common misses (a sea or lake level outside the height range floods nothing or
/// everything).
fn sanity(plan: &Plan, height_range: Option<(f32, f32)>) -> Result<()> {
    let Some((lo, hi)) = height_range else {
        return Ok(());
    };
    for a in &plan.actions {
        let (type_id, level) = match a {
            Action::AddNode { node } if node.type_id == "sea" => (
                node.type_id.clone(),
                node.params.get("level").and_then(|v| match v {
                    ParamValue::Float(x) => Some(*x),
                    _ => None,
                }),
            ),
            Action::SetParam { name, new, .. } if name == "level" => (
                "sea".to_string(),
                match new {
                    ParamValue::Float(x) => Some(*x),
                    _ => None,
                },
            ),
            _ => continue,
        };
        if let Some(level) = level
            && (level <= lo || level >= hi)
        {
            bail!(
                "{type_id} level {level:.0} m is outside the terrain's range ({lo:.0} m to {hi:.0} m): it would flood nothing or everything. Pick a level inside the range."
            );
        }
    }
    Ok(())
}

/// Turn edits into actions against `graph`. Aliases from `add` edits resolve within the plan;
/// the graph itself is not modified (a scratch copy tracks ids and wires).
pub fn plan(edits: &[Edit], graph: &Graph, registry: &Registry) -> Result<Plan> {
    let mut g = graph.clone();
    let mut aliases: BTreeMap<String, NodeId> = BTreeMap::new();
    let mut out = Plan::default();
    let resolve = |s: &str, aliases: &BTreeMap<String, NodeId>, g: &Graph| -> Result<NodeId> {
        // Models write "e1", "e1.0" (with a pin), "node 5", "n5" or "#5": accept all of them.
        let key = s.trim();
        let key = match key.rsplit_once('.') {
            Some((a, b)) if !a.is_empty() && b.chars().all(|c| c.is_ascii_digit()) => a,
            _ => key,
        };
        if let Some(id) = aliases.get(key) {
            return Ok(*id);
        }
        let digits = key.trim_start_matches(|c: char| !c.is_ascii_digit());
        let n: u64 = digits.parse().map_err(|_| anyhow!("unknown node `{s}`"))?;
        let id = NodeId(n);
        if g.nodes.contains_key(&id) {
            Ok(id)
        } else {
            Err(anyhow!("no node {n} in the graph"))
        }
    };
    let mut cursor = g
        .nodes
        .values()
        .map(|n| n.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    if !cursor.is_finite() {
        cursor = 40.0;
    }
    for e in edits {
        match e {
            Edit::Add {
                id,
                type_id,
                params,
            } => {
                let schema = registry
                    .schema(type_id)
                    .ok_or_else(|| anyhow!("no node type `{type_id}`"))?;
                let mut p = schema.default_params();
                for (k, v) in params {
                    match schema.param_schema(k) {
                        Some(ps) => match json_to_param(&ps.kind, v) {
                            Some(val) => {
                                p.insert(k.clone(), ps.clamp(val));
                            }
                            None => out
                                .warnings
                                .push(format!("{type_id}.{k}: ignored value {v}")),
                        },
                        None => out
                            .warnings
                            .push(format!("{type_id} has no parameter `{k}`")),
                    }
                }
                cursor += 240.0;
                let nid = g.alloc_id();
                let node = Node {
                    id: nid,
                    type_id: type_id.clone(),
                    params: p,
                    pos: [cursor, 120.0],
                    bypass: false,
                    note: String::new(),
                    locked: false,
                    frozen: false,
                };
                g.nodes.insert(nid, node.clone());
                aliases.insert(id.clone(), nid);
                out.actions.push(Action::AddNode { node });
            }
            Edit::Set { node, param, value } => {
                let nid = resolve(node, &aliases, &g)?;
                let n = g.nodes.get(&nid).unwrap();
                let schema = registry.schema(&n.type_id).unwrap();
                let Some(ps) = schema.param_schema(param) else {
                    out.warnings
                        .push(format!("{} has no parameter `{param}`; skipped", n.type_id));
                    continue;
                };
                let Some(val) = json_to_param(&ps.kind, value) else {
                    out.warnings
                        .push(format!("{}.{param}: bad value {value}; skipped", n.type_id));
                    continue;
                };
                let val = ps.clamp(val);
                let old = n.params.get(param).cloned();
                g.nodes
                    .get_mut(&nid)
                    .unwrap()
                    .params
                    .insert(param.clone(), val.clone());
                out.actions.push(Action::SetParam {
                    node: nid,
                    name: param.clone(),
                    old,
                    new: val,
                });
            }
            Edit::Wire {
                from,
                out: o,
                to,
                input,
            } => {
                let a = resolve(from, &aliases, &g)?;
                let b = resolve(to, &aliases, &g)?;
                let sa = registry.schema(&g.nodes[&a].type_id).unwrap();
                let sb = registry.schema(&g.nodes[&b].type_id).unwrap();
                let po = sa
                    .outputs
                    .get(*o as usize)
                    .ok_or_else(|| anyhow!("{} has no output {o}", sa.type_id))?;
                let pi = sb
                    .inputs
                    .get(*input as usize)
                    .ok_or_else(|| anyhow!("{} has no input {input}", sb.type_id))?;
                if !pi.accepts(po.kind) {
                    out.warnings.push(format!(
                        "{}.{} is {:?} but {}.{} wants {:?}",
                        sa.type_id, po.name, po.kind, sb.type_id, pi.name, pi.kind
                    ));
                }
                let wire = Wire {
                    from: PinRef { node: a, pin: *o },
                    to: PinRef {
                        node: b,
                        pin: *input,
                    },
                };
                if let Some(old) = g.wires.iter().find(|w| w.to == wire.to).cloned() {
                    g.wires.retain(|w| w.to != wire.to);
                    out.actions.push(Action::Disconnect { wire: old });
                }
                g.wires.insert(wire);
                out.actions.push(Action::Connect { wire });
            }
            Edit::Unwire { to, input } => {
                let b = resolve(to, &aliases, &g)?;
                let pin = PinRef {
                    node: b,
                    pin: *input,
                };
                if let Some(old) = g.wires.iter().find(|w| w.to == pin).cloned() {
                    g.wires.retain(|w| w.to != pin);
                    out.actions.push(Action::Disconnect { wire: old });
                }
            }
            Edit::Remove { node } => {
                let nid = resolve(node, &aliases, &g)?;
                let a = Action::remove_node(&g, nid).unwrap();
                a.apply(&mut g)?;
                out.actions.push(a);
            }
            Edit::Group {
                name,
                nodes,
                entry,
                exit,
            } => {
                let members = nodes
                    .iter()
                    .map(|n| resolve(n, &aliases, &g))
                    .collect::<Result<Vec<_>>>()?;
                let pin = |s: &Option<String>| -> Result<Option<PinRef>> {
                    let Some(s) = s else { return Ok(None) };
                    let node = resolve(s, &aliases, &g)?;
                    let pin = match s.trim().rsplit_once('.') {
                        Some((_, p)) => p.parse().unwrap_or(0),
                        None => 0,
                    };
                    Ok(Some(PinRef { node, pin }))
                };
                let (entry, exit) = (pin(entry)?, pin(exit)?);
                // Only land enters a group: a Direction or mask input is never its entry.
                let entry = match entry {
                    Some(p) if !tir_core::groups::takes_land(&g, registry, p) => {
                        out.warnings.push(format!(
                            "group {name:?}: input {}.{} is not a Height input, so it cannot be \
                             where the land enters; the group has no entry",
                            p.node.0, p.pin
                        ));
                        None
                    }
                    e => e,
                };
                let mut group = tir_core::Group::new(g.next_group_id(), name, members);
                group.entry = entry;
                group.exit = exit;
                let a = Action::CreateGroup { group };
                a.apply(&mut g)?;
                out.actions.push(a);
            }
            Edit::Ungroup { group } => {
                let id = match group {
                    serde_json::Value::Number(n) => n.as_u64(),
                    serde_json::Value::String(s) => s
                        .trim_start_matches(|c: char| !c.is_ascii_digit())
                        .parse()
                        .ok(),
                    _ => None,
                }
                .ok_or_else(|| anyhow!("unknown group `{group}`"))?;
                let a = tir_core::groups::ungroup(&g, tir_core::GroupId(id))
                    .map_err(|e| anyhow!("group {id}: {e}"))?;
                a.apply(&mut g)?;
                out.actions.push(a);
            }
            Edit::Bypass { node, on } => {
                let nid = resolve(node, &aliases, &g)?;
                let old = g.nodes[&nid].bypass;
                if old != *on {
                    g.nodes.get_mut(&nid).unwrap().bypass = *on;
                    out.actions.push(Action::SetBypass {
                        node: nid,
                        old,
                        new: *on,
                    });
                }
            }
            Edit::Output { node } => {
                let nid = resolve(node, &aliases, &g)?;
                let old = g.output;
                g.output = Some(nid);
                out.actions.push(Action::SetOutput {
                    old,
                    new: Some(nid),
                });
            }
        }
    }
    check_structure(&g, registry)?;
    // Graph lints the edits introduce (ones already there are not the plan's doing).
    let before = tir_core::lint::lint(graph, registry);
    out.warnings.extend(
        tir_core::lint::lint(&g, registry)
            .into_iter()
            .filter(|w| !before.contains(w)),
    );
    Ok(out)
}

/// The graph the plan leaves behind must cook: every required input wired, every wire
/// carrying a kind the input accepts (height into mask is fine; mask or colour into height is
/// not). Errors here feed the correction round.
fn check_structure(g: &Graph, registry: &Registry) -> Result<()> {
    for (id, n) in &g.nodes {
        let Some(schema) = registry.schema(&n.type_id) else {
            continue;
        };
        for (i, pin) in schema.inputs.iter().enumerate() {
            let wire = g.inputs_of(*id).find(|w| w.to.pin as usize == i);
            match wire {
                None if !pin.optional => bail!(
                    "node {} ({}) has nothing wired into its required input {i} `{}`",
                    id.0,
                    n.type_id,
                    pin.name
                ),
                None => {}
                Some(w) => {
                    let from_kind = g
                        .nodes
                        .get(&w.from.node)
                        .and_then(|f| registry.schema(&f.type_id))
                        .and_then(|s| s.outputs.get(w.from.pin as usize))
                        .map(|o| o.kind);
                    let ok = from_kind.is_some_and(|k| pin.accepts(k));
                    if !ok {
                        bail!(
                            "wire {}.{} -> {}.{} carries {:?} but input `{}` of {} needs {:?}",
                            w.from.node.0,
                            w.from.pin,
                            id.0,
                            i,
                            from_kind,
                            pin.name,
                            n.type_id,
                            pin.kind
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

/// Plain words for one action, for the plan list and the log.
pub fn describe(a: &Action) -> String {
    match a {
        Action::AddNode { node } => {
            let params: Vec<String> = node
                .params
                .iter()
                .map(|(k, v)| format!("{k}={}", v.describe()))
                .collect();
            format!(
                "add {} (node {}) {}",
                node.type_id,
                node.id.0,
                params.join(" ")
            )
        }
        Action::RemoveNode { node, .. } => format!("remove {} (node {})", node.type_id, node.id.0),
        Action::Connect { wire } => format!(
            "wire {}.{} → {}.{}",
            wire.from.node.0, wire.from.pin, wire.to.node.0, wire.to.pin
        ),
        Action::Disconnect { wire } => format!(
            "unwire {}.{} → {}.{}",
            wire.from.node.0, wire.from.pin, wire.to.node.0, wire.to.pin
        ),
        Action::SetParam {
            node, name, new, ..
        } => {
            format!("set node {}.{name} = {}", node.0, new.describe())
        }
        Action::MoveNode { node, .. } => format!("move node {}", node.0),
        Action::SetBypass { node, new, .. } => {
            format!("{} node {}", if *new { "bypass" } else { "enable" }, node.0)
        }
        Action::SetNote { node, .. } => format!("note on node {}", node.0),
        Action::SetLocked { node, new, .. } => {
            format!("{} node {}", if *new { "lock" } else { "unlock" }, node.0)
        }
        Action::SetFrozen { node, new, .. } => {
            format!(
                "{} node {}",
                if *new { "freeze" } else { "unfreeze" },
                node.0
            )
        }
        Action::SetOutput { new, .. } => match new {
            Some(n) => format!("output = node {}", n.0),
            None => "output = none".into(),
        },
        Action::Group { label, actions } => format!(
            "{label}: {}",
            actions.iter().map(describe).collect::<Vec<_>>().join("; ")
        ),
        Action::SetPromoted { new, .. } => {
            let sliders: Vec<String> = new
                .iter()
                .map(|p| format!("{} (node {}.{})", p.label, p.node.0, p.param))
                .collect();
            if sliders.is_empty() {
                "sliders: none".into()
            } else {
                format!("sliders: {}", sliders.join(", "))
            }
        }
        Action::CreateGroup { group } => {
            let nodes: Vec<String> = group.members.iter().map(|n| n.0.to_string()).collect();
            format!(
                "group {} \"{}\" (nodes {})",
                group.id.0,
                group.name,
                nodes.join(", ")
            )
        }
        Action::DeleteGroup { group } => format!("ungroup {} \"{}\"", group.id.0, group.name),
        Action::SetGroup { new, .. } => format!(
            "{} {} \"{}\"",
            a.describe().to_lowercase(),
            new.id.0,
            new.name
        ),
        Action::SetMaterials { new, .. } => match new {
            Some(m) => format!(
                "material: {}",
                m.layers
                    .iter()
                    .map(|l| l.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None => "material: none".into(),
        },
        Action::AddStroke { node, .. } | Action::RemoveStroke { node, .. } => {
            format!("{} on node {}", a.describe().to_lowercase(), node.0)
        }
    }
}

/// One planning round against `graph`: ask, parse, plan, and on a plan that fails validation
/// one automatic correction round with the error shown to the model.
pub fn plan_round(
    p: &dyn Provider,
    system: &str,
    registry: &Registry,
    graph: &Graph,
    height_range: Option<(f32, f32)>,
    history: &[ChatMessage],
) -> Result<(Reply, Plan)> {
    let schema = reply_schema();
    let text = p.chat(system, history, &schema)?;
    let (reply, err) = match parse_reply(&text) {
        Ok(r) => match plan(&r.edits, graph, registry).and_then(|pl| {
            sanity(&pl, height_range)?;
            Ok(pl)
        }) {
            Ok(pl) => return Ok((r, pl)),
            Err(e) => (Some(r), e),
        },
        Err(e) => (None, e),
    };
    let mut again = history.to_vec();
    again.push(ChatMessage::assistant(
        reply
            .as_ref()
            .and_then(|r| serde_json::to_string(r).ok())
            .unwrap_or(text),
    ));
    again.push(ChatMessage::user(format!(
        "That plan could not be applied: {err:#}. Reply again with a corrected JSON plan that uses only node types and parameter names from the library."
    )));
    let text = p.chat(system, &again, &schema)?;
    let reply = parse_reply(&text)?;
    let plan = plan(&reply.edits, graph, registry)?;
    Ok((reply, plan))
}

/// The provider that plans, the provider that looks (if any), and whether the planner can
/// take pictures itself, chosen from the settings and what the local server offers.
pub struct Models {
    pub planner: Box<dyn Provider + Send>,
    pub eye: Option<Box<dyn Provider + Send>>,
    pub planner_sees: bool,
    pub embedder: Option<Box<dyn retrieve::Embedder>>,
    pub reranker: Option<Box<dyn retrieve::Reranker>>,
    /// Why looking is off, in plain words.
    pub notes: Vec<String>,
}

/// The vision model to suggest when none is installed.
pub const VISION_PULL: &str = "ollama pull qwen2.5vl:7b";

pub fn choose_models(settings: &AiSettings) -> Models {
    let mut notes = Vec::new();
    // Embeddings always come from the local server (localhost only), whichever provider plans.
    let local = ollama_model_list(&settings.ollama_url);
    let list: &[OllamaModel] = local.as_ref().map(|l| l.as_slice()).unwrap_or(&[]);
    let embedder = if !settings.embed_model.is_empty() {
        list.iter().find(|m| m.name == settings.embed_model)
    } else {
        list.iter().find(|m| m.can("embedding"))
    }
    .map(|m| {
        Box::new(retrieve::OllamaEmbedder {
            url: settings.ollama_url.clone(),
            model: m.name.clone(),
        }) as Box<dyn retrieve::Embedder>
    });
    let (embedder, reranker) = match (&settings.provider, settings.spark_client()) {
        // On Spark the retrieval models are Spark's too (no mixing with a local Ollama).
        (ProviderKind::Spark, Some(client)) => (
            Some(Box::new(spark::SparkEmbedder {
                client: client.clone(),
                model: settings.spark_model(SparkRole::Embed),
            }) as Box<dyn retrieve::Embedder>),
            Some(Box::new(spark::SparkReranker {
                client,
                model: settings.spark_model(SparkRole::Rerank),
            }) as Box<dyn retrieve::Reranker>),
        ),
        (ProviderKind::Spark, None) => (None, None),
        _ => (embedder, None),
    };
    // While a large model is loaded the retrieval models are down: word overlap, said aloud.
    let (embedder, reranker) = if settings.provider == ProviderKind::Spark
        && spark::is_large(&settings.spark_model(SparkRole::Plan))
    {
        notes.push(
            "Spark retrieval (embed/rerank) is unavailable while a large model is loaded, so examples are picked by word overlap."
                .into(),
        );
        (None, None)
    } else {
        (embedder, reranker)
    };
    let planner = provider(settings);
    let (eye, planner_sees): (Option<Box<dyn Provider + Send>>, bool) = match settings.provider {
        ProviderKind::Claude if settings.look => (
            Some(Box::new(Claude {
                api_key: settings.claude_api_key.clone(),
                model: settings.claude_model.clone(),
                effort: settings.claude_effort.clone(),
            })),
            true,
        ),
        ProviderKind::Claude => (None, false),
        ProviderKind::Spark => {
            let plan_model = settings.spark_model(SparkRole::Plan);
            let look_model = settings.spark_model(SparkRole::Look);
            if settings.look && !spark::accepts_images(&look_model) {
                notes.push(format!(
                    "Spark model `{look_model}` cannot look at pictures, so the assistant will not look at the result. Use chat, chat-think or agent for looking."
                ));
                (None, false)
            } else if settings.look {
                (
                    Some(Box::new(spark_provider(settings, SparkRole::Look))),
                    spark::accepts_images(&plan_model),
                )
            } else {
                (None, false)
            }
        }
        ProviderKind::Local => {
            let planner_sees = list
                .iter()
                .any(|m| m.name == settings.ollama_model && m.can("vision"));
            let eye_name = if !settings.vision_model.is_empty() {
                list.iter()
                    .find(|m| m.name == settings.vision_model)
                    .map(|m| m.name.clone())
            } else if planner_sees {
                Some(settings.ollama_model.clone())
            } else {
                list.iter()
                    .find(|m| m.can("vision"))
                    .map(|m| m.name.clone())
            };
            match (settings.look, eye_name) {
                (false, _) => (None, false),
                (true, Some(name)) => (
                    Some(Box::new(Ollama {
                        url: settings.ollama_url.clone(),
                        model: name,
                    })),
                    planner_sees,
                ),
                (true, None) => {
                    notes.push(format!(
                        "No vision model is installed, so the assistant cannot look at the result. `{VISION_PULL}` adds one (about 6 GB)."
                    ));
                    (None, false)
                }
            }
        }
    };
    Models {
        planner,
        eye,
        planner_sees,
        embedder,
        reranker,
        notes,
    }
}

/// Everything about the project one request needs.
pub struct Job<'a> {
    pub registry: &'a Registry,
    pub graph: &'a Graph,
    pub extent_m: f32,
    pub height_range: Option<(f32, f32)>,
    pub teaching: bool,
}

/// The whole request: pick examples (by meaning when a local embedding model exists), plan,
/// and, when a renderer and a vision model are available, look at the result and correct it
/// once. `render` turns a graph into a PNG of the lit terrain; it runs on the caller's
/// (background) thread.
pub fn ask(
    settings: &AiSettings,
    job: &Job,
    history: &[ChatMessage],
    render: Option<&look::Render<'_>>,
) -> Result<look::Outcome> {
    let models = choose_models(settings);
    let request = history
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.as_str())
        .unwrap_or("");
    let t = std::time::Instant::now();
    let all = examples();
    let (picked, how) = retrieve::pick_with(
        &all,
        request,
        3,
        models.embedder.as_deref(),
        models.reranker.as_deref(),
        retrieve::default_cache_dir().as_deref(),
    );
    let examples = examples_prompt(&picked);
    let names = picked
        .iter()
        .map(|e| e.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut notes = models.notes;
    notes.push(match how {
        retrieve::Retrieval::Meaning(m) => format!("examples by meaning ({m}): {names}"),
        retrieve::Retrieval::Words(why) => format!("examples by word overlap ({why}): {names}"),
    });
    let retrieval_s = t.elapsed().as_secs_f32();
    let mut out = look::run(
        models.planner.as_ref(),
        models.eye.as_deref().map(|e| e as &dyn Provider),
        models.planner_sees,
        render,
        job,
        &examples,
        history,
    )?;
    out.timings.insert(0, ("examples".into(), retrieval_s));
    notes.append(&mut out.notes);
    out.notes = notes;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_slider_edits() {
        let p = tir_core::Promoted {
            node: NodeId(4),
            param: "age".into(),
            label: "Erosion age".into(),
            min: 0.0,
            max: 1.0,
            unit: tir_core::Unit::Years,
            help: String::new(),
            section: None,
        };
        let a = Action::SetPromoted {
            old: vec![],
            new: vec![p],
        };
        assert_eq!(describe(&a), "sliders: Erosion age (node 4.age)");
        assert_eq!(describe(&a.invert()), "sliders: none");
    }

    #[test]
    fn a_paint_mask_is_described_by_its_stroke_count_and_cannot_be_painted_by_a_plan() {
        use tir_core::{Falloff, Stroke, StrokeList, StrokeMode};
        let reg = tir_nodes::shared_registry();
        let stroke = |mode| Stroke {
            mode,
            radius_m: 80.0,
            strength: 1.0,
            hardness: 0.2,
            falloff: Falloff::Smooth,
            points: vec![[1234.5, 678.25], [1300.0, 700.0]],
            breaks: vec![],
        };
        let mut g = Graph::new();
        let mut params = reg.schema("paint_mask").unwrap().default_params();
        params.insert(
            "strokes".into(),
            ParamValue::Strokes(StrokeList::new(vec![
                stroke(StrokeMode::Paint),
                stroke(StrokeMode::Paint),
                stroke(StrokeMode::Erase),
            ])),
        );
        let id = g.add_node("paint_mask", params, [0.0, 0.0]);
        let text = graph_prompt(&g);
        assert!(
            text.contains("strokes=<3 strokes (2 paint, 1 erase)>"),
            "{text}"
        );
        assert!(!text.contains("1234.5"), "no points: {text}");
        assert!(library_prompt(&reg).contains("strokes=[painted by the student; cannot be set]"));
        assert_eq!(
            describe(&Action::AddStroke {
                node: id,
                stroke: stroke(StrokeMode::Erase)
            }),
            format!("erase stroke on node {}", id.0)
        );
        // A plan cannot paint: strokes are not a value it can set, so the edit is skipped.
        let r = parse_reply(&format!(
            r#"{{"say":"","edits":[{{"op":"set","node":"{}","param":"strokes","value":[]}}]}}"#,
            id.0
        ))
        .unwrap();
        let p = plan(&r.edits, &g, &reg).unwrap();
        assert!(p.actions.is_empty());
        assert!(
            p.warnings.iter().any(|w| w.contains("strokes")),
            "{:?}",
            p.warnings
        );
    }

    #[test]
    fn a_path_is_described_by_names_and_point_counts_and_cannot_be_drawn_by_a_plan() {
        use tir_core::{PATHS_PARAM, Path, PathList, PathPoint};
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let mut params = reg.schema("path").unwrap().default_params();
        params.insert(
            PATHS_PARAM.into(),
            ParamValue::Paths(PathList::new(vec![
                Path {
                    name: "Main ridge".into(),
                    points: vec![
                        PathPoint::new([1234.5, 678.25], 800.0, 500.0),
                        PathPoint::new([2345.5, 987.75], 800.0, 500.0),
                    ],
                },
                Path::named("Spur"),
            ])),
        );
        let id = g.add_node("path", params, [0.0, 0.0]);
        let text = graph_prompt(&g);
        assert!(
            text.contains("paths=<2 paths (Main ridge: 2 points, Spur: 0 points)>"),
            "{text}"
        );
        assert!(
            !text.contains("1234.5") && !text.contains("678.25"),
            "{text}"
        );
        assert!(library_prompt(&reg).contains("paths=[drawn by the student; cannot be set]"));
        // An example built from the graph never shows the points either.
        let edits = serde_json::to_string(&edits_for_graph(&g)).unwrap();
        assert!(
            !edits.contains("1234.5") && !edits.contains("paths"),
            "{edits}"
        );
        // A plan cannot draw: paths are not a value it can set, so the edit is skipped.
        let r = parse_reply(&format!(
            r#"{{"say":"","edits":[{{"op":"set","node":"{}","param":"paths","value":{{"path":[]}}}}]}}"#,
            id.0
        ))
        .unwrap();
        let p = plan(&r.edits, &g, &reg).unwrap();
        assert!(p.actions.is_empty());
        assert!(
            p.warnings.iter().any(|w| w.contains("paths")),
            "{:?}",
            p.warnings
        );
    }

    #[test]
    fn a_plan_wires_a_direction_only_into_a_direction_input() {
        let reg = tir_nodes::shared_registry();
        let lib = library_prompt(&reg);
        assert!(lib.contains("2:direction(Direction)"), "{lib}");
        assert!(lib.contains("0:direction(Direction)?"), "{lib}");
        assert!(system_prompt(&reg, &Graph::new(), 8000.0, None, true).contains("Direction"));
        let mut g = Graph::new();
        let path = g.add_node(
            "path",
            reg.schema("path").unwrap().default_params(),
            [0.0; 2],
        );
        let reply = |to: &str, input: u16| {
            parse_reply(&format!(
                r#"{{"say":"","edits":[{{"op":"add","id":"n","type":"{to}","params":{{}}}},{{"op":"wire","from":"{}","out":2,"to":"n","input":{input}}}]}}"#,
                path.0
            ))
            .unwrap()
        };
        // Into a noise node's Direction input it plans; into a height input it is refused.
        let ok = plan(&reply("ridged_noise", 0).edits, &g, &reg).unwrap();
        assert!(ok.warnings.is_empty(), "{:?}", ok.warnings);
        let err = plan(&reply("terrace", 0).edits, &g, &reg).unwrap_err();
        assert!(format!("{err}").contains("Direction"), "{err}");
        // A group whose entry the plan puts on that Direction input gets no entry.
        let r = parse_reply(&format!(
            r#"{{"say":"","edits":[{{"op":"add","id":"n","type":"ridged_noise","params":{{}}}},{{"op":"wire","from":"{}","out":2,"to":"n","input":0}},{{"op":"group","name":"R","nodes":["n"],"entry":"n.0","exit":"n.0"}}]}}"#,
            path.0
        ))
        .unwrap();
        let p = plan(&r.edits, &g, &reg).unwrap();
        let group = p
            .actions
            .iter()
            .find_map(|a| match a {
                Action::CreateGroup { group } => Some(group),
                _ => None,
            })
            .unwrap();
        assert_eq!(group.entry, None);
        assert!(group.exit.is_some());
        assert!(
            p.warnings.iter().any(|w| w.contains("not a Height input")),
            "{:?}",
            p.warnings
        );
    }

    /// Rivers' Guide takes a Mask only: the library says so, a path's mask plans, and a height
    /// or a direction into it is refused.
    #[test]
    fn a_plan_wires_only_a_mask_into_the_river_guide() {
        let reg = tir_nodes::shared_registry();
        assert!(library_prompt(&reg).contains("1:guide(Mask only)?"));
        let mut g = Graph::new();
        let path = g.add_node(
            "path",
            reg.schema("path").unwrap().default_params(),
            [0.0; 2],
        );
        let reply = |out: u16| {
            parse_reply(&format!(
                r#"{{"say":"","edits":[{{"op":"add","id":"h","type":"fractal_noise","params":{{}}}},{{"op":"add","id":"r","type":"rivers","params":{{}}}},{{"op":"wire","from":"h","out":0,"to":"r","input":0}},{{"op":"wire","from":"{}","out":{out},"to":"r","input":1}}]}}"#,
                path.0
            ))
            .unwrap()
        };
        let ok = plan(&reply(1).edits, &g, &reg).unwrap();
        assert!(ok.warnings.is_empty(), "{:?}", ok.warnings);
        for out in [0, 2] {
            assert!(plan(&reply(out).edits, &g, &reg).is_err(), "path out {out}");
        }
    }

    #[test]
    fn describes_material_edits() {
        let a = Action::SetMaterials {
            old: None,
            new: Some(tir_core::Materials::starter()),
        };
        assert_eq!(describe(&a), "material: Grass, Rock, Snow");
        assert_eq!(describe(&a.invert()), "material: none");
    }

    #[test]
    fn groups_are_in_the_prompt_the_edits_and_the_plan() {
        let reg = tir_nodes::shared_registry();
        let r = parse_reply(
            r#"{"say":"","edits":[
                {"op":"add","id":"p","type":"plane"},
                {"op":"add","id":"w","type":"warp"},
                {"op":"add","id":"t","type":"terrace"},
                {"op":"wire","from":"p","to":"w"},
                {"op":"wire","from":"w","to":"t"},
                {"op":"group","name":"Steps","nodes":["w","t"],"entry":"w.0","exit":"t.0"}]}"#,
        )
        .unwrap();
        let p = plan(&r.edits, &Graph::new(), &reg).unwrap();
        let mut g = Graph::new();
        for a in &p.actions {
            a.apply(&mut g).unwrap();
        }
        let grp = g.groups.values().next().unwrap().clone();
        assert_eq!(grp.name, "Steps");
        assert_eq!(
            grp.entry,
            Some(PinRef {
                node: NodeId(2),
                pin: 0
            })
        );
        assert_eq!(
            grp.exit,
            Some(PinRef {
                node: NodeId(3),
                pin: 0
            })
        );
        let text = graph_prompt(&g);
        assert!(
            text.contains("group 1 \"Steps\" nodes [2, 3] entry 2.0 exit 3.0"),
            "{text}"
        );
        assert!(!text.contains("(hidden)") && !text.contains("(locked)"));
        // Hidden and locked show in the prompt, on the group and on its nodes.
        let mut shown = g.clone();
        let flags = shown.groups.get_mut(&tir_core::GroupId(1)).unwrap();
        flags.hidden = true;
        flags.locked = true;
        let text = graph_prompt(&shown);
        assert!(
            text.contains("group 1 \"Steps\" (hidden) (locked) nodes"),
            "{text}"
        );
        assert!(text.contains(" (hidden) (locked) {"), "{text}");
        assert_eq!(
            describe(p.actions.last().unwrap()),
            "group 1 \"Steps\" (nodes 2, 3)"
        );
        // The example edits rebuild the same groups.
        let edits: Vec<Edit> = edits_for_graph(&g)
            .into_iter()
            .map(|e| serde_json::from_value(e).unwrap())
            .collect();
        let mut again = Graph::new();
        for a in plan(&edits, &Graph::new(), &reg).unwrap().actions {
            a.apply(&mut again).unwrap();
        }
        assert_eq!(again.groups, g.groups);
        // Removing a member through the assistant keeps the group consistent, and ungroup works.
        let r = parse_reply(
            r#"{"say":"","edits":[{"op":"remove","node":"3"},{"op":"ungroup","group":1}]}"#,
        )
        .unwrap();
        let p = plan(&r.edits, &g, &reg);
        // Terrace was the exit, so the plan's structure check is happy and the group goes.
        let p = p.unwrap();
        match &p.actions[0] {
            Action::RemoveNode { groups, .. } => assert_eq!(groups, &vec![grp.clone()]),
            other => panic!("{other:?}"),
        }
        assert_eq!(describe(&p.actions[1]), "ungroup 1 \"Steps\"");
        let mut renamed = grp.clone();
        renamed.name = "Terraces".into();
        let set = Action::SetGroup {
            old: grp,
            new: renamed,
        };
        assert_eq!(describe(&set), "rename group 1 \"Terraces\"");
    }

    #[test]
    fn plans_add_set_wire_against_a_real_registry() {
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let id = g.alloc_id();
        g.nodes.insert(
            id,
            Node {
                id,
                type_id: "fractal_noise".into(),
                params: reg.schema("fractal_noise").unwrap().default_params(),
                pos: [0.0, 0.0],
                bypass: false,
                note: String::new(),
                locked: false,
                frozen: false,
            },
        );
        let r = parse_reply(
            r#"{"say":"eroding","edits":[
                {"op":"add","id":"e1","type":"erosion","params":{"age":120000,"talus":"40"}},
                {"op":"wire","from":"1","out":0,"to":"e1","input":0},
                {"op":"set","node":"e1","param":"strength","value":9},
                {"op":"output","node":"e1"}]}"#,
        )
        .unwrap();
        let p = plan(&r.edits, &g, &reg).unwrap();
        assert_eq!(p.actions.len(), 4, "{:?}", p.actions);
        assert!(
            matches!(&p.actions[0], Action::AddNode { node } if node.type_id == "erosion" && node.params["age"] == ParamValue::Float(120000.0))
        );
        // "40" is not a number: ignored with a warning, default kept.
        assert_eq!(p.warnings.len(), 1);
        assert!(
            matches!(&p.actions[2], Action::SetParam { new, .. } if *new == ParamValue::Float(1.0))
        );
        assert!(matches!(
            &p.actions[3],
            Action::SetOutput { new: Some(_), .. }
        ));
        // Unknown node type is an error, not a silent skip.
        let bad =
            parse_reply(r#"{"say":"","edits":[{"op":"add","id":"x","type":"volcano_maker"}]}"#)
                .unwrap();
        assert!(plan(&bad.edits, &g, &reg).is_err());
    }

    #[test]
    fn settings_round_trip_keeps_other_keys() {
        let dir = std::env::temp_dir().join(format!("tir-ai-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.toml");
        std::fs::write(&p, "mode = \"standard\"\n").unwrap();
        let s = AiSettings {
            ollama_model: "qwen".into(),
            ..Default::default()
        };
        s.save(&p).unwrap();
        let back = AiSettings::load_with(&p, &secrets::Memory::default());
        assert_eq!(back.ollama_model, "qwen");
        assert!(back.look, "looking defaults to on");
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains("mode = \"standard\"")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn plaintext_key_moves_to_the_store_and_leaves_the_file() {
        let dir = std::env::temp_dir().join(format!("tir-ai-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.toml");
        std::fs::write(
            &p,
            "mode = \"standard\"\n[assistant]\nprovider = \"claude\"\nollama_url = \"http://localhost:11434\"\nollama_model = \"\"\nclaude_model = \"claude-opus-5-5\"\nclaude_api_key = \"sk-ant-test_123\"\n",
        )
        .unwrap();
        use secrets::SecretStore;
        let store = secrets::Memory::default();
        let s = AiSettings::load_with(&p, &store);
        assert_eq!(s.claude_api_key, "sk-ant-test_123");
        assert_eq!(s.provider, ProviderKind::Claude);
        assert_eq!(store.get().unwrap().as_deref(), Some("sk-ant-test_123"));
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("sk-ant"), "key still in the file:\n{text}");
        assert!(text.contains("mode = \"standard\""));
        // Next load reads it from the store; saving never writes it.
        let again = AiSettings::load_with(&p, &store);
        assert_eq!(again.claude_api_key, "sk-ant-test_123");
        again.save(&p).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("sk-ant"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ollama_must_be_on_this_machine() {
        for ok in [
            "http://localhost:11434",
            "http://127.0.0.1:11434/",
            "http://[::1]:11434",
            "https://LOCALHOST",
        ] {
            assert!(check_local_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://192.168.1.20:11434",
            "http://ollama.example.com",
            "http://localhost.evil.com:11434",
            "http://localhost@evil.com",
            "http://127.0.0.1.nip.io",
            "ftp://localhost",
            "localhost:11434",
        ] {
            let e = check_local_url(bad).unwrap_err().to_string();
            assert!(!e.is_empty(), "{bad}");
        }
        // The providers refuse before any request is made.
        let o = Ollama {
            url: "http://10.0.0.5:11434".into(),
            model: "x".into(),
        };
        let err = o
            .chat("s", &[ChatMessage::user("hi")], &reply_schema())
            .unwrap_err()
            .to_string();
        assert!(err.contains("not on this computer"), "{err}");
        assert!(ollama_model_list("http://10.0.0.5:11434").is_err());
    }

    #[test]
    fn claude_messages_carry_images_before_the_text() {
        let m = ChatMessage::user("look").with_png(&[1, 2, 3]);
        let j = claude_message(&m);
        assert_eq!(j["content"][0]["type"], "image");
        assert_eq!(j["content"][0]["source"]["type"], "base64");
        assert_eq!(j["content"][0]["source"]["media_type"], "image/png");
        assert_eq!(j["content"][0]["source"]["data"], "AQID");
        assert_eq!(j["content"][1]["text"], "look");
        assert_eq!(claude_message(&ChatMessage::user("x"))["content"], "x");
    }

    #[test]
    fn parses_a_reply_with_text_around_it() {
        let r = parse_reply("Sure. {\"say\":\"ok\",\"edits\":[{\"op\":\"set\",\"node\":\"3\",\"param\":\"age\",\"value\":5000}]} done").unwrap();
        assert_eq!(r.say, "ok");
        assert_eq!(r.edits.len(), 1);
    }

    /// Scripted model: returns its replies in order (the last one repeats) and counts calls.
    struct Scripted {
        replies: Vec<String>,
        calls: std::sync::Mutex<Vec<Vec<ChatMessage>>>,
    }

    impl Scripted {
        fn new(replies: &[&str]) -> Self {
            Scripted {
                replies: replies.iter().map(|s| s.to_string()).collect(),
                calls: Default::default(),
            }
        }
        fn count(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    impl Provider for Scripted {
        fn chat(
            &self,
            _system: &str,
            history: &[ChatMessage],
            _schema: &serde_json::Value,
        ) -> Result<String> {
            let mut c = self.calls.lock().unwrap();
            let i = c.len().min(self.replies.len() - 1);
            c.push(history.to_vec());
            Ok(self.replies[i].clone())
        }
        fn name(&self) -> String {
            "scripted".into()
        }
    }

    fn one_noise() -> (std::sync::Arc<Registry>, Graph) {
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let id = g.alloc_id();
        g.nodes.insert(
            id,
            Node {
                id,
                type_id: "fractal_noise".into(),
                params: reg.schema("fractal_noise").unwrap().default_params(),
                pos: [0.0, 0.0],
                bypass: false,
                note: String::new(),
                locked: false,
                frozen: false,
            },
        );
        g.output = Some(id);
        (reg, g)
    }

    const SET_HEIGHT: &str =
        r#"{"say":"taller","edits":[{"op":"set","node":"1","param":"height","value":900}]}"#;

    #[test]
    fn correction_runs_at_most_one_extra_round() {
        let (reg, g) = one_noise();
        let job = Job {
            registry: &reg,
            graph: &g,
            extent_m: 4000.0,
            height_range: None,
            teaching: false,
        };
        let planner = Scripted::new(&[SET_HEIGHT]);
        // The eye is never satisfied.
        let eye = Scripted::new(&[
            r#"{"matches":false,"verdict":"the hills are still low","fix":"raise the height"}"#,
        ]);
        let renders = std::sync::Mutex::new(0usize);
        let render = |_: &Graph| -> Result<Vec<u8>> {
            *renders.lock().unwrap() += 1;
            Ok(vec![0x89, b'P', b'N', b'G'])
        };
        let out = look::run(
            &planner,
            Some(&eye),
            true,
            Some(&render),
            &job,
            "",
            &[ChatMessage::user("make the hills taller")],
        )
        .unwrap();
        assert_eq!(planner.count(), 2, "first plan + exactly one correction");
        assert_eq!(
            eye.count(),
            2,
            "look at the first result and at the corrected one"
        );
        // Before-picture for a planner that sees, then one per look.
        assert_eq!(*renders.lock().unwrap(), 3);
        let l = out.look.unwrap();
        assert!(l.corrected && !l.verdict.matches);
        assert_eq!(out.plan.actions.len(), 2, "both rounds' actions, in order");
        // The correction request carried the verdict and the picture.
        let calls = planner.calls.lock().unwrap();
        let last = calls[1].last().unwrap();
        assert!(last.content.contains("the hills are still low"));
        assert_eq!(last.images.len(), 1);
        assert_eq!(
            calls[0][0].images.len(),
            1,
            "planner saw the before picture"
        );
        // Every eye call got exactly one picture.
        assert!(
            eye.calls
                .lock()
                .unwrap()
                .iter()
                .all(|h| h.len() == 1 && h[0].images.len() == 1)
        );
    }

    #[test]
    fn a_good_verdict_needs_no_correction_and_no_eye_means_no_look() {
        let (reg, g) = one_noise();
        let job = Job {
            registry: &reg,
            graph: &g,
            extent_m: 4000.0,
            height_range: None,
            teaching: false,
        };
        let render = |_: &Graph| -> Result<Vec<u8>> { Ok(vec![1]) };
        let planner = Scripted::new(&[SET_HEIGHT]);
        let eye = Scripted::new(&[r#"{"matches":true,"verdict":"taller hills","fix":""}"#]);
        let hist = [ChatMessage::user("taller")];
        let out = look::run(&planner, Some(&eye), false, Some(&render), &job, "", &hist).unwrap();
        assert_eq!((planner.count(), eye.count()), (1, 1));
        assert!(planner.calls.lock().unwrap()[0][0].images.is_empty());
        let l = out.look.unwrap();
        assert!(l.verdict.matches && !l.corrected);
        assert!(look::verdict_line(&l).contains("taller hills"));

        let planner = Scripted::new(&[SET_HEIGHT]);
        let out = look::run(&planner, None, false, Some(&render), &job, "", &hist).unwrap();
        assert!(out.look.is_none());
        assert_eq!(out.plan.actions.len(), 1);

        // A renderer that fails leaves the plan standing with a note.
        let planner = Scripted::new(&[SET_HEIGHT]);
        let eye = Scripted::new(&[r#"{"matches":true,"verdict":"ok","fix":""}"#]);
        let broken = |_: &Graph| -> Result<Vec<u8>> { Err(anyhow!("no GPU")) };
        let out = look::run(&planner, Some(&eye), false, Some(&broken), &job, "", &hist).unwrap();
        assert!(out.look.is_none() && eye.count() == 0);
        assert!(out.notes.iter().any(|n| n.contains("no GPU")));
    }

    #[test]
    fn the_eval_set_parses_and_scores_a_ranking() {
        let cases = retrieve::eval_cases();
        assert!(cases.len() >= 25, "{} cases", cases.len());
        assert!(cases.iter().all(|c| !c.expect.is_empty()));
        let all = vec![
            ex("Glacial Trough", "a u-shaped glacial valley"),
            ex("Caldera", "a collapsed volcano"),
        ];
        let two = [
            retrieve::EvalCase {
                query: "a fjord".into(),
                expect: vec!["Glacial Trough".into()],
            },
            retrieve::EvalCase {
                query: "a crater".into(),
                expect: vec!["Caldera".into()],
            },
            retrieve::EvalCase {
                query: "gone".into(),
                expect: vec!["Not A Scene".into()],
            },
        ];
        let s = retrieve::hit_at(&two, &all, 1, |q| {
            Ok(if q == "a fjord" { vec![0] } else { vec![0, 1] })
        })
        .unwrap();
        assert_eq!((s.hits, s.scored, s.skipped), (1, 2, 1));
        assert_eq!(s.misses[0].0, "a crater");
        assert_eq!(
            retrieve::rank_by_words(&all, "collapsed volcano", 2),
            vec![1]
        );
    }

    struct Reverse;
    impl retrieve::Reranker for Reverse {
        fn rerank(&self, _q: &str, docs: &[String], top_n: usize) -> Result<Vec<usize>> {
            Ok((0..docs.len()).rev().take(top_n).collect())
        }
        fn model(&self) -> String {
            "reverse".into()
        }
    }

    #[test]
    fn rerank_reorders_the_pool_and_the_index_tracks_the_library() {
        let dir = std::env::temp_dir().join(format!("tir-index-{}", std::process::id()));
        let mut all = vec![
            ex("Erg", "an ocean of sand dunes"),
            ex("Icecap", "a frozen glacier plateau"),
            ex("Atoll", "a ring reef around a lagoon"),
        ];
        let e = FakeEmbed {
            calls: Default::default(),
        };
        let first = retrieve::ranked(&all, "sand dunes", &e, Some(&dir)).unwrap()[0].1;
        assert_eq!(all[first].name, "Erg");
        // The reranker sees the embedding order (Erg first) and here reverses it.
        let order =
            retrieve::ranked_reranked(&all, "sand dunes", &e, &Reverse, Some(&dir)).unwrap();
        assert_eq!(order.len(), 3);
        assert_ne!(order[0], first);
        let r = retrieve::build_index(&all, &e, Some(&dir)).unwrap();
        assert_eq!((r.briefs, r.embedded, r.dropped), (3, 0, 0));
        all.remove(1);
        all.push(ex("Caldera", "a collapsed volcano"));
        let r2 = retrieve::build_index(&all, &e, Some(&dir)).unwrap();
        assert_eq!((r2.embedded, r2.dropped), (1, 1));
        assert_ne!(r.library_hash, r2.library_hash);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn spark_models_default_per_feature_and_the_settings_hold_no_key() {
        let mut s = AiSettings::default();
        assert_eq!(s.spark_model(SparkRole::Plan), "chat");
        assert_eq!(s.spark_model(SparkRole::Quick), "chat");
        assert_eq!(s.spark_model(SparkRole::Look), "chat");
        assert_eq!(s.spark_model(SparkRole::Embed), "embed");
        assert_eq!(s.spark_model(SparkRole::Rerank), "rerank");
        s.spark_plan_model = " code ".into();
        s.provider = ProviderKind::Spark;
        assert_eq!(s.spark_model(SparkRole::Plan), "code");
        let text = toml::to_string(&s).unwrap();
        assert!(text.contains("provider = \"spark\""));
        assert!(!text.to_lowercase().contains("api_key"), "{text}");
        let back: AiSettings = toml::from_str(&text).unwrap();
        assert_eq!(back.provider, ProviderKind::Spark);
        assert_eq!(back.spark_max_parallel, 8);
    }

    struct FakeEmbed {
        calls: std::sync::Mutex<usize>,
    }

    impl retrieve::Embedder for FakeEmbed {
        /// Three axes: sand, ice, water.
        fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            *self.calls.lock().unwrap() += 1;
            Ok(texts
                .iter()
                .map(|t| {
                    let t = t.to_lowercase();
                    let has = |ws: &[&str]| ws.iter().filter(|w| t.contains(*w)).count() as f32;
                    vec![
                        has(&["dune", "sand", "desert", "erg"]) + 0.01,
                        has(&["glacier", "ice", "snow", "frozen"]) + 0.01,
                        has(&["sea", "coast", "lagoon", "ocean", "beach"]) + 0.01,
                    ]
                })
                .collect())
        }
        fn model(&self) -> String {
            "fake".into()
        }
    }

    fn ex(name: &str, description: &str) -> Example {
        Example {
            name: name.into(),
            description: description.into(),
            extent_m: 1000.0,
            graph: String::new(),
            graph_obj: Graph::new(),
        }
    }

    #[test]
    fn retrieval_by_meaning_finds_the_nearest_brief_and_caches_it() {
        let all = vec![
            ex("Erg", "an ocean of sand dunes"),
            ex("Icecap", "a frozen glacier plateau"),
            ex("Atoll", "a ring reef around a lagoon"),
        ];
        let dir = std::env::temp_dir().join(format!("tir-ai-emb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let e = FakeEmbed {
            calls: Default::default(),
        };
        // No word in common with "Icecap"/"frozen glacier plateau": word overlap cannot find it.
        let req = "put snow and ice on everything";
        assert!(pick_examples(&all, req, 1).is_empty());
        let got = retrieve::nearest(&all, req, 1, &e, Some(&dir)).unwrap();
        assert_eq!(got[0].name, "Icecap");
        assert_eq!(
            *e.calls.lock().unwrap(),
            2,
            "documents once, then the query"
        );
        // Second request: documents come from the disk cache, only the query is embedded.
        let e2 = FakeEmbed {
            calls: Default::default(),
        };
        let got = retrieve::nearest(&all, "a sandy desert", 2, &e2, Some(&dir)).unwrap();
        assert_eq!(got[0].name, "Erg");
        assert_eq!(*e2.calls.lock().unwrap(), 1);
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .any(|f| f.unwrap().file_name() == "embeddings-fake.json")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn without_ollama_retrieval_falls_back_to_words_and_nothing_looks() {
        let all = vec![ex("Erg Sand Sea", "dunes"), ex("Fjord", "a sea inlet")];
        // Port 9 on this machine: nothing listens, nothing leaves the computer.
        let dead = retrieve::OllamaEmbedder {
            url: "http://127.0.0.1:9".into(),
            model: "nomic-embed-text".into(),
        };
        let (got, how) = retrieve::pick(&all, "a fjord", 1, Some(&dead), None);
        assert_eq!(got[0].name, "Fjord");
        assert!(matches!(how, retrieve::Retrieval::Words(_)));
        let (got, how) = retrieve::pick(&all, "sand", 1, None, None);
        assert_eq!(got[0].name, "Erg Sand Sea");
        assert!(matches!(how, retrieve::Retrieval::Words(_)));

        let s = AiSettings {
            ollama_url: "http://127.0.0.1:9".into(),
            ollama_model: "qwen".into(),
            ..Default::default()
        };
        let m = choose_models(&s);
        assert!(m.eye.is_none() && m.embedder.is_none() && !m.planner_sees);
        assert!(m.notes.iter().any(|n| n.contains(VISION_PULL)));
    }
}
