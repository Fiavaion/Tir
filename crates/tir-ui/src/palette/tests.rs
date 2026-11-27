//! Tests of this module.

use super::*;
use crate::Mode;
use crate::paint_ui::{BrushView, strokes_of};
use egui::accesskit::Toggled;
use egui::{Event, Pos2};
use tir_core::{Action, CookTarget, Engine, Extent, Field};
use tir_viewport::{Camera, Surface};

/// A Plane, a Paint Mask and a Path over a 2000 m map, nothing selected, nothing unsaved.
fn setup(mode: Mode) -> (Core, NodeId, NodeId) {
    let reg = tir_nodes::shared_registry();
    let mut p = tir_project::Project::new("Palette");
    p.meta.extent = Extent::square(2000.0);
    let mut core = Core::new(p, reg, mode);
    core.add_node("plane", [0.0, 0.0]).unwrap();
    let mask = core.add_node(PAINT_MASK, [0.0, 200.0]).unwrap();
    let path = core.add_node(PATH, [0.0, 400.0]).unwrap();
    core.selected = None;
    core.mark_saved();
    (core, mask, path)
}

fn key(k: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// Press `keys` in one frame and run the palette's keys, as the app does first thing.
/// Returns the keys left for the rest of the app.
fn press(
    ctx: &egui::Context,
    core: &mut Core,
    paint: &mut PaintState,
    state: &mut PaletteState,
    keys: &[(Key, Modifiers)],
) -> Vec<Key> {
    let modifiers = keys.first().map_or(Modifiers::NONE, |k| k.1);
    let mut events = vec![Event::ModifiersChanged(modifiers)];
    events.extend(keys.iter().map(|(k, m)| key(*k, *m)));
    let input = egui::RawInput {
        events,
        ..Default::default()
    };
    let mut left = vec![];
    let mut out = ctx.run_ui(input, |ui| {
        begin_frame(ui.ctx(), core, paint, &mut SculptState::default(), state);
        left = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::Key {
                        key, pressed: true, ..
                    } => Some(*key),
                    _ => None,
                })
                .collect()
        });
    });
    out.textures_delta.clear();
    left
}

fn one(k: Key) -> [(Key, Modifiers); 1] {
    [(k, Modifiers::NONE)]
}

#[test]
fn the_keys_choose_tools_on_the_paint_mask_and_the_path() {
    let (mut core, mask, path) = setup(Mode::Advanced);
    let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
    let ctx = egui::Context::default();
    let depth = core.project.history.undo_depth();
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Select
    );
    // E with nothing selected picks the only Paint Mask and its eraser.
    let left = press(&ctx, &mut core, &mut paint, &mut state, &one(Key::E));
    assert!(left.is_empty(), "the key was taken");
    assert_eq!(core.selected, Some(mask));
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Erase
    );
    assert_eq!(core.status, "Selected Painted area.", "by its layer name");
    for (k, t) in [(Key::S, Tool::Smooth), (Key::B, Tool::Paint)] {
        press(&ctx, &mut core, &mut paint, &mut state, &one(k));
        assert_eq!(active_tool(&core, &paint, &SculptState::default()), t);
    }
    // P goes to the Path; B comes back to the Paint Mask it was on.
    press(&ctx, &mut core, &mut paint, &mut state, &one(Key::P));
    assert_eq!(
        (
            core.selected,
            active_tool(&core, &paint, &SculptState::default())
        ),
        (Some(path), Tool::Path)
    );
    press(&ctx, &mut core, &mut paint, &mut state, &one(Key::B));
    assert_eq!(
        (
            core.selected,
            active_tool(&core, &paint, &SculptState::default())
        ),
        (Some(mask), Tool::Paint)
    );
    // V puts the brush away with the node still selected; the left button turns the view.
    press(&ctx, &mut core, &mut paint, &mut state, &one(Key::V));
    assert_eq!(core.selected, Some(mask));
    assert_eq!(paint_ui::brush_node(&core), None);
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Select
    );
    // Selecting another node and coming back brings the brush back.
    core.selected = Some(path);
    follow(&mut core, &mut state);
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Path
    );
    core.selected = Some(mask);
    follow(&mut core, &mut state);
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Paint
    );
    // None of it is an edit.
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
}

