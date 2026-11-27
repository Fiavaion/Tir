//! Tests of this module.

use super::*;
use crate::Mode;
use tir_core::Extent;
use tir_viewport::{Camera, Surface};

/// The ground the tests stand shapes on: 100 m at the west edge, rising 0.05 m every metre
/// east.
fn ground_height(x_m: f32) -> f32 {
    100.0 + 0.05 * x_m
}

/// A project with a Plane and a Shapes node (selected), seen top-down over an 8 km map, with
/// a sloping height field to pick against.
fn setup(mode: Mode) -> (Core, NodeId, Field, Camera) {
    let reg = tir_nodes::shared_registry();
    let mut p = tir_project::Project::new("Shapes");
    p.meta.extent = Extent::square(8000.0);
    let mut core = Core::new(p, reg, mode);
    core.add_node("plane", [0.0, 0.0]).unwrap();
    let node = core.add_node(SHAPES, [0.0, 200.0]).unwrap();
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

/// A point of a gesture: a world point (metres), or a handle of shape `.0` of the node as it
/// is (nothing changes until the gesture ends) moved by a screen offset.
#[derive(Clone, Copy)]
enum At {
    W([f32; 2]),
    H(usize, Grip, egui::Vec2),
}

/// A pointer gesture over the viewport: press at the first point, move through the rest one
/// frame each, let go at the last.
struct Gesture {
    path: Vec<At>,
    modifiers: egui::Modifiers,
    /// Press Esc on reaching this point of the path.
    escape_at: Option<usize>,
}

fn gesture(path: Vec<At>) -> Gesture {
    Gesture {
        path,
        modifiers: egui::Modifiers::NONE,
        escape_at: None,
    }
}

fn click(at: [f32; 2]) -> Gesture {
    gesture(vec![At::W(at)])
}

fn alt(g: Gesture) -> Gesture {
    Gesture {
        modifiers: egui::Modifiers {
            alt: true,
            ..Default::default()
        },
        ..g
    }
}

/// A drag from `from` to `to` in a dozen steps.
fn line(from: [f32; 2], to: [f32; 2]) -> Vec<At> {
    (0..12)
        .map(|i| {
            let t = i as f32 / 11.0;
            At::W([
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ])
        })
        .collect()
}

/// A drag of handle `grip` of shape `i` to world point `to`.
fn handle_to(i: usize, grip: Grip, to: [f32; 2]) -> Vec<At> {
    let mut v = vec![At::H(i, grip, egui::Vec2::ZERO)];
    v.extend(line(to, to));
    v
}

/// Run `g` and the editor every frame, as the app does. Returns every outcome.
fn run(
    core: &mut Core,
    state: &mut ShapeState,
    node: NodeId,
    height: &Field,
    cam: &Camera,
    g: &Gesture,
) -> Vec<ShapeOutcome> {
    let ctx = egui::Context::default();
    let mut outcomes = vec![];
    let mut rect = Rect::NOTHING;
    let n = g.path.len();
    let m = g.modifiers;
    let extent = core.project.meta.extent;
    let list = shapes_of(&core.project.graph, node);
    for i in 0..n + 4 {
        let view = PathView {
            surface: Some(Surface::new(height, 1.0)),
            camera: cam,
            rect,
            extent,
            now: 0.0,
        };
        let at = |k: usize| match g.path[k.min(n - 1)] {
            At::W(w) => view.screen(w).expect("on screen"),
            At::H(s, grip, off) => {
                let (_, hs) = handles(&list.0[s], &view).expect("on screen");
                hs.into_iter().find(|(g, _)| *g == grip).expect("handle").1 + off
            }
        };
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
            time: Some(i as f64 * 0.05),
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
                now: i as f64 * 0.05,
            };
            outcomes.push(state.input(core, node, &resp, &view));
        });
        out.textures_delta.clear();
    }
    outcomes
}

fn near(a: [f32; 2], b: [f32; 2], tol: f32) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) < tol
}

/// One metre-scale pixel of the 8 km map on the 300-point view is about 27 m.
const PX_M: f32 = 60.0;

/// A Sphere added at the centre of the map, selected.
fn one_sphere(mode: Mode) -> (Core, NodeId, Field, Camera, ShapeState) {
    let (mut core, node, height, cam) = setup(mode);
    let mut st = ShapeState::default();
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &click([4000.0, 4000.0]),
    );
    assert_eq!(shapes_of(&core.project.graph, node).len(), 1);
    core.mark_saved();
    (core, node, height, cam, st)
}

fn shape0(core: &Core, node: NodeId) -> Shape {
    shapes_of(&core.project.graph, node).0[0]
}

