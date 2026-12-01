//! Tests of this module.

use super::*;
use crate::Mode;
use tir_core::Params;

fn pin(node: NodeId, pin: u16) -> PinRef {
    PinRef { node, pin }
}

/// a → b → c → d, with b and c grouped (entry b:0, exit c:0).
fn chain_graph() -> (Graph, [NodeId; 4], GroupId) {
    let mut g = Graph::new();
    let ids = [0.0, 200.0, 400.0, 600.0].map(|x| g.add_node("t", Params::new(), [x, 0.0]));
    for w in ids.windows(2) {
        g.connect(pin(w[0], 0), pin(w[1], 0)).unwrap();
    }
    let a = tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Banks", &ids[1..3]).unwrap();
    a.apply(&mut g).unwrap();
    let gid = *g.groups.keys().next().unwrap();
    (g, ids, gid)
}

fn collapse(g: &mut Graph, id: GroupId) {
    g.groups.get_mut(&id).unwrap().collapsed = true;
}

#[test]
fn derived_pins_are_the_wires_crossing_the_edge_entry_and_exit_first() {
    let (mut g, [_, b, c, d], gid) = chain_graph();
    let grp = &g.groups[&gid];
    assert_eq!(grp.entry, Some(pin(b, 0)));
    assert_eq!(grp.exit, Some(pin(c, 0)));
    let p = derived_pins(&g, gid);
    assert_eq!(p.inputs, vec![pin(b, 0)]);
    assert_eq!(p.outputs, vec![pin(c, 0)]);
    // A second wire out of b to d's second input adds an output pin after the exit.
    g.connect(pin(b, 0), pin(d, 1)).unwrap();
    let p = derived_pins(&g, gid);
    assert_eq!(p.outputs, vec![pin(c, 0), pin(b, 0)]);
    // An unwired entry still shows, so land can be wired into it.
    g.disconnect(pin(b, 0)).unwrap();
    let p = derived_pins(&g, gid);
    assert_eq!(p.inputs, vec![pin(b, 0)]);
    // Wires inside the group are not pins.
    assert!(!p.inputs.contains(&pin(c, 0)));
}

#[test]
fn reps_follow_collapse_and_view() {
    let (mut g, [a, b, _, _], gid) = chain_graph();
    assert_eq!(node_rep(&g, None, a), Rep::Node(a));
    assert_eq!(node_rep(&g, None, b), Rep::Node(b));
    assert_eq!(group_rep(&g, None, gid), Rep::Expanded(gid));
    collapse(&mut g, gid);
    assert_eq!(node_rep(&g, None, b), Rep::Collapsed(gid));
    assert_eq!(group_rep(&g, None, gid), Rep::Collapsed(gid));
    // Inside the group: its members are nodes, the rest is hidden, the group itself too.
    assert_eq!(node_rep(&g, Some(gid), b), Rep::Node(b));
    assert_eq!(node_rep(&g, Some(gid), a), Rep::Hidden);
    assert_eq!(group_rep(&g, Some(gid), gid), Rep::Hidden);
}

#[test]
fn nested_groups_show_as_the_outermost_collapsed_one() {
    let (mut g, [_, b, c, _], outer) = chain_graph();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Inner", &[c])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let inner = g.groups.keys().copied().find(|k| *k != outer).unwrap();
    collapse(&mut g, inner);
    assert_eq!(node_rep(&g, None, c), Rep::Collapsed(inner));
    assert_eq!(node_rep(&g, None, b), Rep::Node(b));
    collapse(&mut g, outer);
    assert_eq!(node_rep(&g, None, c), Rep::Collapsed(outer));
    assert_eq!(group_rep(&g, None, inner), Rep::Collapsed(outer));
    assert_eq!(group_rep(&g, Some(outer), inner), Rep::Collapsed(inner));
    assert_eq!(
        breadcrumb(&g, Some(inner)),
        vec![
            (None, "Graph".to_string()),
            (Some(outer), "Banks".to_string()),
            (Some(inner), "Inner".to_string()),
        ]
    );
}

