//! Menus, status bar, parameter panel, Simple view, Replay bar and the Build dialog.

use crate::platform::CMD;
use crate::{Mode, Replace, ReplayState, TirApp};
use egui::Ui;
use tir_core::{Node, NodeSchema, ParamKind, ParamSchema, ParamValue};

pub fn menu_bar(app: &mut TirApp, ui: &mut Ui) {
    egui::Panel::top("menu").show(ui, |ui| {
        egui::containers::menu::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New project").clicked() {
                    app.replace_project(Replace::Empty);
                    ui.close();
                }
                if ui
                    .button("Browse scenes…")
                    .on_hover_text("Pick a Recipe or Scene from pictures")
                    .clicked()
                {
                    app.picker.open = true;
                    ui.close();
                }
                if ui
                    .button("New from Scene…")
                    .on_hover_text(crate::presets::START_HELP)
                    .clicked()
                {
                    app.picker.open_to_start_from();
                    ui.close();
                }
                ui.menu_button("Open Recipe", |ui| {
                    for r in tir_learn::all_recipes() {
                        if ui
                            .button(format!("{}  ({})", r.name, r.grade))
                            .on_hover_text(r.description)
                            .clicked()
                        {
                            app.replace_project(Replace::Recipe(r.slug.into()));
                            ui.close();
                        }
                    }
                });
                ui.menu_button("Open Scene", |ui| {
                    let mut group = "";
                    for sc in tir_learn::all_scenes() {
                        if sc.group != group {
                            if !group.is_empty() {
                                ui.separator();
                            }
                            ui.label(egui::RichText::new(sc.group).small().weak());
                            group = sc.group;
                        }
                        if ui.button(sc.name).on_hover_text(sc.description).clicked() {
                            app.replace_project(Replace::Scene(sc.slug.into()));
                            ui.close();
                        }
                    }
                });
                if ui.button("Open…").clicked() {
                    app.replace_project(Replace::Browse);
                    ui.close();
                }
                ui.add_enabled_ui(!app.recent.is_empty(), |ui| {
                    ui.menu_button("Open Recent", |ui| {
                        for d in app.recent.clone() {
                            if ui
                                .button(crate::recent::display_name(&d))
                                .on_hover_text(d.display().to_string())
                                .clicked()
                            {
                                app.replace_project(Replace::Path(d.clone()));
                                ui.close();
                            }
                        }
                    });
                });
                ui.separator();
                if ui.button(format!("Save   {CMD}S")).clicked() {
                    app.save(false);
                    ui.close();
                }
                if ui.button("Save As…").clicked() {
                    app.save(true);
                    ui.close();
                }
                if ui
                    .button("Save as My Preset…")
                    .on_hover_text(
                        "Keep this landscape with a picture, to start new projects from later",
                    )
                    .clicked()
                {
                    app.presets.ask_name(&app.core.project.meta.name);
                    ui.close();
                }
                ui.separator();
                if ui.button("Build / Export…").clicked() {
                    app.build.open = true;
                    ui.close();
                }
            });
            ui.menu_button("Edit", |ui| {
                let label = app
                    .core
                    .project
                    .history
                    .undo_label()
                    .map(|l| format!("Undo {l}   {CMD}Z"))
                    .unwrap_or(format!("Undo   {CMD}Z"));
                if ui
                    .add_enabled(
                        app.core.project.history.can_undo(),
                        egui::Button::new(label),
                    )
                    .clicked()
                {
                    app.core.undo();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        app.core.project.history.can_redo(),
                        egui::Button::new(format!("Redo   Shift+{CMD}Z")),
                    )
                    .clicked()
                {
                    app.core.redo();
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        app.core.replay.is_none(),
                        egui::Button::new(crate::NEW_SEEDS),
                    )
                    .on_hover_text(
                        "Try another version of the whole landscape: every random pattern \
                         (noise, gullies, rivers, dunes, rock layers, colour patches) gets a \
                         new seed and all your other settings stay the same. Undo brings the \
                         old one back.",
                    )
                    .clicked()
                {
                    app.core.new_seeds_for_everything();
                    ui.close();
                }
                if app.core.mode.advanced() {
                    ui.separator();
                    let editable = app.core.replay.is_none();
                    if ui
                        .add_enabled(editable, egui::Button::new(format!("Group selected nodes   {CMD}G")))
                        .on_hover_text(
                            "Put the selected nodes in a group (shift-click or shift-drag to \
                             select several).",
                        )
                        .clicked()
                    {
                        crate::groups_ui::group_selection(app);
                        ui.close();
                    }
                    if ui
                        .add_enabled(editable, egui::Button::new(format!("Ungroup   Shift+{CMD}G")))
                        .on_hover_text("Remove the selected group; its nodes stay where they are.")
                        .clicked()
                    {
                        crate::groups_ui::ungroup_selection(app);
                        ui.close();
                    }
                }
            });
            ui.menu_button("View", |ui| {
                ui.label("Mode");
                for m in Mode::ALL {
                    let help = match m {
                        Mode::Learning => "Simple view, lessons, Replay and the beginner node palette.",
                        Mode::Standard => "Straight to the node graph with the full node library; the teaching layer is hidden.",
                        Mode::Advanced => "Everything in Standard, plus tools for changing how the project is put together, such as editing its sliders.",
                    };
                    if ui
                        .radio(app.core.mode == m, m.label())
                        .on_hover_text(help)
                        .clicked()
                    {
                        app.core.set_mode(m);
                        app.show_graph = true;
                        ui.close();
                    }
                }
                ui.separator();
                if app.core.mode.advanced() {
                    ui.checkbox(&mut app.show_outliner, "Outliner").on_hover_text(
                        "A side panel listing every group and node, nested groups inside their \
                         parents, with their masks and show, solo and lock switches",
                    );
                }
                if ui
                    .checkbox(&mut app.settings_on_nodes, "Settings on nodes")
                    .on_hover_text("Show each node's key settings on the node itself in the graph")
                    .changed()
                {
                    crate::save_setting(
                        crate::SETTINGS_ON_NODES,
                        &app.settings_on_nodes.to_string(),
                    );
                }
                if app.core.mode == Mode::Learning
                    && ui
                        .button(if app.show_graph {
                            "Simple view"
                        } else {
                            "Graph view"
                        })
                        .clicked()
                {
                    app.show_graph = !app.show_graph;
                    ui.close();
                }
                if ui
                    .button("Material…")
                    .on_hover_text("The landscape material sent to Unreal: layers, masks and textures")
                    .clicked()
                {
                    app.materials.open = true;
                    ui.close();
                }
                if ui.button("Reset camera").clicked() {
                    app.viewport
                        .reset_camera(app.core.project.meta.extent.size_m[0]);
                    ui.close();
                }
                if ui
                    .button("Remember light & camera")
                    .on_hover_text("Store the current sun, haze and camera in the project")
                    .clicked()
                {
                    app.remember_view();
                    ui.close();
                }
                ui.separator();
                ui.label("Preview resolution");
                for r in crate::PREVIEW_RESOLUTIONS {
                    if ui.radio(app.preview_res == r, format!("{r}²")).clicked() {
                        app.preview_res = r;
                        crate::save_setting("preview_res", &r.to_string());
                        app.core.cook_rev += 1;
                        ui.close();
                    }
                }
                if app.big_preview.is_some() {
                    if ui
                        .button("Back to normal preview")
                        .on_hover_text("Stop the 8K preview and show the normal preview size again")
                        .clicked()
                    {
                        app.end_big_preview();
                        ui.close();
                    }
                } else if ui
                    .button("Preview at 8K")
                    .on_hover_text(
                        "Cook the graph once at 8192² to inspect the detail. It takes a while                          and a lot of memory; changing anything goes back to the normal preview.",
                    )
                    .clicked()
                {
                    app.start_big_preview();
                    ui.close();
                }
                ui.separator();
                ui.label("Look (when no colour node is wired)");
                for b in tir_viewport::Biome::ALL {
                    if ui.radio(app.viewport.settings.biome == b, b.label()).clicked() {
                        app.viewport.settings.biome = b;
                    }
                }
                let mut snow = app.viewport.settings.snow_line_m.is_finite();
                if ui.checkbox(&mut snow, "Snow line").changed() {
                    app.viewport.settings.snow_line_m = if snow {
                        app.core.project.meta.extent.size_m[0] * 0.25
                    } else {
                        f32::NEG_INFINITY
                    };
                }
                if snow {
                    ui.add(
                        egui::Slider::new(&mut app.viewport.settings.snow_line_m, 0.0..=6000.0)
                            .text("Snow line (m)"),
                    );
                }
                ui.separator();
                if ui
                    .checkbox(&mut app.viewport.settings.textured, "Textured preview")
                    .on_hover_text("Show the material's real tiled textures. Off shows each layer's average colour.")
                    .changed()
                {
                    crate::save_setting(
                        "textured_preview",
                        &app.viewport.settings.textured.to_string(),
                    );
                    crate::textured_preview_changed(&app.core, &mut app.viewport.textured_rev);
                }
                ui.checkbox(&mut app.viewport.settings.shadows, "Sun shadows");
                ui.checkbox(&mut app.viewport.settings.ambient_occlusion, "Ambient occlusion");
                ui.add(
                    egui::Slider::new(&mut app.viewport.settings.fog, 0.0..=0.0002)
                        .text("Haze")
                        .custom_formatter(|v, _| format!("{:.0}", v * 1e6)),
                );
                let mut water = app.viewport.settings.water_level_m.is_finite();
                if ui
                    .checkbox(&mut water, "Sea level")
                    .on_hover_text("A flat sea-level plane across the terrain. Rivers and lakes from the graph are separate and always shown.")
                    .changed() {
                    app.viewport.settings.water_level_m = if water { 0.0 } else { f32::NEG_INFINITY };
                }
                if water {
                    ui.add(
                        egui::Slider::new(&mut app.viewport.settings.water_level_m, -500.0..=3000.0)
                            .text("Sea level (m)"),
                    );
                }
                ui.add(
                    egui::Slider::new(&mut app.viewport.settings.sun_azimuth_deg, 0.0..=360.0)
                        .text("Sun direction"),
                );
                ui.add(
                    egui::Slider::new(&mut app.viewport.settings.sun_altitude_deg, 5.0..=85.0)
                        .text("Sun height"),
                );
                ui.add(
                    egui::Slider::new(&mut app.viewport.settings.exaggeration, 0.2..=4.0)
                        .text("Height exaggeration"),
                );
                ui.add(
                    egui::Slider::new(&mut app.viewport.settings.contour_interval_m, 0.0..=500.0)
                        .text("Contours (m, 0 = off)"),
                );
                app.viewport.dirty = true;
            });
            if app.core.mode == Mode::Learning {
            ui.menu_button("Learn", |ui| {
                if ui.button("How is this made?").clicked() {
                    app.show_graph = true;
                    app.reveal_started = Some(ui.input(|i| i.time));
                    ui.close();
                }
                if can_replay(app) && ui.button("Replay how it was built").clicked() {
                    start_replay(app);
                    ui.close();
                }
                if ui.button("Lessons panel").clicked() {
                    app.show_graph = true;
                    app.learn.visible = true;
                    ui.close();
                }
            });
            }
            ui.separator();
            ui.label(egui::RichText::new(&app.core.project.meta.name).strong());
            if app.core.mode == Mode::Learning {
                match app.core.project.meta.grade.as_str() {
                    "" => {}
                    "scene" => {
                        ui.label("· Scene");
                    }
                    grade => {
                        ui.label(format!("· {grade} Recipe"));
                    }
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button(if app.unreal.auto { "Unreal ⚫" } else { "Unreal" })
                    .on_hover_text("Send the terrain to a running Unreal editor")
                    .clicked()
                {
                    app.unreal.open = !app.unreal.open;
                }
                if ui
                    .small_button(if app.assistant.open { "Assistant ⏷" } else { "Assistant" })
                    .on_hover_text("Ask for changes in plain language")
                    .clicked()
                {
                    app.assistant.open = !app.assistant.open;
                }
                // Segmented control; this row lays out right to left, so Advanced is added first.
                for m in Mode::ALL.into_iter().rev() {
                    let active = app.core.mode == m;
                    let help = match m {
                        Mode::Learning => "Learning mode: Simple view, lessons, Replay and the beginner palette.",
                        Mode::Standard => "Standard mode: straight to the node graph with the full node library.",
                        Mode::Advanced => "Advanced mode: everything in Standard, plus editing the project's sliders.",
                    };
                    if ui
                        .selectable_label(active, m.label())
                        .on_hover_text(help)
                        .clicked()
                        && !active
                    {
                        app.core.set_mode(m);
                        app.show_graph = true;
                    }
                }
            });
        });
    });
}

