//! Lessons panel: Predict cards (FR-L5), Modify tasks (FR-L6) and Wire-it-up (FR-L7).

use crate::theme;
use crate::{Core, TirApp};
use egui::Ui;
use tir_core::Action;
use tir_learn::{Lesson, Step, StepKind};
use tir_project::Project;

/// The label of the one undo step a lesson's own change makes (Predict's Commit, Wire's Start),
/// so the lesson can tell its step from the student's.
pub(crate) const LESSON_STEP: &str = "Lesson step";

/// A lesson's own change: the undo step exactly as applied. Taking it back finds that step in
/// the history (still the newest step: undo it), or else reads the graph for what of the
/// change still shows and puts that back as a new step.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    action: Action,
}

/// The label of the step that takes back a lesson's change when it can no longer simply be
/// undone (the student has edited since).
pub(crate) const TAKE_BACK: &str = "Take back the lesson's change";

/// Why a lesson step cannot take its change back while Replay is on.
pub(crate) const REPLAY_ON: &str =
    "Exit Replay first: this takes the lesson's change back, and undo is off during Replay.";

/// The wires the lesson's change took away (Wire's Start).
fn lesson_wires(a: &Action, out: &mut std::collections::BTreeSet<tir_core::Wire>) {
    match a {
        Action::Group { actions, .. } => actions.iter().for_each(|a| lesson_wires(a, out)),
        Action::Disconnect { wire } => {
            out.insert(*wire);
        }
        _ => {}
    }
}

/// The nodes reached from `start` along `g`'s wires, forwards (downstream) or backwards.
fn reached(
    g: &tir_core::Graph,
    start: tir_core::NodeId,
    forwards: bool,
) -> std::collections::BTreeSet<tir_core::NodeId> {
    let mut seen = std::collections::BTreeSet::from([start]);
    let mut stack = vec![start];
    while let Some(n) = stack.pop() {
        for w in &g.wires {
            let (from, to) = if forwards {
                (w.from.node, w.to.node)
            } else {
                (w.to.node, w.from.node)
            };
            if from == n && seen.insert(to) {
                stack.push(to);
            }
        }
    }
    seen
}

/// The edits that take back what of `a` still shows in `g`, in the order to apply them.
/// Parts already gone (the student undid or changed them) are left alone. A wire the lesson
/// took away comes back even where the student's own wiring is in its way: a wire of theirs
/// in the same input, or on a path that the restored wire would close into a loop, makes way.
fn take_back_steps(a: &Action, g: &tir_core::Graph) -> Vec<Action> {
    let mut originals = std::collections::BTreeSet::new();
    lesson_wires(a, &mut originals);
    let mut scratch = g.clone();
    let mut out = vec![];
    collect(a, &originals, &mut scratch, &mut out);
    out
}

fn collect(
    a: &Action,
    originals: &std::collections::BTreeSet<tir_core::Wire>,
    g: &mut tir_core::Graph,
    out: &mut Vec<Action>,
) {
    let push = |g: &mut tir_core::Graph, out: &mut Vec<Action>, step: Action| {
        let _ = step.apply(g);
        out.push(step);
    };
    match a {
        Action::Group { actions, .. } => {
            for a in actions.iter().rev() {
                collect(a, originals, g, out);
            }
        }
        Action::SetBypass { node, old, new }
            if g.nodes.get(node).is_some_and(|n| n.bypass == *new) =>
        {
            push(
                g,
                out,
                Action::SetBypass {
                    node: *node,
                    old: *new,
                    new: *old,
                },
            );
        }
        Action::Disconnect { wire }
            if !g.wires.contains(wire)
                && g.nodes.contains_key(&wire.from.node)
                && g.nodes.contains_key(&wire.to.node) =>
        {
            // Whatever the student wired into the same input gives way.
            let same_input: Vec<_> = g
                .wires
                .iter()
                .filter(|w| w.to == wire.to)
                .copied()
                .collect();
            for w in same_input {
                push(g, out, Action::Disconnect { wire: w });
            }
            // The student's wires on a path from this input's node back to the source would
            // make a loop with it: they give way too.
            let down = reached(g, wire.to.node, true);
            if down.contains(&wire.from.node) {
                let up = reached(g, wire.from.node, false);
                let looping: Vec<_> = g
                    .wires
                    .iter()
                    .filter(|w| !originals.contains(w))
                    .filter(|w| {
                        down.contains(&w.from.node)
                            && up.contains(&w.from.node)
                            && down.contains(&w.to.node)
                            && up.contains(&w.to.node)
                    })
                    .copied()
                    .collect();
                for w in looping {
                    push(g, out, Action::Disconnect { wire: w });
                }
            }
            push(g, out, Action::Connect { wire: *wire });
        }
        Action::Connect { wire } if g.wires.contains(wire) => {
            push(g, out, Action::Disconnect { wire: *wire });
        }
        Action::SetParam {
            node,
            name,
            old,
            new,
        } if g
            .nodes
            .get(node)
            .is_some_and(|n| n.params.get(name) == Some(new)) =>
        {
            let step = match old {
                Some(o) => Action::SetParam {
                    node: *node,
                    name: name.clone(),
                    old: Some(new.clone()),
                    new: o.clone(),
                },
                None => Action::UnsetParam {
                    node: *node,
                    name: name.clone(),
                    old: new.clone(),
                },
            };
            push(g, out, step);
        }
        // Gone already, or not an edit lessons make: left as it is.
        _ => {}
    }
}
/// The notice key for parts of a lesson's change that could not be put back.
pub(crate) const TAKE_BACK_NOTICE: &str = "lesson-take-back";

