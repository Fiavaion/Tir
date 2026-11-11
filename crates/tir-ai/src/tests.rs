//! Tests of the assistant's planning, parsing, prompts and settings.

use super::*;
use anyhow::{Result, anyhow};
use tir_core::{Action, Graph, Node, NodeId, ParamValue, PinRef, Registry, Wire};

#[test]
fn describes_slider_edits() {
    let p = tir_core::Promoted {
        node: NodeId(4),
        param: "age".into(),
        label: "Erosion age".into(),
        min: 0.0,
        max: 1.0,
        unit: tir_core::Unit::Years,
        help: String::new(),
        section: None,
    };
    let a = Action::SetPromoted {
        old: vec![],
        new: vec![p],
    };
    assert_eq!(describe(&a), "sliders: Erosion age (node 4.age)");
    assert_eq!(describe(&a.invert()), "sliders: none");
}

#[test]
fn a_paint_mask_is_described_by_its_stroke_count_and_cannot_be_painted_by_a_plan() {
    use tir_core::{Falloff, Stroke, StrokeList, StrokeMode};
    let reg = tir_nodes::shared_registry();
    let stroke = |mode| Stroke {
        mode,
        radius_m: 80.0,
        strength: 1.0,
        hardness: 0.2,
        falloff: Falloff::Smooth,
        points: vec![[1234.5, 678.25], [1300.0, 700.0]],
        breaks: vec![],
    };
    let mut g = Graph::new();
    let mut params = reg.schema("paint_mask").unwrap().default_params();
    params.insert(
        "strokes".into(),
        ParamValue::Strokes(StrokeList::new(vec![
            stroke(StrokeMode::Paint),
            stroke(StrokeMode::Paint),
            stroke(StrokeMode::Erase),
        ])),
    );
    let id = g.add_node("paint_mask", params, [0.0, 0.0]);
    let text = graph_prompt(&g);
    assert!(
        text.contains("strokes=<3 strokes (2 paint, 1 erase)>"),
        "{text}"
    );
    assert!(!text.contains("1234.5"), "no points: {text}");
    assert!(library_prompt(&reg).contains("strokes=[painted by the student; cannot be set]"));
    assert_eq!(
        describe(&Action::AddStroke {
            node: id,
            stroke: stroke(StrokeMode::Erase)
        }),
        format!("erase stroke on node {}", id.0)
    );
    // A plan cannot paint: strokes are not a value it can set, so the edit is skipped.
    let r = parse_reply(&format!(
        r#"{{"say":"","edits":[{{"op":"set","node":"{}","param":"strokes","value":[]}}]}}"#,
        id.0
    ))
    .unwrap();
    let p = plan(&r.edits, &g, &reg).unwrap();
    assert!(p.actions.is_empty());
    assert!(
        p.warnings.iter().any(|w| w.contains("strokes")),
        "{:?}",
        p.warnings
    );
}

#[test]
fn a_path_is_described_by_names_and_point_counts_and_cannot_be_drawn_by_a_plan() {
    use tir_core::{PATHS_PARAM, Path, PathList, PathPoint};
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let mut params = reg.schema("path").unwrap().default_params();
    params.insert(
        PATHS_PARAM.into(),
        ParamValue::Paths(PathList::new(vec![
            Path {
                name: "Main ridge".into(),
                points: vec![
                    PathPoint::new([1234.5, 678.25], 800.0, 500.0),
                    PathPoint::new([2345.5, 987.75], 800.0, 500.0),
                ],
            },
            Path::named("Spur"),
        ])),
    );
    let id = g.add_node("path", params, [0.0, 0.0]);
    let text = graph_prompt(&g);
    assert!(
        text.contains("paths=<2 paths (Main ridge: 2 points, Spur: 0 points)>"),
        "{text}"
    );
    assert!(
        !text.contains("1234.5") && !text.contains("678.25"),
        "{text}"
    );
    assert!(library_prompt(&reg).contains("paths=[drawn by the student; cannot be set]"));
    // An example built from the graph never shows the points either.
    let edits = serde_json::to_string(&edits_for_graph(&g)).unwrap();
    assert!(
        !edits.contains("1234.5") && !edits.contains("paths"),
        "{edits}"
    );
    // A plan cannot draw: paths are not a value it can set, so the edit is skipped.
    let r = parse_reply(&format!(
        r#"{{"say":"","edits":[{{"op":"set","node":"{}","param":"paths","value":{{"path":[]}}}}]}}"#,
        id.0
    ))
    .unwrap();
    let p = plan(&r.edits, &g, &reg).unwrap();
    assert!(p.actions.is_empty());
    assert!(
        p.warnings.iter().any(|w| w.contains("paths")),
        "{:?}",
        p.warnings
    );
}

#[test]
fn a_plan_wires_a_direction_only_into_a_direction_input() {
    let reg = tir_nodes::shared_registry();
    let lib = library_prompt(&reg);
    assert!(lib.contains("2:direction(Direction)"), "{lib}");
    assert!(lib.contains("0:direction(Direction)?"), "{lib}");
    assert!(system_prompt(&reg, &Graph::new(), 8000.0, None, true).contains("Direction"));
    let mut g = Graph::new();
    let path = g.add_node(
        "path",
        reg.schema("path").unwrap().default_params(),
        [0.0; 2],
    );
    let reply = |to: &str, input: u16| {
        parse_reply(&format!(
            r#"{{"say":"","edits":[{{"op":"add","id":"n","type":"{to}","params":{{}}}},{{"op":"wire","from":"{}","out":2,"to":"n","input":{input}}}]}}"#,
            path.0
        ))
        .unwrap()
    };
    // Into a noise node's Direction input it plans; into a height input it is refused.
    let ok = plan(&reply("ridged_noise", 0).edits, &g, &reg).unwrap();
    assert!(ok.warnings.is_empty(), "{:?}", ok.warnings);
    let err = plan(&reply("terrace", 0).edits, &g, &reg).unwrap_err();
    assert!(format!("{err}").contains("Direction"), "{err}");
    // A group whose entry the plan puts on that Direction input gets no entry.
    let r = parse_reply(&format!(
        r#"{{"say":"","edits":[{{"op":"add","id":"n","type":"ridged_noise","params":{{}}}},{{"op":"wire","from":"{}","out":2,"to":"n","input":0}},{{"op":"group","name":"R","nodes":["n"],"entry":"n.0","exit":"n.0"}}]}}"#,
        path.0
    ))
    .unwrap();
    let p = plan(&r.edits, &g, &reg).unwrap();
    let group = p
        .actions
        .iter()
        .find_map(|a| match a {
            Action::CreateGroup { group } => Some(group),
            _ => None,
        })
        .unwrap();
    assert_eq!(group.entry, None);
    assert!(group.exit.is_some());
    assert!(
        p.warnings.iter().any(|w| w.contains("not a Height input")),
        "{:?}",
        p.warnings
    );
}

