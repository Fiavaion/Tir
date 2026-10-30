//! Actions, undo/redo and the construction log (PRD FR-G6, T12).
//!
//! Every edit to a graph is an `Action`. Actions are invertible, so undo applies the inverse,
//! and the construction log is the ordered list of actions applied, which `replay` can feed
//! back into an empty graph. Promoted sliders live beside the graph in the project, so the
//! `*_in` methods take them too; the graph-only methods leave slider edits without effect.

use crate::graph::{Graph, GraphError, Node, NodeId, Wire};
use crate::promoted::Promoted;
use crate::schema::ParamValue;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
    AddNode {
        node: Node,
    },
    RemoveNode {
        node: Node,
        wires: Vec<Wire>,
        /// True if the node was the graph's output, so undo can restore it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        was_output: bool,
    },
    Connect {
        wire: Wire,
    },
    Disconnect {
        wire: Wire,
    },
    SetParam {
        node: NodeId,
        name: String,
        old: Option<ParamValue>,
        new: ParamValue,
    },
    MoveNode {
        node: NodeId,
        old: [f32; 2],
        new: [f32; 2],
    },
    SetBypass {
        node: NodeId,
        old: bool,
        new: bool,
    },
    SetNote {
        node: NodeId,
        old: String,
        new: String,
    },
    SetOutput {
        old: Option<NodeId>,
        new: Option<NodeId>,
    },
    /// Several actions applied, undone and redone as one step (e.g. New seeds for everything).
    Group {
        label: String,
        actions: Vec<Action>,
    },
    /// Replace the project's promoted sliders as a whole: promote, remove, rename, change the
    /// range or section, reorder. The graph is untouched.
    SetPromoted {
        old: Vec<Promoted>,
        new: Vec<Promoted>,
    },
}

impl Action {
    pub fn invert(&self) -> Action {
        match self.clone() {
            Action::AddNode { node } => Action::RemoveNode {
                node,
                wires: vec![],
                was_output: false,
            },
            // Its inverse is itself: `apply_action` restores a RemoveNode whose node is absent,
            // wires included, so the removal stays one undo step.
            Action::RemoveNode {
                node,
                wires,
                was_output,
            } => Action::RemoveNode {
                node,
                wires,
                was_output,
            },
            Action::Connect { wire } => Action::Disconnect { wire },
            Action::Disconnect { wire } => Action::Connect { wire },
            Action::SetParam {
                node,
                name,
                old,
                new,
            } => Action::SetParam {
                node,
                name,
                old: Some(new),
                new: old.unwrap_or(ParamValue::Float(0.0)),
            },
            Action::MoveNode { node, old, new } => Action::MoveNode {
                node,
                old: new,
                new: old,
            },
            Action::SetBypass { node, old, new } => Action::SetBypass {
                node,
                old: new,
                new: old,
            },
            Action::SetNote { node, old, new } => Action::SetNote {
                node,
                old: new,
                new: old,
            },
            Action::SetOutput { old, new } => Action::SetOutput { old: new, new: old },
            Action::Group { label, actions } => Action::Group {
                label,
                actions: actions.iter().rev().map(Action::invert).collect(),
            },
            Action::SetPromoted { old, new } => Action::SetPromoted { old: new, new: old },
        }
    }

    /// Short caption for replay and the undo menu.
    pub fn describe(&self) -> String {
        match self {
            Action::AddNode { node } => format!("Add {}", node.type_id),
            Action::RemoveNode { node, .. } => format!("Remove {}", node.type_id),
            Action::Connect { .. } => "Connect".into(),
            Action::Disconnect { .. } => "Disconnect".into(),
            Action::SetParam { name, .. } => format!("Set {name}"),
            Action::MoveNode { .. } => "Move".into(),
            Action::SetBypass { new, .. } => {
                if *new {
                    "Bypass".into()
                } else {
                    "Un-bypass".into()
                }
            }
            Action::SetNote { .. } => "Edit note".into(),
            Action::SetOutput { .. } => "Set output".into(),
            Action::Group { label, .. } => label.clone(),
            Action::SetPromoted { old, new } => match new.len().cmp(&old.len()) {
                std::cmp::Ordering::Greater => "Promote slider".into(),
                std::cmp::Ordering::Less => "Remove slider".into(),
                std::cmp::Ordering::Equal => "Edit sliders".into(),
            },
        }
    }

    /// Moves, notes and slider edits are cosmetic: nothing to recook, and Replay's timeline
    /// steps over them (they are still applied, so node positions stay right).
    pub fn is_cosmetic(&self) -> bool {
        matches!(
            self,
            Action::MoveNode { .. } | Action::SetNote { .. } | Action::SetPromoted { .. }
        )
    }

