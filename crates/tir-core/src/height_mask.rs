//! A Height used as a mask, made explicit. A height is in metres, so wired straight into a
//! Mask input it is only clamped to 0..1 cell by cell ([`crate::Value::coerce`]): all land
//! above 1 m is white. What people mean by it is the land scaled to 0..1 over its own range,
//! lowest black and highest white, which is what the engine did before project format 2. That
//! is now a node on the canvas: a Normalize whose Mask output feeds the input. The editor and
//! the assistant put one in when a Height is wired into a Mask input, and projects saved
//! before format 2 get one on every such wire when they load ([`explicit_height_masks`]).

use crate::action::Action;
use crate::field::DataKind;
use crate::graph::{Graph, Node, NodeId, PinRef, Wire};
use crate::node::Registry;

/// The node put between a Height and a Mask input.
pub const NORMALIZE: &str = "normalize";
/// Normalize's Mask output: its input scaled to 0..1 over the input's own range.
pub const NORMALIZE_MASK_OUT: u16 = 1;

/// The status line, warning and assistant note when a Normalize is put in.
pub fn inserted_note(from: &str, to: &str) -> String {
    format!(
        "Inserted Normalize between {from} and {to}: a height used as a mask is scaled to 0–1, lowest land black and highest white."
    )
}

/// True when a wire from `from` into `to` would carry a Height into a Mask input that takes
/// one (a mask-only input refuses it instead). Unknown node types are never matched.
pub fn needs_normalize(g: &Graph, registry: &Registry, from: PinRef, to: PinRef) -> bool {
    let kind_out = g
        .nodes
        .get(&from.node)
        .and_then(|n| registry.schema(&n.type_id))
        .and_then(|s| s.outputs.get(from.pin as usize))
        .map(|p| p.kind);
    let pin_in = g
        .nodes
        .get(&to.node)
        .and_then(|n| registry.schema(&n.type_id))
        .and_then(|s| s.inputs.get(to.pin as usize));
    kind_out == Some(DataKind::Height)
        && pin_in.is_some_and(|p| p.kind == DataKind::Mask && !p.mask_only)
        && registry.schema(NORMALIZE).is_some()
}

/// A node's name as the canvas shows it: its note (a rename) or its schema's label.
pub fn node_name(g: &Graph, registry: &Registry, id: NodeId) -> String {
    let Some(n) = g.nodes.get(&id) else {
        return "a missing node".into();
    };
    let label = registry
        .schema(&n.type_id)
        .map_or(n.type_id.as_str(), |s| s.label.as_str());
    let note = n.note.trim();
    if note.is_empty() || note.contains('\n') {
        label.into()
    } else {
        note.into()
    }
}

/// The steps that wire `from` into `to`, through a new Normalize when that wire would carry a
/// Height into a Mask input ([`needs_normalize`]); a plain Connect otherwise. The Normalize
/// takes the next free id, sits between the two nodes and joins the innermost group both are
/// in. Whatever is wired into `to` already is left to the caller. The second value is true
/// when a Normalize was put in.
pub fn connect_steps(
    g: &Graph,
    registry: &Registry,
    from: PinRef,
    to: PinRef,
) -> Result<(Vec<Action>, bool), String> {
    if !needs_normalize(g, registry, from, to) {
        return Ok((
            vec![Action::Connect {
                wire: Wire { from, to },
            }],
            false,
        ));
    }
    let id = NodeId(g.next_id);
    let pos_of = |n: NodeId| g.nodes.get(&n).map_or([0.0, 0.0], |n| n.pos);
    let (a, b) = (pos_of(from.node), pos_of(to.node));
    let node = Node {
        id,
        type_id: NORMALIZE.into(),
        params: registry
            .schema(NORMALIZE)
            .map(|s| s.default_params())
            .unwrap_or_default(),
        // Halfway along the wire and a little below it, so it does not hide either end.
        pos: [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5 + 80.0],
        bypass: false,
        note: String::new(),
        locked: false,
        frozen: false,
    };
    let mut steps = vec![
        Action::AddNode { node },
        Action::Connect {
            wire: Wire {
                from,
                to: PinRef { node: id, pin: 0 },
            },
        },
        Action::Connect {
            wire: Wire {
                from: PinRef {
                    node: id,
                    pin: NORMALIZE_MASK_OUT,
                },
                to,
            },
        },
    ];
    let mut scratch = g.clone();
    for s in &steps {
        s.apply(&mut scratch).map_err(|e| e.to_string())?;
    }
    let from_chain = g.group_chain(g.group_of(from.node));
    let into = g
        .group_chain(g.group_of(to.node))
        .into_iter()
        .find(|x| from_chain.contains(x));
    steps.extend(crate::groups::join_group(&mut scratch, id, into, None)?);
    Ok((steps, true))
}

/// The Normalize wired into `to` when it feeds nothing else (and is not the result): what is
/// left over once that wire goes.
pub fn sole_normalize(g: &Graph, to: PinRef) -> Option<NodeId> {
    let w = g.input_wire(to)?;
    let n = g.nodes.get(&w.from.node)?;
    (n.type_id == NORMALIZE && g.output != Some(n.id) && g.outputs_of(n.id).all(|o| *o == w))
        .then_some(n.id)
}

