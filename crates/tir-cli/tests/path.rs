//! Path through the engine and the renderer: an S drawn as a Path with the Ridge profile,
//! added to rolling hills, makes a range whose crest follows the S. The crest is found by
//! looking for the highest ground across the S and measured against the drawn curve; the
//! cook matches between a 505² preview and a 2017² build and between runs, and a saved project
//! renders it. The Guided Range Scene steers ridged noise by the Path's Direction: its crests
//! follow the drawn lines and its ridges run along them.

use std::sync::Arc;
use tir_core::{
    CancelToken, CookTarget, Engine, Extent, Field, Graph, NodeId, PATHS_PARAM, ParamValue, Path,
    PathList, PathPoint, PinRef,
};

fn add(g: &mut Graph, t: &str, params: &[(&str, ParamValue)], x: f32) -> NodeId {
    let reg = tir_nodes::registry();
    let mut p = reg.schema(t).unwrap().default_params();
    for (k, v) in params {
        p.insert((*k).into(), v.clone());
    }
    g.add_node(t, p, [x, 0.0])
}

fn pin(node: NodeId, pin: u16) -> PinRef {
    PinRef { node, pin }
}

const SIZE: f32 = 8192.0;

/// An S across the map in seven clicks, wider and higher in the middle.
fn s_path() -> Path {
    let pts = [
        [1100.0, 4300.0],
        [2200.0, 2500.0],
        [3400.0, 2300.0],
        [4100.0, 4100.0],
        [4800.0, 5900.0],
        [6000.0, 5800.0],
        [7100.0, 4000.0],
    ];
    Path {
        name: "S range".into(),
        points: pts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mid = 1.0 - (i as f32 - 3.0).abs() / 3.0;
                PathPoint::new(*p, 900.0 + 500.0 * mid, 700.0 + 500.0 * mid)
            })
            .collect(),
    }
}

/// Hills, the S as a ridge, and the two added together.
fn graph() -> (Graph, NodeId, NodeId) {
    let mut g = Graph::new();
    let hills = add(
        &mut g,
        "fractal_noise",
        &[
            ("height", ParamValue::Float(220.0)),
            ("scale", ParamValue::Float(2600.0)),
        ],
        0.0,
    );
    let path = add(
        &mut g,
        "path",
        &[
            (
                PATHS_PARAM,
                ParamValue::Paths(PathList::new(vec![s_path()])),
            ),
            ("profile", ParamValue::Enum("Ridge".into())),
            ("edge_m", ParamValue::Float(500.0)),
        ],
        0.0,
    );
    let blend = add(
        &mut g,
        "blend",
        &[("mode", ParamValue::Enum("add".into()))],
        200.0,
    );
    g.connect(pin(hills, 0), pin(blend, 0)).unwrap();
    g.connect(pin(path, 0), pin(blend, 1)).unwrap();
    g.output = Some(blend);
    (g, path, blend)
}

fn cook(engine: &Engine, g: &Graph, n: NodeId, res: u32, pin: usize) -> Arc<Field> {
    let t = CookTarget::square(res, Extent::square(SIZE));
    let (v, _) = engine.cook(g, n, &t, &CancelToken::new(), None).unwrap();
    v[pin].field().unwrap().clone()
}

