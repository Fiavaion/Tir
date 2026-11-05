//! Tests of this module.

use super::*;
use tir_core::Params;
use tir_project::Project;

fn pin(node: NodeId, pin: u16) -> PinRef {
    PinRef { node, pin }
}

/// plane → warp → terrace → remap (the result), a height select on the plane; Steps =
/// {warp, terrace}.
fn setup() -> (Core, [NodeId; 5], GroupId) {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let mut add =
        |t: &str, x: f32, y: f32| g.add_node(t, reg.schema(t).unwrap().default_params(), [x, y]);
    let ids = [
        add("fractal_noise", 0.0, 0.0),
        add("warp", 200.0, 0.0),
        add("terrace", 400.0, 0.0),
        add("remap", 600.0, 0.0),
        add("height_select", 200.0, 300.0),
    ];
    for (a, b) in [(0, 1), (1, 2), (2, 3), (0, 4)] {
        g.connect(pin(ids[a], 0), pin(ids[b], 0)).unwrap();
    }
    g.output = Some(ids[3]);
    let gid = g.next_group_id();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Steps", &ids[1..3])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let mut p = Project::new("t");
    p.graph = g;
    (core_of(p), ids, gid)
}

fn core_of(p: Project) -> Core {
    Core::new(p, tir_nodes::shared_registry(), crate::Mode::Advanced)
}

fn drain(core: &mut Core) {
    for a in std::mem::take(&mut core.pending) {
        core.apply(a);
    }
}

#[test]
fn masking_a_group_from_the_menu_is_one_undo_step_and_feeds_the_overlay() {
    let (mut core, ids, gid) = setup();
    let mut cv = CanvasView::default();
    let before = core.project.graph.clone();
    let steps = core.project.history.log.len();
    mask_group_cmd(&mut core, &mut cv, gid, Some(pin(ids[4], 0)));
    drain(&mut core);
    assert_eq!(core.project.history.log.len(), steps + 1);
    assert_eq!(cv.selected_group, Some(gid));
    let g = &core.project.graph;
    let m = masking_node(g, gid).expect("masked");
    assert_eq!(mask_pin(g, gid), Some(pin(m, 2)));
    let o = overlay_for(g, &core.registry, gid).unwrap();
    assert_eq!(
        o,
        MaskOverlay {
            source: pin(ids[4], 0),
            invert: false,
            strength: 1.0,
            soften_m: 0.0,
        }
    );
    // The Mask pin sits last on the collapsed box, labelled Mask.
    let dp = groups_ui::derived_pins(g, gid);
    assert_eq!(dp.inputs.last(), Some(&pin(m, 2)));
    assert_eq!(
        groups_ui::derived_pin_label(&core, &g.groups[&gid], pin(m, 2), true).0,
        "Mask"
    );
    // Settings edits follow into the overlay.
    core.set_param(m, "invert", tir_core::ParamValue::Bool(true));
    core.set_param(m, "strength", tir_core::ParamValue::Float(0.5));
    let o = overlay_for(core.graph(), &core.registry, gid).unwrap();
    assert!(o.invert && o.strength == 0.5);
    core.undo();
    core.undo();
    core.undo();
    let mut now = core.project.graph.clone();
    now.next_id = before.next_id;
    assert_eq!(now, before);
    assert_eq!(masking_node(core.graph(), gid), None);
}

#[test]
fn an_empty_mask_pin_still_shows_and_takes_a_height() {
    let (mut core, ids, gid) = setup();
    let mut cv = CanvasView::default();
    mask_group_cmd(&mut core, &mut cv, gid, None);
    drain(&mut core);
    let g = &core.project.graph;
    let m = masking_node(g, gid).unwrap();
    assert!(groups_ui::derived_pins(g, gid).inputs.contains(&pin(m, 2)));
    assert_eq!(overlay_for(g, &core.registry, gid), None);
    // A height wired into the Mask pin through the canvas's wiring step.
    let reg = core.registry.clone();
    let (a, _) = crate::canvas::wire_action(g, &reg, pin(ids[0], 0), pin(m, 2)).unwrap();
    core.apply(a);
    assert!(overlay_for(core.graph(), &core.registry, gid).is_some());
}

#[test]
fn refusals_show_the_plain_message() {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let add =
        |g: &mut Graph, t: &str| g.add_node(t, reg.schema(t).unwrap().default_params(), [0.0; 2]);
    let m = add(&mut g, "mountain");
    let r = add(&mut g, "rivers");
    let after = add(&mut g, "remap");
    g.connect(pin(m, 0), pin(r, 0)).unwrap();
    g.connect(pin(r, 0), pin(after, 0)).unwrap();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Wet", &[r, after])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Peak", &[m])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let (wet, peak) = (GroupId(1), GroupId(2));
    assert_eq!(
        group_refusal(&g, &reg, wet).as_deref(),
        Some(tir_core::groups::MASK_AFTER_WATER)
    );
    assert_eq!(
        group_refusal(&g, &reg, peak).as_deref(),
        Some(tir_core::groups::MASK_NEEDS_ENTRY)
    );
    assert!(node_refusal(&g, &reg, m).is_some(), "a generator");
    let mut p = Project::new("t");
    p.graph = g;
    let mut core = core_of(p);
    let mut cv = CanvasView::default();
    mask_group_cmd(&mut core, &mut cv, wet, None);
    assert_eq!(core.status, tir_core::groups::MASK_AFTER_WATER);
    assert!(core.pending.is_empty());
    cut_out_cmd(&mut core, &mut cv, wet, peak);
    assert_eq!(core.status, tir_core::groups::CUT_OUT_NEEDS_ENTRY);
}