/// Rivers' Guide takes a Mask only: the library says so, a path's mask plans, and a height
/// or a direction into it is refused.
#[test]
fn a_plan_wires_only_a_mask_into_the_river_guide() {
    let reg = tir_nodes::shared_registry();
    assert!(library_prompt(&reg).contains("1:guide(Mask only)?"));
    let mut g = Graph::new();
    let path = g.add_node(
        "path",
        reg.schema("path").unwrap().default_params(),
        [0.0; 2],
    );
    let reply = |out: u16| {
        parse_reply(&format!(
            r#"{{"say":"","edits":[{{"op":"add","id":"h","type":"fractal_noise","params":{{}}}},{{"op":"add","id":"r","type":"rivers","params":{{}}}},{{"op":"wire","from":"h","out":0,"to":"r","input":0}},{{"op":"wire","from":"{}","out":{out},"to":"r","input":1}}]}}"#,
            path.0
        ))
        .unwrap()
    };
    let ok = plan(&reply(1).edits, &g, &reg).unwrap();
    assert!(ok.warnings.is_empty(), "{:?}", ok.warnings);
    // A height or a direction into the guide is dropped by repair (the guide is optional),
    // and the note says what it carried and what the input takes.
    for (out, kind) in [(0, "Height"), (2, "Direction")] {
        let p = plan(&reply(out).edits, &g, &reg).unwrap();
        assert!(
            !p.actions.iter().any(|a| matches!(
                a,
                Action::Connect { wire } if wire.to.pin == 1 && wire.from.node == path
            )) || p
                .actions
                .iter()
                .any(|a| matches!(a, Action::Disconnect { .. })),
            "path out {out}"
        );
        let notes: Vec<&str> = p.repairs().collect();
        assert!(
            notes
                .iter()
                .any(|n| n.contains(&format!("carries {kind} but input `guide` takes Mask only"))),
            "{notes:?}"
        );
    }
}

#[test]
fn a_plan_that_wires_a_height_into_a_mask_input_gets_a_normalize() {
    let reg = tir_nodes::shared_registry();
    let g = Graph::new();
    let r = parse_reply(
        r#"{"say":"","edits":[{"op":"add","id":"h","type":"fractal_noise","params":{}},{"op":"add","id":"p","type":"plateau","params":{}},{"op":"wire","from":"h","out":0,"to":"p","input":0},{"op":"output","node":"p"}]}"#,
    )
    .unwrap();
    let p = plan(&r.edits, &g, &reg).unwrap();
    assert!(
        p.warnings.iter().any(|w| w.starts_with(
            "Inserted Normalize between Fractal Noise and Plateau: a height used as a mask"
        )),
        "{:?}",
        p.warnings
    );
    let after = apply(&g, &p);
    let id = |t: &str| after.nodes.values().find(|n| n.type_id == t).unwrap().id;
    let (noise, norm, plateau) = (id("fractal_noise"), id("normalize"), id("plateau"));
    let from = |node, pin| after.input_wire(PinRef { node, pin }).map(|w| w.from);
    assert_eq!(
        from(norm, 0),
        Some(PinRef {
            node: noise,
            pin: 0
        })
    );
    assert_eq!(
        from(plateau, 0),
        Some(PinRef {
            node: norm,
            pin: tir_core::height_mask::NORMALIZE_MASK_OUT
        })
    );
    // The direct wire never appears in the plan: it was connected and taken out again.
    assert!(!p.actions.iter().any(|a| matches!(
        a,
        Action::Connect { wire } if wire.from.node == noise && wire.to.node == plateau
    )));
}

#[test]
fn a_plan_that_unwires_a_normalized_mask_input_takes_the_normalize_away_too() {
    let reg = tir_nodes::shared_registry();
    let first = parse_reply(
        r#"{"say":"","edits":[{"op":"add","id":"h","type":"fractal_noise","params":{}},{"op":"add","id":"p","type":"plateau","params":{}},{"op":"wire","from":"h","out":0,"to":"p","input":0},{"op":"output","node":"p"}]}"#,
    )
    .unwrap();
    let g = apply(
        &Graph::new(),
        &plan(&first.edits, &Graph::new(), &reg).unwrap(),
    );
    let id = |g: &Graph, t: &str| g.nodes.values().find(|n| n.type_id == t).map(|n| n.id);
    let (norm, plateau) = (id(&g, "normalize").unwrap(), id(&g, "plateau").unwrap());
    // The next plan wires a new mountain into the plateau's mask in its place.
    let second = parse_reply(&format!(
        r#"{{"say":"","edits":[{{"op":"unwire","to":"{p}","input":0}},{{"op":"add","id":"m","type":"mountain","params":{{}}}},{{"op":"wire","from":"m","out":0,"to":"{p}","input":0}}]}}"#,
        p = plateau.0
    ))
    .unwrap();
    let p = plan(&second.edits, &g, &reg).unwrap();
    let after = apply(&g, &p);
    assert!(
        !after.nodes.contains_key(&norm),
        "the old Normalize is gone: {:?}",
        p.warnings
    );
    assert!(
        p.warnings
            .iter()
            .any(|w| w.starts_with("Removed the Normalize that made Fractal Noise into a mask"))
    );
    // The new height gets its own Normalize; nothing is left feeding nothing.
    let new_norm = id(&after, "normalize").unwrap();
    assert_ne!(new_norm, norm);
    assert!(after.outputs_of(new_norm).next().is_some());
}

fn apply(g: &Graph, p: &Plan) -> Graph {
    let mut g = g.clone();
    for a in &p.actions {
        a.apply(&mut g).unwrap();
    }
    g
}

fn job<'a>(reg: &'a Registry, g: &'a Graph) -> Job<'a> {
    Job {
        registry: reg,
        graph: g,
        extent_m: 4000.0,
        height_range: None,
        teaching: false,
    }
}

#[test]
fn a_whole_graph_reply_rebuilds_the_graph_it_came_from() {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let mut params = reg.schema("fractal_noise").unwrap().default_params();
    params.insert("height".into(), ParamValue::Float(700.0));
    let hills = g.add_node("fractal_noise", params, [0.0; 2]);
    let erode = g.add_node(
        "erosion",
        reg.schema("erosion").unwrap().default_params(),
        [0.0; 2],
    );
    let paint = g.add_node(
        "surface_colour",
        reg.schema("surface_colour").unwrap().default_params(),
        [0.0; 2],
    );
    g.connect(
        PinRef {
            node: hills,
            pin: 0,
        },
        PinRef {
            node: erode,
            pin: 0,
        },
    )
    .unwrap();
    for (from, to) in [(0, 0), (1, 1)] {
        g.connect(
            PinRef {
                node: erode,
                pin: from,
            },
            PinRef {
                node: paint,
                pin: to,
            },
        )
        .unwrap();
    }
    g.output = Some(erode);
    let j = graph_reply_for(&g, &reg, false);
    let text = j.to_string();
    // Ports by name, defaults left out.
    assert!(text.contains("\"erosion2.flow\""), "{text}");
    assert!(text.contains("\"height\":700"), "{text}");
    assert!(!text.contains("lacunarity"), "{text}");
    let mut reply = j.clone();
    reply["say"] = serde_json::json!("hills");
    let r = parse_reply(&format!("Here: {reply} ok")).unwrap();
    let edits = reply_edits(&r, &Graph::new(), &reg).unwrap();
    let p = plan(&edits, &Graph::new(), &reg).unwrap();
    assert_eq!(p.repairs().count(), 0, "{:?}", p.warnings);
    let back = apply(&Graph::new(), &p);
    assert_eq!(graph_reply_for(&back, &reg, false), j);
    // Nested under "graph" and ports by index read the same.
    let nested = serde_json::json!({"say": "", "graph": {
        "nodes": [{"id": "a", "type": "mountain"}, {"id": 7, "type": "terrace"}],
        "wires": [["a.0", "7.0"]], "output": "7"}});
    let r = parse_reply(&nested.to_string()).unwrap();
    let p = plan(
        &reply_edits(&r, &Graph::new(), &reg).unwrap(),
        &Graph::new(),
        &reg,
    )
    .unwrap();
    let back = apply(&Graph::new(), &p);
    assert_eq!(back.nodes[&back.output.unwrap()].type_id, "terrace");
}

