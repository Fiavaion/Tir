//! The menu bar: File, Edit, View and Learn, the project's name, and the mode switch.

use crate::shortcuts::keys;
use crate::{Mode, Replace, TirApp};
use egui::Ui;

pub fn menu_bar(app: &mut TirApp, ui: &mut Ui) {
    egui::Panel::top("menu").show(ui, |ui| {
        egui::containers::menu::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| file_menu(app, ui));
            ui.menu_button("Edit", |ui| edit_menu(app, ui));
            ui.menu_button("View", |ui| view_menu(app, ui));
            let lessons = crate::learn::lessons_shown(app.core.mode, &app.learn.lessons);
            if lessons || super::can_replay(app) {
                ui.menu_button("Learn", |ui| learn_menu(app, ui, lessons));
            }
            ui.menu_button("Help", |ui| help_menu(app, ui));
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
                right_buttons(app, ui)
            });
        });
    });
}

fn file_menu(app: &mut TirApp, ui: &mut Ui) {
    if ui
        .add(egui::Button::new("New project").shortcut_text(keys::NEW.text()))
        .clicked()
    {
        app.replace_project(Replace::Empty);
        ui.close();
    }
    if ui
        .button("Browse scenes…")
        .on_hover_text("Pick a Recipe or Scene from pictures and make your own copy")
        .clicked()
    {
        app.picker.open = true;
        ui.close();
    }
    if ui
        .add(egui::Button::new("Open…").shortcut_text(keys::OPEN.text()))
        .clicked()
    {
        app.replace_project(Replace::Browse);
        ui.close();
    }
    ui.add_enabled_ui(!app.recent.is_empty(), |ui| {
        ui.menu_button("Open Recent", |ui| {
            let mut chosen = None;
            for d in &app.recent {
                if ui
                    .button(crate::recent::display_name(d))
                    .on_hover_text(d.display().to_string())
                    .clicked()
                {
                    chosen = Some(d.clone());
                }
            }
            if let Some(d) = chosen {
                app.replace_project(Replace::Path(d));
                ui.close();
            }
        });
    });
    let unsaved = app.core.is_dirty();
    if ui
        .add_enabled(
            !unsaved && app.recovery_scan.is_none(),
            egui::Button::new("Recover Unsaved Work…"),
        )
        .on_hover_text(
            "Find copies of work that was never saved (after a crash, or from a window since \
             closed) in your recent projects and untitled projects",
        )
        .on_disabled_hover_text(recover_disabled_why(app.recovery_scan.is_some()))
        .clicked()
    {
        app.scan_for_recovery();
        ui.close();
    }
    ui.separator();
    if ui
        .add(egui::Button::new("Save").shortcut_text(keys::SAVE.text()))
        .clicked()
    {
        app.save(false);
        ui.close();
    }
    if ui
        .add(egui::Button::new("Save As…").shortcut_text(keys::SAVE_AS.text()))
        .clicked()
    {
        app.save(true);
        ui.close();
    }
    if ui
        .button("Save as My Preset…")
        .on_hover_text("Keep this landscape with a picture, to start new projects from later")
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
    ui.separator();
    // The same as the close button of the window: unsaved changes are asked about first.
    let quit = if cfg!(target_os = "macos") {
        "Quit Tír"
    } else {
        "Exit"
    };
    if ui.button(quit).clicked() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        ui.close();
    }
}

fn help_menu(app: &mut TirApp, ui: &mut Ui) {
    if ui
        .button("Keys and mouse…")
        .on_hover_text("Every key and mouse move Tír answers to")
        .clicked()
    {
        app.show_keys = true;
        ui.close();
    }
    if ui
        .button("Browse scenes…")
        .on_hover_text("Recipes come with lessons; Scenes are finished landscapes to explore")
        .clicked()
    {
        app.picker.open = true;
        ui.close();
    }
}

fn edit_menu(app: &mut TirApp, ui: &mut Ui) {
    // Replay shows another graph: undo and redo would change the project out of sight.
    let editable = app.core.replay.is_none();
    let replay = "Exit Replay first";
    let label = app
        .core
        .project
        .history
        .undo_label()
        .map(|l| format!("Undo {l}"))
        .unwrap_or_else(|| "Undo".to_string());
    if ui
        .add_enabled(
            editable && app.core.project.history.can_undo(),
            egui::Button::new(label).shortcut_text(keys::UNDO.text()),
        )
        .on_disabled_hover_text(if editable { "Nothing to undo" } else { replay })
        .clicked()
    {
        app.core.undo();
        ui.close();
    }
    if ui
        .add_enabled(
            editable && app.core.project.history.can_redo(),
            egui::Button::new("Redo").shortcut_text(keys::REDO.text()),
        )
        .on_disabled_hover_text(if editable { "Nothing to redo" } else { replay })
        .clicked()
    {
        app.core.redo();
        ui.close();
    }
    ui.separator();
    if ui
        .add_enabled(editable, egui::Button::new(crate::NEW_SEEDS))
        .on_hover_text(
            "Try another version of the whole landscape: every random pattern (noise, \
             gullies, rivers, dunes, rock layers, colour patches) gets a new seed and all \
             your other settings stay the same. Undo brings the old one back.",
        )
        .clicked()
    {
        app.core.new_seeds_for_everything();
        ui.close();
    }
    if app.core.mode.advanced() {
        ui.separator();
        if ui
            .add_enabled(
                editable,
                egui::Button::new("Group selected nodes").shortcut_text(keys::GROUP.text()),
            )
            .on_hover_text(
                "Put the selected nodes in a group (shift-click or shift-drag to select \
                 several).",
            )
            .clicked()
        {
            crate::groups_ui::group_selection(app);
            ui.close();
        }
        if ui
            .add_enabled(
                editable,
                egui::Button::new("Ungroup").shortcut_text(keys::UNGROUP.text()),
            )
            .on_hover_text("Remove the selected group; its nodes stay where they are.")
            .clicked()
        {
            crate::groups_ui::ungroup_selection(app);
            ui.close();
        }
    }
}

