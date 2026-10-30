//! Menus, status bar, parameter panel, Simple view, Replay bar and the Build dialog.

use crate::{Mode, ReplayState, TirApp};
use egui::Ui;
use tir_core::{ParamKind, ParamValue, Unit};
use tir_project::Promoted;

pub fn menu_bar(app: &mut TirApp, ui: &mut Ui) {
    egui::Panel::top("menu").show(ui, |ui| {
        egui::containers::menu::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New project").clicked() {
                    app.new_project();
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
                            app.open_recipe_ui(r.slug);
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
                            app.open_scene_ui(sc.slug);
                            ui.close();
                        }
                    }
                });
                if ui.button("Open…").clicked() {
                    app.open();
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
                                app.open_path(&d);
                                ui.close();
                            }
                        }
                    });
                });
                ui.separator();
                if ui.button("Save   ⌘S").clicked() {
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
                    .map(|l| format!("Undo {l}   ⌘Z"))
                    .unwrap_or("Undo   ⌘Z".into());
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
                        egui::Button::new("Redo   ⇧⌘Z"),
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
            });
            ui.menu_button("View", |ui| {
                ui.label("Mode");
                for m in [Mode::Learning, Mode::Standard] {
                    let help = match m {
                        Mode::Learning => "Simple view, lessons, Replay and the beginner node palette.",
                        Mode::Standard => "Straight to the node graph with the full node library; the teaching layer is hidden.",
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
                for r in [256u32, 512, 1024, 2048] {
                    if ui.radio(app.preview_res == r, format!("{r}²")).clicked() {
                        app.preview_res = r;
                        crate::save_setting("preview_res", &r.to_string());
                        app.core.cook_rev += 1;
                        ui.close();
                    }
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
                    .small_button(if app.unreal.auto { "Unreal ●" } else { "Unreal" })
                    .on_hover_text("Send the terrain to a running Unreal editor")
                    .clicked()
                {
                    app.unreal.open = !app.unreal.open;
                }
                if ui
                    .small_button(if app.assistant.open { "Assistant ▾" } else { "Assistant" })
                    .on_hover_text("Ask for changes in plain language")
                    .clicked()
                {
                    app.assistant.open = !app.assistant.open;
                }
                // Segmented control; this row lays out right to left, so Standard is added first.
                for m in [Mode::Standard, Mode::Learning] {
                    let active = app.core.mode == m;
                    let help = match m {
                        Mode::Learning => "Learning mode: Simple view, lessons, Replay and the beginner palette.",
                        Mode::Standard => "Standard mode: straight to the node graph with the full node library.",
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

pub fn status_bar(app: &mut TirApp, ui: &mut Ui) {
    egui::Panel::bottom("status").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(format!("GPU: {}", app.gpu_name));
            ui.separator();
            ui.label(format!(
                "Preview {}²  ·  last cook {:.0} ms, {} nodes",
                app.preview_res, app.last_cook_ms, app.last_nodes_cooked
            ));
            ui.separator();
            if app.cooked_rev != app.core.cook_rev || app.cook_partial {
                ui.spinner();
                ui.label(if app.cook_partial {
                    "refining…"
                } else {
                    "cooking…"
                });
            }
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

pub fn right_panel(app: &mut TirApp, ui: &mut Ui) {
    egui::Panel::right("inspector")
        .resizable(true)
        .default_size(340.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                if app.core.replay.is_some() {
                    replay_bar(app, ui);
                    ui.separator();
                }
                let sliders = match app.core.mode {
                    Mode::Learning => "Simple view sliders",
                    Mode::Standard => "Project sliders",
                };
                if !app.core.project.promoted.is_empty() || app.core.mode == Mode::Learning {
                    ui.collapsing(sliders, |ui| promoted_sliders(app, ui));
                    ui.separator();
                }
                params_panel(app, ui);
                if app.core.mode == Mode::Learning
                    && (app.learn.visible || !app.learn.lessons.is_empty())
                {
                    ui.separator();
                    crate::learn::panel(app, ui);
                }
            });
        });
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
            promoted_sliders(app, ui);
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
                    app.open_recipe_ui(r.slug);
                }
            }
        });
}

/// Promoted sliders (FR-G7 / FR-L2). Hovering a slider highlights its node on the canvas.
fn promoted_sliders(app: &mut TirApp, ui: &mut Ui) {
    let promoted: Vec<Promoted> = app.core.project.promoted.clone();
    if promoted.is_empty() {
        ui.label("No sliders yet. Promote a parameter from the node panel with the ↑ button.");
        return;
    }
    let mut highlight = None;
    for p in promoted {
        let Some(node) = app.core.project.graph.nodes.get(&p.node) else {
            continue;
        };
        let schema = app.core.registry.schema(&node.type_id).cloned();
        let Some(ps) = schema
            .as_ref()
            .and_then(|s| s.param_schema(&p.param).cloned())
        else {
            continue;
        };
        // Through the schema, so a whole number saved for a float parameter (`height = 1700`,
        // as Scene graphs write it) still gets its slider.
        let mut v = ps.clamp(
            node.params
                .get(&p.param)
                .cloned()
                .unwrap_or_else(|| ps.default_value()),
        );
        let changed = match (&ps.kind, &mut v) {
            (ParamKind::Seed { .. }, ParamValue::Int(i)) => {
                ui.horizontal(|ui| {
                    ui.label(&p.label);
                    let c = ui.add(egui::DragValue::new(i)).changed();
                    if ui.button("New seed").clicked() {
                        *i = (*i).wrapping_mul(1103515245).wrapping_add(12345) & 0x7fff_ffff;
                        return true;
                    }
                    c
                })
                .inner
            }
            (ParamKind::Int { .. }, ParamValue::Int(i)) => ui
                .add(egui::Slider::new(i, p.min as i32..=p.max as i32).text(&p.label))
                .changed(),
            (ParamKind::Bool { .. }, ParamValue::Bool(b)) => ui.checkbox(b, &p.label).changed(),
            (ParamKind::Enum { options, .. }, ParamValue::Enum(s)) => {
                enum_combo(ui, &p.label, options, s)
            }
            (_, ParamValue::Float(f)) => {
                let log = matches!(ps.kind, ParamKind::Float { log: true, .. }) && p.min > 0.0;
                ui.add(
                    egui::Slider::new(f, p.min..=p.max)
                        .logarithmic(log)
                        .suffix(p.unit.suffix())
                        .text(&p.label),
                )
                .changed()
            }
            _ => false,
        };
        let r = ui.label(
            egui::RichText::new(if p.help.is_empty() {
                ps.help.clone()
            } else {
                p.help.clone()
            })
            .weak()
            .small(),
        );
        if r.hovered() || ui.rect_contains_pointer(r.rect.expand2(egui::vec2(0.0, 24.0))) {
            highlight = Some(p.node);
        }
        if changed {
            app.core.set_param(p.node, &p.param, v);
        }
    }
    app.core.highlight = highlight;
}

fn enum_combo(ui: &mut Ui, label: &str, options: &[String], s: &mut String) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(label)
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

/// Schema-driven parameter panel for the selected node (FR-G3).
fn params_panel(app: &mut TirApp, ui: &mut Ui) {
    let Some(id) = app.core.selected else {
        ui.label("Select a node to edit its parameters.");
        return;
    };
    let Some(node) = app.core.graph().nodes.get(&id).cloned() else {
        ui.label("Select a node to edit its parameters.");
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
    if ui
        .add_enabled(!read_only, egui::Checkbox::new(&mut bypass, "Bypass"))
        .changed()
    {
        app.core.apply(tir_core::Action::SetBypass {
            node: id,
            old: node.bypass,
            new: bypass,
        });
    }
    for ps in &schema.params {
        // Through the schema: a whole number saved for a float parameter still gets a slider.
        let mut v = ps.clamp(
            node.params
                .get(&ps.name)
                .cloned()
                .unwrap_or_else(|| ps.default_value()),
        );
        let promoted = app
            .core
            .project
            .promoted
            .iter()
            .any(|p| p.node == id && p.param == ps.name);
        let mut changed = false;
        ui.horizontal(|ui| {
            match (&ps.kind, &mut v) {
                (ParamKind::Float { min, max, log, .. }, ParamValue::Float(f)) => {
                    changed = ui
                        .add_enabled(
                            !read_only,
                            egui::Slider::new(f, *min..=*max)
                                .logarithmic(*log && *min > 0.0)
                                .suffix(ps.unit.suffix())
                                .text(&ps.label),
                        )
                        .changed();
                }
                (ParamKind::Int { min, max, .. }, ParamValue::Int(i)) => {
                    changed = ui
                        .add_enabled(
                            !read_only,
                            egui::Slider::new(i, *min..=*max).text(&ps.label),
                        )
                        .changed();
                }
                (ParamKind::Seed { .. }, ParamValue::Int(i)) => {
                    ui.label(&ps.label);
                    changed = ui
                        .add_enabled(!read_only, egui::DragValue::new(i))
                        .changed();
                    if ui
                        .add_enabled(!read_only, egui::Button::new("New"))
                        .clicked()
                    {
                        *i = (*i).wrapping_mul(1103515245).wrapping_add(12345) & 0x7fff_ffff;
                        changed = true;
                    }
                }
                (ParamKind::Bool { .. }, ParamValue::Bool(b)) => {
                    changed = ui
                        .add_enabled(!read_only, egui::Checkbox::new(b, &ps.label))
                        .changed();
                }
                (ParamKind::Enum { options, .. }, ParamValue::Enum(s)) => {
                    changed = enum_combo(ui, &ps.label, options, s);
                }
                (ParamKind::Text { .. }, ParamValue::Text(t)) => {
                    ui.label(&ps.label);
                    changed = ui
                        .add_enabled(!read_only, egui::TextEdit::singleline(t))
                        .changed();
                    if ps.name == "path"
                        && ui.button("…").clicked()
                        && let Some(f) = rfd::FileDialog::new()
                            .add_filter("Images", &["png", "jpg", "jpeg", "tif", "tiff"])
                            .pick_file()
                    {
                        *t = f.display().to_string();
                        changed = true;
                    }
                }
                _ => {}
            }
            if ui
                .add_enabled(!read_only, egui::Button::new("↺").small())
                .on_hover_text("Reset to default")
                .clicked()
            {
                v = ps.default_value();
                changed = true;
            }
            let promote = ui
                .add_enabled(
                    !read_only,
                    egui::Button::new(if promoted { "★" } else { "↑" }).small(),
                )
                .on_hover_text(if promoted {
                    "Remove from Simple view"
                } else {
                    "Promote to the Simple view sliders"
                });
            if promote.clicked() {
                if promoted {
                    app.core
                        .project
                        .promoted
                        .retain(|p| !(p.node == id && p.param == ps.name));
                } else {
                    let (min, max) = match ps.kind {
                        ParamKind::Float { min, max, .. } => (min, max),
                        ParamKind::Int { min, max, .. } => (min as f32, max as f32),
                        ParamKind::Seed { .. } => (1.0, 9999.0),
                        _ => (0.0, 1.0),
                    };
                    app.core.project.promoted.push(Promoted {
                        node: id,
                        param: ps.name.clone(),
                        label: format!("{} {}", schema.label, ps.label),
                        min,
                        max,
                        unit: ps.unit,
                        help: ps.help.clone(),
                    });
                }
            }
        });
        ui.label(egui::RichText::new(&ps.help).weak().small());
        if changed && !read_only {
            app.core.set_param(id, &ps.name, v);
        }
    }
    let _ = Unit::None;
}

fn replay_bar(app: &mut TirApp, ui: &mut Ui) {
    let len = app.core.project.history.log.len();
    let log = &app.core.project.history.log;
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
            r.pos = r.pos.saturating_sub(1);
        }
        if ui.button("▶|").clicked() {
            r.pos = (r.pos + 1).min(len);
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
                ui.label("✓ Unreal-valid size");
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
        memory_note(ui, &app.core.project.graph, &app.engine, app.build.res, true);
        let busy = app.build.running.is_some();
        if ui.add_enabled(!busy && app.build.out.is_some(), egui::Button::new("Build")).clicked() {
            let project = app.core.project.clone();
            let engine = app.engine.clone();
            let opts = tir_cli::BuildOptions { res: app.build.res, out: app.build.out.clone().unwrap(), format: app.build.format.clone(), overrides: vec![], cpu: false, name: None, layers: true, memory_check: true };
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let r = tir_cli::build(&project, &engine, &opts, &tir_core::CancelToken::new()).map(|rep| format!("Built {} in {:.1} s on {}. Notes: {}", rep.height_path.display(), rep.seconds, rep.backend, rep.cheat_sheet_path.display())).map_err(|e| e.to_string());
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
