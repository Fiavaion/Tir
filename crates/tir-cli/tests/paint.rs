//! Paint Mask through the engine and the renderer: a painted S drives a Layer With Mask
//! (ridged mountains along the S over low hills). The mask is the same at a 505² preview and
//! a 2017² build, byte-identical across cooks, and saved projects render it.

use std::sync::Arc;
use tir_core::{
    CancelToken, CookTarget, Engine, Extent, Falloff, Field, Graph, NodeId, ParamValue, PinRef,
    Stroke, StrokeList, StrokeMode,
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

/// An S across the map, a dab, an erased gap and a smoothed bend.
fn strokes() -> Vec<Stroke> {
    let s: Vec<[f32; 2]> = (0..48)
        .map(|i| {
            let t = i as f32 / 47.0;
            [
                1200.0 + 5800.0 * t,
                4096.0 + 2200.0 * (t * std::f32::consts::TAU).sin(),
            ]
        })
        .collect();
    let brush = |mode, radius_m, points: Vec<[f32; 2]>| Stroke {
        mode,
        radius_m,
        strength: 1.0,
        hardness: 0.35,
        falloff: Falloff::Smooth,
        points,
        breaks: vec![],
    };
    vec![
        brush(StrokeMode::Paint, 700.0, s),
        brush(StrokeMode::Paint, 900.0, vec![[6600.0, 1500.0]]),
        brush(
            StrokeMode::Erase,
            400.0,
            vec![[4096.0, 3700.0], [4096.0, 4500.0]],
        ),
        brush(
            StrokeMode::Smooth,
            900.0,
            vec![[2300.0, 6000.0], [2900.0, 6300.0]],
        ),
    ]
}

/// Hills (a), mountains (b), the painted mask, and Layer With Mask choosing between them.
fn graph() -> (Graph, NodeId, NodeId) {
    let mut g = Graph::new();
    let hills = add(
        &mut g,
        "fractal_noise",
        &[
            ("height", ParamValue::Float(180.0)),
            ("scale", ParamValue::Float(2500.0)),
        ],
        0.0,
    );
    let peaks = add(
        &mut g,
        "ridged_noise",
        &[
            ("height", ParamValue::Float(1400.0)),
            ("scale", ParamValue::Float(1800.0)),
        ],
        0.0,
    );
    let paint = add(
        &mut g,
        "paint_mask",
        &[("strokes", ParamValue::Strokes(StrokeList::new(strokes())))],
        0.0,
    );
    let layer = add(&mut g, "layer_with_mask", &[], 200.0);
    g.connect(pin(hills, 0), pin(layer, 0)).unwrap();
    g.connect(pin(peaks, 0), pin(layer, 1)).unwrap();
    g.connect(pin(paint, 0), pin(layer, 2)).unwrap();
    g.output = Some(layer);
    (g, paint, layer)
}

fn cook(engine: &Engine, g: &Graph, n: NodeId, res: u32) -> Arc<Field> {
    let t = CookTarget::square(res, Extent::square(SIZE));
    let (v, _) = engine.cook(g, n, &t, &CancelToken::new(), None).unwrap();
    v[0].field().unwrap().clone()
}

#[test]
fn a_painted_s_lays_mountains_over_the_hills_only_where_it_is_painted() {
    let (g, paint, layer) = graph();
    let engine = tir_cli::make_engine(false);
    let res = 257;
    let mask = cook(&engine, &g, paint, res);
    let out = cook(&engine, &g, layer, res);
    let hills = cook(&engine, &g, NodeId(1), res);
    let peaks = cook(&engine, &g, NodeId(2), res);
    let (mut white, mut black) = (0, 0);
    for i in 0..mask.data.len() {
        let m = mask.data[i];
        if m == 1.0 {
            white += 1;
            assert!((out.data[i] - peaks.data[i]).abs() < 1e-3);
        } else if m == 0.0 {
            black += 1;
            assert!((out.data[i] - hills.data[i]).abs() < 1e-3);
        }
    }
    assert!(
        white > 2000 && black > 20_000,
        "{white} white, {black} black"
    );
    // The erased gap in the S is not painted.
    let at = |f: &Field, x: f32, y: f32| f.sample_world(x, y);
    assert!(at(&mask, 4096.0, 4096.0) < 0.05, "the gap");
    assert!(
        at(&mask, 1200.0 + 5800.0 * 0.25, 4096.0 + 2200.0) > 0.99,
        "the S"
    );
}

#[test]
fn the_painted_mask_matches_between_preview_and_build_and_between_runs() {
    let (g, paint, _) = graph();
    let engine = tir_cli::make_engine(false);
    let preview = cook(&engine, &g, paint, 505);
    let build = cook(&engine, &g, paint, 2017);
    let (mut sum, mut worst) = (0.0f64, 0.0f32);
    for y in 0..preview.h {
        for x in 0..preview.w {
            let p = preview.extent.world_at(x, y, preview.w, preview.h);
            let d = (preview.get(x, y) - build.sample_world(p[0], p[1])).abs();
            sum += d as f64;
            worst = worst.max(d);
        }
    }
    let mean = sum / (preview.w * preview.h) as f64;
    assert!(mean < 0.002 && worst < 0.1, "mean {mean}, worst {worst}");
    // A fresh engine (no cache) gives the same bytes.
    let again = cook(&tir_cli::make_engine(true), &g, paint, 505);
    let bits = |f: &Field| f.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&preview), bits(&again));
}

