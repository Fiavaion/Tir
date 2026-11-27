//! Tests of this module.

use super::*;
use crate::Mode;
use tir_core::{CookTarget, Engine, Field};

/// A project with a Plane and a Path (selected), seen top-down over a 2000 m map, with
/// the plane's cooked height to pick against.
fn setup(mode: Mode) -> (Core, NodeId, Field, Camera) {
    let reg = tir_nodes::shared_registry();
    let mut p = tir_project::Project::new("Paths");
    p.meta.extent = Extent::square(2000.0);
    let mut core = Core::new(p, reg.clone(), mode);
    core.add_node("plane", [0.0, 0.0]).unwrap();
    let node = core.add_node(PATH, [0.0, 200.0]).unwrap();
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

/// A pointer gesture over the viewport through world points (metres): press at the first,
/// move through the rest one frame each, let go at the last.
struct Gesture<'a> {
    path: &'a [[f32; 2]],
    modifiers: egui::Modifiers,
    /// Press Esc on reaching this point of the path.
    escape_at: Option<usize>,
}

fn click(at: [f32; 2]) -> Vec<[f32; 2]> {
    vec![at]
}

/// Run `g` and the editor every frame, as the app does. Returns every outcome.
fn run(
    core: &mut Core,
    state: &mut PathState,
    node: NodeId,
    height: &Field,
    cam: &Camera,
    g: &Gesture,
) -> Vec<PathOutcome> {
    let ctx = egui::Context::default();
    let mut outcomes = vec![];
    let mut rect = Rect::NOTHING;
    let n = g.path.len();
    let m = g.modifiers;
    let extent = core.project.meta.extent;
    let surface = Surface::new(height, 1.0);
    for i in 0..n + 4 {
        let at = |k: usize| {
            screen_of_world(&surface, cam, rect, extent.origin_m, g.path[k.min(n - 1)])
                .expect("on screen")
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

fn gesture(path: &[[f32; 2]]) -> Gesture<'_> {
    Gesture {
        path,
        modifiers: egui::Modifiers::NONE,
        escape_at: None,
    }
}

fn alt(path: &[[f32; 2]]) -> Gesture<'_> {
    Gesture {
        path,
        modifiers: egui::Modifiers {
            alt: true,
            ..Default::default()
        },
        escape_at: None,
    }
}

fn near(a: [f32; 2], b: [f32; 2], tol: f32) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) < tol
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

#[test]
fn a_path_chosen_from_the_outliner_takes_the_next_click() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let (two, _) = with_path_added(&PathList::new(vec![
        Path::named("Ridge"),
        Path::named("Spur"),
    ]));
    assert!(commit(&mut core, node, "Add path", two));
    let mut st = PathState::default();
    // Chosen before the editor ever ran on this node (the Outliner is drawn first).
    assert!(!st.choose(&core, node, 1));
    assert_eq!(st.active_for(node), Some(1));
    assert_eq!(st.active_for(NodeId(99)), None);
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&click([700.0, 900.0])),
    );
    let l = paths_of(&core.project.graph, node);
    assert_eq!(
        l.iter().map(|p| p.points.len()).collect::<Vec<_>>(),
        vec![0, 1, 0],
        "the point went into the chosen path"
    );
    assert_eq!(st.active_for(node), Some(1));
    // A path past the end is kept inside the list.
    st.choose(&core, node, 9);
    assert_eq!(st.active_for(node), Some(2));
}