#[test]
fn a_click_on_the_terrain_adds_a_shape_with_the_drop_defaults_as_one_step() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    assert_eq!(shapes_node(&core), Some(node));
    let mut st = ShapeState::default();
    let depth = core.project.history.undo_depth();
    let cook = core.cook_rev;
    let o = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &click([3000.0, 5000.0]),
    );
    assert!(
        o.iter().all(|o| !o.live_cook),
        "a click sends no quick cook"
    );
    let l = shapes_of(&core.project.graph, node);
    assert_eq!(l.len(), 1);
    let s = l.0[0];
    assert!(near(s.pos, [3000.0, 5000.0], PX_M), "{s:?}");
    assert_eq!(s.kind, ShapeKind::Sphere);
    assert_eq!((s.width_m, s.length_m), (2000.0, 2000.0));
    assert_eq!((s.height_m, s.edge_m, s.form), (600.0, 200.0, 0.3));
    assert_eq!(
        (s.mode, s.irregularity, s.turn_deg),
        (ShapeMode::Add, 0.2, 0.0)
    );
    assert_eq!(s.seed, 1);
    assert!(
        (s.foot_m - ground_height(s.pos[0])).abs() < 5.0,
        "the foot is the ground under the click: {} vs {}",
        s.foot_m,
        ground_height(s.pos[0])
    );
    assert_eq!(st.selected, Some(0));
    assert_eq!(core.project.history.undo_depth(), depth + 1);
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Add shape")
    );
    assert_eq!(core.cook_rev, cook + 1);
    // Another kind, somewhere else: its own seed, selected, one more step.
    st.kind = ShapeKind::Box;
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &click([6500.0, 1500.0]),
    );
    let l = shapes_of(&core.project.graph, node);
    assert_eq!(l.len(), 2);
    assert_eq!((l.0[1].kind, l.0[1].seed), (ShapeKind::Box, 2));
    assert_eq!(st.selected, Some(1));
    assert_eq!(core.project.history.undo_depth(), depth + 2);
    core.undo();
    assert_eq!(shapes_of(&core.project.graph, node).len(), 1);
    // A small map: a quarter of it across.
    assert_eq!(new_shape_size(Extent::square(2000.0)), 500.0);
    assert_eq!(new_shape_size(Extent::square(8000.0)), 2000.0);
}

#[test]
fn a_click_on_a_shape_selects_it_without_a_step() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    let depth = core.project.history.undo_depth();
    st.selected = None;
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &click([4300.0, 3800.0]),
    );
    assert_eq!(st.selected, Some(0));
    assert_eq!(
        shapes_of(&core.project.graph, node).len(),
        1,
        "nothing added"
    );
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
}

#[test]
fn dragging_a_shape_moves_it_as_one_step_with_quick_cooks_then_a_full_one() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    let before = shapes_of(&core.project.graph, node);
    let depth = core.project.history.undo_depth();
    let cook = core.cook_rev;
    let o = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(line([4200.0, 4000.0], [5200.0, 4500.0])),
    );
    assert!(o.iter().any(|o| o.live_cook), "quick cooks while dragging");
    assert_eq!(o.iter().filter(|o| o.ended).count(), 1);
    assert!(
        o.iter().any(|o| o.ended && o.full_cook),
        "the full cook follows"
    );
    let s = shape0(&core, node);
    assert!(near(s.pos, [5000.0, 4500.0], PX_M), "{s:?}");
    assert_eq!(s.foot_m, before.0[0].foot_m, "an Add shape's foot stays");
    assert_eq!((s.width_m, s.height_m), (2000.0, 600.0));
    assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Move shape")
    );
    assert_eq!(core.cook_rev, cook + 1, "one full cook, after letting go");
    assert!(!st.dragging());
    core.undo();
    assert_eq!(shapes_of(&core.project.graph, node), before);
}

