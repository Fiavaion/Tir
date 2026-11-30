//! The project being edited and everything the panels and the canvas change about it: one
//! undoable step per edit, the unsaved-changes count, Replay and the messages for the user.

use crate::notices::{Level, Notices};
use crate::{FROZEN, Mode, locked_message, save_mode};
use std::collections::HashMap;
use std::sync::Arc;
use tir_core::{Action, Graph, NodeId, ParamValue, Registry};
use tir_project::Project;

/// Everything the canvas viewer and panels mutate. Kept separate from GPU state so the snarl
/// viewer can borrow it mutably while the widget runs.
pub struct Core {
    pub project: Project,
    pub registry: Arc<Registry>,
    pub selected: Option<NodeId>,
    /// The palette's Select tool was chosen while this Paint Mask or Path was selected: its
    /// brush or path editor is put away until another tool is chosen or another node selected.
    pub(crate) tool_put_away: Option<NodeId>,
    /// The Paint Mask whose brush was taken up by an explicit Paint entry (the node menu or
    /// the details panel): its brush works in every mode while it stays selected.
    pub(crate) brush_entered: Option<NodeId>,
    pub solo: Option<NodeId>,
    /// A node a lesson points at ("Show me the node"); stays until something replaces it.
    pub highlight: Option<NodeId>,
    /// The node under the pointer in the sliders panel this frame; shown before `highlight`.
    pub hovered: Option<NodeId>,
    pub thumbs: HashMap<NodeId, egui::TextureHandle>,
    /// What nodes warned in the newest complete cook (a simulation that hit its step cap):
    /// shown as a badge on the node and in its details. Only nodes with a warning are here.
    pub node_warnings: HashMap<NodeId, Vec<String>>,
    pub pending: Vec<Action>,
    /// Bumps on every structural change (nodes/wires); the canvas rebuilds its snarl.
    pub structure_rev: u64,
    /// Bumps on any change that needs a recook, including view-only ones (solo, preview size,
    /// Replay).
    pub cook_rev: u64,
    /// Bumps only when the project's own terrain changes (an edit, undo or redo that recooks,
    /// or another project): what "Send after every change" follows.
    pub(crate) terrain_rev: u64,
    /// The status line: what just happened. It clears itself after a while (see
    /// [`crate::notices::StatusClock`]); problems that must stay go in `notices`.
    pub status: String,
    /// Messages that stay until dismissed or their cause is gone.
    pub notices: Notices,
    pub beginner_palette: bool,
    pub mode: Mode,
    pub search: String,
    pub replay: Option<ReplayState>,
    /// Bumps when a project is loaded, so the canvas view state starts fresh.
    pub load_count: u64,
    /// Which version of the project is open. Every change (edit, undo, redo, a remembered
    /// view) gives it a fresh number from `revision`, so two different versions never share
    /// one; a step that cancels out (hide then show) puts back the number from before it.
    /// Compared with `saved_state` to tell whether there is anything unsaved.
    state: u64,
    saved_state: u64,
    /// Bumps on every change to the project and never goes back, for caches keyed on the
    /// project's state and as the source of `state` numbers.
    pub(crate) revision: u64,
    /// The open undo step, while it can still merge: the history's step count when it began
    /// ([`tir_core::History::steps_started`], which keeps counting past the undo cap) and
    /// `state` before it.
    step_base: Option<(u64, u64)>,
    /// Freezes and unfreezes made by edits, undo and redo since the engine last synced its
    /// holds, in order (see [`tir_core::Engine::sync_frozen_after`]).
    pub(crate) hold_events: Vec<tir_core::HoldEvent>,
}

pub struct ReplayState {
    pub pos: usize,
    pub playing: bool,
    pub speed: f32,
    pub last_tick: f64,
    pub graph: Graph,
}

/// True when undoing or redoing `a` needs the canvas rebuilt: it adds or removes nodes or
/// wires, or moves a node or a group (the canvas keeps its own positions).
fn rebuilds_canvas_on_undo(a: &Action) -> bool {
    match a {
        Action::MoveNode { .. } => true,
        Action::SetGroup { old, new } if old.pos != new.pos => true,
        Action::Group { actions, .. } => actions.iter().any(rebuilds_canvas_on_undo),
        a => !edits_in_place(a),
    }
}

/// Where Replay's ◀ and ▶| (and playing) go from `pos`: one step, then on past cosmetic entries
/// (moves, notes, slider edits), so every stop shows the graph change. Cosmetic entries are
/// still applied by [`tir_core::History::replay`], so node positions stay right. What counts as
/// cosmetic is [`cosmetic`], the same test the cook uses.
pub(crate) fn replay_step(
    log: &[tir_core::LogEntry],
    graph: &Graph,
    registry: &Registry,
    pos: usize,
    forward: bool,
) -> usize {
    let cosmetic = |p: usize| {
        p > 0
            && log
                .get(p - 1)
                .is_some_and(|e| cosmetic(&e.action, graph, registry))
    };
    let mut p = pos.min(log.len());
    if forward {
        p = (p + 1).min(log.len());
        while p < log.len() && cosmetic(p) {
            p += 1;
        }
    } else {
        p = p.saturating_sub(1);
        while cosmetic(p) {
            p -= 1;
        }
    }
    p
}

