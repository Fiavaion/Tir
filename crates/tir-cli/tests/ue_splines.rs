//! A build sends the drawn paths that shape the result as Landscape Spline data in the
//! sidecar (the contract with `tir_import.py`): metres from the landscape's first vertex, heights on the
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

fn count(g: &Graph) -> usize {
    tir_cli::ue_splines::wired_path_count(g, &tir_nodes::shared_registry())
}

/// Metres from the landscape's first vertex for a Tír coordinate. Unreal stretches the height
/// image (129 texels here) edge to edge over the extent, whatever the landscape's vertex count
/// (505), so the half-cell correction uses the image's width.
fn land(x: f32, o: f32) -> f32 {
    tir_ue::landscape_m(x - o, 4000.0, 129)
}

fn near(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
}

#[test]
fn wired_paths_go_as_splines_on_the_ground_in_the_landscape_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let (g, _) = graph(true);
    let mut p = project(g.clone(), 0.5);
    let (rep, ue) = build(&p, &tmp.path().join("a"));
    assert_eq!(rep.splines, vec!["Valley Road"]);
    assert!(
        ue.get("spline_meshes").is_none(),
        "road meshes are off by default: {ue}"
    );
    let imp: tir_ue::UeImport = serde_json::from_value(ue).unwrap();
    assert_eq!(imp.scale, 0.5);
    assert_eq!(imp.layout.vertices, 505);
    assert_eq!(imp.paths.len(), 1);
    let s = &imp.paths[0];
    assert_eq!(s.name, "Valley Road");
    assert_eq!(s.falloff_m, 120.0);
    // Metres from the landscape's first vertex, at real size: the scale is applied in Unreal.
    let (ox, oy) = (EXTENT.origin_m[0], EXTENT.origin_m[1]);
    let l = |x: f32, y: f32| [land(x, ox), land(y, oy)];
    assert!(
        near(s.points[0].pos_m, l(-500.0, 2500.0)),
        "{:?}",
        s.points[0]
    );
    assert!(near(s.points.last().unwrap().pos_m, l(2500.0, 5000.0)));
    assert!(s.points.iter().any(|q| near(q.pos_m, l(1000.0, 3600.0))));
    // Heights are the final terrain's (the valley included), not the hills', at the Tír point.
    let engine = tir_cli::make_engine(true);
    let target = CookTarget::square(129, EXTENT);
    let (v, _) = engine
        .cook(&g, g.output.unwrap(), &target, &CancelToken::new(), None)
        .unwrap();
    let h = v[0].field().unwrap();
    let tir = |u: f32, o: f32| (u / 4000.0 * 128.0 + 0.5) / 129.0 * 4000.0 + o;
    for q in &s.points {
        let want = h.sample_world(tir(q.pos_m[0], ox), tir(q.pos_m[1], oy));
        assert!((q.z_m - want).abs() < 1e-2, "{} vs {want}", q.z_m);
    }
    // In Unreal, at half size, from the landscape's first vertex.
    let cm = tir_ue::spline_point_cm(&s.points[0], imp.scale, [1000.0, -2000.0]);
    let want = [
        1000.0 + s.points[0].pos_m[0] * 50.0,
        -2000.0 + s.points[0].pos_m[1] * 50.0,
    ];
    assert_eq!(cm[..2], want);
    assert!((cm[2] - s.points[0].z_m * 50.0).abs() < 1e-2);
    // The cheat sheet says what they are.
    let sheet = std::fs::read_to_string(&rep.cheat_sheet_path).unwrap();
    assert!(sheet.contains("Landscape Splines") && sheet.contains("**Valley Road**"));
    assert_eq!(count(&g), 1);
    // Road meshes on: the sidecar says so.
    p.meta.ue.road_meshes = true;
    let (_, ue) = build(&p, &tmp.path().join("b"));
    assert_eq!(ue["spline_meshes"], serde_json::Value::Bool(true));
}