/// Distance from `p` to the drawn curve, metres.
fn to_curve(curve: &[tir_core::CurveSample], p: [f32; 2]) -> f32 {
    curve
        .windows(2)
        .map(|w| {
            let (a, b) = (w[0].pos, w[1].pos);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let t =
                (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
        })
        .fold(f32::INFINITY, f32::min)
}

#[test]
fn an_s_drawn_as_a_ridge_gives_a_range_whose_crest_follows_the_s() {
    let (g, _, blend) = graph();
    let engine = tir_cli::make_engine(false);
    let res = 513;
    let h = cook(&engine, &g, blend, res, 0);
    let curve = s_path().curve();
    let e = h.extent;
    let mpp = SIZE / res as f32;
    // Walk the S every 100 m and look across it, along the normal, for the highest ground
    // within 1.5 km either side: that is the crest there.
    let len = curve.last().unwrap().s_m;
    let mut offsets = vec![];
    let mut s = 300.0;
    while s < len - 300.0 {
        let c = curve.iter().find(|c| c.s_m >= s).unwrap();
        let n = [-c.tangent[1], c.tangent[0]];
        let (mut best, mut at) = (f32::NEG_INFINITY, c.pos);
        let mut k = -1500.0;
        while k <= 1500.0 {
            let p = [c.pos[0] + n[0] * k, c.pos[1] + n[1] * k];
            let v = h.sample_world(p[0], p[1]);
            if v > best {
                best = v;
                at = p;
            }
            k += mpp * 0.5;
        }
        offsets.push(to_curve(&curve, at));
        s += 100.0;
    }
    let mean = offsets.iter().sum::<f32>() / offsets.len() as f32;
    let worst = offsets.iter().copied().fold(0.0f32, f32::max);
    let within = offsets.iter().filter(|d| **d < 250.0).count() as f32 / offsets.len() as f32;
    eprintln!(
        "crest vs S over {} m: mean {mean:.0} m, worst {worst:.0} m, {:.0}% within 250 m",
        len as u32,
        within * 100.0
    );
    assert!(offsets.len() > 80, "{} looks across", offsets.len());
    assert!(mean < 120.0, "the crest strays {mean} m on average");
    assert!(
        within > 0.95,
        "only {:.0}% of the crest is near the S",
        within * 100.0
    );
    assert!(worst < 500.0, "the crest leaves the S by {worst} m");
    // The crest stands well above the hills, all the way along.
    let hills = cook(&engine, &g, NodeId(1), res, 0);
    let (_, hi) = hills.min_max();
    let mid = curve[curve.len() / 2].pos;
    assert!(h.sample_world(mid[0], mid[1]) > hi + 500.0);
    // Far from the S the land is the hills alone.
    let p = e.world_at(res - 3, 2, res, res);
    assert_eq!(h.sample_world(p[0], p[1]), hills.sample_world(p[0], p[1]));
}

#[test]
fn the_path_matches_between_preview_and_build_and_between_runs() {
    let (g, path, _) = graph();
    let engine = tir_cli::make_engine(false);
    for (pin, scale) in [(0, 1200.0), (1, 1.0)] {
        let preview = cook(&engine, &g, path, 505, pin);
        let build = cook(&engine, &g, path, 2017, pin);
        let (mut sum, mut worst) = (0.0f64, 0.0f32);
        for y in 0..preview.h {
            for x in 0..preview.w {
                let p = preview.extent.world_at(x, y, preview.w, preview.h);
                let d = (preview.get(x, y) - build.sample_world(p[0], p[1])).abs() / scale;
                sum += d as f64;
                worst = worst.max(d);
            }
        }
        let mean = sum / (preview.w * preview.h) as f64;
        assert!(
            mean < 0.002 && worst < 0.1,
            "pin {pin}: mean {mean}, worst {worst}"
        );
        // A fresh engine (no cache) gives the same bytes.
        let again = cook(&tir_cli::make_engine(true), &g, path, 505, pin);
        let bits = |f: &Field| f.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&preview), bits(&again));
    }
}