/// Nothing to recook: a cosmetic edit, or a setting that never changes what its node makes
/// (a Paint Mask's layer name or colour, a path's name). The cook, undo and Replay all ask this.
pub(crate) fn cosmetic(a: &Action, graph: &Graph, registry: &Registry) -> bool {
    a.is_cosmetic()
        || match a {
            // Renaming a path changes nothing the Path makes.
            Action::SetParam {
                name,
                old: Some(ParamValue::Paths(o)),
                new: ParamValue::Paths(n),
                ..
            } if name == tir_core::PATHS_PARAM => o.same_geometry(n),
            Action::SetParam { node, name, .. } => graph
                .nodes
                .get(node)
                .and_then(|n| registry.schema(&n.type_id))
                .and_then(|s| s.param_schema(name))
                .is_some_and(|p| p.display_only),
            Action::Group { actions, .. } => {
                !actions.is_empty() && actions.iter().all(|a| cosmetic(a, graph, registry))
            }
            _ => false,
        }
}

/// True when an action only edits nodes in place (no nodes or wires added or removed).
fn edits_in_place(a: &Action) -> bool {
    match a {
        Action::SetParam { .. }
        | Action::MoveNode { .. }
        | Action::SetNote { .. }
        | Action::SetLocked { .. }
        | Action::SetFrozen { .. }
        | Action::SetPromoted { .. }
        | Action::SetMaterials { .. }
        | Action::AddStroke { .. }
        | Action::RemoveStroke { .. } => true,
        // Moving a group: the canvas has already moved it.
        Action::SetGroup { old, new } => {
            let mut moved = old.clone();
            moved.pos = new.pos;
            moved == *new
        }
        Action::Group { actions, .. } => actions.iter().all(edits_in_place),
        _ => false,
    }
}

/// Label of the Edit menu item and of its undo step.
pub const NEW_SEEDS: &str = "New seeds for everything";

/// One undoable step that gives every Seed parameter in `graph` a new value in 1..=9999 (the
/// range of a promoted seed slider), different from its current one. `salt` picks the values.
/// Locked and frozen nodes keep their seeds; the other values are how many of each were
/// skipped.
pub fn new_seeds_action(
    graph: &Graph,
    registry: &Registry,
    salt: u64,
) -> (Option<Action>, usize, usize) {
    use tir_core::{ParamKind, ParamValue};
    let mut actions = vec![];
    let (mut locked, mut frozen) = (0, 0);
    for (id, node) in &graph.nodes {
        let Some(schema) = registry.schema(&node.type_id) else {
            continue;
        };
        let seeded = schema
            .params
            .iter()
            .any(|p| matches!(p.kind, ParamKind::Seed { .. }));
        if seeded && graph.is_locked(*id) {
            locked += 1;
            continue;
        }
        if seeded && node.frozen {
            frozen += 1;
            continue;
        }
        for p in &schema.params {
            if !matches!(p.kind, ParamKind::Seed { .. }) {
                continue;
            }
            let old = node
                .params
                .get(&p.name)
                .cloned()
                .unwrap_or_else(|| p.default_value());
            let h = tir_core::hash::fnv64(format!("{salt}/{}/{}", id.0, p.name).as_bytes());
            let mut new = (h % 9999) as i32 + 1;
            if old == ParamValue::Int(new) {
                new = new % 9999 + 1;
            }
            actions.push(Action::SetParam {
                node: *id,
                name: p.name.clone(),
                old: Some(old),
                new: ParamValue::Int(new),
            });
        }
    }
    let action = (!actions.is_empty()).then(|| Action::Group {
        label: NEW_SEEDS.into(),
        actions,
    });
    (action, locked, frozen)
}

impl Core {
    pub fn new(project: Project, registry: Arc<Registry>, mode: Mode) -> Core {
        Core {
            project,
            registry,
            selected: None,
            tool_put_away: None,
            brush_entered: None,
            solo: None,
            highlight: None,
            hovered: None,
            thumbs: HashMap::new(),
            node_warnings: HashMap::new(),
            pending: vec![],
            structure_rev: 1,
            cook_rev: 1,
            terrain_rev: 1,
            status: String::new(),
            notices: Notices::default(),
            beginner_palette: mode == Mode::Learning,
            mode,
            search: String::new(),
            replay: None,
            load_count: 0,
            state: 0,
            saved_state: 0,
            revision: 0,
            step_base: None,
            hold_events: vec![],
        }
    }

    /// The open project has changes that are not saved: edits since it was loaded or last
    /// saved, including in an untitled copy.
    pub fn is_dirty(&self) -> bool {
        self.state != self.saved_state
    }

    /// A fresh `state` number for a change.
    fn changed(&mut self) {
        self.revision += 1;
        self.state = self.revision;
    }

    /// Something outside the history (such as the remembered light and camera) changed.
    pub fn mark_changed(&mut self) {
        self.changed();
        // A step cancelled after this must not wind back over this change.
        self.step_base = None;
    }

    /// The project was just saved where it lives, with a real save's bookkeeping (the open
    /// undo step ends; see [`Self::begin_save`]).
    pub fn mark_saved(&mut self) {
        let v = self.begin_save();
        self.mark_saved_as_of(v);
    }

    /// Apply one edit as one undo step, checked against the node schemas. An edit to a locked
    /// node or group, or one that does not fit the schemas, is refused with a status message,
    /// and the canvas is rebuilt so anything dragged goes back.
    pub fn apply(&mut self, action: Action) {
        self.apply_step(action, None);
    }

    /// [`Self::apply`] of a step setting a setting and what its change fills in, made for
    /// `follow_up_of`: the frames of one drag of it merge into one undo step until sealed (see
    /// [`tir_core::History::apply_follow_up`]).
    pub(crate) fn apply_follow_up(&mut self, action: Action, follow_up_of: tir_core::FollowUpOf) {
        self.apply_step(action, Some(follow_up_of));
    }