#[test]
fn the_keys_are_advanced_only_and_leave_modified_keys_and_typing_alone() {
    for mode in [Mode::Learning, Mode::Standard] {
        let (mut core, mask, _) = setup(mode);
        let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
        let ctx = egui::Context::default();
        let left = press(&ctx, &mut core, &mut paint, &mut state, &one(Key::B));
        assert_eq!(left, vec![Key::B], "{mode:?}: left for others");
        assert_eq!(core.selected, None);
        core.selected = Some(mask);
        press(
            &ctx,
            &mut core,
            &mut paint,
            &mut state,
            &one(Key::CloseBracket),
        );
        assert!(!core.is_dirty());
    }
    let (mut core, _, _) = setup(Mode::Advanced);
    let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
    let ctx = egui::Context::default();
    // ⌘S is Save and ⌘E nothing of ours: a held modifier leaves the key alone.
    for m in [Modifiers::COMMAND, Modifiers::SHIFT, Modifiers::ALT] {
        let left = press(&ctx, &mut core, &mut paint, &mut state, &[(Key::S, m)]);
        assert_eq!(left, vec![Key::S], "{m:?}");
        assert_eq!(core.selected, None);
    }
    // Replay shows the history: no tools.
    core.replay = Some(crate::ReplayState {
        pos: 0,
        playing: false,
        speed: 1.0,
        last_tick: 0.0,
        graph: tir_core::Graph::new(),
    });
    let left = press(&ctx, &mut core, &mut paint, &mut state, &one(Key::P));
    assert_eq!(left, vec![Key::P]);
    core.replay = None;
    // Typing in a text box: the letters are the text's.
    let mut text = String::new();
    let te = egui::Id::new("typing");
    let mut typed = |ctx: &egui::Context, core: &mut Core, events: Vec<Event>| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.add(egui::TextEdit::singleline(&mut text).id(te));
                ui.memory_mut(|m| m.request_focus(te));
                shortcuts(
                    ui.ctx(),
                    core,
                    &mut paint,
                    &mut SculptState::default(),
                    &mut state,
                );
            },
        );
        out.textures_delta.clear();
    };
    typed(&ctx, &mut core, vec![]);
    typed(&ctx, &mut core, vec![key(Key::P, Modifiers::NONE)]);
    typed(&ctx, &mut core, vec![]);
    assert_eq!(core.selected, None, "typing P chose no tool");
}

#[test]
fn brackets_size_the_brush_as_no_undo_step_but_unsaved() {
    let (mut core, mask, _) = setup(Mode::Advanced);
    let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
    let ctx = egui::Context::default();
    // No brush in use: a plain message, nothing changed.
    press(
        &ctx,
        &mut core,
        &mut paint,
        &mut state,
        &one(Key::CloseBracket),
    );
    assert_eq!(core.status, SIZE_NEEDS_BRUSH);
    assert!(!core.is_dirty());
    core.selected = Some(mask);
    let start = paint_ui::brush_settings(&core, mask).radius_m;
    let depth = core.project.history.undo_depth();
    let cook_rev = core.cook_rev;
    press(
        &ctx,
        &mut core,
        &mut paint,
        &mut state,
        &one(Key::CloseBracket),
    );
    let bigger = paint_ui::brush_settings(&core, mask).radius_m;
    assert_eq!(bigger, (start * RADIUS_STEP).ceil());
    assert_eq!(core.status, format!("Brush radius {bigger:.0} m."));
    assert_eq!(core.project.history.undo_depth(), depth, "no undo step");
    assert!(core.is_dirty(), "saved with the project, so unsaved");
    assert_eq!(core.cook_rev, cook_rev, "the terrain is untouched");
    press(
        &ctx,
        &mut core,
        &mut paint,
        &mut state,
        &one(Key::OpenBracket),
    );
    assert_eq!(
        paint_ui::brush_settings(&core, mask).radius_m,
        (bigger / RADIUS_STEP).floor()
    );
    // At the end of the range a step changes nothing, so nothing new is unsaved.
    for _ in 0..60 {
        press(
            &ctx,
            &mut core,
            &mut paint,
            &mut state,
            &one(Key::CloseBracket),
        );
    }
    assert_eq!(
        paint_ui::brush_settings(&core, mask).radius_m,
        paint_ui::SLIDER_MAX_RADIUS_M
    );
    core.mark_saved();
    press(
        &ctx,
        &mut core,
        &mut paint,
        &mut state,
        &one(Key::CloseBracket),
    );
    assert_eq!(core.status, "The brush is at its largest, 2000 m.");
    assert!(!core.is_dirty());
    for _ in 0..60 {
        press(
            &ctx,
            &mut core,
            &mut paint,
            &mut state,
            &one(Key::OpenBracket),
        );
    }
    assert_eq!(
        paint_ui::brush_settings(&core, mask).radius_m,
        tir_core::strokes::MIN_RADIUS_M
    );
    // A locked Paint Mask keeps its brush.
    core.apply(Action::SetLocked {
        node: mask,
        old: false,
        new: true,
    });
    core.mark_saved();
    press(
        &ctx,
        &mut core,
        &mut paint,
        &mut state,
        &one(Key::CloseBracket),
    );
    assert_eq!(core.status, crate::LOCKED);
    assert!(!core.is_dirty());
    assert_eq!(
        paint_ui::brush_settings(&core, mask).radius_m,
        tir_core::strokes::MIN_RADIUS_M
    );
}

