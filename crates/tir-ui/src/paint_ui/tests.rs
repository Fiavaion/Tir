//! Tests of this module.

use super::*;
use crate::Mode;
use crate::tool_ui::show_cook_result;
use tir_core::{CookTarget, Engine};
use tir_nodes::paint::rasterise;

/// A project with a Plane and a Paint Mask (selected), seen top-down over a 2000 m map,
/// with the plane's cooked height to pick against.
fn setup(mode: Mode) -> (Core, NodeId, Field, Camera) {
    let reg = tir_nodes::shared_registry();
    let mut p = tir_project::Project::new("Paint");
    p.meta.extent = Extent::square(2000.0);
    let mut core = Core::new(p, reg.clone(), mode);
    core.add_node("plane", [0.0, 0.0]).unwrap();
    let node = core.add_node(PAINT_MASK, [0.0, 200.0]).unwrap();
    core.mark_saved();
    let engine = Engine::new(reg);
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
    let height = (**v[0].field().unwrap()).clone();
    let mut cam = Camera::for_extent(2000.0);
    cam.two_d = true;
    (core, node, height, cam)
}

/// Drive one pointer drag across a square viewport from `from` to `to` (fractions of the
/// viewport) and run the brush each frame, as the app does. Returns every outcome.
#[allow(clippy::too_many_arguments)]
fn drag(
    core: &mut Core,
    state: &mut PaintState,
    node: NodeId,
    height: &Field,
    cam: &Camera,
    from: [f32; 2],
    to: [f32; 2],
    modifiers: egui::Modifiers,
    cooked: Option<Arc<Field>>,
) -> Vec<BrushOutcome> {
    let path: Vec<[f32; 2]> = (0..12)
        .map(|i| {
            let t = i as f32 / 11.0;
            [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ]
        })
        .collect();
    let gesture = Gesture {
        path: &path,
        modifiers,
        escape_at: None,
    };
    drag_through(core, state, node, height, cam, &gesture, cooked)
}

/// A pointer gesture over the viewport, in fractions of it.
struct Gesture<'a> {
    path: &'a [[f32; 2]],
    modifiers: egui::Modifiers,
    /// Press Esc on reaching this point of the path.
    escape_at: Option<usize>,
}

