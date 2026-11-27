//! Headless wiring tests of the right panel; the canvas and details tests share this harness.

use super::right_panel;
use crate::details::Tab;
use crate::{Mode, TirApp};
use egui::Ui;
use tir_core::ParamKind;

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
    let guard = crate::test_support::one_app_at_a_time();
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
pub(crate) fn frame(app: &mut TirApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<Seen> {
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

pub(crate) fn click(app: &mut TirApp, ctx: &egui::Context, rect: egui::Rect) {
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
/// Click the value of `name`, select its text and type `text`, then Enter.
pub(crate) fn type_value(app: &mut TirApp, ctx: &egui::Context, name: &str, text: &str) {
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
pub(crate) fn drag_slider(app: &mut TirApp, ctx: &egui::Context, name: &str, from: f32, dx: f32) {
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
#[test]
fn the_slider_button_is_reachable_by_keyboard() {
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

#[test]
fn standard_opens_on_details_and_selecting_a_node_fills_it() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    app.core.selected = None;
    let seen = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.inspector.tab(Mode::Standard), Tab::Details);
    assert!(has(
        &seen,
        "Select a node on the canvas to see its settings here."
    ));
    // Details comes before Project.
    assert!(find(&seen, "Details", "Button").left() < find(&seen, "Project", "Button").left());
    app.core.selected = Some(id);
    frame(&mut app, &ctx, vec![]);
    let seen = frame(&mut app, &ctx, vec![]);
    assert!(has(&seen, "Height"), "the node's settings fill the panel");
    // The Project tab's node list opens a node's settings too.
    click(&mut app, &ctx, find(&seen, "Project", "Button"));
    app.core.selected = None;
    let seen = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.inspector.tab(Mode::Standard), Tab::Sliders);
    click(
        &mut app,
        &ctx,
        find(&seen, &format!("Mountain  ·  node {}", id.0), "Button"),
    );
    assert_eq!(app.core.selected, Some(id));
    assert_eq!(app.inspector.tab(Mode::Standard), Tab::Details);
}

#[test]
fn learning_starts_on_the_recipe_and_a_selected_node_turns_to_details_with_a_way_back() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.core.set_mode(Mode::Learning);
    let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    app.core.selected = None;
    let seen = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.inspector.tab(Mode::Learning), Tab::Sliders);
    assert!(has(&seen, "Recipe sliders"));
    assert!(find(&seen, "Recipe", "Button").left() < find(&seen, "Details", "Button").left());
    app.core.selected = Some(id);
    frame(&mut app, &ctx, vec![]);
    let seen = frame(&mut app, &ctx, vec![]);
    assert_eq!(app.inspector.tab(Mode::Learning), Tab::Details);
    let back = seen
        .iter()
        .find(|s| s.name == "⬅ Back to the recipe sliders")
        .map(|s| s.rect)
        .expect("a way back to the Recipe");
    click(&mut app, &ctx, back);
    assert_eq!(app.inspector.tab(Mode::Learning), Tab::Sliders);
}

#[test]
fn clicking_a_node_on_the_canvas_selects_it_and_shows_its_details() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    app.core.selected = None;
    // The app's own frame: the right panel, then the canvas.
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
            egui::CentralPanel::default().show(ui, |ui| crate::canvas::show(app, ui));
        });
        out.textures_delta.clear();
        out.platform_output.accesskit_update
    };
    run(&mut app, vec![]);
    run(&mut app, vec![]);
    app.inspector.set_tab(Tab::Sliders);
    let update = run(&mut app, vec![]).unwrap();
    // The node's thumbnail-less body: a point inside the node's frame, under its title.
    let title = update
        .nodes
        .iter()
        .find_map(|(_, n)| {
            let b = n.bounds()?;
            (n.role() == egui::accesskit::Role::Label
                && n.label()
                    .or(n.value())
                    .is_some_and(|v| v.starts_with("Mountain")))
            .then(|| egui::pos2((b.x0 + b.x1) as f32 / 2.0, b.y1 as f32 + 4.0))
        })
        .expect("the node's title on the canvas");
    // The canvas is drawn on a zoomed and panned layer of its own: to the screen.
    let at = ctx
        .memory(|m| m.layer_ids().collect::<Vec<_>>())
        .into_iter()
        .find_map(|l| ctx.layer_transform_to_global(l))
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
    assert_eq!(app.inspector.tab(Mode::Standard), Tab::Details);
}