    fn apply_step(&mut self, action: Action, follow_up_of: Option<tir_core::FollowUpOf>) {
        if action.edits_locked(&self.project.graph) {
            self.status = locked_message(self.mode).into();
            self.structure_rev += 1;
            return;
        }
        if action.edits_frozen(&self.project.graph) {
            self.status = FROZEN.into();
            return;
        }
        // Checked against the node schemas: a setting the node does not have, a value of the
        // wrong kind or a wire that does not fit is never written; numbers are kept in range.
        let action = match action.validated(&self.project.graph, &self.registry) {
            Ok(a) => a,
            Err(e) => {
                self.status = format!("That change was not made: {e}.");
                self.structure_rev += 1;
                return;
            }
        };
        let structural = !edits_in_place(&action);
        let cosmetic = self.cosmetic(&action);
        let p = &mut self.project;
        let steps = p.history.steps_started();
        let applied = match follow_up_of {
            Some(f) => p.history.apply_follow_up(
                &mut p.graph,
                &mut p.promoted,
                &mut p.materials,
                action.clone(),
                f,
            ),
            None => p.history.apply_in(
                &mut p.graph,
                &mut p.promoted,
                &mut p.materials,
                action.clone(),
                "",
            ),
        };
        match applied {
            Ok(()) => {
                self.hold_events.push(tir_core::HoldEvent::RedoCleared);
                let edit = tir_core::HoldStep::Edit;
                tir_core::HoldEvent::of(&action, edit, &p.graph, &mut self.hold_events);
                let now = p.history.steps_started();
                let cancelled = p.history.last_cancelled();
                if now != steps {
                    self.step_base = Some((now, self.state));
                }
                // A step that cancelled out (hide then show) leaves the project as it was
                // when that step began: the version from before it, saved or not.
                match self.step_base {
                    Some((step, before)) if cancelled && step == now => {
                        self.revision += 1;
                        self.state = before;
                        self.step_base = None;
                    }
                    _ => self.changed(),
                }
                if structural {
                    self.structure_rev += 1;
                }
                if !cosmetic {
                    self.cook_rev += 1;
                    self.terrain_rev += 1;
                }
            }
            Err(e) => self.status = format!("{e}"),
        }
    }

    /// A save is starting: the open undo step ends here (an edit after the save never merges
    /// into one from before it), and the version being saved is returned for
    /// [`Self::mark_saved_as_of`].
    pub(crate) fn begin_save(&mut self) -> u64 {
        self.project.history.seal();
        self.step_base = None;
        self.state
    }

    /// A save of version `state` has finished: changes made while it was being written still
    /// count as unsaved.
    pub(crate) fn mark_saved_as_of(&mut self, state: u64) {
        self.saved_state = state;
    }

