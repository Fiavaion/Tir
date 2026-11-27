//! Parsing the model's reply: the JSON shapes it answers in (an edit list or a whole graph)
//! and how a reply becomes a list of edits.

use crate::{json_to_param, kind_tag};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tir_core::{Graph, NodeId, ParamValue, Registry};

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

/// The model's answer: either an edit list (`edits`) or the whole graph after the change
/// (`nodes`, `wires`, `output`), which [`reply_edits`] turns into edits.
#[derive(Clone, Debug, Deserialize, Serialize, Default)]
pub struct Reply {
    #[serde(default)]
    pub say: String,
    #[serde(default)]
    pub edits: Vec<Edit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<Vec<PlanNode>>,
    /// `{"from": "id.port", "to": "id.port"}` objects (ports by name or index); also
    /// `["id.port", "id.port"]` pairs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wires: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<serde_json::Value>,
}

/// One node of a whole-graph reply. `id` is an existing node's number ("5") or a new name.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct PlanNode {
    pub id: serde_json::Value,
    #[serde(rename = "type")]
    pub type_id: String,
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
}

fn id_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.trim().to_string(),
        other => other.to_string(),
    }
}

/// Split "id.port" into the id and the port (`None` when no port is given).
fn split_port(s: &str) -> (&str, Option<&str>) {
    match s.trim().rsplit_once('.') {
        Some((a, b)) if !a.is_empty() && !b.is_empty() => (a.trim(), Some(b.trim())),
        _ => (s.trim(), None),
    }
}

/// A port named or numbered in a reply, against a list of pin names.
fn port_index(port: Option<&str>, pins: &[String]) -> Option<u16> {
    let Some(p) = port else { return Some(0) };
    if let Ok(i) = p.parse::<u16>() {
        return ((i as usize) < pins.len() || pins.is_empty()).then_some(i);
    }
    pins.iter()
        .position(|n| n.eq_ignore_ascii_case(p))
        .map(|i| i as u16)
}