#[test]
fn set_result_changes_the_exit_and_undoes() {
    let (mut core, ids, gid) = setup();
    let before = core.project.graph.clone();
    assert_eq!(before.groups[&gid].exit, Some(pin(ids[2], 0)));
    set_result_cmd(&mut core, gid, pin(ids[1], 0));
    drain(&mut core);
    assert_eq!(core.graph().groups[&gid].exit, Some(pin(ids[1], 0)));
    core.undo();
    assert_eq!(core.project.graph, before);
    // Outside the group, or the result already: refused plainly.
    set_result_cmd(&mut core, gid, pin(ids[3], 0));
    assert_eq!(core.status, "Choose an output on a node inside the group.");
    set_result_cmd(&mut core, gid, pin(ids[2], 0));
    assert_eq!(core.status, "That is already this group's result.");
    assert!(core.pending.is_empty());
}

#[test]
fn set_result_on_a_nested_group_moves_the_outer_result_in_one_step() {
    let (mut core, ids, outer, inner) = nested_core();
    // Inner = {terrace}; make Outer's result Inner's too, then move Inner's result.
    let g = core.project.graph.clone();
    let mut og = g.groups[&outer].clone();
    og.exit = Some(pin(ids[2], 0));
    core.apply(Action::SetGroup {
        old: g.groups[&outer].clone(),
        new: og,
    });
    let m = NodeId(core.project.graph.next_id);
    mask_node_cmd(&mut core, ids[2], None);
    drain(&mut core);
    // Masking the terrace already moved both results onto its Layer With Mask; set Inner's
    // back to the terrace and Outer's follows.
    assert_eq!(core.graph().groups[&outer].exit, Some(pin(m, 0)));
    let steps = core.project.history.log.len();
    set_result_cmd(&mut core, inner, pin(ids[2], 0));
    drain(&mut core);
    assert_eq!(core.project.history.log.len(), steps + 1, "one step");
    assert_eq!(core.graph().groups[&inner].exit, Some(pin(ids[2], 0)));
    assert_eq!(core.graph().groups[&outer].exit, Some(pin(ids[2], 0)));
    core.undo();
    assert_eq!(core.graph().groups[&outer].exit, Some(pin(m, 0)));
}

#[test]
fn cutting_out_another_group_is_one_step() {
    let (mut core, ids, steps) = setup();
    let mut g = core.project.graph.clone();
    // A second group after Steps: Tidy = {remap}.
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Tidy", &[ids[3]])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let tidy = GroupId(steps.0 + 1);
    core.project.graph = g;
    let before = core.project.graph.clone();
    let mut cv = CanvasView::default();
    cut_out_cmd(&mut core, &mut cv, tidy, steps);
    drain(&mut core);
    let g = core.graph();
    let m = masking_node(g, tidy).unwrap();
    let o = overlay_for(g, &core.registry, tidy).unwrap();
    assert!(o.invert);
    assert_eq!(g.nodes[&o.source.node].type_id, "change_mask");
    assert_eq!(
        g.input_wire(pin(o.source.node, 1)).map(|w| w.from),
        Some(pin(ids[2], 0)),
        "after = Steps' result"
    );
    assert_eq!(g.input_wire(pin(m, 2)).map(|w| w.from), Some(o.source));
    assert_eq!(
        core.status,
        "“Tidy” now leaves alone the land “Steps” changed."
    );
    core.undo();
    let mut now = core.project.graph.clone();
    now.next_id = before.next_id;
    assert_eq!(now, before);
}

#[test]
fn the_effective_mask_is_what_layer_with_mask_blends_by() {
    let f = Field::from_fn(8, 8, tir_core::Extent::square(8.0), |x, _| x as f32 / 7.0);
    let o = MaskOverlay {
        source: pin(NodeId(1), 0),
        invert: true,
        strength: 0.5,
        soften_m: 0.0,
    };
    let m = effective_mask(Value::Mask(std::sync::Arc::new(f.clone())), &o, 1.0).unwrap();
    for (a, b) in m.data.iter().zip(&f.data) {
        assert!((a - (1.0 - b) * 0.5).abs() < 1e-6);
    }
    // A height is clamped to 0–1 first, as the wire does.
    let h = Field::from_fn(8, 8, tir_core::Extent::square(8.0), |x, _| {
        x as f32 * 0.25 - 0.5
    });
    let o = MaskOverlay {
        invert: false,
        strength: 1.0,
        ..o
    };
    let m = effective_mask(Value::Height(std::sync::Arc::new(h)), &o, 1.0).unwrap();
    let row: Vec<f32> = (0..8).map(|x| m.get(x, 0)).collect();
    assert_eq!(row, vec![0.0, 0.0, 0.0, 0.25, 0.5, 0.75, 1.0, 1.0]);
    // Colour is not a mask.
    let c = tir_core::ColourField::new(2, 2, tir_core::Extent::square(2.0));
    assert!(effective_mask(Value::Colour(std::sync::Arc::new(c)), &o, 1.0).is_none());
}

#[test]
fn outliner_lists_nested_groups_as_a_tree() {
    let mut g = Graph::new();
    let ids: Vec<NodeId> = (0..4)
        .map(|i| g.add_node("t", Params::new(), [i as f32 * 100.0, 0.0]))
        .collect();
    let group = |g: &mut Graph, name: &str, n: &[NodeId]| {
        tir_core::groups::group_nodes(g, &tir_nodes::registry(), name, n)
            .unwrap()
            .apply(g)
            .unwrap();
    };
    group(&mut g, "Outer", &ids[0..2]); // 1
    group(&mut g, "Other", &ids[2..3]); // 2
    group(&mut g, "Inner", &ids[1..2]); // 3, inside Outer
    let rows = outliner_rows(&g);
    use Row::{Group as G, Node as N};
    assert_eq!(
        rows,
        vec![
            (0, G(GroupId(1))),
            (1, G(GroupId(3))),
            (2, N(ids[1])),
            (1, N(ids[0])),
            (0, G(GroupId(2))),
            (1, N(ids[2])),
            (0, N(ids[3])),
        ]
    );
}