/// Press at the first point of the gesture, move through the rest one frame each, let go
/// at the last, and run the brush every frame as the app does. Returns every outcome.
fn drag_through(
    core: &mut Core,
    state: &mut PaintState,
    node: NodeId,
    height: &Field,
    cam: &Camera,
    g: &Gesture,
    cooked: Option<Arc<Field>>,
) -> Vec<BrushOutcome> {
    let ctx = egui::Context::default();
    let mut outcomes = vec![];
    let mut rect = Rect::NOTHING;
    let n = g.path.len();
    let modifiers = g.modifiers;
    for i in 0..n + 4 {
        let at = |k: usize| {
            let p = g.path[k.min(n - 1)];
            egui::pos2(
                rect.left() + rect.width() * p[0],
                rect.top() + rect.height() * p[1],
            )
        };
        let mut events = match i {
            0 => vec![egui::Event::ModifiersChanged(modifiers)],
            1 => vec![egui::Event::PointerMoved(at(0))],
            2 => vec![egui::Event::PointerButton {
                pos: at(0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            i if i < n + 2 => vec![egui::Event::PointerMoved(at(i - 2))],
            i if i == n + 2 => vec![egui::Event::PointerButton {
                pos: at(n - 1),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }],
            _ => vec![],
        };
        if g.escape_at.is_some_and(|k| i == k + 2) {
            events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
        }
        let input = egui::RawInput {
            time: Some(i as f64 * 0.05),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let (r, resp) =
                ui.allocate_exact_size(egui::vec2(300.0, 300.0), egui::Sense::click_and_drag());
            rect = r;
            let view = BrushView {
                surface: Some(Surface::new(height, 1.0)),
                camera: cam,
                rect: r,
                res: 101,
                extent: core.project.meta.extent,
                cooked: cooked.clone(),
                now: i as f64 * 0.05,
            };
            outcomes.push(state.input(core, node, &resp, &view));
        });
        out.textures_delta.clear();
    }
    outcomes
}

#[test]
fn a_stroke_ended_without_adding_it_after_a_quick_cook_asks_for_the_full_cook() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState::default();
    let path: Vec<[f32; 2]> = (0..12).map(|i| [0.2 + i as f32 * 0.05, 0.5]).collect();
    // Esc part-way, after a quick cook went out.
    let esc = Gesture {
        path: &path,
        modifiers: egui::Modifiers::NONE,
        escape_at: Some(8),
    };
    let o = drag_through(&mut core, &mut state, node, &height, &cam, &esc, None);
    let first_live = o.iter().position(|o| o.live_cook).expect("a quick cook");
    let end = o.iter().position(|o| o.ended).expect("cancelled");
    assert!(first_live < end);
    assert!(o[end].full_cook, "the quick look must not stay");
    assert_eq!(core.status, "Stroke cancelled.");
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert!(!core.is_dirty());
    // A result from that quick cook arriving now is not shown; a full one is.
    assert!(!state.painting());
    assert!(!show_cook_result(1, 1, true, state.painting()));
    assert!(show_cook_result(1, 1, false, state.painting()));
    // A stroke that is added asks for the full cook too (its undo step also does). Each
    // gesture here restarts egui's clock, so it gets a fresh brush.
    let mut state = PaintState::default();
    let short = Gesture {
        path: &path[..6],
        modifiers: egui::Modifiers::NONE,
        escape_at: None,
    };
    let o = drag_through(&mut core, &mut state, node, &height, &cam, &short, None);
    assert!(o.iter().any(|o| o.live_cook));
    assert!(o.iter().any(|o| o.ended && o.full_cook));
    assert_eq!(strokes_of(&core.project.graph, node).len(), 1);
    assert!(!state.cancel(), "nothing left to cancel, no cook owed");
    // A stroke that changes nothing sends no quick cooks at all.
    let mut eraser = PaintState {
        tool: StrokeMode::Erase,
        ..Default::default()
    };
    let far: Vec<[f32; 2]> = path.iter().map(|p| [p[0], 0.9]).collect();
    let nothing = Gesture {
        path: &far,
        modifiers: egui::Modifiers::NONE,
        escape_at: None,
    };
    let o = drag_through(&mut core, &mut eraser, node, &height, &cam, &nothing, None);
    assert!(o.iter().all(|o| !o.live_cook && !o.full_cook), "{o:?}");
}

#[test]
fn the_app_shows_a_quick_cook_only_while_its_stroke_is_painted() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState::default();
    // While a stroke is painted, its quick result is shown and frees the next one.
    let path: Vec<[f32; 2]> = (0..12).map(|i| [0.2 + i as f32 * 0.05, 0.5]).collect();
    let g = Gesture {
        path: &path[..4],
        modifiers: egui::Modifiers::NONE,
        escape_at: None,
    };
    let o = drag_through(&mut core, &mut state, node, &height, &cam, &g, None);
    assert!(o.iter().any(|o| o.live_cook));
    assert!(!state.painting(), "the gesture let go");
    assert!(
        !state.live.in_flight(),
        "the stroke's end forgets the quick cook out"
    );
    // The app's handling of the outcomes: patches gather, a start or end reloads the mask,
    // an end after a quick cook forces the full cook.
    let mut patch = None;
    let mut force = false;
    let mut reloads = 0;
    let mut lives = 0;
    for out in &o {
        let (reload, live) = note_outcome(out, &mut patch, &mut force);
        reloads += reload as u32;
        lives += live as u32;
    }
    assert_eq!(reloads, 2, "the start and the end");
    assert!(lives >= 1);
    assert!(force, "the stroke ended after a quick cook");
    let mut patch = Some([0, 0, 2, 2]);
    let grow = BrushOutcome {
        patch: Some([4, 4, 2, 2]),
        ..Default::default()
    };
    note_outcome(&grow, &mut patch, &mut force);
    assert_eq!(patch, Some([0, 0, 6, 6]));
}