fn status_draw(app: &mut TirApp, ui: &mut Ui) {
    super::status::status_bar(app, ui);
}

#[test]
fn an_ordinary_slow_cook_can_be_cancelled_from_the_status_bar_and_cooked_again() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    // A cook that has been going for a while and has not been answered.
    app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    app.core.mark_changed();
    app.core.cook_rev += 1;
    app.cook_started = Some(std::time::Instant::now() - std::time::Duration::from_secs(5));
    assert!(app.big_preview.is_none());
    let seen = frame_with(status_draw, &mut app, &ctx, vec![]);
    let cancel = find(&seen, "Cancel", "Button");
    click_with(status_draw, &mut app, &ctx, cancel);
    assert_eq!(app.cook_cancelled, Some(app.core.cook_rev));
    assert!(app.cook_started.is_none());
    // Stopped stays stopped: the next frames do not ask for the cook again.
    let rev = app.cooked_rev;
    let ctx2 = egui::Context::default();
    for _ in 0..3 {
        app.keep_cook_current(&ctx2);
    }
    assert!(!app.force_cook);
    assert_eq!(app.cooked_rev, rev);
    // The bar says so and offers to go on.
    let seen = frame_with(status_draw, &mut app, &ctx, vec![]);
    assert!(has(&seen, "Cook stopped"));
    click_with(
        status_draw,
        &mut app,
        &ctx,
        find(&seen, "Cook again", "Button"),
    );
    assert!(app.cook_cancelled.is_none());
    assert!(app.force_cook, "the cook is asked for again");
}

#[test]
fn a_change_after_a_cancelled_cook_cooks_again_by_itself() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = egui::Context::default();
    app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    app.cancel_cook();
    assert_eq!(app.cook_cancelled, Some(app.core.cook_rev));
    app.core.cook_rev += 1;
    app.keep_cook_current(&ctx);
    assert!(
        app.cook_cancelled.is_none(),
        "a new revision forgets the stop"
    );
}

#[test]
fn the_build_dialog_lists_its_files_and_keeps_format_and_size_with_the_project() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    app.core.project.meta.name = "Alpine Test".into();
    app.build.open = true;
    frame_with(build_draw, &mut app, &ctx, vec![]);
    let seen = frame_with(build_draw, &mut app, &ctx, vec![]);
    assert!(has(&seen, "Open folder"), "the button is there");
    // Choose exr; the project remembers it, and is unsaved until saved.
    let exr = find(&seen, "exr", "RadioButton");
    click_with(build_draw, &mut app, &ctx, exr);
    frame_with(build_draw, &mut app, &ctx, vec![]);
    assert_eq!(app.core.project.meta.build_format, "exr");
    assert!(app.core.is_dirty());
    // The file list names the height image in that format and the weightmaps.
    let files = super::build::files_to_write(&app.core.project, &app.core.registry, "exr");
    assert!(
        files.iter().any(|f| f.starts_with("alpine-test.exr")),
        "{files:?}"
    );
    assert!(files.iter().any(|f| f.starts_with("alpine-test.json")));
    assert!(files.iter().any(|f| f.starts_with("tir_import.py")));
    assert!(
        files
            .iter()
            .any(|f| f.contains(".layer-Grass.png") && f.contains("weightmap")),
        "Tír's default materials name the weightmaps: {files:?}"
    );
    // Another project brings its own choice.
    let mut other = tir_project::Project::new("Other");
    other.meta.build_format = "r16".into();
    other.meta.build_res = 1009;
    app.core.load_project(other);
    frame_with(build_draw, &mut app, &ctx, vec![]);
    assert_eq!((app.build.res, app.build.format.as_str()), (1009, "r16"));
}

fn build_draw(app: &mut TirApp, ui: &mut Ui) {
    super::build::build_window(app, &ui.ctx().clone());
}
