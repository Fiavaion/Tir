//! Groups and masks against every shipped Scene and Recipe: grouping never changes what
//! cooks or what is saved, a masked group is exactly the hand-wired Layer With Mask, and a
//! Scene inserted as a group cooks in another project. Bytes are compared within one backend,
//! never across CPU and GPU.

mod common;

use tir_cli::water::water_check;
use tir_core::groups::{self, MASK_AFTER_WATER};
use tir_core::{Action, CancelToken, CookTarget, Engine, Graph, GroupId, NodeId, PinRef, Value};
use tir_project::Project;

fn projects() -> Vec<(String, Project, tempfile::TempDir)> {
    let mut out = Vec::new();
    for s in tir_learn::all_scenes() {
        let dir = tempfile::tempdir().unwrap();
        let p = tir_learn::build_scene(s.slug, &dir.path().join("p.tir")).unwrap();
        out.push((format!("scene:{}", s.slug), p, dir));
    }
    for r in tir_learn::all_recipes() {
        let dir = tempfile::tempdir().unwrap();
        let p = tir_learn::build_recipe(r.slug, &dir.path().join("p.tir")).unwrap();
        out.push((format!("recipe:{}", r.slug), p, dir));
    }
    out
}

/// Every output of every node, as raw bits, cooked from an empty cache.
fn cooked_bits(engine: &Engine, g: &Graph, p: &Project, res: u32) -> Vec<u32> {
    engine.clear_cache();
    let t = CookTarget::square(res, p.meta.extent);
    let ids: Vec<NodeId> = g.nodes.keys().copied().collect();
    let (vals, _) = engine
        .cook_nodes(g, &ids, &t, &CancelToken::new(), p.dir.as_deref())
        .unwrap();
    let mut bits = Vec::new();
    for id in &ids {
        for v in &vals[id] {
            match v {
                Value::Height(f) | Value::Mask(f) => {
                    bits.extend(f.data.iter().map(|x| x.to_bits()))
                }
                Value::Colour(c) => {
                    bits.extend(c.data.iter().flatten().map(|x| x.to_bits()));
                }
                Value::Direction(d) => {
                    bits.extend(d.data.iter().flatten().map(|x| x.to_bits()));
                }
            }
        }
    }
    bits
}

#[test]
fn every_scene_groups_and_ungroups_without_changing_anything() {
    let cpu = common::engine(true);
    let gpu = common::engine(false);
    let reg = tir_nodes::shared_registry();
    for (name, mut p, _dir) in projects() {
        // Each Scene is progress: the test watchdog times one Scene, not all of them.
        tir_hal::test_support::watch("grouping a Scene");
        let plain = p.graph.clone();
        let all: Vec<NodeId> = plain.nodes.keys().copied().collect();
        let group =
            groups::group_nodes(&plain, &tir_nodes::registry(), "Everything", &all).unwrap();
        p.history.apply(&mut p.graph, group).unwrap();
        let grouped = p.graph.clone();
        let g = &grouped.groups[&GroupId(1)];
        assert_eq!(g.members.len(), all.len(), "{name}");
        assert_eq!(
            g.exit.map(|e| e.node),
            plain.result_node(),
            "{name}: the result is the exit"
        );
        // Same bytes per backend.
        for engine in [&cpu, &gpu] {
            assert!(
                cooked_bits(engine, &plain, &p, 65) == cooked_bits(engine, &grouped, &p, 65),
                "{name}: grouping changed the cook"
            );
        }
        // Same water and lint.
        assert!(tir_core::lint::lint(&grouped, &reg).is_empty(), "{name}");
        let mut ungrouped_p = Project {
            graph: plain.clone(),
            ..Default::default()
        };
        ungrouped_p.meta = p.meta.clone();
        ungrouped_p.dir = p.dir.clone();
        let w0 = water_check(&cpu, &ungrouped_p, 129)
            .unwrap()
            .map(|r| r.to_string());
        cpu.clear_cache();
        let w1 = water_check(&cpu, &p, 129).unwrap().map(|r| r.to_string());
        assert_eq!(w0, w1, "{name}: water");
        // Saved and loaded, it is the same grouped graph.
        let text = p.graph_toml().unwrap();
        assert!(text.contains("[[group]]"), "{name}");
        assert_eq!(
            tir_project::graph_from_toml(&text).unwrap(),
            grouped,
            "{name}"
        );
        // Ungroup, undo, redo.
        let un = groups::ungroup(&p.graph, GroupId(1)).unwrap();
        p.history.apply(&mut p.graph, un).unwrap();
        assert_eq!(p.graph, plain, "{name}: ungroup");
        p.history.undo(&mut p.graph).unwrap();
        assert_eq!(p.graph, grouped, "{name}: undo ungroup");
        p.history.redo(&mut p.graph).unwrap();
        assert_eq!(p.graph, plain, "{name}: redo ungroup");
        assert_eq!(
            p.graph_toml().unwrap(),
            Project {
                graph: plain,
                ..Default::default()
            }
            .graph_toml()
            .unwrap()
        );
    }
}