/// The plan's build size, 8129², against the 505² preview. Run with
/// `cargo test --release -p tir-cli --test path -- --ignored --nocapture`.
#[test]
#[ignore]
fn a_505_preview_matches_an_8129_build() {
    let (g, path, _) = graph();
    let engine = tir_cli::make_engine(true);
    let t0 = std::time::Instant::now();
    let build = cook(&engine, &g, path, 8129, 0);
    eprintln!("8129² path: {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
    let preview = cook(&engine, &g, path, 505, 0);
    let (mut sum, mut worst) = (0.0f64, 0.0f32);
    for y in 0..preview.h {
        for x in 0..preview.w {
            let p = preview.extent.world_at(x, y, preview.w, preview.h);
            let d = (preview.get(x, y) - build.sample_world(p[0], p[1])).abs() / 1200.0;
            sum += d as f64;
            worst = worst.max(d);
        }
    }
    let mean = sum / (preview.w * preview.h) as f64;
    eprintln!("505 vs 8129: mean {mean:.5}, worst {worst:.4}");
    assert!(mean < 0.002 && worst < 0.1, "mean {mean}, worst {worst}");
}

#[test]
fn a_saved_project_with_a_path_loads_and_renders() {
    let (g, path, _) = graph();
    let dir = tempfile::tempdir().unwrap();
    let mut p = tir_project::Project::new("S Range");
    p.meta.extent = Extent::square(SIZE);
    p.graph = g;
    p.save(dir.path()).unwrap();
    let back = tir_project::Project::load(dir.path()).unwrap();
    assert_eq!(
        back.graph.nodes[&path].params[PATHS_PARAM],
        p.graph.nodes[&path].params[PATHS_PARAM]
    );
    let engine = tir_cli::make_engine(false);
    assert_eq!(
        cook(&engine, &back.graph, path, 129, 0).data,
        cook(&engine, &p.graph, path, 129, 0).data
    );
    if tir_hal::GpuBackend::new().is_err() {
        eprintln!("no wgpu adapter: skipping the render");
        return;
    }
    let opts = tir_cli::snapshot::SnapshotOptions {
        res: 513,
        width: 1200,
        height: 750,
        yaw: Some(35.0),
        pitch: Some(38.0),
        ..Default::default()
    };
    let png =
        tir_cli::snapshot::render_png(&engine, &back.graph, &back.meta, Some(dir.path()), &opts)
            .unwrap();
    assert!(png.len() > 10_000);
    // Kept for eyeballing, beside the painted range.
    let shots =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screenshots");
    std::fs::create_dir_all(&shots).unwrap();
    std::fs::write(shots.join("path-s-ridge.png"), png).unwrap();
    // And the project, for `tir snapshot target/screenshots/path-s-ridge.tir`.
    p.save(&shots.join("path-s-ridge.tir")).unwrap();
}

/// The Guided Range Scene and its drawn paths.
fn guided_range() -> (tir_project::Project, Vec<Path>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let p = tir_learn::build_scene("guided-range", &dir.path().join("g.tir")).unwrap();
    let lines = p
        .graph
        .nodes
        .values()
        .find(|n| n.type_id == "path")
        .unwrap();
    let paths = lines.params[PATHS_PARAM].paths().unwrap().0.to_vec();
    (p, paths, dir)
}

fn cook_at(engine: &Engine, g: &Graph, n: NodeId, res: u32, extent: Extent) -> Arc<Field> {
    let t = CookTarget::square(res, extent);
    let (v, _) = engine.cook(g, n, &t, &CancelToken::new(), None).unwrap();
    v[0].field().unwrap().clone()
}

fn node_of(g: &Graph, ty: &str) -> NodeId {
    *g.nodes.iter().find(|(_, n)| n.type_id == ty).unwrap().0
}

/// The finished Guided Range: along each drawn range the highest ground across it lies on the
/// drawn line, and inside the ranges the land varies less along the lines than across them,
/// much more so than with the ridged noise left round (Stretch 1).
#[test]
fn the_guided_range_crest_follows_its_paths_and_its_ridges_run_along_them() {
    let (p, paths, _dir) = guided_range();
    let engine = tir_cli::make_engine(true);
    let e = p.meta.extent;
    let res = 505;
    let h = cook_at(&engine, &p.graph, p.graph.result_node().unwrap(), res, e);
    let mpp = e.size_m[0] / res as f32;
    for path in &paths {
        let curve = path.curve();
        let len = curve.last().unwrap().s_m;
        let mut offsets = vec![];
        let mut s = 600.0;
        while s < len - 600.0 {
            let c = curve.iter().find(|c| c.s_m >= s).unwrap();
            let n = [-c.tangent[1], c.tangent[0]];
            let (mut best, mut at) = (f32::NEG_INFINITY, c.pos);
            let mut k = -1500.0;
            while k <= 1500.0 {
                let q = [c.pos[0] + n[0] * k, c.pos[1] + n[1] * k];
                let v = h.sample_world(q[0], q[1]);
                if v > best {
                    best = v;
                    at = q;
                }
                k += mpp * 0.5;
            }
            offsets.push(to_curve(&curve, at));
            s += 100.0;
        }
        let mean = offsets.iter().sum::<f32>() / offsets.len() as f32;
        let within = offsets.iter().filter(|d| **d < 600.0).count() as f32 / offsets.len() as f32;
        eprintln!(
            "{}: crest {mean:.0} m from the line on average, {:.0}% within 600 m",
            path.name,
            within * 100.0
        );
        assert!(mean < 250.0, "{}: the crest strays {mean} m", path.name);
        assert!(within > 0.95, "{}: {within}", path.name);
    }
    // Inside the ranges (within 900 m of a line) the steered ridges change less along the
    // line than across it.
    let ridges = node_of(&p.graph, "ridged_noise");
    let steered = cook_at(&engine, &p.graph, ridges, res, e);
    let mut round_graph = p.graph.clone();
    round_graph
        .node_mut(ridges)
        .unwrap()
        .params
        .insert("stretch".into(), ParamValue::Float(1.0));
    let round = cook_at(&engine, &round_graph, ridges, res, e);
    let ratio = |f: &Field| {
        let (mut along, mut across) = (0.0f64, 0.0f64);
        for path in &paths {
            for c in path.curve().iter().step_by(2) {
                let t = c.tangent;
                let n = [-t[1], t[0]];
                for k in [-900.0, -450.0, 0.0, 450.0, 900.0] {
                    let q = [c.pos[0] + n[0] * k, c.pos[1] + n[1] * k];
                    let v = f.sample_world(q[0], q[1]);
                    let step = |d: [f32; 2]| {
                        let a = f.sample_world(q[0] + d[0] * 300.0, q[1] + d[1] * 300.0);
                        let b = f.sample_world(q[0] - d[0] * 300.0, q[1] - d[1] * 300.0);
                        ((a - v).abs() + (b - v).abs()) as f64
                    };
                    along += step(t);
                    across += step(n);
                }
            }
        }
        along / across
    };
    let (s, r) = (ratio(&steered), ratio(&round));
    eprintln!("change along / across the lines: steered {s:.2}, round {r:.2}");
    assert!(r > 0.8 && r < 1.25, "round {r}");
    assert!(s < 0.6 * r, "steered {s} vs round {r}");
}

/// Noise steered by a Path's Direction is a function of world space like everything else: a
/// 505² preview and a 2017² build agree where they overlap, on the GPU and on the CPU, and
/// the two agree with each other.
#[test]
fn steered_noise_matches_between_preview_and_build_and_between_cpu_and_gpu() {
    let (p, _, _dir) = guided_range();
    let e = p.meta.extent;
    let ridges = node_of(&p.graph, "ridged_noise");
    let cpu = tir_cli::make_engine(true);
    let gpu = tir_cli::make_engine(false);
    let compare = |lo: &Field, hi: &Field| {
        let (mut sum, mut worst) = (0.0f64, 0.0f32);
        for y in 0..lo.h {
            for x in 0..lo.w {
                let q = lo.extent.world_at(x, y, lo.w, lo.h);
                let d = (lo.get(x, y) - hi.sample_world(q[0], q[1])).abs() / 1400.0;
                sum += d as f64;
                worst = worst.max(d);
            }
        }
        (sum / (lo.w * lo.h) as f64, worst)
    };
    for (name, engine) in [("cpu", &cpu), ("gpu", &gpu)] {
        let preview = cook_at(engine, &p.graph, ridges, 505, e);
        let build = cook_at(engine, &p.graph, ridges, 2017, e);
        let (mean, worst) = compare(&preview, &build);
        eprintln!("{name}: 505 vs 2017 mean {mean:.5}, worst {worst:.4}");
        assert!(
            mean < 0.002 && worst < 0.03,
            "{name}: mean {mean}, worst {worst}"
        );
    }
    let a = cook_at(&cpu, &p.graph, ridges, 505, e);
    let b = cook_at(&gpu, &p.graph, ridges, 505, e);
    let worst = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0f32, f32::max);
    assert!(worst < 0.5, "CPU and GPU differ by {worst} m");
}

/// What Wander costs: the Guided Range's Path (two ranges 2–3 km wide) at 8129² with Wander 0,
/// 20, 150 and 500 m. A wandered line is sampled no finer than the drawn one, so it should
/// cost about the same. Run with
/// `cargo test --release -p tir-cli --test path wander_cost -- --ignored --nocapture`.
#[test]
#[ignore]
fn wander_cost_on_the_guided_range_at_8129() {
    let (p, paths, _dir) = guided_range();
    let n = node_of(&p.graph, "path");
    for w in [0.0f32, 20.0, 150.0, 500.0] {
        let mut params = p.graph.nodes[&n].params.clone();
        params.insert("wander_m".into(), ParamValue::Float(w));
        let st = tir_nodes::path::Style::from_params(&params);
        let samples: usize = paths.iter().map(|q| st.curve(q).len()).sum();
        let t = std::time::Instant::now();
        let _ = tir_nodes::path::rasterise(&paths, &st, 8129, 8129, p.meta.extent);
        eprintln!(
            "Wander {w:>3} m: {samples} samples, {:.1} s at 8129²",
            t.elapsed().as_secs_f64()
        );
    }
}