/// The single edits of `a`, in the order taking them back visits them (the last first).
fn parts_of<'a>(a: &'a Action, out: &mut Vec<&'a Action>) {
    match a {
        Action::Group { actions, .. } => actions.iter().rev().for_each(|a| parts_of(a, out)),
        a => out.push(a),
    }
}

/// Take back `a` one part at a time: each of its edits is planned on the graph as it is
/// then (what earlier parts really did, not what they were meant to do) and applied as one
/// checked group with whatever of the student's makes way for it, so a wire of theirs is
/// removed only when the restore it makes way for lands too. Each part that could not be put
/// back, with why.
fn take_back_parts(core: &mut Core, a: &Action) -> Vec<String> {
    let mut originals = std::collections::BTreeSet::new();
    lesson_wires(a, &mut originals);
    let mut parts = vec![];
    parts_of(a, &mut parts);
    let mut refused = vec![];
    for part in parts {
        let mut scratch = core.project.graph.clone();
        let mut steps = vec![];
        collect(part, &originals, &mut scratch, &mut steps);
        let Some(what) = steps.last().map(Action::describe) else {
            continue;
        };
        let before = core.revision;
        core.status.clear();
        core.apply(Action::Group {
            label: TAKE_BACK.into(),
            actions: steps,
        });
        if core.revision == before {
            refused.push(format!("{what} ({})", core.status.trim_end_matches('.')));
        }
    }
    refused
}

/// A lesson's change taken back for a save on the way out ([`LearnState::take_back_for_leaving`]),
/// with what it takes to put it back.
pub(crate) struct Held {
    answer: Option<usize>,
    committed: bool,
    hint_level: usize,
    wire_reference: Option<std::sync::Arc<tir_core::Field>>,
    wire_started: bool,
    change: Option<Change>,
    /// Taken back by one undo (else by new steps, from `started` on).
    undone: bool,
    started: u64,
    replay: Option<crate::ReplayState>,
}

#[derive(Default)]
pub struct LearnState {
    pub visible: bool,
    pub lessons: Vec<(String, Lesson)>,
    pub lesson: usize,
    pub step: usize,
    pub answer: Option<usize>,
    pub committed: bool,
    pub hint_level: usize,
    pub wire_reference: Option<std::sync::Arc<tir_core::Field>>,
    pub wire_started: bool,
    pub dismissed: bool,
    /// What the last [`Self::reload`] found, for the app to show once: why the project's
    /// lessons could not be read, or `Some(None)` when they could.
    pub(crate) load_news: Option<Option<String>>,
    /// The step's own change (Predict's action, Wire's Start), one undo step tagged
    /// [`LESSON_STEP`], and where it stands.
    pub change: Option<Change>,
    /// Whether the Modify step on screen is satisfied, with the project revision, lesson and
    /// step it was worked out for (the check walks a copy of the graph, so not every frame).
    pass_cache: Option<(u64, usize, usize, bool)>,
}

impl LearnState {
    pub fn reload(&mut self, project: &Project) {
        let (lessons, problem) = match tir_learn::load_lessons(project) {
            Ok(l) => (l, None),
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        };
        self.lessons = lessons;
        self.load_news = Some(problem);
        self.lesson = 0;
        self.step = 0;
        self.reset_step();
        self.visible = !self.lessons.is_empty();
        self.dismissed = false;
    }

    fn reset_step(&mut self) {
        self.answer = None;
        self.committed = false;
        self.hint_level = 0;
        self.wire_reference = None;
        self.wire_started = false;
        self.change = None;
        self.pass_cache = None;
    }

    /// Apply the step's own edits as one undo step tagged [`LESSON_STEP`] and remember it.
    /// False (and nothing remembered) when there was nothing to apply or the edit was refused
    /// (a locked or frozen node).
    fn apply_change(&mut self, core: &mut Core, actions: Vec<Action>) -> bool {
        if actions.is_empty() {
            return false;
        }
        let before = core.project.history.steps_started();
        let action = Action::Group {
            label: LESSON_STEP.into(),
            actions,
        };
        core.apply(action.clone());
        let applied = core.project.history.steps_started() > before;
        self.change = applied.then_some(Change { action });
        applied
    }