    /// Apply to a graph alone; a slider edit has no effect.
    pub fn apply(&self, g: &mut Graph) -> Result<(), GraphError> {
        self.apply_in(g, &mut Vec::new())
    }

    /// Apply to a graph and the project's promoted sliders (ids are preserved).
    pub fn apply_in(&self, g: &mut Graph, promoted: &mut Vec<Promoted>) -> Result<(), GraphError> {
        match self {
            Action::AddNode { node } => {
                g.insert_node(node.clone());
                Ok(())
            }
            Action::RemoveNode { node, .. } => g.remove_node(node.id).map(|_| ()),
            Action::Connect { wire } => g.connect(wire.from, wire.to).map(|_| ()),
            Action::Disconnect { wire } => g.disconnect(wire.to).map(|_| ()),
            Action::SetParam {
                node, name, new, ..
            } => {
                g.node_mut(*node)?.params.insert(name.clone(), new.clone());
                Ok(())
            }
            Action::MoveNode { node, new, .. } => {
                g.node_mut(*node)?.pos = *new;
                Ok(())
            }
            Action::SetBypass { node, new, .. } => {
                g.node_mut(*node)?.bypass = *new;
                Ok(())
            }
            Action::SetNote { node, new, .. } => {
                g.node_mut(*node)?.note = new.clone();
                Ok(())
            }
            Action::SetOutput { new, .. } => {
                g.output = *new;
                Ok(())
            }
            // All or nothing: a failure part-way undoes what was applied.
            Action::Group { actions, .. } => {
                for (i, a) in actions.iter().enumerate() {
                    if let Err(e) = apply_action(g, promoted, a) {
                        for done in actions[..i].iter().rev() {
                            let _ = apply_action(g, promoted, &done.invert());
                        }
                        return Err(e);
                    }
                }
                Ok(())
            }
            Action::SetPromoted { new, .. } => {
                *promoted = new.clone();
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Seconds since the project was created (coarse, for replay pacing).
    pub t: f64,
    #[serde(flatten)]
    pub action: Action,
    /// Author caption for Replay (Recipes); empty for ordinary edits.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub caption: String,
    /// True when this entry undid the previous one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo: bool,
}

/// Undo stack plus append-only construction log.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    undo: Vec<Action>,
    redo: Vec<Action>,
    pub log: Vec<LogEntry>,
    #[serde(skip)]
    started: Option<std::time::Instant>,
}

impl History {
    pub fn new() -> Self {
        History {
            started: Some(std::time::Instant::now()),
            ..Default::default()
        }
    }

    fn now(&mut self) -> f64 {
        let s = *self.started.get_or_insert_with(std::time::Instant::now);
        s.elapsed().as_secs_f64()
    }

    /// Apply an action, push it on the undo stack and the log, and clear redo.
    pub fn apply(&mut self, g: &mut Graph, action: Action) -> Result<(), GraphError> {
        self.apply_in(g, &mut Vec::new(), action, "")
    }

    pub fn apply_captioned(
        &mut self,
        g: &mut Graph,
        action: Action,
        caption: &str,
    ) -> Result<(), GraphError> {
        self.apply_in(g, &mut Vec::new(), action, caption)
    }

    /// [`Self::apply_captioned`] on a graph and the project's promoted sliders.
    pub fn apply_in(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
        action: Action,
        caption: &str,
    ) -> Result<(), GraphError> {
        apply_action(g, promoted, &action)?;
        // Coalesce consecutive edits of the same parameter (slider drags) into one undo step.
        let coalesced = match (self.undo.last_mut(), &action) {
            (
                Some(Action::SetParam {
                    node, name, new, ..
                }),
                Action::SetParam {
                    node: n2,
                    name: nm2,
                    new: v2,
                    ..
                },
            ) if node == n2 && name == nm2 && self.redo.is_empty() => {
                *new = v2.clone();
                true
            }
            (
                Some(Action::MoveNode { node, new, .. }),
                Action::MoveNode {
                    node: n2, new: p2, ..
                },
            ) if node == n2 && self.redo.is_empty() => {
                *new = *p2;
                true
            }
            _ => false,
        };
        // Coalesce the log too, so a drag is one entry and `compact` stays consistent with
        // the undo stack.
        if coalesced && let Some(last) = self.log.last_mut() {
            match (&mut last.action, &action) {
                (Action::MoveNode { new, .. }, Action::MoveNode { new: p2, .. }) => {
                    *new = *p2;
                    return Ok(());
                }
                (Action::SetParam { new, .. }, Action::SetParam { new: v2, .. }) => {
                    *new = v2.clone();
                    return Ok(());
                }
                _ => {}
            }
        }
        if !coalesced {
            self.undo.push(action.clone());
        }
        self.redo.clear();
        let t = self.now();
        self.log.push(LogEntry {
            t,
            action,
            caption: caption.into(),
            undo: false,
        });
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo_label(&self) -> Option<String> {
        self.undo.last().map(Action::describe)
    }

    pub fn undo(&mut self, g: &mut Graph) -> Result<bool, GraphError> {
        self.undo_in(g, &mut Vec::new())
    }

    pub fn undo_in(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
    ) -> Result<bool, GraphError> {
        let Some(a) = self.undo.pop() else {
            return Ok(false);
        };
        let inv = a.invert();
        apply_action(g, promoted, &inv)?;
        self.redo.push(a);
        let t = self.now();
        self.log.push(LogEntry {
            t,
            action: inv,
            caption: String::new(),
            undo: true,
        });
        Ok(true)
    }

    pub fn redo(&mut self, g: &mut Graph) -> Result<bool, GraphError> {
        self.redo_in(g, &mut Vec::new())
    }

    pub fn redo_in(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
    ) -> Result<bool, GraphError> {
        let Some(a) = self.redo.pop() else {
            return Ok(false);
        };
        apply_action(g, promoted, &a)?;
        self.undo.push(a.clone());
        let t = self.now();
        self.log.push(LogEntry {
            t,
            action: a,
            caption: String::new(),
            undo: false,
        });
        Ok(true)
    }

    /// Rebuild a graph from a log (Replay, FR-L4). Stops after `upto` entries if given.
    pub fn replay(log: &[LogEntry], upto: Option<usize>) -> Result<Graph, GraphError> {
        let mut g = Graph::new();
        for e in log.iter().take(upto.unwrap_or(log.len())) {
            apply_action(&mut g, &mut Vec::new(), &e.action)?;
        }
        Ok(g)
    }

    /// Drop undo entries that cancel out (compaction, T12), keeping captions.
    pub fn compact(log: &[LogEntry]) -> Vec<LogEntry> {
        let mut out: Vec<LogEntry> = Vec::new();
        for e in log {
            if e.undo {
                out.pop();
            } else {
                out.push(e.clone());
            }
        }
        out
    }
}

/// `RemoveNode` carries wires so that it can be inverted; applying its inverse restores both.
fn apply_action(g: &mut Graph, promoted: &mut Vec<Promoted>, a: &Action) -> Result<(), GraphError> {
    match a {
        // A RemoveNode produced by `invert()` of a RemoveNode is a restore request only when the
        // node is absent; a genuine remove targets a present node.
        Action::RemoveNode {
            node,
            wires,
            was_output,
        } if !g.nodes.contains_key(&node.id) => {
            g.insert_node(node.clone());
            for w in wires {
                g.connect(w.from, w.to)?;
            }
            if *was_output {
                g.output = Some(node.id);
            }
            Ok(())
        }
        other => other.apply_in(g, promoted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Graph, PinRef};
    use crate::schema::Params;

    fn pin(n: NodeId, p: u16) -> PinRef {
        PinRef { node: n, pin: p }
    }
    fn node(g: &mut Graph, t: &str) -> Node {
        Node {
            id: g.alloc_id(),
            type_id: t.into(),
            params: Params::new(),
            pos: [0.0; 2],
            bypass: false,
            note: String::new(),
        }
    }

    #[test]
    fn every_action_is_undoable_and_log_replays() {
        let mut g = Graph::new();
        let mut h = History::new();
        let a = node(&mut g, "a");
        let b = node(&mut g, "b");
        let (ai, bi) = (a.id, b.id);
        h.apply(&mut g, Action::AddNode { node: a }).unwrap();
        h.apply(&mut g, Action::AddNode { node: b }).unwrap();
        h.apply(
            &mut g,
            Action::Connect {
                wire: Wire {
                    from: pin(ai, 0),
                    to: pin(bi, 0),
                },
            },
        )
        .unwrap();
        h.apply(
            &mut g,
            Action::SetParam {
                node: bi,
                name: "x".into(),
                old: None,
                new: ParamValue::Float(1.0),
            },
        )
        .unwrap();
        h.apply(
            &mut g,
            Action::SetParam {
                node: bi,
                name: "x".into(),
                old: Some(ParamValue::Float(1.0)),
                new: ParamValue::Float(2.0),
            },
        )
        .unwrap();
        h.apply(
            &mut g,
            Action::SetBypass {
                node: bi,
                old: false,
                new: true,
            },
        )
        .unwrap();
        h.apply(
            &mut g,
            Action::MoveNode {
                node: bi,
                old: [0.0; 2],
                new: [5.0, 5.0],
            },
        )
        .unwrap();
        let removed = g.node(ai).unwrap().clone();
        let wires: Vec<Wire> = g.wires.iter().copied().collect();
        h.apply(
            &mut g,
            Action::RemoveNode {
                node: removed,
                wires,
                was_output: false,
            },
        )
        .unwrap();
        assert_eq!(g.nodes.len(), 1);
        assert!(g.wires.is_empty());

        let full = g.clone();
        // Replay of the log reproduces the graph.
        assert_eq!(History::replay(&h.log, None).unwrap(), full);

        // Undo everything.
        while h.undo(&mut g).unwrap() {}
        assert!(g.nodes.is_empty());
        // Redo everything.
        while h.redo(&mut g).unwrap() {}
        assert_eq!(g, full);
        // Compacted log equals the forward edits only and still replays.
        let c = History::compact(&h.log);
        assert_eq!(History::replay(&c, None).unwrap(), full);
        assert!(c.iter().all(|e| !e.undo));
    }

    #[test]
    fn undo_restores_node_with_its_wires() {
        let mut g = Graph::new();
        let mut h = History::new();
        let a = node(&mut g, "a");
        let b = node(&mut g, "b");
        let (ai, bi) = (a.id, b.id);
        h.apply(&mut g, Action::AddNode { node: a }).unwrap();
        h.apply(&mut g, Action::AddNode { node: b }).unwrap();
        h.apply(
            &mut g,
            Action::Connect {
                wire: Wire {
                    from: pin(ai, 0),
                    to: pin(bi, 0),
                },
            },
        )
        .unwrap();
        let before = g.clone();
        let removed = g.node(ai).unwrap().clone();
        let wires: Vec<Wire> = g.wires.iter().copied().collect();
        h.apply(
            &mut g,
            Action::RemoveNode {
                node: removed,
                wires,
                was_output: false,
            },
        )
        .unwrap();
        h.undo(&mut g).unwrap();
        assert_eq!(g, before);
    }

    #[test]
    fn slider_drags_coalesce_into_one_undo_step() {
        let mut g = Graph::new();
        let mut h = History::new();
        let a = node(&mut g, "a");
        let ai = a.id;
        h.apply(&mut g, Action::AddNode { node: a }).unwrap();
        for i in 1..=5 {
            h.apply(
                &mut g,
                Action::SetParam {
                    node: ai,
                    name: "x".into(),
                    old: None,
                    new: ParamValue::Float(i as f32),
                },
            )
            .unwrap();
        }
        assert_eq!(h.undo.len(), 2);
        assert_eq!(h.log.len(), 2, "coalesced drags are one log entry");
        h.undo(&mut g).unwrap();
        // The coalesced step's `old` was None, so undo writes the fallback value.
        assert_eq!(g.node(ai).unwrap().params["x"], ParamValue::Float(0.0));
    }

    #[test]
    fn a_group_is_one_undo_step_and_round_trips_through_the_log() {
        let mut g = Graph::new();
        let mut h = History::new();
        let (a, b) = (node(&mut g, "a"), node(&mut g, "b"));
        let (ai, bi) = (a.id, b.id);
        h.apply(&mut g, Action::AddNode { node: a }).unwrap();
        h.apply(&mut g, Action::AddNode { node: b }).unwrap();
        let set = |n: NodeId, old: i32, new: i32| Action::SetParam {
            node: n,
            name: "seed".into(),
            old: Some(ParamValue::Int(old)),
            new: ParamValue::Int(new),
        };
        for (n, v) in [(ai, 1), (bi, 2)] {
            h.apply(&mut g, set(n, 0, v)).unwrap();
        }
        let before = g.clone();
        let group = Action::Group {
            label: "New seeds".into(),
            actions: vec![set(ai, 1, 10), set(bi, 2, 20)],
        };
        h.apply(&mut g, group.clone()).unwrap();
        assert_eq!(g.node(bi).unwrap().params["seed"], ParamValue::Int(20));
        assert_eq!(h.undo_label().as_deref(), Some("New seeds"));
        let after = g.clone();
        h.undo(&mut g).unwrap();
        assert_eq!(g, before, "one undo restores every seed");
        h.redo(&mut g).unwrap();
        assert_eq!(g, after);
        assert_eq!(History::replay(&h.log, None).unwrap(), after);
        let e = LogEntry {
            t: 0.0,
            action: group,
            caption: String::new(),
            undo: false,
        };
        let back: LogEntry = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        assert_eq!(back, e);
        // A failing member leaves the graph as it was.
        let bad = Action::Group {
            label: "x".into(),
            actions: vec![set(ai, 10, 99), set(NodeId(999), 0, 1)],
        };
        assert!(h.apply(&mut g, bad).is_err());
        assert_eq!(g, after);
    }

    #[test]
    fn slider_edits_undo_redo_and_round_trip_through_the_log() {
        use crate::promoted::Section;
        use crate::schema::Unit;
        let slider = |param: &str, label: &str| Promoted {
            node: NodeId(1),
            param: param.into(),
            label: label.into(),
            min: 0.0,
            max: 100.0,
            unit: Unit::Metres,
            help: String::new(),
            section: None,
        };
        let mut g = Graph::new();
        let a = node(&mut g, "a");
        let mut h = History::new();
        let mut promoted = vec![];
        h.apply_in(&mut g, &mut promoted, Action::AddNode { node: a }, "")
            .unwrap();
        let graph = g.clone();
        // Promote, promote, rename + range + section, reorder, remove: one undo step each.
        let mut states = vec![vec![]];
        let one = vec![slider("height", "Height")];
        let two = vec![slider("height", "Height"), slider("width", "Width")];
        let mut edited = two.clone();
        edited[1].label = "Valley width".into();
        edited[1].min = 10.0;
        edited[1].max = 500.0;
        edited[1].section = Some(Section::Water);
        let reordered = vec![edited[1].clone(), edited[0].clone()];
        let removed = vec![edited[1].clone()];
        for next in [one, two, edited, reordered, removed] {
            let old = promoted.clone();
            h.apply_in(
                &mut g,
                &mut promoted,
                Action::SetPromoted {
                    old,
                    new: next.clone(),
                },
                "",
            )
            .unwrap();
            assert_eq!(promoted, next);
            states.push(next);
        }
        assert_eq!(g, graph, "slider edits leave the graph alone");
        assert_eq!(h.undo_label().as_deref(), Some("Remove slider"));
        for want in states.iter().rev().skip(1) {
            assert!(h.undo_in(&mut g, &mut promoted).unwrap());
            assert_eq!(&promoted, want);
        }
        for want in states.iter().skip(1) {
            assert!(h.redo_in(&mut g, &mut promoted).unwrap());
            assert_eq!(&promoted, want);
        }
        // The construction log round-trips through JSON and still replays the graph.
        for e in &h.log {
            let s = serde_json::to_string(e).unwrap();
            assert_eq!(&serde_json::from_str::<LogEntry>(&s).unwrap(), e, "{s}");
        }
        assert!(
            serde_json::to_string(&h.log[1])
                .unwrap()
                .contains(r#""op":"set_promoted""#)
        );
        assert_eq!(History::replay(&h.log, None).unwrap(), graph);
        // Replaying the log onto the sliders too ends where the edits did.
        let mut replayed = vec![];
        let mut rg = Graph::new();
        for e in &h.log {
            apply_action(&mut rg, &mut replayed, &e.action).unwrap();
        }
        assert_eq!(&replayed, states.last().unwrap());
    }

    #[test]
    fn undo_of_remove_restores_output() {
        let mut g = Graph::new();
        let mut h = History::new();
        let a = node(&mut g, "a");
        let ai = a.id;
        h.apply(&mut g, Action::AddNode { node: a }).unwrap();
        h.apply(
            &mut g,
            Action::SetOutput {
                old: None,
                new: Some(ai),
            },
        )
        .unwrap();
        let removed = g.node(ai).unwrap().clone();
        h.apply(
            &mut g,
            Action::RemoveNode {
                node: removed,
                wires: vec![],
                was_output: true,
            },
        )
        .unwrap();
        assert_eq!(g.output, None);
        h.undo(&mut g).unwrap();
        assert_eq!(g.output, Some(ai));
    }

    #[test]
    fn log_entries_serialise_flat() {
        let e = LogEntry {
            t: 1.5,
            action: Action::SetBypass {
                node: NodeId(3),
                old: false,
                new: true,
            },
            caption: "Try it".into(),
            undo: false,
        };
        let s = serde_json::to_string(&e).unwrap();
        assert_eq!(
            s,
            r#"{"t":1.5,"op":"set_bypass","node":3,"old":false,"new":true,"caption":"Try it"}"#
        );
        let back: LogEntry = serde_json::from_str(&s).unwrap();
        assert_eq!(back, e);
    }
}