pub(crate) fn pin_list(pins: &[tir_core::PinSchema]) -> String {
    pins.iter()
        .enumerate()
        .map(|(i, p)| format!("{i}:{}{}", p.name, kind_tag(p.kind)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The edits a reply asks for against `graph`. A whole-graph reply is diffed against the
/// graph: nodes it leaves out are removed (unless it names none of the existing ones, which
/// reads as "add these"), listed params that differ are set, wires it does not list go and
/// wires it lists are made, and the output is set. Ports may be names or indices. Errors name
/// the wire or node and list the ports that exist.
pub fn reply_edits(reply: &Reply, graph: &Graph, registry: &Registry) -> Result<Vec<Edit>> {
    let Some(nodes) = reply.nodes.as_ref().filter(|n| !n.is_empty()) else {
        return Ok(reply.edits.clone());
    };
    let mut edits = Vec::new();
    // id in the reply -> node type, and whether it is an existing node kept as it is.
    let mut types: BTreeMap<String, String> = BTreeMap::new();
    let mut kept: Vec<NodeId> = Vec::new();
    let mut adds = Vec::new();
    let mut sets = Vec::new();
    for n in nodes {
        let id = id_text(&n.id);
        if id.is_empty() {
            bail!("a node in \"nodes\" has no id (type {})", n.type_id);
        }
        if types.insert(id.clone(), n.type_id.clone()).is_some() {
            bail!("node id `{id}` is used twice in \"nodes\"; give every node its own id");
        }
        let existing = id
            .parse::<u64>()
            .ok()
            .map(NodeId)
            .filter(|nid| graph.nodes.contains_key(nid));
        match existing {
            Some(nid) if graph.nodes[&nid].type_id == n.type_id => {
                kept.push(nid);
                let cur = &graph.nodes[&nid];
                let schema = registry.schema(&cur.type_id);
                for (k, v) in &n.params {
                    let same = schema
                        .and_then(|s| s.param_schema(k))
                        .and_then(|ps| json_to_param(&ps.kind, v).map(|x| ps.clamp(x)))
                        .is_some_and(|x| cur.params.get(k) == Some(&x));
                    if !same {
                        sets.push(Edit::Set {
                            node: id.clone(),
                            param: k.clone(),
                            value: v.clone(),
                        });
                    }
                }
            }
            // A new node, or an existing id given a different type (the old one goes).
            _ => adds.push(Edit::Add {
                id: id.clone(),
                type_id: n.type_id.clone(),
                params: n.params.clone(),
            }),
        }
    }
    let additive = kept.is_empty() && !graph.nodes.is_empty();
    if !additive {
        for id in graph.nodes.keys().filter(|id| !kept.contains(id)) {
            edits.push(Edit::Remove {
                node: id.0.to_string(),
            });
        }
    }
    edits.extend(adds);
    edits.extend(sets);
    // Wires, resolved to pin indices by the node types.
    let schema_of = |id: &str| -> Result<&tir_core::NodeSchema> {
        let t = types.get(id).cloned().or_else(|| {
            // An existing node the reply did not list (additive replies may wire to them).
            id.parse::<u64>()
                .ok()
                .and_then(|n| graph.nodes.get(&NodeId(n)))
                .map(|n| n.type_id.clone())
        });
        let t = t.ok_or_else(|| {
            anyhow!(
                "`{id}` is not one of the nodes in \"nodes\" (ids there: {})",
                types.keys().cloned().collect::<Vec<_>>().join(", ")
            )
        })?;
        registry
            .schema(&t)
            .ok_or_else(|| anyhow!("no node type `{t}` (node `{id}`)"))
    };
    let mut wanted: Vec<(String, u16, String, u16)> = Vec::new();
    for (i, w) in reply.wires.iter().enumerate() {
        let (from, to) = match w {
            serde_json::Value::Array(a) if a.len() == 2 => (id_text(&a[0]), id_text(&a[1])),
            serde_json::Value::Object(o) => {
                let side = |k: &str, port: &str| -> String {
                    let base = o.get(k).map(id_text).unwrap_or_default();
                    match o.get(port) {
                        Some(p) if !base.contains('.') => format!("{base}.{}", id_text(p)),
                        _ => base,
                    }
                };
                (side("from", "out"), side("to", "input"))
            }
            other => bail!(
                "wire {} is not {{\"from\": \"id.port\", \"to\": \"id.port\"}}: {other}",
                i + 1
            ),
        };
        let (fa, fp) = split_port(&from);
        let (ta, tp) = split_port(&to);
        let sf = schema_of(fa).with_context(|| format!("wire {} ({from} -> {to})", i + 1))?;
        let st = schema_of(ta).with_context(|| format!("wire {} ({from} -> {to})", i + 1))?;
        let outs: Vec<String> = sf.outputs.iter().map(|p| p.name.clone()).collect();
        let ins: Vec<String> = st.inputs.iter().map(|p| p.name.clone()).collect();
        let o = port_index(fp, &outs).ok_or_else(|| {
            anyhow!(
                "wire {} ({from} -> {to}): {} `{fa}` has no output `{}`; its outputs are {}",
                i + 1,
                sf.type_id,
                fp.unwrap_or(""),
                pin_list(&sf.outputs)
            )
        })?;
        let input = port_index(tp, &ins).ok_or_else(|| {
            anyhow!(
                "wire {} ({from} -> {to}): {} `{ta}` has no input `{}`; its inputs are {}",
                i + 1,
                st.type_id,
                tp.unwrap_or(""),
                pin_list(&st.inputs)
            )
        })?;
        wanted.push((fa.to_string(), o, ta.to_string(), input));
    }
    // Existing wires between kept nodes that the reply does not list are taken out first.
    for w in &graph.wires {
        if !(kept.contains(&w.from.node) && kept.contains(&w.to.node)) || additive {
            continue;
        }
        let listed = wanted.iter().any(|(f, o, t, i)| {
            *f == w.from.node.0.to_string()
                && *o == w.from.pin
                && *t == w.to.node.0.to_string()
                && *i == w.to.pin
        });
        if !listed {
            edits.push(Edit::Unwire {
                to: w.to.node.0.to_string(),
                input: w.to.pin,
            });
        }
    }
    for (f, o, t, i) in wanted {
        let exists = graph.wires.iter().any(|w| {
            w.from.node.0.to_string() == f
                && w.from.pin == o
                && w.to.node.0.to_string() == t
                && w.to.pin == i
                && kept.contains(&w.from.node)
                && kept.contains(&w.to.node)
        });
        if !exists {
            edits.push(Edit::Wire {
                from: f,
                out: o,
                to: t,
                input: i,
            });
        }
    }
    if let Some(o) = &reply.output {
        let text = id_text(o);
        let (id, _) = split_port(&text);
        if !id.is_empty() {
            edits.push(Edit::Output {
                node: id.to_string(),
            });
        }
    }
    Ok(edits)
}

/// The whole-graph reply that builds `graph` from an empty project: the shape a model should
/// answer with in [`PlanFormat::Graph`]. Node ids become `<type><id>`; parameters at their
/// default are left out (the library gives the defaults), and painted or drawn ones too.
pub fn graph_reply_for(graph: &Graph, registry: &Registry, keep_ids: bool) -> serde_json::Value {
    let label = |id: NodeId| {
        if keep_ids {
            id.0.to_string()
        } else {
            format!("{}{}", graph.nodes[&id].type_id, id.0)
        }
    };
    let mut nodes = Vec::new();
    for id in graph.topo_order() {
        let n = &graph.nodes[&id];
        let defaults = registry
            .schema(&n.type_id)
            .map(|s| s.default_params())
            .unwrap_or_default();
        let params: serde_json::Map<String, serde_json::Value> = n
            .params
            .iter()
            .filter(|(k, v)| defaults.get(*k) != Some(*v))
            .filter_map(|(k, v)| {
                let v = match v {
                    ParamValue::Float(x) => serde_json::json!(x),
                    ParamValue::Int(x) => serde_json::json!(x),
                    ParamValue::Bool(x) => serde_json::json!(x),
                    ParamValue::Enum(s) | ParamValue::Text(s) => serde_json::json!(s),
                    ParamValue::Strokes(_)
                    | ParamValue::Paths(_)
                    | ParamValue::Shapes(_)
                    | ParamValue::Sculpt(_) => {
                        return None;
                    }
                };
                Some((k.clone(), v))
            })
            .collect();
        let mut j = serde_json::json!({"id": label(id), "type": n.type_id});
        if !params.is_empty() {
            j["params"] = serde_json::Value::Object(params);
        }
        nodes.push(j);
    }
    let pin_name = |id: NodeId, pin: u16, out: bool| -> String {
        registry
            .schema(&graph.nodes[&id].type_id)
            .and_then(|s| {
                if out {
                    s.outputs.get(pin as usize)
                } else {
                    s.inputs.get(pin as usize)
                }
            })
            .map(|p| p.name.clone())
            .unwrap_or_else(|| pin.to_string())
    };
    let wires: Vec<serde_json::Value> = graph
        .wires
        .iter()
        .map(|w| {
            serde_json::json!({
                "from": format!("{}.{}", label(w.from.node), pin_name(w.from.node, w.from.pin, true)),
                "to": format!("{}.{}", label(w.to.node), pin_name(w.to.node, w.to.pin, false)),
            })
        })
        .collect();
    let mut out = serde_json::json!({"nodes": nodes, "wires": wires});
    if let Some(o) = graph.output.filter(|o| graph.nodes.contains_key(o)) {
        out["output"] = serde_json::json!(label(o));
    }
    out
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

/// Parse the model's text into a reply. Tolerates text around the JSON object.
pub fn parse_reply(text: &str) -> Result<Reply> {
    let value = match serde_json::from_str::<serde_json::Value>(text) {
        Ok(v) => v,
        Err(_) => {
            let start = text
                .find('{')
                .ok_or_else(|| anyhow!("no JSON in reply: {text}"))?;
            let end = text
                .rfind('}')
                .ok_or_else(|| anyhow!("no JSON in reply: {text}"))?;
            if end < start {
                bail!("no JSON object in reply: {text}");
            }
            serde_json::from_str::<serde_json::Value>(&text[start..=end])
                .with_context(|| format!("reply was not an edit plan: {text}"))?
        }
    };
    serde_json::from_value::<Reply>(lift_graph(value))
        .with_context(|| format!("reply was not an edit plan: {text}"))
}

/// `{"say": …, "graph": {"nodes": …}}` reads as `{"say": …, "nodes": …}`.
fn lift_graph(mut v: serde_json::Value) -> serde_json::Value {
    if let Some(obj) = v.as_object_mut()
        && !obj.contains_key("nodes")
        && let Some(serde_json::Value::Object(g)) = obj.remove("graph")
    {
        for (k, x) in g {
            obj.entry(k).or_insert(x);
        }
    }
    v
}

/// The JSON schema of a whole-graph reply (see [`reply_schema`] for the edit list).
pub fn graph_reply_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["say", "nodes", "wires", "output"],
        "properties": {
            "say": {"type": "string"},
            "nodes": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "type"],
                    "properties": {
                        "id": {"type": "string"},
                        "type": {"type": "string"},
                        "params": {"type": "object", "additionalProperties": true}
                    }
                }
            },
            "wires": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["from", "to"],
                    "properties": {"from": {"type": "string"}, "to": {"type": "string"}}
                }
            },
            "output": {"type": "string"}
        }
    })
}