/// A Plane, a Path with two named paths and a Paint Mask with one stroke, the Path and the
/// Paint Mask in a group "Tools".
fn tools_core() -> (Core, NodeId, NodeId, GroupId) {
    use tir_core::{BrushSettings, Path as P, PathList, PathPoint, StrokeMode};
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let plane = g.add_node(
        "plane",
        reg.schema("plane").unwrap().default_params(),
        [0.0; 2],
    );
    let mut params = reg.schema(PATH).unwrap().default_params();
    let mut ridge = P::named("Ridge");
    ridge.points = vec![
        PathPoint::new([100.0, 100.0], 300.0, 200.0),
        PathPoint::new([900.0, 500.0], 300.0, 200.0),
    ];
    let mut spur = P::named("Spur");
    spur.points = vec![PathPoint::new([400.0, 800.0], 300.0, 200.0)];
    params.insert(
        tir_core::PATHS_PARAM.into(),
        ParamValue::Paths(PathList::new(vec![ridge, spur])),
    );
    let path = g.add_node(PATH, params, [200.0, 0.0]);
    let mut params = reg.schema(PAINT_MASK).unwrap().default_params();
    params.insert("name".into(), ParamValue::Text("Lake shore".into()));
    params.insert("colour".into(), ParamValue::Enum("Blue".into()));
    let mut stroke = BrushSettings::default().stroke(StrokeMode::Paint);
    stroke.points = vec![[500.0, 500.0], [600.0, 500.0]];
    params.insert(
        tir_core::action::STROKES_PARAM.into(),
        ParamValue::Strokes(tir_core::StrokeList::default().with(stroke)),
    );
    let mask = g.add_node(PAINT_MASK, params, [200.0, 300.0]);
    let gid = g.next_group_id();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Tools", &[path, mask])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let _ = plane;
    let mut p = Project::new("t");
    p.graph = g;
    (core_of(p), path, mask, gid)
}

#[test]
fn the_outliner_lists_paths_and_painted_layers_under_their_nodes() {
    let (core, path, mask, gid) = tools_core();
    let g = core.graph();
    let plane = *g.nodes.keys().next().unwrap();
    use Row::{Group as G, Layer, Node as N};
    assert_eq!(
        outliner_rows(g),
        vec![
            (0, G(gid)),
            (1, N(path)),
            (
                2,
                Row::Path {
                    node: path,
                    path: 0
                }
            ),
            (
                2,
                Row::Path {
                    node: path,
                    path: 1
                }
            ),
            (1, N(mask)),
            (2, Layer(mask)),
            (0, N(plane)),
        ]
    );
    assert_eq!(path_row_label(g, path, 0).unwrap(), "Ridge (2 points)");
    assert_eq!(path_row_label(g, path, 1).unwrap(), "Spur (1 point)");
    assert_eq!(path_row_label(g, path, 2), None);
    assert_eq!(
        layer_row_label(g, mask).unwrap(),
        "Lake shore, blue, 1 stroke"
    );
    // A Path with no paths yet has no rows under it; an unnamed layer says so.
    let mut g = g.clone();
    g.node_mut(path).unwrap().params.insert(
        tir_core::PATHS_PARAM.into(),
        ParamValue::Paths(Default::default()),
    );
    g.node_mut(mask)
        .unwrap()
        .params
        .insert("name".into(), ParamValue::Text(" ".into()));
    assert!(
        !outliner_rows(&g)
            .iter()
            .any(|r| matches!(r.1, Row::Path { .. }))
    );
    assert!(
        layer_row_label(&g, mask)
            .unwrap()
            .starts_with("Unnamed layer, blue")
    );
}

#[test]
fn clicking_a_path_or_layer_row_selects_it_ready_to_edit() {
    let (mut core, path, mask, gid) = tools_core();
    core.mark_saved();
    let mut cv = CanvasView::default();
    let mut paths = crate::path_ui::PathState::default();
    let depth = core.project.history.undo_depth();
    select_row(
        &mut core,
        &mut cv,
        &mut paths,
        Row::Path {
            node: path,
            path: 1,
        },
    );
    assert_eq!(core.selected, Some(path));
    assert!(cv.look_at.is_some(), "brought into view on the canvas");
    assert_eq!(
        crate::path_ui::path_node(&core),
        Some(path),
        "the editor is on"
    );
    assert_eq!(paths.active_for(path), Some(1));
    // A tool the palette's Select put away comes back for a layer row.
    core.selected = Some(mask);
    core.tool_put_away = Some(mask);
    assert_eq!(crate::paint_ui::brush_node(&core), None);
    select_row(&mut core, &mut cv, &mut paths, Row::Layer(mask));
    assert_eq!(crate::paint_ui::brush_node(&core), Some(mask));
    // Selecting is never an edit.
    assert_eq!(core.project.history.undo_depth(), depth);
    assert!(!core.is_dirty());
    // A locked group's rows still select (to look), and its node still refuses edits.
    let a = lock_group_action(core.graph(), gid, true).unwrap();
    core.apply(a);
    select_row(
        &mut core,
        &mut cv,
        &mut paths,
        Row::Path {
            node: path,
            path: 0,
        },
    );
    assert_eq!(core.selected, Some(path));
    assert_eq!(paths.active_for(path), Some(0));
    let before = core.project.graph.clone();
    crate::path_ui::commit(&mut core, path, "Delete path", Default::default());
    assert_eq!(core.project.graph, before);
    assert_eq!(core.status, crate::LOCKED);
    // Hidden: the rows stay, and still select.
    let a = show_group_action(core.graph(), gid, false).unwrap();
    core.apply(a);
    assert!(core.graph().is_bypassed(path));
    assert!(outliner_rows(core.graph()).contains(&(2, Row::Layer(mask))));
    select_row(&mut core, &mut cv, &mut paths, Row::Layer(mask));
    assert_eq!(core.selected, Some(mask));
}

