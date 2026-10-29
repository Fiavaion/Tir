//! The Tír assistant: turns plain-language requests into graph edits.
//!
//! The model never touches the graph directly. It answers with a short reply plus a list of
//! edits in JSON; `plan` turns those into ordinary `Action`s that go through the same undo
//! stack as a mouse click. Two providers: a local model through Ollama (the default: nothing
//! leaves the machine) and the Claude API (opt-in, needs a key; see PLAN.md amendment A6).

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tir_core::{
    Action, DataKind, Graph, Node, NodeId, ParamKind, ParamValue, PinRef, Registry, Wire,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    #[default]
    Local,
    Claude,
}

/// Saved in `~/Documents/Tir/settings.toml` under `[assistant]`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiSettings {
    pub provider: ProviderKind,
    pub ollama_url: String,
    pub ollama_model: String,
    pub claude_model: String,
    /// Stored locally only; sent only to the Claude API when the Claude provider is chosen.
    pub claude_api_key: String,
}

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings {
            provider: ProviderKind::Local,
            ollama_url: "http://localhost:11434".into(),
            ollama_model: String::new(),
            claude_model: "claude-opus-5-5".into(),
            claude_api_key: String::new(),
        }
    }
}

impl AiSettings {
    /// Read the `[assistant]` table of a settings file; defaults when absent.
    pub fn load(path: &std::path::Path) -> AiSettings {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.parse::<toml::Table>().ok())
            .and_then(|t| t.get("assistant").cloned())
            .and_then(|v| v.try_into().ok())
            .unwrap_or_default()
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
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
}

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
pub struct Reply {
    #[serde(default)]
    pub say: String,
    #[serde(default)]
    pub edits: Vec<Edit>,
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
            .map(|(i, p)| format!("{i}:{}{}", p.name, if p.optional { "?" } else { "" }))
            .collect();
        let outs: Vec<String> = s
            .outputs
            .iter()
            .enumerate()
            .map(|(i, p)| format!("{i}:{}", p.name))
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
                };
                format!("{k}={v}")
            })
            .collect();
        out.push_str(&format!(
            "node {} {}{} {{{}}}\n",
            id.0,
            n.type_id,
            if n.bypass { " (bypassed)" } else { "" },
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
            .map(|(k, v)| {
                let v = match v {
                    ParamValue::Float(x) => serde_json::json!(x),
                    ParamValue::Int(x) => serde_json::json!(x),
                    ParamValue::Bool(x) => serde_json::json!(x),
                    ParamValue::Enum(s) | ParamValue::Text(s) => serde_json::json!(s),
                };
                (k.clone(), v)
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

/// The examples section of the prompt for one request (empty when nothing matches).
pub fn examples_prompt(request: &str) -> String {
    let all = examples();
    let picked = pick_examples(&all, request, 3);
    if picked.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n\nWORKED EXAMPLES (finished scenes from the library: copy their structure and values when the request is similar; node ids here are only for the example)\n",
    );
    for e in picked {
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
Rules: existing nodes are referred to by their numeric id as a string (\"5\"). New nodes get an alias you choose (\"e1\") and may be referred to by it in later edits of the same reply. An input pin holds one wire; wiring to a busy pin replaces the wire. Parameters are world units (metres, degrees, years), never pixels. Only use node types and parameter names from the library. To answer a question without changing anything, return an empty edits list. If the request is impossible with these nodes, say so in \"say\" and return no edits.\n\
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
    fn chat(&self, system: &str, history: &[ChatMessage]) -> Result<String>;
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
    fn chat(&self, system: &str, history: &[ChatMessage]) -> Result<String> {
        let mut messages = vec![serde_json::json!({"role": "system", "content": system})];
        messages.extend(
            history
                .iter()
                .map(|m| serde_json::json!({"role": m.role, "content": m.content})),
        );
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

/// Models available on the local Ollama server.
pub fn ollama_models(url: &str) -> Result<Vec<String>> {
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
                .filter_map(|m| m["name"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default())
}

pub struct Claude {
    pub api_key: String,
    pub model: String,
}

impl Provider for Claude {
    fn name(&self) -> String {
        format!("{} (Claude API)", self.model)
    }
    fn chat(&self, system: &str, history: &[ChatMessage]) -> Result<String> {
        if self.api_key.trim().is_empty() {
            bail!("no Claude API key set (View → Assistant settings)");
        }
        let messages: Vec<_> = history
            .iter()
            .map(|m| serde_json::json!({"role": m.role, "content": m.content}))
            .collect();
        // Structured output pins the reply to the edit-plan schema; thinking stays at its
        // default (adaptive) and effort low keeps the loop snappy.
        let body = serde_json::json!({
            "model": self.model,
            "max_tokens": 8000,
            "system": system,
            "messages": messages,
            "output_config": {
                "effort": "low",
                "format": {
                    "type": "json_schema",
                    "schema": reply_schema()
                }
            }
        });
        let mut resp = ureq::post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2026-10-21")
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(300)))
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

fn reply_schema() -> serde_json::Value {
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
                        "op": {"type": "string", "enum": ["add", "set", "wire", "unwire", "remove", "bypass", "output"]},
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
        }),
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
                if po.kind != pi.kind && !(po.kind == DataKind::Height && pi.kind == DataKind::Mask)
                {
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
                let wires: Vec<Wire> = g
                    .wires
                    .iter()
                    .filter(|w| w.from.node == nid || w.to.node == nid)
                    .cloned()
                    .collect();
                g.wires.retain(|w| w.from.node != nid && w.to.node != nid);
                let n = g.nodes.remove(&nid).unwrap();
                let was_output = g.output == Some(nid);
                if was_output {
                    g.output = None;
                }
                out.actions.push(Action::RemoveNode {
                    node: n,
                    wires,
                    was_output,
                });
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
                    let ok = match from_kind {
                        Some(k) if k == pin.kind => true,
                        Some(DataKind::Height) if pin.kind == DataKind::Mask => true,
                        _ => false,
                    };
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
                .map(|(k, v)| {
                    let v = match v {
                        ParamValue::Float(x) => format!("{x}"),
                        ParamValue::Int(x) => format!("{x}"),
                        ParamValue::Bool(x) => format!("{x}"),
                        ParamValue::Enum(s) | ParamValue::Text(s) => s.clone(),
                    };
                    format!("{k}={v}")
                })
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
            let v = match new {
                ParamValue::Float(x) => format!("{x}"),
                ParamValue::Int(x) => format!("{x}"),
                ParamValue::Bool(x) => format!("{x}"),
                ParamValue::Enum(s) | ParamValue::Text(s) => s.clone(),
            };
            format!("set node {}.{name} = {v}", node.0)
        }
        Action::MoveNode { node, .. } => format!("move node {}", node.0),
        Action::SetBypass { node, new, .. } => {
            format!("{} node {}", if *new { "bypass" } else { "enable" }, node.0)
        }
        Action::SetNote { node, .. } => format!("note on node {}", node.0),
        Action::SetOutput { new, .. } => match new {
            Some(n) => format!("output = node {}", n.0),
            None => "output = none".into(),
        },
    }
}

/// One round trip: build the prompt, ask, parse, plan.
pub fn ask(
    settings: &AiSettings,
    registry: &Registry,
    graph: &Graph,
    extent_m: f32,
    height_range: Option<(f32, f32)>,
    teaching: bool,
    history: &[ChatMessage],
) -> Result<(Reply, Plan)> {
    let p = provider(settings);
    let request = history
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.as_str())
        .unwrap_or("");
    let examples = examples_prompt(request);
    let system = system_prompt_with(registry, graph, extent_m, height_range, teaching, &examples);
    let text = p.chat(&system, history)?;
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
    // One correction round: show the model what went wrong and ask again.
    let mut again = history.to_vec();
    again.push(ChatMessage {
        role: "assistant".into(),
        content: reply
            .as_ref()
            .and_then(|r| serde_json::to_string(r).ok())
            .unwrap_or(text),
    });
    again.push(ChatMessage {
        role: "user".into(),
        content: format!(
            "That plan could not be applied: {err:#}. Reply again with a corrected JSON plan that uses only node types and parameter names from the library."
        ),
    });
    let text = p.chat(&system, &again)?;
    let reply = parse_reply(&text)?;
    let plan = plan(&reply.edits, graph, registry)?;
    Ok((reply, plan))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let back = AiSettings::load(&p);
        assert_eq!(back.ollama_model, "qwen");
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains("mode = \"standard\"")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_a_reply_with_text_around_it() {
        let r = parse_reply("Sure. {\"say\":\"ok\",\"edits\":[{\"op\":\"set\",\"node\":\"3\",\"param\":\"age\",\"value\":5000}]} done").unwrap();
        assert_eq!(r.say, "ok");
        assert_eq!(r.edits.len(), 1);
    }
}