#[test]
fn a_tool_with_nothing_to_work_on_offers_to_add_it_and_uses_the_last_one() {
    let reg = tir_nodes::shared_registry();
    let mut core = Core::new(tir_project::Project::new("Empty"), reg, Mode::Advanced);
    let plane = core.add_node("plane", [100.0, 50.0]).unwrap();
    core.mark_saved();
    let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
    choose(
        &mut core,
        &mut paint,
        &mut SculptState::default(),
        &mut state,
        Tool::Smooth,
    );
    assert_eq!(state.offer, Some(Offer::PaintMask(StrokeMode::Smooth)));
    assert_eq!(core.status, NO_PAINT_MASK);
    assert_eq!(core.selected, Some(plane), "nothing chosen for it");
    assert!(!core.is_dirty(), "an offer is no change");
    // Not now forgets it; choosing again offers again; adding is one undo step.
    state.offer = None;
    choose(
        &mut core,
        &mut paint,
        &mut SculptState::default(),
        &mut state,
        Tool::Smooth,
    );
    let depth = core.project.history.undo_depth();
    add_offered(&mut core, &mut paint, &mut state);
    assert_eq!(core.project.history.undo_depth(), depth + 1);
    let a = core.selected.unwrap();
    assert_eq!(core.project.graph.nodes[&a].type_id, PAINT_MASK);
    assert_eq!(
        core.project.graph.nodes[&a].pos,
        [360.0, 50.0],
        "beside the graph"
    );
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Smooth
    );
    assert_eq!(state.offer, None);
    // Undo takes it away again.
    core.undo();
    assert!(!core.project.graph.nodes.contains_key(&a));
    core.redo();
    follow(&mut core, &mut state);
    // Two layers: Paint goes back to the one painted last, wherever the selection is.
    let b = core.add_node(PAINT_MASK, [0.0, 300.0]).unwrap();
    follow(&mut core, &mut state);
    core.selected = Some(plane);
    follow(&mut core, &mut state);
    choose(
        &mut core,
        &mut paint,
        &mut SculptState::default(),
        &mut state,
        Tool::Paint,
    );
    assert_eq!(core.selected, Some(b));
    assert!(
        core.status.contains("click it in the Outliner"),
        "{}",
        core.status
    );
    core.selected = Some(a);
    follow(&mut core, &mut state);
    core.selected = Some(plane);
    choose(
        &mut core,
        &mut paint,
        &mut SculptState::default(),
        &mut state,
        Tool::Erase,
    );
    assert_eq!(core.selected, Some(a));
    // Removed since: the first Paint Mask left is chosen instead.
    core.remove_node(a);
    core.selected = Some(plane);
    follow(&mut core, &mut state);
    choose(
        &mut core,
        &mut paint,
        &mut SculptState::default(),
        &mut state,
        Tool::Paint,
    );
    assert_eq!(core.selected, Some(b));
    // The same for Path.
    core.selected = Some(plane);
    choose(
        &mut core,
        &mut paint,
        &mut SculptState::default(),
        &mut state,
        Tool::Path,
    );
    assert_eq!(state.offer, Some(Offer::Path));
    assert_eq!(core.status, NO_PATH);
    add_offered(&mut core, &mut paint, &mut state);
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Path
    );
    // An offer goes once its kind is there (added from the node palette, say), and when the
    // mode changes.
    core.selected = Some(plane);
    state.offer = Some(Offer::Path);
    follow(&mut core, &mut state);
    assert_eq!(state.offer, None);
}

