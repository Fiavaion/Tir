//! Headless tests of the details panel, on the right panel's frame harness.

use super::*;
use crate::panels::tests::{Seen, app, click, find, frame, has, type_text, type_value};
use std::sync::{Arc, Mutex, OnceLock};
use tir_core::{CookCtx, CookError, DataKind, Field, NodeImpl, Params, PinSchema, Unit, Value};

/// A node with every kind of section: a key setting, two named groups (one setting in Water
/// applies only while Carve is on), an ungrouped one, a seed and an advanced one.
struct Sectioned;

impl NodeImpl for Sectioned {
    fn schema(&self) -> &NodeSchema {
        static S: OnceLock<NodeSchema> = OnceLock::new();
        S.get_or_init(|| {
            NodeSchema::new(
                "test_sections",
                "Sectioned",
                "Test",
                "A node to test sections.",
            )
            .synonyms(&["sandbox"])
            .output(PinSchema::new("height", DataKind::Height))
            .param(
                ParamSchema::float("size", "Size", "How big.", Unit::Metres, 0.0, 1000.0, 100.0)
                    .key(),
            )
            .param(
                ParamSchema::float("tilt", "Tilt", "Its lean.", Unit::Degrees, 0.0, 90.0, 10.0)
                    .group("Shape"),
            )
            .param(ParamSchema::boolean("carve", "Carve", "Cut a channel.", false).group("Water"))
            .param(
                ParamSchema::float(
                    "width",
                    "Channel width",
                    "How wide the channel is.",
                    Unit::Metres,
                    1.0,
                    100.0,
                    10.0,
                )
                .group("Water")
                .when("carve", ParamValue::Bool(true)),
            )
            .param(ParamSchema::float(
                "plain",
                "Plainness",
                "Not in a group.",
                Unit::Ratio,
                0.0,
                1.0,
                0.5,
            ))
            .param(ParamSchema::seed("seed"))
            .param(
                ParamSchema::float(
                    "fine",
                    "Fine detail",
                    "Rarely needed.",
                    Unit::Metres,
                    0.0,
                    10.0,
                    1.0,
                )
                .advanced(),
            )
        })
    }
    fn cook(
        &self,
        ctx: &CookCtx,
        _: &[Option<Value>],
        _: &Params,
    ) -> Result<Vec<Value>, CookError> {
        Ok(vec![Value::Height(Arc::new(Field::new(
            ctx.w, ctx.h, ctx.extent,
        )))])
    }
}

/// The app with the test node added to its node types, and one of it selected.
fn with_sectioned(app: &mut TirApp) -> NodeId {
    let mut reg = tir_nodes::registry();
    reg.register(Sectioned);
    app.core.registry = Arc::new(reg);
    let id = app.core.add_node("test_sections", [0.0, 0.0]).unwrap();
    app.core.selected = Some(id);
    id
}

fn ctx() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx
}

/// The rect of the widget called `name`, whatever its role.
fn rect(seen: &[Seen], name: &str) -> egui::Rect {
    seen.iter()
        .find(|s| s.name == name)
        .map(|s| s.rect)
        .unwrap_or_else(|| panic!("no {name}"))
}

/// Where the search box is (a text box is named by its text, so it is found by its id).
fn search_rect(ctx: &egui::Context) -> egui::Rect {
    ctx.read_response(search_id()).expect("the search box").rect
}

/// The top of each of `names` on screen, in the order given.
fn tops(seen: &[Seen], names: &[&str]) -> Vec<f32> {
    names.iter().map(|n| rect(seen, n).top()).collect()
}

fn value(app: &TirApp, id: NodeId, name: &str) -> ParamValue {
    app.core.graph().nodes[&id].params[name].clone()
}

/// Two frames (a newly selected node fills the panel on the second).
fn shown(app: &mut TirApp, ctx: &egui::Context) -> Vec<Seen> {
    frame(app, ctx, vec![]);
    frame(app, ctx, vec![])
}