#[test]
fn clicks_add_points_each_one_undo_step() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    assert_eq!(path_node(&core), Some(node));
    let mut st = PathState::default();
    let depth = core.project.history.undo_depth();
    let cook = core.cook_rev;
    for (k, p) in [[500.0, 600.0], [1000.0, 1200.0], [1500.0, 700.0]]
        .into_iter()
        .enumerate()
    {
        let o = run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
        assert!(
            o.iter().all(|o| !o.live_cook),
            "a click sends no quick cook"
        );
        let l = paths_of(&core.project.graph, node);
        assert_eq!(l.len(), 1);
        assert_eq!(l.0[0].name, "Path 1");
        assert_eq!(l.0[0].points.len(), k + 1);
        assert!(
            near(l.0[0].points[k].pos, p, 25.0),
            "{:?} vs {p:?}",
            l.0[0].points[k]
        );
        assert_eq!(st.selected, Some((0, k)));
        assert_eq!(
            core.project.history.undo_depth(),
            depth + k + 1,
            "one step each"
        );
        assert_eq!(core.cook_rev, cook + k as u64 + 1, "one full cook each");
    }
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Add path point")
    );
    assert!(core.is_dirty());
    // A click on the line between the first two points goes into it, not at the end.
    let l = paths_of(&core.project.graph, node);
    let c = l.0[0].curve();
    let mid = c.iter().find(|s| s.knot >= 0.5).unwrap().pos;
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&click(mid)),
    );
    let l = paths_of(&core.project.graph, node);
    assert_eq!(l.0[0].points.len(), 4);
    assert!(near(l.0[0].points[1].pos, mid, 25.0), "{:?}", l.0[0].points);
    assert_eq!(st.selected, Some((0, 1)));
    // Each undo takes one point away.
    core.undo();
    assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
    core.undo();
    assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 2);
    core.redo();
    assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
}

#[test]
fn a_click_on_a_point_selects_it_without_a_step_and_off_the_map_adds_nothing() {
    let (mut core, node, height, mut cam) = setup(Mode::Advanced);
    let mut st = PathState::default();
    for p in [[500.0, 1000.0], [1500.0, 1000.0]] {
        run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
    }
    core.mark_saved();
    let depth = core.project.history.undo_depth();
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&click([502.0, 998.0])),
    );
    assert_eq!(st.selected, Some((0, 0)));
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty(), "choosing a point is no change");
    // The map moved half out of view: a click off it adds nothing.
    cam.target.x = 2000.0;
    let o = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&click([2600.0, 1000.0])),
    );
    assert!(o.iter().all(|o| *o == PathOutcome::default()));
    assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 2);
    assert!(!core.is_dirty());
}

#[test]
fn dragging_a_point_moves_it_as_one_step_with_quick_cooks_then_a_full_one() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = PathState::default();
    for p in [[500.0, 1000.0], [1000.0, 1000.0], [1500.0, 1000.0]] {
        run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
    }
    let depth = core.project.history.undo_depth();
    let cook = core.cook_rev;
    let before = paths_of(&core.project.graph, node);
    let d = line([1000.0, 1000.0], [1100.0, 1500.0]);
    let o = run(&mut core, &mut st, node, &height, &cam, &gesture(&d));
    assert!(o.iter().any(|o| o.live_cook), "quick cooks while dragging");
    assert_eq!(o.iter().filter(|o| o.ended).count(), 1);
    assert!(
        o.iter().any(|o| o.ended && o.full_cook),
        "the full cook follows"
    );
    let after = paths_of(&core.project.graph, node);
    assert!(
        near(after.0[0].points[1].pos, [1100.0, 1500.0], 25.0),
        "{after:?}"
    );
    assert_eq!(after.0[0].points[0], before.0[0].points[0]);
    assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Move path point")
    );
    assert_eq!(core.cook_rev, cook + 1, "one full cook, after letting go");
    assert!(!st.dragging());
    core.undo();
    assert_eq!(paths_of(&core.project.graph, node), before);
}

