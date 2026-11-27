//! Deterministic repair of a planned graph, before validation and before any correction round.
//!
//! Small models make the same structural slips again and again: the result ends on a colour or
//! sea node, a third height is wired into a two-input Blend (replacing a wire and orphaning a
//! node), a node is left feeding nothing, a Colour is wired into a Height input. Each of these
//! has one obvious fix, so the harness makes it and logs it ("auto-repair: …" in the plan's
//! notes) instead of spending a model round on it. What repair cannot fix goes to the
//! correction round as a precise message (node id, port, expected kind).
//!
//! Every repair only touches what the plan itself added or changed: nodes and wires the user
//! already had are never removed or rewired here.

use anyhow::Result;
use std::collections::BTreeSet;
use tir_core::{
    Action, CancelToken, CookTarget, DataKind, Engine, Extent, Graph, Node, NodeId, PinRef,
    Registry, Wire,
};

/// Prefix of every repair note in [`crate::Plan::warnings`].
pub const NOTE: &str = "auto-repair: ";

/// Below this relief (metres, at the probe resolution) a result counts as flat.
pub const FLAT_RELIEF_M: f32 = 20.0;

/// Resolution of the relief probe: coarse and cheap.
const PROBE_RES: u32 = 65;

/// The input pins of a Blend that mix two heights (`a`, `b`); pin 2 is its optional mask.
const BLEND_PINS: [u16; 2] = [0, 1];

/// A node drawn over the terrain that feeds nothing: a colour (first output is a Colour) or
/// the sea (its output is the water surface, not the ground).
pub fn is_overlay(registry: &Registry, type_id: &str) -> bool {
    type_id == "sea"
        || registry
            .schema(type_id)
            .and_then(|s| s.outputs.first())
            .is_some_and(|o| o.kind == DataKind::Colour)
}

/// A node that cannot be the terrain's result: an overlay, or one whose first output is not
/// a Height (a mask, a direction).
fn not_a_height_result(registry: &Registry, type_id: &str) -> bool {
    is_overlay(registry, type_id)
        || registry
            .schema(type_id)
            .and_then(|s| s.outputs.first())
            .is_some_and(|o| o.kind != DataKind::Height)
}

/// `type#id`, the way notes and errors name a node.
pub fn name(g: &Graph, id: NodeId) -> String {
    match g.nodes.get(&id) {
        Some(n) => format!("{}#{}", n.type_id, id.0),
        None => format!("#{}", id.0),
    }
}

fn out_kind(g: &Graph, registry: &Registry, p: PinRef) -> Option<DataKind> {
    g.nodes
        .get(&p.node)
        .and_then(|n| registry.schema(&n.type_id))
        .and_then(|s| s.outputs.get(p.pin as usize))
        .map(|o| o.kind)
}

/// Nodes that do not feed the result: left over from churn. An overlay that takes the
/// result's chain as input is a legitimate second sink, and so is everything that feeds such
/// an overlay (a slope mask into the colour, a guide into the sea).
pub fn dangling_nodes(
    graph: &Graph,
    result: NodeId,
    is_overlay: impl Fn(&str) -> bool,
) -> Vec<NodeId> {
    let mut kept: BTreeSet<NodeId> = graph.ancestors_topo(result).into_iter().collect();
    let chain = kept.clone();
    for (id, n) in &graph.nodes {
        if is_overlay(&n.type_id) && graph.inputs_of(*id).any(|w| chain.contains(&w.from.node)) {
            kept.extend(graph.ancestors_topo(*id));
        }
    }
    graph
        .nodes
        .keys()
        .filter(|id| !kept.contains(id))
        .copied()
        .collect()
}

/// A wire repair dropped, kept so the structure check can say why an input is empty.
#[derive(Clone, Debug)]
pub struct Dropped {
    pub wire: Wire,
    pub carried: Option<DataKind>,
}