/// Right-click at the middle of `r` and return the menu that opens.
fn right_click(app: &mut TirApp, ctx: &egui::Context, r: egui::Rect) -> Vec<Seen> {
    let at = r.center();
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: Default::default(),
    };
    frame(app, ctx, vec![egui::Event::PointerMoved(at)]);
    frame(app, ctx, vec![press(true)]);
    frame(app, ctx, vec![press(false)]);
    shown(app, ctx)
}

/// Choose `item` from the right-click menu of the row labelled `label`.
fn row_menu(app: &mut TirApp, ctx: &egui::Context, label: &str, item: &str) {
    let seen = shown(app, ctx);
    let menu = right_click(app, ctx, find(&seen, label, "Label"));
    click(app, ctx, find(&menu, item, "Button"));
}

#[test]
fn sections_follow_the_schema_with_groups_and_advanced_folded() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let id = with_sectioned(&mut app);
    app.inspector.open.remove("test_sections");
    let seen = shown(&mut app, &ctx);
    let t = tops(
        &seen,
        &["Main", "Shape", "Water", "Settings", "Pattern", "Advanced"],
    );
    assert!(t.windows(2).all(|w| w[0] < w[1]), "in schema order: {t:?}");
    assert!(has(&seen, "Size") && has(&seen, "Tilt") && has(&seen, "Plainness"));
    assert!(!has(&seen, "Fine detail"), "Advanced starts folded");
    // Opening it is kept for every node of the type.
    click(&mut app, &ctx, rect(&seen, "Advanced"));
    let seen = shown(&mut app, &ctx);
    assert!(has(&seen, "Fine detail"));
    assert!(
        app.inspector
            .section_open("test_sections", "Advanced", true)
    );
    let other = app.core.add_node("test_sections", [300.0, 0.0]).unwrap();
    app.core.selected = Some(other);
    assert!(
        has(&shown(&mut app, &ctx), "Fine detail"),
        "open on another one too"
    );
    let reloaded = Details::load();
    assert!(
        reloaded.section_open("test_sections", "Advanced", true),
        "and after a restart"
    );
    app.core.selected = Some(id);
    let seen = shown(&mut app, &ctx);
    click(&mut app, &ctx, rect(&seen, "Advanced"));
    assert!(!Details::load().section_open("test_sections", "Advanced", true));
}

#[test]
fn a_node_without_groups_shows_main_then_its_other_sections() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let id = app.core.add_node("erosion", [0.0, 0.0]).unwrap();
    app.core.selected = Some(id);
    let seen = shown(&mut app, &ctx);
    let schema = app.core.registry.schema("erosion").unwrap().clone();
    let titles: Vec<&str> = schema.sections().iter().map(|s| s.title).collect();
    assert_eq!(titles[0], SECTION_MAIN, "{titles:?}");
    assert!(titles.len() > 1, "{titles:?}");
    let t = tops(&seen, &titles);
    assert!(t.windows(2).all(|w| w[0] < w[1]), "{titles:?} at {t:?}");
    let key = schema.key_params().next().unwrap();
    assert!(has(&seen, &key.label));
}

#[test]
fn search_filters_rows_opens_their_sections_and_esc_clears_it() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    with_sectioned(&mut app);
    app.inspector.open.remove("test_sections");
    shown(&mut app, &ctx);
    click(&mut app, &ctx, search_rect(&ctx));
    type_text(crate::panels::right_panel, &mut app, &ctx, "fine");
    let seen = shown(&mut app, &ctx);
    assert!(
        has(&seen, "Fine detail"),
        "a folded section with a match opens"
    );
    assert!(!has(&seen, "Tilt") && !has(&seen, "Size"));
    assert!(
        !app.inspector
            .section_open("test_sections", "Advanced", true),
        "not kept"
    );
    // By help text, and by the node's own synonyms (every setting then).
    app.inspector.search = "channel".into();
    let seen = shown(&mut app, &ctx);
    assert!(has(&seen, "Channel width") && !has(&seen, "Tilt"));
    app.inspector.search = "sandbox".into();
    let seen = shown(&mut app, &ctx);
    assert!(has(&seen, "Tilt") && has(&seen, "Fine detail"));
    app.inspector.search = "nothing like it".into();
    assert!(has(
        &shown(&mut app, &ctx),
        "No setting matches “nothing like it”."
    ));
    // Esc in the box clears it.
    shown(&mut app, &ctx);
    click(&mut app, &ctx, search_rect(&ctx));
    let esc = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    frame(&mut app, &ctx, vec![esc]);
    frame(&mut app, &ctx, vec![]);
    assert!(app.inspector.search.is_empty());
}

