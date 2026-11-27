//! Tests of this module.

use super::*;
use crate::Mode;
use crate::paint_ui::PaintState;
use crate::palette::{self, PaletteState, Tool};
use tir_core::{Extent, Field};
use tir_viewport::{Camera, Surface};

/// The ground the tests sculpt: 100 m at the west edge, rising 0.05 m every metre east.
fn ground_height(x_m: f32) -> f32 {
    100.0 + 0.05 * x_m
}

/// A project with a Plane and a Sculpt node (selected), seen top-down over an 8 km map, with
/// a sloping height field to pick against. Nothing unsaved.
fn setup(mode: Mode) -> (Core, NodeId, Field, Camera) {
    let reg = tir_nodes::shared_registry();
    let mut p = tir_project::Project::new("Sculpt");
    p.meta.extent = Extent::square(8000.0);
    let mut core = Core::new(p, reg, mode);
    core.add_node("plane", [0.0, 0.0]).unwrap();
    let node = core.add_node(SCULPT, [0.0, 200.0]).unwrap();
    core.selected = Some(node);
    core.mark_saved();
    let extent = core.project.meta.extent;
    let cell = extent.size_m[0] / 128.0;
    let height = Field::from_fn(128, 128, extent, |x, _| {
        ground_height(extent.origin_m[0] + (x as f32 + 0.5) * cell)
    });
    let mut cam = Camera::for_extent(8000.0);
    cam.two_d = true;
    (core, node, height, cam)
}

/// A pointer gesture over the viewport: press at the first world point, move through the rest
/// one frame each, let go at the last.
struct Gesture {
    path: Vec<[f32; 2]>,
    modifiers: egui::Modifiers,
    /// Press Esc on reaching this point of the path.
    escape_at: Option<usize>,
}

fn gesture(path: Vec<[f32; 2]>) -> Gesture {
    Gesture {
        path,
        modifiers: egui::Modifiers::NONE,
        escape_at: None,
    }
}

/// A drag from `from` to `to` in a dozen steps.
fn line(from: [f32; 2], to: [f32; 2]) -> Vec<[f32; 2]> {
    (0..12)
        .map(|i| {
            let t = i as f32 / 11.0;
            [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ]
        })
        .collect()
}

/// Run `g` and the editor every frame, as the app does. Returns every outcome.
fn run(
    core: &mut Core,
    state: &mut SculptState,
    node: NodeId,
    height: &Field,
    cam: &Camera,
    g: &Gesture,
) -> Vec<SculptOutcome> {
    let ctx = egui::Context::default();
    let mut outcomes = vec![];
    let mut rect = Rect::NOTHING;
    let n = g.path.len();
    let m = g.modifiers;
    let extent = core.project.meta.extent;
    for i in 0..n + 4 {
        let view = PathView {
            surface: Some(Surface::new(height, 1.0)),
            camera: cam,
            rect,
            extent,
            now: 0.0,
        };
        let at = |k: usize| view.screen(g.path[k.min(n - 1)]).expect("on screen");
        let mut events = match i {
            0 => vec![egui::Event::ModifiersChanged(m)],
            1 => vec![egui::Event::PointerMoved(at(0))],
            2 => vec![egui::Event::PointerButton {
                pos: at(0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: m,
            }],
            i if i < n + 2 => vec![egui::Event::PointerMoved(at(i - 2))],
            i if i == n + 2 => vec![egui::Event::PointerButton {
                pos: at(n - 1),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: m,
            }],
            _ => vec![],
        };
        if g.escape_at.is_some_and(|k| i == k + 2) {
            events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: m,
            });
        }
        let input = egui::RawInput {
            time: Some(i as f64 * 0.2),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let (r, resp) =
                ui.allocate_exact_size(egui::vec2(300.0, 300.0), egui::Sense::click_and_drag());
            rect = r;
            let view = PathView {
                surface: Some(Surface::new(height, 1.0)),
                camera: cam,
                rect: r,
                extent,
                now: i as f64 * 0.2,
            };
            outcomes.push(state.input(core, node, &resp, &view));
        });
        out.textures_delta.clear();
    }
    outcomes
}

/// The stroke `g` draws with `tool` on a fresh project: the node's strokes after it.
fn stroke_with(tool: SculptTool, g: &Gesture) -> SculptList {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = SculptState::default();
    st.brush.tool = tool;
    run(&mut core, &mut st, node, &height, &cam, g);
    sculpts_of(&core.project.graph, node)
}

