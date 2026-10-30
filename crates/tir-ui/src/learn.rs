//! Lessons panel: Predict cards (FR-L5), Modify tasks (FR-L6) and Wire-it-up (FR-L7).

use crate::TirApp;
use egui::Ui;
use tir_learn::{Lesson, StepKind};
use tir_project::Project;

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
    }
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
    let names: Vec<String> = app
        .learn
        .lessons
        .iter()
        .map(|(_, l)| l.title.clone())
        .collect();
    let mut lesson_idx = app.learn.lesson;
    egui::ComboBox::from_id_salt("lesson")
        .selected_text(&names[lesson_idx])
        .show_ui(ui, |ui| {
            for (i, n) in names.iter().enumerate() {
                ui.selectable_value(&mut lesson_idx, i, n);
            }
        });
    if lesson_idx != app.learn.lesson {
        app.learn.lesson = lesson_idx;
        app.learn.step = 0;
        app.learn.reset_step();
    }
    let lesson = app.learn.lessons[app.learn.lesson].1.clone();
    if lesson.steps.is_empty() {
        return;
    }
    let step_idx = app.learn.step.min(lesson.steps.len() - 1);
    let step = lesson.steps[step_idx].clone();
    ui.label(
        egui::RichText::new(format!("Step {} of {}", step_idx + 1, lesson.steps.len())).weak(),
    );
    ui.label(egui::RichText::new(&step.prompt).strong());

    match step.kind {
        StepKind::Predict => {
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
                        app.core.apply(a.clone());
                    }
                    app.learn.committed = true;
                }
            } else {
                let right = app.learn.answer == step.answer;
                ui.label(
                    egui::RichText::new(if right {
                        "✔ You predicted it."
                    } else {
                        "✖ Not quite. Look at the viewport."
                    })
                    .color(if right {
                        egui::Color32::from_rgb(0, 158, 115)
                    } else {
                        egui::Color32::from_rgb(213, 94, 0)
                    }),
                );
                if !step.explain.is_empty() {
                    ui.label(&step.explain);
                }
                if let Some(a) = &step.action
                    && let tir_core::Action::SetBypass { node, .. } = a
                {
                    app.core.highlight = Some(*node);
                }
                if ui.button("Undo the change").clicked() {
                    app.core.undo();
                }
            }
        }
        StepKind::Modify => {
            let passes = step.check.as_ref().is_some_and(|c| {
                c.passes(&tir_learn::normalised_graph(
                    &app.core.project.graph,
                    &app.core.registry,
                ))
            });
            if passes {
                ui.label(
                    egui::RichText::new("✔ Done!").color(egui::Color32::from_rgb(0, 158, 115)),
                );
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
        StepKind::Wire => {
            if !app.learn.wire_started {
                ui.label("Press Start: the wires are removed and you reconnect them. Your result is compared with the original.");
                if ui.button("Start").clicked() {
                    // Keep the reference output (from the current preview) before unwiring.
                    app.learn.wire_reference = app
                        .result
                        .as_ref()
                        .and_then(|v| v.first())
                        .and_then(|v| v.field().cloned());
                    let wires: Vec<_> = app.core.project.graph.wires.iter().copied().collect();
                    for w in wires {
                        app.core.apply(tir_core::Action::Disconnect { wire: w });
                    }
                    app.learn.wire_started = true;
                    app.show_graph = true;
                }
            } else {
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
                        egui::RichText::new(
                            "✔ That works! (Any wiring with the same result counts.)",
                        )
                        .color(egui::Color32::from_rgb(0, 158, 115)),
                    );
                }
                for h in &step.hints {
                    ui.label(egui::RichText::new(h).weak().small());
                }
                if ui.button("Give up: restore the wires").clicked() {
                    // Undo back through the Disconnect actions that Start applied.
                    while app.core.project.graph.wires.is_empty()
                        && app.core.undo_last_is_disconnect()
                    {
                        app.core.undo();
                    }
                    app.learn.reset_step();
                }
            }
        }
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(step_idx > 0, egui::Button::new("◀ Back"))
            .clicked()
        {
            app.learn.step = step_idx - 1;
            app.learn.reset_step();
        }
        if ui
            .add_enabled(
                step_idx + 1 < lesson.steps.len(),
                egui::Button::new("Next ▶"),
            )
            .clicked()
        {
            app.learn.step = step_idx + 1;
            app.learn.reset_step();
        }
    });
}