#[test]
fn the_live_graph_carries_the_dragged_point_and_nothing_touches_the_project_until_let_go() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = PathState::default();
    for p in [[500.0, 1000.0], [1500.0, 1000.0]] {
        run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
    }
    let saved = core.project.graph.clone();
    core.mark_saved();
    // Esc part-way through a drag: nothing changes and the quick look is replaced.
    let d = line([500.0, 1000.0], [700.0, 1600.0]);
    let esc = Gesture {
        escape_at: Some(8),
        ..gesture(&d)
    };
    let o = run(&mut core, &mut st, node, &height, &cam, &esc);
    let first_live = o.iter().position(|o| o.live_cook).expect("a quick cook");
    let end = o.iter().position(|o| o.ended).expect("cancelled");
    assert!(first_live < end && o[end].full_cook);
    assert_eq!(core.status, "Move cancelled.");
    assert_eq!(core.project.graph, saved);
    assert!(!core.is_dirty());
    assert!(st.live_graph(&core).is_none());
    // A drag that comes back to where it began leaves no step and nothing unsaved.
    let depth = core.project.history.undo_depth();
    let mut there_and_back = line([500.0, 1000.0], [800.0, 1300.0]);
    there_and_back.extend(line([800.0, 1300.0], [500.0, 1000.0]));
    let o = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&there_and_back),
    );
    assert!(o.iter().any(|o| o.ended));
    // Let go on the very pixel it was placed from, it lands back on the same metres.
    assert_eq!(paths_of(&core.project.graph, node), paths_of(&saved, node));
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    // The quick cook's graph has the point where it is dragged to.
    let st2 = PathState {
        drag: Some(Drag {
            node,
            start: paths_of(&saved, node),
            paths: with_point_moved(&paths_of(&saved, node), (0, 0), [111.0, 222.0]),
            at: (0, 0),
        }),
        ..Default::default()
    };
    let g = st2.live_graph(&core).unwrap();
    assert_eq!(paths_of(&g, node).0[0].points[0].pos, [111.0, 222.0]);
    assert_eq!(st2.shown(&core, node).0[0].points[0].pos, [111.0, 222.0]);
}

#[test]
fn a_drag_that_moves_nothing_and_an_exact_put_back_leave_no_step() {
    let (mut core, node, _, _) = setup(Mode::Advanced);
    let list = PathList::new(vec![Path {
        name: "A".into(),
        points: vec![PathPoint::new([1.0, 2.0], 300.0, 200.0)],
    }]);
    assert!(commit(&mut core, node, "Add path point", list.clone()));
    core.mark_saved();
    let depth = core.project.history.undo_depth();
    assert!(!commit(&mut core, node, "Move path point", list.clone()));
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    // A width dragged and dragged back is no step either, and nothing unsaved.
    let wider = with_point_set(&list, (0, 0), 500.0, 200.0);
    assert!(edit(&mut core, node, wider, false));
    assert!(edit(&mut core, node, list.clone(), true));
    assert_eq!(core.project.history.undo_depth(), depth, "cancelled out");
    assert!(!core.is_dirty());
    // A width drag is one step however many frames it takes; the next drag is another.
    for w in [310.0, 320.0, 330.0] {
        edit(
            &mut core,
            node,
            with_point_set(&list, (0, 0), w, 200.0),
            w > 310.0,
        );
    }
    assert_eq!(core.project.history.undo_depth(), depth + 1);
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Edit path")
    );
    let l = paths_of(&core.project.graph, node);
    edit(
        &mut core,
        node,
        with_point_set(&l, (0, 0), 330.0, 250.0),
        false,
    );
    assert_eq!(core.project.history.undo_depth(), depth + 2);
    // And it never merges into a click's step.
    let (added, _) = with_point_added(
        &paths_of(&core.project.graph, node),
        0,
        None,
        None,
        [9.0, 9.0],
    );
    commit(&mut core, node, "Add path point", added);
    let l = paths_of(&core.project.graph, node);
    edit(
        &mut core,
        node,
        with_point_set(&l, (0, 1), 100.0, 100.0),
        true,
    );
    assert_eq!(core.project.history.undo_depth(), depth + 4);
}

