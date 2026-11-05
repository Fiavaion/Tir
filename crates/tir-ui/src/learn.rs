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

/// A lesson's own change and where it stands in the history. Told apart with
/// [`tir_core::History::steps_started`] and the project's revision, which keep counting past
/// the undo cap (the undo depth does not), and found again by the step itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// The undo step as applied.
    action: Action,
    /// `Core::revision` right after it: anything since moves it.
    revision: u64,
}

/// Why a lesson step cannot take its change back while Replay is on.
pub(crate) const REPLAY_ON: &str =
    "Exit Replay first: this takes the lesson's change back, and undo is off during Replay.";

/// Why a Wire step cannot put the wires back.
pub(crate) const OUT_OF_REACH: &str = "The wires cannot be put back: Start was undone, or more \
     changes were made since than undo keeps. Use Edit > Undo, or open the lesson again.";

/// Undo every step from the newest back to and including the lesson's change `c`. Nothing is
/// undone when `c` is no longer within undo's reach, and it stops, saying why, as soon as an
/// undo changes nothing (so it can never spin).
fn undo_through(core: &mut Core, c: &Change) -> Result<(), String> {
    let n = core
        .project
        .history
        .undos_back_to(|a| *a == c.action)
        .ok_or_else(|| OUT_OF_REACH.to_string())?;
    for _ in 0..n {
        let before = core.revision;
        core.undo();
        if core.revision == before {
            return Err(format!(
                "Only part of the change could be taken back. {}",
                core.status
            ));
        }
    }
    Ok(())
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
    /// The step's own change (Predict's action, Wire's Start), one undo step tagged
    /// [`LESSON_STEP`], and where it stands.
    pub change: Option<Change>,
    /// Whether the Modify step on screen is satisfied, with the project revision, lesson and
    /// step it was worked out for (the check walks a copy of the graph, so not every frame).
    pass_cache: Option<(u64, usize, usize, bool)>,
}

impl LearnState {
    pub fn reload(&mut self, project: &Project) {
        self.lessons = tir_learn::load_lessons(project).unwrap_or_default();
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

    /// Apply the step's own edits as one undo step tagged [`LESSON_STEP`] and remember where it
    /// sits. False (and nothing remembered) when there was nothing to apply or the edit was
    /// refused (a locked or frozen node).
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
        self.change = applied.then_some(Change {
            action,
            revision: core.revision,
        });
        applied
    }

    /// The step's change is still the newest undo step (nothing has happened since), so one
    /// undo takes back exactly it.
    fn change_on_top(&self, core: &Core) -> bool {
        self.change
            .as_ref()
            .is_some_and(|c| c.revision == core.revision)
            && core.project.history.undo_label().as_deref() == Some(LESSON_STEP)
    }

    /// Take back the step's change. With `through_later_edits` (Wire: the student gives up or
    /// leaves) everything done since it was applied goes too, so the graph is as it was before
    /// Start; otherwise only a change that is still the newest step is undone. The step is then
    /// ready to be done again. `Err` says why nothing was taken back (Replay is on, or the
    /// change is out of undo's reach); the step then stays as it is.
    fn revert(&mut self, core: &mut Core, through_later_edits: bool) -> Result<(), String> {
        if let Some(c) = self.change.clone() {
            let needs_undo = through_later_edits || self.change_on_top(core);
            if needs_undo && core.replay.is_some() {
                return Err(REPLAY_ON.into());
            }
            if through_later_edits {
                undo_through(core, &c)?;
            } else if self.change_on_top(core) {
                core.undo();
            }
        }
        self.reset_step();
        Ok(())
    }