#[test]
fn ctrl_f_and_slash_focus_the_search_once() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    with_sectioned(&mut app);
    shown(&mut app, &ctx);
    let focused = |ctx: &egui::Context| ctx.memory(|m| m.focused()) == Some(search_id());
    assert!(!focused(&ctx));
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    frame(
        &mut app,
        &ctx,
        vec![key(egui::Key::F, egui::Modifiers::COMMAND)],
    );
    frame(&mut app, &ctx, vec![]);
    assert!(focused(&ctx), "Ctrl+F");
    // Focus is asked for once: another box can take it and keep it.
    ctx.memory_mut(|m| m.surrender_focus(search_id()));
    shown(&mut app, &ctx);
    assert!(!focused(&ctx), "not taken back every frame");
    frame(
        &mut app,
        &ctx,
        vec![
            key(egui::Key::Slash, egui::Modifiers::NONE),
            egui::Event::Text("/".into()),
        ],
    );
    frame(&mut app, &ctx, vec![]);
    assert!(focused(&ctx), "/");
    assert!(
        app.inspector.search.is_empty(),
        "the / is not typed into it"
    );
}

#[test]
fn a_changed_setting_is_marked_and_only_then_offers_reset() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let id = with_sectioned(&mut app);
    let seen = shown(&mut app, &ctx);
    assert!(has(&seen, "Size") && !has(&seen, "• Size"));
    assert!(!has(&seen, "Reset Size to default"));
    assert!(has(&seen, "Changed (0)"));
    type_value(&mut app, &ctx, "Size", "250 m");
    let seen = shown(&mut app, &ctx);
    assert!(has(&seen, "• Size"), "marked in words, not colour only");
    assert!(has(&seen, "Changed (1)"));
    click(
        &mut app,
        &ctx,
        find(&seen, "Reset Size to default", "Button"),
    );
    assert_eq!(value(&app, id, "size"), ParamValue::Float(100.0));
    let seen = shown(&mut app, &ctx);
    assert!(!has(&seen, "Reset Size to default") && has(&seen, "Size"));
    app.core.undo();
    assert_eq!(
        value(&app, id, "size"),
        ParamValue::Float(250.0),
        "reset is its own step"
    );
}

#[test]
fn reset_node_puts_every_setting_back_in_one_undo_step() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let id = with_sectioned(&mut app);
    shown(&mut app, &ctx);
    type_value(&mut app, &ctx, "Size", "300");
    type_value(&mut app, &ctx, "Tilt", "45");
    let seen = shown(&mut app, &ctx);
    assert!(has(&seen, "Changed (2)"));
    click(&mut app, &ctx, find(&seen, "Reset node", "Button"));
    assert_eq!(value(&app, id, "size"), ParamValue::Float(100.0));
    assert_eq!(value(&app, id, "tilt"), ParamValue::Float(10.0));
    app.core.undo();
    assert_eq!(value(&app, id, "size"), ParamValue::Float(300.0));
    assert_eq!(
        value(&app, id, "tilt"),
        ParamValue::Float(45.0),
        "both back in one step"
    );
}