#[test]
fn alt_click_deletes_a_point_as_one_step_and_alt_drag_does_not() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = PathState::default();
    for p in [[500.0, 1000.0], [1000.0, 1000.0], [1500.0, 1000.0]] {
        run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
    }
    let depth = core.project.history.undo_depth();
    // Alt + drag (orbiting) from a point deletes nothing and moves nothing.
    let d = line([1000.0, 1000.0], [1200.0, 1400.0]);
    let o = run(&mut core, &mut st, node, &height, &cam, &alt(&d));
    assert!(o.iter().all(|o| !o.live_cook));
    assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
    // Alt + click on empty terrain does nothing.
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &alt(&click([300.0, 300.0])),
    );
    assert_eq!(core.project.history.undo_depth(), depth);
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &alt(&click([1000.0, 1000.0])),
    );
    let l = paths_of(&core.project.graph, node);
    assert_eq!(l.0[0].points.len(), 2);
    assert!(near(l.0[0].points[1].pos, [1500.0, 1000.0], 25.0));
    assert_eq!(core.project.history.undo_depth(), depth + 1);
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Delete path point")
    );
    core.undo();
    assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
}

#[test]
fn a_locked_path_refuses_every_edit_with_the_locked_message() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = PathState::default();
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&click([500.0, 1000.0])),
    );
    core.apply(Action::SetLocked {
        node,
        old: false,
        new: true,
    });
    core.mark_saved();
    let depth = core.project.history.undo_depth();
    let before = paths_of(&core.project.graph, node);
    let tries: [Vec<[f32; 2]>; 2] = [
        click([1500.0, 1000.0]),
        line([500.0, 1000.0], [800.0, 1400.0]),
    ];
    for g in &tries {
        core.status.clear();
        let o = run(&mut core, &mut st, node, &height, &cam, &gesture(g));
        assert!(
            o.iter().all(|o| !o.live_cook),
            "no quick cook for a locked node"
        );
        assert_eq!(core.status, crate::LOCKED);
    }
    core.status.clear();
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &alt(&click([500.0, 1000.0])),
    );
    assert_eq!(core.status, crate::LOCKED);
    assert_eq!(paths_of(&core.project.graph, node), before);
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    // The toolbar's edits are refused too.
    let (added, _) = with_path_added(&before);
    assert!(!commit(&mut core, node, "Add path", added.clone()));
    assert!(!edit(&mut core, node, added, false));
    assert_eq!(paths_of(&core.project.graph, node), before);
    assert!(!core.is_dirty());
}

#[test]
fn a_frozen_path_cannot_be_dragged_either() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = PathState::default();
    run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&click([500.0, 1000.0])),
    );
    core.apply(Action::SetFrozen {
        node,
        old: false,
        new: true,
    });
    let before = paths_of(&core.project.graph, node);
    core.status.clear();
    let o = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&line([500.0, 1000.0], [800.0, 1400.0])),
    );
    assert!(
        o.iter().all(|o| !o.live_cook),
        "no quick cook for a frozen node"
    );
    assert!(!st.dragging());
    assert_eq!(core.status, crate::FROZEN);
    assert_eq!(paths_of(&core.project.graph, node), before);
    assert_eq!(
        crate::tool_ui::refusal(&core, node),
        Some(crate::FROZEN),
        "the toolbar disables its controls for a frozen node too"
    );
}