/// The plan's acceptance size, 8129², against the 505² preview. About half a second in a
/// release build; run with `cargo test --release -p tir-cli --test paint -- --ignored`.
#[test]
#[ignore]
fn a_505_preview_matches_an_8129_build() {
    let (g, paint, _) = graph();
    let engine = tir_cli::make_engine(true);
    let t0 = std::time::Instant::now();
    let build = cook(&engine, &g, paint, 8129);
    eprintln!(
        "8129² paint mask: {:.0} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    let preview = cook(&engine, &g, paint, 505);
    let (mut sum, mut worst) = (0.0f64, 0.0f32);
    for y in 0..preview.h {
        for x in 0..preview.w {
            let p = preview.extent.world_at(x, y, preview.w, preview.h);
            let d = (preview.get(x, y) - build.sample_world(p[0], p[1])).abs();
            sum += d as f64;
            worst = worst.max(d);
        }
    }
    let mean = sum / (preview.w * preview.h) as f64;
    eprintln!("505 vs 8129: mean {mean:.5}, worst {worst:.4}");
    assert!(mean < 0.002 && worst < 0.1, "mean {mean}, worst {worst}");
}

#[test]
fn a_saved_project_with_a_painted_mask_loads_and_renders() {
    let (g, paint, _) = graph();
    let dir = tempfile::tempdir().unwrap();
    let mut p = tir_project::Project::new("Painted Range");
    p.meta.extent = Extent::square(SIZE);
    p.graph = g;
    p.save(dir.path()).unwrap();
    let back = tir_project::Project::load(dir.path()).unwrap();
    // Text loads back as an enum (untagged values); the schema reads both, and the strokes
    // come back exactly.
    assert_eq!(
        back.graph.nodes[&paint].params["strokes"],
        p.graph.nodes[&paint].params["strokes"]
    );
    let engine = tir_cli::make_engine(false);
    assert_eq!(
        cook(&engine, &back.graph, paint, 129).data,
        cook(&engine, &p.graph, paint, 129).data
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
    // Kept for eyeballing, beside the viewport's own smoke picture.
    let shots =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screenshots");
    std::fs::create_dir_all(&shots).unwrap();
    std::fs::write(shots.join("paint-mask-s-range.png"), png).unwrap();
    // And the project, for `tir snapshot target/screenshots/paint-mask-s-range.tir`.
    p.save(&shots.join("paint-mask-s-range.tir")).unwrap();
}