    /// Why undo and redo do nothing now, if they do not: during Replay the canvas shows the
    /// replayed graph, so an undo would change the real project unseen.
    fn history_refusal(&self) -> Option<&'static str> {
        self.replay
            .is_some()
            .then_some("Undo and redo are off while Replay is on. Exit Replay first.")
    }

    /// Leave Replay (the "Exit replay" button, and anything that must leave it): the live
    /// graph shows and cooks again.
    pub(crate) fn exit_replay(&mut self) -> Option<ReplayState> {
        let r = self.replay.take();
        if r.is_some() {
            self.structure_rev += 1;
            self.cook_rev += 1;
        }
        r
    }

    /// Go back into the Replay `r` left by [`Self::exit_replay`].
    pub(crate) fn resume_replay(&mut self, r: ReplayState) {
        self.replay = Some(r);
        self.structure_rev += 1;
        self.cook_rev += 1;
    }

    pub fn undo(&mut self) {
        if let Some(why) = self.history_refusal() {
            self.status = why.into();
            return;
        }
        self.step_base = None;
        let p = &mut self.project;
        match p
            .history
            .undo_in(&mut p.graph, &mut p.promoted, &mut p.materials)
        {
            Ok(true) => self.after_undo_or_redo(tir_core::HoldStep::Undo),
            Ok(false) => {}
            Err(e) => self.status = format!("Undo failed: {e}"),
        }
    }

    /// Rebuild and recook only for what the step just undone or redone (the last log entry)
    /// changed: a slider edit does neither, a parameter change only recooks.
    fn after_undo_or_redo(&mut self, step: tir_core::HoldStep) {
        self.changed();
        let Some(a) = self.project.history.log.last().map(|e| &e.action) else {
            return;
        };
        tir_core::HoldEvent::of(a, step, &self.project.graph, &mut self.hold_events);
        let (rebuild, recook) = (rebuilds_canvas_on_undo(a), !self.cosmetic(a));
        if rebuild {
            self.structure_rev += 1;
        }
        if recook {
            self.cook_rev += 1;
            self.terrain_rev += 1;
        }
    }

    /// See [`cosmetic`].
    fn cosmetic(&self, a: &Action) -> bool {
        cosmetic(a, &self.project.graph, &self.registry)
    }

    pub fn redo(&mut self) {
        if let Some(why) = self.history_refusal() {
            self.status = why.into();
            return;
        }
        self.step_base = None;
        let p = &mut self.project;
        match p
            .history
            .redo_in(&mut p.graph, &mut p.promoted, &mut p.materials)
        {
            Ok(true) => self.after_undo_or_redo(tir_core::HoldStep::Redo),
            Ok(false) => {}
            Err(e) => self.status = format!("Redo failed: {e}"),
        }
    }

    /// Edit > New seeds for everything: one undo step, then the usual background cook.
    pub fn new_seeds_for_everything(&mut self) {
        let salt = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        // Under the film hook the salt is the film clock's, so two takes get the same seeds.
        #[cfg(feature = "film")]
        let salt = crate::film::stamp().unwrap_or(salt);
        let (action, locked, frozen) = new_seeds_action(&self.project.graph, &self.registry, salt);
        let nodes =
            |n: usize, what: &str| format!("{n} {what} node{}", if n == 1 { "" } else { "s" });
        match action {
            Some(a) => {
                self.apply(a);
                let skipped: Vec<String> = [(locked, "locked"), (frozen, "frozen")]
                    .into_iter()
                    .filter(|(n, _)| *n > 0)
                    .map(|(n, what)| nodes(n, what))
                    .collect();
                if !skipped.is_empty() {
                    self.status =
                        format!("New seeds for everything except {}.", skipped.join(" and "));
                }
            }
            None if locked > 0 => self.status = locked_message(self.mode).into(),
            None if frozen > 0 => self.status = FROZEN.into(),
            None => self.status = "Nothing in this project uses a random pattern yet.".into(),
        }
    }

    /// Replace the promoted sliders as one undo step; nothing happens when they are unchanged.
    pub fn set_promoted(&mut self, new: Vec<tir_core::Promoted>) {
        if new == self.project.promoted {
            return;
        }
        self.apply(Action::SetPromoted {
            old: self.project.promoted.clone(),
            new,
        });
    }

    /// Replace the landscape material as its own undo step; nothing happens when it is
    /// unchanged.
    pub fn set_materials(&mut self, new: Option<tir_core::Materials>) {
        self.edit_materials(new, false);
    }

    /// Replace the landscape material. With `continues_drag` (the pointer is still down on the
    /// same slider) it merges into the previous step when that changed the same setting.
    pub fn edit_materials(&mut self, new: Option<tir_core::Materials>, continues_drag: bool) {
        if new == self.project.materials {
            return;
        }
        if !continues_drag {
            self.project.history.seal();
        }
        self.apply(Action::SetMaterials {
            old: self.project.materials.clone(),
            new,
        });
    }

    pub fn set_param(&mut self, node: NodeId, name: &str, value: tir_core::ParamValue) {
        let old = self.project.graph.nodes.get(&node).and_then(|n| {
            n.params.get(name).cloned().or_else(|| {
                self.registry
                    .schema(&n.type_id)
                    .and_then(|s| s.param_schema(name))
                    .map(|p| p.default_value())
            })
        });
        if old.as_ref() == Some(&value) {
            return;
        }
        self.apply(Action::SetParam {
            node,
            name: name.into(),
            old,
            new: value,
        });
    }

    /// [`Self::set_param`] as its own undo step: it never merges into an edit of the same
    /// parameter just before it (Clear after a path point's width was dragged).
    pub fn set_param_alone(&mut self, node: NodeId, name: &str, value: tir_core::ParamValue) {
        self.project.history.seal();
        self.set_param(node, name, value);
    }

    pub fn add_node(&mut self, type_id: &str, pos: [f32; 2]) -> Option<NodeId> {
        let schema = self.registry.schema(type_id)?;
        let id = self.project.graph.alloc_id();
        let node = tir_core::Node {
            id,
            type_id: type_id.into(),
            params: schema.default_params(),
            pos,
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        };
        self.apply(Action::AddNode { node });
        self.selected = Some(id);
        Some(id)
    }

    /// Remove node `id` as one step, with a Change Mask that only fed it as a mask (from "Cut
    /// out another group").
    pub fn remove_node(&mut self, id: NodeId) {
        self.remove_nodes(&[id]);
    }

    /// Remove `ids` as one undo step, with any Change Mask that only fed them as a mask. True
    /// when they were removed.
    pub fn remove_nodes(&mut self, ids: &[NodeId]) -> bool {
        let mut scratch = self.project.graph.clone();
        let mut steps = match tir_core::groups::removal_steps(&mut scratch, ids) {
            Ok(s) => s,
            Err(e) => {
                self.status = e;
                return false;
            }
        };
        let label = match ids.len() {
            1 => steps.first().map(|s| s.describe()).unwrap_or_default(),
            n => format!("Delete {n} nodes"),
        };
        let remove = match steps.len() {
            0 => None,
            1 => steps.pop(),
            _ => Some(Action::Group {
                label,
                actions: steps,
            }),
        };
        let Some(remove) = remove else {
            return false;
        };
        let before = self.revision;
        self.apply(remove);
        if self.revision == before {
            return false;
        }
        if self.selected.is_some_and(|s| ids.contains(&s)) {
            self.selected = None;
        }
        if self.solo.is_some_and(|s| ids.contains(&s)) {
            self.solo = None;
        }
        true
    }

    /// The graph being shown: the replayed one while Replay is active.
    pub fn graph(&self) -> &Graph {
        match &self.replay {
            Some(r) => &r.graph,
            None => &self.project.graph,
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.beginner_palette = mode == Mode::Learning;
        save_mode(mode);
    }

    pub fn load_project(&mut self, p: Project) {
        self.project = p;
        self.selected = None;
        self.tool_put_away = None;
        self.brush_entered = None;
        self.solo = None;
        self.highlight = None;
        self.hovered = None;
        self.saved_state = self.state;
        self.step_base = None;
        self.hold_events.clear();
        self.thumbs.clear();
        self.node_warnings.clear();
        self.notices.clear(crate::cook_sync::WARN_NOTICE);
        self.replay = None;
        self.load_count += 1;
        self.structure_rev += 1;
        self.cook_rev += 1;
        self.terrain_rev += 1;
        // What could not be read belongs to the project that had it.
        self.notices.clear(LOAD_NOTICE);
        let problems = load_problems(&self.project);
        if !problems.is_empty() {
            self.notices
                .set(LOAD_NOTICE, Level::Warning, problems.join(" "));
        }
    }
}