#[test]
fn the_toolbar_edits_paths_each_as_one_step() {
    let (mut core, node, _, _) = setup(Mode::Advanced);
    let depth = core.project.history.undo_depth();
    let l = paths_of(&core.project.graph, node);
    let (l2, i) = with_path_added(&l);
    assert_eq!((i, l2.0[0].name.as_str()), (0, "Path 1"));
    assert!(commit(&mut core, node, "Add path", l2));
    let (l3, i) = with_path_added(&paths_of(&core.project.graph, node));
    assert_eq!((i, l3.0[1].name.as_str()), (1, "Path 2"));
    assert!(commit(&mut core, node, "Add path", l3));
    let l4 = with_path_renamed(&paths_of(&core.project.graph, node), 1, "  Pass  ");
    assert!(commit(&mut core, node, "Rename path", l4.clone()));
    assert_eq!(paths_of(&core.project.graph, node).0[1].name, "Pass");
    // Renaming to blank or to the same name changes nothing.
    assert!(!commit(
        &mut core,
        node,
        "Rename path",
        with_path_renamed(&l4, 1, "   ")
    ));
    assert!(!commit(
        &mut core,
        node,
        "Rename path",
        with_path_renamed(&l4, 1, "Pass")
    ));
    let l5 = with_path_removed(&l4, 0);
    assert!(commit(&mut core, node, "Delete path", l5));
    let now = paths_of(&core.project.graph, node);
    assert_eq!(now.len(), 1);
    assert_eq!(now.0[0].name, "Pass");
    assert_eq!(core.project.history.undo_depth(), depth + 4);
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Delete path")
    );
    // A new point copies the width and height of the one chosen, else of its neighbour.
    let mut l = now.clone();
    l = with_point_added(&l, 0, None, None, [0.0, 0.0]).0;
    assert_eq!(l.0[0].points[0].width_m, DEFAULT_WIDTH_M);
    l = with_point_set(&l, (0, 0), 123.0, 45.0);
    let (l, at) = with_point_added(&l, 0, Some((0, 0)), None, [10.0, 0.0]);
    assert_eq!(at, (0, 1));
    assert_eq!(
        (l.0[0].points[1].width_m, l.0[0].points[1].height_m),
        (123.0, 45.0)
    );
    // Width and height stay in range.
    let l = with_point_set(&l, (0, 0), 1e9, -5.0);
    assert_eq!(
        (l.0[0].points[0].width_m, l.0[0].points[0].height_m),
        (MAX_WIDTH_M, 0.0)
    );
}

#[test]
fn an_undo_mid_drag_cancels_the_drag() {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = PathState::default();
    for p in [[500.0, 1000.0], [1500.0, 1000.0]] {
        run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
    }
    let current = paths_of(&core.project.graph, node);
    st.drag = Some(Drag {
        node,
        start: current.clone(),
        paths: with_point_moved(&current, (0, 1), [1.0, 1.0]),
        at: (0, 1),
    });
    st.press = Some(Press {
        pos: Pos2::ZERO,
        hit: Some((0, 1)),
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
        &gesture(&click([300.0, 300.0])),
    );
    assert!(o[0].ended);
    assert!(core.status.starts_with("Move cancelled"), "{}", core.status);
    assert!(!st.dragging());
}

/// Frames of raw screen events on a 300-point viewport, running the editor and, with
/// `toolbar`, drawing its toolbar over the viewport as the app does.
#[allow(clippy::too_many_arguments)]
fn run_screen(
    ctx: &egui::Context,
    core: &mut Core,
    st: &mut PathState,
    node: NodeId,
    height: &Field,
    cam: &Camera,
    frames: Vec<Vec<egui::Event>>,
    toolbar: bool,
) -> Vec<PathOutcome> {
    let extent = core.project.meta.extent;
    let mut outs = vec![];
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
            let view = PathView {
                surface: Some(Surface::new(height, 1.0)),
                camera: cam,
                rect: r,
                extent,
                now: ui.input(|i| i.time),
            };
            outs.push(st.input(core, node, &resp, &view));
            if toolbar {
                toolbar_overlay(ui, st, core, node, r);
            }
        });
        o.textures_delta.clear();
    }
    outs
}

fn button(p: Pos2, down: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: egui::Modifiers::NONE,
    }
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

/// A press and release at `p`.
fn tap(p: Pos2) -> Vec<Vec<egui::Event>> {
    vec![
        vec![egui::Event::PointerMoved(p)],
        vec![button(p, true)],
        vec![button(p, false)],
        vec![],
    ]
}

/// Two points, the first selected so the toolbar shows its widest rows.
fn two_points() -> (Core, NodeId, Field, Camera, PathState) {
    let (mut core, node, height, cam) = setup(Mode::Advanced);
    let mut st = PathState::default();
    for p in [[500.0, 1000.0], [1500.0, 1000.0]] {
        run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
    }
    st.selected = Some((0, 0));
    core.mark_saved();
    (core, node, height, cam, st)
}