/// The status bar's cook indicator: a progress bar (nodes done of nodes to cook, and the time
/// so far) for the 8K preview and for any cook that takes more than a moment, a spinner for a
/// quick one. Before the worker has started on a request there is no count yet, so the bar
/// is animated with no number.
fn cook_progress(app: &mut TirApp, ui: &mut Ui) {
    let big = app.big_preview.is_some();
    let secs = app.cook_started.map(|t| t.elapsed().as_secs_f32());
    if let Some(secs) = secs.filter(|s| big || *s > 0.4) {
        let what = if big {
            "Cooking 8K preview".to_string()
        } else {
            format!("Cooking {}² preview", app.cook_res())
        };
        let bar = match app.worker.progress() {
            Some((done, total)) if total > 0 => egui::ProgressBar::new(done as f32 / total as f32)
                .text(format!("{what}… {done} / {total} nodes · {secs:.0} s")),
            _ => egui::ProgressBar::new(0.0)
                .animate(true)
                .text(format!("{what}… {secs:.0} s")),
        };
        ui.add(bar.desired_width(300.0));
        if big && ui.button("Cancel").clicked() {
            app.end_big_preview();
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
        ui.label("8K preview. Change anything to go back.");
    }
}

pub fn status_bar(app: &mut TirApp, ui: &mut Ui) {
    egui::Panel::bottom("status").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(format!("GPU: {}", app.gpu_name));
            ui.separator();
            ui.label(format!(
                "Preview {}²  ·  last cook {:.0} ms, {} nodes",
                app.cook_res(),
                app.last_cook_ms,
                app.last_nodes_cooked
            ));
            ui.separator();
            cook_progress(app, ui);
            ui.separator();
            ui.label(&app.core.status);
            for w in tir_core::lint::lint(app.core.graph(), &app.core.registry) {
                ui.separator();
                ui.colored_label(egui::Color32::from_rgb(200, 150, 60), format!("! {w}"));
            }
        });
    });
}