#[test]
fn a_whole_graph_reply_is_diffed_against_the_current_graph() {
    let (reg, g) = one_noise(); // node 1 fractal_noise, the output
    let r = parse_reply(
        r#"{"say":"","nodes":[
            {"id":"1","type":"fractal_noise","params":{"height":900,"scale":1500}},
            {"id":"t","type":"terrace"}],
          "wires":[{"from":"1.height","to":"t.height"}],"output":"t"}"#,
    )
    .unwrap();
    let edits = reply_edits(&r, &g, &reg).unwrap();
    // scale 1500 is the default already: only height is set; nothing is removed.
    let sets: Vec<&Edit> = edits
        .iter()
        .filter(|e| matches!(e, Edit::Set { .. }))
        .collect();
    assert_eq!(sets.len(), 1, "{edits:?}");
    assert!(!edits.iter().any(|e| matches!(e, Edit::Remove { .. })));
    let after = apply(&g, &plan(&edits, &g, &reg).unwrap());
    assert_eq!(after.nodes.len(), 2);
    assert_eq!(after.nodes[&after.output.unwrap()].type_id, "terrace");
    // Leaving node 1 out of a reply that keeps another existing node removes it.
    let r = parse_reply(
        r#"{"say":"","nodes":[{"id":"2","type":"terrace"},{"id":"m","type":"mountain"}],
          "wires":[{"from":"m","to":"2"}],"output":"2"}"#,
    )
    .unwrap();
    let edits = reply_edits(&r, &after, &reg).unwrap();
    assert!(
        matches!(&edits[0], Edit::Remove { node } if node == "1"),
        "{edits:?}"
    );
    // A port that does not exist names the node and lists the real ones.
    let bad = parse_reply(
        r#"{"say":"","nodes":[{"id":"m","type":"mountain"},{"id":"x","type":"blend"}],
          "wires":[{"from":"m.flow","to":"x.a"}],"output":"x"}"#,
    )
    .unwrap();
    let e = format!("{:#}", reply_edits(&bad, &Graph::new(), &reg).unwrap_err());
    assert!(
        e.contains("mountain `m` has no output `flow`; its outputs are 0:height"),
        "{e}"
    );
    let bad = parse_reply(
        r#"{"say":"","nodes":[{"id":"m","type":"mountain"}],
          "wires":[{"from":"m","to":"q.a"}],"output":"m"}"#,
    )
    .unwrap();
    let e = format!("{:#}", reply_edits(&bad, &Graph::new(), &reg).unwrap_err());
    assert!(e.contains("`q` is not one of the nodes"), "{e}");
}

#[test]
fn churn_on_a_two_input_blend_is_rewritten_as_a_chain_of_blends() {
    let reg = tir_nodes::shared_registry();
    // Three ridges into one blend: the third wire replaces the second on pin 1.
    let r = parse_reply(
        r#"{"say":"","edits":[
            {"op":"add","id":"a","type":"ridge_line"},
            {"op":"add","id":"b","type":"ridge_line","params":{"angle":90}},
            {"op":"add","id":"c","type":"ridge_line","params":{"angle":45}},
            {"op":"add","id":"m","type":"blend","params":{"mode":"max"}},
            {"op":"wire","from":"a","to":"m"},
            {"op":"wire","from":"b","to":"m","input":1},
            {"op":"unwire","to":"m","input":1},
            {"op":"wire","from":"c","to":"m","input":1},
            {"op":"output","node":"m"}]}"#,
    )
    .unwrap();
    let p = plan(&r.edits, &Graph::new(), &reg).unwrap();
    let g = apply(&Graph::new(), &p);
    let out = g.output.unwrap();
    assert_ne!(out, NodeId(4), "the chained blend is the result now");
    assert_eq!(g.nodes[&out].type_id, "blend");
    assert_eq!(g.nodes[&out].params["mode"], ParamValue::Enum("max".into()));
    assert_eq!(g.ancestors_topo(out).len(), 5, "all three ridges feed it");
    assert!(
        p.repairs().any(|n| n.contains("chained")),
        "{:?}",
        p.warnings
    );
    // The same input twice (the input left out both times): the first goes to the free pin.
    let r = parse_reply(
        r#"{"say":"","edits":[
            {"op":"add","id":"a","type":"ridge_line"},
            {"op":"add","id":"b","type":"terrace"},
            {"op":"add","id":"p","type":"plane"},
            {"op":"add","id":"m","type":"blend"},
            {"op":"wire","from":"p","to":"b"},
            {"op":"wire","from":"a","to":"m"},
            {"op":"wire","from":"b","to":"m"}]}"#,
    )
    .unwrap();
    let p = plan(&r.edits, &Graph::new(), &reg).unwrap();
    let g = apply(&Graph::new(), &p);
    assert_eq!(g.inputs_of(NodeId(4)).count(), 2);
    assert!(p.repairs().any(|n| n.contains("free input 1")));
    // A third height aimed at a pin a blend does not have is chained too.
    let r = parse_reply(
        r#"{"say":"","edits":[
            {"op":"add","id":"a","type":"ridge_line"},
            {"op":"add","id":"b","type":"ridge_line"},
            {"op":"add","id":"c","type":"ridge_line"},
            {"op":"add","id":"m","type":"blend"},
            {"op":"wire","from":"a","to":"m","input":0},
            {"op":"wire","from":"b","to":"m","input":1},
            {"op":"wire","from":"c","to":"m","input":3}]}"#,
    )
    .unwrap();
    let g = apply(&Graph::new(), &plan(&r.edits, &Graph::new(), &reg).unwrap());
    assert_eq!(g.nodes.len(), 5);
}

#[test]
fn a_colour_result_and_strays_are_repaired_and_a_missing_number_reads_as_its_alias() {
    let reg = tir_nodes::shared_registry();
    let r = parse_reply(
        r#"{"say":"","edits":[
            {"op":"add","id":"n9","type":"mountain"},
            {"op":"add","id":"n2","type":"surface_colour"},
            {"op":"add","id":"n3","type":"ridge_line"},
            {"op":"wire","from":"9","to":"n2"},
            {"op":"output","node":"n2"}]}"#,
    )
    .unwrap();
    // There is no node 9; "9" can only mean alias n9.
    let p = plan(&r.edits, &Graph::new(), &reg).unwrap();
    let g = apply(&Graph::new(), &p);
    assert_eq!(g.nodes[&g.output.unwrap()].type_id, "mountain");
    assert_eq!(g.nodes.len(), 2, "the stray ridge is gone");
    let notes: Vec<&str> = p.repairs().collect();
    assert_eq!(notes.len(), 3, "{notes:?}");
    // An id that is nothing at all is a precise error.
    let bad = parse_reply(
        r#"{"say":"","edits":[{"op":"add","id":"hills","type":"mountain"},{"op":"output","node":"zz"}]}"#,
    )
    .unwrap();
    let e = plan(&bad.edits, &Graph::new(), &reg)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("`zz` is not a node") && e.contains("[hills]"),
        "{e}"
    );
    // An empty required input says which kind it takes.
    let bad = parse_reply(
        r#"{"say":"","edits":[{"op":"add","id":"m","type":"blend"},{"op":"add","id":"a","type":"mountain"},{"op":"wire","from":"a","to":"m"}]}"#,
    )
    .unwrap();
    let e = plan(&bad.edits, &Graph::new(), &reg)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("required input 1 `b`, which takes Height") && e.contains("into 1.b"),
        "{e}"
    );
}

