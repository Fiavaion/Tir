//! A build sends the drawn paths that shape the result as Landscape Spline data in the
//! sidecar (the contract with `tir_import.py`): metres from the terrain's corner, heights on the
//! final terrain, real size with the push's Size in Unreal beside it. A bypassed or unwired Path
//! sends nothing, and a graph without paths writes no `paths` key at all.

use std::path::Path as FsPath;
use tir_core::{
    CancelToken, CookTarget, Extent, Graph, NodeId, PATHS_PARAM, ParamValue, Path, PathList,
    PathPoint, PinRef,
};
use tir_project::Project;

fn add(g: &mut Graph, t: &str, params: &[(&str, ParamValue)]) -> NodeId {
    let reg = tir_nodes::registry();
    let mut p = reg.schema(t).unwrap().default_params();
    for (k, v) in params {
        p.insert((*k).into(), v.clone());
    }
    g.add_node(t, p, [0.0, 0.0])
}

const EXTENT: Extent = Extent {
    origin_m: [-1000.0, 2000.0],
    size_m: [4000.0, 4000.0],
};

fn road() -> Path {
    Path {
        name: "Valley Road".into(),
        points: vec![
            PathPoint::new([-500.0, 2500.0], 60.0, 20.0),
            PathPoint::new([1000.0, 3600.0], 80.0, 20.0),
            PathPoint::new([2500.0, 5000.0], 60.0, 20.0),
        ],
    }
}

/// Hills plus a valley along the road; `wired` false shows the hills alone, the Path unconnected.
fn graph(wired: bool) -> (Graph, NodeId) {
    let mut g = Graph::new();
    let hills = add(
        &mut g,
        "fractal_noise",
        &[
            ("height", ParamValue::Float(300.0)),
            ("scale", ParamValue::Float(1500.0)),
        ],
    );
    let path = add(
        &mut g,
        "path",
        &[
            (PATHS_PARAM, ParamValue::Paths(PathList::new(vec![road()]))),
            ("profile", ParamValue::Enum("Valley".into())),
            ("edge_m", ParamValue::Float(120.0)),
        ],
    );
    let blend = add(&mut g, "blend", &[("mode", ParamValue::Enum("add".into()))]);
    let pin = |node, pin| PinRef { node, pin };
    g.connect(pin(hills, 0), pin(blend, 0)).unwrap();
    if wired {
        g.connect(pin(path, 0), pin(blend, 1)).unwrap();
        g.output = Some(blend);
    } else {
        g.output = Some(hills);
    }
    (g, path)
}

fn build(p: &Project, out: &FsPath) -> (tir_cli::BuildReport, serde_json::Value) {
    let engine = tir_cli::make_engine(true);
    let rep = tir_cli::build(
        p,
        &engine,
        &tir_cli::BuildOptions {
            res: 129,
            out: out.to_path_buf(),
            format: "png16".into(),
            overrides: vec![],
            cpu: true,
            name: Some("terrain".into()),
            layers: false,
            memory_check: false,
        },
        &CancelToken::new(),
    )
    .unwrap();
    let side = tir_io::read_sidecar(&rep.sidecar_path).unwrap();
    (rep, side.ue.unwrap())
}

fn project(g: Graph, scale: f32) -> Project {
    let mut p = Project::new("Splines");
    p.meta.extent = EXTENT;
    p.meta.ue.scale = scale;
    p.graph = g;
    p
}

#[test]
fn wired_paths_go_as_splines_on_the_ground_in_the_terrain_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let (g, _) = graph(true);
    let p = project(g.clone(), 0.5);
    let (rep, ue) = build(&p, tmp.path());
    assert_eq!(rep.splines, vec!["Valley Road"]);
    let imp: tir_ue::UeImport = serde_json::from_value(ue).unwrap();
    assert_eq!(imp.scale, 0.5);
    assert_eq!(imp.paths.len(), 1);
    let s = &imp.paths[0];
    assert_eq!(s.name, "Valley Road");
    assert_eq!(s.falloff_m, 120.0);
    // Metres from the terrain's corner, at real size: the push's scale is applied in Unreal.
    assert_eq!(s.points[0].pos_m, [500.0, 500.0]);
    assert_eq!(s.points.last().unwrap().pos_m, [3500.0, 3000.0]);
    assert!(s.points.iter().any(|q| q.pos_m == [2000.0, 1600.0]));
    // Heights are the final terrain's (the valley included), not the hills'.
    let engine = tir_cli::make_engine(true);
    let target = CookTarget::square(129, EXTENT);
    let (v, _) = engine
        .cook(&g, g.output.unwrap(), &target, &CancelToken::new(), None)
        .unwrap();
    let h = v[0].field().unwrap();
    for q in &s.points {
        let (wx, wy) = (
            q.pos_m[0] + EXTENT.origin_m[0],
            q.pos_m[1] + EXTENT.origin_m[1],
        );
        assert!((q.z_m - h.sample_world(wx, wy)).abs() < 1e-3);
    }
    // In Unreal, at half size, from the landscape's first vertex.
    let cm = tir_ue::spline_point_cm(&s.points[0], imp.scale, [1000.0, -2000.0]);
    assert_eq!(cm[..2], [1000.0 + 25_000.0, -2000.0 + 25_000.0]);
    assert!((cm[2] - s.points[0].z_m * 50.0).abs() < 1e-2);
    // The cheat sheet says what they are.
    let sheet = std::fs::read_to_string(&rep.cheat_sheet_path).unwrap();
    assert!(sheet.contains("Landscape Splines") && sheet.contains("**Valley Road**"));
    assert_eq!(tir_cli::ue_splines::wired_path_count(&g), 1);
}

#[test]
fn bypassed_or_unwired_paths_send_nothing_and_write_no_key() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut g, path) = graph(true);
    g.node_mut(path).unwrap().bypass = true;
    let (bypassed, ue) = build(&project(g.clone(), 1.0), &tmp.path().join("a"));
    assert!(bypassed.splines.is_empty());
    assert!(ue.get("paths").is_none(), "{ue}");
    assert_eq!(tir_cli::ue_splines::wired_path_count(&g), 0);
    let (g, _) = graph(false);
    let (unwired, ue) = build(&project(g.clone(), 1.0), &tmp.path().join("b"));
    assert!(unwired.splines.is_empty());
    assert!(ue.get("paths").is_none(), "{ue}");
    assert_eq!(tir_cli::ue_splines::wired_path_count(&g), 0);
    let sheet = std::fs::read_to_string(&unwired.cheat_sheet_path).unwrap();
    assert!(!sheet.contains("Landscape Splines"));
}