    /// The step's change is still the newest undo step, so one undo takes back exactly it
    /// (whatever else happened that is not an undo step, such as a remembered view).
    fn change_on_top(&self, core: &Core) -> bool {
        self.change
            .as_ref()
            .is_some_and(|c| core.project.history.undos_back_to(|a| *a == c.action) == Some(1))
    }

    /// Take back the step's change and make the step ready to be done again. Never refused,
    /// except during Replay (undo is off then): the change is undone when it is still the
    /// newest step, else what of it still shows is put back as a new step, else (the student
    /// already undid it) nothing is done. The status line says which.
    fn revert(&mut self, core: &mut Core) -> Result<(), String> {
        if let Some(c) = self.change.clone() {
            if core.replay.is_some() {
                return Err(REPLAY_ON.into());
            }
            if self.change_on_top(core) {
                core.undo();
                core.status = "The lesson's change was taken back.".into();
            } else {
                let steps = take_back_steps(&c.action, &core.project.graph);
                if steps.is_empty() {
                    core.status = "The lesson's change was already undone.".into();
                } else {
                    let before = core.revision;
                    core.apply(Action::Group {
                        label: TAKE_BACK.into(),
                        actions: steps,
                    });
                    if core.revision != before {
                        core.status = format!(
                            "The lesson's change was taken back as a new step ({}Z brings \
                             it back).",
                            crate::platform::CMD
                        );
                    } else {
                        // Refused as a whole (a locked node, say): each part on its own,
                        // planned again as it comes. What is left is named on a notice that
                        // stays until dismissed; the student moves on all the same.
                        let refused = take_back_parts(core, &c.action);
                        if refused.is_empty() {
                            core.status = "The lesson's change was taken back.".into();
                        } else {
                            core.notices.set(
                                TAKE_BACK_NOTICE,
                                crate::notices::Level::Warning,
                                format!(
                                    "Part of the lesson's change could not be put back: {}.",
                                    refused.join("; ")
                                ),
                            );
                            core.status =
                                "The lesson's change was taken back, except what the notice names."
                                    .into();
                        }
                    }
                }
            }
        }
        self.reset_step();
        Ok(())
    }

    /// Leave the step on screen for another: its change is taken back first (see
    /// [`Self::revert`]), so the graph is never left altered and the next visit does not
    /// apply it twice. Refused only during Replay.
    fn leave_step(&mut self, core: &mut Core) -> Result<(), String> {
        self.revert(core)
    }

    /// A save on the way out of the project (Save on "unsaved changes?", the folder chosen):
    /// the step's own change is taken back first (see [`Self::revert`]; Replay is left for
    /// it), so a lesson's change (a Wire step's removed wires, say) is never saved into the
    /// project. What was done, to [`Self::put_back`] if the save fails and the student stays;
    /// `None` when there was no change to take back.
    pub(crate) fn take_back_for_leaving(&mut self, core: &mut Core) -> Option<Held> {
        self.change.as_ref()?;
        let replay = core.exit_replay();
        let undone = self.change_on_top(core);
        let started = core.project.history.steps_started();
        let held = Held {
            answer: self.answer,
            committed: self.committed,
            hint_level: self.hint_level,
            wire_reference: self.wire_reference.clone(),
            wire_started: self.wire_started,
            change: self.change.clone(),
            undone,
            started,
            replay,
        };
        let _ = self.revert(core);
        Some(held)
    }

    /// The leave did not happen (the save failed): the lesson's change and the step are as
    /// they were, Replay too.
    pub(crate) fn put_back(&mut self, core: &mut Core, h: Held) {
        if h.undone {
            core.redo();
        } else {
            for _ in h.started..core.project.history.steps_started() {
                core.undo();
            }
        }
        self.answer = h.answer;
        self.committed = h.committed;
        self.hint_level = h.hint_level;
        self.wire_reference = h.wire_reference;
        self.wire_started = h.wire_started;
        self.change = h.change;
        self.pass_cache = None;
        if let Some(r) = h.replay {
            core.resume_replay(r);
        }
    }

    /// Wire's Start: remove every wire as one undo step tagged [`LESSON_STEP`]. False when there
    /// is nothing to unwire or the edit was refused, and the step stays unstarted.
    fn start_wire(
        &mut self,
        core: &mut Core,
        reference: Option<std::sync::Arc<tir_core::Field>>,
    ) -> bool {
        let actions = core
            .project
            .graph
            .wires
            .iter()
            .map(|&wire| Action::Disconnect { wire })
            .collect();
        if !self.apply_change(core, actions) {
            return false;
        }
        self.wire_reference = reference;
        self.wire_started = true;
        true
    }
}

/// Shown on an Advanced lesson outside Advanced mode.
pub(crate) const ADVANCED_LESSON: &str =
    crate::tool_ui::needs_advanced!("follow this lesson, which uses its tools");

