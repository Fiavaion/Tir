//! Edits checked against the node schemas before they are applied.
//!
//! [`Action::apply`] knows only the graph, so on its own it would save a setting the node does
//! not have, a value of the wrong kind or out of range, or a wire into an input that does not
//! exist. Everything that makes edits from outside the history (the app's panels and canvas,
//! the assistant's plans) passes them through [`Action::validated`] first, or applies them with
//! [`History::apply_checked`]: an unknown setting or wrong kind of value is refused in plain
//! words, and a number out of range is brought into it, as loading does. A project being opened
//! checks its wires with [`wire_problem`].

use crate::action::{Action, History};
use crate::field::DataKind;
use crate::graph::{Graph, GraphError, Node, Wire};
use crate::material::Materials;
use crate::node::Registry;
use crate::promoted::Promoted;
use crate::schema::{NodeSchema, ParamKind, ParamSchema, ParamValue};
use thiserror::Error;

/// Why an edit does not fit the node schemas.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum Invalid {
    #[error("Tír has no node type `{0}`")]
    UnknownType(String),
    #[error("{node} has no setting called `{name}`")]
    UnknownParam { node: String, name: String },
    #[error("{node}'s {setting} cannot be set to {value}")]
    WrongKind {
        node: String,
        setting: String,
        value: String,
    },
    #[error("{node} has no output {pin}")]
    NoOutput { node: String, pin: u16 },
    #[error("{node} has no input {pin}")]
    NoInput { node: String, pin: u16 },
    #[error("{from}'s {output} is {made}, which {to}'s {input} cannot take")]
    WrongWire {
        from: String,
        output: String,
        made: &'static str,
        to: String,
        input: String,
    },
}

impl Action {
    /// This edit checked against `registry`'s schemas, as it would apply to `g`: settings the
    /// node has, of the right kind, numbers clamped into range (also inside a node being added
    /// or put back), and wires between pins that exist and fit. Parts of a group are checked
    /// in turn on a copy of `g`, so a wire to a node the group adds is checked against it.
    /// Ids that are not in the graph are left for [`Action::apply`] to report.
    pub fn validated(&self, g: &Graph, registry: &Registry) -> Result<Action, Invalid> {
        Ok(match self {
            Action::SetParam {
                node,
                name,
                old,
                new,
            } => match g.nodes.get(node) {
                Some(n) => Action::SetParam {
                    node: *node,
                    name: name.clone(),
                    old: old.clone(),
                    new: checked_value(n, param(n, name, registry)?, new)?,
                },
                None => self.clone(),
            },
            Action::UnsetParam { node, name, .. } => {
                if let Some(n) = g.nodes.get(node) {
                    param(n, name, registry)?;
                }
                self.clone()
            }
            Action::AddNode { node } => Action::AddNode {
                node: checked_node(node, registry)?,
            },
            Action::RestoreNode {
                node,
                wires,
                was_output,
                groups,
            } => {
                let node = checked_node(node, registry)?;
                let mut with = g.clone();
                with.insert_node(node.clone());
                for w in wires {
                    if let Some(why) = wire_problem(&with, registry, w) {
                        return Err(why);
                    }
                }
                Action::RestoreNode {
                    node,
                    wires: wires.clone(),
                    was_output: *was_output,
                    groups: groups.clone(),
                }
            }
            Action::Connect { wire } => match wire_problem(g, registry, wire) {
                Some(why) => return Err(why),
                None => self.clone(),
            },
            Action::Group { label, actions } => {
                let mut scratch = g.clone();
                let mut checked = Vec::with_capacity(actions.len());
                for a in actions {
                    let a = a.validated(&scratch, registry)?;
                    // A part that does not apply is reported when the group is applied.
                    let _ = a.apply(&mut scratch);
                    checked.push(a);
                }
                Action::Group {
                    label: label.clone(),
                    actions: checked,
                }
            }
            _ => self.clone(),
        })
    }
}

impl History {
    /// [`History::apply_in`] of `action` [`validated`](Action::validated) against `registry`:
    /// the path every edit made in the app or by the assistant takes.
    pub fn apply_checked(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
        materials: &mut Option<Materials>,
        action: Action,
        caption: &str,
        registry: &Registry,
    ) -> Result<(), GraphError> {
        let action = action.validated(g, registry)?;
        self.apply_in(g, promoted, materials, action, caption)
    }
}

/// What is wrong with wire `w` in `g` against the node schemas: an output or input past the
/// node's pins, or a kind of data the input does not take. `None` when it fits, or when a node
/// it names is missing or of a type `registry` does not know (that is reported on its own).
pub fn wire_problem(g: &Graph, registry: &Registry, w: &Wire) -> Option<Invalid> {
    let schema = |id| {
        g.nodes
            .get(id)
            .and_then(|n: &Node| registry.schema(&n.type_id))
    };
    let (from, to) = (schema(&w.from.node)?, schema(&w.to.node)?);
    let Some(out) = from.outputs.get(w.from.pin as usize) else {
        return Some(Invalid::NoOutput {
            node: from.label.clone(),
            pin: w.from.pin.saturating_add(1),
        });
    };
    let Some(input) = to.inputs.get(w.to.pin as usize) else {
        return Some(Invalid::NoInput {
            node: to.label.clone(),
            pin: w.to.pin.saturating_add(1),
        });
    };
    (!input.accepts(out.kind)).then(|| Invalid::WrongWire {
        from: from.label.clone(),
        output: out.name.clone(),
        made: kind_words(out.kind),
        to: to.label.clone(),
        input: input.name.clone(),
    })
}