#[test]
fn hiding_a_group_bypasses_it_in_the_cook_and_undoes() {
    let (mut core, ids, gid) = setup();
    let shown = cooks(&core, ids[3]).unwrap();
    let steps = core.project.history.log.len();
    let rev = core.cook_rev;
    core.apply(show_group_action(core.graph(), gid, false).unwrap());
    assert!(core.cook_rev > rev, "hiding recooks");
    assert_eq!(core.project.history.log.len(), steps + 1);
    assert!(
        show_group_action(core.graph(), gid, false).is_none(),
        "already hidden"
    );
    let hidden = cooks(&core, ids[3]).unwrap();
    // The same as bypassing every node in it, without touching their own Bypass.
    let mut g = core.project.graph.clone();
    g.groups.get_mut(&gid).unwrap().hidden = false;
    for n in [ids[1], ids[2]] {
        g.node_mut(n).unwrap().bypass = true;
    }
    let mut p = Project::new("t");
    p.graph = g;
    assert_eq!(hidden.data, cooks(&core_of(p), ids[3]).unwrap().data);
    assert_ne!(hidden.data, shown.data);
    assert!(!core.graph().nodes[&ids[1]].bypass);
    core.undo();
    assert!(!core.graph().groups[&gid].hidden);
    assert_eq!(cooks(&core, ids[3]).unwrap().data, shown.data);
}

#[test]
fn locking_from_the_outliner_is_undoable_and_blocks_edits() {
    let (mut core, ids, gid) = setup();
    let rev = core.cook_rev;
    core.apply(lock_group_action(core.graph(), gid, true).unwrap());
    assert_eq!(core.cook_rev, rev, "a lock does not recook");
    let before = core.graph().clone();
    core.set_param(ids[1], "seed", tir_core::ParamValue::Int(4321));
    assert_eq!(core.status, crate::LOCKED);
    assert_eq!(*core.graph(), before, "nothing changed");
    // Hiding and soloing a locked group still work.
    core.apply(show_group_action(core.graph(), gid, false).unwrap());
    assert!(core.graph().groups[&gid].hidden);
    solo_group(&mut core, gid);
    assert_eq!(core.solo, Some(ids[2]));
    // A node outside the group can be locked on its own.
    core.apply(lock_node_action(core.graph(), ids[0], true).unwrap());
    assert!(core.graph().is_locked(ids[0]));
    core.status.clear();
    core.apply(Action::Disconnect {
        wire: core.graph().input_wire(pin(ids[4], 0)).unwrap(),
    });
    assert!(
        core.status.is_empty(),
        "wires out of a locked node may change"
    );
    core.undo();
    core.undo();
    core.undo();
    assert!(!core.graph().is_locked(ids[0]));
    core.undo();
    assert!(!core.graph().groups[&gid].locked);
}

#[test]
fn soloing_a_group_shows_its_result_and_is_not_saved() {
    let (mut core, ids, gid) = setup();
    let edits = core.project.history.log.len();
    let rev = core.cook_rev;
    solo_group(&mut core, gid);
    assert_eq!(core.solo, Some(ids[2]), "the group's result");
    assert!(core.cook_rev > rev);
    assert!(!core.is_dirty() && core.project.history.log.len() == edits);
    solo_group(&mut core, gid);
    assert_eq!(core.solo, None, "a second click shows everything again");
    // A group with no result says so.
    let mut g = core.project.graph.clone();
    g.groups.get_mut(&gid).unwrap().exit = None;
    core.project.graph = g;
    solo_group(&mut core, gid);
    assert_eq!(core.solo, None);
    assert!(core.status.contains("Set result"));
}

#[test]
fn bypass_all_is_one_step_and_toggles_back() {
    let (mut core, ids, gid) = setup();
    let steps = core.project.history.log.len();
    // One member already bypassed: the first click bypasses the rest.
    core.apply(Action::SetBypass {
        node: ids[1],
        old: false,
        new: true,
    });
    let a = bypass_all_action(core.graph(), gid).unwrap();
    core.apply(a);
    assert_eq!(core.project.history.log.len(), steps + 2);
    assert!(all_bypassed(core.graph(), gid));
    let a = bypass_all_action(core.graph(), gid).unwrap();
    core.apply(a);
    assert!(!core.graph().nodes[&ids[1]].bypass && !core.graph().nodes[&ids[2]].bypass);
    core.undo();
    assert!(all_bypassed(core.graph(), gid));
}

#[test]
fn selecting_from_the_outliner_goes_up_to_where_the_group_shows() {
    let (mut core, _, gid) = setup();
    let mut cv = CanvasView::default();
    cv.enter(core.graph(), Some(gid));
    select_and_frame(&mut core, &mut cv, gid);
    assert_eq!(cv.view, None, "looking inside it hid its frame");
    assert_eq!(cv.selected_group, Some(gid));
    assert!(cv.look_at.is_some());
}

#[test]
fn a_collapsed_masked_group_shows_its_mask_wired_into_the_mask_pin() {
    let (mut core, ids, gid) = setup();
    let mut cv = CanvasView::default();
    mask_group_cmd(&mut core, &mut cv, gid, Some(pin(ids[4], 0)));
    drain(&mut core);
    let mut g = core.project.graph.clone();
    g.groups.get_mut(&gid).unwrap().collapsed = true;
    let mut snarl = egui_snarl::Snarl::new();
    let (sids, pins) = crate::canvas::update_snarl(&mut snarl, &g, None);
    let last = pins[&gid].inputs.len() - 1;
    let to = egui_snarl::InPinId {
        node: sids[&Item::Group(gid)],
        input: last,
    };
    let from = egui_snarl::OutPinId {
        node: sids[&Item::Node(ids[4])],
        output: 0,
    };
    assert!(snarl.wires().any(|w| w == (from, to)));
}