/// Scenes are written whole, with no construction log to replay.
fn can_replay(app: &TirApp) -> bool {
    app.core.project.meta.grade != "scene" && !app.core.project.history.log.is_empty()
}

fn start_replay(app: &mut TirApp) {
    let now = 0.0;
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

/// The right panel's two tabs: the selected node's settings, and the project's own sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Node,
    Project,
}

/// Which tab the right panel shows, and which node types show "More settings" open.
pub(crate) struct Inspector {
    pub tab: Tab,
    /// The node and group selected last frame: choosing another one turns to the Node tab.
    seen: (Option<tir_core::NodeId>, Option<tir_core::GroupId>),
    /// Node types whose "More settings" is open, kept in the settings file (`more_settings`)
    /// so it stays open for that kind of node in every project and after a restart.
    pub more_open: std::collections::BTreeSet<String>,
}

/// The settings-file key holding [`Inspector::more_open`].
const MORE_KEY: &str = "more_settings";

impl Inspector {
    /// The Project tab until a node is chosen, with "More settings" as it was last left.
    pub(crate) fn load() -> Self {
        let table = crate::read_settings(&crate::settings_path());
        let more_open = table
            .get(MORE_KEY)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Inspector {
            tab: Tab::Project,
            seen: (None, None),
            more_open,
        }
    }

    /// Turn to the Node tab when a node or group is newly selected (on the canvas, from the
    /// palette or from the Project tab's node list).
    pub(crate) fn follow_selection(
        &mut self,
        node: Option<tir_core::NodeId>,
        group: Option<tir_core::GroupId>,
    ) {
        let now = (node, group);
        if now != self.seen && (node.is_some() || group.is_some()) {
            self.tab = Tab::Node;
        }
        self.seen = now;
    }

    pub(crate) fn more_is_open(&self, type_id: &str) -> bool {
        self.more_open.contains(type_id)
    }

    /// Open or close "More settings" for every node of `type_id`, and remember it.
    pub(crate) fn set_more(&mut self, type_id: &str, open: bool) {
        if open {
            self.more_open.insert(type_id.to_string());
        } else {
            self.more_open.remove(type_id);
        }
        let list: Vec<String> = self.more_open.iter().map(|t| format!("{t:?}")).collect();
        crate::save_setting(MORE_KEY, &format!("[{}]", list.join(", ")));
    }
}

/// Clicking a node on the canvas shows its settings even when it was already selected
/// (choosing another node turns to the Node tab through [`Inspector::follow_selection`]).
/// Call with the canvas's `ui` after the canvas is drawn.
pub(crate) fn follow_canvas_click(app: &mut TirApp, ui: &Ui) {
    let Some(sel) = app.core.selected else {
        return;
    };
    let Some(sid) = app.canvas.sids.get(&crate::groups_ui::Item::Node(sel)) else {
        return;
    };
    let ctx = ui.ctx();
    let Some(clicked) = ctx.viewport(|v| v.interact_widgets.clicked) else {
        return;
    };
    // The id egui-snarl gives a node's frame on the canvas (`id_salt("tir-canvas")`).
    let frame = ui
        .id()
        .with(egui::Id::new("tir-canvas"))
        .with(("snarl-node", *sid))
        .with("frame");
    let (Some(f), Some(c)) = (ctx.read_response(frame), ctx.read_response(clicked)) else {
        return;
    };
    if f.layer_id == c.layer_id
        && f.rect.contains(c.rect.center())
        && app.inspector.tab != Tab::Node
    {
        app.inspector.tab = Tab::Node;
        ctx.request_repaint();
    }
}