fn kind_words(k: DataKind) -> &'static str {
    match k {
        DataKind::Height => "a height",
        DataKind::Mask => "a mask",
        DataKind::Colour => "a colour",
        DataKind::Direction => "a direction",
    }
}

fn schema<'a>(n: &Node, registry: &'a Registry) -> Result<&'a NodeSchema, Invalid> {
    registry
        .schema(&n.type_id)
        .ok_or_else(|| Invalid::UnknownType(n.type_id.clone()))
}

fn param<'a>(n: &Node, name: &str, registry: &'a Registry) -> Result<&'a ParamSchema, Invalid> {
    let s = schema(n, registry)?;
    s.param_schema(name).ok_or_else(|| Invalid::UnknownParam {
        node: s.label.clone(),
        name: name.into(),
    })
}

/// `node` with every saved setting checked and clamped.
fn checked_node(node: &Node, registry: &Registry) -> Result<Node, Invalid> {
    schema(node, registry)?;
    let mut out = node.clone();
    for (name, v) in &node.params {
        let p = param(node, name, registry)?;
        out.params.insert(name.clone(), checked_value(node, p, v)?);
    }
    Ok(out)
}

/// `v` clamped into `p`'s range, or an error when it is not a value `p` can hold at all.
fn checked_value(n: &Node, p: &ParamSchema, v: &ParamValue) -> Result<ParamValue, Invalid> {
    if fits(&p.kind, v) {
        Ok(p.clamp(v.clone()))
    } else {
        Err(Invalid::WrongKind {
            node: n.type_id.clone(),
            setting: p.label.clone(),
            value: v.describe(),
        })
    }
}

