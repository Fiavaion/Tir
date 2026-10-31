//! Menus, status bar, parameter panel, Simple view, Replay bar and the Build dialog.

use crate::{Mode, Replace, ReplayState, TirApp};
use egui::Ui;
use tir_core::{Node, NodeSchema, ParamKind, ParamSchema, ParamValue, Unit};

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
                        egui::Button::new("Redo   Shift+⌘Z"),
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
                        .add_enabled(editable, egui::Button::new("Group selected nodes   ⌘G"))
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
                        .add_enabled(editable, egui::Button::new("Ungroup   Shift+⌘G"))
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
                    Mode::Standard | Mode::Advanced => "Project sliders",
                };
                let mut hovered = None;
                if !app.core.project.promoted.is_empty() || app.core.mode == Mode::Learning {
                    hovered = ui
                        .collapsing(sliders, |ui| crate::sliders::promoted_sliders(app, ui))
                        .body_returned
                        .flatten();
                }
                if app.core.mode != Mode::Learning {
                    hovered = hovered.or(crate::sliders::every_setting(app, ui));
                }
                // A lesson's "Show me the node" (`highlight`) stays when nothing is hovered.
                app.core.hovered = hovered;
                ui.separator();
                crate::masks_ui::mask_settings(app, ui);
                params_panel(app, ui);
                if crate::learn::lessons_shown(app.core.mode, &app.learn.lessons)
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
    let locked = app.core.graph().is_locked(id);
    if locked {
        ui.label(egui::RichText::new(crate::locked_message(app.core.mode)).weak());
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
    for ps in &schema.params {
        param_row(app, ui, &node, &schema, ps, read_only || locked, true);
    }
    let _ = Unit::None;
}

/// One parameter of `node`: its widget (with the unit and the help on hover), reset, and the
/// promote button. Shared by the node panel and "Show every setting". `show_help` also writes
/// the help under the widget.
pub(crate) fn param_row(
    app: &mut TirApp,
    ui: &mut Ui,
    node: &Node,
    schema: &NodeSchema,
    ps: &ParamSchema,
    read_only: bool,
    show_help: bool,
) {
    let id = node.id;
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
    let mut changed = false;
    ui.horizontal(|ui| {
        match (&ps.kind, &mut v) {
            (ParamKind::Float { min, max, log, .. }, ParamValue::Float(f)) => {
                changed = ui
                    .add_enabled(
                        !read_only,
                        egui::Slider::new(f, *min..=*max)
                            .clamping(egui::SliderClamping::Edits)
                            .logarithmic(*log && *min > 0.0)
                            .suffix(ps.unit.suffix())
                            .text(&ps.label),
                    )
                    .on_hover_text(&ps.help)
                    .changed();
            }
            (ParamKind::Int { min, max, .. }, ParamValue::Int(i)) => {
                changed = ui
                    .add_enabled(
                        !read_only,
                        egui::Slider::new(i, *min..=*max)
                            .clamping(egui::SliderClamping::Edits)
                            .text(&ps.label),
                    )
                    .on_hover_text(&ps.help)
                    .changed();
            }
            (ParamKind::Seed { .. }, ParamValue::Int(i)) => {
                ui.label(&ps.label).on_hover_text(&ps.help);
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
                    .on_hover_text(&ps.help)
                    .changed();
            }
            (ParamKind::Enum { options, .. }, ParamValue::Enum(s)) => {
                changed = enum_combo(
                    ui,
                    egui::Id::new(("param", id, &ps.name)),
                    &ps.label,
                    options,
                    s,
                );
            }
            (ParamKind::Text { .. }, ParamValue::Text(t)) => {
                ui.label(&ps.label).on_hover_text(&ps.help);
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
            (ParamKind::Strokes, ParamValue::Strokes(l)) => {
                ui.label(format!("{}: {}", ps.label, l.summary()))
                    .on_hover_text(&ps.help);
                // Clearing every stroke is one undo step.
                if !l.is_empty()
                    && ui
                        .add_enabled(!read_only, egui::Button::new("Clear").small())
                        .on_hover_text("Take away every stroke")
                        .clicked()
                {
                    v = ps.default_value();
                    changed = true;
                }
            }
            (ParamKind::Paths, ParamValue::Paths(l)) => {
                ui.label(format!("{}: {}", ps.label, l.summary()))
                    .on_hover_text(&ps.help);
                // Clearing every path is one undo step.
                if !l.is_empty()
                    && ui
                        .add_enabled(!read_only, egui::Button::new("Clear").small())
                        .on_hover_text("Delete every path")
                        .clicked()
                {
                    v = ps.default_value();
                    changed = true;
                }
            }
            _ => {}
        }
        if matches!(ps.kind, ParamKind::Strokes | ParamKind::Paths) {
            return;
        }
        if small_button(
            ui,
            !read_only,
            "↺",
            &format!("Reset {} to default", ps.label),
        )
        .on_hover_text("Reset to default")
        .clicked()
        {
            v = ps.default_value();
            changed = true;
        }
        // Learning mode keeps a lesson's sliders as they are: no promoting or removing.
        if app.core.mode == Mode::Learning {
            return;
        }
        let advanced = app.core.mode.advanced();
        let (symbol, help, name) = match (promoted_at.is_some(), advanced) {
            (true, true) => ("★", "Edit or remove this setting's slider", "Edit slider"),
            (true, false) => ("★", "Remove from the sliders", "Remove slider"),
            (false, true) => ("⬆", "Make a slider for this setting", "Make a slider for"),
            (false, false) => ("⬆", "Promote to the sliders", "Promote to the sliders:"),
        };
        let promote = small_button(ui, !read_only, symbol, &format!("{name} {}", ps.label))
            .on_hover_text(help);
        let list = app.core.project.promoted.clone();
        if advanced {
            let sections =
                crate::sliders::sections_of(&list, &app.core.project.graph, &app.core.registry);
            let (init, existing) = match promoted_at {
                Some(i) => (list[i].clone(), Some((&list[..], &sections[..], i))),
                None => (crate::sliders::new_slider(id, schema, ps), None),
            };
            crate::sliders::slider_editor(
                app,
                &promote,
                if show_help { "param" } else { "every" },
                ps.kind.clone(),
                init,
                existing,
            );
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
    });
    if show_help {
        ui.label(egui::RichText::new(&ps.help).weak().small());
    }
    if changed && !read_only {
        commit_param(&mut app.core, id, ps, v);
    }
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