#[test]
fn a_press_on_the_toolbar_never_reaches_the_terrain() {
    let (mut core, node, height, cam, mut st) = two_points();
    let ctx = egui::Context::default();
    run_screen(
        &ctx,
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        vec![vec![]],
        true,
    );
    let panel = crate::tool_ui::panel_rect(&ctx).expect("the toolbar was drawn");
    let depth = core.project.history.undo_depth();
    // The swatch, the panel's inner margin at both bottom corners, and the hint text.
    for spot in [
        panel.left_top() + egui::vec2(10.0, 10.0),
        panel.left_bottom() + egui::vec2(3.0, -2.0),
        Pos2::new(panel.right().min(300.0) - 3.0, panel.bottom() - 2.0),
        panel.left_bottom() + egui::vec2(30.0, -8.0),
    ] {
        assert!(Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 300.0)).contains(spot));
        run_screen(
            &ctx,
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            tap(spot),
            true,
        );
        assert_eq!(
            paths_of(&core.project.graph, node).0[0].points.len(),
            2,
            "a press at {spot:?} on the panel added a point"
        );
    }
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    // Below the panel, the same press adds a point.
    let below = Pos2::new(150.0, panel.bottom() + 20.0);
    run_screen(
        &ctx,
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        tap(below),
        true,
    );
    assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
}

#[test]
fn after_esc_the_cancelled_press_does_nothing_more() {
    let (mut core, node, height, cam, mut st) = two_points();
    let ctx = egui::Context::default();
    let surface = Surface::new(&height, 1.0);
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 300.0));
    let ext = core.project.meta.extent;
    let sp = |w: [f32; 2]| screen_of_world(&surface, &cam, rect, ext.origin_m, w).unwrap();
    let saved = core.project.graph.clone();
    // Esc before the pointer moves, then let go in place: no point is added.
    let b = sp([1000.0, 300.0]);
    let frames = vec![
        vec![egui::Event::PointerMoved(b)],
        vec![button(b, true)],
        vec![esc()],
        vec![],
        vec![button(b, false)],
        vec![],
    ];
    run_screen(&ctx, &mut core, &mut st, node, &height, &cam, frames, false);
    assert_eq!(core.project.graph, saved);
    // Esc part-way through dragging a point, then carrying on and letting go: nothing moves.
    let a = sp([500.0, 1000.0]);
    let mut frames = vec![vec![egui::Event::PointerMoved(a)], vec![button(a, true)]];
    for k in 1..6 {
        frames.push(vec![egui::Event::PointerMoved(
            a + egui::vec2(5.0, 5.0) * k as f32,
        )]);
    }
    frames.push(vec![esc()]);
    for k in 6..12 {
        frames.push(vec![egui::Event::PointerMoved(
            a + egui::vec2(5.0, 5.0) * k as f32,
        )]);
    }
    frames.push(vec![button(a + egui::vec2(60.0, 60.0), false)]);
    frames.push(vec![]);
    let o = run_screen(&ctx, &mut core, &mut st, node, &height, &cam, frames, false);
    assert!(o.iter().any(|o| o.ended && o.full_cook));
    assert_eq!(core.project.graph, saved);
    assert!(!core.is_dirty());
    assert!(!st.dragging());
    // The next click works as usual.
    let c = sp([1000.0, 1600.0]);
    run_screen(&ctx, &mut core, &mut st, node, &height, &cam, tap(c), false);
    assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
}