#[test]
fn leaving_the_terrain_mid_stroke_paints_nothing_across_the_gap() {
    let (mut core, node, height, mut cam) = setup(Mode::Advanced);
    // The map fills the left half of the view; the right half is off it.
    cam.target.x = 2000.0;
    let mut state = PaintState::default();
    let path = [
        [0.1, 0.3],
        [0.2, 0.3],
        [0.3, 0.3],
        [0.8, 0.35],
        [0.8, 0.65],
        [0.3, 0.7],
        [0.2, 0.7],
        [0.1, 0.7],
    ];
    let g = Gesture {
        path: &path,
        modifiers: egui::Modifiers::NONE,
        escape_at: None,
    };
    drag_through(&mut core, &mut state, node, &height, &cam, &g, None);
    let strokes = strokes_of(&core.project.graph, node);
    assert_eq!(strokes.len(), 1, "still one stroke, one undo step");
    let s = &strokes.0[0];
    assert_eq!(s.breaks.len(), 1, "{s:?}");
    let mask = rasterise(&strokes.0, 101, 101, core.project.meta.extent);
    let x = s.points[s.breaks[0] as usize - 1][0];
    assert_eq!(
        mask.sample_world(x, 1000.0),
        0.0,
        "no straight line between where it left and came back"
    );
    assert!(mask.sample_world(x, s.points[0][1]) > 0.5);
}

#[test]
fn dragging_on_the_terrain_paints_one_stroke_as_one_undo_step() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    assert_eq!(brush_node(&core), Some(node));
    let mut state = PaintState::default();
    let depth = core.project.history.undo_depth();
    let cook_rev = core.cook_rev;
    let outcomes = drag(
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        [0.2, 0.5],
        [0.8, 0.5],
        egui::Modifiers::NONE,
        None,
    );
    assert!(
        outcomes.iter().any(|o| o.patch.is_some()),
        "patches while dragging"
    );
    assert!(
        outcomes.iter().any(|o| o.live_cook),
        "a low-resolution cook on the way"
    );
    assert_eq!(outcomes.iter().filter(|o| o.ended).count(), 1);
    let strokes = strokes_of(&core.project.graph, node);
    assert_eq!(strokes.len(), 1);
    let s = &strokes.0[0];
    assert!(s.points.len() >= 4, "{} points", s.points.len());
    // Left to right across the middle of a 2000 m map seen whole.
    let (first, last) = (s.points[0], *s.points.last().unwrap());
    assert!(first[0] < 800.0 && last[0] > 1200.0, "{first:?} {last:?}");
    assert!(s.points.iter().all(|p| (p[1] - 1000.0).abs() < 60.0));
    assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Paint stroke")
    );
    assert!(core.is_dirty());
    assert_eq!(
        core.cook_rev,
        cook_rev + 1,
        "one full cook, after letting go"
    );
    // The mask kept for the next stroke is the node's own.
    let shown = state.shown(node).unwrap();
    assert_eq!(
        shown.data,
        rasterise(&strokes.0, 101, 101, core.project.meta.extent).data
    );
    core.undo();
    assert!(strokes_of(&core.project.graph, node).is_empty());
    core.redo();
    assert_eq!(strokes_of(&core.project.graph, node), strokes);
    // Redo brings back the same strokes, so the kept mask still serves; after an undo it
    // does not, and nothing is shown from it.
    let extent = core.project.meta.extent;
    state.sync(&core, node, 101, extent, None);
    assert!(state.shown(node).is_some());
    core.undo();
    state.sync(&core, node, 101, extent, None);
    assert!(state.shown(node).is_none());
    core.redo();
    // A brush with nothing kept (the node just chosen, say) waits for the cooked mask
    // rather than rasterising every stroke on the UI thread.
    let mut state = PaintState::default();
    let depth = core.project.history.undo_depth();
    let down = [[0.5, 0.2], [0.5, 0.8]];
    let none = egui::Modifiers::NONE;
    drag(
        &mut core, &mut state, node, &height, &cam, down[0], down[1], none, None,
    );
    assert_eq!(core.status, MASK_COOKING);
    assert_eq!(core.project.history.undo_depth(), depth);
    let cooked = Arc::new(rasterise(&strokes.0, 101, 101, extent));
    drag(
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        down[0],
        down[1],
        none,
        Some(cooked),
    );
    let both = strokes_of(&core.project.graph, node);
    assert_eq!(both.len(), 2);
    assert_eq!(
        state.shown(node).unwrap().data,
        rasterise(&both.0, 101, 101, extent).data
    );
}