pub fn right_panel(app: &mut TirApp, ui: &mut Ui) {
    app.inspector
        .follow_selection(app.core.selected, app.canvas.selected_group);
    egui::Panel::right("inspector")
        .resizable(true)
        .default_size(380.0)
        .show(ui, |ui| {
            // Replay drives the whole graph while it runs, so it stays above both tabs.
            if app.core.replay.is_some() {
                replay_bar(app, ui);
                ui.separator();
            }
            let project = match app.core.mode {
                Mode::Learning => "Simple view sliders",
                Mode::Standard | Mode::Advanced => "Project sliders",
            };
            ui.horizontal(|ui| {
                for (tab, label, help) in [
                    (Tab::Node, "Node", "The selected node's settings"),
                    (Tab::Project, "Project", project),
                ] {
                    let on = app.inspector.tab == tab;
                    let r = ui
                        .add(egui::Button::selectable(on, label).min_size(egui::vec2(72.0, 24.0)))
                        .on_hover_text(help);
                    r.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, label)
                    });
                    if r.clicked() {
                        app.inspector.tab = tab;
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                // A lesson's "Show me the node" (`highlight`) stays when nothing is hovered.
                app.core.hovered = match app.inspector.tab {
                    Tab::Node => {
                        params_panel(app, ui);
                        crate::masks_ui::mask_settings(app, ui);
                        None
                    }
                    Tab::Project => project_tab(app, ui, project),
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
fn project_tab(app: &mut TirApp, ui: &mut Ui, title: &str) -> Option<tir_core::NodeId> {
    ui.heading(title);
    let mut hovered = crate::sliders::promoted_sliders(app, ui);
    if app.core.mode == Mode::Learning {
        return hovered;
    }
    ui.separator();
    ui.label(egui::RichText::new("Nodes").strong());
    ui.label(
        egui::RichText::new("Choose a node to see its settings in the Node tab.")
            .weak()
            .small(),
    );
    let nodes: Vec<(tir_core::NodeId, String, String)> = app
        .core
        .graph()
        .nodes
        .values()
        .filter_map(|n| {
            let s = app.core.registry.schema(&n.type_id)?;
            (!s.params.is_empty()).then(|| (n.id, s.label.clone(), s.help.clone()))
        })
        .collect();
    for (id, label, help) in nodes {
        let r = ui
            .add(egui::Button::selectable(
                app.core.selected == Some(id),
                format!("{label}  ·  node {}", id.0),
            ))
            .on_hover_text(help);
        if r.hovered() {
            hovered = Some(id);
        }
        if r.clicked() {
            app.core.selected = Some(id);
            app.inspector.tab = Tab::Node;
        }
    }
    hovered
}

pub fn simple_panel(app: &mut TirApp, ui: &mut Ui) {
    egui::Panel::right("simple")
        .resizable(true)
        .default_size(360.0)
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
                app.reveal_started = Some(ui.input(|i| i.time));
            }
            ui.label("Reveals the node graph behind these sliders.");
            ui.add_space(8.0);
            let is_scene = app.core.project.meta.grade == "scene";
            if can_replay(app) {
                if ui.button("Replay how it was built").clicked() {
                    start_replay(app);
                }
                ui.add_space(8.0);
            }
            ui.separator();
            let open_recipe = tir_learn::all_recipes()
                .into_iter()
                .find(|r| {
                    r.grade == app.core.project.meta.grade && r.name == app.core.project.meta.name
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

/// A labelled drop-down; `id` keeps combos with the same label apart.
pub(crate) fn enum_combo(
    ui: &mut Ui,
    id: egui::Id,
    label: &str,
    options: &[String],
    s: &mut String,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(id)
            .selected_text(s.clone())
            .show_ui(ui, |ui| {
                for o in options {
                    if ui.selectable_value(s, o.clone(), o).changed() {
                        changed = true;
                    }
                }
            });
    });
    changed
}

/// Schema-driven parameter panel for the selected node (FR-G3): its name and help, its key
/// settings, then the rest behind "More settings" (open or closed per node type).
fn params_panel(app: &mut TirApp, ui: &mut Ui) {
    let hint = "Select a node on the canvas to change its settings here.";
    let Some(id) = app.core.selected else {
        if app.canvas.selected_group.is_none() {
            ui.label(hint);
        }
        return;
    };
    let Some(node) = app.core.graph().nodes.get(&id).cloned() else {
        ui.label(hint);
        return;
    };
    let Some(schema) = app.core.registry.schema(&node.type_id).cloned() else {
        return;
    };
    ui.horizontal(|ui| {
        ui.heading(&schema.label);
        if schema.fidelity == tir_core::schema::Fidelity::Approximate {
            ui.label(
                egui::RichText::new("≈ preview")
                    .small()
                    .color(egui::Color32::from_rgb(230, 159, 0)),
            )
            .on_hover_text("This node's preview differs in detail from a full-resolution build.");
        }
    });
    ui.label(egui::RichText::new(&schema.help).italics());
    ui.label(
        egui::RichText::new(format!("{} · node {}", schema.family, id.0))
            .weak()
            .small(),
    );
    let read_only = app.core.replay.is_some();
    let mut bypass = node.bypass;
    ui.horizontal(|ui| {
        ui.add_sized([LABEL_WIDTH, 20.0], egui::Label::new("Bypass").truncate())
            .on_hover_text("Pass the input straight through, as if this node were not there");
        if crate::param_row::switch(ui, !read_only, &mut bypass, "Bypass").changed() {
            app.core.apply(tir_core::Action::SetBypass {
                node: id,
                old: node.bypass,
                new: bypass,
            });
        }
    });
    let locked = app.core.graph().is_locked(id);
    if locked {
        ui.label(egui::RichText::new(crate::locked_message(app.core.mode)).weak());
    }
    if node.frozen {
        ui.label(egui::RichText::new(crate::FROZEN).weak());
    }
    if node.type_id == tir_nodes::paint::PAINT_MASK {
        ui.label(
            egui::RichText::new(if crate::paint_ui::brush_allowed(app.core.mode) {
                "Paint, erase and smooth it on the terrain in the viewport."
            } else {
                crate::paint_ui::PAINT_IN_ADVANCED
            })
            .weak(),
        );
    }
    if node.type_id == tir_nodes::path::PATH {
        ui.label(
            egui::RichText::new(if crate::paint_ui::brush_allowed(app.core.mode) {
                "Click points on the terrain in the viewport to draw its paths."
            } else {
                crate::path_ui::PATHS_IN_ADVANCED
            })
            .weak(),
        );
    }
    let read_only = read_only || locked || node.frozen;
    let (key, rest): (Vec<&ParamSchema>, Vec<&ParamSchema>) =
        schema.params.iter().partition(|p| p.key);
    // A node with no key settings marked shows them all.
    let (key, rest) = if key.is_empty() {
        (rest, key)
    } else {
        (key, rest)
    };
    for ps in key {
        param_row(app, ui, &node, &schema, ps, read_only);
    }
    if rest.is_empty() {
        return;
    }
    let kept = app.inspector.more_is_open(&schema.type_id);
    // A lesson step that asks for one of these settings shows them while it is on screen,
    // without changing what is kept for this kind of node.
    let lesson = crate::learn::step_target(app.core.mode, &app.learn)
        .is_some_and(|(n, p)| n == id && rest.iter().any(|ps| ps.name == p));
    let open = kept || lesson;
    let text = format!(
        "{} More settings ({})",
        if open { '⏷' } else { '⏵' },
        rest.len()
    );
    let r = ui
        .add(egui::Button::selectable(open, text).min_size(egui::vec2(0.0, 24.0)))
        .on_hover_text(if lesson && !kept {
            "Open for the lesson step, which uses one of these settings"
        } else if open {
            "Hide the other settings (stays closed for this kind of node)"
        } else {
            "Show the rest of this node's settings (stays open for this kind of node)"
        });
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, "More settings")
    });
    if r.clicked() {
        app.inspector.set_more(&schema.type_id, !kept);
    }
    if open {
        for ps in rest {
            param_row(app, ui, &node, &schema, ps, read_only);
        }
    }
}

/// Width of a setting's name at the start of its row.
const LABEL_WIDTH: f32 = 100.0;

/// One setting of `node` on one line: its name, its control with value and unit
/// ([`crate::param_row::param_control`]) and a small ℹ for its help. Pointing at the row, or
/// moving keyboard focus into it, shows reset to default and, outside Learning, the slider
/// button. Shared by the node panel and the group mask settings.
pub(crate) fn param_row(
    app: &mut TirApp,
    ui: &mut Ui,
    node: &Node,
    schema: &NodeSchema,
    ps: &ParamSchema,
    read_only: bool,
) {
    let id = node.id;
    let row_id = egui::Id::new(("param-row", id, &ps.name));
    // Through the schema: a whole number saved for a float parameter still gets a slider.
    let mut v = ps.clamp(
        node.params
            .get(&ps.name)
            .cloned()
            .unwrap_or_else(|| ps.default_value()),
    );
    let promoted_at = app
        .core
        .project
        .promoted
        .iter()
        .position(|p| p.node == id && p.param == ps.name);
    let editor_id = egui::Id::new(("slider-editor", "param", id, ps.name.clone()));
    let row_h = ui.spacing().interact_size.y.max(24.0);
    let predicted =
        egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), row_h));
    let focused_before = ui.data(|d| d.get_temp::<bool>(row_id)).unwrap_or(false);
    let tools = ui.rect_contains_pointer(predicted)
        || focused_before
        || egui::Popup::is_id_open(ui.ctx(), editor_id);
    let help_id = row_id.with("help");
    let mut help_open = ui.data(|d| d.get_temp::<bool>(help_id)).unwrap_or(false);
    let resettable = !matches!(ps.kind, ParamKind::Strokes | ParamKind::Paths);
    // Learning keeps a lesson's sliders as they are: no promoting or removing.
    let promotable = app.core.mode != Mode::Learning && resettable;
    let mut changed = false;
    let mut ended = false;
    let control_id = egui::Id::new(("param", id, &ps.name));
    let row = ui.horizontal(|ui| {
        ui.set_min_height(row_h);
        ui.add_sized(
            [LABEL_WIDTH, row_h],
            egui::Label::new(&ps.label)
                .truncate()
                .sense(egui::Sense::hover()),
        )
        .on_hover_text(&ps.help);
        let tool_w = 24.0 + ui.spacing().item_spacing.x;
        let width = ui.available_width() - tool_w * 3.0;
        changed = crate::param_row::param_control(ui, control_id, ps, &mut v, !read_only, width);
        // The tools sit at the right edge, whatever width the control took.
        ui.add_space((ui.max_rect().right() - ui.cursor().min.x - tool_w * 3.0).max(0.0));
        let info =
            small_button(ui, true, "ℹ", &format!("Help for {}", ps.label)).on_hover_text(&ps.help);
        if info.clicked() {
            help_open = !help_open;
        }
        // Reset and the slider button are drawn only for the row under the pointer or with
        // keyboard focus, but are always there, so Tab and a screen reader reach them.
        let faded = |ui: &mut Ui| {
            if !tools {
                ui.set_opacity(0.0);
            }
        };
        if resettable {
            let reset = ui
                .scope(|ui| {
                    faded(ui);
                    small_button(
                        ui,
                        !read_only,
                        "↺",
                        &format!("Reset {} to default", ps.label),
                    )
                    .on_hover_text("Reset to default")
                })
                .inner;
            if reset.clicked() {
                v = ps.default_value();
                changed = true;
                ended = true;
            }
        }
        if promotable {
            ui.scope(|ui| {
                faded(ui);
                promote_button(app, ui, id, schema, ps, promoted_at, read_only)
            });
        }
    });
    // Keyboard focus on any widget in the row keeps its tools showing, so Tab reaches them.
    let row_rect = row.response.rect;
    let focused = ui
        .ctx()
        .memory(|m| m.focused())
        .and_then(|f| ui.ctx().read_response(f))
        .is_some_and(|r| row_rect.contains(r.rect.center()));
    ui.data_mut(|d| {
        d.insert_temp(row_id, focused);
        d.insert_temp(help_id, help_open);
    });
    if help_open {
        ui.label(egui::RichText::new(&ps.help).weak().small());
    }
    ended |= crate::param_row::edit_ended(ui, control_id);
    if changed && !read_only {
        commit_param(&mut app.core, id, ps, v);
    }
    // A typed value, a released drag or a click is finished: the next edit is its own step.
    if ended {
        app.core.project.history.seal();
    }
}