#[derive(Debug, Default)]
pub struct Repairs {
    pub actions: Vec<Action>,
    /// Plain sentences, without the [`NOTE`] prefix.
    pub notes: Vec<String>,
    pub dropped: Vec<Dropped>,
}

impl Repairs {
    fn push(&mut self, g: &mut Graph, a: Action) -> Result<()> {
        a.apply(g).map_err(|e| anyhow::anyhow!("repair: {e}"))?;
        self.actions.push(a);
        Ok(())
    }
}

/// A source the plan displaced from a two-input Blend (a busy pin rewired, or unwired and
/// rewired): `blend` lost `source` from one of its pins.
#[derive(Clone, Copy, Debug)]
pub struct Displaced {
    pub blend: NodeId,
    pub source: PinRef,
}

/// Put back what the plan pushed out of two-input Blends. A displaced source the plan added
/// and that now feeds nothing goes into the Blend's free pin, or, when both pins are taken,
/// into a new Blend with the same settings chained after it (A+B, then +C), which takes over
/// the first Blend's place downstream.
pub fn chain_displaced(
    g: &mut Graph,
    displaced: &[Displaced],
    added: &BTreeSet<NodeId>,
    rep: &mut Repairs,
    cursor: &mut f32,
) -> Result<()> {
    for d in displaced {
        let Some(blend) = g.nodes.get(&d.blend).cloned() else {
            continue;
        };
        let src = d.source.node;
        let orphan = g.nodes.contains_key(&src)
            && added.contains(&src)
            && g.outputs_of(src).next().is_none()
            && g.output != Some(src);
        if !orphan {
            continue;
        }
        if let Some(pin) = BLEND_PINS.iter().copied().find(|p| {
            g.input_wire(PinRef {
                node: d.blend,
                pin: *p,
            })
            .is_none()
        }) {
            let wire = Wire {
                from: d.source,
                to: PinRef { node: d.blend, pin },
            };
            rep.push(g, Action::Connect { wire })?;
            rep.notes.push(format!(
                "{} was pushed out of {} by a later wire; it now goes into the free input {pin}",
                name(g, src),
                name(g, d.blend)
            ));
            continue;
        }
        // Both pins taken: chain a second Blend with the same mode after the first.
        let id = g.alloc_id();
        *cursor += 240.0;
        let node = Node {
            id,
            type_id: blend.type_id.clone(),
            params: blend.params.clone(),
            pos: [*cursor, blend.pos[1] + 160.0],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        };
        rep.push(g, Action::AddNode { node })?;
        let downstream: Vec<Wire> = g.outputs_of(d.blend).copied().collect();
        for w in &downstream {
            rep.push(g, Action::Disconnect { wire: *w })?;
        }
        rep.push(
            g,
            Action::Connect {
                wire: Wire {
                    from: PinRef {
                        node: d.blend,
                        pin: 0,
                    },
                    to: PinRef { node: id, pin: 0 },
                },
            },
        )?;
        rep.push(
            g,
            Action::Connect {
                wire: Wire {
                    from: d.source,
                    to: PinRef { node: id, pin: 1 },
                },
            },
        )?;
        for w in &downstream {
            rep.push(
                g,
                Action::Connect {
                    wire: Wire {
                        from: PinRef { node: id, pin: 0 },
                        to: w.to,
                    },
                },
            )?;
        }
        if g.output == Some(d.blend) {
            rep.push(
                g,
                Action::SetOutput {
                    old: Some(d.blend),
                    new: Some(id),
                },
            )?;
        }
        let mode = blend
            .params
            .get("mode")
            .map(|v| v.describe())
            .unwrap_or_else(|| "?".into());
        rep.notes.push(format!(
            "{} already had two inputs, so {} was chained in through a new {} (mode {mode}) after it",
            name(g, d.blend),
            name(g, src),
            name(g, id)
        ));
    }
    Ok(())
}