#[test]
fn a_flat_result_goes_to_the_correction_round_with_its_cause() {
    let reg = tir_nodes::shared_registry();
    let empty = Graph::new();
    let flat = r#"{"say":"","nodes":[{"id":"p","type":"plane","params":{"height":50}}],"wires":[],"output":"p"}"#;
    let good = r#"{"say":"","nodes":[{"id":"m","type":"mountain"}],"wires":[],"output":"m"}"#;
    let planner = Scripted::new(&[flat, good]);
    let (reply, p) = plan_round(
        &planner,
        "sys",
        &job(&reg, &empty),
        &empty,
        &[ChatMessage::user("a mountain")],
        PlanFormat::Graph,
    )
    .unwrap();
    assert_eq!(planner.count(), 2);
    let ask = planner.calls.lock().unwrap()[1]
        .last()
        .unwrap()
        .content
        .clone();
    assert!(ask.contains("is flat") && ask.contains("plane#1"), "{ask}");
    assert!(ask.contains("whole corrected graph"), "{ask}");
    assert_eq!(p.replies.len(), 2);
    assert!(reply.nodes.is_none() && !reply.edits.is_empty());
    // Failing twice is a PlanFailed that keeps both replies.
    let planner =
        Scripted::new(&[r#"{"say":"","edits":[{"op":"add","id":"x","type":"volcano_maker"}]}"#]);
    let e = plan_round(
        &planner,
        "sys",
        &job(&reg, &empty),
        &empty,
        &[ChatMessage::user("a volcano")],
        PlanFormat::Edits,
    )
    .unwrap_err();
    let f = e.downcast_ref::<PlanFailed>().unwrap();
    assert_eq!(f.replies.len(), 2);
    assert!(f.message.contains("volcano_maker"));
    // Offline replanning of a saved reply.
    let (_, p) = replan(good, &job(&reg, &empty)).unwrap();
    assert_eq!(p.actions.len(), 2);
}

#[test]
fn the_plan_format_follows_the_setting_the_provider_and_the_project() {
    let empty = Graph::new();
    let (_, one) = one_noise();
    let auto = PlanFormat::Auto;
    assert_eq!(
        auto.resolve(&ProviderKind::Spark, &empty),
        PlanFormat::Graph
    );
    assert_eq!(
        auto.resolve(&ProviderKind::Local, &empty),
        PlanFormat::Graph
    );
    assert_eq!(
        auto.resolve(&ProviderKind::Claude, &empty),
        PlanFormat::Edits
    );
    assert_eq!(auto.resolve(&ProviderKind::Spark, &one), PlanFormat::Edits);
    assert_eq!(
        PlanFormat::Graph.resolve(&ProviderKind::Claude, &one),
        PlanFormat::Graph
    );
    assert_eq!(PlanFormat::parse("Graph").unwrap(), PlanFormat::Graph);
    assert!(PlanFormat::parse("json").is_err());
    let s = AiSettings {
        plan_format: PlanFormat::Edits,
        ..Default::default()
    };
    let back: AiSettings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
    assert_eq!(back.plan_format, PlanFormat::Edits);
    let old: AiSettings = toml::from_str("provider = \"spark\"").unwrap();
    assert_eq!(old.plan_format, PlanFormat::Auto);
}

/// The prompt must stay within Spark's limits: the whole system prompt with the three
/// biggest examples under about 40k tokens (4 characters a token).
#[test]
fn the_system_prompt_with_the_biggest_examples_stays_under_40k_tokens() {
    let reg = tir_nodes::shared_registry();
    let all = examples();
    let mut by_size: Vec<&Example> = all.iter().collect();
    by_size.sort_by_key(|e| std::cmp::Reverse(e.graph.len()));
    let picked = &by_size[..3];
    for f in [PlanFormat::Graph, PlanFormat::Edits] {
        let ex = examples_prompt_for(picked, f, &reg);
        let s = system_prompt_for(&reg, &Graph::new(), 8000.0, None, true, &ex, f);
        let tokens = s.len() / 4;
        eprintln!(
            "{} prompt: {} chars, about {tokens} tokens",
            f.label(),
            s.len()
        );
        assert!(tokens < 40_000, "{} prompt is {tokens} tokens", f.label());
        assert!(s.contains("blend mixes exactly two heights"));
    }
    let g = system_prompt_for(
        &reg,
        &Graph::new(),
        8000.0,
        None,
        false,
        "",
        PlanFormat::Graph,
    );
    assert!(g.contains("\"nodes\"") && !g.contains("\"op\":\"add\""));
}

#[test]
fn describes_material_edits() {
    let a = Action::SetMaterials {
        old: None,
        new: Some(tir_core::Materials::starter()),
    };
    assert_eq!(describe(&a), "material: Grass, Rock, Snow");
    assert_eq!(describe(&a.invert()), "material: none");
}

#[test]
fn groups_are_in_the_prompt_the_edits_and_the_plan() {
    let reg = tir_nodes::shared_registry();
    let r = parse_reply(
        r#"{"say":"","edits":[
            {"op":"add","id":"p","type":"plane"},
            {"op":"add","id":"w","type":"warp"},
            {"op":"add","id":"t","type":"terrace"},
            {"op":"wire","from":"p","to":"w"},
            {"op":"wire","from":"w","to":"t"},
            {"op":"group","name":"Steps","nodes":["w","t"],"entry":"w.0","exit":"t.0"}]}"#,
    )
    .unwrap();
    let p = plan(&r.edits, &Graph::new(), &reg).unwrap();
    let mut g = Graph::new();
    for a in &p.actions {
        a.apply(&mut g).unwrap();
    }
    let grp = g.groups.values().next().unwrap().clone();
    assert_eq!(grp.name, "Steps");
    assert_eq!(
        grp.entry,
        Some(PinRef {
            node: NodeId(2),
            pin: 0
        })
    );
    assert_eq!(
        grp.exit,
        Some(PinRef {
            node: NodeId(3),
            pin: 0
        })
    );
    let text = graph_prompt(&g);
    assert!(
        text.contains("group 1 \"Steps\" nodes [2, 3] entry 2.0 exit 3.0"),
        "{text}"
    );
    assert!(!text.contains("(hidden)") && !text.contains("(locked)"));
    // Hidden and locked show in the prompt, on the group and on its nodes.
    let mut shown = g.clone();
    let flags = shown.groups.get_mut(&tir_core::GroupId(1)).unwrap();
    flags.hidden = true;
    flags.locked = true;
    let text = graph_prompt(&shown);
    assert!(
        text.contains("group 1 \"Steps\" (hidden) (locked) nodes"),
        "{text}"
    );
    assert!(text.contains(" (hidden) (locked) {"), "{text}");
    assert_eq!(
        describe(p.actions.last().unwrap()),
        "group 1 \"Steps\" (nodes 2, 3)"
    );
    // The example edits rebuild the same groups.
    let edits: Vec<Edit> = edits_for_graph(&g)
        .into_iter()
        .map(|e| serde_json::from_value(e).unwrap())
        .collect();
    let mut again = Graph::new();
    for a in plan(&edits, &Graph::new(), &reg).unwrap().actions {
        a.apply(&mut again).unwrap();
    }
    assert_eq!(again.groups, g.groups);
    // Removing a member through the assistant keeps the group consistent, and ungroup works.
    let r = parse_reply(
        r#"{"say":"","edits":[{"op":"remove","node":"3"},{"op":"ungroup","group":1}]}"#,
    )
    .unwrap();
    let p = plan(&r.edits, &g, &reg);
    // Terrace was the exit, so the plan's structure check is happy and the group goes.
    let p = p.unwrap();
    match &p.actions[0] {
        Action::RemoveNode { groups, .. } => assert_eq!(groups, &vec![grp.clone()]),
        other => panic!("{other:?}"),
    }
    assert_eq!(describe(&p.actions[1]), "ungroup 1 \"Steps\"");
    let mut renamed = grp.clone();
    renamed.name = "Terraces".into();
    let set = Action::SetGroup {
        old: grp,
        new: renamed,
    };
    assert_eq!(describe(&set), "rename group 1 \"Terraces\"");
}

