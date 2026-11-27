//! The panels around the viewport: the menu bar ([`menu`]), the status bar ([`status`]), the
//! right panel with its Details and sliders tabs, Simple view, the Replay bar and the Build
//! dialog ([`build`]). The node settings themselves are in [`crate::details`].

mod build;
mod help;
mod menu;
mod status;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use crate::details::param_row;
pub use build::{BuildDialog, build_window, memory_note};
pub use help::keys_window;
pub use menu::menu_bar;
pub use status::status_bar;

use crate::details::{Tab, sliders_tab_name};
use crate::{Mode, Replace, ReplayState, TirApp};
use egui::Ui;

/// Scenes are written whole, with no construction log to replay.
fn can_replay(app: &TirApp) -> bool {
    app.core.project.meta.grade != "scene" && !app.core.project.history.log.is_empty()
}

/// Start Replay at time `now` (the input clock its playback runs on).
fn start_replay(app: &mut TirApp, now: f64) {
    app.core.replay = Some(ReplayState {
        pos: 0,
        playing: true,
        speed: 1.0,
        last_tick: now,
        graph: tir_core::Graph::new(),
    });
    app.core.structure_rev += 1;
    app.core.cook_rev += 1;
    app.show_graph = true;
}

/// The right panel, docked in every mode with the graph shown: the Details tab and the
/// sliders tab ("Recipe" in Learning, first there; "Project" elsewhere, after Details).
pub fn right_panel(app: &mut TirApp, ui: &mut Ui) {
    app.inspector
        .follow_selection(app.core.selected, app.canvas.selected_group);
    crate::details::poll_browse(app, ui.ctx());
    let (min, max) = side_limits(ui, 300.0, RIGHT_SHARE);
    egui::Panel::right("inspector")
        .resizable(true)
        .default_size(380.0)
        .min_size(min)
        .max_size(max)
        .show(ui, |ui| {
            // Replay drives the whole graph while it runs, so it stays above both tabs.
            if app.core.replay.is_some() {
                replay_bar(app, ui);
                ui.separator();
            }
            let mode = app.core.mode;
            let sliders = sliders_tab_name(mode);
            let details = (
                Tab::Details,
                "Details",
                "Every setting of the selected node",
            );
            let slider_help = match mode {
                Mode::Learning => "The sliders this Recipe was made with",
                Mode::Standard | Mode::Advanced => "The project's sliders and its nodes",
            };
            let tabs = match mode {
                Mode::Learning => [(Tab::Sliders, sliders, slider_help), details],
                Mode::Standard | Mode::Advanced => [details, (Tab::Sliders, sliders, slider_help)],
            };
            let shown = app.inspector.tab(mode);
            ui.horizontal(|ui| {
                for (tab, label, help) in tabs {
                    let on = shown == tab;
                    let r = ui
                        .add(egui::Button::selectable(on, label).min_size(egui::vec2(72.0, 24.0)))
                        .on_hover_text(help);
                    r.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, label)
                    });
                    if r.clicked() {
                        app.inspector.set_tab(tab);
                    }
                }
            });
            ui.separator();
            // The scroll area fills the panel, so the panel keeps the width the student
            // dragged it to. A row must fit the width it is given (see the param_row tests):
            // a vertical-only area grows to fit anything wider.
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // A lesson's "Show me the node" (`highlight`) stays when nothing is hovered.
                    app.core.hovered = match shown {
                        Tab::Details => {
                            crate::details::details_tab(app, ui);
                            None
                        }
                        Tab::Sliders => project_tab(app, ui),
                    };
                    if crate::learn::show_panel(app.core.mode, &app.learn) {
                        ui.separator();
                        crate::learn::panel(app, ui);
                    }
                });
        });
}

/// The project's sliders, then (outside Learning) every node with settings, to choose one.
/// Returns the node under the pointer, for the canvas highlight.
fn project_tab(app: &mut TirApp, ui: &mut Ui) -> Option<tir_core::NodeId> {
    ui.heading(match app.core.mode {
        Mode::Learning => "Recipe sliders",
        Mode::Standard | Mode::Advanced => "Project sliders",
    });
    let mut hovered = crate::sliders::promoted_sliders(app, ui);
    if app.core.mode == Mode::Learning {
        return hovered;
    }
    ui.separator();
    ui.label(egui::RichText::new("Nodes").strong());
    ui.label(
        egui::RichText::new("Choose a node to see its settings in the Details tab.")
            .weak()
            .small(),
    );
    let mut chosen = None;
    let g = app.core.graph();
    for n in g.nodes.values() {
        let Some(s) = app.core.registry.schema(&n.type_id) else {
            continue;
        };
        if s.params.is_empty() {
            continue;
        }
        let title = crate::actions::node_title(n, Some(s));
        let r = ui
            .add(egui::Button::selectable(
                app.core.selected == Some(n.id),
                format!("{title}  ·  node {}", n.id.0),
            ))
            .on_hover_text(&s.help);
        if r.hovered() {
            hovered = Some(n.id);
        }
        if r.clicked() {
            chosen = Some(n.id);
        }
    }
    if let Some(n) = chosen {
        crate::actions::run(app, crate::actions::Command::OpenSettings(n));
    }
    hovered
}