#[test]
fn a_raise_lower_or_flatten_shape_takes_the_ground_with_it_when_moved() {
    for mode in [ShapeMode::Raise, ShapeMode::Lower, ShapeMode::Flatten] {
        let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
        let l = shapes_of(&core.project.graph, node);
        let s = Shape { mode, ..l.0[0] };
        assert!(commit(
            &mut core,
            node,
            "Set shape mode",
            with_shape_set(&l, 0, s)
        ));
        run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(line([4000.0, 4000.0], [5000.0, 4000.0])),
        );
        let m = shape0(&core, node);
        let moved = m.pos[0] - s.pos[0];
        assert!((moved - 1000.0).abs() < PX_M, "{m:?}");
        // The ground rises 0.05 m a metre east.
        assert!(
            (m.foot_m - (s.foot_m + 0.05 * moved)).abs() < 2.0,
            "{mode:?}: foot {} from {} over {moved} m",
            m.foot_m,
            s.foot_m
        );
    }
    // Read round the footprint, so the shape standing on the terrain never lifts its own
    // foot: a field with the shape already raised on it gives the same answer.
    let (_, _, flat, _) = setup(Mode::Advanced);
    let s = Shape {
        mode: ShapeMode::Raise,
        ..Shape::default_at(ShapeKind::Box, [4000.0, 4000.0], 300.0, 1)
    };
    let mut raised = flat.clone();
    let e = raised.extent;
    let cell = e.size_m[0] / raised.w as f32;
    for y in 0..raised.h {
        for x in 0..raised.w {
            let w = [(x as f32 + 0.5) * cell, (y as f32 + 0.5) * cell];
            if s.contains(w) {
                raised.data[(y * raised.w + x) as usize] += 900.0;
            }
        }
    }
    let to = Shape {
        pos: [4300.0, 4000.0],
        ..s
    };
    let a = foot_after_move(&flat, &s, &to);
    let b = foot_after_move(&raised, &s, &to);
    assert!((a - (300.0 + 0.05 * 300.0)).abs() < 1.0, "{a}");
    assert!((a - b).abs() < 1.0, "{a} vs {b}");
    assert_eq!(
        foot_after_move(&raised, &s, &s),
        300.0,
        "put back: no change"
    );
}

#[test]
fn each_size_handle_stretches_its_own_axis_about_the_centre() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    let s = shape0(&core, node);
    // Turn 0: the length points north, the width east.
    assert!(near(
        s.world([1000.0, 0.0]),
        [s.pos[0], s.pos[1] + 1000.0],
        0.1
    ));
    let depth = core.project.history.undo_depth();
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(handle_to(0, Grip::Length, [s.pos[0], s.pos[1] + 1600.0])),
    );
    let a = shape0(&core, node);
    assert!((a.length_m - 3200.0).abs() < 2.0 * PX_M, "{a:?}");
    assert_eq!((a.width_m, a.pos), (2000.0, s.pos), "only the length");
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Resize shape")
    );
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(handle_to(0, Grip::Width, [s.pos[0] + 500.0, s.pos[1]])),
    );
    let b = shape0(&core, node);
    assert!((b.width_m - 1000.0).abs() < 2.0 * PX_M, "{b:?}");
    assert_eq!((b.length_m, b.pos), (a.length_m, s.pos), "only the width");
    assert_eq!(
        core.project.history.undo_depth(),
        depth + 2,
        "one step each"
    );
    core.undo();
    assert_eq!(shape0(&core, node), a);
    core.undo();
    assert_eq!(shape0(&core, node), s);
}

#[test]
fn the_height_handle_raises_up_and_lowers_down() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    let depth = core.project.history.undo_depth();
    let up = vec![
        At::H(0, Grip::Height, egui::Vec2::ZERO),
        At::H(0, Grip::Height, egui::vec2(0.0, -20.0)),
        At::H(0, Grip::Height, egui::vec2(0.0, -40.0)),
    ];
    run(&mut core, &mut st, node, &height, &cam, &gesture(up));
    let a = shape0(&core, node);
    // Some 25 m a point at this zoom: 40 points up is about 1000 m more.
    assert!(a.height_m > 1000.0 && a.height_m < 4000.0, "{a:?}");
    assert_eq!(a.height_m, a.height_m.round(), "to the metre");
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Change shape height")
    );
    let down = vec![
        At::H(0, Grip::Height, egui::Vec2::ZERO),
        At::H(0, Grip::Height, egui::vec2(0.0, 60.0)),
        At::H(0, Grip::Height, egui::vec2(0.0, 120.0)),
    ];
    run(&mut core, &mut st, node, &height, &cam, &gesture(down));
    let b = shape0(&core, node);
    assert!(b.height_m < 0.0, "far enough down it digs in: {b:?}");
    assert_eq!(core.project.history.undo_depth(), depth + 2);
    core.undo();
    core.undo();
    assert_eq!(shape0(&core, node).height_m, 600.0);
}