#[test]
fn clear_is_its_own_step_after_a_width_edit() {
    let (mut core, node, _, _) = setup(Mode::Advanced);
    let list = PathList::new(vec![Path {
        name: "A".into(),
        points: vec![PathPoint::new([1.0, 2.0], 300.0, 200.0)],
    }]);
    assert!(commit(&mut core, node, "Add path point", list.clone()));
    let wider = with_point_set(&list, (0, 0), 500.0, 200.0);
    assert!(edit(&mut core, node, wider.clone(), false));
    // The node panel's Clear, with the pointer let go.
    let ps = core
        .registry
        .schema(tir_nodes::path::PATH)
        .unwrap()
        .param_schema(PATHS_PARAM)
        .unwrap()
        .clone();
    crate::details::commit_param(&mut core, node, &ps, ParamValue::Paths(PathList::default()));
    assert!(paths_of(&core.project.graph, node).is_empty());
    core.undo();
    assert_eq!(
        paths_of(&core.project.graph, node),
        wider,
        "the width-500 point is back"
    );
    core.undo();
    assert_eq!(paths_of(&core.project.graph, node), list);
}

#[test]
fn the_app_shows_a_quick_cook_only_while_a_tool_edits_and_stops_unselected_tools() {
    use crate::tool_ui::{stop_unselected, take_cook_result};
    let (core, node, _, _, mut st) = two_points();
    let mut paint = crate::paint_ui::PaintState::default();
    let mut shapes = crate::shapes_ui::ShapeState::default();
    // Nothing under way: a quick result is dropped, a full one shown, an older one dropped.
    assert!(!take_cook_result(
        &mut paint,
        &mut st,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        5,
        5,
        true
    ));
    assert!(take_cook_result(
        &mut paint,
        &mut st,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        5,
        5,
        false
    ));
    assert!(!take_cook_result(
        &mut paint,
        &mut st,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        4,
        5,
        false
    ));
    // While a point is dragged, its quick result is shown and frees the next one.
    let current = paths_of(&core.project.graph, node);
    st.drag = Some(Drag {
        node,
        start: current.clone(),
        paths: with_point_moved(&current, (0, 0), [700.0, 700.0]),
        at: (0, 0),
    });
    st.live.sent(0.0);
    assert!(st.live.in_flight());
    assert!(take_cook_result(
        &mut paint,
        &mut st,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        5,
        5,
        true
    ));
    assert!(!st.live.in_flight(), "the quick cook came back");
    // Deselecting the Path stops the drag; a quick cook was sent, so a full one is owed.
    st.live.sent(1.0);
    assert!(!stop_unselected(
        &mut paint,
        &mut st,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        [false, true, false, false]
    ));
    assert!(st.dragging(), "the Path is still selected");
    assert!(stop_unselected(
        &mut paint,
        &mut st,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        [false, false, false, false]
    ));
    assert!(!st.dragging());
    assert!(!stop_unselected(
        &mut paint,
        &mut st,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        [false, false, false, false]
    ));
    assert!(!take_cook_result(
        &mut paint,
        &mut st,
        &mut shapes,
        &mut crate::sculpt_ui::SculptState::default(),
        6,
        5,
        true
    ));
    assert!(!core.is_dirty());
}

#[test]
fn opening_another_project_forgets_the_editor_state() {
    let (mut core, node, height, cam, mut st) = two_points();
    st.selected = Some((0, 1));
    let current = paths_of(&core.project.graph, node);
    st.drag = Some(Drag {
        node,
        start: current.clone(),
        paths: current,
        at: (0, 1),
    });
    st.live.sent(0.0);
    // Another project whose Path has the same id.
    let mut other = tir_project::Project::new("Other");
    other.meta.extent = Extent::square(2000.0);
    other.graph = core.project.graph.clone();
    core.load_project(other);
    core.selected = Some(node);
    let o = run(
        &mut core,
        &mut st,
        node,
        &height,
        &cam,
        &gesture(&[[300.0, 300.0]]),
    );
    assert!(o[0].ended && o[0].full_cook);
    assert_eq!(
        st.selected,
        Some((0, 2)),
        "only the new click is remembered"
    );
}