    /// Leave the step on screen for another: its change is taken back first, so the graph is
    /// never left altered and the next visit does not apply it twice. `Err` (with the reason)
    /// when it cannot be, and the step stays on screen.
    fn leave_step(&mut self, core: &mut Core) -> Result<(), String> {
        let through = self.wire_started;
        self.revert(core, through)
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
                match app.learn.revert(&mut app.core, false) {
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
        .on_hover_text("Back to the graph as it was before Start; your reconnections go too.")
        .clicked()
        && let Err(why) = app.learn.revert(&mut app.core, true)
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
    fn undo_the_change_never_takes_the_students_own_later_step() {
        let (mut core, [a, b, _]) = wired_core();
        let mut st = LearnState::default();
        assert!(st.apply_change(&mut core, vec![bypass(a)]));
        // The student edits afterwards: the lesson's step is no longer the newest.
        core.apply(bypass(b));
        let depth = core.project.history.undo_depth();
        assert!(!st.change_on_top(&core));
        st.revert(&mut core, false).unwrap();
        assert!(core.project.graph.nodes[&a].bypass && core.project.graph.nodes[&b].bypass);
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(st.change.is_none());
    }

    #[test]
    fn wire_start_is_one_step_and_give_up_restores_through_later_edits() {
        let (mut core, [a, b, c]) = wired_core();
        let wires = core.project.graph.wires.clone();
        let depth = core.project.history.undo_depth();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        assert!(core.project.graph.wires.is_empty());
        assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
        assert!(st.wire_started);
        // The student reconnects one wire and flags a node, then gives up.
        core.apply(Action::Connect {
            wire: tir_core::Wire {
                from: pin(a),
                to: pin(b),
            },
        });
        core.apply(bypass(c));
        st.revert(&mut core, true).unwrap();
        assert_eq!(core.project.graph.wires, wires, "wires restored");
        assert_eq!(core.project.history.undo_depth(), depth);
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

    /// Reviewer's probe: Give up (or Back, Next, another lesson) during Replay used to loop for
    /// ever on an undo that Replay refuses. It must answer at once with the reason and leave
    /// the step as it is.
    #[test]
    fn taking_a_change_back_during_replay_refuses_at_once() {
        let (mut core, _) = wired_core();
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        core.replay = Some(crate::ReplayState {
            pos: 0,
            playing: false,
            speed: 1.0,
            last_tick: 0.0,
            graph: tir_core::Graph::new(),
        });
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let give_up = st.revert(&mut core, true);
            let leave = st.leave_step(&mut core);
            let _ = tx.send((
                give_up,
                leave,
                st.wire_started,
                core.project.graph.wires.len(),
            ));
        });
        let (give_up, leave, started, wires) = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("Give up must not hang during Replay");
        assert_eq!(give_up, Err(REPLAY_ON.to_string()));
        assert_eq!(leave, Err(REPLAY_ON.to_string()));
        assert!(started && wires == 0, "the step is left as it was");
    }

    /// Reviewer's probe: at the 500-step undo cap the depth stops changing, so a Predict was
    /// reported as not applied and Give up could not put the wires back.
    #[test]
    fn lesson_changes_work_at_the_undo_cap() {
        let (mut core, [a, b, c]) = wired_core();
        notes(&mut core, c, tir_core::action::MAX_UNDO_STEPS + 5);
        let depth = core.project.history.undo_depth();
        assert_eq!(depth, tir_core::action::MAX_UNDO_STEPS);
        let mut st = LearnState::default();
        assert!(
            st.apply_change(&mut core, vec![bypass(a)]),
            "applied at the cap"
        );
        assert!(st.change_on_top(&core));
        st.revert(&mut core, false).unwrap();
        assert!(!core.project.graph.nodes[&a].bypass);
        let wires = core.project.graph.wires.clone();
        assert!(st.start_wire(&mut core, None), "started at the cap");
        core.apply(bypass(b));
        st.revert(&mut core, true).unwrap();
        assert_eq!(core.project.graph.wires, wires, "the wires are back");
        assert!(!core.project.graph.nodes[&b].bypass);
    }

    /// Start undone by the student, then Give up: nothing else is undone; it says why.
    #[test]
    fn give_up_after_start_was_undone_undoes_nothing_else() {
        let (mut core, [a, ..]) = wired_core();
        core.apply(bypass(a));
        let mut st = LearnState::default();
        assert!(st.start_wire(&mut core, None));
        core.undo();
        let before = core.project.graph.clone();
        assert_eq!(st.revert(&mut core, true), Err(OUT_OF_REACH.to_string()));
        assert_eq!(core.project.graph, before, "the student's own bypass stays");
    }
}