/// Projects saved before format 2: every wire from a Height into a Mask input gets a
/// Normalize, so the mask means what it did then (the land scaled to 0..1 over its own
/// range). One warning per Normalize put in. A wire that cannot take one is left as it was.
pub fn explicit_height_masks(g: &mut Graph, registry: &Registry) -> Vec<String> {
    let wires: Vec<Wire> = g
        .wires
        .iter()
        .filter(|w| needs_normalize(g, registry, w.from, w.to))
        .copied()
        .collect();
    let mut warnings = vec![];
    for w in wires {
        let mut next = g.clone();
        let ok = Action::Disconnect { wire: w }.apply(&mut next).is_ok()
            && connect_steps(&next, registry, w.from, w.to)
                .is_ok_and(|(steps, _)| steps.iter().all(|s| s.apply(&mut next).is_ok()));
        if ok {
            *g = next;
            let to = format!(
                "{}’s {}",
                node_name(g, registry, w.to.node),
                g.nodes
                    .get(&w.to.node)
                    .and_then(|n| registry.schema(&n.type_id))
                    .and_then(|s| s.inputs.get(w.to.pin as usize))
                    .map_or("input", |p| p.name.as_str())
            );
            warnings.push(format!(
                "Inserted Normalize between {} and {to} so the mask means what it did when the project was saved.",
                node_name(g, registry, w.from.node)
            ));
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{NodeSchema, PinSchema};

    struct Stub(NodeSchema);
    impl crate::node::NodeImpl for Stub {
        fn schema(&self) -> &NodeSchema {
            &self.0
        }
        fn cook(
            &self,
            _: &crate::node::CookCtx,
            _: &[Option<crate::field::Value>],
            _: &crate::schema::Params,
        ) -> Result<Vec<crate::field::Value>, crate::node::CookError> {
            Ok(vec![])
        }
    }

    fn registry() -> Registry {
        let mut r = Registry::new();
        r.register(Stub(
            NodeSchema::new("hill", "Hill", "T", "")
                .output(PinSchema::new("height", DataKind::Height)),
        ));
        r.register(Stub(
            NodeSchema::new("cut", "Cut", "T", "")
                .input(PinSchema::new("land", DataKind::Height))
                .input(PinSchema::new("mask", DataKind::Mask))
                .input(PinSchema::optional_mask_only("guide"))
                .output(PinSchema::new("height", DataKind::Height)),
        ));
        r.register(Stub(
            NodeSchema::new(NORMALIZE, "Normalize", "T", "")
                .input(PinSchema::new("height", DataKind::Height))
                .output(PinSchema::new("height", DataKind::Height))
                .output(PinSchema::new("mask", DataKind::Mask)),
        ));
        r
    }

    #[test]
    fn only_a_height_into_a_mask_input_gets_a_normalize() {
        let reg = registry();
        let mut g = Graph::new();
        let hill = g.add_node("hill", Default::default(), [0.0, 0.0]);
        let cut = g.add_node("cut", Default::default(), [400.0, 0.0]);
        let pin = |node, pin| PinRef { node, pin };
        assert!(needs_normalize(&g, &reg, pin(hill, 0), pin(cut, 1)));
        assert!(!needs_normalize(&g, &reg, pin(hill, 0), pin(cut, 0)));
        assert!(!needs_normalize(&g, &reg, pin(hill, 0), pin(cut, 2)));
        let norm = NodeId(g.next_id);
        let (steps, inserted) = connect_steps(&g, &reg, pin(hill, 0), pin(cut, 1)).unwrap();
        assert!(inserted);
        for s in &steps {
            s.apply(&mut g).unwrap();
        }
        assert_eq!(g.nodes[&norm].type_id, NORMALIZE);
        assert_eq!(g.nodes[&norm].pos, [200.0, 80.0]);
        assert!(g.wires.contains(&Wire {
            from: pin(hill, 0),
            to: pin(norm, 0)
        }));
        assert!(g.wires.contains(&Wire {
            from: pin(norm, NORMALIZE_MASK_OUT),
            to: pin(cut, 1)
        }));
        // The Normalize's own Mask output is not a Height: no second one.
        assert!(!needs_normalize(
            &g,
            &reg,
            pin(norm, NORMALIZE_MASK_OUT),
            pin(cut, 1)
        ));
    }

    #[test]
    fn an_old_graph_gets_a_normalize_on_each_height_mask_wire_with_a_warning() {
        let reg = registry();
        let mut g = Graph::new();
        let hill = g.add_node("hill", Default::default(), [0.0, 0.0]);
        let cut = g.add_node("cut", Default::default(), [400.0, 0.0]);
        let pin = |node, pin| PinRef { node, pin };
        g.connect(pin(hill, 0), pin(cut, 0)).unwrap();
        g.connect(pin(hill, 0), pin(cut, 1)).unwrap();
        let w = explicit_height_masks(&mut g, &reg);
        assert_eq!(
            w,
            vec![
                "Inserted Normalize between Hill and Cut’s mask so the mask means what it did when the project was saved."
                    .to_string()
            ]
        );
        assert_eq!(g.nodes.len(), 3);
        assert_eq!(g.wires.len(), 3);
        assert!(g.wires.contains(&Wire {
            from: pin(hill, 0),
            to: pin(cut, 0)
        }));
        // A second pass finds nothing left to do.
        assert!(explicit_height_masks(&mut g, &reg).is_empty());
    }
}