/// What the overlay shows is what the Layer With Mask blended by, with every setting on.
#[test]
fn the_overlay_matches_the_blend_the_node_made() {
    use tir_core::ParamValue::{Bool, Float};
    let (mut core, ids, gid) = setup();
    let mut cv = CanvasView::default();
    mask_group_cmd(&mut core, &mut cv, gid, Some(pin(ids[4], 0)));
    drain(&mut core);
    let m = masking_node(core.graph(), gid).unwrap();
    core.set_param(m, "invert", Bool(true));
    core.set_param(m, "strength", Float(0.7));
    core.set_param(m, "soften_m", Float(300.0));
    let g = core.project.graph.clone();
    let o = overlay_for(&g, &core.registry, gid).unwrap();
    let engine = tir_core::Engine::new(tir_nodes::shared_registry());
    let target = tir_core::CookTarget::square(65, core.project.meta.extent);
    let cook = |n: NodeId| {
        let (v, _) = engine
            .cook(&g, n, &target, &tir_core::CancelToken::new(), None)
            .unwrap();
        v
    };
    let (a, b, out) = (cook(ids[0]), cook(ids[2]), cook(m));
    let shown =
        effective_mask(cook(ids[4])[0].clone(), &o, 65.0 / target.extent.size_m[0]).unwrap();
    let (a, b, out) = (
        a[0].field().unwrap(),
        b[0].field().unwrap(),
        out[0].field().unwrap(),
    );
    let mut checked = 0;
    for i in 0..a.data.len() {
        let d = b.data[i] - a.data[i];
        if d.abs() > 5.0 {
            let t = (out.data[i] - a.data[i]) / d;
            assert!(
                (t - shown.data[i]).abs() < 1e-3,
                "cell {i}: {t} vs {}",
                shown.data[i]
            );
            checked += 1;
        }
    }
    assert!(checked > 100);
}

#[test]
fn the_cook_worker_sends_the_selected_groups_mask() {
    let (mut core, ids, gid) = setup();
    let mut cv = CanvasView::default();
    mask_group_cmd(&mut core, &mut cv, gid, Some(pin(ids[4], 0)));
    drain(&mut core);
    let g = core.project.graph.clone();
    let o = overlay_for(&g, &core.registry, gid).unwrap();
    let engine = std::sync::Arc::new(tir_core::Engine::new(tir_nodes::shared_registry()));
    let worker = crate::cook::CookWorker::spawn(engine.clone());
    let target = tir_core::CookTarget::square(33, core.project.meta.extent);
    worker.request(crate::cook::CookRequest {
        rev: 1,
        graph: g.clone(),
        node: ids[3],
        target,
        project_dir: None,
        thumbs: vec![],
        thumb_res: 16,
        colour_node: None,
        water_node: None,
        coarse_res: None,
        mask_overlay: Some(o.clone()),
        overlay_rev: 7,
        material: None,
        live: false,
    });
    let t0 = std::time::Instant::now();
    let resp = loop {
        if let Some(r) = worker.poll() {
            break r;
        }
        assert!(t0.elapsed().as_secs() < 60, "no cook");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let got = resp.mask.expect("a mask");
    assert!(got.data.iter().any(|v| *v > 0.5) && got.data.iter().any(|v| *v < 0.5));
    let (v, _) = engine
        .cook(&g, ids[4], &target, &tir_core::CancelToken::new(), None)
        .unwrap();
    let want = effective_mask(v[0].clone(), &o, 33.0 / target.extent.size_m[0]).unwrap();
    assert_eq!(got.data, want.data);
    assert_eq!((resp.overlay, resp.overlay_rev), (Some(o), 7), "tagged");
}

/// Cook `node` of the core's graph at a small size.
fn cooks(core: &Core, node: NodeId) -> Result<Field, String> {
    let engine = tir_core::Engine::new(tir_nodes::shared_registry());
    let t = tir_core::CookTarget::square(33, core.project.meta.extent);
    let (v, _) = engine
        .cook(core.graph(), node, &t, &tir_core::CancelToken::new(), None)
        .map_err(|e| e.to_string())?;
    Ok((**v[0].field().unwrap()).clone())
}

/// Apply what a command queued as one step, check it cooks, then that undo restores
/// `before` exactly, redo gives the same graph, and the log replays to it.
fn one_step_that_cooks(core: &mut Core, before: &Graph) {
    let steps = core.project.history.log.len();
    assert!(!core.pending.is_empty(), "refused: {}", core.status);
    drain(core);
    assert_eq!(core.project.history.log.len(), steps + 1, "{}", core.status);
    let after = core.project.graph.clone();
    let result = after.result_node().unwrap();
    cooks(core, result).expect("cooks");
    core.undo();
    let mut now = core.project.graph.clone();
    now.next_id = before.next_id;
    assert_eq!(now, *before, "undo");
    core.redo();
    assert_eq!(core.project.graph, after, "redo");
    let mut replayed = before.clone();
    for e in &core.project.history.log {
        e.action.apply(&mut replayed).unwrap();
    }
    replayed.next_id = after.next_id;
    assert_eq!(replayed, after, "log replay");
}

/// noise → warp → terrace → remap (the result) and a height select on the noise; Outer =
/// {warp, terrace, remap}, Inner = {terrace} inside it.
fn nested_core() -> (Core, [NodeId; 5], GroupId, GroupId) {
    let (core, ids, steps) = setup();
    let mut g = core.project.graph.clone();
    tir_core::groups::ungroup(&g, steps)
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let group = |g: &mut Graph, name: &str, n: &[NodeId]| {
        let id = g.next_group_id();
        tir_core::groups::group_nodes(g, &tir_nodes::registry(), name, n)
            .unwrap()
            .apply(g)
            .unwrap();
        id
    };
    let outer = group(&mut g, "Outer", &ids[1..4]);
    let inner = group(&mut g, "Inner", &ids[2..3]);
    assert_eq!(g.groups[&inner].parent, Some(outer));
    let mut p = Project::new("t");
    p.graph = g;
    (core_of(p), ids, outer, inner)
}

#[test]
fn masking_inside_a_nested_group_works_from_every_command() {
    // Mask the inner group.
    let (mut core, ids, outer, inner) = nested_core();
    let before = core.project.graph.clone();
    mask_group_cmd(
        &mut core,
        &mut CanvasView::default(),
        inner,
        Some(pin(ids[4], 0)),
    );
    one_step_that_cooks(&mut core, &before);
    let m = masking_node(core.graph(), inner).unwrap();
    assert!(core.graph().group_nodes(outer).contains(&m));
    // Mask the node inside it.
    let (mut core, ids, _, inner) = nested_core();
    let before = core.project.graph.clone();
    mask_node_cmd(&mut core, ids[2], None);
    one_step_that_cooks(&mut core, &before);
    assert_eq!(core.graph().group_of(NodeId(before.next_id)), Some(inner));
    // Cut a group at the top level out of a group inside another: Mesas = {warp} at the
    // top, Outer = {terrace, remap}, Dunes = {terrace} inside Outer.
    let (core, ids, _) = setup();
    let mut g = core.project.graph.clone();
    tir_core::groups::ungroup(&g, GroupId(1))
        .unwrap()
        .apply(&mut g)
        .unwrap();
    for (name, n) in [
        ("Mesas", &ids[1..2]),
        ("Outer", &ids[2..4]),
        ("Dunes", &ids[2..3]),
    ] {
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), name, n)
            .unwrap()
            .apply(&mut g)
            .unwrap();
    }
    let (mesas, outer, dunes) = (GroupId(1), GroupId(2), GroupId(3));
    assert_eq!(g.groups[&dunes].parent, Some(outer));
    let mut p = Project::new("t");
    p.graph = g;
    let mut core = core_of(p);
    let before = core.project.graph.clone();
    cut_out_cmd(&mut core, &mut CanvasView::default(), dunes, mesas);
    one_step_that_cooks(&mut core, &before);
    let change = NodeId(before.next_id);
    assert_eq!(core.graph().group_of(change), Some(outer), "beside Dunes");
    assert!(masking_node(core.graph(), dunes).is_some());
}