#[test]
fn plans_add_set_wire_against_a_real_registry() {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let id = g.alloc_id();
    g.nodes.insert(
        id,
        Node {
            id,
            type_id: "fractal_noise".into(),
            params: reg.schema("fractal_noise").unwrap().default_params(),
            pos: [0.0, 0.0],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        },
    );
    let r = parse_reply(
        r#"{"say":"eroding","edits":[
            {"op":"add","id":"e1","type":"erosion","params":{"age":120000,"talus":"40"}},
            {"op":"wire","from":"1","out":0,"to":"e1","input":0},
            {"op":"set","node":"e1","param":"strength","value":9},
            {"op":"output","node":"e1"}]}"#,
    )
    .unwrap();
    let p = plan(&r.edits, &g, &reg).unwrap();
    assert_eq!(p.actions.len(), 4, "{:?}", p.actions);
    assert!(
        matches!(&p.actions[0], Action::AddNode { node } if node.type_id == "erosion" && node.params["age"] == ParamValue::Float(120000.0))
    );
    // "40" is not a number: ignored with a warning, default kept.
    assert_eq!(p.warnings.len(), 1);
    assert!(
        matches!(&p.actions[2], Action::SetParam { new, .. } if *new == ParamValue::Float(1.0))
    );
    assert!(matches!(
        &p.actions[3],
        Action::SetOutput { new: Some(_), .. }
    ));
    // Unknown node type is an error, not a silent skip.
    let bad = parse_reply(r#"{"say":"","edits":[{"op":"add","id":"x","type":"volcano_maker"}]}"#)
        .unwrap();
    assert!(plan(&bad.edits, &g, &reg).is_err());
}