#[test]
fn a_stroke_that_changes_nothing_leaves_no_step_and_nothing_unsaved() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState {
        tool: StrokeMode::Erase,
        ..Default::default()
    };
    let depth = core.project.history.undo_depth();
    let log = core.project.history.log.len();
    drag(
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        [0.3, 0.3],
        [0.6, 0.4],
        egui::Modifiers::NONE,
        None,
    );
    assert_eq!(core.project.history.undo_depth(), depth);
    assert_eq!(core.project.history.log.len(), log);
    assert!(!core.is_dirty(), "erasing nothing is no change");
    assert_eq!(core.status, "Nothing to erase there.");
    // Alt + drag orbits: no stroke at all.
    state.tool = StrokeMode::Paint;
    core.status.clear();
    let alt = egui::Modifiers {
        alt: true,
        ..Default::default()
    };
    let o = drag(
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        [0.3, 0.3],
        [0.6, 0.4],
        alt,
        None,
    );
    assert!(o.iter().all(|o| *o == BrushOutcome::default()));
    assert!(!core.is_dirty());
    // A drag that starts off the terrain (outside the map) paints nothing.
    let mut far = cam.clone();
    far.target.x += 5000.0;
    drag(
        &mut core,
        &mut state,
        node,
        &height,
        &far,
        [0.3, 0.3],
        [0.6, 0.4],
        egui::Modifiers::NONE,
        None,
    );
    assert!(!core.is_dirty());
    assert!(strokes_of(&core.project.graph, node).is_empty());
}

/// Frames of raw screen events on a 300-point viewport, running the brush and drawing its
/// toolbar over the viewport as the app does.
fn run_screen(
    ctx: &egui::Context,
    core: &mut Core,
    state: &mut PaintState,
    node: NodeId,
    height: &Field,
    cam: &Camera,
    frames: Vec<Vec<egui::Event>>,
) {
    for events in frames {
        let input = egui::RawInput {
            time: Some(ctx.cumulative_pass_nr() as f64 * 0.05),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0))),
            events,
            ..Default::default()
        };
        let mut o = ctx.run_ui(input, |ui| {
            let (r, resp) =
                ui.allocate_exact_size(egui::vec2(300.0, 300.0), egui::Sense::click_and_drag());
            let view = BrushView {
                surface: Some(Surface::new(height, 1.0)),
                camera: cam,
                rect: r,
                res: 101,
                extent: core.project.meta.extent,
                cooked: None,
                now: ui.input(|i| i.time),
            };
            state.input(core, node, &resp, &view);
            toolbar_overlay(ui, state, core, node, r);
        });
        o.textures_delta.clear();
    }
}