#[test]
fn an_empty_mask_pin_cooks_as_the_whole_group_even_inverted() {
    let (mut core, ids, gid) = setup();
    let unmasked = cooks(&core, ids[3]).unwrap();
    mask_group_cmd(&mut core, &mut CanvasView::default(), gid, None);
    drain(&mut core);
    let m = masking_node(core.graph(), gid).unwrap();
    assert!(core.graph().input_wire(pin(m, MASK_INPUT)).is_none());
    let masked = cooks(&core, core.graph().result_node().unwrap()).expect("cooks");
    for (a, b) in masked.data.iter().zip(&unmasked.data) {
        assert!((a - b).abs() < 1e-3, "{a} vs {b}");
    }
    // Invert with nothing wired is ignored: still the whole group, not none of it.
    core.set_param(m, "invert", tir_core::ParamValue::Bool(true));
    let inverted = cooks(&core, core.graph().result_node().unwrap()).unwrap();
    assert_eq!(inverted.data, masked.data);
    // Once a mask is wired, Invert works again.
    let reg = core.registry.clone();
    let a = crate::canvas::wire_action(core.graph(), &reg, pin(ids[4], 0), pin(m, MASK_INPUT));
    core.apply(a.unwrap().0);
    let wired = cooks(&core, core.graph().result_node().unwrap()).unwrap();
    assert_ne!(wired.data, masked.data);
}

#[test]
fn a_masked_group_changes_or_removes_its_mask_instead_of_stacking() {
    let (mut core, ids, gid) = setup();
    let before = core.project.graph.clone();
    mask_group_cmd(
        &mut core,
        &mut CanvasView::default(),
        gid,
        Some(pin(ids[4], 0)),
    );
    drain(&mut core);
    let m = masking_node(core.graph(), gid).unwrap();
    let into_mask = |c: &Core| c.graph().input_wire(pin(m, MASK_INPUT)).map(|w| w.from);
    let steps = core.project.history.log.len();
    // Change mask: one step each, the same Layer With Mask.
    // A height goes in through a Normalize, which goes again with the next change.
    change_mask_cmd(&mut core, gid, Some(pin(ids[0], 0)));
    drain(&mut core);
    let norm = into_mask(&core).unwrap().node;
    assert_eq!(core.graph().nodes[&norm].type_id, "normalize");
    assert_eq!(
        core.graph().input_wire(pin(norm, 0)).map(|w| w.from),
        Some(pin(ids[0], 0))
    );
    change_mask_cmd(&mut core, gid, None);
    drain(&mut core);
    assert_eq!(into_mask(&core), None);
    assert!(!core.graph().nodes.contains_key(&norm));
    assert_eq!(core.project.history.log.len(), steps + 2);
    let lwm = |c: &Core| {
        c.graph()
            .nodes
            .values()
            .filter(|n| n.type_id == LAYER_WITH_MASK)
            .count()
    };
    assert_eq!(lwm(&core), 1, "no stacking");
    // Remove mask: one step back to the unmasked wiring.
    remove_mask_cmd(&mut core, gid);
    drain(&mut core);
    assert_eq!(core.project.history.log.len(), steps + 3);
    let mut now = core.project.graph.clone();
    now.next_id = before.next_id;
    assert_eq!(now, before);
    core.undo();
    assert_eq!(masking_node(core.graph(), gid), Some(m));
}

/// Steps and Tidy = {remap}, Tidy cut out of Steps: (core, Tidy, its Layer With Mask, the
/// Change Mask, the graph before the cut).
fn cut_out_core() -> (Core, GroupId, NodeId, NodeId, Graph) {
    let (mut core, ids, steps) = setup();
    let mut g = core.project.graph.clone();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Tidy", &[ids[3]])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let tidy = GroupId(steps.0 + 1);
    core.project.graph = g;
    let before = core.project.graph.clone();
    cut_out_cmd(&mut core, &mut CanvasView::default(), tidy, steps);
    drain(&mut core);
    let lwm = masking_node(core.graph(), tidy).unwrap();
    let change = core
        .graph()
        .input_wire(pin(lwm, MASK_INPUT))
        .unwrap()
        .from
        .node;
    (core, tidy, lwm, change, before)
}