#[test]
fn breadcrumb_at_the_top_is_just_the_graph() {
    let (g, _, gid) = chain_graph();
    assert_eq!(breadcrumb(&g, None), vec![(None, "Graph".to_string())]);
    assert_eq!(breadcrumb(&g, Some(gid)).len(), 2);
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
}

#[test]
fn frames_wrap_members_and_skip_dragged_nodes() {
    let (g, [a, b, c, _], gid) = chain_graph();
    let rects: HashMap<Item, Rect> = [
        (Item::Node(a), rect(0.0, 0.0, 100.0, 80.0)),
        (Item::Node(b), rect(200.0, 0.0, 100.0, 80.0)),
        (Item::Node(c), rect(400.0, 0.0, 100.0, 80.0)),
    ]
    .into();
    let f = frame_rects(&g, None, &rects, &BTreeSet::new());
    let fr = f[&gid];
    assert!(fr.contains(Pos2::new(250.0, 40.0)) && fr.contains(Pos2::new(450.0, 40.0)));
    assert!(!fr.contains(Pos2::new(50.0, 40.0)));
    assert_eq!(fr.min.y, -FRAME_PAD - TITLE_H);
    let f = frame_rects(&g, None, &rects, &[c].into());
    assert!(!f[&gid].contains(Pos2::new(450.0, 40.0)));
    // Collapsed groups have no frame.
    let mut g = g;
    collapse(&mut g, gid);
    assert!(frame_rects(&g, None, &rects, &BTreeSet::new()).is_empty());
}

/// A node's rect on the canvas, centred on (x, y).
fn at(x: f32, y: f32) -> Rect {
    Rect::from_center_size(Pos2::new(x, y), Vec2::new(100.0, 80.0))
}

#[test]
fn dragging_a_node_into_or_out_of_a_frame_changes_membership_in_one_step() {
    let (g, [a, b, _, d], gid) = chain_graph();
    let frames: BTreeMap<GroupId, Rect> = [(gid, rect(190.0, -40.0, 320.0, 140.0))].into();
    // a dropped inside the frame joins.
    let act = membership_change(&g, None, &[(a, at(250.0, 40.0))], &frames)
        .action
        .unwrap();
    let mut g2 = g.clone();
    act.apply(&mut g2).unwrap();
    assert_eq!(g2.group_of(a), Some(gid));
    assert!(matches!(act, Action::SetGroup { .. }));
    // b dropped outside leaves; it was the entry, so the entry is cleared, and said so.
    let m = membership_change(&g, None, &[(b, at(900.0, 40.0))], &frames);
    assert!(m.note.is_some());
    let mut g3 = g.clone();
    m.action.unwrap().apply(&mut g3).unwrap();
    assert_eq!(g3.group_of(b), None);
    assert_eq!(g3.groups[&gid].entry, None);
    // Dropped where it already belongs: nothing.
    let none = |g: &Graph, n: NodeId, r: Rect| {
        membership_change(g, None, &[(n, r)], &frames)
            .action
            .is_none()
    };
    assert!(none(&g, d, at(900.0, 40.0)));
    assert!(none(&g, b, at(250.0, 40.0)));
    // Still touching the frame it was in: not clearly out, so it stays.
    assert!(none(&g, b, at(150.0, 40.0)));
    // A group never loses its last member.
    let mut g4 = g.clone();
    g4.groups.get_mut(&gid).unwrap().exit = None;
    let act = membership_change(&g4, None, &[(b, at(900.0, 40.0))], &frames)
        .action
        .unwrap();
    act.apply(&mut g4).unwrap();
    let c = *g4.groups[&gid].members.iter().next().unwrap();
    assert!(none(&g4, c, at(900.0, 40.0)));
}

#[test]
fn the_result_node_cannot_be_dragged_out_of_its_group() {
    let (g, [_, _, c, _], gid) = chain_graph();
    let frames: BTreeMap<GroupId, Rect> = [(gid, rect(190.0, -40.0, 320.0, 140.0))].into();
    let m = membership_change(&g, None, &[(c, at(900.0, 40.0))], &frames);
    assert!(m.action.is_none());
    assert_eq!(
        m.note.as_deref(),
        Some("This node is the group's result; set another result first.")
    );
}