/// noise → warp → terrace → remap (the result), and a height select on the noise. Warp and
/// terrace are grouped.
fn masked_case() -> (Graph, [NodeId; 5]) {
    let reg = tir_nodes::registry();
    let mut g = Graph::new();
    let mut add = |t: &str, x: f32| {
        let mut p = reg.schema(t).unwrap().default_params();
        if t == "terrace" {
            p.insert("step".into(), tir_core::ParamValue::Float(60.0));
        }
        g.add_node(t, p, [x, 0.0])
    };
    let ids = [
        add("fractal_noise", 0.0),
        add("warp", 200.0),
        add("terrace", 400.0),
        add("remap", 600.0),
        add("height_select", 200.0),
    ];
    let pin = |node, pin| PinRef { node, pin };
    for (a, b) in [(0, 1), (1, 2), (2, 3), (0, 4)] {
        g.connect(pin(ids[a], 0), pin(ids[b], 0)).unwrap();
    }
    g.output = Some(ids[3]);
    (g, ids)
}

#[test]
fn a_masked_group_is_the_hand_wired_layer_with_mask() {
    let reg = tir_nodes::shared_registry();
    let pin = |node, pin| PinRef { node, pin };
    let (mut g, ids) = masked_case();
    let grp = groups::group_nodes(&g, &tir_nodes::registry(), "Steps", &ids[1..3]).unwrap();
    grp.apply(&mut g).unwrap();
    let mask = groups::mask_group(&g, &reg, GroupId(1), Some(pin(ids[4], 0))).unwrap();
    let mut masked = g.clone();
    mask.apply(&mut masked).unwrap();

    // The same thing wired by hand, without groups.
    let (mut hand, _) = masked_case();
    let lwm = hand.add_node(
        "layer_with_mask",
        reg.schema("layer_with_mask").unwrap().default_params(),
        [0.0; 2],
    );
    hand.disconnect(pin(ids[3], 0)).unwrap();
    for (from, to) in [
        (pin(ids[0], 0), pin(lwm, 0)),
        (pin(ids[2], 0), pin(lwm, 1)),
        (pin(ids[4], 0), pin(lwm, 2)),
        (pin(lwm, 0), pin(ids[3], 0)),
    ] {
        hand.connect(from, to).unwrap();
    }
    let p = Project::new("t");
    for cpu in [true, false] {
        let engine = common::engine(cpu);
        let a = cooked_bits(&engine, &masked, &p, 97);
        let b = cooked_bits(&engine, &hand, &p, 97);
        assert!(
            a == b,
            "masked group differs from the hand-wired node (cpu {cpu})"
        );
        // And the mask does something.
        assert!(a != cooked_bits(&engine, &g, &p, 97));
    }
}