/// The notice key for what a project's files did not give when it was opened.
pub(crate) const LOAD_NOTICE: &str = "load";

/// What the open project's files did not give, in words: each part of the project that could
/// not be read and was left out or put back to its default.
pub(crate) fn load_problems(p: &Project) -> Vec<String> {
    let mut out: Vec<String> = p
        .materials_error
        .iter()
        .map(|e| {
            format!(
                "The landscape material could not be read, so it is off ({e}). \
                 materials.toml is left as it is: fix it and reopen the project."
            )
        })
        .collect();
    out.extend(p.promoted_error.iter().map(|e| {
        format!(
            "The project's sliders could not be read, so none are shown ({e}). \
             promoted.toml is left as it is until sliders are added again."
        )
    }));
    out.extend(p.load_warnings.iter().cloned());
    out.extend(p.frozen_warnings.iter().cloned());
    out
}
#[cfg(test)]
mod seed_tests {
    use super::*;

    #[test]
    fn new_seeds_change_every_seed_and_undo_in_one_step() {
        use tir_core::{ParamKind, ParamValue};
        let reg = tir_nodes::shared_registry();
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core::new(
            tir_learn::build_scene("alpine-massif", dir.path()).unwrap(),
            reg.clone(),
            Mode::Learning,
        );
        let seeds = |g: &Graph| -> Vec<ParamValue> {
            g.nodes
                .values()
                .flat_map(|n| {
                    let s = reg.schema(&n.type_id).unwrap();
                    s.params
                        .iter()
                        .filter(|p| matches!(p.kind, ParamKind::Seed { .. }))
                        .map(|p| n.params.get(&p.name).cloned().unwrap_or(p.default_value()))
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        let before_graph = core.project.graph.clone();
        let before = seeds(&before_graph);
        assert!(
            before.len() >= 4,
            "the scene has noise, erosion, rivers and colour seeds"
        );
        let (structure, cook) = (core.structure_rev, core.cook_rev);
        core.new_seeds_for_everything();
        let after = seeds(&core.project.graph);
        assert!(
            before.iter().zip(&after).all(|(a, b)| a != b),
            "every seed changes"
        );
        assert!(after.iter().all(|v| matches!(v, ParamValue::Int(1..=9999))));
        assert_eq!(core.structure_rev, structure, "no structural change");
        assert_eq!(core.cook_rev, cook + 1, "one recook");
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some(NEW_SEEDS)
        );
        core.undo();
        // Undo writes an unset seed back as its default value, which cooks the same.
        assert_eq!(
            tir_learn::normalised_graph(&core.project.graph, &reg),
            tir_learn::normalised_graph(&before_graph, &reg),
            "one undo puts every seed back"
        );
        // Only seeds change.
        core.redo();
        for (id, n) in &core.project.graph.nodes {
            let b = &before_graph.nodes[id];
            for (k, v) in &n.params {
                let seed = matches!(
                    reg.schema(&n.type_id)
                        .unwrap()
                        .param_schema(k)
                        .unwrap()
                        .kind,
                    ParamKind::Seed { .. }
                );
                assert!(seed || b.params.get(k) == Some(v), "{k} changed");
            }
        }
    }

    #[test]
    fn new_seeds_skip_frozen_nodes_and_say_how_many() {
        use tir_core::ParamKind;
        let reg = tir_nodes::shared_registry();
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core::new(
            tir_learn::build_scene("alpine-massif", dir.path()).unwrap(),
            reg.clone(),
            Mode::Standard,
        );
        let seeded: Vec<NodeId> = core
            .project
            .graph
            .nodes
            .values()
            .filter(|n| {
                reg.schema(&n.type_id)
                    .unwrap()
                    .params
                    .iter()
                    .any(|p| matches!(p.kind, ParamKind::Seed { .. }) && p.name == "seed")
            })
            .map(|n| n.id)
            .collect();
        assert!(seeded.len() >= 2);
        let (frozen, other) = (seeded[0], seeded[1]);
        core.project.graph.node_mut(frozen).unwrap().frozen = true;
        let seed = |c: &Core, n: NodeId| {
            let node = &c.project.graph.nodes[&n];
            let p = reg.schema(&node.type_id).unwrap();
            node.params
                .get("seed")
                .cloned()
                .unwrap_or_else(|| p.param_schema("seed").unwrap().default_value())
        };
        let (kept, moved) = (seed(&core, frozen), seed(&core, other));
        core.new_seeds_for_everything();
        assert_eq!(seed(&core, frozen), kept, "the frozen node keeps its seed");
        assert_ne!(seed(&core, other), moved, "the rest get new ones");
        assert!(
            core.status.contains("except 1 frozen node"),
            "{}",
            core.status
        );
    }

    #[test]
    fn slider_edits_are_undoable_and_saved_in_the_history() {
        use tir_core::Section;
        let reg = tir_nodes::shared_registry();
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core::new(
            tir_learn::build_scene("river-gorge", dir.path()).unwrap(),
            reg.clone(),
            Mode::Advanced,
        );
        let graph = core.project.graph.clone();
        let start = core.project.promoted.clone();
        assert!(start.len() >= 3);
        let mut states = vec![start.clone()];
        let edit = |core: &mut Core,
                    states: &mut Vec<Vec<tir_core::Promoted>>,
                    f: &dyn Fn(&mut Vec<tir_core::Promoted>)| {
            let mut v = core.project.promoted.clone();
            f(&mut v);
            core.set_promoted(v.clone());
            assert_eq!(core.project.promoted, v);
            states.push(v);
        };
        let (structure, cook) = (core.structure_rev, core.cook_rev);
        edit(&mut core, &mut states, &|v| {
            v[1].label = "Canyon depth".into();
            v[1].min = 500.0;
            v[1].max = 800.0;
        });
        edit(&mut core, &mut states, &|v| {
            v[2].section = Some(Section::Water)
        });
        edit(&mut core, &mut states, &|v| v.swap(1, 2));
        edit(&mut core, &mut states, &|v| {
            v.pop();
        });
        // Nothing changed is no step.
        core.set_promoted(core.project.promoted.clone());
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Remove slider")
        );
        assert_eq!(
            (core.structure_rev, core.cook_rev),
            (structure, cook),
            "slider edits neither rebuild the canvas nor recook"
        );
        for want in states.iter().rev().skip(1) {
            core.undo();
            assert_eq!(&core.project.promoted, want);
        }
        for want in states.iter().skip(1) {
            core.redo();
            assert_eq!(&core.project.promoted, want);
        }
        assert_eq!(core.project.graph, graph);
        // The edits are saved in history.jsonl and in promoted.toml, and load back.
        let save = tempfile::tempdir().unwrap();
        core.project.save(save.path()).unwrap();
        let back = Project::load(save.path()).unwrap();
        assert_eq!(back.promoted, *states.last().unwrap());
        assert_eq!(back.history.log, core.project.history.log);
        let ops = std::fs::read_to_string(save.path().join("history.jsonl")).unwrap();
        assert_eq!(ops.matches(r#""op":"set_promoted""#).count(), 12);
        let toml = std::fs::read_to_string(save.path().join("promoted.toml")).unwrap();
        assert_eq!(toml.matches("section = ").count(), 1, "{toml}");
    }
}

#[cfg(test)]
mod dirty_tests {
    use super::*;
    use tir_core::ParamValue;

    fn gorge(dir: &std::path::Path) -> Core {
        Core::new(
            tir_learn::build_scene("river-gorge", dir).unwrap(),
            tir_nodes::shared_registry(),
            Mode::Advanced,
        )
    }

    #[test]
    fn changes_since_the_last_save_or_load_are_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        assert!(!core.is_dirty(), "just opened");
        let p = core.project.promoted[1].clone();
        core.set_param(p.node, &p.param, ParamValue::Float(p.min));
        assert!(core.is_dirty());
        core.mark_saved();
        assert!(!core.is_dirty());
        // A save ends the open step: the same slider changed after it is a step of its own
        // (the test helper `mark_saved` does what a real save does), and it is unsaved.
        let len = core.project.history.log.len();
        core.set_param(p.node, &p.param, ParamValue::Float(p.max));
        assert_eq!(
            core.project.history.log.len(),
            len + 1,
            "a new step after the save"
        );
        assert!(core.is_dirty());
        core.mark_saved();
        core.undo();
        assert!(core.is_dirty(), "undo is a change too");
        core.mark_saved();
        core.set_promoted(vec![]);
        assert!(core.is_dirty(), "slider edits are saved with the project");
        core.mark_saved();
        core.mark_changed();
        assert!(core.is_dirty(), "remembered light and camera");
        // Setting a value it already has is no change.
        core.mark_saved();
        let same = core.project.graph.nodes[&p.node].params[&p.param].clone();
        core.set_param(p.node, &p.param, same);
        assert!(!core.is_dirty());
        // Loading another project starts clean, and an untitled copy with edits is unsaved.
        core.load_project(Project::new("Untitled"));
        assert!(!core.is_dirty());
        core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        assert!(core.is_dirty());
    }

    #[test]
    fn undo_and_redo_recook_and_rebuild_only_for_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let revs = |c: &Core| (c.structure_rev, c.cook_rev);
        // A slider edit (Advanced): neither.
        let mut v = core.project.promoted.clone();
        v[1].max -= 1.0;
        core.set_promoted(v);
        let before = revs(&core);
        core.undo();
        assert_eq!(revs(&core), before, "undoing a slider edit does not recook");
        core.redo();
        assert_eq!(revs(&core), before, "nor does redoing it");
        // A parameter change: recook, no canvas rebuild.
        let p = core.project.promoted[1].clone();
        core.set_param(p.node, &p.param, ParamValue::Float(p.min));
        let (s, c) = revs(&core);
        core.undo();
        assert_eq!(revs(&core), (s, c + 1));
        // A move: the canvas is rebuilt to put the node back, nothing recooks.
        let node = core.project.graph.nodes[&p.node].clone();
        core.apply(Action::MoveNode {
            node: p.node,
            old: node.pos,
            new: [node.pos[0] + 50.0, node.pos[1]],
        });
        let (s, c) = revs(&core);
        core.undo();
        assert_eq!(revs(&core), (s + 1, c));
        assert_eq!(core.project.graph.nodes[&p.node].pos, node.pos);
        // Removing a node: both.
        let (s, c) = revs(&core);
        core.remove_node(p.node);
        core.undo();
        assert_eq!(revs(&core), (s + 2, c + 2));
    }

    #[test]
    fn replay_steps_over_cosmetic_entries() {
        use tir_core::{History, LogEntry};
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        core.project.history = History::new();
        let id = core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        core.apply(Action::MoveNode {
            node: id,
            old: [0.0, 0.0],
            new: [10.0, 0.0],
        });
        core.set_promoted(vec![]);
        core.set_param(id, "height", ParamValue::Float(300.0));
        core.apply(Action::SetNote {
            node: id,
            old: String::new(),
            new: "hi".into(),
        });
        // A Paint Mask's layer colour never changes the terrain: Replay steps over it too.
        let paint = core.add_node("paint_mask", [0.0, 300.0]).unwrap();
        core.set_param(paint, "colour", ParamValue::Enum("Blue".into()));
        core.set_param(id, "height", ParamValue::Float(400.0));
        let log: Vec<LogEntry> = core.project.history.log.clone();
        let (graph, reg) = (&core.project.graph, &core.registry);
        let flags: Vec<bool> = log
            .iter()
            .map(|e| cosmetic(&e.action, graph, reg))
            .collect();
        assert_eq!(flags, [false, true, true, false, true, false, true, false]);
        let step = |p, forward| replay_step(&log, graph, reg, p, forward);
        // Forward: 0 → 1 (add), then past the move and slider edit to 4 (set), then on.
        assert_eq!(step(0, true), 1);
        assert_eq!(step(1, true), 4);
        assert_eq!(step(4, true), 6);
        assert_eq!(step(6, true), 8, "past the colour");
        assert_eq!(step(8, true), 8);
        // Back: past the colour and the note, then past the cosmetic entries to 1, then 0.
        assert_eq!(step(8, false), 6, "past the colour");
        assert_eq!(step(6, false), 4, "past the note");
        assert_eq!(step(4, false), 1);
        assert_eq!(step(1, false), 0);
        assert_eq!(step(0, false), 0);
        // The move is still applied when replaying past it.
        let g = History::replay(&log, Some(4)).unwrap();
        assert_eq!(g.nodes[&id].pos, [10.0, 0.0]);
    }

    /// Every kind of edit counts as an unsaved change, and so does undoing it.
    #[test]
    fn every_kind_of_edit_is_an_unsaved_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let g = core.project.graph.clone();
        let wire = *g.wires.iter().next().unwrap();
        let (a, b) = (wire.from.node, wire.to.node);
        let pos = g.nodes[&a].pos;
        let paint = core.add_node("paint_mask", [0.0, 900.0]).unwrap();
        let mut stroke = crate::paint_ui::brush_of(&core, paint, tir_core::StrokeMode::Paint);
        stroke.points = vec![[0.0, 0.0], [50.0, 0.0]];
        let group = tir_core::Group::new(tir_core::GroupId(900), "Edges", [b]);
        let edits: Vec<(&str, Action)> = vec![
            ("disconnect", Action::Disconnect { wire }),
            ("connect", Action::Connect { wire }),
            (
                "move",
                Action::MoveNode {
                    node: a,
                    old: pos,
                    new: [pos[0] + 5.0, pos[1]],
                },
            ),
            (
                "bypass",
                Action::SetBypass {
                    node: a,
                    old: false,
                    new: true,
                },
            ),
            (
                "note",
                Action::SetNote {
                    node: a,
                    old: String::new(),
                    new: "n".into(),
                },
            ),
            (
                "output",
                Action::SetOutput {
                    old: g.output,
                    new: Some(b),
                },
            ),
            (
                "freeze",
                Action::SetFrozen {
                    node: a,
                    old: false,
                    new: true,
                },
            ),
            ("group", Action::CreateGroup { group }),
            (
                "lock",
                Action::SetLocked {
                    node: b,
                    old: false,
                    new: true,
                },
            ),
            (
                "materials",
                Action::SetMaterials {
                    old: core.project.materials.clone(),
                    new: Some(tir_core::Materials::starter()),
                },
            ),
            (
                "stroke",
                Action::AddStroke {
                    node: paint,
                    stroke,
                },
            ),
        ];
        for (what, action) in edits {
            // The lock comes after every edit of b (a locked node refuses them).
            core.mark_saved();
            let before = core.revision;
            core.apply(action);
            assert!(
                core.revision > before,
                "{what} was refused: {}",
                core.status
            );
            assert!(core.is_dirty(), "{what}");
            core.mark_saved();
            core.undo();
            assert!(core.is_dirty(), "undoing {what}");
            core.redo();
        }
    }

