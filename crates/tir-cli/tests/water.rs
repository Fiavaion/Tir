//! Regression guard: in every shipped Scene and Recipe, and a River Valley led by a Guide, the drawn water agrees with the drawn
//! ground (see `tir_cli::water`), and no graph puts a height change after Rivers.

use tir_cli::water::{WaterReport, water_check};
use tir_core::{
    Action, Node, NodeId, PATHS_PARAM, ParamValue, Path, PathList, PathPoint, PinRef, Wire,
};
use tir_project::Project;

/// Fine enough that a river is a few cells wide, coarse enough to keep the suite quick.
const RES: u32 = 505;

/// Off-channel water sloping more than 5°, as a share of the wet cells. Lake shores and the
/// one-cell fringe where a river meets a lake can show a steep step between two wet cells on a
/// coarse grid; anything above this is water lying on a hillside.
const SHEET_SHARE: f32 = 0.005;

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
    // Rivers led by a Guide (the Drawn River Scene is one already): the River Valley Recipe
    // with a line drawn across it, wavering over its valleys and ridges.
    let dir = tempfile::tempdir().unwrap();
    let mut p = tir_learn::build_recipe("river-valley", &dir.path().join("p.tir")).unwrap();
    // The Rivers whose water is drawn: the last one that is not bypassed.
    let rivers = p
        .graph
        .topo_order()
        .into_iter()
        .rev()
        .find(|id| p.graph.nodes[id].type_id == "rivers" && !p.graph.is_bypassed(*id))
        .unwrap();
    let (s, o) = (p.meta.extent.size_m[0], p.meta.extent.origin_m);
    let line = Path {
        name: "Guide".into(),
        points: [[0.08, 0.5], [0.35, 0.42], [0.6, 0.6], [0.92, 0.5]]
            .iter()
            .map(|q| PathPoint::new([o[0] + q[0] * s, o[1] + q[1] * s], 60.0, 0.0))
            .collect(),
    };
    let reg = tir_nodes::registry();
    let mut params = reg.schema("path").unwrap().default_params();
    params.insert(
        PATHS_PARAM.into(),
        ParamValue::Paths(PathList::new(vec![line])),
    );
    let path = p.graph.add_node("path", params, [0.0, 0.0]);
    p.graph
        .connect(
            PinRef { node: path, pin: 1 },
            PinRef {
                node: rivers,
                pin: 1,
            },
        )
        .unwrap();
    out.push(("guided:river-valley".into(), p, dir));
    out
}

#[test]
fn water_never_runs_uphill_or_lies_on_a_hillside() {
    let engine = tir_cli::make_engine(true);
    let mut bad = Vec::new();
    for (name, p, _dir) in projects() {
        let Some(r): Option<WaterReport> = water_check(&engine, &p, RES).unwrap() else {
            continue;
        };
        if r.uphill > 0 || r.sea_above > 0 || r.sheet as f32 > SHEET_SHARE * r.wet as f32 {
            bad.push(format!("{name}: {r}"));
        }
    }
    assert!(
        bad.is_empty(),
        "water disagrees with the ground:\n{}",
        bad.join("\n")
    );
}