#[test]
fn masking_refuses_after_water_in_a_scene() {
    let reg = tir_nodes::shared_registry();
    let dir = tempfile::tempdir().unwrap();
    let p = tir_learn::build_scene("river-gorge", &dir.path().join("p.tir")).unwrap();
    let all: Vec<NodeId> = p.graph.nodes.keys().copied().collect();
    let mut g = p.graph.clone();
    groups::group_nodes(&g, &tir_nodes::registry(), "All", &all)
        .unwrap()
        .apply(&mut g)
        .unwrap();
    assert_eq!(
        groups::mask_group(&g, &reg, GroupId(1), None),
        Err(MASK_AFTER_WATER.to_string())
    );
    let rivers = p.graph.result_node().unwrap();
    assert_eq!(
        groups::mask_node(&g, &reg, rivers, None),
        Err(MASK_AFTER_WATER.to_string())
    );
}

#[test]
fn river_gorge_inserts_into_a_blank_project_on_a_mountain() {
    let reg = tir_nodes::shared_registry();
    let pin = |node, pin| PinRef { node, pin };
    let mut p = Project::new("Blank");
    p.meta.extent = tir_core::Extent::square(9000.0);
    let add = |p: &mut Project, t: &str| {
        let node = tir_core::Node {
            id: NodeId(p.graph.next_id),
            type_id: t.into(),
            params: reg.schema(t).unwrap().default_params(),
            pos: [0.0; 2],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        };
        let id = node.id;
        p.history
            .apply(&mut p.graph, Action::AddNode { node })
            .unwrap();
        id
    };
    let mountain = add(&mut p, "mountain");
    let colour = add(&mut p, "surface_colour");
    p.graph.connect(pin(mountain, 0), pin(colour, 0)).unwrap();
    let colour_before = p.graph.nodes[&colour].clone();
    let host_next = p.graph.next_id;

    let insert = tir_learn::insert_scene_as_group(&p.graph, "river-gorge", [800.0, 400.0]).unwrap();
    p.history.apply(&mut p.graph, insert).unwrap();
    let grp = p.graph.groups[&GroupId(1)].clone();
    assert_eq!(grp.name, "River Gorge");
    assert!(grp.collapsed && grp.entry.is_none());
    assert!(grp.members.iter().all(|m| m.0 >= host_next));
    // The scene's colour node stayed behind.
    let colours = p
        .graph
        .nodes
        .values()
        .filter(|n| n.type_id == "surface_colour")
        .count();
    assert_eq!(colours, 1);
    let exit = grp.exit.unwrap();
    assert_eq!(p.graph.nodes[&exit.node].type_id, "rivers");

    // The uplands input of the blend that cuts the gorge (scene node 12) becomes the entry,
    // fed by the Mountain: one undo step.
    let members: Vec<NodeId> = grp.members.iter().copied().collect();
    let uplands = members[11];
    assert_eq!(p.graph.nodes[&uplands].type_id, "blend");
    let before = p.graph.clone();
    let set = groups::set_group_entry(
        &p.graph,
        GroupId(1),
        pin(uplands, 0),
        Some(pin(mountain, 0)),
    )
    .unwrap();
    p.history.apply(&mut p.graph, set).unwrap();
    assert_eq!(p.graph.groups[&GroupId(1)].entry, Some(pin(uplands, 0)));
    assert_eq!(
        p.graph.input_wire(pin(uplands, 0)).unwrap().from,
        pin(mountain, 0)
    );

    let engine = common::engine(true);
    let t = CookTarget::square(129, p.meta.extent);
    let (out, _) = engine
        .cook(&p.graph, exit.node, &t, &CancelToken::new(), None)
        .unwrap();
    let ground = out[0].field().unwrap();
    assert!(ground.data.iter().all(|v| v.is_finite()));
    assert_eq!(
        p.graph.nodes[&colour], colour_before,
        "the host's colour is untouched"
    );
    assert_eq!(
        p.graph.input_wire(pin(colour, 0)).unwrap().from,
        pin(mountain, 0)
    );

    p.history.undo(&mut p.graph).unwrap();
    assert_eq!(p.graph, before);
    // History round-trips through JSON lines.
    let lines = p.history_jsonl().unwrap();
    let log: Vec<tir_core::LogEntry> = lines
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(log, p.history.log);
}