/// The plane's cooked height to pick against, and a camera looking straight down.
fn terrain(core: &Core) -> (Field, Camera) {
    let engine = Engine::new(core.registry.clone());
    let plane = *core.project.graph.nodes.keys().next().unwrap();
    let (v, _) = engine
        .cook(
            &core.project.graph,
            plane,
            &CookTarget::square(128, core.project.meta.extent),
            &tir_core::CancelToken::new(),
            None,
        )
        .unwrap();
    let mut cam = Camera::for_extent(2000.0);
    cam.two_d = true;
    ((**v[0].field().unwrap()).clone(), cam)
}

fn button(p: Pos2, down: bool) -> Event {
    Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: Modifiers::NONE,
    }
}

struct Screen {
    ctx: egui::Context,
    paint: PaintState,
    sculpt: SculptState,
    state: PaletteState,
    drawn: Drawn,
}

impl Screen {
    fn new() -> Screen {
        Screen {
            ctx: egui::Context::default(),
            paint: PaintState::default(),
            sculpt: SculptState::default(),
            state: PaletteState::default(),
            drawn: Drawn::default(),
        }
    }

    fn at(&self, t: Tool) -> Rect {
        self.drawn.tools.iter().find(|b| b.0 == t).unwrap().1
    }
}

/// The viewport in the tests: square, with the map filling it.
const VIEW: f32 = 600.0;

fn screen_input(events: Vec<Event>, time: f64) -> egui::RawInput {
    egui::RawInput {
        time: Some(time),
        screen_rect: Some(Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(VIEW + 100.0, VIEW + 100.0),
        )),
        events,
        ..Default::default()
    }
}

/// Frames of raw events on the viewport, running the brush while it is active and drawing
/// its toolbar and the palette over the viewport, as the app does.
fn run(s: &mut Screen, core: &mut Core, height: &Field, cam: &Camera, frames: Vec<Vec<Event>>) {
    for events in frames {
        let input = screen_input(events, s.ctx.cumulative_pass_nr() as f64 * 0.05);
        let mut o = s.ctx.run_ui(input, |ui| {
            let (r, resp) =
                ui.allocate_exact_size(egui::vec2(VIEW, VIEW), egui::Sense::click_and_drag());
            follow(core, &mut s.state);
            if let Some(node) = paint_ui::brush_node(core) {
                let view = BrushView {
                    surface: Some(Surface::new(height, 1.0)),
                    camera: cam,
                    rect: r,
                    res: 101,
                    extent: core.project.meta.extent,
                    cooked: None,
                    now: ui.input(|i| i.time),
                };
                s.paint.input(core, node, &resp, &view);
                paint_ui::toolbar_overlay(ui, &mut s.paint, core, node, r);
            }
            s.drawn = show(ui, r, core, &mut s.paint, &mut s.sculpt, &mut s.state);
        });
        o.textures_delta.clear();
    }
}

fn tap(p: Pos2) -> Vec<Vec<Event>> {
    vec![
        vec![Event::PointerMoved(p)],
        vec![button(p, true)],
        vec![button(p, false)],
        vec![],
    ]
}

fn drag(from: Pos2, by: egui::Vec2) -> Vec<Vec<Event>> {
    let mut f = vec![vec![Event::PointerMoved(from)], vec![button(from, true)]];
    for k in 1..=4 {
        f.push(vec![Event::PointerMoved(from + by * (k as f32 / 4.0))]);
    }
    f.push(vec![button(from + by, false)]);
    f.push(vec![]);
    f
}