#[test]
fn a_value_copies_and_pastes_onto_the_same_kind_of_setting_clamped() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let id = with_sectioned(&mut app);
    shown(&mut app, &ctx);
    type_value(&mut app, &ctx, "Size", "70");
    row_menu(&mut app, &ctx, "• Size", "Copy value");
    row_menu(&mut app, &ctx, "Tilt", "Paste value");
    assert_eq!(value(&app, id, "tilt"), ParamValue::Float(70.0));
    type_value(&mut app, &ctx, "Size", "500");
    row_menu(&mut app, &ctx, "• Size", "Copy value");
    row_menu(&mut app, &ctx, "• Tilt", "Paste value");
    assert_eq!(
        value(&app, id, "tilt"),
        ParamValue::Float(90.0),
        "kept in Tilt's range"
    );
    app.core.undo();
    assert_eq!(
        value(&app, id, "tilt"),
        ParamValue::Float(70.0),
        "a paste is one step"
    );
    // A number does not paste onto a switch: its Paste value is greyed out.
    let steps = app.core.project.history.log.len();
    row_menu(&mut app, &ctx, "Carve", "Paste value");
    assert_eq!(value(&app, id, "carve"), ParamValue::Bool(false));
    assert_eq!(app.core.project.history.log.len(), steps);
}

#[test]
fn halve_and_double_from_the_row_menu_stay_in_range() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let id = with_sectioned(&mut app);
    row_menu(&mut app, &ctx, "Size", "Double");
    assert_eq!(value(&app, id, "size"), ParamValue::Float(200.0));
    type_value(&mut app, &ctx, "Size", "800");
    row_menu(&mut app, &ctx, "• Size", "Double");
    assert_eq!(value(&app, id, "size"), ParamValue::Float(1000.0));
    row_menu(&mut app, &ctx, "• Size", "Halve");
    assert_eq!(value(&app, id, "size"), ParamValue::Float(500.0));
    app.core.undo();
    assert_eq!(
        value(&app, id, "size"),
        ParamValue::Float(1000.0),
        "each is one step"
    );
}

#[test]
fn a_setting_whose_condition_is_off_is_dimmed_and_cannot_change() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let id = with_sectioned(&mut app);
    shown(&mut app, &ctx);
    type_value(&mut app, &ctx, "Channel width", "50");
    assert_eq!(
        value(&app, id, "width"),
        ParamValue::Float(10.0),
        "off while Carve is off"
    );
    app.core
        .set_param_alone(id, "carve", ParamValue::Bool(true));
    app.core.project.history.seal();
    type_value(&mut app, &ctx, "Channel width", "50");
    assert_eq!(value(&app, id, "width"), ParamValue::Float(50.0));
    assert_eq!(
        condition_reason(
            app.core.registry.schema("test_sections").unwrap(),
            app.core
                .registry
                .schema("test_sections")
                .unwrap()
                .param_schema("width")
                .unwrap()
        ),
        "Applies only when Carve is On."
    );
}

#[test]
fn learning_shows_the_key_settings_and_a_lesson_target_without_search() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    app.core.set_mode(Mode::Learning);
    let id = with_sectioned(&mut app);
    let seen = shown(&mut app, &ctx);
    assert_eq!(app.inspector.tab(Mode::Learning), Tab::Details);
    assert!(has(&seen, "Size"));
    assert!(!has(&seen, "Tilt"));
    assert!(
        ctx.read_response(search_id()).is_none(),
        "no search in Learning"
    );
    assert!(has(&seen, "How big."), "help written out");
    let lesson = tir_learn::Lesson::from_toml(&format!(
        "title = \"t\"\n[[steps]]\nkind = \"modify\"\nprompt = \"Change the tilt\"\n\
         [steps.check]\nnode = {}\nparam = \"tilt\"\nmin = -1e9\n",
        id.0
    ))
    .unwrap();
    app.learn.lessons = vec![("01.toml".into(), lesson)];
    let seen = shown(&mut app, &ctx);
    assert!(has(&seen, "Tilt"), "shown for the lesson step");
    app.learn.dismissed = true;
    assert!(!has(&shown(&mut app, &ctx), "Tilt"), "gone with the lesson");
}