#[test]
fn the_turn_handle_swings_the_length_round_the_centre() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    let s = shape0(&core, node);
    // From north of the centre round to the east: a quarter turn clockwise.
    let mut g = vec![At::H(0, Grip::Turn, egui::Vec2::ZERO)];
    for k in 1..=8 {
        let t = std::f32::consts::FRAC_PI_2 * k as f32 / 8.0;
        g.push(At::W([
            s.pos[0] + 1500.0 * t.sin(),
            s.pos[1] + 1500.0 * t.cos(),
        ]));
    }
    run(&mut core, &mut st, node, &height, &cam, &gesture(g));
    let a = shape0(&core, node);
    assert!((a.turn_deg - 90.0).abs() < 4.0, "{a:?}");
    assert_eq!((a.pos, a.length_m), (s.pos, s.length_m));
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Turn shape")
    );
    core.undo();
    assert_eq!(shape0(&core, node), s);
    assert_eq!(bearing(0.0, 1.0), 0.0);
    assert_eq!(bearing(1.0, 0.0), 90.0);
    assert_eq!(bearing(-1.0, 0.0), 270.0);
}

#[test]
fn alt_click_deletes_a_shape_as_one_step_and_alt_drag_does_not() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &click([1500.0, 1500.0]),
    );
    let two = shapes_of(&core.project.graph, node);
    assert_eq!(two.len(), 2);
    let depth = core.project.history.undo_depth();
    // Alt + drag (orbiting) from a shape changes nothing.
    let o = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &alt(gesture(line([4000.0, 4000.0], [4500.0, 4500.0]))),
    );
    assert!(o.iter().all(|o| !o.live_cook));
    // Alt + click on bare terrain does nothing.
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &alt(click([7000.0, 7000.0])),
    );
    assert_eq!(shapes_of(&core.project.graph, node), two);
    assert_eq!(core.project.history.undo_depth(), depth);
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &alt(click([4000.0, 4000.0])),
    );
    let l = shapes_of(&core.project.graph, node);
    assert_eq!(l.len(), 1);
    assert_eq!(l.0[0], two.0[1], "the other one is left");
    assert_eq!(st.selected, Some(0), "the selection follows it");
    assert_eq!(core.project.history.undo_depth(), depth + 1);
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Delete shape")
    );
    core.undo();
    assert_eq!(shapes_of(&core.project.graph, node), two);
}

#[test]
fn esc_cancels_a_drag_and_a_drag_back_to_the_start_leaves_no_step() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    let saved = core.project.graph.clone();
    let esc = Gesture {
        escape_at: Some(8),
        ..gesture(line([4000.0, 4000.0], [5000.0, 5000.0]))
    };
    let o = run(&mut core, &mut st, node, &height, &cam, &esc);
    let first_live = o.iter().position(|o| o.live_cook).expect("a quick cook");
    let end = o.iter().position(|o| o.ended).expect("cancelled");
    assert!(first_live < end && o[end].full_cook);
    assert_eq!(core.status, "Change cancelled.");
    assert_eq!(core.project.graph, saved);
    assert!(!core.is_dirty());
    assert!(st.live_graph(&core).is_none());
    // Every grip dragged out and back to the very pixel it began on: no step.
    let depth = core.project.history.undo_depth();
    let mut body = line([4000.0, 4000.0], [4800.0, 4600.0]);
    body.extend(line([4800.0, 4600.0], [4000.0, 4000.0]));
    let off = |v: egui::Vec2| {
        vec![
            At::H(0, Grip::Height, egui::Vec2::ZERO),
            At::H(0, Grip::Height, v),
            At::H(0, Grip::Height, egui::Vec2::ZERO),
        ]
    };
    let back = |g: Grip| {
        vec![
            At::H(0, g, egui::Vec2::ZERO),
            At::H(0, g, egui::vec2(30.0, -25.0)),
            At::H(0, g, egui::Vec2::ZERO),
        ]
    };
    for g in [
        body,
        off(egui::vec2(0.0, -50.0)),
        back(Grip::Length),
        back(Grip::Width),
        back(Grip::Turn),
    ] {
        let o = run(&mut core, &mut st, node, &height, &cam, &gesture(g));
        assert!(o.iter().any(|o| o.ended));
        assert_eq!(core.project.graph, saved);
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty());
    }
    // The quick cook's graph has the shape where it is dragged to.
    let start = shapes_of(&saved, node);
    let moved = with_shape_set(
        &start,
        0,
        Shape {
            pos: [111.0, 222.0],
            ..start.0[0]
        },
    );
    let st2 = ShapeState {
        drag: Some(Drag {
            node,
            start: start.clone(),
            list: moved,
            at: 0,
            grip: Grip::Body,
            from: [0.0, 0.0],
            press_y: 0.0,
            metres_per_px: 1.0,
            ground: None,
        }),
        ..Default::default()
    };
    let g = st2.live_graph(&core).unwrap();
    assert_eq!(shapes_of(&g, node).0[0].pos, [111.0, 222.0]);
    assert_eq!(st2.shown(&core, node).0[0].pos, [111.0, 222.0]);
}