#[test]
fn clicking_the_palette_chooses_tools_and_its_presses_never_paint() {
    let (mut core, mask, _) = setup(Mode::Advanced);
    let (height, cam) = terrain(&core);
    let mut s = Screen::new();
    run(&mut s, &mut core, &height, &cam, vec![vec![]]);
    assert_eq!(s.drawn.tools.len(), 5);
    let p = s.at(Tool::Erase).center();
    run(&mut s, &mut core, &height, &cam, tap(p));
    assert_eq!(core.selected, Some(mask));
    assert_eq!(active_tool(&core, &s.paint, &s.sculpt), Tool::Erase);
    let p = s.at(Tool::Paint).center();
    run(&mut s, &mut core, &height, &cam, tap(p));
    assert_eq!(active_tool(&core, &s.paint, &s.sculpt), Tool::Paint);
    // Presses on the palette's edges, the gap between two buttons and a button, dragged
    // over the terrain beside it, paint nothing.
    let panel = crate::tool_ui::drawn_rect(&s.ctx, Panel::Palette).expect("drawn");
    let (paint, erase) = (s.at(Tool::Paint), s.at(Tool::Erase));
    for spot in [
        panel.left_top() + egui::vec2(2.0, 2.0),
        panel.right_bottom() - egui::vec2(2.0, 2.0),
        egui::pos2(paint.center().x, (paint.bottom() + erase.top()) / 2.0),
        s.at(Tool::Smooth).center(),
    ] {
        run(
            &mut s,
            &mut core,
            &height,
            &cam,
            drag(spot, egui::vec2(-120.0, 0.0)),
        );
        assert!(
            strokes_of(&core.project.graph, mask).is_empty(),
            "a press at {spot:?} on the palette painted"
        );
        s.paint.tool = StrokeMode::Paint;
    }
    assert!(!core.is_dirty());
    // On the terrain the brush paints as usual.
    let on_terrain = egui::pos2(VIEW * 0.4, VIEW * 0.7);
    run(
        &mut s,
        &mut core,
        &height,
        &cam,
        drag(on_terrain, egui::vec2(80.0, 0.0)),
    );
    assert_eq!(strokes_of(&core.project.graph, mask).len(), 1);
    // Select puts the brush away: a drag on the terrain turns the view instead.
    let p = s.at(Tool::Select).center();
    run(&mut s, &mut core, &height, &cam, tap(p));
    assert_eq!(active_tool(&core, &s.paint, &s.sculpt), Tool::Select);
    run(
        &mut s,
        &mut core,
        &height,
        &cam,
        drag(on_terrain, egui::vec2(80.0, 0.0)),
    );
    assert_eq!(strokes_of(&core.project.graph, mask).len(), 1);
}

#[test]
fn the_palette_offers_to_add_a_path_and_its_buttons_are_named() {
    let reg = tir_nodes::shared_registry();
    let mut core = Core::new(tir_project::Project::new("Empty"), reg, Mode::Advanced);
    core.add_node("plane", [0.0, 0.0]).unwrap();
    core.mark_saved();
    let (height, cam) = terrain(&core);
    let mut s = Screen::new();
    s.ctx.enable_accesskit();
    run(&mut s, &mut core, &height, &cam, vec![vec![]]);
    let p = s.at(Tool::Path).center();
    run(&mut s, &mut core, &height, &cam, tap(p));
    assert_eq!(s.state.offer, Some(Offer::Path));
    // Every button is read out by name, the tool in use as selected.
    let now = s.ctx.cumulative_pass_nr() as f64 * 0.05;
    let mut out = s.ctx.run_ui(screen_input(vec![], now), |ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(VIEW, VIEW), egui::Sense::hover());
        s.drawn = show(ui, r, &mut core, &mut s.paint, &mut s.sculpt, &mut s.state);
    });
    out.textures_delta.clear();
    let update = out
        .platform_output
        .accesskit_update
        .expect("accesskit is on");
    let names: Vec<(String, Option<egui::accesskit::Toggled>)> = update
        .nodes
        .iter()
        .filter_map(|(_, n)| Some((n.label()?.to_string(), n.toggled())))
        .collect();
    for t in Tool::ALL.into_iter().filter(|t| t.offered(&core)) {
        let on = names
            .iter()
            .find(|(n, _)| *n == t.access_name())
            .unwrap_or_else(|| panic!("{} has no name: {names:?}", t.label()));
        let want = if t == Tool::Select {
            Toggled::True
        } else {
            Toggled::False
        };
        assert_eq!(on.1, Some(want), "{}", t.label());
    }
    for n in ["Add a Path", "Not now"] {
        assert!(names.iter().any(|(x, _)| x == n), "{n}: {names:?}");
    }
    // Its Add button adds the Path, as one undo step, and starts the editor.
    let depth = core.project.history.undo_depth();
    let add = s.drawn.add.expect("the offer's Add button").center();
    run(&mut s, &mut core, &height, &cam, tap(add));
    assert_eq!(core.project.history.undo_depth(), depth + 1);
    assert_eq!(active_tool(&core, &s.paint, &s.sculpt), Tool::Path);
    assert_eq!(s.state.offer, None);
    assert!(s.drawn.add.is_none());
    // Undo takes the Path away; choosing Path offers again, and Not now closes the offer
    // without a change.
    core.undo();
    let p = s.at(Tool::Path).center();
    run(&mut s, &mut core, &height, &cam, tap(p));
    assert_eq!(s.state.offer, Some(Offer::Path));
    let depth = core.project.history.undo_depth();
    let not_now = s.drawn.dismiss.expect("Not now").center();
    run(&mut s, &mut core, &height, &cam, tap(not_now));
    assert_eq!(s.state.offer, None);
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(core.project.graph.nodes.values().all(|n| n.type_id != PATH));
}

