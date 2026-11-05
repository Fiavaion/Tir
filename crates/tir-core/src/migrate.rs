//! Mapping the params of nodes saved by an older Tír onto the current ones. One home: the
//! node schema's `migrate` hook (cook) and project loading (panels, sliders, lessons, undo)
//! both use these, so every reader sees the new names.

use crate::graph::Graph;
use crate::node::Registry;
use crate::promoted::Promoted;
use crate::schema::{ParamValue, Params};

/// Rivers once kept one `width`: the width at the starting catchment, which grew as
/// (area / start area)^0.35 and so reached about five times as much (a hundred times the
/// starting catchment) at the biggest river. Such a node becomes Start width = `width` and
/// Mouth width = five times it, which keeps rivers about as wide as they were; the schema's
/// limits then clamp both. Params already saved in the new form win over `width`.
pub fn rivers_width(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(w) = p.remove("width") {
        let w = w.as_f32();
        p.entry("start_width".into())
            .or_insert(ParamValue::Float(w));
        p.entry("mouth_width".into())
            .or_insert(ParamValue::Float(w * 5.0));
    }
    p
}

/// A promoted slider that drove a Rivers node's old `width` now drives Mouth width: it was
/// the size control for the whole river, and Mouth width is the size that shows.
pub const RIVERS_WIDTH_SLIDER: &str = "mouth_width";

/// Migrate every node's saved params (through its schema's `migrate` hook, so a project opens
/// showing the same values a cook would use) and the promoted sliders that name them, in place.
/// Only what a hook changes is touched: defaults are not filled in, so saved files stay small.
pub fn project(graph: &mut Graph, promoted: &mut [Promoted], registry: &Registry) {
    for n in graph.nodes.values_mut() {
        if let Some(schema) = registry.schema(&n.type_id) {
            n.params = schema.migrate_params(&n.params);
        }
    }
    for pr in promoted.iter_mut() {
        let is_rivers = graph
            .nodes
            .get(&pr.node)
            .is_some_and(|n| n.type_id == "rivers");
        if is_rivers && pr.param == "width" {
            pr.param = RIVERS_WIDTH_SLIDER.into();
        }
    }
}