#[test]
fn a_locked_shapes_node_refuses_every_edit() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    core.apply(Action::SetLocked {
        node,
        old: false,
        new: true,
    });
    core.mark_saved();
    let before = shapes_of(&core.project.graph, node);
    let depth = core.project.history.undo_depth();
    for g in [
        click([1500.0, 1500.0]),
        gesture(line([4000.0, 4000.0], [5000.0, 5000.0])),
        alt(click([4000.0, 4000.0])),
    ] {
        core.status.clear();
        let o = run(&mut core, &mut st, node, &height, &cam, &g);
        assert!(o.iter().all(|o| !o.live_cook));
        assert_eq!(core.status, crate::LOCKED);
    }
    assert_eq!(shapes_of(&core.project.graph, node), before);
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
}

#[test]
fn an_undo_mid_drag_cancels_the_drag() {
    let (mut core, node, height, cam, mut st) = one_sphere(Mode::Advanced);
    let current = shapes_of(&core.project.graph, node);
    st.drag = Some(Drag {
        node,
        start: current.clone(),
        list: current.clone(),
        at: 0,
        grip: Grip::Body,
        from: [0.0, 0.0],
        press_y: 0.0,
        metres_per_px: 1.0,
        ground: None,
    });
    st.press = Some(Press {
        pos: Pos2::ZERO,
        hit: Some((0, Grip::Body)),
        alt: false,
        moved: true,
    });
    core.undo();
    let o = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &click([1000.0, 1000.0]),
    );
    assert!(o[0].ended);
    assert!(
        core.status.starts_with("Change cancelled"),
        "{}",
        core.status
    );
    assert!(!st.dragging());
}

#[test]
fn the_editor_is_an_advanced_tool_for_the_selected_shapes_node_outside_replay() {
    for (mode, on) in [
        (Mode::Learning, false),
        (Mode::Standard, false),
        (Mode::Advanced, true),
    ] {
        let (mut core, node, _, _) = setup(mode);
        assert_eq!(shapes_node(&core).is_some(), on, "{mode:?}");
        let plane = *core.project.graph.nodes.keys().next().unwrap();
        core.selected = Some(plane);
        assert_eq!(shapes_node(&core), None, "another node selected");
        core.selected = None;
        assert_eq!(shapes_node(&core), None, "nothing selected");
        core.selected = Some(node);
        core.replay = Some(crate::ReplayState {
            pos: 0,
            playing: false,
            speed: 1.0,
            last_tick: 0.0,
            graph: Graph::new(),
        });
        assert_eq!(shapes_node(&core), None, "{mode:?} in Replay");
    }
}

#[test]
fn the_app_shows_quick_cooks_while_a_shape_is_dragged_and_stops_it_when_unselected() {
    use crate::tool_ui::{stop_unselected, take_cook_result};
    let (core, node, _, _, mut st) = one_sphere(Mode::Advanced);
    let mut paint = crate::paint_ui::PaintState::default();
    let mut paths = crate::path_ui::PathState::default();
    assert!(!take_cook_result(
        &mut paint,
        &mut paths,
        &mut st,
        &mut crate::sculpt_ui::SculptState::default(),
        5,
        5,
        true
    ));
    let current = shapes_of(&core.project.graph, node);
    st.drag = Some(Drag {
        node,
        start: current.clone(),
        list: current,
        at: 0,
        grip: Grip::Body,
        from: [0.0, 0.0],
        press_y: 0.0,
        metres_per_px: 1.0,
        ground: None,
    });
    st.live.sent(0.0);
    assert!(take_cook_result(
        &mut paint,
        &mut paths,
        &mut st,
        &mut crate::sculpt_ui::SculptState::default(),
        5,
        5,
        true
    ));
    assert!(!st.live.in_flight(), "the quick cook came back");
    st.live.sent(1.0);
    assert!(!stop_unselected(
        &mut paint,
        &mut paths,
        &mut st,
        &mut crate::sculpt_ui::SculptState::default(),
        [false, false, true, false]
    ));
    assert!(st.dragging(), "still selected");
    assert!(stop_unselected(
        &mut paint,
        &mut paths,
        &mut st,
        &mut crate::sculpt_ui::SculptState::default(),
        [false, false, false, false]
    ));
    assert!(!st.dragging());
}