/// One frame through the app's per-frame palette call, with a button or a text box drawn
/// after it and given the keyboard.
fn focused_frame(
    ctx: &egui::Context,
    core: &mut Core,
    paint: &mut PaintState,
    state: &mut PaletteState,
    text_box: bool,
    events: Vec<Event>,
) {
    let mut text = String::new();
    let mut out = ctx.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| {
            begin_frame(ui.ctx(), core, paint, &mut SculptState::default(), state);
            let r = if text_box {
                ui.add(egui::TextEdit::singleline(&mut text))
            } else {
                ui.button("A button")
            };
            r.request_focus();
        },
    );
    out.textures_delta.clear();
}

fn frame(
    ctx: &egui::Context,
    core: &mut Core,
    paint: &mut PaintState,
    state: &mut PaletteState,
    events: Vec<Event>,
) {
    let mut out = ctx.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| begin_frame(ui.ctx(), core, paint, &mut SculptState::default(), state),
    );
    out.textures_delta.clear();
}

#[test]
fn a_focused_button_leaves_the_keys_working_and_a_text_box_takes_them() {
    for (text_box, chosen) in [(false, true), (true, false)] {
        let (mut core, mask, _) = setup(Mode::Advanced);
        let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
        let ctx = egui::Context::default();
        for _ in 0..2 {
            focused_frame(&ctx, &mut core, &mut paint, &mut state, text_box, vec![]);
        }
        assert!(
            ctx.memory(|m| m.focused().is_some()),
            "something has the keyboard"
        );
        assert_eq!(ctx.text_edit_focused(), text_box);
        let b = vec![key(Key::B, Modifiers::NONE)];
        focused_frame(&ctx, &mut core, &mut paint, &mut state, text_box, b);
        assert_eq!(
            core.selected == Some(mask),
            chosen,
            "text box {text_box}: B chose Paint"
        );
    }
}

#[test]
fn brackets_work_with_option_or_as_typed_text_but_never_with_command() {
    let (mut core, mask, _) = setup(Mode::Advanced);
    let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
    let ctx = egui::Context::default();
    core.selected = Some(mask);
    let r = |core: &Core| paint_ui::brush_settings(core, mask).radius_m;
    let start = r(&core);
    // ⌥] (a keyboard that needs ⌥ for a bracket) grows it.
    let alt = [(Key::CloseBracket, Modifiers::ALT)];
    press(&ctx, &mut core, &mut paint, &mut state, &alt);
    let one = (start * RADIUS_STEP).ceil();
    assert_eq!(r(&core), one);
    // Only the typed text, as some layouts send it: one step.
    let text = vec![
        Event::ModifiersChanged(Modifiers::ALT),
        Event::Text("]".into()),
    ];
    frame(&ctx, &mut core, &mut paint, &mut state, text);
    let two = (one * RADIUS_STEP).ceil();
    assert_eq!(r(&core), two);
    // The key and its text together are still one press.
    let both = vec![
        Event::ModifiersChanged(Modifiers::NONE),
        key(Key::OpenBracket, Modifiers::NONE),
        Event::Text("[".into()),
    ];
    frame(&ctx, &mut core, &mut paint, &mut state, both);
    assert_eq!(r(&core), (two / RADIUS_STEP).floor());
    // ⌘ or Ctrl: not ours. A tool letter with ⌥: not ours either.
    let now = r(&core);
    for m in [Modifiers::COMMAND, Modifiers::CTRL] {
        let left = press(
            &ctx,
            &mut core,
            &mut paint,
            &mut state,
            &[(Key::CloseBracket, m)],
        );
        assert_eq!(left, vec![Key::CloseBracket], "{m:?}");
    }
    assert_eq!(r(&core), now);
    core.selected = None;
    let left = press(
        &ctx,
        &mut core,
        &mut paint,
        &mut state,
        &[(Key::B, Modifiers::ALT)],
    );
    assert_eq!(left, vec![Key::B]);
    assert_eq!(core.selected, None);
}

