//! Promoted sliders (PRD FR-G7): node parameters lifted into the Simple view and the project
//! sliders panel, sorted into sections.

use crate::graph::{Graph, NodeId};
use crate::node::Registry;
use crate::schema::{ParamKind, Unit};
use serde::{Deserialize, Serialize};

/// Where a promoted slider is listed. Pattern (the random-seed sliders) sits on top; the others
/// are collapsible sections in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Pattern,
    Shape,
    Erosion,
    Water,
    Surface,
}

impl Section {
    pub const ALL: [Section; 5] = [
        Section::Pattern,
        Section::Shape,
        Section::Erosion,
        Section::Water,
        Section::Surface,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Section::Pattern => "Pattern",
            Section::Shape => "Shape",
            Section::Erosion => "Erosion",
            Section::Water => "Water",
            Section::Surface => "Surface",
        }
    }

    /// The section a parameter belongs to when none is chosen: seeds are Pattern, otherwise the
    /// node type decides.
    pub fn derive(type_id: &str, seed: bool) -> Section {
        if seed {
            return Section::Pattern;
        }
        match type_id {
            "erosion" | "thermal_erode" | "hydraulic_erode" | "landscape_erosion"
            | "surface_erosion" => Section::Erosion,
            "rivers" | "sea" | "fill_sinks" | "flow_wetness" => Section::Water,
            "surface_colour" | "splat_mixer" | "gradient_map" | "hillshade" => Section::Surface,
            _ => Section::Shape,
        }
    }
}

/// A parameter promoted to the Simple view (PRD FR-G7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Promoted {
    pub node: NodeId,
    pub param: String,
    pub label: String,
    pub min: f32,
    pub max: f32,
    #[serde(default)]
    pub unit: Unit,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
    /// Chosen section; `None` derives it from the node type (see [`Section::derive`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<Section>,
}

impl Promoted {
    /// The section this slider is listed under in `graph`.
    pub fn resolved_section(&self, graph: &Graph, registry: &Registry) -> Section {
        if let Some(s) = self.section {
            return s;
        }
        let Some(node) = graph.nodes.get(&self.node) else {
            return Section::Shape;
        };
        let seed = registry
            .schema(&node.type_id)
            .and_then(|s| s.param_schema(&self.param))
            .is_some_and(|p| matches!(p.kind, ParamKind::Seed { .. }));
        Section::derive(&node.type_id, seed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_derive_from_the_node_type() {
        assert_eq!(Section::derive("fractal_noise", true), Section::Pattern);
        assert_eq!(Section::derive("erosion", true), Section::Pattern);
        for t in [
            "erosion",
            "thermal_erode",
            "hydraulic_erode",
            "landscape_erosion",
            "surface_erosion",
        ] {
            assert_eq!(Section::derive(t, false), Section::Erosion, "{t}");
        }
        for t in ["rivers", "sea", "fill_sinks", "flow_wetness"] {
            assert_eq!(Section::derive(t, false), Section::Water, "{t}");
        }
        for t in ["surface_colour", "splat_mixer", "gradient_map", "hillshade"] {
            assert_eq!(Section::derive(t, false), Section::Surface, "{t}");
        }
        for t in ["mountain", "strata", "blend", "warp", "unknown_type"] {
            assert_eq!(Section::derive(t, false), Section::Shape, "{t}");
        }
    }

    #[test]
    fn section_is_omitted_when_unset_and_round_trips_when_set() {
        let mut p = Promoted {
            node: NodeId(3),
            param: "age".into(),
            label: "Erosion age".into(),
            min: 0.0,
            max: 1.0,
            unit: Unit::Years,
            help: String::new(),
            section: None,
        };
        let s = serde_json::to_string(&p).unwrap();
        assert!(!s.contains("section"), "{s}");
        p.section = Some(Section::Water);
        let s = serde_json::to_string(&p).unwrap();
        assert!(s.contains(r#""section":"water""#), "{s}");
        assert_eq!(serde_json::from_str::<Promoted>(&s).unwrap(), p);
    }
}
