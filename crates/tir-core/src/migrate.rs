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

/// Hydraulic Erode once took `rain` as a 0..1 strength (default 0.3); it now takes `rainfall`
/// in millimetres a year (default 1000). The old default maps onto the new one and the rest
/// in proportion ([`HYDRAULIC_RAIN_MM`] per unit of the old strength). Params already saved in
/// the new form win over `rain`.
pub fn hydraulic_rain(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(r) = p.remove("rain") {
        p.entry("rainfall".into())
            .or_insert(ParamValue::Float(r.as_f32() * HYDRAULIC_RAIN_MM));
    }
    p
}

/// Millimetres a year of rainfall per unit of Hydraulic Erode's old `rain` strength.
pub const HYDRAULIC_RAIN_MM: f32 = 1000.0 / 0.3;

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
        let Some(schema) = graph
            .nodes
            .get(&pr.node)
            .and_then(|n| registry.schema(&n.type_id))
        else {
            continue;
        };
        if let Some(r) = schema.migrate_slider_for(&pr.param) {
            pr.param = r.param.into();
            pr.min = r.offset + pr.min * r.scale;
            pr.max = r.offset + pr.max * r.scale;
            if let Some(u) = r.unit {
                pr.unit = u;
            }
        }
    }
}

/// Where a Rivers slider on the old `width` goes.
pub fn rivers_width_slider(old: &str) -> Option<crate::schema::SliderRename> {
    (old == "width").then(|| crate::schema::SliderRename::renamed(RIVERS_WIDTH_SLIDER))
}

/// Where a Hydraulic Erode slider on the old `rain` goes: rainfall, its range scaled to mm a year.
pub fn hydraulic_rain_slider(old: &str) -> Option<crate::schema::SliderRename> {
    (old == "rain").then_some(crate::schema::SliderRename {
        param: "rainfall",
        scale: HYDRAULIC_RAIN_MM,
        offset: 0.0,
        unit: Some(crate::schema::Unit::MillimetresPerYear),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{CookCtx, CookError, NodeImpl};
    use crate::schema::NodeSchema;

    /// A node of the given type id carrying the real slider hook.
    struct Stub(NodeSchema);
    impl NodeImpl for Stub {
        fn schema(&self) -> &NodeSchema {
            &self.0
        }
        fn cook(
            &self,
            _: &CookCtx,
            _: &[Option<crate::field::Value>],
            _: &Params,
        ) -> Result<Vec<crate::field::Value>, CookError> {
            Ok(vec![])
        }
    }

    #[test]
    fn hydraulic_rain_strength_becomes_rainfall_and_its_slider_follows() {
        let mut g = Graph::new();
        let mut old = Params::new();
        old.insert("rain".into(), ParamValue::Float(0.3));
        let id = g.add_node("hydraulic_erode", old, [0.0, 0.0]);
        let mut sliders = vec![Promoted {
            node: id,
            param: "rain".into(),
            label: "Rain".into(),
            min: 0.0,
            max: 1.0,
            unit: crate::schema::Unit::Ratio,
            help: String::new(),
            section: None,
        }];
        // The slider follows the node's own slider hook (tir-nodes registers the real node).
        let mut reg = Registry::new();
        reg.register(Stub(
            NodeSchema::new("hydraulic_erode", "H", "Erode", "stub")
                .migrate(hydraulic_rain)
                .migrate_slider(hydraulic_rain_slider),
        ));
        project(&mut g, &mut sliders, &reg);
        let p = &g.nodes[&id].params;
        assert!(!p.contains_key("rain"));
        assert!((p["rainfall"].as_f32() - 1000.0).abs() < 1e-2);
        assert_eq!(sliders[0].param, "rainfall");
        assert!((sliders[0].max - HYDRAULIC_RAIN_MM).abs() < 1e-2);
        assert_eq!(sliders[0].unit, crate::schema::Unit::MillimetresPerYear);
        // A node saved in the new form keeps its rainfall.
        let mut newer = Params::new();
        newer.insert("rainfall".into(), ParamValue::Float(250.0));
        newer.insert("rain".into(), ParamValue::Float(1.0));
        assert_eq!(hydraulic_rain(&newer)["rainfall"].as_f32(), 250.0);
    }
}