#[test]
fn renaming_a_path_or_recolouring_it_recooks_nothing() {
    let (mut core, node, _, _, _) = two_points();
    let cook = core.cook_rev;
    let list = paths_of(&core.project.graph, node);
    assert!(commit(
        &mut core,
        node,
        "Rename path",
        with_path_renamed(&list, 0, "Main ridge")
    ));
    assert_eq!(core.cook_rev, cook, "a rename recooks nothing");
    assert!(core.is_dirty(), "but it is an edit");
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Rename path")
    );
    let a = core.project.history.log.last().unwrap().action.clone();
    assert!(crate::cosmetic(&a, &core.project.graph, &core.registry));
    core.undo();
    assert_eq!(core.cook_rev, cook, "nor does undoing it");
    core.redo();
    assert_eq!(core.cook_rev, cook);
    // Moving a point does recook.
    let list = paths_of(&core.project.graph, node);
    commit(
        &mut core,
        node,
        "Move path point",
        with_point_moved(&list, (0, 0), [1.0, 1.0]),
    );
    assert_eq!(core.cook_rev, cook + 1);
    // The colour labels the editor and recooks nothing either.
    core.set_param(node, "colour", ParamValue::Enum("Red".into()));
    assert_eq!(core.cook_rev, cook + 1);
    assert_eq!(
        overlay_colour(&core.project.graph, node),
        tir_nodes::paint::PAINT_COLOURS[1]
            .1
            .map(|v| v as f32 / 255.0)
    );
}

#[test]
fn the_editor_is_an_advanced_tool() {
    for (mode, on) in [
        (Mode::Learning, false),
        (Mode::Standard, false),
        (Mode::Advanced, true),
    ] {
        let (mut core, node, _, _) = setup(mode);
        assert_eq!(path_node(&core).is_some(), on, "{mode:?}");
        core.selected = None;
        assert_eq!(path_node(&core), None, "only while it is selected");
        core.selected = Some(node);
    }
}

/// Reviewer's probe: egui drops a text box's focus when Esc is pressed, at the start of the
/// frame, so the box reports "lost focus" with Esc down. Esc in the path-name box must cancel
/// the rename, not commit it; Enter commits it.
#[test]
fn esc_in_the_path_name_box_cancels_the_rename() {
    let (mut core, node, _, _) = setup(Mode::Advanced);
    let (l, _) = with_path_added(&paths_of(&core.project.graph, node));
    assert!(commit(&mut core, node, "Add path", l));
    let mut st = PathState::default();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let frame = |core: &mut Core, st: &mut PathState, events: Vec<egui::Event>| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| super::toolbar::toolbar(ui, st, core, node),
        );
        out.textures_delta.clear();
        out.platform_output.accesskit_update.and_then(|u| {
            u.nodes.iter().find_map(|(_, n)| {
                (n.role() == egui::accesskit::Role::TextInput).then(|| {
                    let b = n.bounds().unwrap();
                    egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
                })
            })
        })
    };
    let key = |k: egui::Key| egui::Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    let mut at = None;
    for _ in 0..3 {
        at = frame(&mut core, &mut st, vec![]).or(at);
    }
    let at = at.expect("the name box");
    let press = |down| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: down,
        modifiers: Default::default(),
    };
    let rename = |core: &mut Core, st: &mut PathState, end: egui::Key| {
        frame(core, st, vec![egui::Event::PointerMoved(at), press(true)]);
        frame(core, st, vec![press(false)]);
        frame(
            core,
            st,
            vec![key(egui::Key::End), egui::Event::Text(" renamed".into())],
        );
        frame(core, st, vec![key(end)]);
        frame(core, st, vec![]);
    };
    let depth = core.project.history.undo_depth();
    rename(&mut core, &mut st, egui::Key::Escape);
    assert_eq!(
        paths_of(&core.project.graph, node).0[0].name,
        "Path 1",
        "Esc cancels"
    );
    assert_eq!(core.project.history.undo_depth(), depth);
    rename(&mut core, &mut st, egui::Key::Enter);
    assert_eq!(
        paths_of(&core.project.graph, node).0[0].name,
        "Path 1 renamed",
        "Enter commits"
    );
}