/// Through the app's frame call alone: the frame notes which Paint Mask was painted on, so
/// B goes back to it rather than to the first one, and V's putting away ends when another
/// node is selected.
#[test]
fn the_frame_call_remembers_the_layer_in_use_and_ends_select() {
    let (mut core, first, path) = setup(Mode::Advanced);
    let second = core.add_node(PAINT_MASK, [0.0, 600.0]).unwrap();
    let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
    let ctx = egui::Context::default();
    core.selected = Some(second);
    press(&ctx, &mut core, &mut paint, &mut state, &[]);
    core.selected = Some(path);
    press(&ctx, &mut core, &mut paint, &mut state, &one(Key::B));
    assert_eq!(core.selected, Some(second), "not the first, {first:?}");
    press(&ctx, &mut core, &mut paint, &mut state, &one(Key::V));
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Select
    );
    core.selected = Some(first);
    press(&ctx, &mut core, &mut paint, &mut state, &[]);
    core.selected = Some(second);
    press(&ctx, &mut core, &mut paint, &mut state, &[]);
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Paint,
        "Select ended with the selection"
    );
}

#[test]
fn a_brush_past_the_key_range_is_never_shrunk_by_the_larger_key() {
    let (mut core, mask, _) = setup(Mode::Advanced);
    let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
    let ctx = egui::Context::default();
    core.selected = Some(mask);
    let mut b = paint_ui::brush_settings(&core, mask);
    b.radius_m = 3000.0;
    paint_ui::set_brush_settings(&mut core, mask, b);
    core.mark_saved();
    press(
        &ctx,
        &mut core,
        &mut paint,
        &mut state,
        &one(Key::CloseBracket),
    );
    assert_eq!(paint_ui::brush_settings(&core, mask).radius_m, 3000.0);
    assert_eq!(core.status, "The brush is at its largest, 3000 m.");
    assert!(!core.is_dirty());
    // [ brings it back into the range.
    press(
        &ctx,
        &mut core,
        &mut paint,
        &mut state,
        &one(Key::OpenBracket),
    );
    assert_eq!(paint_ui::brush_settings(&core, mask).radius_m, 2000.0);
}

/// The app reaches the palette through the functions these tests drive: `begin_frame`
/// once at the start of every frame (after the app's own keys, before anything asks which
/// tool is active) and `show` over the viewport; the right panel asks `learn::show_panel`
/// whether to show the lessons.
#[test]
fn the_app_calls_the_palette_and_the_lessons_gate_each_frame() {
    let src = |f: &str| {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src")
                .join(f),
        )
        .unwrap()
    };
    // The frame is in app.rs; the viewport it draws is in viewport_panel.rs.
    let lib = src("app.rs") + &src("viewport_panel.rs");
    let frame = &lib[lib
        .find("impl eframe::App for TirApp")
        .expect("the app's frame")..];
    let at = |s: &str| {
        frame
            .find(s)
            .unwrap_or_else(|| panic!("the frame calls {s}"))
    };
    assert!(at("self.handle_shortcuts(&ctx);") < at("palette::begin_frame("));
    assert!(at("palette::begin_frame(") < at("paint_ui::brush_node(&self.core)"));
    assert!(at("palette::begin_frame(") < at("palette::show("));
    assert_eq!(
        lib.matches("palette::shortcuts(").count() + lib.matches("palette::follow(").count(),
        0,
        "only through begin_frame"
    );
    assert!(src("panels.rs").contains("crate::learn::show_panel(app.core.mode, &app.learn)"));
}