/// Whether the lessons panel is shown in `mode`: always in Learning, and in Advanced when the
/// project has an Advanced lesson (one that needs the Outliner or the tool palette).
pub(crate) fn lessons_shown(mode: crate::Mode, lessons: &[(String, Lesson)]) -> bool {
    match mode {
        crate::Mode::Learning => true,
        crate::Mode::Standard => false,
        crate::Mode::Advanced => lessons.iter().any(|(_, l)| l.advanced),
    }
}

/// Whether the right panel shows the lessons panel: in a mode that shows these lessons, when
/// there are lessons or the panel was asked for.
pub(crate) fn show_panel(mode: crate::Mode, learn: &LearnState) -> bool {
    lessons_shown(mode, &learn.lessons) && (learn.visible || !learn.lessons.is_empty())
}

/// The node and setting that the lesson step on screen asks the student to change, so the node
/// panel can show that setting even when it is not a key setting.
pub(crate) fn step_target(
    mode: crate::Mode,
    learn: &LearnState,
) -> Option<(tir_core::NodeId, String)> {
    if learn.dismissed || !show_panel(mode, learn) {
        return None;
    }
    let steps = &learn.lessons.get(learn.lesson)?.1.steps;
    let step = steps.get(learn.step.min(steps.len().checked_sub(1)?))?;
    step.target().map(|(n, p)| (n, p.to_string()))
}

pub fn panel(app: &mut TirApp, ui: &mut Ui) {
    if app.learn.dismissed {
        if ui.small_button("Show lessons").clicked() {
            app.learn.dismissed = false;
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.heading("Lessons");
        if ui
            .small_button("I know this ×")
            .on_hover_text("Hide the lessons. They never block the canvas.")
            .clicked()
        {
            app.learn.dismissed = true;
        }
    });
    if app.learn.lessons.is_empty() {
        ui.label("This project has no lessons. Open a Recipe to try one.");
        return;
    }
    let mut lesson_idx = app.learn.lesson.min(app.learn.lessons.len() - 1);
    egui::ComboBox::from_id_salt("lesson")
        .selected_text(&app.learn.lessons[lesson_idx].1.title)
        .show_ui(ui, |ui| {
            for (i, (_, l)) in app.learn.lessons.iter().enumerate() {
                ui.selectable_value(&mut lesson_idx, i, &l.title);
            }
        });
    if lesson_idx != app.learn.lesson {
        match app.learn.leave_step(&mut app.core) {
            Ok(()) => {
                app.learn.lesson = lesson_idx;
                app.learn.step = 0;
            }
            Err(why) => app.core.status = why,
        }
    }
    let lesson = &app.learn.lessons[app.learn.lesson].1;
    let (steps, advanced) = (lesson.steps.len(), lesson.advanced);
    if steps == 0 {
        return;
    }
    let step_idx = app.learn.step.min(steps - 1);
    let step = lesson.steps[step_idx].clone();
    if advanced && !app.core.mode.advanced() {
        ui.label(egui::RichText::new(ADVANCED_LESSON).weak());
    }
    ui.label(egui::RichText::new(format!("Step {} of {}", step_idx + 1, steps)).weak());
    ui.label(egui::RichText::new(&step.prompt).strong());

    match step.kind {
        StepKind::Predict => predict_step(app, ui, &step),
        StepKind::Modify => modify_step(app, ui, &step, step_idx),
        StepKind::Wire => wire_step(app, ui, &step),
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(step_idx > 0, egui::Button::new("◀ Back"))
            .on_hover_text("The previous step. A change this step made is taken back first.")
            .clicked()
        {
            match app.learn.leave_step(&mut app.core) {
                Ok(()) => app.learn.step = step_idx - 1,
                Err(why) => app.core.status = why,
            }
        }
        if ui
            .add_enabled(step_idx + 1 < steps, egui::Button::new("Next ▶"))
            .on_hover_text("The next step. A change this step made is taken back first.")
            .clicked()
        {
            match app.learn.leave_step(&mut app.core) {
                Ok(()) => app.learn.step = step_idx + 1,
                Err(why) => app.core.status = why,
            }
        }
    });
}

fn predict_step(app: &mut TirApp, ui: &mut Ui, step: &Step) {
    for (i, o) in step.options.iter().enumerate() {
        let mut sel = app.learn.answer == Some(i);
        if ui
            .add_enabled(!app.learn.committed, egui::RadioButton::new(sel, o))
            .clicked()
        {
            sel = true;
        }
        if sel {
            app.learn.answer = Some(i);
        }
    }
    if !app.learn.committed {
        if ui
            .add_enabled(
                app.learn.answer.is_some(),
                egui::Button::new("Commit and see what happens"),
            )
            .clicked()
        {
            if let Some(a) = &step.action {
                app.learn.apply_change(&mut app.core, vec![a.clone()]);
            }
            app.learn.committed = true;
        }
        return;
    }
    let right = app.learn.answer == step.answer;
    ui.label(
        egui::RichText::new(if right {
            "✔ You predicted it."
        } else {
            "✖ Not quite. Look at the viewport."
        })
        .color(if right {
            theme::SUCCESS
        } else {
            theme::WARNING
        }),
    );
    if !step.explain.is_empty() {
        ui.label(&step.explain);
    }
    if let Some(Action::SetBypass { node, .. }) = &step.action {
        app.core.highlight = Some(*node);
    }
    if step.action.is_some() {
        let on_top = app.learn.change_on_top(&app.core);
        let undo = ui.add_enabled(on_top, egui::Button::new("Undo the change"));
        if on_top {
            if undo.clicked() {
                match app.learn.revert(&mut app.core) {
                    Ok(()) => app.learn.committed = true,
                    Err(why) => app.core.status = why,
                }
            }
        } else {
            undo.on_disabled_hover_text(
                "Already undone, or you have edited since. Use Edit > Undo for your own edits.",
            );
        }
    }
}