#[test]
fn browse_opens_the_chooser_off_the_ui_thread_and_brings_the_file_in() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let picture = outside.path().join("height map.png");
    std::fs::write(&picture, b"not really a png").unwrap();
    app.core.project.dir = Some(project.path().to_path_buf());
    // A chooser that stays open until the test says which file was picked.
    let (answer, wait) = std::sync::mpsc::channel::<Option<std::path::PathBuf>>();
    let wait = Arc::new(Mutex::new(wait));
    let asked = Arc::new(Mutex::new(None::<Vec<String>>));
    let (w, a) = (wait.clone(), asked.clone());
    app.inspector.picker = Arc::new(move |_title: &str, extensions: &[String]| {
        *a.lock().unwrap() = Some(extensions.to_vec());
        let w = w.clone();
        crate::jobs::Job::spawn("test-dialog", move |_| {
            w.lock().unwrap().recv().ok().flatten()
        })
    });
    let id = app.core.add_node("image_in", [0.0, 0.0]).unwrap();
    app.core.selected = Some(id);
    let seen = shown(&mut app, &ctx);
    click(&mut app, &ctx, find(&seen, "Browse for File", "Button"));
    // The chooser is open and the panel keeps drawing.
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(value(&app, id, "path"), ParamValue::Text(String::new()));
    answer.send(Some(picture)).unwrap();
    let mut got = ParamValue::Text(String::new());
    for _ in 0..200 {
        frame(&mut app, &ctx, vec![]);
        got = value(&app, id, "path");
        if got != ParamValue::Text(String::new()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(got, ParamValue::Text("assets/height-map.png".into()));
    assert!(
        project
            .path()
            .join("assets")
            .join("height-map.png")
            .is_file()
    );
    let extensions = asked
        .lock()
        .unwrap()
        .clone()
        .expect("the chooser was asked");
    assert!(extensions.contains(&"png".to_string()), "{extensions:?}");
    app.core.undo();
    assert_eq!(
        value(&app, id, "path"),
        ParamValue::Text(String::new()),
        "one step"
    );
}

#[test]
fn the_old_more_settings_list_opens_every_section_of_its_types() {
    let table: toml::Table = "more_settings = [\"erosion\", \"x\\\"y\"]\n"
        .parse()
        .unwrap();
    let (open, migrated) = open_from(&table);
    assert!(migrated);
    let d = Details {
        open,
        ..Details::load()
    };
    assert!(d.section_open("erosion", "Advanced", true));
    assert!(d.section_open("x\"y", "Shape", false));
    assert!(
        !d.section_open("mountain", "Advanced", true),
        "others as the schema says"
    );
    // The new key, written as real TOML (quotes and all), reads back the same, and wins.
    let text = format!(
        "details_sections = {}\nmore_settings = [\"mountain\"]\n",
        open_to_toml(&d.open)
    );
    let (back, migrated) = open_from(&text.parse().unwrap());
    assert!(!migrated);
    assert_eq!(back, d.open);
}

#[test]
fn choosing_a_foliage_kind_refills_its_rules_in_one_undo_step() {
    let mut core = crate::Core::new(
        tir_project::Project::new("t"),
        tir_nodes::shared_registry(),
        Mode::Standard,
    );
    let id = core.add_node("foliage_layer", [0.0, 0.0]).unwrap();
    let registry = core.registry.clone();
    let schema = registry.schema("foliage_layer").unwrap();
    let kind = schema.param_schema("kind").unwrap();
    let ParamKind::Enum { options, default } = &kind.kind else {
        panic!("Kind is a choice");
    };
    let before = core.graph().nodes[&id].params.clone();
    let other = options
        .iter()
        .enumerate()
        .find(|(i, _)| i != default)
        .unwrap()
        .1;
    commit_param(&mut core, id, kind, ParamValue::Enum(other.clone()));
    let after = core.graph().nodes[&id].params.clone();
    assert_eq!(after["kind"], ParamValue::Enum(other.clone()));
    let refilled = after
        .iter()
        .filter(|(k, v)| *k != "kind" && before.get(*k) != Some(*v))
        .count();
    assert!(refilled > 0, "the rules follow the kind");
    core.undo();
    assert_eq!(
        core.graph().nodes[&id].params,
        before,
        "one undo puts it all back"
    );
}

/// A node whose Size, when changed, also sets Half to half of it (a float setting with a
/// change hook, which no shipped node has yet).
struct Hooked;

impl NodeImpl for Hooked {
    fn schema(&self) -> &NodeSchema {
        static S: OnceLock<NodeSchema> = OnceLock::new();
        S.get_or_init(|| {
            NodeSchema::new(
                "test_hooked",
                "Hooked",
                "Test",
                "A node with a change hook.",
            )
            .output(PinSchema::new("height", DataKind::Height))
            .param(ParamSchema::float(
                "size",
                "Size",
                "",
                Unit::Metres,
                0.0,
                1000.0,
                100.0,
            ))
            .param(ParamSchema::float(
                "half",
                "Half",
                "",
                Unit::Metres,
                0.0,
                500.0,
                50.0,
            ))
            .on_change(|changed, p| {
                (changed == "size").then(|| {
                    Params::from([(
                        "half".to_string(),
                        ParamValue::Float(p["size"].as_f32() / 2.0),
                    )])
                })
            })
        })
    }
    fn cook(
        &self,
        ctx: &CookCtx,
        _: &[Option<Value>],
        _: &Params,
    ) -> Result<Vec<Value>, CookError> {
        Ok(vec![Value::Height(Arc::new(Field::new(
            ctx.w, ctx.h, ctx.extent,
        )))])
    }
}

#[test]
fn a_drag_of_a_setting_with_follow_ups_is_one_undo_step() {
    let mut reg = tir_nodes::registry();
    reg.register(Hooked);
    let mut core = crate::Core::new(
        tir_project::Project::new("t"),
        Arc::new(reg),
        Mode::Standard,
    );
    let id = core.add_node("test_hooked", [0.0, 0.0]).unwrap();
    let registry = core.registry.clone();
    let size = registry
        .schema("test_hooked")
        .unwrap()
        .param_schema("size")
        .unwrap();
    let read = |core: &crate::Core| {
        let p = &core.graph().nodes[&id].params;
        (p["size"].as_f32(), p["half"].as_f32())
    };
    let steps = core.project.history.undo_depth();
    // One drag: a value each frame, then let go (the panel seals the step).
    for v in [120.0, 160.0, 300.0] {
        commit_param(&mut core, id, size, ParamValue::Float(v));
    }
    core.project.history.seal();
    assert_eq!(read(&core), (300.0, 150.0));
    assert_eq!(core.project.history.undo_depth(), steps + 1, "one step");
    // The next drag is a step of its own.
    commit_param(&mut core, id, size, ParamValue::Float(400.0));
    core.project.history.seal();
    assert_eq!(read(&core), (400.0, 200.0));
    core.undo();
    assert_eq!(read(&core), (300.0, 150.0));
    core.undo();
    assert_eq!(
        read(&core),
        (100.0, 50.0),
        "back to the defaults in one undo"
    );
}

#[test]
fn a_dropped_picture_adds_image_in_with_its_file_as_one_undo_step() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let picture = outside.path().join("my stencil.png");
    std::fs::write(&picture, b"not really a png").unwrap();
    app.core.project.dir = Some(project.path().to_path_buf());
    let nodes = |app: &crate::TirApp| app.core.graph().nodes.len();
    let before = nodes(&app);
    let depth = app.core.project.history.undo_depth();
    assert!(start_copy_new(
        &mut app,
        "image_in",
        [0.0, 0.0],
        "path",
        picture
    ));
    let mut added = None;
    for _ in 0..200 {
        frame(&mut app, &ctx, vec![]);
        added = app
            .core
            .graph()
            .nodes
            .values()
            .find(|n| n.type_id == "image_in")
            .map(|n| n.id);
        if added.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let id = added.expect("the node is added once the file is in");
    assert_eq!(
        value(&app, id, "path"),
        ParamValue::Text("assets/my-stencil.png".into())
    );
    assert_eq!(app.core.selected, Some(id));
    assert_eq!(app.core.project.history.undo_depth(), depth + 1);
    app.core.undo();
    assert_eq!(nodes(&app), before, "one step takes it all back");
}

#[test]
fn a_picture_dropped_before_another_project_opened_is_not_added_to_it() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let ctx = ctx();
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let picture = outside.path().join("stencil.png");
    std::fs::write(&picture, b"not really a png").unwrap();
    app.core.project.dir = Some(project.path().to_path_buf());
    let before = app.core.graph().nodes.len();
    assert!(start_copy_new(
        &mut app,
        "image_in",
        [0.0, 0.0],
        "path",
        picture
    ));
    // Another project is opened while the copy runs.
    app.core.load_count += 1;
    for _ in 0..50 {
        frame(&mut app, &ctx, vec![]);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        app.inspector.browse.is_none(),
        "the pending file is dropped"
    );
    assert_eq!(app.core.graph().nodes.len(), before, "nothing was added");
}