#[test]
fn moving_between_sibling_groups_is_one_undo_step() {
    let (mut g, [a, b, _, _], g1) = chain_graph();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Other", &[a])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let g2 = g.groups.keys().copied().find(|k| *k != g1).unwrap();
    let frames: BTreeMap<GroupId, Rect> = [
        (g1, rect(190.0, -40.0, 320.0, 140.0)),
        (g2, rect(-10.0, -40.0, 120.0, 140.0)),
    ]
    .into();
    let act = membership_change(&g, None, &[(b, at(50.0, 40.0))], &frames)
        .action
        .unwrap();
    assert!(matches!(act, Action::Group { .. }));
    let mut after = g.clone();
    act.apply(&mut after).unwrap();
    assert_eq!(after.group_of(b), Some(g2));
    act.invert().apply(&mut after).unwrap();
    assert_eq!(after, g);
}

#[test]
fn default_names_skip_used_ones() {
    let (mut g, _, gid) = chain_graph();
    assert_eq!(next_group_name(&g), "Group 1");
    g.groups.get_mut(&gid).unwrap().name = "Group 1".into();
    assert_eq!(next_group_name(&g), "Group 2");
}

#[test]
fn delete_group_and_nodes_is_one_undoable_step() {
    let (mut g, [_, b, c, _], gid) = chain_graph();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Inner", &[c])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let before = g.clone();
    let act = delete_group_and_nodes(&g, gid).unwrap();
    act.apply(&mut g).unwrap();
    assert!(g.groups.is_empty());
    assert!(!g.nodes.contains_key(&b) && !g.nodes.contains_key(&c));
    act.invert().apply(&mut g).unwrap();
    assert_eq!(g, before);
}

#[test]
fn inserts_inside_a_group_land_in_it() {
    let (mut g, [_, _, c, _], outer) = chain_graph();
    tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Inner", &[c])
        .unwrap()
        .apply(&mut g)
        .unwrap();
    let inner = g.groups.keys().copied().find(|k| *k != outer).unwrap();
    // A plain node added while looking inside the inner group.
    let id = NodeId(g.next_id);
    let add = Action::AddNode {
        node: tir_core::Node {
            id,
            type_id: "t".into(),
            params: Params::new(),
            pos: [0.0; 2],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        },
    };
    let mut g2 = g.clone();
    place_in_view(&g, add, Some(inner))
        .unwrap()
        .apply(&mut g2)
        .unwrap();
    assert_eq!(g2.group_of(id), Some(inner));
    // A whole graph inserted as a group while looking inside the outer group.
    let mut src = Graph::new();
    let s1 = src.add_node("t", Params::new(), [0.0; 2]);
    let s2 = src.add_node("t", Params::new(), [100.0, 0.0]);
    src.connect(pin(s1, 0), pin(s2, 0)).unwrap();
    src.output = Some(s2);
    let ins = tir_core::groups::insert_as_group(&g, &src, &[], "Hills", [0.0; 2]).unwrap();
    let new_group = g.next_group_id();
    let mut g3 = g.clone();
    place_in_view(&g, ins, Some(outer))
        .unwrap()
        .apply(&mut g3)
        .unwrap();
    assert_eq!(g3.groups[&new_group].parent, Some(outer));
    assert!(g3.groups[&new_group].collapsed);
    assert_eq!(
        group_rep(&g3, Some(outer), new_group),
        Rep::Collapsed(new_group)
    );
    // And while looking inside the inner group, two levels down.
    let mut g4 = g.clone();
    let ins = tir_core::groups::insert_as_group(&g, &src, &[], "Hills", [0.0; 2]).unwrap();
    place_in_view(&g, ins, Some(inner))
        .unwrap()
        .apply(&mut g4)
        .unwrap();
    assert_eq!(g4.groups[&new_group].parent, Some(inner));
    assert!(g4.group_nodes(outer).contains(&NodeId(g.next_id)));
}

