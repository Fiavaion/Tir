//! Paint layers (weightmaps) for Unreal's landscape material, from the graph's surface model
//! (PRD FR-U5). One 8-bit image per layer, the size of the exported heightmap.
//!
//! Where the layers come from, first match wins:
//! 1. a Splat Mixer: its four masks (Grass, Rock, Snow, Sand), already normalised;
//! 2. a Surface Colour: the same model that paints the preview, as seven weight-blended layers,
//!    plus its flow and deposit inputs, when wired, as extra masks;
//! 3. neither: the temperate surface model on the result height.

use anyhow::{Context, Result};
use std::collections::HashMap;
use tir_core::{Engine, Field, Graph, NodeId, PinRef, Value};

pub struct LayerImage {
    pub name: String,
    pub bytes: Vec<u8>,
    pub weight_blend: bool,
}

fn to_bytes(f: &Field) -> Vec<u8> {
    f.data
        .iter()
        .map(|&v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect()
}

/// The surface model node the layers come from: the colour node the build previews if it is
/// one, else the last Splat Mixer or Surface Colour in the graph.
fn surface_node(graph: &Graph, colour_node: Option<NodeId>) -> Option<NodeId> {
    let is_surface = |id: &NodeId| {
        matches!(
            graph.nodes[id].type_id.as_str(),
            "splat_mixer" | "surface_colour"
        )
    };
    colour_node
        .filter(is_surface)
        .or_else(|| graph.topo_order().into_iter().rev().find(is_surface))
}

/// The nodes whose outputs `paint_layers` reads, to be cooked with the build's own request.
pub fn layer_sources(graph: &Graph, colour_node: Option<NodeId>) -> Vec<NodeId> {
    let Some(id) = surface_node(graph, colour_node) else {
        return vec![];
    };
    if graph.nodes[&id].type_id == "splat_mixer" {
        return vec![id];
    }
    (0..5)
        .filter_map(|pin| {
            graph
                .input_wire(PinRef { node: id, pin })
                .map(|w| w.from.node)
        })
        .collect()
}

/// The paint layers for this graph. `cooked` holds the outputs of every node
/// `layer_sources` named; `height` is the result height (used when the graph has no surface
/// model).
pub fn paint_layers(
    graph: &Graph,
    engine: &Engine,
    cooked: &HashMap<NodeId, Vec<Value>>,
    colour_node: Option<NodeId>,
    height: &Field,
) -> Result<Vec<LayerImage>> {
    let mut layers = surface_layers(graph, engine, cooked, colour_node, height)?;
    // A layer that is nowhere would only clutter the landscape's layer list.
    layers.retain(|l| l.bytes.iter().any(|&b| b > 0));
    Ok(layers)
}

/// [`paint_layers`] before empty layers are dropped: the surface model's weight-blended
/// layers, then its extra masks.
pub fn surface_layers(
    graph: &Graph,
    engine: &Engine,
    cooked: &HashMap<NodeId, Vec<Value>>,
    colour_node: Option<NodeId>,
    height: &Field,
) -> Result<Vec<LayerImage>> {
    let cook_input = |node: NodeId, pin: u16| -> Result<Option<std::sync::Arc<Field>>> {
        let Some(w) = graph.input_wire(PinRef { node, pin }) else {
            return Ok(None);
        };
        let v = cooked
            .get(&w.from.node)
            .context("layer input was not cooked")?;
        Ok(v.get(w.from.pin as usize).and_then(|v| v.field()).cloned())
    };
    let named = |names: &[&str], images: Vec<Vec<u8>>| -> Vec<LayerImage> {
        names
            .iter()
            .zip(images)
            .map(|(n, bytes)| LayerImage {
                name: n.to_string(),
                bytes,
                weight_blend: true,
            })
            .collect()
    };
    Ok(match surface_node(graph, colour_node) {
        Some(id) if graph.nodes[&id].type_id == "splat_mixer" => {
            let v = cooked.get(&id).context("splat mixer was not cooked")?;
            let masks: Vec<Vec<u8>> = v
                .iter()
                .skip(1)
                .map(|m| m.field().map(|f| to_bytes(f)).context("splat mask"))
                .collect::<Result<_>>()?;
            named(&["Grass", "Rock", "Snow", "Sand"], masks)
        }
        Some(id) => {
            let node = &graph.nodes[&id];
            let schema = engine
                .registry
                .schema(&node.type_id)
                .context("surface_colour schema")?;
            let params = schema.normalise_params(&node.params);
            let h = cook_input(id, 0)?;
            let h = h.as_deref().unwrap_or(height);
            let masks = [
                cook_input(id, 1)?,
                cook_input(id, 2)?,
                cook_input(id, 3)?,
                cook_input(id, 4)?,
                cook_input(id, 5)?,
                cook_input(id, 6)?,
            ];
            let refs = [0, 1, 2, 3, 4, 5].map(|i| masks[i].as_deref());
            let mut l = named(
                &tir_nodes::colour::SURFACE_LAYERS,
                tir_nodes::colour::surface_layers_for_node(h, &params, refs),
            );
            for (name, m) in [("Flow", &masks[0]), ("Deposit", &masks[1])] {
                if let Some(f) = m {
                    l.push(LayerImage {
                        name: name.into(),
                        bytes: to_bytes(f),
                        weight_blend: false,
                    });
                }
            }
            l
        }
        None => named(
            &tir_nodes::colour::SURFACE_LAYERS,
            tir_nodes::colour::surface_layers(
                height,
                "temperate",
                Some(1.0e9),
                None,
                None,
                None,
                None,
                7,
                1.0,
                None,
            ),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, CookTarget, Extent};

    fn layers_of(graph: &Graph) -> Vec<LayerImage> {
        let engine = crate::make_engine(true);
        let target = CookTarget::square(48, Extent::square(2000.0));
        let out = graph.result_node().unwrap();
        let mut nodes = vec![out];
        nodes.extend(layer_sources(graph, None));
        let (cooked, _) = engine
            .cook_nodes(graph, &nodes, &target, &CancelToken::new(), None)
            .unwrap();
        let h = cooked[&out][0].field().unwrap().clone();
        paint_layers(graph, &engine, &cooked, None, &h).unwrap()
    }

    #[test]
    fn surface_colour_graph_gives_normalised_layers_and_extra_masks() {
        let reg = tir_nodes::registry();
        let mut g = Graph::new();
        let mountain = g.add_node(
            "mountain",
            reg.schema("mountain").unwrap().default_params(),
            [0.0, 0.0],
        );
        let erosion = g.add_node(
            "erosion",
            reg.schema("erosion").unwrap().default_params(),
            [0.0, 0.0],
        );
        let colour = g.add_node(
            "surface_colour",
            reg.schema("surface_colour").unwrap().default_params(),
            [0.0, 0.0],
        );
        let pin = |node, pin| PinRef { node, pin };
        g.connect(pin(mountain, 0), pin(erosion, 0)).unwrap();
        g.connect(pin(erosion, 0), pin(colour, 0)).unwrap();
        // erosion's outputs: height, then its masks; wire the first mask into flow.
        g.connect(pin(erosion, 1), pin(colour, 1)).unwrap();
        g.output = Some(erosion);
        let l = layers_of(&g);
        let names: Vec<&str> = l.iter().map(|l| l.name.as_str()).collect();
        assert!(
            names.contains(&"Grass") && names.contains(&"Flow"),
            "{names:?}"
        );
        assert!(
            !names.contains(&"Snow"),
            "default snow line is no snow: {names:?}"
        );
        let blended: Vec<&LayerImage> = l.iter().filter(|l| l.weight_blend).collect();
        for i in 0..48 * 48 {
            let sum: u32 = blended.iter().map(|l| u32::from(l.bytes[i])).sum();
            assert!((251..=259).contains(&sum), "pixel {i}: {sum}");
        }
    }

    #[test]
    fn graph_without_a_surface_model_still_gets_layers() {
        let reg = tir_nodes::registry();
        let mut g = Graph::new();
        g.add_node(
            "mountain",
            reg.schema("mountain").unwrap().default_params(),
            [0.0, 0.0],
        );
        let l = layers_of(&g);
        assert!(!l.is_empty() && l.iter().all(|l| l.weight_blend));
        assert!(l.iter().all(|l| l.bytes.len() == 48 * 48));
    }
}