#[test]
fn the_fields_follow_the_kind_and_the_mode() {
    let s = Shape::default_at(ShapeKind::Sphere, [0.0, 0.0], 0.0, 1);
    let names = |s: &Shape| {
        shape_fields(s, Extent::square(8000.0))
            .into_iter()
            .map(|(ps, _)| ps.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&s),
        [
            "Kind",
            "Meets the ground",
            "East",
            "North",
            "Width",
            "Length",
            "Height",
            "Turn",
            "Soft edge",
            "Irregularity",
            "Seed"
        ]
    );
    let cone = Shape {
        kind: ShapeKind::Cone,
        mode: ShapeMode::Flatten,
        ..s
    };
    let n = names(&cone);
    assert!(n.contains(&"Crater size".to_string()));
    assert!(n.contains(&"Foot level".to_string()));
    // Every field reads back into the shape it came from.
    for (ps, v) in shape_fields(&cone, Extent::square(8000.0)) {
        assert_eq!(with_field(&cone, &ps.name, &v), cone, "{}", ps.name);
    }
    let b = with_field(&cone, "kind", &ParamValue::Enum("Box".into()));
    assert_eq!(b.kind, ShapeKind::Box);
    let r = with_field(&cone, "mode", &ParamValue::Enum("Raise to".into()));
    assert_eq!(r.mode, ShapeMode::Raise);
    let seeded = with_field(&cone, "seed", &ParamValue::Int(-1));
    assert_eq!(seeded.seed, u32::MAX);
}

/// The details panel with the Shapes node selected and its sphere chosen.
fn details_app() -> Option<(std::sync::MutexGuard<'static, ()>, crate::TirApp, NodeId)> {
    let (guard, mut app) = crate::panels::tests::app()?;
    app.core.set_mode(Mode::Advanced);
    let node = app.core.add_node(SHAPES, [0.0, 0.0]).unwrap();
    let (l, _) = with_shape_added(
        &ShapeList::default(),
        ShapeKind::Sphere,
        [500.0, 500.0],
        0.0,
        2000.0,
    );
    assert!(commit(&mut app.core, node, "Add shape", l));
    app.core.selected = Some(node);
    app.shapes.select(&app.core, node, 0);
    Some((guard, app, node))
}

#[test]
fn the_details_sliders_change_the_selected_shape_each_as_one_step() {
    use crate::panels::tests::{click as click_at, find, frame, type_value};
    let Some((_one, mut app, node)) = details_app() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let depth = app.core.project.history.undo_depth();
    // A typed width.
    type_value(&mut app, &ctx, "Width", "3000");
    assert_eq!(shape0(&app.core, node).width_m, 3000.0);
    assert_eq!(app.core.project.history.undo_depth(), depth + 1);
    // A dragged height: many frames, one step.
    let seen = frame(&mut app, &ctx, vec![]);
    let r = find(&seen, "Height", "Slider");
    let press = |p: Pos2, down: bool| egui::Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: egui::Modifiers::NONE,
    };
    let a = r.left_center() + egui::vec2(r.width() * 0.5, 0.0);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(a)]);
    frame(&mut app, &ctx, vec![press(a, true)]);
    for k in 1..=6 {
        let p = a + egui::vec2(k as f32 * 6.0, 0.0);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(p)]);
    }
    let end = a + egui::vec2(36.0, 0.0);
    frame(&mut app, &ctx, vec![press(end, false)]);
    frame(&mut app, &ctx, vec![]);
    let h = shape0(&app.core, node).height_m;
    assert!(h != 600.0, "the drag changed the height");
    assert_eq!(
        app.core.project.history.undo_depth(),
        depth + 2,
        "one step for the drag"
    );
    // A mode choice: one step, and the foot level appears.
    let seen = frame(&mut app, &ctx, vec![]);
    assert!(!seen.iter().any(|s| s.name == "Foot level"));
    click_at(&mut app, &ctx, find(&seen, "Raise to", "Button"));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(shape0(&app.core, node).mode, ShapeMode::Raise);
    assert_eq!(app.core.project.history.undo_depth(), depth + 3);
    let seen = frame(&mut app, &ctx, vec![]);
    assert!(
        seen.iter().any(|s| s.name == "Foot level"),
        "shown for Raise to"
    );
    // Each undo takes one change back.
    app.core.undo();
    assert_eq!(shape0(&app.core, node).mode, ShapeMode::Add);
    app.core.undo();
    assert_eq!(shape0(&app.core, node).height_m, 600.0);
    app.core.undo();
    assert_eq!(shape0(&app.core, node).width_m, 2000.0);
}