/// The slider button of a row: ⬆ makes a slider for the setting, ★ edits or removes it (with
/// the slider editor in Advanced).
fn promote_button(
    app: &mut TirApp,
    ui: &mut Ui,
    id: tir_core::NodeId,
    schema: &NodeSchema,
    ps: &ParamSchema,
    promoted_at: Option<usize>,
    read_only: bool,
) -> egui::Response {
    let advanced = app.core.mode.advanced();
    let (symbol, help, name) = match (promoted_at.is_some(), advanced) {
        (true, true) => ("★", "Edit or remove this setting's slider", "Edit slider"),
        (true, false) => ("★", "Remove from the sliders", "Remove slider"),
        (false, true) => ("⬆", "Make a slider for this setting", "Make a slider for"),
        (false, false) => ("⬆", "Promote to the sliders", "Promote to the sliders:"),
    };
    let promote =
        small_button(ui, !read_only, symbol, &format!("{name} {}", ps.label)).on_hover_text(help);
    let list = app.core.project.promoted.clone();
    if advanced {
        let sections =
            crate::sliders::sections_of(&list, &app.core.project.graph, &app.core.registry);
        let (init, existing) = match promoted_at {
            Some(i) => (list[i].clone(), Some((&list[..], &sections[..], i))),
            None => (crate::sliders::new_slider(id, schema, ps), None),
        };
        crate::sliders::slider_editor(app, &promote, "param", ps.kind.clone(), init, existing);
    } else if promote.clicked() {
        let mut list = list;
        match promoted_at {
            Some(i) => {
                list.remove(i);
            }
            None => list.push(crate::sliders::new_slider(id, schema, ps)),
        }
        app.core.set_promoted(list);
    }
    promote
}

/// A value the node panel changed becomes an undo step. Clearing painted strokes or drawn
/// paths is its own step, never merged into a toolbar edit before it; every other change
/// merges with the drag it is part of.
pub(crate) fn commit_param(
    core: &mut crate::Core,
    id: tir_core::NodeId,
    ps: &ParamSchema,
    v: ParamValue,
) {
    if matches!(ps.kind, ParamKind::Strokes | ParamKind::Paths) {
        core.set_param_alone(id, &ps.name, v);
    } else {
        core.set_param(id, &ps.name, v);
    }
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
        if ui.button(if r.playing { "⏸" } else { "▶" }).clicked() {
            r.playing = !r.playing;
        }
        if ui.button("⏮").clicked() {
            r.pos = 0;
        }
        if ui.button("◀").clicked() {
            r.pos = crate::replay_step(log, graph, registry, r.pos, false);
        }
        if ui.button("▶|").clicked() {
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
        app.core.replay = None;
        app.core.structure_rev += 1;
        app.core.cook_rev += 1;
    }
}

