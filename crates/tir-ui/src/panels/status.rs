//! The status bar: the graphics card, the last cook, the cook in progress, the status line and
//! the graph's warnings.

use crate::TirApp;
use egui::Ui;
use std::sync::Arc;

/// The status bar's cook indicator: a progress bar (nodes done of nodes to cook, and the time
/// so far) for the 8K preview and for any cook that takes more than a moment, a spinner for a
/// quick one. Before the worker has started on a request there is no count yet, so the bar
/// is animated with no number.
fn cook_progress(app: &mut TirApp, ui: &mut Ui) {
    if app.cook_cancelled == Some(app.core.cook_rev)
        && (app.cooked_rev != app.core.cook_rev || app.cook_partial)
    {
        ui.label("Cook stopped");
        if ui
            .button("Cook again")
            .on_hover_text("Start the cook again for the project as it is.")
            .clicked()
        {
            app.cook_again();
        }
        return;
    }
    let big = app.big_preview.is_some();
    let secs = app
        .cook_started
        .map(|t| crate::clock::since(t).as_secs_f32());
    if let Some(secs) = secs.filter(|s| big || *s > 0.4) {
        let what = if big {
            format!("Cooking {}K preview", crate::BIG_PREVIEW_RES / 1024)
        } else {
            format!("Cooking {}² preview", app.cook_res())
        };
        let node = app
            .worker
            .current_node()
            .map(|n| format!(" · {}", crate::names::node_label(&app.core, n)))
            .unwrap_or_default();
        let bar = match app.worker.progress() {
            Some((done, total)) if total > 0 => egui::ProgressBar::new(done as f32 / total as f32)
                .text(format!(
                    "{what}… {done} / {total} nodes{node} · {secs:.0} s"
                )),
            _ => egui::ProgressBar::new(0.0)
                .animate(true)
                .text(format!("{what}… {secs:.0} s")),
        };
        ui.add(bar.desired_width(420.0));
        if ui
            .button("Cancel")
            .on_hover_text("Stop this cook. Change anything to cook again.")
            .clicked()
        {
            app.cancel_cook();
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    } else if app.cooked_rev != app.core.cook_rev || app.cook_partial || secs.is_some() {
        ui.spinner();
        ui.label(if app.cook_partial {
            "refining…"
        } else {
            "cooking…"
        });
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    } else if big {
        ui.label(format!(
            "{}K preview. Change anything to go back.",
            crate::BIG_PREVIEW_RES / 1024
        ));
    }
}

/// The graph's warnings, worked out again only when the project changed.
fn warnings(app: &TirApp, ctx: &egui::Context) -> Arc<Vec<String>> {
    let id = egui::Id::new("status-lint");
    let rev = (app.core.revision, app.core.structure_rev, app.core.cook_rev);
    if let Some((r, w)) = ctx.data(|d| d.get_temp::<((u64, u64, u64), Arc<Vec<String>>)>(id))
        && r == rev
    {
        return w;
    }
    let w: Arc<Vec<String>> = Arc::new(
        tir_core::lint::lint(app.core.graph(), &app.core.registry)
            .into_iter()
            .map(|w| w.to_string())
            .collect(),
    );
    ctx.data_mut(|d| d.insert_temp(id, (rev, w.clone())));
    w
}

/// True when [`cook_progress`] has something to draw: a cook is wanted, running, stopped part
/// way or the 8K look is on show.
fn cook_shown(app: &TirApp) -> bool {
    app.cook_started.is_some()
        || app.cooked_rev != app.core.cook_rev
        || app.cook_partial
        || app.big_preview.is_some()
}

pub fn status_bar(app: &mut TirApp, ui: &mut Ui) {
    egui::Panel::bottom("status").show(ui, |ui| {
        ui.horizontal(|ui| {
            // A line goes between two parts of the bar, never beside an empty one.
            let mut drawn = false;
            let mut part = |ui: &mut Ui| {
                if std::mem::replace(&mut drawn, true) {
                    ui.separator();
                }
            };
            // The graphics card and the cook's size and time are for people building graphs.
            // Learning keeps the bar to what is happening; Help has the graphics card.
            if app.core.mode != crate::Mode::Learning {
                part(ui);
                ui.label(format!("GPU: {}", app.gpu_name));
                part(ui);
                ui.label(format!(
                    "Preview {}²  ·  last cook {:.0} ms, {} nodes",
                    app.cook_res(),
                    app.last_cook_ms,
                    app.last_nodes_cooked
                ));
            }
            if cook_shown(app) {
                part(ui);
                cook_progress(app, ui);
            }
            if !app.core.status.is_empty() {
                part(ui);
                ui.label(&app.core.status);
            }
            let warnings = warnings(app, ui.ctx());
            if !warnings.is_empty() {
                part(ui);
                let text = match warnings.len() {
                    1 => "! 1 warning".to_string(),
                    n => format!("! {n} warnings"),
                };
                ui.menu_button(
                    egui::RichText::new(text).color(crate::theme::WARNING),
                    |ui| {
                        for w in warnings.iter() {
                            ui.label(format!("! {w}"));
                        }
                    },
                );
            }
            if !drawn {
                // An empty bar keeps its height, so the window does not jump when it fills.
                ui.label("");
            }
        });
    });
}