#[test]
fn deleting_a_cut_out_mask_or_its_group_takes_the_change_mask_too() {
    // Delete the group and its nodes.
    let (mut core, tidy, _, change, _) = cut_out_core();
    let masked = core.project.graph.clone();
    let a = groups_ui::delete_group_and_nodes(core.graph(), tidy).unwrap();
    core.apply(a);
    assert!(!core.graph().nodes.contains_key(&change));
    core.undo();
    assert_eq!(core.project.graph, masked, "one undo step");
    // Delete just its Layer With Mask.
    let (mut core, _, lwm, change, _) = cut_out_core();
    let masked = core.project.graph.clone();
    core.remove_node(lwm);
    assert!(!core.graph().nodes.contains_key(&change));
    core.undo();
    assert_eq!(core.project.graph, masked, "one undo step");
    // A Change Mask that also feeds something else stays.
    let (mut core, _, lwm, change, _) = cut_out_core();
    let other = core.add_node("blend", [0.0, 600.0]).unwrap();
    core.apply(Action::Connect {
        wire: tir_core::Wire {
            from: pin(change, 0),
            to: pin(other, 2),
        },
    });
    core.remove_node(lwm);
    assert!(core.graph().nodes.contains_key(&change));
}

#[test]
fn cut_out_choices_are_worked_out_once_per_edit() {
    let (mut core, tidy, _, _, _) = cut_out_core();
    let mut cv = CanvasView::default();
    let first = cut_out_choices(&core, &mut cv, tidy);
    assert_eq!(first.len(), 1);
    // A change behind the edit counter's back is not seen: the answer is the cached one.
    core.project.graph.groups.get_mut(&GroupId(1)).unwrap().name = "Renamed".into();
    assert_eq!(cut_out_choices(&core, &mut cv, tidy), first);
    // An edit makes it work them out again.
    let g = core.graph();
    let mut new = g.groups[&GroupId(1)].clone();
    new.name = "Steps again".into();
    let old = g.groups[&GroupId(1)].clone();
    core.apply(Action::SetGroup { old, new });
    assert_eq!(cut_out_choices(&core, &mut cv, tidy)[0].1, "Steps again");
}

/// Every piece of text drawn by `add` in one headless frame.
fn drawn_text(add: impl FnMut(&mut Ui)) -> String {
    let ctx = egui::Context::default();
    let mut add = add;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| add(ui));
    out.textures_delta.clear();
    let mut text = String::new();
    for s in out.shapes {
        if let egui::Shape::Text(t) = s.shape {
            text.push_str(t.galley.text());
            text.push('\n');
        }
    }
    text
}

#[test]
fn refusals_are_written_under_the_greyed_out_item() {
    let why = "Mask the land before the water: put Rivers after this group.";
    let text = drawn_text(|ui| {
        menu_or_refusal(ui, "Mask this group…", "help", Some(why.into()), |_| {});
    });
    assert!(
        text.contains("Mask this group…") && text.contains(why),
        "{text}"
    );
}

#[test]
fn showing_a_mask_is_not_a_terrain_change_and_stale_masks_are_dropped() {
    let (mut core, ids, gid) = setup();
    mask_group_cmd(
        &mut core,
        &mut CanvasView::default(),
        gid,
        Some(pin(ids[4], 0)),
    );
    drain(&mut core);
    let o = overlay_for(core.graph(), &core.registry, gid).unwrap();
    let cook_rev = core.cook_rev;
    let mut mv = MaskView::default();
    assert!(mv.follow(Some(o.clone())));
    assert!(!mv.follow(Some(o.clone())), "no change");
    assert_eq!(
        core.cook_rev, cook_rev,
        "no recook of the terrain, no Unreal push"
    );
    assert!(mv.needs_cook());
    // A mask cooked for other settings (or none) is dropped.
    let other = MaskOverlay {
        invert: true,
        ..o.clone()
    };
    let f = Arc::new(Field::new(2, 2, tir_core::Extent::square(2.0)));
    mv.accept(mv.rev, &Some(other), Some(f.clone()), false);
    mv.accept(mv.rev, &None, Some(f.clone()), false);
    assert!(mv.mask.is_none() && mv.needs_cook());
    // A quick pass shows at once; only the full one counts as cooked.
    mv.accept(mv.rev, &Some(o.clone()), Some(f.clone()), true);
    assert!(mv.mask.is_some() && mv.needs_cook());
    mv.accept(mv.rev, &Some(o), Some(f), false);
    assert!(!mv.needs_cook());
    // Turning the view off needs no cook.
    assert!(mv.follow(None));
    assert!(mv.mask.is_none() && !mv.needs_cook());
}

/// Selecting a node whose first output is a mask shows that mask on the terrain (the
/// viewport's Mask view, whatever overlay was chosen), cooked by the worker while the UI
/// goes on, and never as a terrain change. Selecting another node puts it away.
#[test]
fn selecting_a_mask_node_shows_its_mask_without_a_terrain_change() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut app) = crate::test_app() else {
        eprintln!("no wgpu adapter: skipping the app wiring test");
        return;
    };
    let reg = tir_nodes::shared_registry();
    let mut p = Project::new("Mask view");
    let mut add = |t: &str| {
        p.graph
            .add_node(t, reg.schema(t).unwrap().default_params(), [0.0; 2])
    };
    let hills = add("fractal_noise");
    let slope = add("slope_select");
    p.graph.connect(pin(hills, 0), pin(slope, 0)).unwrap();
    p.graph.output = Some(hills);
    app.core.load_project(p);
    app.viewport.settings.overlay = tir_viewport::Overlay::None;
    let cook_rev = app.core.cook_rev;
    app.core.selected = Some(slope);
    app.follow_mask_overlay();
    let source = |app: &TirApp| app.mask_view.overlay.as_ref().map(|o| o.source);
    assert_eq!(source(&app), Some(pin(slope, 0)));
    assert!(app.viewport.show_mask, "shown whatever overlay is chosen");
    assert!(app.mask_view.needs_cook());
    assert_eq!(
        app.core.cook_rev, cook_rev,
        "no terrain change, no Unreal push"
    );
    // The worker cooks the mask; the UI only polls for it.
    app.request_cook();
    let ctx = egui::Context::default();
    let t0 = std::time::Instant::now();
    while app.mask_view.needs_cook() || app.mask_view.mask.is_none() {
        assert!(t0.elapsed().as_secs() < 120, "the mask never arrived");
        std::thread::sleep(std::time::Duration::from_millis(20));
        app.poll_cook(&ctx);
    }
    let t = tir_core::CookTarget::square(app.cook_res(), app.core.project.meta.extent);
    // The same engine and backend as the worker's: the same bytes.
    let (v, _) = app
        .engine
        .cook(
            app.core.graph(),
            slope,
            &t,
            &tir_core::CancelToken::new(),
            None,
        )
        .unwrap();
    assert_eq!(
        app.mask_view.mask.as_ref().unwrap().data,
        v[0].field().unwrap().data,
        "the mask as it is"
    );
    assert_eq!(app.core.cook_rev, cook_rev);
    // Selecting the hills (a Height node) puts the mask away.
    app.core.selected = Some(hills);
    app.follow_mask_overlay();
    assert_eq!(source(&app), None);
    assert!(!app.viewport.show_mask);
}