    #[test]
    fn undo_and_redo_do_nothing_during_replay_and_say_why() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let p = core.project.promoted[1].clone();
        core.set_param(p.node, &p.param, ParamValue::Float(p.min));
        let edited = core.project.graph.clone();
        core.replay = Some(ReplayState {
            pos: 0,
            playing: false,
            speed: 1.0,
            last_tick: 0.0,
            graph: Graph::new(),
        });
        core.undo();
        assert_eq!(core.project.graph, edited, "the real project is untouched");
        assert!(core.status.contains("Replay"), "{}", core.status);
        core.status.clear();
        core.redo();
        assert!(core.status.contains("Replay"));
        core.replay = None;
        core.undo();
        assert_ne!(core.project.graph, edited);
    }

    #[test]
    fn several_nodes_are_deleted_as_one_step() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let before = core.project.graph.clone();
        let ids: Vec<NodeId> = before.nodes.keys().copied().take(3).collect();
        core.selected = Some(ids[1]);
        assert!(core.remove_nodes(&ids));
        assert!(
            ids.iter()
                .all(|i| !core.project.graph.nodes.contains_key(i))
        );
        assert_eq!(core.selected, None);
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Delete 3 nodes")
        );
        core.undo();
        assert_eq!(core.project.graph, before, "one undo brings all three back");
    }

    /// An edit that does not fit the node schemas is never written: a setting the node does
    /// not have or a value of the wrong kind is refused in words, and nothing is unsaved.
    #[test]
    fn edits_that_do_not_fit_the_schemas_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let before = core.project.graph.clone();
        let id = *before.nodes.keys().next().unwrap();
        core.apply(Action::SetParam {
            node: id,
            name: "no_such_setting".into(),
            old: None,
            new: ParamValue::Float(1.0),
        });
        assert_eq!(core.project.graph, before);
        assert!(!core.is_dirty() && !core.project.history.can_undo());
        assert!(
            core.status.starts_with("That change was not made")
                && core.status.contains("no_such_setting"),
            "{}",
            core.status
        );
        // A known setting given a value of another kind is refused too.
        let p = core.project.promoted[1].clone();
        core.apply(Action::SetParam {
            node: p.node,
            name: p.param.clone(),
            old: None,
            new: ParamValue::Enum("tall".into()),
        });
        assert_eq!(core.project.graph, before);
        // A fitting edit still goes through.
        core.set_param(p.node, &p.param, ParamValue::Float(p.min));
        assert!(core.is_dirty());
    }
    /// A group of one node made in `core`, and a step that hides or shows it.
    fn hide_toggle(core: &mut Core) -> impl Fn(&Core, bool) -> Action + use<> {
        let n = *core.project.graph.nodes.keys().next().unwrap();
        let g = tir_core::Group::new(tir_core::GroupId(901), "Toggled", [n]);
        core.apply(Action::CreateGroup { group: g });
        move |core: &Core, hidden: bool| {
            let old = core.project.graph.groups[&tir_core::GroupId(901)].clone();
            let mut new = old.clone();
            new.hidden = hidden;
            Action::SetGroup { old, new }
        }
    }

    /// A save the way the app makes one: the version saved is the one when it began.
    fn save(core: &mut Core) {
        let v = core.begin_save();
        core.mark_saved_as_of(v);
    }

    /// Reviewer's probe: hide a group, save, show it again (a step that cancels out), then
    /// move a node. The project differs from what is on disk, so it must be unsaved.
    #[test]
    fn a_step_that_cancels_out_after_a_save_still_leaves_later_edits_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let toggle = hide_toggle(&mut core);
        let hide = toggle(&core, true);
        core.apply(hide);
        save(&mut core);
        assert!(!core.is_dirty());
        let show = toggle(&core, false);
        core.apply(show);
        assert!(core.is_dirty(), "shown again: not what was saved (hidden)");
        let n = *core.project.graph.nodes.keys().nth(1).unwrap();
        let pos = core.project.graph.nodes[&n].pos;
        core.apply(Action::MoveNode {
            node: n,
            old: pos,
            new: [pos[0] + 40.0, pos[1]],
        });
        assert!(core.is_dirty(), "a move after it is unsaved too");
        // Without a save in between, hide then show is still no change at all.
        save(&mut core);
        let hide = toggle(&core, true);
        core.apply(hide);
        let show = toggle(&core, false);
        core.apply(show);
        assert!(!core.is_dirty(), "hide then show changes nothing");
    }

    /// Reviewer's probe: past the 500-step undo cap the undo depth stops changing; a save, a
    /// hide and show, and more edits must still be unsaved.
    #[test]
    fn edits_past_the_undo_cap_are_still_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let toggle = hide_toggle(&mut core);
        let n = *core.project.graph.nodes.keys().nth(1).unwrap();
        let note = |core: &mut Core, i: usize| {
            let old = core.project.graph.nodes[&n].note.clone();
            core.apply(Action::SetNote {
                node: n,
                old,
                new: format!("note {i}"),
            });
        };
        for i in 0..600 {
            note(&mut core, i);
        }
        assert_eq!(
            core.project.history.undo_depth(),
            tir_core::action::MAX_UNDO_STEPS,
            "at the cap"
        );
        save(&mut core);
        let hide = toggle(&core, true);
        core.apply(hide);
        let show = toggle(&core, false);
        core.apply(show);
        for i in 0..103 {
            note(&mut core, 1000 + i);
            assert!(core.is_dirty(), "edit {i} after the cap is unsaved");
        }
    }
    /// The Unreal auto-push follows `terrain_rev`: terrain edits move it, view-only changes
    /// (which bump `cook_rev` directly) and cosmetic edits do not.
    #[test]
    fn only_terrain_changes_move_the_terrain_revision() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let t = core.terrain_rev;
        core.cook_rev += 1; // solo, preview size, Replay
        let id = *core.project.graph.nodes.keys().next().unwrap();
        core.apply(Action::SetNote {
            node: id,
            old: String::new(),
            new: "x".into(),
        });
        assert_eq!(core.terrain_rev, t);
        let p = core.project.promoted[1].clone();
        core.set_param(p.node, &p.param, ParamValue::Float(p.min));
        assert_eq!(core.terrain_rev, t + 1);
        core.undo();
        assert_eq!(core.terrain_rev, t + 2);
    }

    /// What a project's files could not give is a notice that stays, not a status line a cook
    /// wipes; opening a healthy project takes it away.
    #[test]
    fn a_load_problem_is_a_lasting_notice() {
        let mut p = Project::new("t");
        p.materials_error = Some("materials.toml: expected a number".into());
        p.load_warnings = vec!["A wire to node 99 was left out.".into()];
        let mut core = Core::new(
            Project::new("u"),
            tir_nodes::shared_registry(),
            Mode::Standard,
        );
        core.load_project(p);
        let n = core.notices.get(LOAD_NOTICE).expect("a notice");
        assert!(n.text.contains("could not be read") && n.text.contains("expected a number"));
        assert!(
            n.text.contains("node 99"),
            "load warnings are shown: {}",
            n.text
        );
        core.load_project(Project::new("v"));
        assert!(core.notices.get(LOAD_NOTICE).is_none());
    }
}