fn modify_step(app: &mut TirApp, ui: &mut Ui, step: &Step, step_idx: usize) {
    let key = (app.core.revision, app.learn.lesson, step_idx);
    let passes = match app.learn.pass_cache {
        Some((rev, l, s, ok)) if (rev, l, s) == key => ok,
        _ => {
            let ok = step.check.as_ref().is_some_and(|c| {
                c.passes(&tir_learn::normalised_graph(
                    &app.core.project.graph,
                    &app.core.registry,
                ))
            });
            app.learn.pass_cache = Some((key.0, key.1, key.2, ok));
            ok
        }
    };
    if passes {
        ui.label(egui::RichText::new("✔ Done!").color(theme::SUCCESS));
    } else {
        ui.label("Change the graph or the sliders until this is satisfied.");
    }
    if let Some(c) = &step.check
        && let Some(n) = c.node
        && ui.small_button("Show me the node").clicked()
    {
        app.core.selected = Some(n);
        app.core.highlight = Some(n);
    }
    if app.learn.hint_level < step.hints.len()
        && ui
            .button(format!(
                "Hint ({}/{})",
                app.learn.hint_level + 1,
                step.hints.len()
            ))
            .clicked()
    {
        app.learn.hint_level += 1;
    }
    for h in step.hints.iter().take(app.learn.hint_level) {
        ui.label(egui::RichText::new(h).italics());
    }
}

