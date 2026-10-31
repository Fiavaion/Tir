//! Which drawn paths a push sends to Unreal as Landscape Splines (see `tir_ue::splines`).

use tir_core::{Field, Graph, NodeId, PATHS_PARAM, ParamValue, Path};
use tir_nodes::path::{PATH, Style};

/// Each drawn path of every Path node upstream of `result` that is not bypassed, in graph
/// order, with its id (`n<node>-p<index>`) and its node's edge softness.
fn wired(graph: &Graph, result: NodeId) -> Vec<(String, &Path, f32)> {
    let mut out = Vec::new();
    for id in graph.ancestors_topo(result) {
        let n = &graph.nodes[&id];
        if n.type_id != PATH || graph.is_bypassed(id) {
            continue;
        }
        let Some(list) = n.params.get(PATHS_PARAM).and_then(ParamValue::paths) else {
            continue;
        };
        let falloff = Style::from_params(&n.params).edge_m;
        for (i, p) in list.iter().enumerate() {
            out.push((format!("n{}-p{i}", id.0), p, falloff));
        }
    }
    out
}

/// The wired paths as spline data over the final terrain `height`. Paths with fewer than two
/// distinct points are left out.
pub fn wired_paths(graph: &Graph, result: NodeId, height: &Field) -> Vec<tir_ue::SplinePath> {
    wired(graph, result)
        .into_iter()
        .filter_map(|(id, p, falloff)| tir_ue::spline_path(id, p, falloff, height))
        .collect()
}

/// How many drawn paths a push of `graph` sends as splines (for the Send to Unreal window).
pub fn wired_path_count(graph: &Graph) -> usize {
    graph.result_node().map_or(0, |r| {
        wired(graph, r)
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