#[derive(Default)]
pub struct BuildDialog {
    pub open: bool,
    pub res: u32,
    pub format: String,
    pub out: Option<std::path::PathBuf>,
    pub running: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pub last: String,
}

/// How much memory a build at `res`² needs, and a plain warning with a smaller size when this
/// computer does not have it (the build itself refuses with the same words).
pub fn memory_note(
    ui: &mut Ui,
    graph: &tir_core::Graph,
    engine: &tir_core::Engine,
    res: u32,
    layers: bool,
) {
    let Ok(need) = tir_cli::estimate_build_bytes(graph, engine, res, layers) else {
        return;
    };
    match tir_cli::check_build_memory(graph, engine, res, layers) {
        Ok(()) => {
            ui.label(format!(
                "Needs about {} GB of memory.",
                tir_cli::memory::gb(need)
            ));
        }
        Err(msg) => {
            ui.colored_label(egui::Color32::from_rgb(220, 90, 70), msg);
        }
    }
}

pub fn build_window(app: &mut TirApp, ctx: &egui::Context) {
    if app.build.res == 0 {
        app.build.res = app.core.project.meta.build_res;
        app.build.format = "png16".into();
    }
    let mut open = app.build.open;
    egui::Window::new("Build / Export").open(&mut open).collapsible(false).show(ctx, |ui| {
        ui.label("Builds the output node at full resolution and writes a height image, a JSON sidecar with the Unreal scale, an import cheat-sheet and the zero-install Unreal Python script.");
        ui.horizontal(|ui| {
            ui.label("Landscape size");
            egui::ComboBox::from_id_salt("build-res").selected_text(format!("{}²", app.build.res)).show_ui(ui, |ui| {
                for s in tir_ue::common_sizes() {
                    ui.selectable_value(&mut app.build.res, s, format!("{s}² (Unreal-valid)"));
                }
                for s in [256u32, 512, 1024, 2048] {
                    ui.selectable_value(&mut app.build.res, s, format!("{s}²"));
                }
            });
            if tir_ue::is_valid_size(app.build.res) {
                ui.label("✔ Unreal-valid size");
            } else {
                ui.label(format!("not an Unreal size; the sidecar suggests {}", tir_ue::nearest_valid_size(app.build.res).vertices));
            }
        });
        ui.horizontal(|ui| {
            ui.label("Format");
            for f in ["png16", "r16", "exr"] {
                ui.radio_value(&mut app.build.format, f.to_string(), f);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Folder");
            ui.label(app.build.out.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "(choose)".into()));
            if ui.button("Choose…").clicked() {
                app.build.out = rfd::FileDialog::new().pick_folder();
            }
        });
        crate::unreal::size_control(ui, &mut app.core, "build");
        memory_note(ui, &app.core.project.graph, &app.engine, app.build.res, true);
        let busy = app.build.running.is_some();
        if ui.add_enabled(!busy && app.build.out.is_some(), egui::Button::new("Build")).clicked() {
            let project = crate::unreal::build_copy(&app.core.project, app.presets.staging_dir(app.core.load_count));
            let engine = app.engine.clone();
            let opts = tir_cli::BuildOptions { res: app.build.res, out: app.build.out.clone().unwrap(), format: app.build.format.clone(), overrides: vec![], cpu: false, name: None, layers: true, memory_check: true };
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let r = tir_cli::build(&project, &engine, &opts, &tir_core::CancelToken::new()).map(|rep| format!("Built {} in {:.1} s on {}. Notes: {}{}", rep.height_path.display(), rep.seconds, rep.backend, rep.cheat_sheet_path.display(), rep.warnings.iter().map(|w| format!("\n⚠ {w}")).collect::<String>())).map_err(|e| e.to_string());
                let _ = tx.send(r);
            });
            app.build.running = Some(rx);
        }
        if busy {
            ui.spinner();
            ui.label("building…");
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        if let Some(rx) = &app.build.running
            && let Ok(r) = rx.try_recv()
        {
            app.build.last = match r {
                Ok(s) => s,
                Err(e) => format!("Build failed: {e}"),
            };
            app.build.running = None;
        }
        if !app.build.last.is_empty() {
            ui.label(&app.build.last);
        }
    });
    app.build.open = open;
}

