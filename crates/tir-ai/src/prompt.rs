//! Building the prompt: the node library, the current graph, the worked examples and the
//! system prompt.

use crate::{PlanFormat, graph_reply_for};
use tir_core::{DataKind, Graph, ParamKind, ParamValue, PinRef, Registry};

/// What a pin carries, for the library: nothing for Height (most pins), else its kind.
pub(crate) fn kind_tag(k: DataKind) -> String {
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
                ParamKind::File { .. } => {
                    format!("{}=[a file the student picks; cannot be set]", p.name)
                }
                ParamKind::Strokes => format!("{}=[painted by the student; cannot be set]", p.name),
                ParamKind::Paths => format!("{}=[drawn by the student; cannot be set]", p.name),
                ParamKind::Shapes => format!("{}=[placed by the student; cannot be set]", p.name),
                ParamKind::Sculpt => format!("{}=[sculpted by the student; cannot be set]", p.name),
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
                    // Shapes by count and kind, never coordinates.
                    ParamValue::Shapes(l) => format!("<{}>", l.summary()),
                    // Sculpt strokes by count and tool, never coordinates.
                    ParamValue::Sculpt(l) => format!("<{}>", l.summary()),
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
                    // Paths, shapes and sculpt strokes are placed by the student; a plan
                    // cannot set them, so an example never shows their coordinates.
                    ParamValue::Paths(_) | ParamValue::Shapes(_) | ParamValue::Sculpt(_) => {
                        return None;
                    }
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

/// The examples section in the shape the prompt teaches: for [`PlanFormat::Graph`] each
/// example is the whole-graph reply that builds it (a few-shot answer to copy).
pub fn examples_prompt_for(picked: &[&Example], format: PlanFormat, registry: &Registry) -> String {
    if format != PlanFormat::Graph {
        return examples_prompt(picked);
    }
    if picked.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n\nWORKED EXAMPLES (finished scenes from the library, each as the reply that builds it from an empty project: copy their structure and values when the request is similar)\n",
    );
    for e in picked.iter() {
        out.push_str(&format!(
            "# {} ({} m across): {}\n{}\n",
            e.name,
            e.extent_m,
            e.description,
            graph_reply_for(&e.graph_obj, registry, false)
        ));
    }
    out
}

/// Pins, kinds and the result: rules both reply shapes share.
const WIRING_RULES: &str = "Pins carry Height (untagged in the library), Mask, Colour or Direction; a wire must join pins of the same kind, except that a Height may go into a Mask input (not one tagged Mask only) through a normalize: wire the height into normalize in 0 and its out 1 (the height as a 0–1 mask, lowest black, highest white) into the mask input; a height wired straight into a mask input gets one put in between. A Direction (from a path's out 2) says which way the land runs and goes only into a Direction input. An input pin holds one wire. A blend mixes exactly two heights (inputs a and b; its third input is an optional mask): to combine three shapes, blend two, then blend that result with the third. The output is the final HEIGHT node of the chain, never a colour or sea node: a colour node (surface_colour) and a sea node take the height as their input and feed nothing; the viewport draws them. Every node must feed the output, or feed a colour or sea node that hangs off the output's chain.";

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
    system_prompt_for(
        registry,
        graph,
        extent_m,
        height_range,
        teaching,
        examples,
        PlanFormat::Edits,
    )
}

/// The system prompt teaching one reply shape (`format` is Edits or Graph; Auto counts as
/// Edits). `examples` is the text from [`examples_prompt_for`] in the same format.
pub fn system_prompt_for(
    registry: &Registry,
    graph: &Graph,
    extent_m: f32,
    height_range: Option<(f32, f32)>,
    teaching: bool,
    examples: &str,
    format: PlanFormat,
) -> String {
    let voice = if teaching {
        "The user is a student learning how terrain is made. Explain what your change does and why, in one or two plain sentences. Prefer small, understandable steps."
    } else {
        "The user is an experienced artist. Be brief: say what you changed in one sentence."
    };
    let (shape, current) = if format == PlanFormat::Graph {
        (
            format!(
                "You are the assistant inside Tír, a node-based terrain generator. The user asks for terrain in plain language; you answer with JSON only: the WHOLE graph after your change, in this exact shape:\n\
{{\"say\": \"<short reply>\", \"nodes\": [{{\"id\": \"<id>\", \"type\": \"<node type>\", \"params\": {{\"<name>\": <number|string|bool>}}}}, ...], \"wires\": [{{\"from\": \"<id>.<output name>\", \"to\": \"<id>.<input name>\"}}, ...], \"output\": \"<id>\"}}\n\
Rules: list every node the graph should have. A node already in the CURRENT GRAPH keeps its id (\"5\") and its params unless you list new values; a node you leave out is removed. New nodes get a short id you choose (\"hills\", \"erode\"). Params you leave out stay at their default (shown in the library). Ports are named as in the library (\"erode.flow\" -> \"paint.flow\"); an index (\"erode.1\") also works. {WIRING_RULES} Parameters are world units (metres, degrees, years), never pixels. Only use node types and parameter names from the library. To answer a question without changing anything, return the current graph unchanged. If the request is impossible with these nodes, say so in \"say\" and return the current graph unchanged.\n"
            ),
            if graph.nodes.is_empty() {
                "(empty: {\"nodes\": [], \"wires\": []})\n".to_string()
            } else {
                format!("{}\n", graph_reply_for(graph, registry, true))
            },
        )
    } else {
        (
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
Rules: groups only label nodes for the student (entry is where the land underneath goes in, exit is the group's result); they never change the terrain. Existing nodes are referred to by their numeric id as a string (\"5\"). New nodes get an alias you choose (\"e1\") and may be referred to by it in later edits of the same reply. Wiring to a busy pin replaces the wire. {WIRING_RULES} Parameters are world units (metres, degrees, years), never pixels. Only use node types and parameter names from the library. To answer a question without changing anything, return an empty edits list. If the request is impossible with these nodes, say so in \"say\" and return no edits.\n"
            ),
            graph_prompt(graph),
        )
    };
    format!(
        "{shape}\
Terrain practice: keep the base shape low in detail; erosion (type erosion) is what makes land look real, and fine noise goes after erosion; surface_colour takes the erosion's flow (out 1) and deposit (out 3) pins; rivers go after erosion; strata hardness goes into erosion's hardness input; sea needs a level and the viewport draws it.\n\
{voice}\n\n\
The project is {extent_m} m across.{}\n\n\
NODE LIBRARY\n{}\n\nFIELD GUIDE\n{}{}\n\nCURRENT GRAPH\n{current}",
        match height_range {
            Some((lo, hi)) => format!(
                " The current output ranges from {lo:.0} m to {hi:.0} m; a sea needs a level inside that range to show."
            ),
            None => String::new(),
        },
        library_prompt(registry),
        COOKBOOK,
        examples,
    )
}