fn button(p: Pos2, down: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn a_press_on_the_toolbar_paints_nothing_and_esc_ends_the_press() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState::default();
    let ctx = egui::Context::default();
    run_screen(
        &ctx,
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        vec![vec![]],
    );
    let panel = crate::tool_ui::panel_rect(&ctx).expect("the toolbar was drawn");
    for spot in [
        panel.left_top() + egui::vec2(8.0, 8.0),
        panel.left_bottom() + egui::vec2(3.0, -2.0),
        Pos2::new(panel.right().min(300.0) - 3.0, panel.bottom() - 2.0),
    ] {
        let frames = vec![
            vec![egui::Event::PointerMoved(spot)],
            vec![button(spot, true)],
            vec![egui::Event::PointerMoved(spot + egui::vec2(2.0, 0.0))],
            vec![button(spot + egui::vec2(2.0, 0.0), false)],
            vec![],
        ];
        run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
        assert!(
            strokes_of(&core.project.graph, node).is_empty(),
            "a press at {spot:?} on the panel painted"
        );
    }
    assert!(!core.is_dirty());
    // Esc mid-stroke with the button still down, then dragging on and letting go: the
    // cancelled press paints nothing more.
    let a = Pos2::new(60.0, 250.0);
    let mut frames = vec![vec![egui::Event::PointerMoved(a)], vec![button(a, true)]];
    for k in 1..4 {
        frames.push(vec![egui::Event::PointerMoved(
            a + egui::vec2(10.0 * k as f32, 0.0),
        )]);
    }
    frames.push(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    for k in 4..10 {
        frames.push(vec![egui::Event::PointerMoved(
            a + egui::vec2(10.0 * k as f32, 0.0),
        )]);
    }
    frames.push(vec![button(a + egui::vec2(100.0, 0.0), false)]);
    frames.push(vec![]);
    run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert_eq!(core.status, "Stroke cancelled.");
    assert!(!core.is_dirty());
    // Below the panel a stroke paints as usual.
    let frames = vec![
        vec![egui::Event::PointerMoved(a)],
        vec![button(a, true)],
        vec![egui::Event::PointerMoved(a + egui::vec2(40.0, 0.0))],
        vec![button(a + egui::vec2(40.0, 0.0), false)],
        vec![],
    ];
    run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
    assert_eq!(strokes_of(&core.project.graph, node).len(), 1);
}

fn esc() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn esc_right_after_the_press_and_dragging_on_paints_nothing() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState::default();
    let ctx = egui::Context::default();
    run_screen(
        &ctx,
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        vec![vec![]],
    );
    // Press, Esc before the pointer moves, then drag on with the button still down and let
    // go: the cancelled press paints nothing, and does not start a new stroke either.
    let a = Pos2::new(60.0, 250.0);
    let mut frames = vec![
        vec![egui::Event::PointerMoved(a)],
        vec![button(a, true)],
        vec![esc()],
        vec![],
    ];
    for k in 1..8 {
        frames.push(vec![egui::Event::PointerMoved(
            a + egui::vec2(12.0 * k as f32, 0.0),
        )]);
    }
    frames.push(vec![button(a + egui::vec2(84.0, 0.0), false)]);
    frames.push(vec![]);
    run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert!(!state.painting());
    assert!(!core.is_dirty());
    // The next stroke paints as usual.
    let frames = vec![
        vec![egui::Event::PointerMoved(a)],
        vec![button(a, true)],
        vec![egui::Event::PointerMoved(a + egui::vec2(40.0, 0.0))],
        vec![button(a + egui::vec2(40.0, 0.0), false)],
        vec![],
    ];
    run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
    assert_eq!(strokes_of(&core.project.graph, node).len(), 1);
}

#[test]
fn choosing_another_node_mid_stroke_stops_the_brush() {
    use crate::tool_ui::stop_unselected;
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState::default();
    let mut paths = crate::path_ui::PathState::default();
    let mut shapes = crate::shapes_ui::ShapeState::default();
    let ctx = egui::Context::default();
    run_screen(
        &ctx,
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        vec![vec![]],
    );
    let a = Pos2::new(60.0, 250.0);
    let press = vec![
        vec![egui::Event::PointerMoved(a)],
        vec![button(a, true)],
        vec![egui::Event::PointerMoved(a + egui::vec2(30.0, 0.0))],
    ];
    run_screen(&ctx, &mut core, &mut state, node, &height, &cam, press);
    assert!(state.painting());
    // The Paint Mask is still selected: the stroke carries on.
    stop_unselected(
        &mut state,
        &mut paths,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        [true, false, false, false],
    );
    assert!(state.painting());
    // Another node is chosen: the stroke stops without being added.
    stop_unselected(
        &mut state,
        &mut paths,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        [false, false, false, false],
    );
    assert!(!state.painting());
    run_screen(
        &ctx,
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        vec![vec![button(a + egui::vec2(30.0, 0.0), false)], vec![]],
    );
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert!(!core.is_dirty());
}

#[test]
fn opening_another_project_drops_the_stroke_under_way() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState {
        tool: StrokeMode::Erase,
        ..Default::default()
    };
    // Start a stroke and keep the button down.
    let path: Vec<[f32; 2]> = (0..6).map(|i| [0.2 + i as f32 * 0.05, 0.5]).collect();
    let g = Gesture {
        path: &path,
        modifiers: egui::Modifiers::NONE,
        escape_at: None,
    };
    drag_through(&mut core, &mut state, node, &height, &cam, &g, None);
    state.live.sent(0.0);
    let mut other = tir_project::Project::new("Other");
    other.meta.extent = Extent::square(2000.0);
    other.graph = core.project.graph.clone();
    core.load_project(other);
    core.selected = Some(node);
    let o = drag_through(&mut core, &mut state, node, &height, &cam, &g, None);
    assert!(o[0].ended && o[0].full_cook, "{:?}", o[0]);
    assert_eq!(state.tool, StrokeMode::Erase, "the tool is kept");
    assert_eq!(state.load, core.load_count);
}