/// A file dropped on the window, as the test hands it over.
#[derive(Debug)]
struct Dropped(std::path::PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// Drop `picture` on the window for one frame, then let the copy finish; the added Image In.
fn drop_and_wait(app: &mut crate::TirApp, picture: std::path::PathBuf) -> Option<NodeId> {
    let ctx = ctx();
    let input = egui::RawInput {
        dropped_files: vec![Arc::new(Dropped(picture))],
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.take_dropped_pictures(&ui.ctx().clone()));
    out.textures_delta.clear();
    for _ in 0..200 {
        frame(app, &ctx, vec![]);
        let added = app
            .core
            .graph()
            .nodes
            .values()
            .find(|n| n.type_id == "image_in")
            .map(|n| n.id);
        if added.is_some() {
            return added;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    None
}

#[test]
fn a_picture_dropped_in_an_unsaved_project_is_staged_and_becomes_the_output() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    let picture = outside.path().join("my stencil.png");
    std::fs::write(&picture, b"not really a png").unwrap();
    assert!(app.core.project.dir.is_none(), "an unsaved project");
    assert!(app.core.graph().nodes.is_empty());
    let id = drop_and_wait(&mut app, picture).expect("the node is added without a save");
    assert_eq!(app.core.graph().result_node(), Some(id), "it is what shows");
    let staged = app
        .presets
        .staging_dir(app.core.load_count)
        .expect("a temporary folder holds the picture until the first save");
    assert!(staged.join("assets/my-stencil.png").is_file());
    assert!(app.core.status.contains("output"), "{}", app.core.status);
    assert_eq!(
        value(&app, id, "path"),
        ParamValue::Text("assets/my-stencil.png".into())
    );
}

#[test]
fn a_picture_dropped_over_the_lone_start_node_takes_over_the_output_in_one_undo_step() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    let picture = outside.path().join("stencil.png");
    std::fs::write(&picture, b"not really a png").unwrap();
    let start = app.core.add_node("plane", [0.0, 0.0]).unwrap();
    assert_eq!(app.core.graph().result_node(), Some(start));
    let depth = app.core.project.history.undo_depth();
    let id = drop_and_wait(&mut app, picture).expect("the node is added");
    assert_eq!(
        app.core.graph().output,
        Some(id),
        "it takes over as the output"
    );
    assert_eq!(app.core.project.history.undo_depth(), depth + 1);
    app.core.undo();
    assert_eq!(app.core.graph().nodes.len(), 1);
    assert_eq!(app.core.graph().result_node(), Some(start));
}

#[test]
fn a_picture_dropped_into_a_bigger_graph_leaves_the_chosen_output_alone() {
    let Some((_one, mut app)) = app() else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    let picture = outside.path().join("stencil.png");
    std::fs::write(&picture, b"not really a png").unwrap();
    let a = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    app.core.add_node("plane", [100.0, 0.0]).unwrap();
    crate::actions::run(&mut app, crate::actions::Command::SetOutput(a));
    drop_and_wait(&mut app, picture).expect("the node is added");
    assert_eq!(app.core.graph().output, Some(a));
}