/// Metres from `q` to the polyline through `pts`.
fn to_polyline(q: [f32; 2], pts: &[[f32; 2]]) -> f32 {
    pts.windows(2)
        .map(|w| {
            let (a, b) = (w[0], w[1]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            let t = if len2 > 0.0 {
                (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (q[0] - a[0] - t * dx).hypot(q[1] - a[1] - t * dy)
        })
        .fold(f32::INFINITY, f32::min)
}

/// With Wander, the spline follows the wandered line the terrain was carved along, not the
/// line as drawn: every control point lies on the Path's wandered curve, the ends stay on the
/// drawn ends, and in between the spline strays from the drawn line as the carving does. Short
/// bends (a small Wander) get control points closer together, so the spline as Unreal draws it
/// between them (a Hermite curve along each point's direction, `tir_import.py`'s TangentLen of
/// one chord) stays within a few metres of the wandered line.
#[test]
fn a_wandered_path_goes_as_a_spline_along_the_wandered_line() {
    let tmp = tempfile::tempdir().unwrap();
    for (w, seed) in [(200.0f32, 3), (20.0, 3), (20.0, 8)] {
        let (mut g, path) = graph(true);
        let params = &mut g.nodes.get_mut(&path).unwrap().params;
        params.insert("wander_m".into(), ParamValue::Float(w));
        params.insert("seed".into(), ParamValue::Int(seed));
        let style = tir_nodes::path::Style::from_params(&g.nodes[&path].params);
        let (drawn, line) = (road().curve(), style.curve(&road()));
        let (_, ue) = build(
            &project(g.clone(), 1.0),
            &tmp.path().join(format!("w{w}-{seed}")),
        );
        let imp: tir_ue::UeImport = serde_json::from_value(ue).unwrap();
        let s = &imp.paths[0];
        let (ox, oy) = (EXTENT.origin_m[0], EXTENT.origin_m[1]);
        let l = |p: [f32; 2]| [land(p[0], ox), land(p[1], oy)];
        let wandered: Vec<[f32; 2]> = line.iter().map(|c| l(c.pos)).collect();
        let as_drawn: Vec<[f32; 2]> = drawn.iter().map(|c| l(c.pos)).collect();
        assert!(near(s.points[0].pos_m, as_drawn[0]));
        assert!(near(
            s.points.last().unwrap().pos_m,
            *as_drawn.last().unwrap()
        ));
        for q in &s.points {
            let off = to_polyline(q.pos_m, &wandered);
            assert!(off < 1e-2, "{w} m: {:?} is off the wandered line", q.pos_m);
        }
        let strays = s
            .points
            .iter()
            .map(|q| to_polyline(q.pos_m, &as_drawn))
            .fold(0.0f32, f32::max);
        assert!(
            strays > 0.3 * w,
            "{w} m: the spline keeps to the drawn line: {strays} m"
        );
        // Between the control points, as Unreal draws it.
        let mut worst = 0.0f32;
        for k in s.points.windows(2) {
            let (a, b) = (&k[0], &k[1]);
            let len = (b.pos_m[0] - a.pos_m[0])
                .hypot(b.pos_m[1] - a.pos_m[1])
                .hypot(b.z_m - a.z_m);
            for t in [0.25f32, 0.5, 0.75] {
                let (h00, h10) = (
                    2.0 * t.powi(3) - 3.0 * t * t + 1.0,
                    t.powi(3) - 2.0 * t * t + t,
                );
                let (h01, h11) = (-2.0 * t.powi(3) + 3.0 * t * t, t.powi(3) - t * t);
                let at = |i: usize| {
                    h00 * a.pos_m[i]
                        + h10 * len * a.dir[i]
                        + h01 * b.pos_m[i]
                        + h11 * len * b.dir[i]
                };
                worst = worst.max(to_polyline([at(0), at(1)], &wandered));
            }
        }
        eprintln!(
            "Wander {w} m, seed {seed}: {} control points, spline at most {worst:.1} m off the line",
            s.points.len()
        );
        assert!(
            worst < 3.0,
            "{w} m: the spline strays {worst} m from the line"
        );
        // And Wander 0 sends the drawn line, as before.
        let unwandered = tir_nodes::path::Style {
            wander_m: 0.0,
            ..style
        };
        assert_eq!(unwandered.curve(&road()), drawn);
    }
}

#[test]
fn bypassed_or_unwired_paths_send_nothing_and_write_no_key() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut g, path) = graph(true);
    g.node_mut(path).unwrap().bypass = true;
    let (bypassed, ue) = build(&project(g.clone(), 1.0), &tmp.path().join("a"));
    assert!(bypassed.splines.is_empty());
    assert!(ue.get("paths").is_none(), "{ue}");
    assert_eq!(count(&g), 0);
    let (g, _) = graph(false);
    let mut p = project(g.clone(), 1.0);
    // Road meshes on with no paths writes nothing either.
    p.meta.ue.road_meshes = true;
    let (unwired, ue) = build(&p, &tmp.path().join("b"));
    assert!(unwired.splines.is_empty());
    assert!(
        ue.get("paths").is_none() && ue.get("spline_meshes").is_none(),
        "{ue}"
    );
    assert_eq!(count(&g), 0);
    let sheet = std::fs::read_to_string(&unwired.cheat_sheet_path).unwrap();
    assert!(!sheet.contains("Landscape Splines"));
}

/// A bypassed Blend passes on its first input (the hills), so the Path in its second input
/// shapes nothing and is not sent; un-bypassed, it is.
#[test]
fn a_path_behind_a_bypassed_node_s_other_input_sends_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut g, _) = graph(true);
    let blend = g.output.unwrap();
    assert_eq!(count(&g), 1);
    g.node_mut(blend).unwrap().bypass = true;
    assert_eq!(count(&g), 0);
    let (rep, ue) = build(&project(g, 1.0), tmp.path());
    assert!(rep.splines.is_empty());
    assert!(ue.get("paths").is_none(), "{ue}");
}