#[test]
fn a_locked_paint_mask_refuses_strokes() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    core.apply(Action::SetLocked {
        node,
        old: false,
        new: true,
    });
    core.mark_saved();
    let depth = core.project.history.undo_depth();
    let mut state = PaintState::default();
    drag(
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        [0.2, 0.5],
        [0.8, 0.5],
        egui::Modifiers::NONE,
        None,
    );
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert_eq!(core.status, crate::LOCKED);
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    // The edit itself is refused too, whoever sends it.
    core.apply(Action::AddStroke {
        node,
        stroke: brush_of(&core, node, StrokeMode::Paint),
    });
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert!(!core.is_dirty());
}

#[test]
fn a_frozen_paint_mask_refuses_a_stroke_as_it_starts() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    core.apply(Action::SetFrozen {
        node,
        old: false,
        new: true,
    });
    core.mark_saved();
    let depth = core.project.history.undo_depth();
    let mut state = PaintState::default();
    let outcomes = drag(
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        [0.2, 0.5],
        [0.8, 0.5],
        egui::Modifiers::NONE,
        None,
    );
    assert!(outcomes.iter().all(|o| !o.started), "no stroke starts");
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert_eq!(core.status, crate::FROZEN);
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
}

#[test]
fn selecting_takes_up_the_brush_in_advanced_and_an_explicit_paint_entry_in_every_mode() {
    for (mode, on_select) in [
        (Mode::Learning, false),
        (Mode::Standard, false),
        (Mode::Advanced, true),
    ] {
        let (mut core, node, _, _) = setup(mode);
        assert_eq!(brush_node(&core).is_some(), on_select, "{mode:?}");
        // Paint this… works in every mode and leaves the mode alone.
        start(&mut core, &mut PaintState::default(), node);
        assert_eq!(brush_node(&core), Some(node), "{mode:?}");
        assert_eq!(core.mode, mode);
        core.selected = None;
        assert_eq!(brush_node(&core), None, "only while it is selected");
        // Selecting something else ends the entry; coming back needs Paint again outside
        // Advanced.
        let mut palette = crate::palette::PaletteState::default();
        crate::palette::follow(&mut core, &mut palette);
        core.selected = Some(node);
        assert_eq!(brush_node(&core).is_some(), on_select, "{mode:?}");
    }
}

#[test]
fn a_deleted_paint_masks_brush_is_dropped_from_the_project() {
    let (mut core, node, _, _) = setup(Mode::Advanced);
    let other = core
        .add_node(PAINT_MASK, [0.0, 300.0])
        .expect("a paint mask");
    let brush = BrushSettings {
        radius_m: 300.0,
        ..Default::default()
    };
    set_brush_settings(&mut core, node, brush);
    set_brush_settings(&mut core, other, brush);
    assert_eq!(core.project.meta.brushes.len(), 2);
    core.remove_node(node);
    // The next brush change tidies up the entry of the node that is gone.
    let wider = BrushSettings {
        radius_m: 400.0,
        ..brush
    };
    set_brush_settings(&mut core, other, wider);
    assert_eq!(
        core.project.meta.brushes.keys().collect::<Vec<_>>(),
        [&other.0.to_string()]
    );
}