#[test]
fn a_stroke_is_one_undo_step_and_undo_restores_the_list() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = SculptState::default();
    let before = sculpts_of(&core.project.graph, node);
    let depth = core.project.history.undo_depth();
    let g = gesture(line([2000.0, 4000.0], [6000.0, 4000.0]));
    let outs = run(&mut core, &mut st, node, &height, &cam, &g);
    assert!(
        outs.iter().any(|o| o.live_cook),
        "quick cooks while the stroke is drawn"
    );
    assert!(outs.iter().any(|o| o.full_cook), "and the full cook after");
    assert!(!st.painting());
    let list = sculpts_of(&core.project.graph, node);
    assert_eq!(list.len(), 1);
    let s = &list.0[0];
    assert_eq!(s.tool, SculptTool::Raise);
    assert_eq!(s.radius_m, tir_core::sculpt::DEFAULT_RADIUS_M);
    assert_eq!(s.hardness, tir_core::sculpt::DEFAULT_HARDNESS);
    assert!(s.points.len() > 2, "{:?}", s.points);
    assert!((s.points[0][0] - 2000.0).abs() < 60.0, "{:?}", s.points[0]);
    assert!((s.points.last().unwrap()[0] - 6000.0).abs() < 60.0);
    assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
    core.undo();
    assert_eq!(sculpts_of(&core.project.graph, node), before);
    assert_eq!(core.project.history.undo_depth(), depth);
}

#[test]
fn the_live_graph_holds_the_stroke_so_far_and_nothing_reaches_the_project_before_release() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = SculptState::default();
    // Press and drag, but never let go.
    let g = gesture(line([2000.0, 4000.0], [6000.0, 4000.0]));
    let depth = core.project.history.undo_depth();
    let ctx = egui::Context::default();
    let extent = core.project.meta.extent;
    let mut rect = Rect::NOTHING;
    for i in 0..6 {
        let view = PathView {
            surface: Some(Surface::new(&height, 1.0)),
            camera: &cam,
            rect,
            extent,
            now: 0.0,
        };
        let p = |k: usize| view.screen(g.path[k]).unwrap();
        let events = match i {
            0 => vec![],
            1 => vec![egui::Event::PointerMoved(p(0))],
            2 => vec![egui::Event::PointerButton {
                pos: p(0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            k => vec![egui::Event::PointerMoved(p(k))],
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0))),
            events,
            ..Default::default()
        };
        let mut o = ctx.run_ui(input, |ui| {
            let (r, resp) =
                ui.allocate_exact_size(egui::vec2(300.0, 300.0), egui::Sense::click_and_drag());
            rect = r;
            let view = PathView {
                surface: Some(Surface::new(&height, 1.0)),
                camera: &cam,
                rect: r,
                extent,
                now: 0.0,
            };
            st.input(&mut core, node, &resp, &view);
        });
        o.textures_delta.clear();
    }
    assert!(st.painting());
    assert!(sculpts_of(&core.project.graph, node).is_empty());
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    let g = st.live_graph(&core).expect("a live graph");
    let live = sculpts_of(&g, node);
    assert_eq!(live.len(), 1);
    assert!(live.0[0].points.len() >= 2);
}

#[test]
fn esc_cancels_the_stroke() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = SculptState::default();
    let depth = core.project.history.undo_depth();
    let mut g = gesture(line([2000.0, 4000.0], [6000.0, 4000.0]));
    g.escape_at = Some(6);
    let outs = run(&mut core, &mut st, node, &height, &cam, &g);
    assert!(outs.iter().any(|o| o.ended));
    assert!(!st.painting());
    assert!(sculpts_of(&core.project.graph, node).is_empty());
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    assert_eq!(core.status, "Stroke cancelled.");
    assert_eq!(sculpt_node(&core), Some(node), "the editor stays out");
}

#[test]
fn flatten_takes_the_ground_level_under_the_press() {
    let at = [2000.0, 4000.0];
    let list = stroke_with(SculptTool::Flatten, &gesture(line(at, [6000.0, 4000.0])));
    let s = &list.0[0];
    assert_eq!(s.tool, SculptTool::Flatten);
    // A cell of the test ground is 62.5 m, about 3 m of rise.
    assert!(
        (s.level_m - ground_height(s.points[0][0])).abs() < 4.0,
        "{} vs {}",
        s.level_m,
        ground_height(at[0])
    );
    // A still press is a dab of the same level.
    let dab = stroke_with(SculptTool::Flatten, &gesture(vec![at]));
    assert_eq!(dab.0[0].points.len(), 1);
    assert!((dab.0[0].level_m - ground_height(at[0])).abs() < 4.0);
}