/// Headless wiring tests of the right panel; the canvas tests share this harness.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What a screen reader gets for one widget: its name, role, place and, for a toggle,
    /// whether it is on.
    pub(crate) struct Seen {
        pub(crate) name: String,
        pub(crate) role: String,
        pub(crate) rect: egui::Rect,
        pub(crate) on: Option<bool>,
    }

    /// What a test draws each frame.
    pub(crate) type Draw = fn(&mut TirApp, &mut Ui);

    /// The app in Standard mode with an empty project, one wiring test at a time (they share
    /// this test run's settings file).
    pub(crate) fn app() -> Option<(std::sync::MutexGuard<'static, ()>, TirApp)> {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the panel wiring test");
            return None;
        };
        app.core.load_project(tir_project::Project::new("Untitled"));
        app.core.set_mode(Mode::Standard);
        app.core.selected = None;
        Some((guard, app))
    }

    /// Run the right panel for a frame with `events`; returns every named widget.
    fn frame(app: &mut TirApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<Seen> {
        frame_with(right_panel, app, ctx, events)
    }

    /// Run `draw` for a frame with `events`; returns every named widget.
    pub(crate) fn frame_with(
        draw: Draw,
        app: &mut TirApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<Seen> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 2400.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| draw(app, ui));
        out.textures_delta.clear();
        out.platform_output
            .accesskit_update
            .map(|u| {
                u.nodes
                    .iter()
                    .filter_map(|(_, n)| {
                        let b = n.bounds()?;
                        Some(Seen {
                            name: n.label().or(n.value())?.to_string(),
                            role: format!("{:?}", n.role()),
                            rect: egui::Rect::from_min_max(
                                egui::pos2(b.x0 as f32, b.y0 as f32),
                                egui::pos2(b.x1 as f32, b.y1 as f32),
                            ),
                            on: n.toggled().map(|t| t == egui::accesskit::Toggled::True),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn has(seen: &[Seen], name: &str) -> bool {
        seen.iter().any(|s| s.name == name)
    }

    fn click(app: &mut TirApp, ctx: &egui::Context, rect: egui::Rect) {
        click_with(right_panel, app, ctx, rect);
    }

    /// Click the centre of `rect` over three frames, as a pointer does.
    pub(crate) fn click_with(draw: Draw, app: &mut TirApp, ctx: &egui::Context, rect: egui::Rect) {
        let at = rect.center();
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![press(true)],
            vec![press(false)],
        ] {
            frame_with(draw, app, ctx, events);
        }
    }

    pub(crate) fn find(seen: &[Seen], name: &str, role: &str) -> egui::Rect {
        seen.iter()
            .find(|s| s.name == name && s.role == role)
            .map(|s| s.rect)
            .unwrap_or_else(|| {
                let all: Vec<String> = seen
                    .iter()
                    .map(|s| format!("{} ({})", s.name, s.role))
                    .collect();
                panic!("no {role} named {name} in {all:?}")
            })
    }

    /// The labels of the first key setting and the first other setting of `type_id`.
    fn labels(app: &TirApp, type_id: &str) -> (String, String) {
        let s = app.core.registry.schema(type_id).unwrap();
        let key = s.params.iter().find(|p| p.key).unwrap().label.clone();
        let rest = s.params.iter().find(|p| !p.key).unwrap().label.clone();
        (key, rest)
    }

    #[test]
    fn selecting_a_node_turns_to_the_node_tab_with_its_key_settings() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.inspector.set_more("erosion", false);
        let id = app.core.add_node("erosion", [0.0, 0.0]).unwrap();
        app.core.selected = None;
        let seen = frame(&mut app, &ctx, vec![]);
        assert_eq!(app.inspector.tab, Tab::Project, "nothing chosen yet");
        assert!(has(&seen, "Project sliders"));
        // As the canvas does when a node is clicked.
        app.core.selected = Some(id);
        frame(&mut app, &ctx, vec![]);
        let seen = frame(&mut app, &ctx, vec![]);
        assert_eq!(app.inspector.tab, Tab::Node);
        let (key, rest) = labels(&app, "erosion");
        assert!(has(&seen, &key), "{key} shows first");
        assert!(has(&seen, "More settings"));
        assert!(!has(&seen, &rest), "{rest} waits behind More settings");
        // Back to the Project tab: it stays there while the same node is selected.
        click(&mut app, &ctx, find(&seen, "Project", "Button"));
        let seen = frame(&mut app, &ctx, vec![]);
        assert_eq!(app.inspector.tab, Tab::Project);
        // The Project tab's node list chooses a node too.
        app.core.selected = None;
        frame(&mut app, &ctx, vec![]);
        let item = find(&seen, &format!("Erosion  ·  node {}", id.0), "Button");
        click(&mut app, &ctx, item);
        assert_eq!(app.core.selected, Some(id));
        assert_eq!(app.inspector.tab, Tab::Node);
    }

    #[test]
    fn more_settings_is_remembered_for_the_node_type() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.inspector.set_more("erosion", false);
        let a = app.core.add_node("erosion", [0.0, 0.0]).unwrap();
        let b = app.core.add_node("erosion", [300.0, 0.0]).unwrap();
        let (_, rest) = labels(&app, "erosion");
        app.core.selected = Some(a);
        frame(&mut app, &ctx, vec![]);
        let seen = frame(&mut app, &ctx, vec![]);
        assert!(!has(&seen, &rest));
        click(&mut app, &ctx, find(&seen, "More settings", "Button"));
        assert!(app.inspector.more_is_open("erosion"));
        let seen = frame(&mut app, &ctx, vec![]);
        assert!(has(&seen, &rest), "open on the node it was opened on");
        app.core.selected = Some(b);
        frame(&mut app, &ctx, vec![]);
        let seen = frame(&mut app, &ctx, vec![]);
        assert!(has(&seen, &rest), "and on another node of its type");
        assert!(
            Inspector::load().more_is_open("erosion"),
            "kept in the settings file"
        );
        click(&mut app, &ctx, find(&seen, "More settings", "Button"));
        assert!(!Inspector::load().more_is_open("erosion"));
    }

    /// Click the value of `name`, select its text and type `text`, then Enter.
    fn type_value(app: &mut TirApp, ctx: &egui::Context, name: &str, text: &str) {
        let seen = frame(app, ctx, vec![]);
        click(app, ctx, find(&seen, name, "SpinButton"));
        type_text(right_panel, app, ctx, text);
    }

    /// Select all of the focused text and type `text`, then Enter.
    pub(crate) fn type_text(draw: Draw, app: &mut TirApp, ctx: &egui::Context, text: &str) {
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        frame_with(
            draw,
            app,
            ctx,
            vec![
                key(egui::Key::A, egui::Modifiers::COMMAND),
                egui::Event::Text(text.into()),
                key(egui::Key::Enter, egui::Modifiers::NONE),
            ],
        );
        frame_with(draw, app, ctx, vec![]);
    }

    #[test]
    fn a_typed_value_with_a_unit_commits_and_undoes() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let height = |app: &TirApp| app.core.graph().nodes[&id].params["height"].as_f32();
        let before = height(&app);
        frame(&mut app, &ctx, vec![]);
        type_value(&mut app, &ctx, "Height", "1.2 km");
        assert_eq!(height(&app), 1200.0, "1.2 km typed is 1200 m");
        // Past the top of its range, it stops at the top.
        type_value(&mut app, &ctx, "Height", "99 km");
        assert_eq!(height(&app), 9000.0);
        app.core.undo();
        assert_eq!(height(&app), 1200.0);
        app.core.undo();
        assert_eq!(height(&app), before, "a typed value is undone like a drag");
    }

    #[test]
    fn each_typed_value_is_its_own_undo_step() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let height = |app: &TirApp| app.core.graph().nodes[&id].params["height"].as_f32();
        frame(&mut app, &ctx, vec![]);
        type_value(&mut app, &ctx, "Height", "1.2 km");
        type_value(&mut app, &ctx, "Height", "3 km");
        assert_eq!(height(&app), 3000.0);
        app.core.undo();
        assert_eq!(
            height(&app),
            1200.0,
            "undo takes back only the last typed value"
        );
    }

    /// Press the slider of the setting called `name` `from` points right of its middle, drag
    /// it `dx` points further and let go.
    fn drag_slider(app: &mut TirApp, ctx: &egui::Context, name: &str, from: f32, dx: f32) {
        let seen = frame(app, ctx, vec![]);
        let at = find(&seen, name, "Slider").center() + egui::vec2(from, 0.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let to = at + egui::vec2(dx, 0.0);
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![button(at, true)],
            vec![egui::Event::PointerMoved(at + egui::vec2(dx / 2.0, 0.0))],
            vec![egui::Event::PointerMoved(to)],
            vec![button(to, false)],
            vec![],
        ] {
            frame(app, ctx, events);
        }
    }

    #[test]
    fn one_drag_is_one_undo_step_and_the_next_drag_another() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let height = |app: &TirApp| app.core.graph().nodes[&id].params["height"].as_f32();
        let before = height(&app);
        frame(&mut app, &ctx, vec![]);
        drag_slider(&mut app, &ctx, "Height", -20.0, 10.0);
        let first = height(&app);
        assert!(first > before, "{first} after {before}");
        drag_slider(&mut app, &ctx, "Height", -10.0, 10.0);
        assert!(height(&app) > first, "{} after {first}", height(&app));
        app.core.undo();
        assert_eq!(height(&app), first, "the second drag is undone alone");
        app.core.undo();
        assert_eq!(height(&app), before);
    }

    /// The name of the first setting of `type_id` that waits behind More settings.
    fn other_setting(app: &TirApp, type_id: &str) -> String {
        let s = app.core.registry.schema(type_id).unwrap();
        s.params.iter().find(|p| !p.key).unwrap().name.clone()
    }

    #[test]
    fn a_lesson_step_on_a_setting_behind_more_settings_opens_it_while_it_lasts() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.inspector.set_more("erosion", false);
        app.core.set_mode(Mode::Learning);
        let id = app.core.add_node("erosion", [0.0, 0.0]).unwrap();
        let param = other_setting(&app, "erosion");
        let (_, rest) = labels(&app, "erosion");
        let lesson = tir_learn::Lesson::from_toml(&format!(
            "title = \"t\"\n[[steps]]\nkind = \"modify\"\nprompt = \"Change {rest}\"\n\
             [steps.check]\nnode = {}\nparam = \"{param}\"\nmin = -1e9\n",
            id.0
        ))
        .unwrap();
        app.learn.lessons = vec![("01.toml".into(), lesson)];
        frame(&mut app, &ctx, vec![]);
        let seen = frame(&mut app, &ctx, vec![]);
        assert_eq!(app.inspector.tab, Tab::Node);
        assert!(has(&seen, &rest), "{rest} is shown for the lesson step");
        assert!(
            !Inspector::load().more_is_open("erosion"),
            "and not kept for the kind of node"
        );
        app.learn.dismissed = true;
        let seen = frame(&mut app, &ctx, vec![]);
        assert!(
            !has(&seen, &rest),
            "closed again once the lesson is put away"
        );
    }

    #[test]
    fn reset_and_slider_buttons_are_reachable_without_pointing_at_the_row() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        frame(&mut app, &ctx, vec![]);
        let promote = "Promote to the sliders: Height";
        // One frame with a Tab (Shift+Tab when `back`); the name of the widget with focus.
        let tab = |app: &mut TirApp, back: bool| -> Option<String> {
            let modifiers = if back {
                egui::Modifiers::SHIFT
            } else {
                egui::Modifiers::NONE
            };
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 2400.0),
                )),
                events: vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::Key {
                        key: egui::Key::Tab,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    },
                ],
                ..Default::default()
            };
            ctx.run_ui(input, |ui| right_panel(app, ui))
                .textures_delta
                .clear();
            // Focus moves at the end of the frame with the key; the next frame shows it.
            let input = egui::RawInput {
                events: vec![egui::Event::ModifiersChanged(Default::default())],
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| right_panel(app, ui));
            out.textures_delta.clear();
            let u = out.platform_output.accesskit_update?;
            let n = u.nodes.iter().find(|(id, _)| *id == u.focus)?;
            Some(n.1.label().or(n.1.value())?.to_string())
        };
        let mut reached = false;
        for _ in 0..60 {
            if tab(&mut app, false).as_deref() == Some(promote) {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab reaches {promote}");
        // On into the next row, then back: Shift+Tab finds it again.
        assert_ne!(tab(&mut app, false).as_deref(), Some(promote));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(tab(&mut app, true).as_deref(), Some(promote));
    }

    #[test]
    fn clicking_the_selected_node_on_the_canvas_turns_to_the_node_tab() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        app.core.selected = Some(id);
        // The app's own frame: the right panel, then the canvas.
        let canvas_ui = std::cell::Cell::new(egui::Id::NULL);
        let run = |app: &mut TirApp, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 1000.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                app.sync_snarl();
                right_panel(app, ui);
                egui::CentralPanel::default().show(ui, |ui| {
                    canvas_ui.set(ui.id());
                    crate::canvas::show(app, ui);
                    follow_canvas_click(app, ui);
                });
            });
            out.textures_delta.clear();
            out.platform_output.accesskit_update
        };
        run(&mut app, vec![]);
        run(&mut app, vec![]);
        app.inspector.tab = Tab::Project;
        let update = run(&mut app, vec![]).unwrap();
        // The node's title on the canvas, moved from the canvas's own layer to the screen.
        let title = update
            .nodes
            .iter()
            .find_map(|(_, n)| {
                let b = n.bounds()?;
                // Its spoken name is the title and then its states ("Mountain, the output").
                (n.role() == egui::accesskit::Role::Label
                    && n.label()
                        .or(n.value())
                        .is_some_and(|v| v.starts_with("Mountain")))
                .then(|| egui::pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0))
            })
            .expect("the node's title on the canvas");
        let sid = app.canvas.sids[&crate::groups_ui::Item::Node(id)];
        let frame_id = canvas_ui
            .get()
            .with(egui::Id::new("tir-canvas"))
            .with(("snarl-node", sid))
            .with("frame");
        let layer = ctx.read_response(frame_id).expect("node frame").layer_id;
        let at = ctx
            .layer_transform_to_global(layer)
            .map_or(title, |t| t * title);
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        run(&mut app, vec![egui::Event::PointerMoved(at)]);
        run(&mut app, vec![press(true)]);
        run(&mut app, vec![press(false)]);
        run(&mut app, vec![]);
        assert_eq!(app.core.selected, Some(id));
        assert_eq!(app.inspector.tab, Tab::Node);
    }

    #[test]
    fn up_to_four_choices_are_side_by_side_buttons_and_more_a_drop_down() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.core.add_node("path", [0.0, 0.0]).unwrap();
        frame(&mut app, &ctx, vec![]);
        let seen = frame(&mut app, &ctx, vec![]);
        for o in ["Ridge", "Valley", "Plateau", "Channel"] {
            find(&seen, o, "Button");
        }
        let id = app.core.add_node("gradient_map", [0.0, 300.0]).unwrap();
        app.core.selected = Some(id);
        frame(&mut app, &ctx, vec![]);
        let seen = frame(&mut app, &ctx, vec![]);
        let schema = app.core.registry.schema("gradient_map").unwrap();
        let palette = schema.param_schema("palette").unwrap();
        let ParamKind::Enum { options, .. } = &palette.kind else {
            panic!("palette is a choice");
        };
        assert!(options.len() > crate::param_row::SEGMENTED_MAX);
        find(&seen, &palette.label, "ComboBox");
        assert!(
            !has(&seen, &options[1]),
            "the other choices wait in the list"
        );
    }
}