/// A Path in the input a bypassed node passes on still shapes the terrain and is sent.
#[test]
fn a_path_a_bypassed_node_passes_on_is_sent() {
    let (mut g, path) = graph(true);
    let reg = tir_nodes::registry();
    let mut params = reg.schema("blend").unwrap().default_params();
    params.insert("mode".into(), ParamValue::Enum("add".into()));
    let top = g.add_node("blend", params, [0.0, 0.0]);
    let old = g.output.unwrap();
    let pin = |node, pin| PinRef { node, pin };
    g.connect(pin(path, 0), pin(top, 0)).unwrap();
    g.connect(pin(old, 0), pin(top, 1)).unwrap();
    g.output = Some(top);
    g.node_mut(top).unwrap().bypass = true;
    // Only the Path through pin 0 counts; the old Blend (and its Path) is cut off, but it is the
    // same Path, so one path is sent.
    assert_eq!(count(&g), 1);
    g.node_mut(old).unwrap().bypass = true;
    assert_eq!(count(&g), 1);
}

/// More control points than one push may carry: the paths past the cap are left out with a
/// warning, never the whole push.
#[test]
fn paths_past_the_control_point_cap_are_left_out_with_a_warning() {
    let reg = tir_nodes::registry();
    let h = tir_core::Field::new(16, 16, EXTENT);
    // A long zig-zag that needs about 3000 control points at 100 m apart, many times over.
    let zig: Vec<PathPoint> = (0..300)
        .map(|i| {
            PathPoint::new(
                [-900.0 + (i % 2) as f32 * 3800.0, 2100.0 + i as f32 * 12.0],
                20.0,
                5.0,
            )
        })
        .collect();
    let paths: Vec<Path> = (0..10)
        .map(|k| Path {
            name: format!("Zig {k}"),
            points: zig.clone(),
        })
        .collect();
    let mut g = Graph::new();
    let n = add(
        &mut g,
        "path",
        &[(PATHS_PARAM, ParamValue::Paths(PathList::new(paths)))],
    );
    g.output = Some(n);
    let (sent, warnings) = tir_cli::ue_splines::wired_paths(&g, &reg, n, &h, 505);
    let total: usize = sent.iter().map(|s| s.points.len()).sum();
    assert!(total <= tir_ue::MAX_SPLINE_POINTS, "{total}");
    assert!(!sent.is_empty() && sent.len() < 10, "{}", sent.len());
    assert_eq!(warnings.len(), 10 - sent.len());
    assert!(warnings[0].contains("Zig") && warnings[0].contains("control points"));
}

/// A project saved before a Path setting existed (Direction reach, `falloff_m`) has no such
/// param saved: the push reads it through the node's schema, as the cook does, so it gets the
/// default instead of a panic, and the same splines as a project that saved the default.
#[test]
fn a_path_saved_before_a_setting_existed_sends_its_default() {
    let reg = tir_nodes::registry();
    let h = tir_core::Field::new(16, 16, EXTENT);
    let (new, path) = graph(true);
    let mut old = new.clone();
    let saved = &mut old.nodes.get_mut(&path).unwrap().params;
    assert!(
        saved.remove("falloff_m").is_some(),
        "a real param is left out"
    );
    let result = new.output.unwrap();
    let (want, _) = tir_cli::ue_splines::wired_paths(&new, &reg, result, &h, 505);
    let (got, warnings) = tir_cli::ue_splines::wired_paths(&old, &reg, result, &h, 505);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!got.is_empty());
    assert_eq!(got, want);
}

/// The Send to Unreal node's settings read through its schema too: an old project's numeric
/// size is migrated to the nearest landscape size, and missing settings take their defaults.
#[test]
fn unreal_settings_of_an_old_project_read_through_the_schema() {
    let mut g = Graph::new();
    let send = add(&mut g, "send_to_unreal", &[]);
    let defaults = g.nodes[&send].params.clone();
    let params = &mut g.nodes.get_mut(&send).unwrap().params;
    params.clear();
    params.insert("resolution".into(), ParamValue::Int(1000));
    let p = project(g, 1.0);
    let (layer, res) = tir_cli::unreal_node_settings(&p).unwrap();
    let want_layer = match &defaults["layer"] {
        ParamValue::Text(s) if !s.is_empty() => s.clone(),
        _ => "Tir".to_string(),
    };
    assert_eq!(layer, want_layer);
    assert_eq!(
        res,
        tir_nodes::output::landscape_size(Some(&ParamValue::Int(1000)))
    );
    assert_eq!(
        tir_cli::send_foliage(&p),
        defaults["send_foliage"].as_bool()
    );
}