#[test]
fn slider_edits_merge_while_dragged_and_cancel_out_when_put_back() {
    let (mut core, node, _, _, _) = one_sphere(Mode::Advanced);
    let l = shapes_of(&core.project.graph, node);
    let depth = core.project.history.undo_depth();
    let with_h = |h: f32| {
        with_shape_set(
            &l,
            0,
            Shape {
                height_m: h,
                ..l.0[0]
            },
        )
    };
    for (k, h) in [700.0, 800.0, 900.0].into_iter().enumerate() {
        edit(&mut core, node, with_h(h), k > 0);
    }
    assert_eq!(core.project.history.undo_depth(), depth + 1);
    edit(&mut core, node, l.clone(), true);
    assert_eq!(
        core.project.history.undo_depth(),
        depth,
        "dragged back: no step"
    );
    assert!(!core.is_dirty());
}

/// Where [`run`] puts the viewport.
fn view_rect() -> Rect {
    let ctx = egui::Context::default();
    let mut rect = Rect::NOTHING;
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0))),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        rect = ui
            .allocate_exact_size(egui::vec2(300.0, 300.0), egui::Sense::hover())
            .0;
    });
    out.textures_delta.clear();
    rect
}

#[test]
fn the_height_and_length_handles_can_be_grabbed_over_the_sky() {
    let (mut core, node, height, mut cam) = setup(Mode::Advanced);
    // Zoomed far out: the map is a small square in the middle, sky all round it.
    cam.distance = 48_000.0;
    let (l, _) = with_shape_added(
        &ShapeList::default(),
        ShapeKind::Sphere,
        [4000.0, 4000.0],
        100.0,
        2000.0,
    );
    let long = Shape {
        length_m: 12_000.0,
        ..l.0[0]
    };
    assert!(commit(
        &mut core,
        node,
        "Add shape",
        ShapeList::new(vec![long])
    ));
    let mut st = ShapeState::default();
    st.select(&core, node, 0);
    let view = PathView {
        surface: Some(Surface::new(&height, 1.0)),
        camera: &cam,
        rect: view_rect(),
        extent: core.project.meta.extent,
        now: 0.0,
    };
    let (_, hs) = handles(&long, &view).expect("on screen");
    let at = |g: Grip| hs.iter().find(|(h, _)| *h == g).expect("handle").1;
    for g in [Grip::Height, Grip::Length] {
        assert!(view.rect.contains(at(g)), "{g:?} in the view");
        assert!(pick(&view, at(g)).is_none(), "{g:?} is over the sky");
    }
    let depth = core.project.history.undo_depth();
    let up = vec![
        At::H(0, Grip::Height, egui::Vec2::ZERO),
        At::H(0, Grip::Height, egui::vec2(0.0, -5.0)),
        At::H(0, Grip::Height, egui::vec2(0.0, -10.0)),
    ];
    run(&mut core, &mut st, node, &height, &cam, &gesture(up));
    let a = shape0(&core, node);
    assert!(
        a.height_m > 1000.0,
        "the knob over the sky raised it: {a:?}"
    );
    assert_eq!(core.project.history.undo_depth(), depth + 1);
    // The length handle, off the map, dragged in onto it.
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(handle_to(0, Grip::Length, [4000.0, 6000.0])),
    );
    let b = shape0(&core, node);
    assert!((b.length_m - 4000.0).abs() < 800.0, "{b:?}");
    assert_eq!(b.pos, long.pos, "the centre stays");
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Resize shape")
    );
    // The body still needs the terrain under the press: a press on the sky beside the map
    // adds nothing and moves nothing.
    let before = shapes_of(&core.project.graph, node);
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(line([-9000.0, 4000.0], [-8000.0, 4000.0])),
    );
    assert_eq!(shapes_of(&core.project.graph, node), before);
}

#[test]
fn the_east_and_north_sliders_move_the_shape_each_as_one_step() {
    use crate::panels::tests::{find, frame, type_value};
    let Some((_one, mut app, node)) = details_app() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let depth = app.core.project.history.undo_depth();
    let e = app.core.project.meta.extent;
    type_value(&mut app, &ctx, "East", "1500");
    assert_eq!(shape0(&app.core, node).pos, [1500.0, 500.0]);
    assert_eq!(app.core.project.history.undo_depth(), depth + 1);
    type_value(&mut app, &ctx, "North", "1200");
    assert_eq!(shape0(&app.core, node).pos, [1500.0, 1200.0]);
    assert_eq!(app.core.project.history.undo_depth(), depth + 2);
    // Kept on the map.
    let far = e.origin_m[0] + e.size_m[0] + 5000.0;
    type_value(&mut app, &ctx, "East", &format!("{far}"));
    assert_eq!(shape0(&app.core, node).pos[0], e.origin_m[0] + e.size_m[0]);
    let seen = frame(&mut app, &ctx, vec![]);
    find(&seen, "East", "Slider");
    find(&seen, "North", "Slider");
    app.core.undo();
    app.core.undo();
    assert_eq!(shape0(&app.core, node).pos, [1500.0, 500.0]);
    app.core.undo();
    assert_eq!(shape0(&app.core, node).pos, [500.0, 500.0]);
}

