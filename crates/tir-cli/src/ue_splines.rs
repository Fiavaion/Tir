//! Which drawn paths a push sends to Unreal as Landscape Splines (see `tir_ue::splines`).

use std::collections::BTreeSet;
use tir_core::{DataKind, Field, Graph, NodeId, PATHS_PARAM, ParamValue, Path, Registry};
use tir_nodes::path::{PATH, Style};

/// The nodes whose outputs reach output 0 of `result` when it cooks. A bypassed node passes
/// on only the input the cook's bypass picks for each output it is read on (the first wired
/// input of that output's kind, or a height for a mask in output 0), so nothing else upstream
/// of it shapes the terrain.
fn shaping(graph: &Graph, reg: &Registry, result: NodeId) -> BTreeSet<NodeId> {
    let mut seen_pins = BTreeSet::new();
    let mut nodes = BTreeSet::new();
    let mut todo = vec![(result, 0u16)];
    while let Some((id, out)) = todo.pop() {
        if !graph.nodes.contains_key(&id) || !seen_pins.insert((id, out)) {
            continue;
        }
        let mut ins: Vec<_> = graph.inputs_of(id).collect();
        ins.sort_by_key(|w| w.to.pin);
        if !graph.is_bypassed(id) {
            nodes.insert(id);
            todo.extend(ins.iter().map(|w| (w.from.node, w.from.pin)));
            continue;
        }
        let kind_of = |n: NodeId, pin: u16| {
            let t = &graph.nodes.get(&n)?.type_id;
            Some(reg.schema(t)?.outputs.get(pin as usize)?.kind)
        };
        let Some(want) = kind_of(id, out) else {
            continue;
        };
        let passed = ins.iter().find(|w| {
            kind_of(w.from.node, w.from.pin).is_some_and(|k| {
                k == want || (out == 0 && want == DataKind::Mask && k == DataKind::Height)
            })
        });
        if let Some(w) = passed {
            todo.push((w.from.node, w.from.pin));
        }
    }
    nodes
}

/// Each drawn path of every Path node that shapes `result`, in graph order, with its id
/// (`n<node>-p<index>`) and its node's style (whose Wander and edge softness the spline takes).
fn wired<'g>(graph: &'g Graph, reg: &Registry, result: NodeId) -> Vec<(String, &'g Path, Style)> {
    let keep = shaping(graph, reg, result);
    let mut out = Vec::new();
    for id in graph.ancestors_topo(result) {
        let n = &graph.nodes[&id];
        if n.type_id != PATH || !keep.contains(&id) {
            continue;
        }
        let Some(list) = n.params.get(PATHS_PARAM).and_then(ParamValue::paths) else {
            continue;
        };
        // Through the schema: a project saved before a style setting existed has none saved.
        let style = Style::from_params(&crate::node_params(reg, n));
        for (i, p) in list.iter().enumerate() {
            out.push((format!("n{}-p{i}", id.0), p, style));
        }
    }
    out
}

/// The wired paths as spline data over the final terrain `height`, sent as a height image
/// `vertices` texels wide, and a warning for each path left out because the push would carry
/// more than [`tir_ue::MAX_SPLINE_POINTS`] control points. Paths with fewer than two distinct
/// points are left out silently.
pub fn wired_paths(
    graph: &Graph,
    reg: &Registry,
    result: NodeId,
    height: &Field,
    vertices: u32,
) -> (Vec<tir_ue::SplinePath>, Vec<String>) {
    let (mut out, mut warnings, mut total) = (Vec::new(), Vec::new(), 0);
    for (id, p, style) in wired(graph, reg, result) {
        let curve = style.curve(p);
        // A wandering path gets control points a sixteenth of a meander apart or closer (a point
        // is kept at the first curve sample past the spacing, so at least eight a meander).
        let spacing = p
            .wander_wavelength(style.wander())
            .map_or(tir_ue::SPLINE_POINT_SPACING_M, |w| {
                (w / 16.0).min(tir_ue::SPLINE_POINT_SPACING_M)
            });
        let Some(s) =
            tir_ue::spline_path(id, &p.name, &curve, spacing, style.edge_m, height, vertices)
        else {
            continue;
        };
        if total + s.points.len() > tir_ue::MAX_SPLINE_POINTS {
            warnings.push(format!(
                "Path {} was not sent as an Unreal spline: the push would carry more than {} \
                 control points.",
                s.name,
                tir_ue::MAX_SPLINE_POINTS
            ));
            continue;
        }
        total += s.points.len();
        out.push(s);
    }
    (out, warnings)
}

/// How many drawn paths a push of `graph` sends as splines (for the Send to Unreal window).
pub fn wired_path_count(graph: &Graph, reg: &Registry) -> usize {
    graph.result_node().map_or(0, |r| {
        wired(graph, reg, r)
            .into_iter()
            .filter(|(_, p, _)| {
                // Two points apart, as `Path::curve` counts them (cheap enough for every frame).
                p.points
                    .windows(2)
                    .any(|w| (w[1].pos[0] - w[0].pos[0]).hypot(w[1].pos[1] - w[0].pos[1]) >= 1e-3)
            })
            .count()
    })
}