/// What each mode is, said once for the View menu and the mode switch.
fn mode_help(m: Mode) -> &'static str {
    match m {
        Mode::Learning => "Learning: Simple view, lessons, Replay and the beginner node palette.",
        Mode::Standard => {
            "Standard: straight to the node graph with the full node library; the teaching \
             layer is hidden."
        }
        Mode::Advanced => {
            "Advanced: everything in Standard, plus tools for changing how the project is \
             put together, such as editing its sliders."
        }
    }
}

/// Switch to mode `m` from the View menu or the mode switch. Choosing the mode already on
/// changes nothing (Learning's Simple view stays as it is).
fn choose_mode(app: &mut TirApp, m: Mode) {
    if app.core.mode != m {
        app.core.set_mode(m);
        app.show_graph = true;
    }
}

fn view_menu(app: &mut TirApp, ui: &mut Ui) {
    ui.label("Mode");
    for m in Mode::ALL {
        if ui
            .radio(app.core.mode == m, m.label())
            .on_hover_text(mode_help(m))
            .clicked()
        {
            choose_mode(app, m);
            ui.close();
        }
    }
    ui.separator();
    if app.core.mode.advanced() {
        ui.checkbox(&mut app.show_outliner, "Outliner")
            .on_hover_text(
                "A side panel listing every group and node, nested groups inside their parents, \
             with their masks and show, solo and lock switches",
            );
    }
    if ui
        .checkbox(&mut app.settings_on_nodes, "Settings on nodes")
        .on_hover_text(
            "Show each node's key settings on the node itself in the graph. Every setting is \
             always in the Details panel.",
        )
        .changed()
    {
        crate::save_setting(crate::SETTINGS_ON_NODES, &app.settings_on_nodes.to_string());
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
    preview_menu(app, ui);
    ui.separator();
    look_menu(app, ui);
}

fn preview_menu(app: &mut TirApp, ui: &mut Ui) {
    ui.label("Preview resolution");
    for r in crate::PREVIEW_RESOLUTIONS {
        if ui.radio(app.preview_res == r, format!("{r}²")).clicked() {
            app.preview_res = r;
            crate::save_setting("preview_res", &r.to_string());
            app.core.cook_rev += 1;
            ui.close();
        }
    }
    let big = crate::BIG_PREVIEW_RES;
    let k = big / 1024;
    if app.big_preview.is_some() {
        if ui
            .button("Back to normal preview")
            .on_hover_text(format!(
                "Stop the {k}K preview and show the normal preview size again"
            ))
            .clicked()
        {
            app.end_big_preview();
            ui.close();
        }
    } else if ui
        .button(format!("Preview at {k}K"))
        .on_hover_text(format!(
            "Cook the graph once at {big}² to inspect the detail. It takes a while and a lot \
             of memory; changing anything goes back to the normal preview."
        ))
        .clicked()
    {
        app.start_big_preview();
        ui.close();
    }
}

fn look_menu(app: &mut TirApp, ui: &mut Ui) {
    let s = &mut app.viewport.settings;
    ui.label("Look (when no colour node is wired)");
    for b in tir_viewport::Biome::ALL {
        if ui.radio(s.biome == b, b.label()).clicked() {
            s.biome = b;
        }
    }
    let mut snow = s.snow_line_m.is_finite();
    if ui.checkbox(&mut snow, "Snow line").changed() {
        s.snow_line_m = if snow {
            app.core.project.meta.extent.size_m[0] * 0.25
        } else {
            f32::NEG_INFINITY
        };
    }
    if snow {
        ui.add(egui::Slider::new(&mut s.snow_line_m, 0.0..=6000.0).text("Snow line (m)"));
    }
    ui.separator();
    if ui
        .checkbox(&mut s.textured, "Textured preview")
        .on_hover_text(
            "Show the material's real tiled textures. Off shows each layer's average colour.",
        )
        .changed()
    {
        crate::save_setting("textured_preview", &s.textured.to_string());
        crate::textured_preview_changed(&app.core, &mut app.viewport.textured_rev);
    }
    let s = &mut app.viewport.settings;
    ui.checkbox(&mut s.shadows, "Sun shadows");
    ui.checkbox(&mut s.ambient_occlusion, "Ambient occlusion");
    // A project that sets how far you can see (its Visibility) shows that in place of the
    // haze density, which it overrides.
    if let Some(v) = &mut s.visibility_m {
        ui.add(
            egui::Slider::new(v, 1000.0..=100_000.0)
                .logarithmic(true)
                .text("Visibility")
                .custom_formatter(|v, _| format!("{:.1} km", v / 1000.0)),
        )
        .on_hover_text(
            "How far you can see through the haze: land this far off fades into the sky.",
        );
    } else {
        ui.add(
            egui::Slider::new(&mut s.fog, 0.0..=0.0002)
                .text("Haze")
                .custom_formatter(|v, _| format!("{:.0}", v * 1e6)),
        );
    }
    sea_level_control(ui, s);
    ui.add(egui::Slider::new(&mut s.sun_bearing_deg, 0.0..=360.0).text("Sun direction"))
        .on_hover_text("Compass bearing the sun shines from: 0 north (the top of the map), 90 east, 180 south, 270 west.");
    ui.add(
        egui::Slider::new(&mut s.sun_altitude_deg, crate::viewport::SUN_HEIGHT_RANGE)
            .text("Sun height"),
    );
    ui.add(egui::Slider::new(&mut s.exaggeration, 0.2..=4.0).text("Height exaggeration"));
    ui.add(egui::Slider::new(&mut s.contour_interval_m, 0.0..=500.0).text("Contours (m, 0 = off)"));
    app.viewport.dirty = true;
}

/// The sea-level switch and its height.
fn sea_level_control(ui: &mut Ui, s: &mut tir_viewport::ViewSettings) {
    let mut water = s.water_level_m.is_finite();
    if ui
        .checkbox(&mut water, "Sea level")
        .on_hover_text(
            "A flat sea-level plane across the terrain. Rivers and lakes from the graph are \
             separate and always shown.",
        )
        .changed()
    {
        s.water_level_m = if water { 0.0 } else { f32::NEG_INFINITY };
    }
    if water {
        ui.add(egui::Slider::new(&mut s.water_level_m, -500.0..=3000.0).text("Sea level (m)"));
    }
}

fn learn_menu(app: &mut TirApp, ui: &mut Ui, lessons: bool) {
    if app.core.mode == Mode::Learning && ui.button("How is this made?").clicked() {
        app.show_graph = true;
        ui.close();
    }
    if super::can_replay(app) && ui.button("Replay how it was built").clicked() {
        super::start_replay(app, ui.input(|i| i.time));
        ui.close();
    }
    if lessons && ui.button("Lessons panel").clicked() {
        app.show_graph = true;
        app.learn.visible = true;
        app.learn.dismissed = false;
        ui.close();
    }
}

/// The right end of the menu bar: Unreal, Assistant and the mode switch.
fn right_buttons(app: &mut TirApp, ui: &mut Ui) {
    // A failed send says so in words on the button, not only in its window.
    let (text, help) = match (app.unreal.failed(), app.unreal.auto) {
        (true, _) => (
            egui::RichText::new("Unreal: send failed").color(crate::theme::ERROR),
            "The last send to Unreal failed; open this to see why. It is tried again.",
        ),
        (false, true) => (
            egui::RichText::new("Unreal (auto)"),
            "Sending the terrain to Unreal after every change",
        ),
        (false, false) => (
            egui::RichText::new("Unreal"),
            "Send the terrain to a running Unreal editor",
        ),
    };
    if ui.small_button(text).on_hover_text(help).clicked() {
        app.unreal.open = !app.unreal.open;
    }
    if ui
        .small_button(if app.assistant.open {
            "Assistant ⏷"
        } else {
            "Assistant"
        })
        .on_hover_text("Ask for changes in plain language")
        .clicked()
    {
        app.assistant.open = !app.assistant.open;
    }
    // The two panel switches are not modes: a line sets them apart from the mode switch.
    ui.separator();
    // Segmented control; this row lays out right to left, so Advanced is added first.
    for m in Mode::ALL.into_iter().rev() {
        if ui
            .selectable_label(app.core.mode == m, m.label())
            .on_hover_text(mode_help(m))
            .clicked()
        {
            choose_mode(app, m);
        }
    }
}

/// Why File > Recover Unsaved Work is disabled: a search is running, or there are unsaved
/// changes.
fn recover_disabled_why(searching: bool) -> &'static str {
    if searching {
        "Searching…"
    } else {
        "Save or discard your changes first"
    }
}

#[cfg(test)]
mod recover_menu_tests {
    #[test]
    fn the_disabled_recover_item_says_why() {
        assert_eq!(super::recover_disabled_why(true), "Searching…");
        assert_eq!(
            super::recover_disabled_why(false),
            "Save or discard your changes first"
        );
    }
}