fn wire_step(app: &mut TirApp, ui: &mut Ui, step: &Step) {
    if !app.learn.wire_started {
        ui.label("Press Start: the wires are removed and you reconnect them. Your result is compared with the original.");
        if ui.button("Start").clicked() {
            // Keep the reference output (from the current preview) before unwiring.
            let reference = app
                .result
                .as_ref()
                .and_then(|v| v.first())
                .and_then(|v| v.field().cloned());
            if app.learn.start_wire(&mut app.core, reference) {
                app.show_graph = true;
            }
        }
        return;
    }
    let sim = match (
        &app.learn.wire_reference,
        app.result
            .as_ref()
            .and_then(|v| v.first())
            .and_then(|v| v.field()),
    ) {
        (Some(r), Some(cur)) => tir_learn::lesson::similarity(r, cur),
        _ => 0.0,
    };
    ui.label(format!("Match with the original: {:.0} %", sim * 100.0));
    if sim >= 0.95 {
        ui.label(
            egui::RichText::new("✔ That works! (Any wiring with the same result counts.)")
                .color(theme::SUCCESS),
        );
    }
    for h in &step.hints {
        ui.label(egui::RichText::new(h).weak().small());
    }
    if ui
        .button("Give up: restore the wires")
        .on_hover_text("Puts back the wires Start took away; wires you added elsewhere stay.")
        .clicked()
        && let Err(why) = app.learn.revert(&mut app.core)
    {
        app.core.status = why;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mode;
    use tir_core::NodeId;

    #[test]
    fn advanced_lessons_show_in_advanced_mode_and_others_only_in_learning() {
        let lesson = |advanced| Lesson {
            title: "T".into(),
            advanced,
            steps: vec![],
        };
        let plain = vec![("a.toml".to_string(), lesson(false))];
        let mixed = vec![
            ("a.toml".to_string(), lesson(false)),
            ("b.toml".to_string(), lesson(true)),
        ];
        for (mode, plain_shown, mixed_shown) in [
            (Mode::Learning, true, true),
            (Mode::Standard, false, false),
            (Mode::Advanced, false, true),
        ] {
            assert_eq!(lessons_shown(mode, &plain), plain_shown, "{mode:?}");
            assert_eq!(lessons_shown(mode, &mixed), mixed_shown, "{mode:?}");
        }
        // The flag is written only when set, so every shipped lesson keeps its text.
        assert!(!lesson(false).to_toml().unwrap().contains("advanced"));
        let t = lesson(true).to_toml().unwrap();
        assert!(t.contains("advanced = true"), "{t}");
        assert!(Lesson::from_toml(&t).unwrap().advanced);
        // What the right panel asks: an Advanced lesson project shows its lessons in Advanced.
        let mut state = LearnState {
            lessons: mixed,
            ..Default::default()
        };
        assert!(show_panel(Mode::Advanced, &state));
        assert!(!show_panel(Mode::Standard, &state));
        state.lessons = plain;
        assert!(!show_panel(Mode::Advanced, &state));
        assert!(show_panel(Mode::Learning, &state));
        state.lessons.clear();
        assert!(!show_panel(Mode::Learning, &state), "nothing to show");
    }

    /// Three nodes wired a -> b -> c, in Learning mode.
    fn wired_core() -> (Core, [NodeId; 3]) {
        let mut p = Project::new("t");
        let ids =
            [0.0, 200.0, 400.0].map(|x| p.graph.add_node("t", tir_core::Params::new(), [x, 0.0]));
        for w in ids.windows(2) {
            p.graph.connect(pin(w[0]), pin(w[1])).unwrap();
        }
        let mut core = Core::new(
            Project::new("t"),
            tir_nodes::shared_registry(),
            Mode::Learning,
        );
        core.load_project(p);
        (core, ids)
    }

    fn pin(node: NodeId) -> tir_core::PinRef {
        tir_core::PinRef { node, pin: 0 }
    }

    fn bypass(node: NodeId) -> Action {
        Action::SetBypass {
            node,
            old: false,
            new: true,
        }
    }

    #[test]
    fn a_predict_change_is_one_tagged_step_and_leaving_takes_it_back() {
        let (mut core, [id, ..]) = wired_core();
        let mut st = LearnState::default();
        let depth = core.project.history.undo_depth();
        assert!(st.apply_change(&mut core, vec![bypass(id)]));
        st.committed = true;
        assert!(core.project.graph.nodes[&id].bypass);
        assert_eq!(core.project.history.undo_depth(), depth + 1);
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some(LESSON_STEP)
        );
        assert!(st.change_on_top(&core));
        // Navigating away takes the change back and clears the step, so Commit cannot stack.
        st.leave_step(&mut core).unwrap();
        assert!(!core.project.graph.nodes[&id].bypass, "graph left altered");
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!st.committed && st.change.is_none());
        // Doing it again applies it once.
        assert!(st.apply_change(&mut core, vec![bypass(id)]));
        assert_eq!(core.project.history.undo_depth(), depth + 1);
    }

    #[test]
    fn taking_back_after_the_student_edited_keeps_their_edit() {
        let (mut core, [a, b, _]) = wired_core();
        let mut st = LearnState::default();
        assert!(st.apply_change(&mut core, vec![bypass(a)]));
        // The student edits afterwards: the lesson's step is no longer the newest.
        core.apply(bypass(b));
        assert!(!st.change_on_top(&core));
        st.revert(&mut core).unwrap();
        let g = &core.project.graph;
        assert!(!g.nodes[&a].bypass, "the lesson's bypass is taken back");
        assert!(g.nodes[&b].bypass, "the student's own edit stays");
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some(TAKE_BACK)
        );
        assert!(st.change.is_none());
    }

    #[test]
    fn wire_start_is_one_step_and_give_up_puts_the_wires_back() {
        let (mut core, [a, b, c]) = wired_core();
        let wires = core.project.graph.wires.clone();
        let depth = core.project.history.undo_depth();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        assert!(core.project.graph.wires.is_empty());
        assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
        assert!(st.wire_started);
        // The student reconnects one wire, wires c's input from a instead, and flags a node.
        core.apply(Action::Connect {
            wire: tir_core::Wire {
                from: pin(a),
                to: pin(b),
            },
        });
        core.apply(Action::Connect {
            wire: tir_core::Wire {
                from: pin(a),
                to: pin(c),
            },
        });
        core.apply(bypass(c));
        st.revert(&mut core).unwrap();
        assert_eq!(core.project.graph.wires, wires, "the wires as before Start");
        assert!(
            core.project.graph.nodes[&c].bypass,
            "the student's flag stays"
        );
        assert!(!st.wire_started && st.change.is_none());
    }

    #[test]
    fn leaving_a_started_wire_step_restores_the_wires() {
        let (mut core, _) = wired_core();
        let wires = core.project.graph.wires.clone();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        st.leave_step(&mut core).unwrap();
        assert_eq!(core.project.graph.wires, wires);
        assert!(!st.wire_started);
    }

    #[test]
    fn a_refused_start_leaves_the_step_unstarted() {
        let (mut core, [_, b, _]) = wired_core();
        core.apply(Action::SetLocked {
            node: b,
            old: false,
            new: true,
        });
        let mut st = LearnState::default();
        assert!(!st.start_wire(&mut core, None), "locked node refuses");
        assert!(!st.wire_started && st.change.is_none());
        assert!(!core.project.graph.wires.is_empty());
        // No wires at all: nothing to start.
        let mut empty = Core::new(
            Project::new("t"),
            tir_nodes::shared_registry(),
            Mode::Learning,
        );
        assert!(!st.start_wire(&mut empty, None));
    }

    /// `count` notes on node `n`, each its own undo step: enough to reach the undo cap.
    fn notes(core: &mut Core, n: NodeId, count: usize) {
        for i in 0..count {
            let old = core.project.graph.nodes[&n].note.clone();
            core.apply(Action::SetNote {
                node: n,
                old,
                new: format!("note {i}"),
            });
        }
    }

    fn replaying(core: &mut Core) {
        core.replay = Some(crate::ReplayState {
            pos: 0,
            playing: false,
            speed: 1.0,
            last_tick: 0.0,
            graph: tir_core::Graph::new(),
        });
    }

    /// During Replay undo is off: taking a change back is refused at once, with the reason,
    /// and the step is left as it is.
    #[test]
    fn taking_a_change_back_during_replay_refuses_at_once() {
        let (mut core, _) = wired_core();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        replaying(&mut core);
        assert_eq!(st.revert(&mut core), Err(REPLAY_ON.to_string()));
        assert_eq!(st.leave_step(&mut core), Err(REPLAY_ON.to_string()));
        assert!(st.wire_started && core.project.graph.wires.is_empty());
    }

    /// Reviewer's probe: Start, Edit > Undo (the wires come back), one edit of the student's,
    /// then Next. Leaving must not be blocked and the wires stay as before Start.
    #[test]
    fn next_after_the_student_undid_start_leaves_cleanly() {
        let (mut core, [a, ..]) = wired_core();
        let wires = core.project.graph.wires.clone();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        core.undo();
        core.apply(bypass(a));
        let edited = core.project.graph.clone();
        st.leave_step(&mut core).unwrap();
        assert_eq!(core.project.graph.wires, wires);
        assert_eq!(core.project.graph, edited, "nothing else is touched");
        assert!(!st.wire_started && st.change.is_none());
    }

    /// Reviewer's probe: Predict bypasses A, the student moves a slider and presses Ctrl+Z,
    /// then Next. The lesson's step is the newest again: it is undone and A is not bypassed.
    #[test]
    fn next_after_an_edit_and_its_undo_takes_the_change_back() {
        let (mut core, [a, b, _]) = wired_core();
        let mut st = LearnState::default();
        assert!(st.apply_change(&mut core, vec![bypass(a)]));
        core.apply(Action::MoveNode {
            node: b,
            old: [200.0, 0.0],
            new: [260.0, 0.0],
        });
        core.undo();
        st.leave_step(&mut core).unwrap();
        assert!(!core.project.graph.nodes[&a].bypass);
        assert_ne!(
            core.project.history.undo_label().as_deref(),
            Some(TAKE_BACK),
            "undone, not a new step"
        );
    }

    /// Reviewer's probe: more edits after Start than undo keeps, then Give up: the wires come
    /// back all the same.
    #[test]
    fn give_up_puts_the_wires_back_past_the_undo_cap() {
        let (mut core, [_, _, c]) = wired_core();
        let wires = core.project.graph.wires.clone();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        notes(&mut core, c, tir_core::action::MAX_UNDO_STEPS + 5);
        st.revert(&mut core).unwrap();
        assert_eq!(core.project.graph.wires, wires);
    }

    /// A change outside the history between (a remembered view, a brush size) does not stop
    /// the lesson's step from being undone as the newest step.
    #[test]
    fn a_change_outside_the_history_does_not_get_in_the_way() {
        let (mut core, [a, ..]) = wired_core();
        let mut st = LearnState::default();
        assert!(st.apply_change(&mut core, vec![bypass(a)]));
        core.mark_changed();
        assert!(st.change_on_top(&core));
        st.leave_step(&mut core).unwrap();
        assert!(!core.project.graph.nodes[&a].bypass);
        assert_ne!(
            core.project.history.undo_label().as_deref(),
            Some(TAKE_BACK)
        );
    }

    /// Reviewer's probe: after Start the student wires c into a's input (empty before Start).
    /// Restoring a -> b then b -> c would close a loop through that wire: it makes way, and
    /// Next leaves with both original wires back.
    #[test]
    fn a_student_wire_that_would_close_a_loop_makes_way() {
        let (mut core, [a, _, c]) = wired_core();
        let wires = core.project.graph.wires.clone();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        core.apply(Action::Connect {
            wire: tir_core::Wire {
                from: pin(c),
                to: pin(a),
            },
        });
        assert_eq!(core.project.graph.wires.len(), 1);
        st.leave_step(&mut core).unwrap();
        assert_eq!(
            core.project.graph.wires, wires,
            "both original wires, and no loop"
        );
        assert!(st.change.is_none());
    }

    /// A part that cannot be put back (a locked node): the rest is put back one part at a
    /// time, the student moves on (the step resets), and a lasting notice names what is left
    /// and why.
    #[test]
    fn a_locked_node_leaves_a_notice_and_the_student_moves_on() {
        let (mut core, [a, b, c]) = wired_core();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        // c is locked after Start: its wire cannot come back, a -> b can.
        core.apply(Action::SetLocked {
            node: c,
            old: false,
            new: true,
        });
        st.leave_step(&mut core).unwrap();
        let w = |from, to| tir_core::Wire {
            from: pin(from),
            to: pin(to),
        };
        assert!(
            core.project.graph.wires.contains(&w(a, b)),
            "the free wire is back"
        );
        assert!(
            !core.project.graph.wires.contains(&w(b, c)),
            "the locked one is left"
        );
        assert!(st.change.is_none() && !st.wire_started, "the step is reset");
        let n = &core
            .notices
            .get(TAKE_BACK_NOTICE)
            .expect("a lasting notice")
            .text;
        assert!(
            n.contains("could not be put back") && n.contains("ocked"),
            "{n}"
        );
    }

    /// Reviewer's probe: after Start the student wires c into a's input, and b is locked (its
    /// input refuses wires). The part-by-part take-back removed the student's c -> a to "make
    /// way" for a -> b, which was then refused: the student's wire was lost for nothing. Each
    /// part is planned on the graph as it is and lands whole or not at all.
    #[test]
    fn a_refused_restore_never_takes_the_students_wire_with_it() {
        let (mut core, [a, b, c]) = wired_core();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        let w = |from, to| tir_core::Wire {
            from: pin(from),
            to: pin(to),
        };
        core.apply(Action::Connect { wire: w(c, a) });
        core.apply(Action::SetLocked {
            node: b,
            old: false,
            new: true,
        });
        st.leave_step(&mut core).unwrap();
        assert_eq!(
            core.project.graph.wires,
            std::collections::BTreeSet::from([w(b, c), w(c, a)]),
            "b -> c is back; a -> b is refused, so the student's c -> a stays"
        );
        assert!(st.change.is_none() && !st.wire_started, "the step is reset");
        assert!(core.notices.get(TAKE_BACK_NOTICE).is_some());
    }

    /// Review: leaving a project (Save on "unsaved changes?" before opening another or
    /// closing) saved a started Wire step's state, its wires removed, into the project. The
    /// lesson's change is taken back first.
    #[test]
    fn saving_on_the_way_out_never_saves_the_lessons_own_change() {
        let Some(mut app) = crate::test_app() else {
            return;
        };
        let (core, _) = wired_core();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("wired.tir");
        core.project.clone().save(&dir).unwrap();
        let wires = core.project.graph.wires.clone();
        app.core.load_project(Project::load(&dir).unwrap());
        assert!(app.learn.start_wire(&mut app.core, None));
        assert!(app.core.project.graph.wires.is_empty() && app.core.is_dirty());
        app.save_and_go(crate::project_io::Pending::Close);
        app.finish_io();
        assert_eq!(
            Project::load(&dir).unwrap().graph.wires,
            wires,
            "saved with the wires as before the lesson's Start"
        );
        assert!(app.learn.change.is_none() && !app.learn.wire_started);
    }

    /// Final review: the lesson's change was taken back (and Replay ended) before the leave
    /// was certain. Now only once the save starts, and a failed save puts both back.
    #[test]
    fn a_failed_save_on_the_way_out_puts_the_lesson_and_replay_back() {
        let Some(mut app) = crate::test_app() else {
            return;
        };
        let (core, _) = wired_core();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("wired.tir");
        core.project.clone().save(&dir).unwrap();
        app.core.load_project(Project::load(&dir).unwrap());
        assert!(app.learn.start_wire(&mut app.core, None));
        replaying(&mut app.core);
        let rev = app.core.structure_rev;
        // A file where the folder should go: the save fails.
        let bad = tmp.path().join("taken.tir");
        std::fs::write(&bad, "not a folder").unwrap();
        app.start_save(
            bad,
            crate::project_io::Then::Go(crate::project_io::Pending::Close),
        );
        assert!(
            app.core.replay.is_none() && app.core.structure_rev > rev,
            "Replay left"
        );
        app.finish_io();
        assert!(
            app.core.project.graph.wires.is_empty(),
            "the lesson's change is back"
        );
        assert!(
            app.learn.wire_started && app.learn.change.is_some(),
            "the step too"
        );
        assert!(app.core.replay.is_some(), "and Replay");
        assert!(
            app.learn.change_on_top(&app.core),
            "as the newest undo step again"
        );
    }

    /// Leaving Replay (the button, and a save on the way out) shows and cooks the live graph
    /// again; going back into it does the same.
    #[test]
    fn leaving_and_resuming_replay_rebuild_and_cook() {
        let (mut core, _) = wired_core();
        assert!(
            core.exit_replay().is_none(),
            "not in Replay: nothing to leave"
        );
        replaying(&mut core);
        let (s, c) = (core.structure_rev, core.cook_rev);
        let r = core.exit_replay().expect("left");
        assert!(core.replay.is_none());
        assert_eq!((core.structure_rev, core.cook_rev), (s + 1, c + 1));
        core.resume_replay(r);
        assert!(core.replay.is_some());
        assert_eq!((core.structure_rev, core.cook_rev), (s + 2, c + 2));
    }
}