#[test]
fn the_add_shape_button_adds_the_toolbar_kind_at_the_map_centre_as_one_step() {
    use crate::panels::tests::{click as click_at, find, frame};
    let Some((_one, mut app, node)) = details_app() else {
        return;
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.shapes.kind = ShapeKind::Cone;
    app.result = None;
    let depth = app.core.project.history.undo_depth();
    let seen = frame(&mut app, &ctx, vec![]);
    click_at(&mut app, &ctx, find(&seen, "Add shape", "Button"));
    let l = shapes_of(&app.core.project.graph, node);
    assert_eq!(l.len(), 2);
    let e = app.core.project.meta.extent;
    let s = l.0[1];
    assert_eq!(s.kind, ShapeKind::Cone);
    assert_eq!(
        s.pos,
        [
            e.origin_m[0] + 0.5 * e.size_m[0],
            e.origin_m[1] + 0.5 * e.size_m[1]
        ]
    );
    assert_eq!(s.foot_m, 0.0, "nothing cooked yet");
    assert_eq!(s.length_m, new_shape_size(e));
    assert_eq!(app.shapes.selected_of(&app.core, node), Some(1));
    assert_eq!(app.core.project.history.undo_depth(), depth + 1);
    assert_eq!(
        app.core.project.history.undo_label().as_deref(),
        Some("Add shape")
    );
    // With a cooked terrain the new shape stands on the ground at the centre.
    let f = Field::from_fn(16, 16, e, |_, _| 250.0);
    app.result = Some(vec![tir_core::Value::Height(std::sync::Arc::new(f))]);
    let seen = frame(&mut app, &ctx, vec![]);
    click_at(&mut app, &ctx, find(&seen, "Add shape", "Button"));
    assert_eq!(shapes_of(&app.core.project.graph, node).0[2].foot_m, 250.0);
    app.core.undo();
    app.core.undo();
    assert_eq!(shapes_of(&app.core.project.graph, node).len(), 1);
}

#[test]
fn delete_removes_the_selected_shape_and_with_none_selected_the_node() {
    use egui::{Key, Modifiers};
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = crate::ui_shots::Shots::headless(egui::vec2(1280.0, 800.0)) else {
        eprintln!("no wgpu adapter: skipping the Delete key test");
        return;
    };
    s.app.picker.open = false;
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    s.app.core.set_mode(Mode::Advanced);
    let node = s.app.core.add_node(SHAPES, [0.0, 0.0]).unwrap();
    let (l, _) = with_shape_added(
        &ShapeList::default(),
        ShapeKind::Sphere,
        [500.0, 500.0],
        0.0,
        500.0,
    );
    let (l, _) = with_shape_added(&l, ShapeKind::Box, [1500.0, 1500.0], 0.0, 500.0);
    assert!(commit(&mut s.app.core, node, "Add shape", l.clone()));
    s.app.core.selected = Some(node);
    s.app.shapes.select(&s.app.core, node, 0);
    s.frames(4);
    // A text box with the keyboard keeps its Delete.
    s.app.picker.open = true;
    s.frames(6);
    s.key(Key::Delete, Modifiers::NONE);
    s.frames(2);
    assert_eq!(shapes_of(&s.app.core.project.graph, node), l);
    s.app.picker.open = false;
    s.frames(4);
    let depth = s.app.core.project.history.undo_depth();
    s.key(Key::Delete, Modifiers::NONE);
    s.frames(2);
    let left = shapes_of(&s.app.core.project.graph, node);
    assert_eq!(left.len(), 1);
    assert_eq!(left.0[0], l.0[1], "the selected one went");
    assert!(s.app.core.project.graph.nodes.contains_key(&node));
    assert_eq!(s.app.core.project.history.undo_depth(), depth + 1);
    assert_eq!(
        s.app.core.project.history.undo_label().as_deref(),
        Some("Delete shape")
    );
    // No shape selected: the key deletes the node, as it does elsewhere.
    s.key(Key::Delete, Modifiers::NONE);
    s.frames(2);
    assert!(!s.app.core.project.graph.nodes.contains_key(&node));
}