#[test]
fn every_tooltip_names_its_key_and_no_key_is_taken_twice() {
    let mut keys: Vec<Key> = Tool::ALL.iter().map(|t| t.key()).collect();
    keys.extend([BIGGER, SMALLER]);
    let n = keys.len();
    keys.sort_by_key(|k| k.name());
    keys.dedup();
    assert_eq!(keys.len(), n, "a key chooses two things");
    for t in Tool::ALL {
        assert!(
            t.tooltip().ends_with(&format!("Key: {}", t.key().name())),
            "{}",
            t.tooltip()
        );
    }
    // The app's own keys stay its own.
    for taken in [
        Key::Z,
        Key::G,
        Key::Delete,
        Key::Backspace,
        Key::Escape,
        Key::Enter,
        Key::Tab,
    ] {
        assert!(!keys.contains(&taken), "{taken:?}");
    }
}

/// The Shapes tool is in the strip (and H chooses it) only while a Shapes node is selected.
/// Its editor is on when the node is selected, Select puts it away with the node still
/// selected, and Shapes, by key or by button, brings it back.
#[test]
fn the_shapes_tool_is_offered_for_a_shapes_node_and_select_puts_its_editor_away() {
    use crate::shapes_ui::shapes_node;
    let (mut core, _, path) = setup(Mode::Advanced);
    let shapes = core.add_node(SHAPES, [0.0, 600.0]).unwrap();
    core.selected = None;
    core.mark_saved();
    let depth = core.project.history.undo_depth();
    let (mut paint, mut state) = (PaintState::default(), PaletteState::default());
    let ctx = egui::Context::default();
    assert!(!Tool::Shapes.offered(&core));
    let left = press(&ctx, &mut core, &mut paint, &mut state, &one(Key::H));
    assert_eq!(
        left,
        vec![Key::H],
        "not ours without a Shapes node selected"
    );
    core.selected = Some(shapes);
    press(&ctx, &mut core, &mut paint, &mut state, &[]);
    assert!(Tool::Shapes.offered(&core));
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Shapes,
        "on by default"
    );
    assert_eq!(shapes_node(&core), Some(shapes));
    press(&ctx, &mut core, &mut paint, &mut state, &one(Key::V));
    assert_eq!(core.selected, Some(shapes));
    assert_eq!(shapes_node(&core), None, "Select put the editor away");
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Select
    );
    let left = press(&ctx, &mut core, &mut paint, &mut state, &one(Key::H));
    assert!(left.is_empty());
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Shapes
    );
    // Put away, then another node and back: the editor is on again.
    press(&ctx, &mut core, &mut paint, &mut state, &one(Key::V));
    core.selected = Some(path);
    press(&ctx, &mut core, &mut paint, &mut state, &[]);
    assert!(!Tool::Shapes.offered(&core));
    core.selected = Some(shapes);
    press(&ctx, &mut core, &mut paint, &mut state, &[]);
    assert_eq!(
        active_tool(&core, &paint, &SculptState::default()),
        Tool::Shapes
    );
    // The strip: six buttons, Shapes lit; Select's button puts it away, Shapes' brings it back.
    let (height, cam) = terrain(&core);
    let mut s = Screen::new();
    run(&mut s, &mut core, &height, &cam, vec![vec![]]);
    assert_eq!(s.drawn.tools.len(), 6);
    let p = s.at(Tool::Select).center();
    run(&mut s, &mut core, &height, &cam, tap(p));
    assert_eq!(shapes_node(&core), None);
    let p = s.at(Tool::Shapes).center();
    run(&mut s, &mut core, &height, &cam, tap(p));
    assert_eq!(shapes_node(&core), Some(shapes));
    assert_eq!(active_tool(&core, &s.paint, &s.sculpt), Tool::Shapes);
    assert_eq!(
        core.project.history.undo_depth(),
        depth,
        "none of it is an edit"
    );
    assert!(!core.is_dirty());
}
