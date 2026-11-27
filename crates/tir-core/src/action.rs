//! Actions, undo/redo and the construction log (PRD FR-G6, T12).
//!
//! Every edit to a graph is an `Action`. Actions are invertible, so undo applies the inverse,
//! and the construction log is the ordered list of actions applied, which `replay` can feed
//! back into an empty graph. Promoted sliders live beside the graph in the project, so the
//! `*_in` methods take them too; the graph-only methods leave slider edits without effect.

use crate::graph::{Graph, GraphError, Group, Node, NodeId, Wire};
use crate::material::Materials;
use crate::promoted::Promoted;
use crate::schema::ParamValue;
use crate::strokes::{Stroke, StrokeList};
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
        /// The groups that held the node as a member, entry or exit, as they were before the
        /// removal, so undo can restore them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        groups: Vec<Group>,
    },
    /// Put back a node that was removed, with its wires, its place as the output and the
    /// groups that held it (undoing `RemoveNode`, which carries the same fields).
    RestoreNode {
        node: Node,
        wires: Vec<Wire>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        was_output: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        groups: Vec<Group>,
    },
    Connect {
        wire: Wire,
    },
    Disconnect {
        wire: Wire,
    },
    /// Set a parameter. `old` is `None` when the node had no value saved for it (it was at its
    /// default); undoing that removes the value again (`UnsetParam`).
    SetParam {
        node: NodeId,
        name: String,
        old: Option<ParamValue>,
        new: ParamValue,
    },
    /// Remove a parameter's saved value, so the node uses its default (undoing a `SetParam`
    /// whose `old` was `None`). `old` is the value removed.
    UnsetParam {
        node: NodeId,
        name: String,
        old: ParamValue,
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
    /// Lock or unlock a node (the Outliner's lock).
    SetLocked {
        node: NodeId,
        old: bool,
        new: bool,
    },
    SetOutput {
        old: Option<NodeId>,
        new: Option<NodeId>,
    },
    /// Freeze or unfreeze a node: a frozen node keeps its result while things upstream change.
    SetFrozen {
        node: NodeId,
        old: bool,
        new: bool,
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
    /// Make a group. Its members move out of its parent group.
    CreateGroup {
        group: Group,
    },
    /// Ungroup: the group (exactly as it is now) goes, its nodes stay.
    DeleteGroup {
        group: Group,
    },
    /// Rename, recolour, collapse, move, change members, entry or exit.
    SetGroup {
        old: Group,
        new: Group,
    },
    /// Replace the project's landscape material as a whole (`None`: no material, the surface
    /// colours paint the terrain). The graph is untouched.
    SetMaterials {
        old: Option<Materials>,
        new: Option<Materials>,
    },
    /// Add one painted stroke after a Paint Mask's others: one brush stroke is one step, and
    /// the log holds only the new stroke, not every stroke again.
    AddStroke {
        node: NodeId,
        stroke: Stroke,
    },
    /// Take a Paint Mask's last stroke away (undoing `AddStroke`); it must be `stroke`.
    RemoveStroke {
        node: NodeId,
        stroke: Stroke,
    },
}

/// The parameter that holds a Paint Mask's strokes.
pub const STROKES_PARAM: &str = "strokes";

impl Action {
    /// The action that removes node `id` from `g`, carrying everything undo needs: its wires,
    /// whether it was the output and the groups that refer to it.
    pub fn remove_node(g: &Graph, id: NodeId) -> Option<Action> {
        let node = g.nodes.get(&id)?.clone();
        Some(Action::RemoveNode {
            node,
            wires: g
                .wires
                .iter()
                .filter(|w| w.from.node == id || w.to.node == id)
                .copied()
                .collect(),
            was_output: g.output == Some(id),
            groups: g.groups_touching(id),
        })
    }

    pub fn invert(&self) -> Action {
        match self.clone() {
            Action::AddNode { node } => Action::RemoveNode {
                node,
                wires: vec![],
                was_output: false,
                groups: vec![],
            },
            Action::RemoveNode {
                node,
                wires,
                was_output,
                groups,
            } => Action::RestoreNode {
                node,
                wires,
                was_output,
                groups,
            },
            Action::RestoreNode {
                node,
                wires,
                was_output,
                groups,
            } => Action::RemoveNode {
                node,
                wires,
                was_output,
                groups,
            },
            Action::CreateGroup { group } => Action::DeleteGroup { group },
            Action::DeleteGroup { group } => Action::CreateGroup { group },
            Action::SetGroup { old, new } => Action::SetGroup { old: new, new: old },
            Action::Connect { wire } => Action::Disconnect { wire },
            Action::Disconnect { wire } => Action::Connect { wire },
            Action::SetParam {
                node,
                name,
                old: Some(old),
                new,
            } => Action::SetParam {
                node,
                name,
                old: Some(new),
                new: old,
            },
            Action::SetParam {
                node,
                name,
                old: None,
                new,
            } => Action::UnsetParam {
                node,
                name,
                old: new,
            },
            Action::UnsetParam { node, name, old } => Action::SetParam {
                node,
                name,
                old: None,
                new: old,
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
            Action::SetLocked { node, old, new } => Action::SetLocked {
                node,
                old: new,
                new: old,
            },
            Action::SetOutput { old, new } => Action::SetOutput { old: new, new: old },
            Action::SetFrozen { node, old, new } => Action::SetFrozen {
                node,
                old: new,
                new: old,
            },
            Action::Group { label, actions } => Action::Group {
                label,
                actions: actions.iter().rev().map(Action::invert).collect(),
            },
            Action::SetPromoted { old, new } => Action::SetPromoted { old: new, new: old },
            Action::SetMaterials { old, new } => Action::SetMaterials { old: new, new: old },
            Action::AddStroke { node, stroke } => Action::RemoveStroke { node, stroke },
            Action::RemoveStroke { node, stroke } => Action::AddStroke { node, stroke },
        }
    }

    /// Short caption for replay and the undo menu.
    pub fn describe(&self) -> String {
        match self {
            Action::AddNode { node } => format!("Add {}", node.type_id),
            Action::RemoveNode { node, .. } => format!("Remove {}", node.type_id),
            Action::RestoreNode { node, .. } => format!("Restore {}", node.type_id),
            Action::Connect { .. } => "Connect".into(),
            Action::Disconnect { .. } => "Disconnect".into(),
            Action::SetParam { name, .. } | Action::UnsetParam { name, .. }
                if name == crate::paths::PATHS_PARAM =>
            {
                "Edit path".into()
            }
            Action::SetParam { name, .. } | Action::UnsetParam { name, .. }
                if name == crate::shapes::SHAPES_PARAM =>
            {
                "Edit shapes".into()
            }
            Action::SetParam {
                new: ParamValue::Sculpt(_),
                ..
            }
            | Action::UnsetParam {
                old: ParamValue::Sculpt(_),
                ..
            } => "Sculpt".into(),
            Action::SetParam { name, .. } => format!("Set {name}"),
            Action::UnsetParam { name, .. } => format!("Reset {name}"),
            Action::MoveNode { .. } => "Move".into(),
            Action::SetBypass { new, .. } => {
                if *new {
                    "Bypass".into()
                } else {
                    "Un-bypass".into()
                }
            }
            Action::SetNote { .. } => "Edit note".into(),
            Action::SetLocked { new, .. } => {
                if *new {
                    "Lock".into()
                } else {
                    "Unlock".into()
                }
            }
            Action::SetOutput { .. } => "Set output".into(),
            Action::SetFrozen { new, .. } => {
                if *new {
                    "Freeze".into()
                } else {
                    "Unfreeze".into()
                }
            }
            Action::Group { label, .. } => label.clone(),
            Action::SetPromoted { old, new } => match new.len().cmp(&old.len()) {
                std::cmp::Ordering::Greater => "Promote slider".into(),
                std::cmp::Ordering::Less => "Remove slider".into(),
                std::cmp::Ordering::Equal => "Edit sliders".into(),
            },
            Action::SetMaterials { old, new } => match (old, new) {
                (None, Some(_)) => "Use a material".into(),
                (Some(_), None) => "Remove the material".into(),
                (Some(o), Some(n)) if n.layers.len() > o.layers.len() => {
                    "Add material layer".into()
                }
                (Some(o), Some(n)) if n.layers.len() < o.layers.len() => {
                    "Remove material layer".into()
                }
                _ => "Edit material".into(),
            },
            Action::AddStroke { stroke, .. } => format!("{} stroke", stroke.mode.label()),
            Action::RemoveStroke { stroke, .. } => {
                format!("Remove {} stroke", stroke.mode.label().to_lowercase())
            }
            Action::CreateGroup { .. } => "Group".into(),
            Action::DeleteGroup { .. } => "Ungroup".into(),
            Action::SetGroup { old, new } => {
                if new.members != old.members {
                    "Change group members".into()
                } else if new.name != old.name {
                    "Rename group".into()
                } else if new.collapsed != old.collapsed {
                    if new.collapsed {
                        "Collapse group".into()
                    } else {
                        "Expand group".into()
                    }
                } else if new.pos != old.pos {
                    "Move group".into()
                } else if new.hidden != old.hidden {
                    if new.hidden {
                        "Hide group".into()
                    } else {
                        "Show group".into()
                    }
                } else if new.locked != old.locked {
                    if new.locked {
                        "Lock group".into()
                    } else {
                        "Unlock group".into()
                    }
                } else {
                    "Edit group".into()
                }
            }
        }
    }

    /// Moves, notes, locks, slider edits and group collapse, moves or locks are cosmetic:
    /// nothing to recook, and Replay's timeline steps over them (they are still applied, so
    /// node positions stay right).
    pub fn is_cosmetic(&self) -> bool {
        match self {
            Action::MoveNode { .. }
            | Action::SetNote { .. }
            | Action::SetLocked { .. }
            | Action::SetPromoted { .. } => true,
            Action::SetGroup { old, new } => {
                let mut layout = old.clone();
                layout.collapsed = new.collapsed;
                layout.pos = new.pos;
                layout.locked = new.locked;
                layout == *new
            }
            // A step made only of cosmetic parts (moving a whole group by its title bar).
            Action::Group { actions, .. } => {
                !actions.is_empty() && actions.iter().all(Action::is_cosmetic)
            }
            _ => false,
        }
    }

    /// True for an edit that leaves everything as it was, bit for bit (0.0 and -0.0 differ).
    pub fn is_no_op(&self) -> bool {
        let same_value = |a: &ParamValue, b: &ParamValue| {
            let (mut x, mut y) = (vec![], vec![]);
            a.hash_bytes(&mut x);
            b.hash_bytes(&mut y);
            x == y
        };
        let same_pos = |a: &[f32; 2], b: &[f32; 2]| a.map(f32::to_bits) == b.map(f32::to_bits);
        match self {
            Action::SetParam { old, new, .. } => old.as_ref().is_some_and(|o| same_value(o, new)),
            Action::MoveNode { old, new, .. } => same_pos(old, new),
            Action::SetBypass { old, new, .. }
            | Action::SetLocked { old, new, .. }
            | Action::SetFrozen { old, new, .. } => old == new,
            Action::SetGroup { old, new } => old == new && same_pos(&old.pos, &new.pos),
            Action::SetMaterials { old, new } => old == new,
            Action::SetPromoted { old, new } => old == new,
            _ => false,
        }
    }

    /// True when this edit would change something locked in `g`: a locked node's parameters,
    /// the wiring into it, its place, note, group or removal, or a locked group's members,
    /// name, colour, place, entry or result. Bypass (a node's Show toggle), the output, and a
    /// group's collapse, show and lock are never refused, so a locked thing can still be
    /// hidden and unlocked.
    pub fn edits_locked(&self, g: &Graph) -> bool {
        let node = |n: &NodeId| g.is_locked(*n);
        let group = |grp: &Group| {
            (g.groups.contains_key(&grp.id) && g.group_locked(grp.id))
                || grp.members.iter().any(node)
        };
        match self {
            Action::AddNode { .. }
            | Action::SetBypass { .. }
            | Action::SetLocked { .. }
            | Action::SetFrozen { .. }
            | Action::SetOutput { .. }
            | Action::SetPromoted { .. }
            | Action::SetMaterials { .. } => false,
            // Removing a node also cuts its wires, so it is refused when one feeds a locked
            // node, as unwiring that node would be.
            Action::RemoveNode { node: n, wires, .. }
            | Action::RestoreNode { node: n, wires, .. } => {
                node(&n.id) || wires.iter().any(|w| node(&w.to.node))
            }
            Action::Connect { wire } | Action::Disconnect { wire } => node(&wire.to.node),
            Action::SetParam { node: n, .. }
            | Action::UnsetParam { node: n, .. }
            | Action::MoveNode { node: n, .. }
            | Action::SetNote { node: n, .. }
            | Action::AddStroke { node: n, .. }
            | Action::RemoveStroke { node: n, .. } => node(n),
            Action::Group { actions, .. } => actions.iter().any(|a| a.edits_locked(g)),
            Action::CreateGroup { group: grp } => grp.members.iter().any(node),
            Action::DeleteGroup { group: grp } => group(grp),
            Action::SetGroup { old, new } => {
                let mut toggles = old.clone();
                toggles.collapsed = new.collapsed;
                toggles.hidden = new.hidden;
                toggles.locked = new.locked;
                let moved = old.members.symmetric_difference(&new.members).any(node);
                toggles != *new && (g.group_locked(old.id) || moved)
            }
        }
    }

    /// True when this edit would change what a frozen node in `g` makes: its settings, its
    /// strokes or its bypass. A frozen node keeps its result, so these are refused until it is
    /// unfrozen; moving, wiring, notes, locks and the output stay free.
    pub fn edits_frozen(&self, g: &Graph) -> bool {
        self.frozen_edited(g).is_some()
    }

    /// The frozen node in `g` this edit would change, if any (see [`Self::edits_frozen`]).
    pub fn frozen_edited(&self, g: &Graph) -> Option<NodeId> {
        let frozen = |n: &NodeId| g.nodes.get(n).is_some_and(|n| n.frozen).then_some(*n);
        match self {
            Action::SetParam { node: n, .. }
            | Action::UnsetParam { node: n, .. }
            | Action::SetBypass { node: n, .. }
            | Action::AddStroke { node: n, .. }
            | Action::RemoveStroke { node: n, .. } => frozen(n),
            Action::Group { actions, .. } => actions.iter().find_map(|a| a.frozen_edited(g)),
            _ => None,
        }
    }

    /// Apply to a graph alone; a slider or material edit has no effect.
    pub fn apply(&self, g: &mut Graph) -> Result<(), GraphError> {
        self.apply_in(g, &mut Vec::new(), &mut None)
    }

    /// Apply to a graph, the project's promoted sliders and its material (ids are preserved).
    pub fn apply_in(
        &self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
        materials: &mut Option<Materials>,
    ) -> Result<(), GraphError> {
        match self {
            Action::AddNode { node } => g.try_insert_node(node.clone()),
            Action::RemoveNode { node, .. } => g.remove_node(node.id).map(|_| ()),
            // All or nothing, on a copy: a wire that no longer fits leaves the graph as it was.
            Action::RestoreNode {
                node,
                wires,
                was_output,
                groups,
            } => {
                let mut s = g.clone();
                s.try_insert_node(node.clone())?;
                for w in wires {
                    s.connect(w.from, w.to)?;
                }
                if *was_output {
                    s.output = Some(node.id);
                }
                for group in groups {
                    s.groups.insert(group.id, group.clone());
                }
                *g = s;
                Ok(())
            }
            Action::Connect { wire } => g.connect(wire.from, wire.to).map(|_| ()),
            Action::Disconnect { wire } => g.disconnect(wire.to).map(|_| ()),
            Action::SetParam {
                node, name, new, ..
            } => {
                g.node_mut(*node)?.params.insert(name.clone(), new.clone());
                Ok(())
            }
            Action::UnsetParam { node, name, .. } => g
                .node_mut(*node)?
                .params
                .remove(name)
                .map(|_| ())
                .ok_or_else(|| GraphError::NoParam(*node, name.clone())),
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
            Action::SetLocked { node, new, .. } => {
                g.node_mut(*node)?.locked = *new;
                Ok(())
            }
            Action::SetOutput { new, .. } => {
                g.output = *new;
                Ok(())
            }
            Action::SetFrozen { node, new, .. } => {
                g.node_mut(*node)?.frozen = *new;
                Ok(())
            }
            // All or nothing: applied to copies, which replace the originals only when every
            // part applied, so a failure part-way leaves everything exactly as it was.
            Action::Group { actions, .. } => {
                let (mut g2, mut p2, mut m2) = (g.clone(), promoted.clone(), materials.clone());
                for a in actions {
                    a.apply_in(&mut g2, &mut p2, &mut m2)?;
                }
                (*g, *promoted, *materials) = (g2, p2, m2);
                Ok(())
            }
            Action::SetPromoted { new, .. } => {
                *promoted = new.clone();
                Ok(())
            }
            Action::SetMaterials { new, .. } => {
                *materials = new.clone();
                Ok(())
            }
            Action::CreateGroup { group } => g.create_group(group.clone()),
            Action::DeleteGroup { group } => g.delete_group(group),
            Action::SetGroup { new, .. } => g.set_group(new),
            Action::AddStroke { node, stroke } => {
                let params = &mut g.node_mut(*node)?.params;
                let list = strokes_of(params.get(STROKES_PARAM)).with(stroke.clone());
                params.insert(STROKES_PARAM.into(), ParamValue::Strokes(list));
                Ok(())
            }
            Action::RemoveStroke { node, stroke } => {
                let params = &mut g.node_mut(*node)?.params;
                let mut list = (*strokes_of(params.get(STROKES_PARAM)).0).clone();
                if list.last() != Some(stroke) {
                    return Err(GraphError::NoStroke(*node));
                }
                list.pop();
                params.insert(
                    STROKES_PARAM.into(),
                    ParamValue::Strokes(StrokeList::new(list)),
                );
                Ok(())
            }
        }
    }
}

/// The strokes in a Paint Mask's parameter (none when it is unset or not strokes).
fn strokes_of(v: Option<&ParamValue>) -> StrokeList {
    v.and_then(ParamValue::strokes).cloned().unwrap_or_default()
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
    /// The node and setting a step setting it and what its change fills in was made for (see
    /// [`FollowUpOf`]); absent from every other entry, so older logs read as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_of: Option<FollowUpOf>,
}

/// How many steps undo keeps; older ones are let go (the construction log keeps them all).
pub const MAX_UNDO_STEPS: usize = 500;

/// Undo stack plus construction log.
///
/// The log only grows at its end (an edit may merge into the last entry, as a drag does). A
/// project's save writes the whole log to `history.jsonl` atomically, and opening it again
/// goes through [`Self::resume`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    undo: Vec<Action>,
    redo: Vec<Action>,
    pub log: Vec<LogEntry>,
    #[serde(skip)]
    started: Option<std::time::Instant>,
    /// Seconds added to the clock: the last time in a log this history carries on from.
    #[serde(skip)]
    t_offset: f64,
    /// The next action starts its own undo step even if it could merge (see [`Self::seal`]).
    #[serde(skip)]
    sealed: bool,
    /// The last `apply` cancelled out the step it merged into.
    #[serde(skip)]
    cancelled: bool,
    /// Undo steps ever started; never goes back (see [`Self::steps_started`]).
    #[serde(skip)]
    steps_started: u64,
}

/// The node and setting a step was made for when it sets that setting together with the
/// settings its change fills in (see `NodeSchema::params_after_change`). Consecutive steps for
/// the same one (the frames of one drag) merge until the history is sealed; steps without it
/// never merge as a whole.
pub type FollowUpOf = (NodeId, String);

/// Merge `next` into `last`, both groups of `SetParam`s (the frames of one drag of a setting
/// with follow-ups): each setting keeps its first `old` and takes `next`'s `new`. False,
/// changing nothing, for anything else.
fn merge_follow_up(last: &mut Action, next: &Action) -> bool {
    let (Action::Group { actions, .. }, Action::Group { actions: more, .. }) = (last, next) else {
        return false;
    };
    let only_params = |list: &[Action]| list.iter().all(|a| matches!(a, Action::SetParam { .. }));
    if !only_params(actions) || !only_params(more) {
        return false;
    }
    for m in more {
        let Action::SetParam {
            node: n2,
            name: m2,
            new: v2,
            ..
        } = m
        else {
            continue;
        };
        match actions
            .iter_mut()
            .find(|x| matches!(x, Action::SetParam { node, name, .. } if node == n2 && name == m2))
        {
            Some(Action::SetParam { new, .. }) => *new = v2.clone(),
            _ => actions.push(m.clone()),
        }
    }
    true
}

impl History {
    /// End the current drag: the next action is its own undo step.
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    pub fn new() -> Self {
        History {
            started: Some(std::time::Instant::now()),
            ..Default::default()
        }
    }

    /// Carry on from a saved construction log (a project opened again): nothing to undo, the
    /// next edit its own entry, and times going on from its last entry so they never run back.
    pub fn resume(log: Vec<LogEntry>) -> Self {
        let t_offset = log
            .iter()
            .map(|e| e.t)
            .filter(|t| t.is_finite())
            .fold(0.0, f64::max);
        History {
            log,
            t_offset,
            sealed: true,
            ..History::new()
        }
    }

    fn now(&mut self) -> f64 {
        let s = *self.started.get_or_insert_with(std::time::Instant::now);
        self.t_offset + s.elapsed().as_secs_f64()
    }

    /// Push a step on the undo stack, letting the oldest go past [`MAX_UNDO_STEPS`].
    fn push_undo(&mut self, a: Action) {
        self.steps_started += 1;
        self.undo.push(a);
        if self.undo.len() > MAX_UNDO_STEPS {
            let over = self.undo.len() - MAX_UNDO_STEPS;
            self.undo.drain(..over);
        }
    }

    /// Apply an action, push it on the undo stack and the log, and clear redo.
    pub fn apply(&mut self, g: &mut Graph, action: Action) -> Result<(), GraphError> {
        self.apply_in(g, &mut Vec::new(), &mut None, action, "")
    }

    pub fn apply_captioned(
        &mut self,
        g: &mut Graph,
        action: Action,
        caption: &str,
    ) -> Result<(), GraphError> {
        self.apply_in(g, &mut Vec::new(), &mut None, action, caption)
    }

    /// [`Self::apply_captioned`] on a graph, the project's promoted sliders and its material.
    pub fn apply_in(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
        materials: &mut Option<Materials>,
        action: Action,
        caption: &str,
    ) -> Result<(), GraphError> {
        self.apply_step(g, promoted, materials, action, caption, None)
    }

    /// [`Self::apply_in`] of a step setting a setting and what its change fills in, made for
    /// `follow_up_of`: it merges into the step before when that was made for the same one and
    /// nothing sealed the history since (one drag is one undo step).
    pub fn apply_follow_up(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
        materials: &mut Option<Materials>,
        action: Action,
        follow_up_of: FollowUpOf,
    ) -> Result<(), GraphError> {
        self.apply_step(g, promoted, materials, action, "", Some(follow_up_of))
    }

    fn apply_step(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
        materials: &mut Option<Materials>,
        action: Action,
        caption: &str,
        follow_up_of: Option<FollowUpOf>,
    ) -> Result<(), GraphError> {
        action.apply_in(g, promoted, materials)?;
        let sealed = std::mem::take(&mut self.sealed);
        // The next frame of a drag of a setting with follow-ups: the last entry was made for
        // the same setting (an undo or a redo is an entry without the marker).
        let follows = !sealed
            && follow_up_of.is_some()
            && self.redo.is_empty()
            && self
                .log
                .last()
                .is_some_and(|e| !e.undo && e.follow_up_of == follow_up_of);
        // Coalesce consecutive edits of the same parameter (slider drags) into one undo step.
        let coalesced = !sealed
            && match (self.undo.last_mut(), &action) {
                (Some(last), next) if follows => merge_follow_up(last, next),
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
                // Only edits of the same kind (two renames, two moves) coalesce, so a move cannot
                // swallow an earlier rename or collapse into its undo step.
                // A show/hide or lock toggle can only merge with the toggle straight back,
                // which cancels the step out (dropped below).
                (Some(Action::SetGroup { old, new }), Action::SetGroup { old: o2, new: g2 })
                    if new.id == g2.id
                        && self.redo.is_empty()
                        && group_fields(old, new) == group_fields(o2, g2) =>
                {
                    *new = g2.clone();
                    true
                }
                // Dragging one material setting is one step, as dragging a node's slider is.
                (
                    Some(Action::SetMaterials {
                        old: Some(a),
                        new: Some(b),
                    }),
                    Action::SetMaterials {
                        old: Some(b2),
                        new: Some(c),
                    },
                ) if b == b2 && self.redo.is_empty() && Materials::same_edit(a, b, c) => {
                    *b = c.clone();
                    true
                }
                _ => false,
            };
        // A merged step that ends where it started (hide then show, a slider dragged back)
        // changes nothing: it leaves the undo stack, and the next edit starts its own step.
        self.cancelled = coalesced && self.undo.last().is_some_and(Action::is_no_op);
        if self.cancelled {
            self.undo.pop();
            self.sealed = true;
        }
        // Coalesce the log too, so a drag is one entry and `compact` stays consistent with
        // the undo stack.
        if coalesced && let Some(last) = self.log.last_mut() {
            let merged = match (&mut last.action, &action) {
                (Action::MoveNode { new, .. }, Action::MoveNode { new: p2, .. }) => {
                    *new = *p2;
                    true
                }
                (Action::SetParam { new, .. }, Action::SetParam { new: v2, .. }) => {
                    *new = v2.clone();
                    true
                }
                (Action::SetGroup { new, .. }, Action::SetGroup { new: g2, .. }) => {
                    *new = g2.clone();
                    true
                }
                (Action::SetMaterials { new, .. }, Action::SetMaterials { new: m2, .. }) => {
                    *new = m2.clone();
                    true
                }
                (last @ Action::Group { .. }, next @ Action::Group { .. }) if follows => {
                    merge_follow_up(last, next)
                }
                _ => false,
            };
            if merged {
                if self.cancelled {
                    self.log.pop();
                }
                return Ok(());
            }
        }
        if !coalesced {
            self.push_undo(action.clone());
        }
        self.redo.clear();
        let t = self.now();
        self.log.push(LogEntry {
            t,
            action,
            caption: caption.into(),
            undo: false,
            follow_up_of,
        });
        Ok(())
    }

    /// True when the last `apply` merged into the step before and the two cancelled out, so
    /// that step is gone.
    pub fn last_cancelled(&self) -> bool {
        self.cancelled
    }

    /// How many undo steps have ever been started. It only grows (unlike [`Self::undo_depth`],
    /// which stops at [`MAX_UNDO_STEPS`]), so a caller can tell a new step from a merge.
    pub fn steps_started(&self) -> u64 {
        self.steps_started
    }

    /// How many steps undo can take.
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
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

    /// How many undos take back the newest step that `is` picks out (1: it is the newest), if
    /// one is still within undo's reach.
    pub fn undos_back_to(&self, is: impl Fn(&Action) -> bool) -> Option<usize> {
        self.undo.iter().rev().position(is).map(|i| i + 1)
    }

    pub fn undo(&mut self, g: &mut Graph) -> Result<bool, GraphError> {
        self.undo_in(g, &mut Vec::new(), &mut None)
    }

    pub fn undo_in(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
        materials: &mut Option<Materials>,
    ) -> Result<bool, GraphError> {
        // Applied before it leaves the stack: a step that fails to undo stays undoable.
        let Some(inv) = self.undo.last().map(Action::invert) else {
            return Ok(false);
        };
        inv.apply_in(g, promoted, materials)?;
        self.redo.extend(self.undo.pop());
        let t = self.now();
        self.log.push(LogEntry {
            t,
            action: inv,
            caption: String::new(),
            undo: true,
            follow_up_of: None,
        });
        Ok(true)
    }

    pub fn redo(&mut self, g: &mut Graph) -> Result<bool, GraphError> {
        self.redo_in(g, &mut Vec::new(), &mut None)
    }

    pub fn redo_in(
        &mut self,
        g: &mut Graph,
        promoted: &mut Vec<Promoted>,
        materials: &mut Option<Materials>,
    ) -> Result<bool, GraphError> {
        // Applied before it leaves the stack: a step that fails to redo stays redoable.
        let Some(a) = self.redo.last().cloned() else {
            return Ok(false);
        };
        a.apply_in(g, promoted, materials)?;
        self.redo.pop();
        self.push_undo(a.clone());
        let t = self.now();
        self.log.push(LogEntry {
            t,
            action: a,
            caption: String::new(),
            undo: false,
            follow_up_of: None,
        });
        Ok(true)
    }

    /// Rebuild a graph from a log (Replay, FR-L4). Stops after `upto` entries if given.
    pub fn replay(log: &[LogEntry], upto: Option<usize>) -> Result<Graph, GraphError> {
        let mut g = Graph::new();
        for e in log.iter().take(upto.unwrap_or(log.len())) {
            replay_entry(&mut g, &mut Vec::new(), &mut None, e)?;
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

/// True when applying `actions` in turn would change anything locked: the check the
/// assistant makes before applying a plan, so a plan is applied whole or not at all.
pub fn plan_edits_locked(g: &Graph, actions: &[Action]) -> bool {
    let mut scratch = g.clone();
    actions.iter().any(|a| {
        let locked = a.edits_locked(&scratch);
        // A step that does not apply is reported when the plan is applied for real.
        let _ = a.apply(&mut scratch);
        locked
    })
}

/// The first frozen node a plan of `actions`, applied in turn to `g`, would change (see
/// [`Action::edits_frozen`]); a frozen node the plan unfreezes first is free to change.
pub fn plan_edits_frozen(g: &Graph, actions: &[Action]) -> Option<NodeId> {
    let mut scratch = g.clone();
    actions.iter().find_map(|a| {
        let frozen = a.frozen_edited(&scratch);
        // A step that does not apply is reported when the plan is applied for real.
        let _ = a.apply(&mut scratch);
        frozen
    })
}

/// Which of a group's fields differ between `a` and `b`.
fn group_fields(a: &Group, b: &Group) -> [bool; 10] {
    [
        a.name != b.name,
        a.colour != b.colour,
        a.members != b.members,
        a.parent != b.parent,
        a.collapsed != b.collapsed,
        a.pos != b.pos,
        a.entry != b.entry,
        a.exit != b.exit,
        a.hidden != b.hidden,
        a.locked != b.locked,
    ]
}

/// Apply one log entry. Logs written before `RestoreNode` existed undid a removal with a
/// `RemoveNode` of a node no longer there, which meant "put it back"; such an undo entry is read
/// that way, and nothing else is.
pub fn replay_entry(
    g: &mut Graph,
    promoted: &mut Vec<Promoted>,
    materials: &mut Option<Materials>,
    e: &LogEntry,
) -> Result<(), GraphError> {
    if e.undo {
        legacy_undo(&e.action, g).apply_in(g, promoted, materials)
    } else {
        e.action.apply_in(g, promoted, materials)
    }
}

/// `a` with each legacy restore (a `RemoveNode` of a node absent at that point) made a
/// `RestoreNode`, working through a group's parts in order on a copy of `g`.
fn legacy_undo(a: &Action, g: &Graph) -> Action {
    match a {
        Action::RemoveNode { node, .. } if !g.nodes.contains_key(&node.id) => a.invert(),
        Action::Group { label, actions } => {
            let mut scratch = g.clone();
            let actions = actions
                .iter()
                .map(|part| {
                    let part = legacy_undo(part, &scratch);
                    // A part that fails makes the whole entry fail when it is applied for real.
                    let _ = part.apply(&mut scratch);
                    part
                })
                .collect();
            Action::Group {
                label: label.clone(),
                actions,
            }
        }
        other => other.clone(),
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
            locked: false,
            frozen: false,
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
            Action::SetFrozen {
                node: bi,
                old: false,
                new: true,
            },
        )
        .unwrap();
        assert!(g.node(bi).unwrap().frozen);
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
                groups: vec![],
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
    fn a_stroke_is_one_step_that_undoes_redoes_replays_and_respects_locks() {
        use crate::strokes::{Falloff, StrokeMode};
        let mut g = Graph::new();
        let mut h = History::new();
        let n = node(&mut g, "paint_mask");
        let id = n.id;
        h.apply(&mut g, Action::AddNode { node: n }).unwrap();
        let stroke = |x: f32| Stroke {
            mode: StrokeMode::Paint,
            radius_m: 50.0,
            strength: 1.0,
            hardness: 0.0,
            falloff: Falloff::Linear,
            points: vec![[x, 0.0], [x + 10.0, 5.0]],
            breaks: vec![],
        };
        let list = |g: &Graph| strokes_of(g.nodes[&id].params.get(STROKES_PARAM));
        let empty = g.clone();
        h.apply(
            &mut g,
            Action::AddStroke {
                node: id,
                stroke: stroke(1.0),
            },
        )
        .unwrap();
        h.apply(
            &mut g,
            Action::AddStroke {
                node: id,
                stroke: stroke(2.0),
            },
        )
        .unwrap();
        assert_eq!(list(&g).len(), 2);
        assert_eq!(h.undo_depth(), 3, "two strokes never merge into one step");
        assert_eq!(h.undo_label().as_deref(), Some("Paint stroke"));
        let both = g.clone();
        assert_eq!(History::replay(&h.log, None).unwrap(), both);
        h.undo(&mut g).unwrap();
        assert_eq!(list(&g).0.as_slice(), &[stroke(1.0)]);
        h.redo(&mut g).unwrap();
        assert_eq!(g, both);
        h.undo(&mut g).unwrap();
        h.undo(&mut g).unwrap();
        assert!(list(&g).is_empty());
        assert_eq!(
            g.nodes[&id].params.get(STROKES_PARAM),
            Some(&ParamValue::Strokes(StrokeList::default()))
        );
        assert_eq!(g.nodes.len(), empty.nodes.len());
        // Removing a stroke the node does not end with is refused and changes nothing.
        let before = g.clone();
        assert!(
            Action::RemoveStroke {
                node: id,
                stroke: stroke(9.0)
            }
            .apply(&mut g)
            .is_err()
        );
        assert_eq!(g, before);
        // A stroke on a locked node is an edit of something locked.
        g.node_mut(id).unwrap().locked = true;
        assert!(
            Action::AddStroke {
                node: id,
                stroke: stroke(3.0)
            }
            .edits_locked(&g)
        );
        assert!(
            !Action::AddStroke {
                node: id,
                stroke: stroke(3.0)
            }
            .is_no_op()
        );
        assert!(
            !Action::AddStroke {
                node: id,
                stroke: stroke(3.0)
            }
            .is_cosmetic()
        );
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
                groups: vec![],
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
        assert_eq!(h.undo_label().as_deref(), Some("Set x"));
        h.undo(&mut g).unwrap();
        // The coalesced step's `old` was None: undo removes the value, so the default is back.
        assert!(!g.node(ai).unwrap().params.contains_key("x"));
        h.redo(&mut g).unwrap();
        assert_eq!(g.node(ai).unwrap().params["x"], ParamValue::Float(5.0));
        assert_eq!(History::replay(&h.log, None).unwrap(), g);
    }

    #[test]
    fn a_failed_undo_or_redo_keeps_its_step() {
        let mut g = Graph::new();
        let mut h = History::new();
        let a = node(&mut g, "a");
        let ai = a.id;
        h.apply(&mut g, Action::AddNode { node: a }).unwrap();
        h.apply(
            &mut g,
            Action::SetBypass {
                node: ai,
                old: false,
                new: true,
            },
        )
        .unwrap();
        // The node goes behind the history's back: undoing its bypass cannot apply.
        let full = g.clone();
        g.remove_node(ai).unwrap();
        assert!(h.undo(&mut g).is_err());
        assert_eq!(
            (h.undo_depth(), h.can_redo()),
            (2, false),
            "the step is kept"
        );
        g = full;
        assert!(h.undo(&mut g).unwrap());
        assert!(h.can_redo());
        g.remove_node(ai).unwrap();
        assert!(h.redo(&mut g).is_err());
        assert!(h.can_redo(), "still there to redo");
    }

    #[test]
    fn removing_an_absent_node_or_adding_over_one_is_refused() {
        let mut g = Graph::new();
        let a = node(&mut g, "a");
        let ai = a.id;
        let add = Action::AddNode { node: a.clone() };
        add.apply(&mut g).unwrap();
        let before = g.clone();
        let mut twin = a.clone();
        twin.type_id = "other".into();
        assert_eq!(
            Action::AddNode { node: twin }.apply(&mut g),
            Err(GraphError::NodeExists(ai))
        );
        assert_eq!(g, before);
        let remove = Action::remove_node(&g, ai).unwrap();
        remove.apply(&mut g).unwrap();
        // A plan or replayed log removing it again is an error, not a restore.
        assert_eq!(remove.apply(&mut g), Err(GraphError::NoNode(ai)));
        assert!(g.nodes.is_empty());
        // Its inverse is a restore, which is refused over a node that is there.
        assert_eq!(remove.invert().describe(), "Restore a");
        remove.invert().apply(&mut g).unwrap();
        assert_eq!(g, before);
        assert_eq!(
            remove.invert().apply(&mut g),
            Err(GraphError::NodeExists(ai))
        );
    }

    #[test]
    fn a_restore_whose_wire_no_longer_fits_changes_nothing() {
        let mut g = Graph::new();
        let a = g.add_node("a", Params::new(), [0.0; 2]);
        let b = g.add_node("b", Params::new(), [0.0; 2]);
        let c = g.add_node("c", Params::new(), [0.0; 2]);
        g.connect(pin(a, 0), pin(b, 0)).unwrap();
        let remove = Action::remove_node(&g, a).unwrap();
        remove.apply(&mut g).unwrap();
        // b's input is taken by another node meanwhile.
        g.connect(pin(c, 0), pin(b, 0)).unwrap();
        let before = g.clone();
        assert!(remove.invert().apply(&mut g).is_err());
        assert_eq!(g, before);
    }

    #[test]
    fn a_legacy_log_undoing_a_removal_still_replays() {
        let mut g = Graph::new();
        let a = node(&mut g, "a");
        let ai = a.id;
        let entry = |action: Action, undo: bool| LogEntry {
            t: 0.0,
            action,
            caption: String::new(),
            undo,
            follow_up_of: None,
        };
        let add = Action::AddNode { node: a };
        add.apply(&mut g).unwrap();
        let removed = Action::remove_node(&g, ai).unwrap();
        // Before RestoreNode, the undo of a removal was logged as the removal itself, alone or
        // inside a group step.
        let log = vec![
            entry(add, false),
            entry(removed.clone(), false),
            entry(removed.clone(), true),
            entry(removed.clone(), false),
            entry(
                Action::Group {
                    label: "x".into(),
                    actions: vec![removed.clone()],
                },
                true,
            ),
        ];
        assert_eq!(History::replay(&log, None).unwrap(), g);
        // A forward entry removing an absent node is an error, never a restore.
        let bad = vec![entry(removed, false)];
        assert!(History::replay(&bad, None).is_err());
    }

    #[test]
    fn a_failing_group_part_leaves_graph_sliders_and_material_alone() {
        let mut g = Graph::new();
        let a = g.add_node("a", Params::new(), [0.0; 2]);
        let (mut promoted, mut materials) = (vec![], None);
        let before = (g.clone(), promoted.clone(), materials.clone());
        let bad = Action::Group {
            label: "x".into(),
            actions: vec![
                Action::SetMaterials {
                    old: None,
                    new: Some(Materials::starter()),
                },
                Action::remove_node(&g, a).unwrap(),
                // Fails: the node is gone by now.
                Action::SetBypass {
                    node: a,
                    old: false,
                    new: true,
                },
            ],
        };
        assert!(bad.apply_in(&mut g, &mut promoted, &mut materials).is_err());
        assert_eq!((g, promoted, materials), before);
    }

    #[test]
    fn undo_keeps_the_most_recent_steps_and_the_log_keeps_all() {
        let mut g = Graph::new();
        let n = g.add_node("t", Params::new(), [0.0; 2]);
        let mut h = History::new();
        for i in 0..MAX_UNDO_STEPS + 20 {
            h.apply(
                &mut g,
                Action::SetNote {
                    node: n,
                    old: String::new(),
                    new: i.to_string(),
                },
            )
            .unwrap();
        }
        assert_eq!(h.undo_depth(), MAX_UNDO_STEPS);
        assert_eq!(h.log.len(), MAX_UNDO_STEPS + 20);
        // Past the cap the depth stands still, but every new step is still counted.
        assert_eq!(h.steps_started(), (MAX_UNDO_STEPS + 20) as u64);
        let move_to = |x: f32| Action::MoveNode {
            node: n,
            old: [0.0; 2],
            new: [x, 0.0],
        };
        h.apply(&mut g, move_to(1.0)).unwrap();
        h.apply(&mut g, move_to(2.0)).unwrap();
        assert_eq!(
            h.steps_started(),
            (MAX_UNDO_STEPS + 21) as u64,
            "a merge is not a new step"
        );
    }

    #[test]
    fn a_resumed_log_carries_on_from_its_end() {
        let mut g = Graph::new();
        let n = g.add_node("t", Params::new(), [0.0; 2]);
        let mut h = History::new();
        let set = |old: f32, new: f32| Action::SetParam {
            node: n,
            name: "v".into(),
            old: Some(ParamValue::Float(old)),
            new: ParamValue::Float(new),
        };
        h.apply(&mut g, set(0.0, 1.0)).unwrap();
        // Opened again: nothing to undo, the next edit is its own entry, and time carries on.
        let mut log = h.log.clone();
        log.last_mut().unwrap().t = 1000.0;
        let mut r = History::resume(log.clone());
        assert!(!r.can_undo());
        r.apply(&mut g, set(1.0, 2.0)).unwrap();
        assert_eq!(&r.log[..log.len()], &log[..]);
        assert_eq!(
            r.log.len(),
            log.len() + 1,
            "never merged into a loaded entry"
        );
        assert!(r.log.last().unwrap().t >= 1000.0);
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
            follow_up_of: None,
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
        h.apply_in(
            &mut g,
            &mut promoted,
            &mut None,
            Action::AddNode { node: a },
            "",
        )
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
                &mut None,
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
            assert!(h.undo_in(&mut g, &mut promoted, &mut None).unwrap());
            assert_eq!(&promoted, want);
        }
        for want in states.iter().skip(1) {
            assert!(h.redo_in(&mut g, &mut promoted, &mut None).unwrap());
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
            replay_entry(&mut rg, &mut replayed, &mut None, e).unwrap();
        }
        assert_eq!(&replayed, states.last().unwrap());
    }

    #[test]
    fn material_edits_undo_redo_coalesce_and_round_trip_through_the_log() {
        let mut g = Graph::new();
        let a = node(&mut g, "a");
        let mut h = History::new();
        let (mut promoted, mut materials) = (vec![], None);
        h.apply_in(
            &mut g,
            &mut promoted,
            &mut materials,
            Action::AddNode { node: a },
            "",
        )
        .unwrap();
        let graph = g.clone();
        let starter = Materials::starter();
        let set = |old: &Option<Materials>, new: Option<Materials>| Action::SetMaterials {
            old: old.clone(),
            new,
        };
        let a1 = set(&materials, Some(starter.clone()));
        assert!(!a1.is_cosmetic(), "the preview changes");
        h.apply_in(&mut g, &mut promoted, &mut materials, a1, "")
            .unwrap();
        assert_eq!(h.undo_label().as_deref(), Some("Use a material"));
        // A tiling drag: three edits, one step and one log entry.
        for t in [5.0, 6.0, 7.0] {
            let mut m = materials.clone().unwrap();
            m.layers[0].tiling_m = t;
            let a = set(&materials, Some(m));
            h.apply_in(&mut g, &mut promoted, &mut materials, a, "")
                .unwrap();
        }
        assert_eq!(h.log.len(), 3);
        let mut added = materials.clone().unwrap();
        added
            .layers
            .push(crate::material::MaterialLayer::new("Mud"));
        let a = set(&materials, Some(added.clone()));
        h.apply_in(&mut g, &mut promoted, &mut materials, a, "")
            .unwrap();
        assert_eq!(h.undo_label().as_deref(), Some("Add material layer"));
        assert_eq!(g, graph, "material edits leave the graph alone");
        assert!(h.undo_in(&mut g, &mut promoted, &mut materials).unwrap());
        assert_eq!(materials.as_ref().unwrap().layers[0].tiling_m, 7.0);
        assert!(h.undo_in(&mut g, &mut promoted, &mut materials).unwrap());
        assert_eq!(materials, Some(starter));
        assert!(h.undo_in(&mut g, &mut promoted, &mut materials).unwrap());
        assert_eq!(materials, None);
        while h.redo_in(&mut g, &mut promoted, &mut materials).unwrap() {}
        assert_eq!(materials.as_ref(), Some(&added));
        for e in &h.log {
            let s = serde_json::to_string(e).unwrap();
            assert_eq!(&serde_json::from_str::<LogEntry>(&s).unwrap(), e, "{s}");
        }
        assert!(
            serde_json::to_string(&h.log[1])
                .unwrap()
                .contains(r#""op":"set_materials""#)
        );
        let mut replayed = None;
        let mut rg = Graph::new();
        for e in &h.log {
            replay_entry(&mut rg, &mut vec![], &mut replayed, e).unwrap();
        }
        assert_eq!(replayed, Some(added));
        assert_eq!(rg, graph);
    }

    #[test]
    fn a_sealed_history_starts_a_new_step() {
        let mut g = Graph::new();
        let mut h = History::new();
        let (mut promoted, mut materials) = (vec![], Some(Materials::starter()));
        // Two separate drags of the same tiling: two undo steps.
        for t in [5.0, 6.0, 7.0, 8.0] {
            if t == 7.0 {
                h.seal();
            }
            let mut m = materials.clone().unwrap();
            m.layers[0].tiling_m = t;
            let a = Action::SetMaterials {
                old: materials.clone(),
                new: Some(m),
            };
            h.apply_in(&mut g, &mut promoted, &mut materials, a, "")
                .unwrap();
        }
        assert_eq!(h.log.len(), 2);
        assert!(h.undo_in(&mut g, &mut promoted, &mut materials).unwrap());
        assert_eq!(materials.as_ref().unwrap().layers[0].tiling_m, 6.0);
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
                groups: vec![],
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
            follow_up_of: None,
        };
        let s = serde_json::to_string(&e).unwrap();
        assert_eq!(
            s,
            r#"{"t":1.5,"op":"set_bypass","node":3,"old":false,"new":true,"caption":"Try it"}"#
        );
        let back: LogEntry = serde_json::from_str(&s).unwrap();
        assert_eq!(back, e);
    }

    /// a → b → c, all added through `h`.
    fn chain(g: &mut Graph, h: &mut History) -> [NodeId; 3] {
        let ids = ["a", "b", "c"].map(|t| {
            let n = node(g, t);
            let id = n.id;
            h.apply(g, Action::AddNode { node: n }).unwrap();
            id
        });
        for w in ids.windows(2) {
            let wire = Wire {
                from: pin(w[0], 0),
                to: pin(w[1], 0),
            };
            h.apply(g, Action::Connect { wire }).unwrap();
        }
        ids
    }

    #[test]
    fn groups_create_edit_delete_undo_redo_and_replay() {
        use crate::graph::{Group, GroupId};
        let mut g = Graph::new();
        let mut h = History::new();
        let [a, b, c] = chain(&mut g, &mut h);
        let ungrouped = g.clone();
        let mut grp = Group::new(g.next_group_id(), "Valley", [b, c]);
        grp.entry = Some(pin(b, 0));
        grp.exit = Some(pin(c, 0));
        h.apply(&mut g, Action::CreateGroup { group: grp.clone() })
            .unwrap();
        assert_eq!(g.group_of(b), Some(GroupId(1)));
        assert_eq!(g.group_of(a), None);
        // A node is in at most one group.
        let clash = Group::new(GroupId(2), "x", [c]);
        assert!(
            h.apply(&mut g, Action::CreateGroup { group: clash })
                .is_err()
        );
        // Rename then add a member: edits of different kinds stay separate undo steps.
        let mut renamed = grp.clone();
        renamed.name = "Gorge".into();
        h.apply(
            &mut g,
            Action::SetGroup {
                old: grp.clone(),
                new: renamed.clone(),
            },
        )
        .unwrap();
        let mut bigger = renamed.clone();
        bigger.members.insert(a);
        h.apply(
            &mut g,
            Action::SetGroup {
                old: renamed.clone(),
                new: bigger.clone(),
            },
        )
        .unwrap();
        assert_eq!(g.groups[&grp.id], bigger);
        assert_eq!(h.undo_label().as_deref(), Some("Change group members"));
        h.undo(&mut g).unwrap();
        assert_eq!(
            g.groups[&grp.id], renamed,
            "the member change is its own step"
        );
        h.redo(&mut g).unwrap();
        let grouped = g.clone();
        assert_eq!(History::replay(&h.log, None).unwrap(), grouped);
        // Ungroup leaves the nodes and wires exactly as they were.
        h.apply(
            &mut g,
            Action::DeleteGroup {
                group: bigger.clone(),
            },
        )
        .unwrap();
        assert_eq!(g, ungrouped);
        h.undo(&mut g).unwrap();
        assert_eq!(g, grouped);
        for e in &h.log {
            let s = serde_json::to_string(e).unwrap();
            assert_eq!(&serde_json::from_str::<LogEntry>(&s).unwrap(), e, "{s}");
        }
        assert_eq!(History::replay(&h.log, None).unwrap(), grouped);
        assert_eq!(
            History::replay(&History::compact(&h.log), None).unwrap(),
            grouped
        );
    }

    #[test]
    fn nested_groups_take_members_from_their_parent() {
        use crate::graph::Group;
        let mut g = Graph::new();
        let mut h = History::new();
        let [a, b, c] = chain(&mut g, &mut h);
        let outer = Group::new(g.next_group_id(), "Outer", [a, b, c]);
        h.apply(
            &mut g,
            Action::CreateGroup {
                group: outer.clone(),
            },
        )
        .unwrap();
        let mut inner = Group::new(g.next_group_id(), "Inner", [b]);
        inner.parent = Some(outer.id);
        h.apply(
            &mut g,
            Action::CreateGroup {
                group: inner.clone(),
            },
        )
        .unwrap();
        assert_eq!(g.group_of(b), Some(inner.id));
        assert_eq!(g.groups[&outer.id].members.len(), 2);
        assert_eq!(g.group_nodes(outer.id).len(), 3);
        // The outer group cannot go while a group sits inside it.
        let now = g.groups[&outer.id].clone();
        assert!(h.apply(&mut g, Action::DeleteGroup { group: now }).is_err());
        // Nor can it be put inside its own child.
        let mut looped = g.groups[&outer.id].clone();
        looped.parent = Some(inner.id);
        let old = g.groups[&outer.id].clone();
        assert!(
            h.apply(&mut g, Action::SetGroup { old, new: looped })
                .is_err()
        );
        h.apply(&mut g, Action::DeleteGroup { group: inner })
            .unwrap();
        assert_eq!(g.group_of(b), Some(outer.id), "back to the parent");
    }

    #[test]
    fn deleting_a_member_undo_and_redo_round_trip_its_group() {
        use crate::graph::Group;
        let mut g = Graph::new();
        let mut h = History::new();
        let [_, b, c] = chain(&mut g, &mut h);
        let mut grp = Group::new(g.next_group_id(), "G", [b, c]);
        grp.entry = Some(pin(b, 0));
        grp.exit = Some(pin(c, 0));
        h.apply(&mut g, Action::CreateGroup { group: grp.clone() })
            .unwrap();
        let before = g.clone();
        for gone in [c, b] {
            let remove = Action::remove_node(&g, gone).unwrap();
            h.apply(&mut g, remove).unwrap();
            let after = g.clone();
            let left = &g.groups[&grp.id];
            assert!(!left.members.contains(&gone));
            if gone == c {
                assert_eq!(left.exit, None);
                assert_eq!(left.entry, grp.entry);
            } else {
                assert_eq!(left.entry, None);
            }
            h.undo(&mut g).unwrap();
            assert_eq!(g, before, "undo restores membership, entry and exit");
            h.redo(&mut g).unwrap();
            assert_eq!(g, after);
            h.undo(&mut g).unwrap();
        }
        // Replay and JSON of the log agree.
        assert_eq!(History::replay(&h.log, None).unwrap(), before);
        for e in &h.log {
            let s = serde_json::to_string(e).unwrap();
            assert_eq!(&serde_json::from_str::<LogEntry>(&s).unwrap(), e, "{s}");
        }
    }

    #[test]
    fn only_group_edits_of_the_same_kind_coalesce() {
        use crate::graph::{Group, GroupId};
        let mut g = Graph::new();
        let mut h = History::new();
        let [_, b, c] = chain(&mut g, &mut h);
        let grp = Group::new(GroupId(1), "Valley", [b, c]);
        h.apply(&mut g, Action::CreateGroup { group: grp.clone() })
            .unwrap();
        let set = |h: &mut History, g: &mut Graph, f: &dyn Fn(&mut Group)| {
            let old = g.groups[&GroupId(1)].clone();
            let mut new = old.clone();
            f(&mut new);
            h.apply(g, Action::SetGroup { old, new }).unwrap();
        };
        set(&mut h, &mut g, &|x| x.name = "Gorge".into());
        let renamed = g.groups[&GroupId(1)].clone();
        // Two moves coalesce with each other, but not into the rename before them.
        set(&mut h, &mut g, &|x| x.pos = [10.0, 0.0]);
        set(&mut h, &mut g, &|x| x.pos = [20.0, 0.0]);
        h.undo(&mut g).unwrap();
        assert_eq!(
            g.groups[&GroupId(1)],
            renamed,
            "the rename survives undoing the move"
        );
        h.undo(&mut g).unwrap();
        assert_eq!(g.groups[&GroupId(1)], grp);
        // Two renames in a row are one step, like a slider drag.
        set(&mut h, &mut g, &|x| x.name = "A".into());
        set(&mut h, &mut g, &|x| x.name = "B".into());
        h.undo(&mut g).unwrap();
        assert_eq!(g.groups[&GroupId(1)], grp);
    }

    #[test]
    fn a_step_of_only_cosmetic_parts_is_cosmetic() {
        use crate::graph::{Group, GroupId};
        let old = Group::new(GroupId(1), "G", [NodeId(1)]);
        let mut new = old.clone();
        new.pos = [10.0, 20.0];
        let move_group = Action::Group {
            label: "Move group".into(),
            actions: vec![
                Action::MoveNode {
                    node: NodeId(1),
                    old: [0.0; 2],
                    new: [10.0, 20.0],
                },
                Action::SetGroup {
                    old: old.clone(),
                    new: new.clone(),
                },
            ],
        };
        assert!(move_group.is_cosmetic());
        new.name = "H".into();
        let rename = Action::Group {
            label: "x".into(),
            actions: vec![Action::SetGroup { old, new }],
        };
        assert!(!rename.is_cosmetic());
        assert!(
            !Action::Group {
                label: "empty".into(),
                actions: vec![]
            }
            .is_cosmetic()
        );
    }

    #[test]
    fn collapsing_or_moving_a_group_is_cosmetic() {
        use crate::graph::{Group, GroupId};
        let old = Group::new(GroupId(1), "G", [NodeId(1)]);
        let mut new = old.clone();
        new.collapsed = true;
        new.pos = [10.0, 20.0];
        let a = Action::SetGroup {
            old: old.clone(),
            new: new.clone(),
        };
        assert!(a.is_cosmetic());
        assert_eq!(a.describe(), "Collapse group");
        new.name = "H".into();
        assert!(!Action::SetGroup { old, new }.is_cosmetic());
    }

    #[test]
    fn locks_and_hiding_are_undoable_and_only_hiding_recooks() {
        use crate::graph::{Group, GroupId};
        let old = Group::new(GroupId(1), "G", [NodeId(1)]);
        let mut hidden = old.clone();
        hidden.hidden = true;
        let hide = Action::SetGroup {
            old: old.clone(),
            new: hidden,
        };
        assert!(!hide.is_cosmetic(), "hiding changes what cooks");
        assert_eq!(hide.describe(), "Hide group");
        assert_eq!(hide.invert().describe(), "Show group");
        let mut locked = old.clone();
        locked.locked = true;
        let lock = Action::SetGroup { old, new: locked };
        assert!(lock.is_cosmetic());
        assert_eq!(lock.describe(), "Lock group");
        let mut g = Graph::new();
        let n = g.add_node("t", Params::new(), [0.0; 2]);
        let a = Action::SetLocked {
            node: n,
            old: false,
            new: true,
        };
        assert!(a.is_cosmetic());
        a.apply(&mut g).unwrap();
        assert!(g.is_locked(n));
        assert_eq!(a.invert().describe(), "Unlock");
        a.invert().apply(&mut g).unwrap();
        assert!(!g.is_locked(n));
    }

    #[test]
    fn edits_to_locked_things_are_recognised() {
        use crate::graph::{Group, GroupId};
        let mut g = Graph::new();
        let a = g.add_node("t", Params::new(), [0.0; 2]);
        let b = g.add_node("t", Params::new(), [0.0; 2]);
        let free = g.add_node("t", Params::new(), [0.0; 2]);
        g.connect(pin(a, 0), pin(b, 0)).unwrap();
        let gid = GroupId(1);
        g.create_group(Group::new(gid, "G", [b])).unwrap();
        g.groups.get_mut(&gid).unwrap().locked = true;
        let set = |node| Action::SetParam {
            node,
            name: "v".into(),
            old: None,
            new: crate::ParamValue::Float(1.0),
        };
        let mv = |node| Action::MoveNode {
            node,
            old: [0.0; 2],
            new: [1.0; 2],
        };
        assert!(set(b).edits_locked(&g) && mv(b).edits_locked(&g));
        assert!(!set(free).edits_locked(&g) && !mv(a).edits_locked(&g));
        let wire = crate::Wire {
            from: pin(a, 0),
            to: pin(b, 0),
        };
        assert!(
            Action::Disconnect { wire }.edits_locked(&g),
            "wiring into it"
        );
        assert!(Action::remove_node(&g, b).unwrap().edits_locked(&g));
        let grouped = Action::Group {
            label: "x".into(),
            actions: vec![set(free), mv(b)],
        };
        assert!(grouped.edits_locked(&g), "any part");
        // The group: renaming or taking members is refused; collapse, show and unlock are not.
        let old = g.groups[&gid].clone();
        let with = |f: &dyn Fn(&mut Group)| {
            let mut new = old.clone();
            f(&mut new);
            Action::SetGroup {
                old: old.clone(),
                new,
            }
            .edits_locked(&g)
        };
        assert!(with(&|x| x.name = "H".into()));
        assert!(with(&|x| x.pos = [5.0, 5.0]));
        assert!(with(&|x| {
            x.members.insert(free);
        }));
        assert!(!with(&|x| x.collapsed = true));
        assert!(!with(&|x| x.hidden = true));
        assert!(!with(&|x| x.locked = false));
        assert!(Action::DeleteGroup { group: old.clone() }.edits_locked(&g));
        // A locked node outside any group, and its own toggles.
        g.node_mut(free).unwrap().locked = true;
        assert!(set(free).edits_locked(&g));
        for ok in [
            Action::SetBypass {
                node: free,
                old: false,
                new: true,
            },
            Action::SetLocked {
                node: free,
                old: true,
                new: false,
            },
        ] {
            assert!(!ok.edits_locked(&g));
        }
    }

    #[test]
    fn a_merged_step_that_ends_where_it_began_is_dropped() {
        use crate::graph::{Group, GroupId};
        let mut g = Graph::new();
        let n = g.add_node("t", Params::new(), [0.0; 2]);
        g.create_group(Group::new(GroupId(1), "G", [n])).unwrap();
        let mut h = History::new();
        let set = |old: f32, new: f32| Action::SetParam {
            node: n,
            name: "v".into(),
            old: Some(crate::ParamValue::Float(old)),
            new: crate::ParamValue::Float(new),
        };
        // A slider dragged away and back.
        h.apply(&mut g, set(1.0, 2.0)).unwrap();
        h.apply(&mut g, set(2.0, 1.0)).unwrap();
        assert!(h.last_cancelled() && !h.can_undo() && h.log.is_empty());
        // Hide then show.
        let shown = g.groups[&GroupId(1)].clone();
        let mut hidden = shown.clone();
        hidden.hidden = true;
        h.apply(
            &mut g,
            Action::SetGroup {
                old: shown.clone(),
                new: hidden.clone(),
            },
        )
        .unwrap();
        assert!(!h.last_cancelled());
        h.apply(
            &mut g,
            Action::SetGroup {
                old: hidden,
                new: shown,
            },
        )
        .unwrap();
        assert!(h.last_cancelled() && !h.can_undo() && h.log.is_empty());
        // The next edit starts its own step rather than merging into an older one.
        h.apply(&mut g, set(1.0, 3.0)).unwrap();
        assert_eq!(h.undo_depth(), 1);
    }

    #[test]
    fn a_cancelled_step_seals_so_the_next_edit_starts_its_own() {
        let mut g = Graph::new();
        let n = g.add_node("t", Params::new(), [0.0; 2]);
        let mut h = History::new();
        let set = |old: f32, new: f32| Action::SetParam {
            node: n,
            name: "v".into(),
            old: Some(crate::ParamValue::Float(old)),
            new: crate::ParamValue::Float(new),
        };
        let mv = |old: f32, new: f32| Action::MoveNode {
            node: n,
            old: [old, 0.0],
            new: [new, 0.0],
        };
        h.apply(&mut g, set(1.0, 2.0)).unwrap();
        h.apply(&mut g, mv(0.0, 5.0)).unwrap();
        h.apply(&mut g, mv(5.0, 0.0)).unwrap();
        assert!(h.last_cancelled());
        h.apply(&mut g, set(2.0, 3.0)).unwrap();
        assert_eq!(h.undo_depth(), 2, "not merged into the first set");
    }

    #[test]
    fn a_no_op_is_exact_to_the_bit() {
        let n = NodeId(1);
        let set = |old: f32, new: f32| Action::SetParam {
            node: n,
            name: "v".into(),
            old: Some(crate::ParamValue::Float(old)),
            new: crate::ParamValue::Float(new),
        };
        assert!(set(1.0, 1.0).is_no_op());
        assert!(!set(0.0, -0.0).is_no_op());
        let mv = Action::MoveNode {
            node: n,
            old: [0.0, 0.0],
            new: [-0.0, 0.0],
        };
        assert!(!mv.is_no_op());
    }

    #[test]
    fn a_plan_is_locked_when_any_step_is() {
        let mut g = Graph::new();
        let a = g.add_node("t", Params::new(), [0.0; 2]);
        let b = g.add_node("t", Params::new(), [0.0; 2]);
        g.node_mut(b).unwrap().locked = true;
        let wire = |to| Action::Connect {
            wire: crate::Wire {
                from: pin(a, 0),
                to: pin(to, 0),
            },
        };
        let c = NodeId(g.next_id);
        let add = Action::AddNode {
            node: Node {
                id: c,
                type_id: "t".into(),
                params: Params::new(),
                pos: [0.0; 2],
                bypass: false,
                note: String::new(),
                locked: false,
                frozen: false,
            },
        };
        // Wiring into a node the plan adds is fine; wiring into the locked one is not.
        assert!(!plan_edits_locked(&g, &[add.clone(), wire(c)]));
        assert!(plan_edits_locked(&g, &[add, wire(c), wire(b)]));
    }

    #[test]
    fn a_frozen_node_refuses_setting_stroke_and_bypass_edits_only() {
        let mut g = Graph::new();
        let a = g.add_node("a", Params::new(), [0.0; 2]);
        let b = g.add_node("b", Params::new(), [0.0; 2]);
        let set = |node| Action::SetParam {
            node,
            name: "v".into(),
            old: None,
            new: ParamValue::Float(1.0),
        };
        let bypass = Action::SetBypass {
            node: a,
            old: false,
            new: true,
        };
        assert!(!set(a).edits_frozen(&g) && !bypass.edits_frozen(&g));
        let freeze = Action::SetFrozen {
            node: a,
            old: false,
            new: true,
        };
        assert!(!freeze.edits_locked(&g) && !freeze.edits_frozen(&g));
        let mut h = History::new();
        h.apply(&mut g, freeze.clone()).unwrap();
        assert_eq!(freeze.describe(), "Freeze");
        assert_eq!(freeze.invert().describe(), "Unfreeze");
        assert!(set(a).edits_frozen(&g) && bypass.edits_frozen(&g));
        assert!(!set(b).edits_frozen(&g), "only the frozen node");
        let grouped = Action::Group {
            label: "x".into(),
            actions: vec![set(b), set(a)],
        };
        assert!(grouped.edits_frozen(&g), "any part");
        let mv = Action::MoveNode {
            node: a,
            old: [0.0; 2],
            new: [1.0, 1.0],
        };
        assert!(!mv.edits_frozen(&g), "a frozen node still moves");
        // Unfreezing is never refused, and undo takes the freeze off.
        assert!(!freeze.invert().edits_frozen(&g));
        h.undo(&mut g).unwrap();
        assert!(!g.nodes[&a].frozen);
    }

    #[test]
    fn removing_a_node_is_refused_when_it_feeds_a_locked_node() {
        let mut g = Graph::new();
        let a = g.add_node("t", Params::new(), [0.0; 2]);
        let b = g.add_node("t", Params::new(), [0.0; 2]);
        g.connect(pin(a, 0), pin(b, 0)).unwrap();
        g.node_mut(b).unwrap().locked = true;
        assert!(Action::remove_node(&g, a).unwrap().edits_locked(&g));
        // Fed by a locked node is fine: only the removed node's own inputs go.
        g.node_mut(b).unwrap().locked = false;
        g.node_mut(a).unwrap().locked = true;
        assert!(!Action::remove_node(&g, b).unwrap().edits_locked(&g));
    }

    /// One frame of a drag of `kind` that also sets `rule`, as a step of `SetParam`s.
    fn frame_step(g: &Graph, n: NodeId, kind: f32, rule: f32) -> Action {
        let set = |name: &str, new: f32| Action::SetParam {
            node: n,
            name: name.into(),
            old: g.nodes[&n].params.get(name).cloned(),
            new: ParamValue::Float(new),
        };
        Action::Group {
            label: "Set Kind".into(),
            actions: vec![set("kind", kind), set("rule", rule)],
        }
    }

    #[test]
    fn follow_up_steps_for_one_setting_merge_until_sealed_and_plain_groups_never() {
        let mut g = Graph::new();
        let n = g.add_node("t", Params::new(), [0.0, 0.0]);
        let mut h = History::new();
        let key = (n, "kind".to_string());
        for v in [1.0, 2.0, 3.0] {
            let a = frame_step(&g, n, v, v * 10.0);
            h.apply_follow_up(&mut g, &mut vec![], &mut None, a, key.clone())
                .unwrap();
        }
        assert_eq!(h.undo_depth(), 1, "one drag, one step");
        assert_eq!(h.log.len(), 1, "and one log entry");
        assert_eq!(h.undo_label().as_deref(), Some("Set Kind"));
        assert_eq!(h.log[0].follow_up_of, Some(key.clone()));
        h.seal();
        let a = frame_step(&g, n, 4.0, 40.0);
        h.apply_follow_up(&mut g, &mut vec![], &mut None, a, key.clone())
            .unwrap();
        assert_eq!(h.undo_depth(), 2, "after a seal, a new step");
        h.undo(&mut g).unwrap();
        assert_eq!(g.nodes[&n].params["kind"], ParamValue::Float(3.0));
        h.undo(&mut g).unwrap();
        assert!(
            !g.nodes[&n].params.contains_key("kind"),
            "the first old value kept"
        );
        // The same groups applied as plain steps (a Path editor's edits) stay apart.
        let mut h = History::new();
        for v in [1.0, 2.0] {
            let a = frame_step(&g, n, v, v);
            h.apply(&mut g, a).unwrap();
        }
        assert_eq!(h.undo_depth(), 2);
    }

    #[test]
    fn the_follow_up_marker_is_written_only_when_used_and_old_logs_still_read() {
        let old = r#"{"t":1.0,"op":"set_bypass","node":3,"old":false,"new":true}"#;
        let e: LogEntry = serde_json::from_str(old).unwrap();
        assert_eq!(e.follow_up_of, None);
        assert!(!serde_json::to_string(&e).unwrap().contains("follow_up_of"));
        let marked = LogEntry {
            follow_up_of: Some((NodeId(3), "kind".into())),
            ..e
        };
        let text = serde_json::to_string(&marked).unwrap();
        let back: LogEntry = serde_json::from_str(&text).unwrap();
        assert_eq!(back.follow_up_of, marked.follow_up_of);
    }
}