/// Graph-level repairs of `g`, the graph a plan leaves behind `before`: drop wires the plan
/// added whose kind the input cannot take, move a result that is not a height to the height
/// that feeds it, and remove nodes the plan added that feed nothing. Applies the repairs to
/// `g` and returns them as actions to append to the plan.
pub fn repair_graph(before: &Graph, g: &mut Graph, registry: &Registry) -> Result<Repairs> {
    let mut rep = Repairs::default();
    let added: BTreeSet<NodeId> = g
        .nodes
        .keys()
        .filter(|id| !before.nodes.contains_key(id))
        .copied()
        .collect();

    // 1. Wires of the wrong kind (a Colour into a Height input): drop them.
    let new_wires: Vec<Wire> = g
        .wires
        .iter()
        .filter(|w| !before.wires.contains(w))
        .copied()
        .collect();
    for w in new_wires {
        let carried = out_kind(g, registry, w.from);
        let to = &g.nodes[&w.to.node];
        let Some(pin) = registry
            .schema(&to.type_id)
            .and_then(|s| s.inputs.get(w.to.pin as usize))
        else {
            continue;
        };
        if carried.is_some_and(|k| pin.accepts(k)) {
            continue;
        }
        let from_pin = g
            .nodes
            .get(&w.from.node)
            .and_then(|n| registry.schema(&n.type_id))
            .and_then(|s| s.outputs.get(w.from.pin as usize))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| w.from.pin.to_string());
        let wants = if pin.mask_only {
            "Mask only".to_string()
        } else {
            pin.kind.label().to_string()
        };
        rep.notes.push(format!(
            "dropped the wire {}.{from_pin} -> {}.{}: it carries {} but input `{}` takes {wants}",
            name(g, w.from.node),
            name(g, w.to.node),
            pin.name,
            carried.map(|k| k.label()).unwrap_or("nothing"),
            pin.name,
        ));
        rep.push(g, Action::Disconnect { wire: w })?;
        rep.dropped.push(Dropped { wire: w, carried });
    }

    // 2. A result that is a colour, a sea or a mask: the result is the height feeding it.
    if let Some(r) = g.result_node()
        && not_a_height_result(registry, &g.nodes[&r].type_id)
        && (added.contains(&r) || g.output != before.output)
    {
        let mut cur = r;
        let mut seen = BTreeSet::new();
        let mut found = None;
        while seen.insert(cur) {
            let Some(w) = g.input_wire(PinRef { node: cur, pin: 0 }) else {
                break;
            };
            if out_kind(g, registry, w.from) != Some(DataKind::Height) {
                break;
            }
            let t = &g.nodes[&w.from.node].type_id;
            if not_a_height_result(registry, t) {
                cur = w.from.node;
                continue;
            }
            found = Some(w.from.node);
            break;
        }
        if let Some(f) = found {
            let what = if g.nodes[&r].type_id == "sea" {
                "draws water over the terrain"
            } else {
                "is not a height"
            };
            rep.notes.push(format!(
                "the result was {}, which {what}; the result is now {}, the height that feeds it ({} stays as what is drawn on the terrain)",
                name(g, r),
                name(g, f),
                name(g, r)
            ));
            let old = g.output;
            rep.push(g, Action::SetOutput { old, new: Some(f) })?;
        }
    }

    // 3. Nodes the plan added that feed nothing.
    if let Some(r) = g.result_node() {
        let gone: Vec<NodeId> = dangling_nodes(g, r, |t| is_overlay(registry, t))
            .into_iter()
            .filter(|id| added.contains(id))
            .collect();
        if !gone.is_empty() {
            rep.notes.push(format!(
                "removed {} node{} that fed nothing: {}",
                gone.len(),
                if gone.len() == 1 { "" } else { "s" },
                gone.iter()
                    .map(|id| name(g, *id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            for id in gone {
                if let Some(a) = Action::remove_node(g, id) {
                    rep.push(g, a)?;
                }
            }
        }
    }
    Ok(rep)
}

/// The relief (max minus min, metres) of `g`'s result, cooked coarsely on the CPU. `Err` with
/// the reason when it cannot be cooked here (a node that needs files, an empty graph).
pub fn relief(g: &Graph, extent_m: f32) -> std::result::Result<f32, String> {
    let result = g.result_node().ok_or("the graph is empty")?;
    let engine = Engine::new(tir_nodes::shared_registry());
    let target = CookTarget::square(PROBE_RES, Extent::square(extent_m.max(1.0)));
    let (values, _) = engine
        .cook(g, result, &target, &CancelToken::new(), None)
        .map_err(|e| format!("{e}"))?;
    let f = values
        .first()
        .and_then(|v| v.field())
        .ok_or("the result is not a height")?;
    let (lo, hi) = f.min_max();
    if (hi - lo).is_finite() {
        Ok(hi - lo)
    } else {
        Err("the result has NaN heights".into())
    }
}

/// Without a cook: true when every source feeding the result is a flat plane.
fn statically_flat(g: &Graph) -> bool {
    let Some(r) = g.result_node() else {
        return false;
    };
    let sources: Vec<NodeId> = g
        .ancestors_topo(r)
        .into_iter()
        .filter(|id| g.inputs_of(*id).next().is_none())
        .collect();
    !sources.is_empty() && sources.iter().all(|id| g.nodes[id].type_id == "plane")
}

/// What shapes the land under the result, for the flat-result message.
fn sources_line(g: &Graph, r: NodeId) -> String {
    let src: Vec<String> = g
        .ancestors_topo(r)
        .into_iter()
        .filter(|id| g.inputs_of(*id).next().is_none())
        .map(|id| {
            let n = &g.nodes[&id];
            let h: Vec<String> = ["height", "rise", "depth"]
                .iter()
                .filter_map(|k| n.params.get(*k).map(|v| format!("{k}={}", v.describe())))
                .collect();
            if h.is_empty() {
                name(g, id)
            } else {
                format!("{} ({})", name(g, id), h.join(", "))
            }
        })
        .collect();
    if src.is_empty() {
        "nothing".into()
    } else {
        src.join(", ")
    }
}

/// An error for the correction round when the plan leaves a flat result, or `None`. A result
/// that was already flat before the plan (`before_relief` under the threshold) is the user's
/// choice and not flagged. When the result cannot be cooked here, a static check stands in.
pub fn flat_error(g: &Graph, extent_m: f32, before_relief: Option<f32>) -> Option<String> {
    if before_relief.is_some_and(|r| r < FLAT_RELIEF_M) {
        return None;
    }
    let r = g.result_node()?;
    let (flat, measured) = match relief(g, extent_m) {
        Ok(m) => (m < FLAT_RELIEF_M, format!("its relief is {m:.1} m")),
        Err(_) => (
            statically_flat(g),
            "it is built only from flat planes".into(),
        ),
    };
    flat.then(|| {
        format!(
            "the result {} is flat: {measured} (needs at least {FLAT_RELIEF_M:.0} m). Its shape comes from {}. Raise the heights or add a shape (mountain, ridged_noise, fractal_noise, crater…) feeding the result, and make the output the final HEIGHT node, not a sea or colour node",
            name(g, r),
            sources_line(g, r)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::ParamValue;

    fn reg() -> std::sync::Arc<Registry> {
        tir_nodes::shared_registry()
    }

    fn add(g: &mut Graph, reg: &Registry, t: &str, params: &[(&str, ParamValue)]) -> NodeId {
        let mut p = reg.schema(t).unwrap().default_params();
        for (k, v) in params {
            p.insert(k.to_string(), v.clone());
        }
        g.add_node(t, p, [0.0; 2])
    }

    fn wire(g: &mut Graph, a: NodeId, ap: u16, b: NodeId, bp: u16) {
        g.connect(PinRef { node: a, pin: ap }, PinRef { node: b, pin: bp })
            .unwrap();
    }

    #[test]
    fn a_colour_result_moves_to_the_height_feeding_it_and_the_colour_stays() {
        let reg = reg();
        let mut g = Graph::new();
        let hills = add(&mut g, &reg, "fractal_noise", &[]);
        let paint = add(&mut g, &reg, "surface_colour", &[]);
        wire(&mut g, hills, 0, paint, 0);
        g.output = Some(paint);
        let r = repair_graph(&Graph::new(), &mut g, &reg).unwrap();
        assert_eq!(g.output, Some(hills));
        assert!(g.nodes.contains_key(&paint), "the colour stays as a sink");
        assert_eq!(r.notes.len(), 1, "{:?}", r.notes);
        assert!(r.notes[0].contains("surface_colour#2"), "{:?}", r.notes);
        // A sea fed by a colour-less chain moves too, past a mask node on the way.
        let mut g = Graph::new();
        let land = add(&mut g, &reg, "mountain", &[]);
        let sea = add(&mut g, &reg, "sea", &[]);
        wire(&mut g, land, 0, sea, 0);
        g.output = Some(sea);
        repair_graph(&Graph::new(), &mut g, &reg).unwrap();
        assert_eq!(g.output, Some(land));
    }

    #[test]
    fn a_users_own_colour_output_is_left_alone() {
        let reg = reg();
        let mut g = Graph::new();
        let hills = add(&mut g, &reg, "fractal_noise", &[]);
        let paint = add(&mut g, &reg, "surface_colour", &[]);
        wire(&mut g, hills, 0, paint, 0);
        g.output = Some(paint);
        let before = g.clone();
        let r = repair_graph(&before, &mut g, &reg).unwrap();
        assert!(r.actions.is_empty() && g.output == Some(paint));
    }

    #[test]
    fn dangling_nodes_the_plan_added_are_removed_but_overlay_inputs_stay() {
        let reg = reg();
        let before = {
            let mut g = Graph::new();
            add(&mut g, &reg, "plane", &[]); // the user's own stray node
            g
        };
        let mut g = before.clone();
        let land = add(&mut g, &reg, "ridged_noise", &[]);
        let stray = add(&mut g, &reg, "ridge_line", &[]);
        let slope = add(&mut g, &reg, "aspect", &[]);
        let paint = add(&mut g, &reg, "surface_colour", &[]);
        wire(&mut g, land, 0, slope, 0);
        wire(&mut g, land, 0, paint, 0);
        wire(&mut g, slope, 0, paint, 4);
        g.output = Some(land);
        let r = repair_graph(&before, &mut g, &reg).unwrap();
        assert!(!g.nodes.contains_key(&stray));
        assert!(g.nodes.contains_key(&slope), "aspect feeds the colour sink");
        assert!(g.nodes.contains_key(&NodeId(1)), "the user's node stays");
        assert!(
            r.notes.iter().any(|n| n.contains("ridge_line#3")),
            "{:?}",
            r.notes
        );
    }

    #[test]
    fn a_colour_wired_into_a_height_input_is_dropped_and_reported() {
        let reg = reg();
        let mut g = Graph::new();
        let a = add(&mut g, &reg, "fractal_noise", &[]);
        let paint = add(&mut g, &reg, "surface_colour", &[]);
        let b = add(&mut g, &reg, "blend", &[]);
        let c = add(&mut g, &reg, "mountain", &[]);
        wire(&mut g, a, 0, paint, 0);
        // Graph::connect does not check kinds; a plan can leave this behind.
        wire(&mut g, paint, 0, b, 0);
        wire(&mut g, c, 0, b, 1);
        g.output = Some(b);
        let r = repair_graph(&Graph::new(), &mut g, &reg).unwrap();
        assert_eq!(r.dropped.len(), 1);
        assert_eq!(r.dropped[0].carried, Some(DataKind::Colour));
        assert!(
            g.input_wire(PinRef { node: b, pin: 0 }).is_none(),
            "the bad wire is gone"
        );
        assert!(
            r.notes[0].contains("carries Colour but input `a` takes Height"),
            "{:?}",
            r.notes
        );
    }

    #[test]
    fn a_third_height_into_a_blend_is_chained_through_a_new_blend_with_the_same_mode() {
        let reg = reg();
        let mut g = Graph::new();
        let a = add(&mut g, &reg, "ridge_line", &[]);
        let b = add(&mut g, &reg, "ridge_line", &[]);
        let c = add(&mut g, &reg, "ridge_line", &[]);
        let mix = add(
            &mut g,
            &reg,
            "blend",
            &[("mode", ParamValue::Enum("max".into()))],
        );
        let erode = add(&mut g, &reg, "thermal_erode", &[]);
        wire(&mut g, a, 0, mix, 0);
        wire(&mut g, c, 0, mix, 1); // replaced b
        wire(&mut g, mix, 0, erode, 0);
        g.output = Some(erode);
        let added: BTreeSet<NodeId> = g.nodes.keys().copied().collect();
        let mut rep = Repairs::default();
        let mut cursor = 0.0;
        chain_displaced(
            &mut g,
            &[Displaced {
                blend: mix,
                source: PinRef { node: b, pin: 0 },
            }],
            &added,
            &mut rep,
            &mut cursor,
        )
        .unwrap();
        let chained = NodeId(6);
        assert_eq!(g.nodes[&chained].type_id, "blend");
        assert_eq!(
            g.nodes[&chained].params["mode"],
            ParamValue::Enum("max".into())
        );
        assert_eq!(
            g.input_wire(PinRef {
                node: chained,
                pin: 1
            })
            .unwrap()
            .from
            .node,
            b
        );
        assert_eq!(
            g.input_wire(PinRef {
                node: erode,
                pin: 0
            })
            .unwrap()
            .from
            .node,
            chained,
            "the chain takes the first blend's place downstream"
        );
        assert!(rep.notes[0].contains("chained"), "{:?}", rep.notes);
        // With a free pin the displaced source goes there instead.
        let mut g = Graph::new();
        let a = add(&mut g, &reg, "ridge_line", &[]);
        let b = add(&mut g, &reg, "ridge_line", &[]);
        let mix = add(&mut g, &reg, "blend", &[]);
        wire(&mut g, b, 0, mix, 0); // replaced a on pin 0, pin 1 empty
        let added: BTreeSet<NodeId> = g.nodes.keys().copied().collect();
        let mut rep = Repairs::default();
        chain_displaced(
            &mut g,
            &[Displaced {
                blend: mix,
                source: PinRef { node: a, pin: 0 },
            }],
            &added,
            &mut rep,
            &mut cursor,
        )
        .unwrap();
        assert_eq!(
            g.input_wire(PinRef { node: mix, pin: 1 })
                .unwrap()
                .from
                .node,
            a
        );
        assert_eq!(g.nodes.len(), 3);
    }

    #[test]
    fn a_flat_result_is_an_error_with_its_sources_and_a_shaped_one_is_not() {
        let reg = reg();
        let mut g = Graph::new();
        let p = add(
            &mut g,
            &reg,
            "plane",
            &[("height", ParamValue::Float(100.0))],
        );
        g.output = Some(p);
        let e = flat_error(&g, 4000.0, None).unwrap();
        assert!(e.contains("plane#1 (height=100"), "{e}");
        assert!(e.contains("relief is 0.0 m"), "{e}");
        // Already flat before the plan: the user's choice.
        assert!(flat_error(&g, 4000.0, Some(0.0)).is_none());
        let mut g = Graph::new();
        let m = add(&mut g, &reg, "mountain", &[]);
        g.output = Some(m);
        assert!(flat_error(&g, 4000.0, None).is_none());
        assert!(statically_flat(&{
            let mut g = Graph::new();
            add(&mut g, &reg, "plane", &[]);
            g
        }));
    }
}