#[test]
fn the_brush_is_saved_with_the_view_but_is_no_undo_step() {
    let (mut core, node, _, _) = setup(Mode::Advanced);
    let cook_rev = core.cook_rev;
    let depth = core.project.history.undo_depth();
    let brush = BrushSettings {
        radius_m: 300.0,
        strength: 0.5,
        hardness: 0.1,
        falloff: Falloff::Sharp,
    };
    // The brush it already has: nothing to save.
    set_brush_settings(&mut core, node, BrushSettings::default());
    assert!(!core.is_dirty());
    assert!(core.project.meta.brushes.is_empty());
    set_brush_settings(&mut core, node, brush);
    assert_eq!(core.project.history.undo_depth(), depth, "not an undo step");
    assert!(
        core.is_dirty(),
        "it is written to project.toml, so it is unsaved"
    );
    assert_eq!(core.cook_rev, cook_rev);
    core.mark_saved();
    set_brush_settings(&mut core, node, brush);
    assert!(!core.is_dirty(), "the same brush again is no change");
    let s = brush_of(&core, node, StrokeMode::Erase);
    assert_eq!(
        (s.radius_m, s.strength, s.falloff),
        (300.0, 0.5, Falloff::Sharp)
    );
    // Saved with the project's view settings, by node.
    let dir = tempfile::tempdir().unwrap();
    core.project.save(dir.path()).unwrap();
    let toml = std::fs::read_to_string(dir.path().join("project.toml")).unwrap();
    assert!(toml.contains(&format!("[brushes.{}]", node.0)), "{toml}");
    let back = tir_project::Project::load(dir.path()).unwrap();
    assert_eq!(back.meta.brushes, core.project.meta.brushes);
    assert!(
        !std::fs::read_to_string(dir.path().join("graph.toml"))
            .unwrap()
            .contains("radius_m"),
        "no brush in the graph"
    );
    // The layer colour labels the mask: an undo step, but it recooks nothing.
    core.set_param(node, "colour", ParamValue::Enum("Blue".into()));
    assert_eq!(
        core.cook_rev, cook_rev,
        "display-only settings recook nothing"
    );
    assert!(core.is_dirty());
    assert_eq!(
        overlay_colour(&core.project.graph, node),
        [60.0 / 255.0, 140.0 / 255.0, 240.0 / 255.0]
    );
    core.undo();
    assert_eq!(core.cook_rev, cook_rev, "nor does undoing one");
}

#[test]
fn holding_shift_while_painting_erases_as_its_own_undo_step() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState::default();
    let depth = core.project.history.undo_depth();
    for m in [egui::Modifiers::NONE, egui::Modifiers::SHIFT] {
        drag(
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            [0.2, 0.5],
            [0.8, 0.5],
            m,
            None,
        );
    }
    let strokes = strokes_of(&core.project.graph, node);
    let modes: Vec<StrokeMode> = strokes.0.iter().map(|s| s.mode).collect();
    assert_eq!(modes, [StrokeMode::Paint, StrokeMode::Erase]);
    assert_eq!(core.project.history.undo_depth(), depth + 2, "a step each");
    // Shift only turns Paint into Erase; the chosen tool stays Paint.
    assert_eq!(state.tool, StrokeMode::Paint);
    assert_eq!(state.tool_now(true), StrokeMode::Erase);
    state.tool = StrokeMode::Smooth;
    assert_eq!(state.tool_now(true), StrokeMode::Smooth);
    // Undo takes back the erase alone.
    core.undo();
    assert_eq!(strokes_of(&core.project.graph, node).len(), 1);
}

#[test]
fn esc_with_no_stroke_under_way_puts_the_brush_away() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState::default();
    let ctx = egui::Context::default();
    run_screen(
        &ctx,
        &mut core,
        &mut state,
        node,
        &height,
        &cam,
        vec![vec![], vec![esc()], vec![]],
    );
    assert_eq!(core.tool_put_away, Some(node));
    assert_eq!(brush_node(&core), None);
    assert_eq!(core.status, STOPPED_PAINTING);
    assert!(!core.is_dirty());
    // Paint this… takes it up again.
    start(&mut core, &mut state, node);
    assert_eq!(brush_node(&core), Some(node));
}

#[test]
fn paint_this_selects_the_mask_and_takes_up_the_brush_in_every_mode() {
    for mode in [Mode::Learning, Mode::Standard, Mode::Advanced] {
        let (mut core, node, _, _) = setup(mode);
        core.selected = None;
        let mut state = PaintState {
            tool: StrokeMode::Smooth,
            ..Default::default()
        };
        start(&mut core, &mut state, node);
        assert_eq!(core.mode, mode, "the mode is left alone");
        assert_eq!(brush_node(&core), Some(node), "{mode:?}");
        assert_eq!(state.tool, StrokeMode::Paint);
        assert!(core.status.starts_with("Painting"), "{}", core.status);
        assert!(!core.is_dirty(), "no undo step, nothing unsaved");
        // Another kind of node is left alone.
        let plane = *core.project.graph.nodes.keys().next().unwrap();
        core.selected = None;
        start(&mut core, &mut state, plane);
        assert_eq!(core.selected, None);
    }
}