/// A plain rising `rise` metres over 8 km with low hills, a channel node of type `ty` on it
/// (with `params`) and Rivers after it, the channel node's Water (if it has one) wired into
/// Rivers' Water.
fn channel_project(ty: &str, rise: f32, params: &[(&str, ParamValue)]) -> Project {
    let reg = tir_nodes::registry();
    let add = |g: &mut tir_core::Graph, t: &str, ps: &[(&str, ParamValue)]| {
        let mut p = reg.schema(t).unwrap().default_params();
        for (k, v) in ps {
            p.insert((*k).into(), v.clone());
        }
        g.add_node(t, p, [0.0, 0.0])
    };
    let pin = |node, pin| PinRef { node, pin };
    let mut g = tir_core::Graph::new();
    let ramp = add(&mut g, "slope_ramp", &[("rise", ParamValue::Float(rise))]);
    let hills = add(
        &mut g,
        "fractal_noise",
        &[
            ("height", ParamValue::Float(40.0)),
            ("scale", ParamValue::Float(2500.0)),
            ("seed", ParamValue::Int(3)),
        ],
    );
    let land = add(&mut g, "blend", &[("mode", ParamValue::Enum("add".into()))]);
    let chan = add(&mut g, ty, params);
    let rivers = add(&mut g, "rivers", &[("min_area", ParamValue::Float(2.0))]);
    g.connect(pin(ramp, 0), pin(land, 0)).unwrap();
    g.connect(pin(hills, 0), pin(land, 1)).unwrap();
    g.connect(pin(land, 0), pin(chan, 0)).unwrap();
    g.connect(pin(chan, 0), pin(rivers, 0)).unwrap();
    if reg.schema(ty).unwrap().outputs[1].name == "water" {
        g.connect(pin(chan, 1), pin(rivers, 2)).unwrap();
    }
    g.output = Some(rivers);
    let mut p = Project::new(ty);
    p.meta.extent = tir_core::Extent::square(8000.0);
    p.graph = g;
    p
}

/// Meanders' oxbow lakes and Braided River's side channels, laid in through Rivers' Water,
/// never run uphill or lie on a hillside (Delta and Tidal Creeks are covered by the River Delta
/// and Estuary Marsh Scenes).
#[test]
fn channel_nodes_keep_water_downhill() {
    let engine = tir_cli::make_engine(true);
    let cases = [
        channel_project(
            "meanders",
            30.0,
            &[
                ("width", ParamValue::Float(60.0)),
                ("oxbows", ParamValue::Float(1.5)),
                ("min_area", ParamValue::Float(4.0)),
            ],
        ),
        channel_project(
            "braided_river",
            300.0,
            &[
                ("width", ParamValue::Float(700.0)),
                ("min_area", ParamValue::Float(4.0)),
            ],
        ),
    ];
    for p in cases {
        let r = water_check(&engine, &p, RES).unwrap().unwrap();
        assert!(r.wet > 100, "{}: water", p.meta.name);
        assert!(
            r.uphill == 0 && r.climbs == 0 && r.sheet as f32 <= SHEET_SHARE * r.wet as f32,
            "{}: {r}",
            p.meta.name
        );
    }
}

#[test]
fn shipped_graphs_put_rivers_last() {
    let reg = tir_nodes::shared_registry();
    for (name, p, _dir) in projects() {
        let lints = tir_core::lint::lint(&p.graph, &reg);
        assert!(lints.is_empty(), "{name}: {lints:?}");
    }
}

#[test]
fn a_height_change_after_rivers_is_flagged() {
    let reg = tir_nodes::shared_registry();
    let dir = tempfile::tempdir().unwrap();
    let mut p = tir_learn::build_recipe("river-valley", &dir.path().join("p.tir")).unwrap();
    let rivers = p.graph.result_node().unwrap();
    assert_eq!(p.graph.nodes[&rivers].type_id, "rivers");
    // Add a Terrace after Rivers and show it.
    let id: NodeId = p.graph.alloc_id();
    let node = Node {
        id,
        type_id: "terrace".into(),
        params: Default::default(),
        pos: [0.0, 0.0],
        bypass: false,
        note: String::new(),
        locked: false,
        frozen: false,
    };
    p.history
        .apply(&mut p.graph, Action::AddNode { node })
        .unwrap();
    let wire = Wire {
        from: PinRef {
            node: rivers,
            pin: 0,
        },
        to: PinRef { node: id, pin: 0 },
    };
    p.history
        .apply(&mut p.graph, Action::Connect { wire })
        .unwrap();
    p.graph.output = Some(id);
    let lints = tir_core::lint::lint(&p.graph, &reg);
    assert_eq!(lints.len(), 1, "{lints:?}");
    assert!(
        lints[0].contains("Terrace") && lints[0].contains("Rivers"),
        "{}",
        lints[0]
    );
    // Bypassed, it changes nothing.
    p.graph.nodes.get_mut(&id).unwrap().bypass = true;
    assert!(tir_core::lint::lint(&p.graph, &reg).is_empty());
}