#[test]
fn every_outliner_symbol_is_in_the_default_fonts() {
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear();
    for s in OUTLINER_SYMBOLS {
        for c in s.chars() {
            assert!(
                crate::glyph_tests::drawable(&ctx, c),
                "{c:?} in {s:?} would draw as a box"
            );
        }
    }
}

#[test]
fn hiding_then_showing_leaves_no_step_and_nothing_unsaved() {
    let (mut core, _, gid) = setup();
    assert!(!core.is_dirty());
    let depth = core.project.history.undo_depth();
    let log = core.project.history.log.len();
    core.apply(show_group_action(core.graph(), gid, false).unwrap());
    assert!(core.is_dirty());
    core.apply(show_group_action(core.graph(), gid, true).unwrap());
    assert!(!core.is_dirty(), "back as it was");
    assert_eq!(core.project.history.undo_depth(), depth, "no undo entry");
    assert_eq!(core.project.history.log.len(), log);
    assert!(!core.project.history.can_undo());
    // The same for lock then unlock.
    core.apply(lock_group_action(core.graph(), gid, true).unwrap());
    core.apply(lock_group_action(core.graph(), gid, false).unwrap());
    assert!(!core.is_dirty());
    assert_eq!(core.project.history.undo_depth(), depth);
    // A toggle after another edit is its own step: undo takes off just the hide.
    let old = core.graph().groups[&gid].clone();
    let mut renamed = old.clone();
    renamed.name = "Renamed".into();
    core.apply(Action::SetGroup { old, new: renamed });
    core.apply(show_group_action(core.graph(), gid, false).unwrap());
    assert_eq!(core.project.history.undo_depth(), depth + 2);
    core.undo();
    let g = core.graph();
    assert!(!g.groups[&gid].hidden && g.groups[&gid].name == "Renamed");
}

#[test]
fn removing_a_node_that_feeds_a_locked_node_is_refused() {
    let (mut core, ids, _) = setup();
    // The noise feeds the warp (in Steps) and the height select; lock the select.
    core.apply(lock_node_action(core.graph(), ids[4], true).unwrap());
    let before = core.project.graph.clone();
    core.remove_node(ids[0]);
    assert_eq!(
        core.project.graph, before,
        "its wire into the locked node stays"
    );
    assert_eq!(core.status, crate::LOCKED);
    // Unlocked, it goes.
    core.apply(lock_node_action(core.graph(), ids[4], false).unwrap());
    core.remove_node(ids[0]);
    assert!(!core.graph().nodes.contains_key(&ids[0]));
}

#[test]
fn locked_messages_point_to_where_the_lock_can_be_undone() {
    let (mut core, ids, _) = setup();
    core.apply(lock_node_action(core.graph(), ids[1], true).unwrap());
    core.mode = crate::Mode::Learning;
    core.set_param(ids[1], "seed", tir_core::ParamValue::Int(4321));
    assert_eq!(core.status, crate::LOCKED_ELSEWHERE);
    assert!(core.status.contains("Advanced"));
    core.mode = crate::Mode::Advanced;
    core.set_param(ids[1], "seed", tir_core::ParamValue::Int(4321));
    assert_eq!(core.status, crate::LOCKED);
}

#[test]
fn new_seeds_skip_locked_nodes_and_say_how_many() {
    let (mut core, ids, gid) = setup();
    let seed = |c: &Core, n: NodeId| c.graph().nodes[&n].params.get("seed").cloned();
    core.apply(lock_group_action(core.graph(), gid, true).unwrap());
    let (warp, noise) = (seed(&core, ids[1]), seed(&core, ids[0]));
    core.new_seeds_for_everything();
    assert_eq!(seed(&core, ids[1]), warp, "the locked warp keeps its seed");
    assert_ne!(
        seed(&core, ids[0]),
        noise,
        "the noise outside gets a new one"
    );
    assert!(
        core.status.contains("except 1 locked node"),
        "{}",
        core.status
    );
}

#[test]
fn a_change_made_while_a_step_is_open_keeps_the_project_unsaved() {
    let (mut core, _, gid) = setup();
    let rev = core.revision;
    core.apply(show_group_action(core.graph(), gid, false).unwrap());
    // Something outside the history, such as Save light and camera.
    core.mark_changed();
    core.apply(show_group_action(core.graph(), gid, true).unwrap());
    assert!(
        core.is_dirty(),
        "the light and camera change is still unsaved"
    );
    // The revision only ever goes up, even though the cancelled step wound `edits` back.
    assert_eq!(core.revision, rev + 3);
}

#[test]
fn cut_out_choices_follow_a_cancelled_step() {
    let (mut core, tidy, _, _, _) = cut_out_core();
    let mut cv = CanvasView::default();
    let first = cut_out_choices(&core, &mut cv, tidy);
    // Hide and show again: the graph is as it was, but the cache key has moved on.
    core.apply(show_group_action(core.graph(), GroupId(1), false).unwrap());
    core.apply(show_group_action(core.graph(), GroupId(1), true).unwrap());
    let key = cv.cut_out_cache.as_ref().unwrap().0;
    assert_eq!(cut_out_choices(&core, &mut cv, tidy), first);
    assert_ne!(
        cv.cut_out_cache.as_ref().unwrap().0,
        key,
        "worked out again"
    );
}