#[test]
fn clear_wipes_the_layer_as_one_undo_step_and_respects_a_lock() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut state = PaintState::default();
    clear_strokes(&mut core, node);
    assert_eq!(core.status, "There is nothing painted to clear.");
    for (from, to) in [([0.2, 0.5], [0.8, 0.5]), ([0.5, 0.2], [0.5, 0.8])] {
        drag(
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            from,
            to,
            egui::Modifiers::NONE,
            None,
        );
    }
    let before = strokes_of(&core.project.graph, node).len();
    assert_eq!(before, 2);
    core.apply(tir_core::Action::SetLocked {
        node,
        old: false,
        new: true,
    });
    clear_strokes(&mut core, node);
    assert_eq!(
        strokes_of(&core.project.graph, node).len(),
        before,
        "locked"
    );
    core.undo();
    let depth = core.project.history.undo_depth();
    clear_strokes(&mut core, node);
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
    core.undo();
    assert_eq!(strokes_of(&core.project.graph, node).len(), before);
}

#[test]
fn over_a_wired_base_a_stroke_waits_for_the_cook_and_starts_from_it() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let plane = *core.project.graph.nodes.keys().next().unwrap();
    core.apply(tir_core::Action::Connect {
        wire: tir_core::Wire {
            from: tir_core::PinRef {
                node: plane,
                pin: 0,
            },
            to: tir_core::PinRef { node, pin: 0 },
        },
    });
    assert!(has_base(&core.project.graph, node));
    let mut state = PaintState::default();
    let across = |core: &mut Core, state: &mut PaintState, cooked: Option<Arc<Field>>| {
        drag(
            core,
            state,
            node,
            &height,
            &cam,
            [0.2, 0.5],
            [0.8, 0.5],
            egui::Modifiers::NONE,
            cooked,
        );
    };
    // Nothing cooked yet: no stroke, and the student is told why.
    across(&mut core, &mut state, None);
    assert!(strokes_of(&core.project.graph, node).is_empty());
    assert_eq!(core.status, MASK_COOKING);
    // With the node's cooked mask (half grey from its Base), the stroke paints over it.
    let extent = core.project.meta.extent;
    let grey = Arc::new(Field::from_fn(101, 101, extent, |_, _| 0.5));
    across(&mut core, &mut state, Some(grey));
    assert_eq!(strokes_of(&core.project.graph, node).len(), 1);
    let shown = state.shown(node).expect("the mask after the stroke");
    assert_eq!(shown.sample_world(1000.0, 1000.0), 1.0, "painted");
    assert_eq!(shown.sample_world(1000.0, 30.0), 0.5, "the base, untouched");
    // A newer cook of the node (its Base changed) replaces the kept mask between strokes.
    let newer = Arc::new(Field::from_fn(101, 101, extent, |_, _| 0.25));
    state.sync(&core, node, 101, extent, Some(newer.clone()));
    assert!(std::ptr::eq(state.shown(node).unwrap(), &*newer));
}

#[test]
fn the_clear_question_belongs_to_the_layer_it_was_asked_on() {
    let (mut core, a, _, _) = setup(Mode::Advanced);
    let b = core.add_node(PAINT_MASK, [0.0, 400.0]).unwrap();
    let mut state = PaintState::default();
    let ctx = egui::Context::default();
    let draw = |core: &mut Core, state: &mut PaintState, node: NodeId| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            toolbar(ui, state, core, node);
        });
        out.textures_delta.clear();
    };
    state.confirm_clear = Some(a);
    draw(&mut core, &mut state, a);
    assert_eq!(
        state.confirm_clear,
        Some(a),
        "still asking on its own layer"
    );
    draw(&mut core, &mut state, b);
    assert_eq!(state.confirm_clear, None, "not carried to another layer");
    // Taking up another layer's brush also forgets it.
    state.confirm_clear = Some(a);
    start(&mut core, &mut state, b);
    assert_eq!(state.confirm_clear, None);
}