/// Whether `v` is a kind of value `kind` holds: the values [`ParamSchema::clamp`] keeps rather
/// than replacing with the default (a whole number for a decimal setting and back, a name
/// that is one of an option list's, either spelling of text).
fn fits(kind: &ParamKind, v: &ParamValue) -> bool {
    use ParamValue as V;
    match kind {
        ParamKind::Float { .. } | ParamKind::Int { .. } | ParamKind::Seed { .. } => {
            matches!(v, V::Float(_) | V::Int(_))
        }
        ParamKind::Bool { .. } => matches!(v, V::Bool(_)),
        ParamKind::Enum { options, .. } => {
            matches!(v, V::Enum(s) | V::Text(s) if options.contains(s))
        }
        ParamKind::Text { .. } | ParamKind::File { .. } => matches!(v, V::Text(_) | V::Enum(_)),
        ParamKind::Strokes => matches!(v, V::Strokes(_)),
        ParamKind::Paths => matches!(v, V::Paths(_)),
        ParamKind::Shapes => matches!(v, V::Shapes(_)),
        ParamKind::Sculpt => matches!(v, V::Sculpt(_)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::Value;
    use crate::graph::PinRef;
    use crate::node::{CookCtx, CookError, NodeImpl};
    use crate::schema::{Params, PinSchema, Unit};

    struct Stub(NodeSchema);
    impl NodeImpl for Stub {
        fn schema(&self) -> &NodeSchema {
            &self.0
        }
        fn cook(
            &self,
            _: &CookCtx,
            _: &[Option<Value>],
            _: &Params,
        ) -> Result<Vec<Value>, CookError> {
            Ok(vec![])
        }
    }

    fn registry() -> Registry {
        let mut r = Registry::new();
        r.register(Stub(
            NodeSchema::new("hill", "Hill", "Test", "")
                .output(PinSchema::new("height", DataKind::Height))
                .output(PinSchema::new("colour", DataKind::Colour))
                .param(ParamSchema::float(
                    "height",
                    "Height",
                    "",
                    Unit::Metres,
                    0.0,
                    100.0,
                    10.0,
                ))
                .param(ParamSchema::enumeration(
                    "mode",
                    "Mode",
                    "",
                    &["add", "max"],
                    0,
                )),
        ));
        r.register(Stub(
            NodeSchema::new("river", "River", "Test", "")
                .input(PinSchema::new("height", DataKind::Height))
                .input(PinSchema::optional("mask", DataKind::Mask))
                .input(PinSchema::optional_mask_only("guide")),
        ));
        r
    }

    fn set(node: crate::NodeId, name: &str, v: ParamValue) -> Action {
        Action::SetParam {
            node,
            name: name.into(),
            old: None,
            new: v,
        }
    }

    fn wire(from: crate::NodeId, out: u16, to: crate::NodeId, input: u16) -> Action {
        Action::Connect {
            wire: Wire {
                from: PinRef {
                    node: from,
                    pin: out,
                },
                to: PinRef {
                    node: to,
                    pin: input,
                },
            },
        }
    }

    #[test]
    fn settings_must_exist_and_fit_and_numbers_are_clamped() {
        let r = registry();
        let mut g = Graph::new();
        let h = g.add_node("hill", Params::new(), [0.0; 2]);
        let clamped = set(h, "height", ParamValue::Float(500.0))
            .validated(&g, &r)
            .unwrap();
        assert_eq!(clamped, set(h, "height", ParamValue::Float(100.0)));
        assert_eq!(
            set(h, "heigth", ParamValue::Float(1.0)).validated(&g, &r),
            Err(Invalid::UnknownParam {
                node: "Hill".into(),
                name: "heigth".into()
            })
        );
        let e = set(h, "height", ParamValue::Text("tall".into()))
            .validated(&g, &r)
            .unwrap_err();
        assert_eq!(e.to_string(), "hill's Height cannot be set to tall");
        assert!(
            set(h, "mode", ParamValue::Enum("min".into()))
                .validated(&g, &r)
                .is_err()
        );
        assert!(
            set(h, "mode", ParamValue::Text("max".into()))
                .validated(&g, &r)
                .is_ok()
        );
        // A node the graph does not have is left for apply to report.
        let ghost = set(crate::NodeId(99), "x", ParamValue::Bool(true));
        assert_eq!(ghost.validated(&g, &r), Ok(ghost.clone()));
        // A node of an unknown type cannot be given settings.
        let odd = g.add_node("odd", Params::new(), [0.0; 2]);
        assert_eq!(
            set(odd, "x", ParamValue::Bool(true)).validated(&g, &r),
            Err(Invalid::UnknownType("odd".into()))
        );
    }

    #[test]
    fn wires_must_join_pins_that_exist_and_fit() {
        let r = registry();
        let mut g = Graph::new();
        let h = g.add_node("hill", Params::new(), [0.0; 2]);
        let v = g.add_node("river", Params::new(), [0.0; 2]);
        assert!(wire(h, 0, v, 0).validated(&g, &r).is_ok());
        // Height into a Mask input is the one conversion; a mask-only input refuses it.
        assert!(wire(h, 0, v, 1).validated(&g, &r).is_ok());
        assert_eq!(
            wire(h, 0, v, 2).validated(&g, &r).unwrap_err().to_string(),
            "Hill's height is a height, which River's guide cannot take"
        );
        assert!(matches!(
            wire(h, 1, v, 0).validated(&g, &r),
            Err(Invalid::WrongWire {
                made: "a colour",
                ..
            })
        ));
        assert_eq!(
            wire(h, 2, v, 0).validated(&g, &r),
            Err(Invalid::NoOutput {
                node: "Hill".into(),
                pin: 3
            })
        );
        assert_eq!(
            wire(h, 0, v, 7).validated(&g, &r),
            Err(Invalid::NoInput {
                node: "River".into(),
                pin: 8
            })
        );
        // The largest pin number a damaged file can hold is refused like any other; counting
        // it from one used to overflow and stop the program.
        assert!(matches!(
            wire(h, u16::MAX, v, 0).validated(&g, &r),
            Err(Invalid::NoOutput { .. })
        ));
        assert!(matches!(
            wire(h, 0, v, u16::MAX).validated(&g, &r),
            Err(Invalid::NoInput { .. })
        ));
    }

    #[test]
    fn a_group_is_checked_part_by_part_against_the_nodes_it_adds() {
        let r = registry();
        let mut g = Graph::new();
        let h = g.add_node("hill", Params::new(), [0.0; 2]);
        let v = crate::NodeId(g.next_id);
        let mut river = g.nodes[&h].clone();
        river.id = v;
        river.type_id = "river".into();
        let mut hill = g.nodes[&h].clone();
        hill.id = crate::NodeId(v.0 + 1);
        hill.params.insert("height".into(), ParamValue::Float(-5.0));
        let plan = Action::Group {
            label: "x".into(),
            actions: vec![
                Action::AddNode { node: river },
                Action::AddNode { node: hill.clone() },
                wire(h, 0, v, 0),
            ],
        };
        let ok = plan.validated(&g, &r).unwrap();
        let Action::Group { actions, .. } = &ok else {
            panic!()
        };
        assert_eq!(
            actions[1],
            Action::AddNode {
                node: Node {
                    params: Params::from([("height".into(), ParamValue::Float(0.0))]),
                    ..hill
                }
            },
            "a node added with a value out of range is clamped"
        );
        let bad = Action::Group {
            label: "x".into(),
            actions: vec![actions[0].clone(), wire(h, 0, v, 9)],
        };
        assert!(bad.validated(&g, &r).is_err());
        // Applied through the history, a refused edit changes nothing and is not a step.
        let mut h2 = History::new();
        let before = g.clone();
        let refused = h2.apply_checked(&mut g, &mut vec![], &mut None, bad, "", &r);
        assert!(matches!(
            refused,
            Err(GraphError::Invalid(Invalid::NoInput { .. }))
        ));
        assert_eq!((g, h2.can_undo()), (before, false));
    }
}