pub fn simple_panel(app: &mut TirApp, ui: &mut Ui) {
    let (min, max) = side_limits(ui, 300.0, RIGHT_SHARE);
    egui::Panel::right("simple")
        .resizable(true)
        .default_size(360.0)
        .min_size(min)
        .max_size(max)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.heading(&app.core.project.meta.name);
                    if !app.core.project.meta.description.is_empty() {
                        ui.label(&app.core.project.meta.description);
                    }
                    ui.add_space(8.0);
                    app.core.hovered = crate::sliders::promoted_sliders(app, ui);
                    ui.add_space(16.0);
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new("How is this made?").size(16.0),
                        ))
                        .clicked()
                    {
                        app.show_graph = true;
                    }
                    ui.label("Reveals the node graph behind these sliders.");
                    ui.add_space(8.0);
                    let is_scene = app.core.project.meta.grade == "scene";
                    if can_replay(app) {
                        if ui.button("Replay how it was built").clicked() {
                            start_replay(app, ui.input(|i| i.time));
                        }
                        ui.add_space(8.0);
                    }
                    ui.separator();
                    let open_recipe = tir_learn::all_recipes()
                        .into_iter()
                        .find(|r| {
                            r.grade == app.core.project.meta.grade
                                && r.name == app.core.project.meta.name
                        })
                        .map(|r| r.slug);
                    ui.label(if is_scene {
                        "Recipes to learn from"
                    } else if open_recipe.is_some() {
                        "Other Recipes"
                    } else {
                        "Recipes"
                    });
                    if ui
                        .small_button("Browse all scenes…")
                        .on_hover_text("Open the picker with every Recipe and Scene")
                        .clicked()
                    {
                        app.picker.open = true;
                    }
                    for r in tir_learn::all_recipes() {
                        if Some(r.slug) == open_recipe {
                            continue;
                        }
                        if ui
                            .small_button(r.name)
                            .on_hover_text(r.description)
                            .clicked()
                        {
                            app.replace_project(Replace::Recipe(r.slug.into()));
                        }
                    }
                });
        });
}

/// The most of the window width the right panel may take, so the viewport keeps the rest.
pub(crate) const RIGHT_SHARE: f32 = 0.4;

/// The (smallest, largest) width in points of a side panel that wants at least `min` and at
/// most `share` of the window: on a small window the share wins, so no panel can push the
/// viewport out.
pub(crate) fn side_limits(ui: &Ui, min: f32, share: f32) -> (f32, f32) {
    limits(ui.ctx().content_rect().width(), min, share)
}

/// [`side_limits`] for a window `total` points across (or tall, for a bottom panel).
pub(crate) fn limits(total: f32, min: f32, share: f32) -> (f32, f32) {
    let max = (total * share).floor().max(120.0);
    (min.min((max * 0.75).floor()), max)
}

/// A small button with a target at least 24 points square, and `name` as the name a screen
/// reader gives it (symbol buttons such as ↺ say nothing on their own).
pub(crate) fn small_button(ui: &mut Ui, enabled: bool, text: &str, name: &str) -> egui::Response {
    let r = ui.add_enabled(
        enabled,
        egui::Button::new(text)
            .small()
            .min_size(egui::vec2(24.0, 24.0)),
    );
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    r
}

fn replay_bar(app: &mut TirApp, ui: &mut Ui) {
    let len = app.core.project.history.log.len();
    let log = &app.core.project.history.log;
    let (graph, registry) = (&app.core.project.graph, &app.core.registry);
    let Some(r) = &mut app.core.replay else {
        return;
    };
    ui.heading("Replay");
    ui.label("Watch the graph build itself, node by node.");
    let mut pos = r.pos;
    if ui
        .add(egui::Slider::new(&mut pos, 0..=len).text("step"))
        .changed()
    {
        r.pos = pos;
        r.playing = false;
    }
    ui.horizontal(|ui| {
        if ui
            .button(if r.playing { "⏸" } else { "▶" })
            .on_hover_text(if r.playing { "Pause" } else { "Play" })
            .clicked()
        {
            r.playing = !r.playing;
        }
        if ui.button("⏮").on_hover_text("Back to the start").clicked() {
            r.pos = 0;
        }
        if ui.button("◀").on_hover_text("Step back").clicked() {
            r.pos = crate::replay_step(log, graph, registry, r.pos, false);
        }
        if ui.button("▶|").on_hover_text("Step forward").clicked() {
            r.pos = crate::replay_step(log, graph, registry, r.pos, true);
        }
        ui.add(egui::Slider::new(&mut r.speed, 0.5..=2.0).text("speed"));
    });
    let caption = log
        .iter()
        .take(r.pos)
        .rev()
        .find(|e| !e.caption.is_empty())
        .map(|e| e.caption.clone());
    let last = r
        .pos
        .checked_sub(1)
        .and_then(|i| log.get(i))
        .map(|e| e.action.describe())
        .unwrap_or_else(|| "Empty canvas".into());
    ui.label(egui::RichText::new(last).strong());
    if let Some(c) = caption {
        ui.label(c);
    }
    if ui.button("Exit replay").clicked() {
        app.core.exit_replay();
    }
}