#[test]
fn settings_round_trip_keeps_other_keys() {
    let dir = std::env::temp_dir().join(format!("tir-ai-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("settings.toml");
    std::fs::write(&p, "mode = \"standard\"\n").unwrap();
    let s = AiSettings {
        ollama_model: "qwen".into(),
        ..Default::default()
    };
    s.save(&p).unwrap();
    let back = AiSettings::load_with(&p, &secrets::Memory::default());
    assert_eq!(back.ollama_model, "qwen");
    assert!(back.look, "looking defaults to on");
    assert!(
        std::fs::read_to_string(&p)
            .unwrap()
            .contains("mode = \"standard\"")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn settings_written_for_a_log_never_show_the_key() {
    let s = AiSettings {
        claude_api_key: "sk-ant-test_123".into(),
        ..AiSettings::default()
    };
    let shown = format!("{s:?} {s:#?}");
    assert!(!shown.contains("sk-ant"), "{shown}");
    assert!(shown.contains("<hidden>"));
    assert!(format!("{:?}", AiSettings::default()).contains("<none>"));
}

#[test]
fn claude_with_no_model_named_does_not_start_on_the_largest_model() {
    let m = AiSettings::default().claude_model;
    assert!(m.contains("sonnet") || m.contains("haiku"), "{m}");
}

#[test]
fn plaintext_key_moves_to_the_store_and_leaves_the_file() {
    let dir = std::env::temp_dir().join(format!("tir-ai-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("settings.toml");
    std::fs::write(
        &p,
        "mode = \"standard\"\n[assistant]\nprovider = \"claude\"\nollama_url = \"http://localhost:11434\"\nollama_model = \"\"\nclaude_model = \"claude-opus-5-5\"\nclaude_api_key = \"sk-ant-test_123\"\n",
    )
    .unwrap();
    use secrets::SecretStore;
    let store = secrets::Memory::default();
    let s = AiSettings::load_with(&p, &store);
    assert_eq!(s.claude_api_key, "sk-ant-test_123");
    assert_eq!(s.provider, ProviderKind::Claude);
    assert_eq!(store.get().unwrap().as_deref(), Some("sk-ant-test_123"));
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(!text.contains("sk-ant"), "key still in the file:\n{text}");
    assert!(text.contains("mode = \"standard\""));
    // Next load reads it from the store; saving never writes it.
    let again = AiSettings::load_with(&p, &store);
    assert_eq!(again.claude_api_key, "sk-ant-test_123");
    again.save(&p).unwrap();
    assert!(!std::fs::read_to_string(&p).unwrap().contains("sk-ant"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn parse_reply_never_slices_backwards() {
    for text in ["}x{", "}{", "} {", "{", "}", "say }x{ please"] {
        let e = parse_reply(text).unwrap_err().to_string();
        assert!(e.contains(text), "{text}: {e}");
    }
    // A reply with prose around the object still parses.
    let r = parse_reply(r#"Sure: {"say":"ok","edits":[]} done"#).unwrap();
    assert_eq!(r.say, "ok");
}

/// Whatever a model sends, `plan` answers with a plan or an error; it never panics.
#[test]
fn hostile_plans_are_errors_not_panics() {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let existing = g.add_node(
        "ridged_noise",
        reg.schema("ridged_noise").unwrap().default_params(),
        [0.0, 0.0],
    );
    let id = existing.0;
    let add = |a: &str| format!(r#"{{"op":"add","id":"{a}","type":"ridged_noise"}}"#);
    let plans: Vec<String> = vec![
        // remove then set / wire / unwire / bypass / output / group the same alias
        format!(
            r#"{},{{"op":"remove","node":"a"}},{{"op":"set","node":"a","param":"seed","value":1}}"#,
            add("a")
        ),
        format!(
            r#"{},{{"op":"remove","node":"a"}},{{"op":"wire","from":"a","to":"{id}"}}"#,
            add("a")
        ),
        format!(
            r#"{},{{"op":"remove","node":"a"}},{{"op":"unwire","to":"a"}}"#,
            add("a")
        ),
        format!(
            r#"{},{{"op":"remove","node":"a"}},{{"op":"bypass","node":"a","on":true}}"#,
            add("a")
        ),
        format!(
            r#"{},{{"op":"remove","node":"a"}},{{"op":"output","node":"a"}}"#,
            add("a")
        ),
        format!(
            r#"{},{{"op":"remove","node":"a"}},{{"op":"remove","node":"a"}}"#,
            add("a")
        ),
        format!(
            r#"{},{{"op":"remove","node":"a"}},{{"op":"group","name":"g","nodes":["a"]}}"#,
            add("a")
        ),
        // the same via the number an alias carries
        r#"{"op":"add","id":"n7","type":"ridged_noise"},{"op":"remove","node":"n7"},{"op":"set","node":"7","param":"seed","value":1}"#.to_string(),
        // remove an existing node, then touch it
        format!(
            r#"{{"op":"remove","node":"{id}"}},{{"op":"set","node":"{id}","param":"seed","value":1}}"#
        ),
        format!(r#"{{"op":"remove","node":"{id}"}},{{"op":"remove","node":"{id}"}}"#),
        // unknown node type, unknown ids, dangling wires, bad pins
        r#"{"op":"add","id":"a","type":"no_such_node"}"#.to_string(),
        r#"{"op":"set","node":"999","param":"seed","value":1}"#.to_string(),
        r#"{"op":"wire","from":"zz","to":"qq"}"#.to_string(),
        format!(r#"{{"op":"wire","from":"{id}","out":9,"to":"{id}","input":9}}"#),
        format!(r#"{{"op":"wire","from":"{id}","to":"ghost"}}"#),
        format!(r#"{{"op":"unwire","to":"{id}","input":65535}}"#),
        format!(r#"{{"op":"group","name":"","nodes":[],"entry":"x.y","exit":"{id}.zz"}}"#),
        r#"{"op":"ungroup","group":"none"}"#.to_string(),
        // duplicate aliases
        format!(
            "{},{},{{\"op\":\"set\",\"node\":\"a\",\"param\":\"seed\",\"value\":2}}",
            add("a"),
            add("a")
        ),
        // a wire to itself
        format!(r#"{},{{"op":"wire","from":"a","to":"a"}}"#, add("a")),
    ];
    for body in plans {
        let text = format!(r#"{{"say":"","edits":[{body}]}}"#);
        let Ok(r) = parse_reply(&text) else { continue };
        // Ok or Err are both fine; the call returning at all is the test.
        let _ = plan(&r.edits, &g, &reg);
    }
    // The headline case is an error that names the alias, not a panic.
    let text = format!(
        r#"{{"say":"","edits":[{},{{"op":"remove","node":"a"}},{{"op":"set","node":"a","param":"seed","value":1}}]}}"#,
        add("a")
    );
    let r = parse_reply(&text).unwrap();
    let err = plan(&r.edits, &g, &reg).unwrap_err().to_string();
    assert!(err.contains("`a` is not a node"), "{err}");
    // A graph holding a node of a type the registry lacks is an error, not an unwrap.
    let mut odd = g.clone();
    odd.add_node("vanished_type", Default::default(), [0.0, 0.0]);
    let ghost = odd.nodes.keys().max().unwrap().0;
    let text = format!(
        r#"{{"say":"","edits":[{{"op":"set","node":"{ghost}","param":"seed","value":1}}]}}"#
    );
    let r = parse_reply(&text).unwrap();
    let err = plan(&r.edits, &odd, &reg).unwrap_err().to_string();
    assert!(err.contains("unknown type"), "{err}");
}

/// The Windows key store round-trips a key through DPAPI and never writes it in the clear.
#[cfg(windows)]
#[test]
fn windows_key_store_round_trips_and_is_not_plain_text() {
    use secrets::SecretStore;
    let dir = std::env::temp_dir().join(format!("tir-ai-keytest-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Only this test reads or sets TIR_HOME in this crate.
    unsafe { std::env::set_var("TIR_HOME", &dir) };
    let store = secrets::Keychain;
    assert_eq!(store.get().unwrap(), None);
    store.set("sk-test_FAKE-key-123").unwrap();
    let raw = std::fs::read_to_string(secrets::dpapi_file().unwrap()).unwrap();
    assert!(!raw.contains("FAKE"), "key stored in the clear");
    assert_eq!(
        store.get().unwrap().as_deref(),
        Some("sk-test_FAKE-key-123")
    );
    assert!(store.set("bad key; rm").is_err());
    store.delete().unwrap();
    assert_eq!(store.get().unwrap(), None);
    unsafe { std::env::remove_var("TIR_HOME") };
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_save_is_atomic_and_keeps_other_tables() {
    let dir = std::env::temp_dir().join(format!("tir-ai-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.toml");
    std::fs::write(
        &path,
        "[other]
x = 1
",
    )
    .unwrap();
    let s = AiSettings::default();
    s.save(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("[other]") && text.contains("[assistant]"),
        "{text}"
    );
    assert!(!path.with_extension("toml.tmp").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ollama_must_be_on_this_machine() {
    for ok in [
        "http://localhost:11434",
        "http://127.0.0.1:11434/",
        "http://[::1]:11434",
    ] {
        assert!(check_local_url(ok).is_ok(), "{ok}");
    }
    for bad in [
        "http://192.168.1.20:11434",
        "http://ollama.example.com",
        "http://localhost.evil.com:11434",
        "http://localhost@evil.com",
        "http://127.0.0.1.nip.io",
        "ftp://localhost",
        "localhost:11434",
        "https://LOCALHOST",
        "https://localhost:11434",
    ] {
        let e = check_local_url(bad).unwrap_err().to_string();
        assert!(!e.is_empty(), "{bad}");
    }
    // https gets its own message: a local Ollama server does not speak it.
    let e = check_local_url("https://localhost")
        .unwrap_err()
        .to_string();
    assert!(e.contains("does not use https"), "{e}");
    // The providers refuse before any request is made.
    let o = Ollama {
        url: "http://10.0.0.5:11434".into(),
        model: "x".into(),
    };
    let err = o
        .chat("s", &[ChatMessage::user("hi")], &reply_schema())
        .unwrap_err()
        .to_string();
    assert!(err.contains("not on this computer"), "{err}");
    assert!(ollama_model_list("http://10.0.0.5:11434").is_err());
}

#[test]
fn claude_messages_carry_images_before_the_text() {
    let m = ChatMessage::user("look").with_png(&[1, 2, 3]);
    let j = claude_message(&m);
    assert_eq!(j["content"][0]["type"], "image");
    assert_eq!(j["content"][0]["source"]["type"], "base64");
    assert_eq!(j["content"][0]["source"]["media_type"], "image/png");
    assert_eq!(j["content"][0]["source"]["data"], "AQID");
    assert_eq!(j["content"][1]["text"], "look");
    assert_eq!(claude_message(&ChatMessage::user("x"))["content"], "x");
}

#[test]
fn parses_a_reply_with_text_around_it() {
    let r = parse_reply("Sure. {\"say\":\"ok\",\"edits\":[{\"op\":\"set\",\"node\":\"3\",\"param\":\"age\",\"value\":5000}]} done").unwrap();
    assert_eq!(r.say, "ok");
    assert_eq!(r.edits.len(), 1);
}

/// Scripted model: returns its replies in order (the last one repeats) and counts calls.
struct Scripted {
    replies: Vec<String>,
    calls: std::sync::Mutex<Vec<Vec<ChatMessage>>>,
}

impl Scripted {
    fn new(replies: &[&str]) -> Self {
        Scripted {
            replies: replies.iter().map(|s| s.to_string()).collect(),
            calls: Default::default(),
        }
    }
    fn count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl Provider for Scripted {
    fn chat(
        &self,
        _system: &str,
        history: &[ChatMessage],
        _schema: &serde_json::Value,
    ) -> Result<String> {
        let mut c = self.calls.lock().unwrap();
        let i = c.len().min(self.replies.len() - 1);
        c.push(history.to_vec());
        Ok(self.replies[i].clone())
    }
    fn name(&self) -> String {
        "scripted".into()
    }
}

fn one_noise() -> (std::sync::Arc<Registry>, Graph) {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let id = g.alloc_id();
    g.nodes.insert(
        id,
        Node {
            id,
            type_id: "fractal_noise".into(),
            params: reg.schema("fractal_noise").unwrap().default_params(),
            pos: [0.0, 0.0],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        },
    );
    g.output = Some(id);
    (reg, g)
}

const SET_HEIGHT: &str =
    r#"{"say":"taller","edits":[{"op":"set","node":"1","param":"height","value":900}]}"#;

#[test]
fn correction_runs_at_most_one_extra_round() {
    let (reg, g) = one_noise();
    let job = Job {
        registry: &reg,
        graph: &g,
        extent_m: 4000.0,
        height_range: None,
        teaching: false,
    };
    let planner = Scripted::new(&[SET_HEIGHT]);
    // The eye is never satisfied.
    let eye = Scripted::new(&[
        r#"{"matches":false,"verdict":"the hills are still low","fix":"raise the height"}"#,
    ]);
    let renders = std::sync::Mutex::new(0usize);
    let render = |_: &Graph| -> Result<Vec<u8>> {
        *renders.lock().unwrap() += 1;
        Ok(vec![0x89, b'P', b'N', b'G'])
    };
    let out = look::run(
        &planner,
        Some(&eye),
        true,
        Some(&render),
        &job,
        "",
        &[ChatMessage::user("make the hills taller")],
        PlanFormat::Edits,
    )
    .unwrap();
    assert_eq!(planner.count(), 2, "first plan + exactly one correction");
    assert_eq!(
        eye.count(),
        2,
        "look at the first result and at the corrected one"
    );
    // Before-picture for a planner that sees, then one per look.
    assert_eq!(*renders.lock().unwrap(), 3);
    let l = out.look.unwrap();
    assert!(l.corrected && !l.verdict.matches);
    assert_eq!(out.plan.actions.len(), 2, "both rounds' actions, in order");
    // The correction request carried the verdict and the picture.
    let calls = planner.calls.lock().unwrap();
    let last = calls[1].last().unwrap();
    assert!(last.content.contains("the hills are still low"));
    assert_eq!(last.images.len(), 1);
    assert_eq!(
        calls[0][0].images.len(),
        1,
        "planner saw the before picture"
    );
    // Every eye call got exactly one picture.
    assert!(
        eye.calls
            .lock()
            .unwrap()
            .iter()
            .all(|h| h.len() == 1 && h[0].images.len() == 1)
    );
}

#[test]
fn a_good_verdict_needs_no_correction_and_no_eye_means_no_look() {
    let (reg, g) = one_noise();
    let job = Job {
        registry: &reg,
        graph: &g,
        extent_m: 4000.0,
        height_range: None,
        teaching: false,
    };
    let render = |_: &Graph| -> Result<Vec<u8>> { Ok(vec![1]) };
    let planner = Scripted::new(&[SET_HEIGHT]);
    let eye = Scripted::new(&[r#"{"matches":true,"verdict":"taller hills","fix":""}"#]);
    let hist = [ChatMessage::user("taller")];
    let e = PlanFormat::Edits;
    let out = look::run(
        &planner,
        Some(&eye),
        false,
        Some(&render),
        &job,
        "",
        &hist,
        e,
    )
    .unwrap();
    assert_eq!((planner.count(), eye.count()), (1, 1));
    assert!(planner.calls.lock().unwrap()[0][0].images.is_empty());
    let l = out.look.unwrap();
    assert!(l.verdict.matches && !l.corrected);
    assert!(look::verdict_line(&l).contains("taller hills"));

    let planner = Scripted::new(&[SET_HEIGHT]);
    let out = look::run(&planner, None, false, Some(&render), &job, "", &hist, e).unwrap();
    assert!(out.look.is_none());
    assert_eq!(out.plan.actions.len(), 1);

    // A renderer that fails leaves the plan standing with a note.
    let planner = Scripted::new(&[SET_HEIGHT]);
    let eye = Scripted::new(&[r#"{"matches":true,"verdict":"ok","fix":""}"#]);
    let broken = |_: &Graph| -> Result<Vec<u8>> { Err(anyhow!("no GPU")) };
    let out = look::run(
        &planner,
        Some(&eye),
        false,
        Some(&broken),
        &job,
        "",
        &hist,
        e,
    )
    .unwrap();
    assert!(out.look.is_none() && eye.count() == 0);
    assert!(out.notes.iter().any(|n| n.contains("no GPU")));
}

#[test]
fn the_eval_set_parses_and_scores_a_ranking() {
    let cases = retrieve::eval_cases();
    assert!(cases.len() >= 25, "{} cases", cases.len());
    assert!(cases.iter().all(|c| !c.expect.is_empty()));
    let all = vec![
        ex("Glacial Trough", "a u-shaped glacial valley"),
        ex("Caldera", "a collapsed volcano"),
    ];
    let two = [
        retrieve::EvalCase {
            query: "a fjord".into(),
            expect: vec!["Glacial Trough".into()],
        },
        retrieve::EvalCase {
            query: "a crater".into(),
            expect: vec!["Caldera".into()],
        },
        retrieve::EvalCase {
            query: "gone".into(),
            expect: vec!["Not A Scene".into()],
        },
    ];
    let s = retrieve::hit_at(&two, &all, 1, |q| {
        Ok(if q == "a fjord" { vec![0] } else { vec![0, 1] })
    })
    .unwrap();
    assert_eq!((s.hits, s.scored, s.skipped), (1, 2, 1));
    assert_eq!(s.misses[0].0, "a crater");
    assert_eq!(
        retrieve::rank_by_words(&all, "collapsed volcano", 2),
        vec![1]
    );
}

struct Reverse;
impl retrieve::Reranker for Reverse {
    fn rerank(&self, _q: &str, docs: &[String], top_n: usize) -> Result<Vec<usize>> {
        Ok((0..docs.len()).rev().take(top_n).collect())
    }
    fn model(&self) -> String {
        "reverse".into()
    }
}

#[test]
fn rerank_reorders_the_pool_and_the_index_tracks_the_library() {
    let dir = std::env::temp_dir().join(format!("tir-index-{}", std::process::id()));
    let mut all = vec![
        ex("Erg", "an ocean of sand dunes"),
        ex("Icecap", "a frozen glacier plateau"),
        ex("Atoll", "a ring reef around a lagoon"),
    ];
    let e = FakeEmbed {
        calls: Default::default(),
    };
    let first = retrieve::ranked(&all, "sand dunes", &e, Some(&dir)).unwrap()[0].1;
    assert_eq!(all[first].name, "Erg");
    // The reranker sees the embedding order (Erg first) and here reverses it.
    let order = retrieve::ranked_reranked(&all, "sand dunes", &e, &Reverse, Some(&dir)).unwrap();
    assert_eq!(order.len(), 3);
    assert_ne!(order[0], first);
    let r = retrieve::build_index(&all, &e, Some(&dir)).unwrap();
    assert_eq!((r.briefs, r.embedded, r.dropped), (3, 0, 0));
    all.remove(1);
    all.push(ex("Caldera", "a collapsed volcano"));
    let r2 = retrieve::build_index(&all, &e, Some(&dir)).unwrap();
    assert_eq!((r2.embedded, r2.dropped), (1, 1));
    assert_ne!(r.library_hash, r2.library_hash);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn spark_models_default_per_feature_and_the_settings_hold_no_key() {
    let mut s = AiSettings::default();
    assert_eq!(s.spark_model(SparkRole::Plan), "chat");
    assert_eq!(s.spark_model(SparkRole::Quick), "chat");
    assert_eq!(s.spark_model(SparkRole::Look), "chat");
    assert_eq!(s.spark_model(SparkRole::Embed), "embed");
    assert_eq!(s.spark_model(SparkRole::Rerank), "rerank");
    s.spark_plan_model = " code ".into();
    s.provider = ProviderKind::Spark;
    assert_eq!(s.spark_model(SparkRole::Plan), "code");
    let text = toml::to_string(&s).unwrap();
    assert!(text.contains("provider = \"spark\""));
    assert!(!text.to_lowercase().contains("api_key"), "{text}");
    let back: AiSettings = toml::from_str(&text).unwrap();
    assert_eq!(back.provider, ProviderKind::Spark);
    assert_eq!(back.spark_max_parallel, 8);
}

struct FakeEmbed {
    calls: std::sync::Mutex<usize>,
}

impl retrieve::Embedder for FakeEmbed {
    /// Three axes: sand, ice, water.
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        *self.calls.lock().unwrap() += 1;
        Ok(texts
            .iter()
            .map(|t| {
                let t = t.to_lowercase();
                let has = |ws: &[&str]| ws.iter().filter(|w| t.contains(*w)).count() as f32;
                vec![
                    has(&["dune", "sand", "desert", "erg"]) + 0.01,
                    has(&["glacier", "ice", "snow", "frozen"]) + 0.01,
                    has(&["sea", "coast", "lagoon", "ocean", "beach"]) + 0.01,
                ]
            })
            .collect())
    }
    fn model(&self) -> String {
        "fake".into()
    }
}

fn ex(name: &str, description: &str) -> Example {
    Example {
        name: name.into(),
        description: description.into(),
        extent_m: 1000.0,
        graph: String::new(),
        graph_obj: Graph::new(),
    }
}

#[test]
fn retrieval_by_meaning_finds_the_nearest_brief_and_caches_it() {
    let all = vec![
        ex("Erg", "an ocean of sand dunes"),
        ex("Icecap", "a frozen glacier plateau"),
        ex("Atoll", "a ring reef around a lagoon"),
    ];
    let dir = std::env::temp_dir().join(format!("tir-ai-emb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let e = FakeEmbed {
        calls: Default::default(),
    };
    // No word in common with "Icecap"/"frozen glacier plateau": word overlap cannot find it.
    let req = "put snow and ice on everything";
    assert!(pick_examples(&all, req, 1).is_empty());
    let got = retrieve::nearest(&all, req, 1, &e, Some(&dir)).unwrap();
    assert_eq!(got[0].name, "Icecap");
    assert_eq!(
        *e.calls.lock().unwrap(),
        2,
        "documents once, then the query"
    );
    // Second request: documents come from the disk cache, only the query is embedded.
    let e2 = FakeEmbed {
        calls: Default::default(),
    };
    let got = retrieve::nearest(&all, "a sandy desert", 2, &e2, Some(&dir)).unwrap();
    assert_eq!(got[0].name, "Erg");
    assert_eq!(*e2.calls.lock().unwrap(), 1);
    assert!(
        std::fs::read_dir(&dir)
            .unwrap()
            .any(|f| f.unwrap().file_name() == "embeddings-fake.json")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn without_ollama_retrieval_falls_back_to_words_and_nothing_looks() {
    let all = vec![ex("Erg Sand Sea", "dunes"), ex("Fjord", "a sea inlet")];
    // Port 9 on this machine: nothing listens, nothing leaves the computer.
    let dead = retrieve::OllamaEmbedder {
        url: "http://127.0.0.1:9".into(),
        model: "nomic-embed-text".into(),
    };
    let (got, how) = retrieve::pick(&all, "a fjord", 1, Some(&dead), None);
    assert_eq!(got[0].name, "Fjord");
    assert!(matches!(how, retrieve::Retrieval::Words(_)));
    let (got, how) = retrieve::pick(&all, "sand", 1, None, None);
    assert_eq!(got[0].name, "Erg Sand Sea");
    assert!(matches!(how, retrieve::Retrieval::Words(_)));

    let s = AiSettings {
        ollama_url: "http://127.0.0.1:9".into(),
        ollama_model: "qwen".into(),
        ..Default::default()
    };
    let m = choose_models(&s);
    assert!(m.eye.is_none() && m.embedder.is_none() && !m.planner_sees);
    assert!(m.notes.iter().any(|n| n.contains(VISION_PULL)));
}

#[test]
fn a_large_spark_model_plans_alone_with_no_second_model_to_look() {
    let s = AiSettings {
        provider: ProviderKind::Spark,
        ollama_url: "http://127.0.0.1:9".into(),
        spark_plan_model: "large-glm".into(),
        look: true,
        ..Default::default()
    };
    let m = choose_models(&s);
    assert!(m.eye.is_none() && !m.planner_sees);
    assert!(m.embedder.is_none() && m.reranker.is_none());
    assert!(
        m.notes.iter().any(|n| n.contains("will not look")),
        "{:?}",
        m.notes
    );
    // A small model still gets its look step.
    let s = AiSettings {
        spark_plan_model: "chat".into(),
        ..s
    };
    assert!(choose_models(&s).eye.is_some());
}

/// A model's reply is untrusted input: whatever it asks for, the plan never carries a setting
/// the node lacks, a value of the wrong kind or out of range, or a wire to a pin that is not
/// there.
#[test]
fn a_hostile_reply_never_writes_an_invalid_param_or_wire() {
    let (reg, g) = one_noise(); // node 1 fractal_noise, the output
    let edits = |json: &str| parse_reply(json).unwrap().edits;
    let p = plan(
        &edits(
            r#"{"say":"","edits":[
                {"op":"set","node":"1","param":"wobble","value":3},
                {"op":"set","node":"1","param":"height","value":"tall"},
                {"op":"set","node":"1","param":"height","value":1e12}]}"#,
        ),
        &g,
        &reg,
    )
    .unwrap();
    let after = apply(&g, &p);
    let height = reg
        .schema("fractal_noise")
        .unwrap()
        .param_schema("height")
        .unwrap();
    let n = &after.nodes[&NodeId(1)];
    assert!(!n.params.contains_key("wobble"));
    assert_eq!(
        n.params["height"],
        height.clamp(ParamValue::Float(1e12)),
        "an out-of-range height is brought into range"
    );
    assert!(p.warnings.iter().any(|w| w.contains("wobble")), "{p:?}");
    assert!(p.warnings.iter().any(|w| w.contains("tall")), "{p:?}");
    for (input, out, says) in [(9, 0, "no input 9"), (0, 7, "no output 7")] {
        let e = plan(
            &edits(&format!(
                r#"{{"say":"","edits":[{{"op":"add","id":"t","type":"terrace"}},
                    {{"op":"wire","from":"1","out":{out},"to":"t","input":{input}}}]}}"#
            )),
            &g,
            &reg,
        )
        .unwrap_err();
        assert!(e.to_string().contains(says), "{e:#}");
    }
}

/// The checked path every plan goes through refuses what the planner's own checks might
/// miss, and clamps what can be brought into range.
#[test]
fn hostile_actions_are_refused_or_clamped_on_the_checked_path() {
    let (reg, g) = one_noise();
    let set = |name: &str, v: ParamValue| Action::SetParam {
        node: NodeId(1),
        name: name.into(),
        old: None,
        new: v,
    };
    let refused = |a: Action| apply_checked(&g, &reg, &[a]).unwrap_err().to_string();
    assert!(refused(set("wobble", ParamValue::Float(1.0))).contains("wobble"));
    assert!(refused(set("height", ParamValue::Text("tall".into()))).contains("tall"));
    let (done, after) = apply_checked(&g, &reg, &[set("height", ParamValue::Float(1e12))]).unwrap();
    let height = reg
        .schema("fractal_noise")
        .unwrap()
        .param_schema("height")
        .unwrap();
    let clamped = height.clamp(ParamValue::Float(1e12));
    assert_eq!(done, vec![set("height", clamped.clone())]);
    assert_eq!(after.nodes[&NodeId(1)].params["height"], clamped);
    // A node added with a setting it lacks, and a wire into an input that does not exist.
    let mut terrace = g.nodes[&NodeId(1)].clone();
    terrace.id = NodeId(2);
    terrace.type_id = "terrace".into();
    terrace.params = Default::default();
    let mut odd = terrace.clone();
    odd.params.insert("wobble".into(), ParamValue::Bool(true));
    assert!(refused(Action::AddNode { node: odd }).contains("wobble"));
    let wire = |pin: u16| Action::Connect {
        wire: Wire {
            from: PinRef {
                node: NodeId(1),
                pin: 0,
            },
            to: PinRef {
                node: NodeId(2),
                pin,
            },
        },
    };
    let add = Action::AddNode { node: terrace };
    let e = apply_checked(&g, &reg, &[add.clone(), wire(9)]).unwrap_err();
    assert!(e.to_string().contains("no input 10"), "{e:#}");
    assert!(apply_checked(&g, &reg, &[add, wire(0)]).is_ok());
    // A wire to a node that is not there does not apply.
    assert!(refused(wire(0)).contains("did not apply"));
}