#[test]
fn ctrl_swaps_raise_and_lower_and_shift_makes_it_smooth() {
    let ctrl = |m: egui::Modifiers, path| Gesture {
        modifiers: m,
        ..gesture(path)
    };
    let at = vec![[4000.0, 4000.0]];
    for (tool, m, want) in [
        (SculptTool::Raise, egui::Modifiers::CTRL, SculptTool::Lower),
        (
            SculptTool::Lower,
            egui::Modifiers::COMMAND,
            SculptTool::Raise,
        ),
        (
            SculptTool::Flatten,
            egui::Modifiers::CTRL,
            SculptTool::Flatten,
        ),
        (
            SculptTool::Raise,
            egui::Modifiers::SHIFT,
            SculptTool::Smooth,
        ),
        (SculptTool::Push, egui::Modifiers::SHIFT, SculptTool::Smooth),
        (SculptTool::Lower, egui::Modifiers::NONE, SculptTool::Lower),
    ] {
        let list = stroke_with(tool, &ctrl(m, at.clone()));
        assert_eq!(list.len(), 1, "{tool:?} {m:?}");
        assert_eq!(list.0[0].tool, want, "{tool:?} with {m:?}");
    }
    // Only for that stroke: the brush keeps its tool.
    let mut st = SculptState::default();
    assert_eq!(st.brush_now(true, false).tool, SculptTool::Lower);
    st.brush.tool = SculptTool::Lower;
    assert_eq!(st.brush_now(false, true).tool, SculptTool::Smooth);
    assert_eq!(st.brush.tool, SculptTool::Lower);
}

#[test]
fn a_still_push_makes_no_step_and_a_dragged_one_does() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = SculptState::default();
    st.brush.tool = SculptTool::Push;
    let depth = core.project.history.undo_depth();
    let outs = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(vec![[4000.0, 4000.0]; 4]),
    );
    assert!(outs.iter().all(|o| !o.live_cook), "nothing to show");
    assert!(sculpts_of(&core.project.graph, node).is_empty());
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    assert_eq!(core.status, PUSH_NEEDS_A_DRAG);
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(line([3000.0, 4000.0], [4000.0, 4000.0])),
    );
    let list = sculpts_of(&core.project.graph, node);
    assert_eq!(list.len(), 1);
    assert_eq!(list.0[0].tool, SculptTool::Push);
    assert!(list.0[0].points.len() >= 2);
    assert_eq!(core.project.history.undo_depth(), depth + 1);
}

#[test]
fn the_editor_is_an_advanced_tool_for_the_selected_sculpt_node_outside_replay() {
    for (mode, on) in [
        (Mode::Learning, false),
        (Mode::Standard, false),
        (Mode::Advanced, true),
    ] {
        let (mut core, node, height, cam) = setup(mode);
        assert_eq!(sculpt_node(&core).is_some(), on, "{mode:?}");
        let plane = *core.project.graph.nodes.keys().next().unwrap();
        core.selected = Some(plane);
        assert_eq!(sculpt_node(&core), None, "another node selected");
        core.selected = None;
        assert_eq!(sculpt_node(&core), None, "nothing selected");
        core.selected = Some(node);
        core.replay = Some(crate::ReplayState {
            pos: 0,
            playing: false,
            speed: 1.0,
            last_tick: 0.0,
            graph: Graph::new(),
        });
        assert_eq!(sculpt_node(&core), None, "{mode:?} in Replay");
        core.replay = None;
        // The palette's tools are not there either outside Advanced mode.
        assert_eq!(
            Tool::Sculpt(SculptTool::Raise).offered(&core) && palette::shown(&core),
            on
        );
        let _ = (height, cam);
    }
}