fn core_with(g: Graph, mode: Mode) -> Core {
    let mut p = tir_project::Project::new("t");
    p.graph = g;
    Core::new(p, tir_nodes::shared_registry(), mode)
}

/// One headless frame of `add` at `time` with `events`; returns where each piece of text
/// was drawn.
fn frame(
    ctx: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
    add: &mut dyn FnMut(&mut Ui),
) -> Vec<(String, Rect)> {
    let input = egui::RawInput {
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| add(ui));
    out.textures_delta.clear();
    out.shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            egui::Shape::Text(t) => Some((
                t.galley.text().to_string(),
                t.galley.rect.translate(t.pos.to_vec2()),
            )),
            _ => None,
        })
        .collect()
}

fn click(at: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    }
}

#[test]
fn double_clicking_a_groups_name_opens_it_in_every_mode() {
    for mode in [Mode::Advanced, Mode::Standard, Mode::Learning] {
        let (g, _, gid) = chain_graph();
        let mut core = core_with(g, mode);
        let mut cv = CanvasView::default();
        let ctx = egui::Context::default();
        let mut add = |ui: &mut Ui| group_header(&mut core, &mut cv, gid, false, false, ui);
        let texts = frame(&ctx, 1.0, vec![], &mut add);
        let at = texts
            .iter()
            .find(|(t, _)| t == "Banks")
            .map(|(_, r)| r.center())
            .expect("the name is drawn");
        let mut t = 1.0;
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![click(at, true)],
            vec![click(at, false)],
            vec![click(at, true)],
            vec![click(at, false)],
            vec![],
        ] {
            t += 0.05;
            frame(&ctx, t, events, &mut add);
        }
        assert_eq!(cv.view, Some(gid), "{mode:?} opened the group");
        assert!(cv.renaming.is_none(), "{mode:?} did not start a rename");
    }
}

#[test]
fn right_clicking_a_groups_name_opens_its_menu() {
    let (g, _, gid) = chain_graph();
    let mut core = core_with(g, Mode::Advanced);
    let mut cv = CanvasView::default();
    let ctx = egui::Context::default();
    let mut add = |ui: &mut Ui| group_header(&mut core, &mut cv, gid, false, false, ui);
    let texts = frame(&ctx, 1.0, vec![], &mut add);
    let at = texts
        .iter()
        .find(|(t, _)| t == "Banks")
        .map(|(_, r)| r.center())
        .expect("the name is drawn");
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    let mut t = 1.0;
    let mut texts = vec![];
    for events in [
        vec![egui::Event::PointerMoved(at)],
        vec![press(true)],
        vec![press(false)],
        vec![],
    ] {
        t += 0.05;
        texts = frame(&ctx, t, events, &mut add);
    }
    assert!(texts.iter().any(|(t, _)| t == "Open group"), "{texts:?}");
    assert!(texts.iter().any(|(t, _)| t == "Rename"));
}

#[test]
fn rename_is_in_the_groups_right_click_menu() {
    let (g, _, gid) = chain_graph();
    let mut core = core_with(g, Mode::Advanced);
    let mut cv = CanvasView::default();
    let ctx = egui::Context::default();
    let texts = frame(&ctx, 1.0, vec![], &mut |ui| {
        group_menu(&mut core, &mut cv, gid, false, ui)
    });
    assert!(texts.iter().any(|(t, _)| t == "Rename"), "{texts:?}");
    assert!(texts.iter().any(|(t, _)| t == "Open group"));
    // Outside Advanced the menu still opens and collapses groups, but does not rename.
    let mut core = core_with(chain_graph().0, Mode::Learning);
    let texts = frame(&ctx, 2.0, vec![], &mut |ui| {
        group_menu(&mut core, &mut cv, gid, false, ui)
    });
    assert!(texts.iter().any(|(t, _)| t == "Collapse"), "{texts:?}");
    assert!(!texts.iter().any(|(t, _)| t == "Rename"));
}