/// Press `keys` (each with no modifier) in one frame and run the palette's keys.
fn press_keys(
    ctx: &egui::Context,
    core: &mut Core,
    sculpt: &mut SculptState,
    palette_state: &mut PaletteState,
    keys: &[egui::Key],
) {
    let events = keys
        .iter()
        .map(|k| egui::Event::Key {
            key: *k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
        .collect();
    let input = egui::RawInput {
        events,
        ..Default::default()
    };
    let mut paint = PaintState::default();
    let mut o = ctx.run_ui(input, |ui| {
        palette::begin_frame(ui.ctx(), core, &mut paint, sculpt, palette_state);
    });
    o.textures_delta.clear();
}

#[test]
fn brackets_change_the_radius_within_its_limits() {
    use egui::Key::{CloseBracket, OpenBracket};
    use tir_core::sculpt::{DEFAULT_RADIUS_M, MAX_RADIUS_M, MIN_RADIUS_M};
    let (mut core, _, _, _) = setup(Mode::Advanced);
    let (mut st, mut pal) = (SculptState::default(), PaletteState::default());
    let ctx = egui::Context::default();
    let depth = core.project.history.undo_depth();
    press_keys(&ctx, &mut core, &mut st, &mut pal, &[CloseBracket]);
    assert_eq!(
        st.brush.radius_m,
        (DEFAULT_RADIUS_M * palette::RADIUS_STEP).ceil()
    );
    assert_eq!(
        core.status,
        format!("Brush radius {:.0} m.", st.brush.radius_m)
    );
    press_keys(&ctx, &mut core, &mut st, &mut pal, &[OpenBracket]);
    assert_eq!(st.brush.radius_m, DEFAULT_RADIUS_M);
    for _ in 0..60 {
        press_keys(&ctx, &mut core, &mut st, &mut pal, &[CloseBracket]);
    }
    assert_eq!(st.brush.radius_m, MAX_RADIUS_M);
    assert!(core.status.contains("largest"), "{}", core.status);
    for _ in 0..60 {
        press_keys(&ctx, &mut core, &mut st, &mut pal, &[OpenBracket]);
    }
    assert_eq!(st.brush.radius_m, MIN_RADIUS_M);
    assert!(core.status.contains("smallest"), "{}", core.status);
    // The brush is not the graph's: no step, nothing unsaved.
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
}

#[test]
fn the_palette_offers_the_tools_only_for_a_sculpt_node_and_select_puts_the_editor_away() {
    let (mut core, node, _, _) = setup(Mode::Advanced);
    let plane = *core.project.graph.nodes.keys().next().unwrap();
    let (mut st, mut pal) = (SculptState::default(), PaletteState::default());
    let paint = PaintState::default();
    let ctx = egui::Context::default();
    let depth = core.project.history.undo_depth();
    let sculpt_tools: Vec<Tool> = SculptTool::ALL.into_iter().map(Tool::Sculpt).collect();
    // With the Sculpt node: Select and the five tools, the brush's tool lit.
    let offered: Vec<Tool> = Tool::ALL.into_iter().filter(|t| t.offered(&core)).collect();
    let mut want = vec![Tool::Select];
    want.extend(sculpt_tools.iter().copied());
    assert_eq!(offered, want);
    assert_eq!(
        palette::active_tool(&core, &paint, &st),
        Tool::Sculpt(SculptTool::Raise)
    );
    // Their keys choose them.
    for (k, t) in [
        (egui::Key::L, SculptTool::Lower),
        (egui::Key::M, SculptTool::Smooth),
        (egui::Key::F, SculptTool::Flatten),
        (egui::Key::U, SculptTool::Push),
        (egui::Key::R, SculptTool::Raise),
    ] {
        press_keys(&ctx, &mut core, &mut st, &mut pal, &[k]);
        assert_eq!(st.brush.tool, t, "{k:?}");
        assert_eq!(palette::active_tool(&core, &paint, &st), Tool::Sculpt(t));
    }
    // Select puts the editor away with the node still selected; a sculpt tool brings it back.
    press_keys(&ctx, &mut core, &mut st, &mut pal, &[egui::Key::V]);
    assert_eq!(core.selected, Some(node));
    assert_eq!(sculpt_node(&core), None);
    assert_eq!(palette::active_tool(&core, &paint, &st), Tool::Select);
    press_keys(&ctx, &mut core, &mut st, &mut pal, &[egui::Key::F]);
    assert_eq!(sculpt_node(&core), Some(node));
    assert_eq!(st.brush.tool, SculptTool::Flatten);
    // Another node: no sculpt tools, and their keys are left alone.
    core.selected = Some(plane);
    assert!(sculpt_tools.iter().all(|t| !t.offered(&core)));
    assert!(Tool::Paint.offered(&core));
    press_keys(&ctx, &mut core, &mut st, &mut pal, &[egui::Key::R]);
    assert_eq!(st.brush.tool, SculptTool::Flatten);
    assert_eq!(core.selected, Some(plane));
    // The strip's buttons: six with the Sculpt node, Select's button puts it away.
    core.selected = Some(node);
    let mut paint = PaintState::default();
    let mut drawn = palette::Drawn::default();
    let mut frame = |core: &mut Core, st: &mut SculptState, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(700.0, 700.0))),
            events,
            ..Default::default()
        };
        let mut o = ctx.run_ui(input, |ui| {
            let r = Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 600.0));
            drawn = palette::show(ui, r, core, &mut paint, st, &mut pal);
        });
        o.textures_delta.clear();
        drawn.clone()
    };
    let d = frame(&mut core, &mut st, vec![]);
    assert_eq!(d.tools.len(), 6);
    let at = d
        .tools
        .iter()
        .find(|b| b.0 == Tool::Select)
        .unwrap()
        .1
        .center();
    for e in [
        vec![egui::Event::PointerMoved(at)],
        vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        frame(&mut core, &mut st, e);
    }
    assert_eq!(sculpt_node(&core), None, "Select's button put it away");
    assert_eq!(
        core.project.history.undo_depth(),
        depth,
        "none of it is an edit"
    );
    assert!(!core.is_dirty());
}
