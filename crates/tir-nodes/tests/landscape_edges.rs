//! The edge of Landscape Erosion, Uplift's guide and Surface Erosion's rill pitch, through the
//! nodes' public interface (so the same checks run against older builds of the nodes).

use tir_core::{CancelToken, CookCtx, DataKind, Extent, Field, NodeImpl, ParamValue, Value};
use tir_nodes::simulate::flow::fill_sinks;
use tir_nodes::simulate::landscape::{LandscapeErosion, SurfaceErosion, Uplift};

fn cook(
    imp: &dyn NodeImpl,
    n: u32,
    extent: Extent,
    inputs: &[Option<Value>],
    set: &[(&str, ParamValue)],
) -> Vec<Value> {
    let mut p = imp.schema().default_params();
    for (k, v) in set {
        p.insert((*k).into(), v.clone());
    }
    let cancel = CancelToken::new();
    let ctx = CookCtx {
        w: n,
        h: n,
        extent,
        cancel: &cancel,
        backend: None,
        project_dir: None,
    };
    imp.cook(&ctx, inputs, &p).unwrap()
}

/// A low rough plain (20 ± 8 m) over `size` metres.
fn plain(n: u32, size: f32) -> Field {
    let e = Extent::square(size);
    let f = tir_nodes::noise::Fractal {
        octaves: 5,
        lacunarity: 2.0,
        gain: 0.5,
        seed: 4,
    };
    Field::from_fn(n, n, e, |x, y| {
        let p = e.world_at(x, y, n, n);
        20.0 + 8.0 * f.fbm(p[0] / 400.0, p[1] / 400.0)
    })
}

/// Mean height of ring `k` cells in from the edge (the corners' 10 cells left out).
fn ring(f: &Field, k: usize) -> f32 {
    let (w, h) = (f.w as usize, f.h as usize);
    let mut s = 0.0f64;
    for t in 10..w - 10 {
        s += (f.data[k * w + t] + f.data[(h - 1 - k) * w + t]) as f64;
        s += (f.data[t * w + k] + f.data[t * w + w - 1 - k]) as f64;
    }
    (s / (4 * (w - 20)) as f64) as f32
}

#[test]
fn an_evenly_rising_map_has_no_step_at_its_edge() {
    // 6 km at 40 m, one output cell per landscape cell, rising 900 m a million years for the
    // default half a million years: 450 m of uplift. A fixed edge held the border at the
    // plain's 20 m and the land climbed 240 m over the outer 600 m: a frame round the map.
    let (n, size) = (150u32, 6000.0f32);
    let ground = plain(n, size);
    let uplift = Field {
        data: vec![900.0; (n * n) as usize],
        ..ground.clone()
    };
    let inputs = [
        Some(Value::Height(ground.into())),
        Some(Value::Height(uplift.into())),
        None,
    ];
    let out = cook(&LandscapeErosion, n, Extent::square(size), &inputs, &[]);
    let h = out[0].field().unwrap();
    let rings: Vec<f32> = (0..16).map(|k| ring(h, k)).collect();
    eprintln!("ring means (m): {rings:.0?}");
    // Each of the outermost 3 cells is within 10 m of the next one in, on average along the
    // edge: 2 % of the uplift, and no more than the land's own ring-to-ring change inland
    // (5–7 m). A fixed edge climbs 25 m a ring. The outer band stands within 80 m of the land
    // 480 m in: the gentle fall of the land towards the outlets is left, the 190 m frame of a
    // fixed edge is not. (With outlets only where large catchments leave, 55 m; with an outlet
    // every 600 m of edge, so the streams that reach it leave there instead of running along
    // the border, the land falls a little more towards them: 71 m.)
    for k in 0..3 {
        let d = rings[k] - rings[k + 1];
        assert!(d.abs() <= 10.0, "ring {k} is {d:.0} m from ring {}", k + 1);
    }
    let band = (rings[0] + rings[1] + rings[2]) / 3.0;
    assert!(
        (band - rings[12]).abs() <= 80.0,
        "edge band {band:.0} m, 480 m in {:.0} m",
        rings[12]
    );
    // Water still leaves the map: nothing is held within 480 m of the edge, and hollows deeper
    // than half a metre cover under 0.1 % of it. (Before the node filled the hollows it left,
    // a few inland hollows lagged behind their sills under this fast, even uplift whatever the
    // edge did: 1.4 % with a fixed edge.)
    let filled = fill_sinks(h, 0.0);
    let (mut wet, mut near) = (0usize, 0usize);
    for (i, (a, b)) in filled.data.iter().zip(&h.data).enumerate() {
        if a - b > 0.5 {
            wet += 1;
            let (x, y, last) = (i % n as usize, i / n as usize, n as usize - 1);
            if x.min(y).min(last - x).min(last - y) < 12 {
                near += 1;
            }
        }
    }
    let share = wet as f32 / h.data.len() as f32;
    eprintln!("cells in hollows {share:.4}, {near} near the edge");
    assert_eq!(near, 0, "{near} cells hold water near the edge");
    assert!(
        share <= 0.001,
        "{:.2}% of the map in hollows",
        100.0 * share
    );
}

/// Share of `f` in closed hollows deeper than half a metre, and the deepest hollow (m).
fn hollows(f: &Field) -> (f32, f32) {
    let filled = fill_sinks(f, 0.0);
    let (mut wet, mut deepest) = (0usize, 0.0f32);
    for (a, b) in filled.data.iter().zip(&f.data) {
        if a - b > 0.5 {
            wet += 1;
        }
        deepest = deepest.max(a - b);
    }
    (wet as f32 / f.data.len() as f32, deepest)
}

/// Cooks node `t` of the library with its default settings but `set`.
fn cook_type(
    t: &str,
    n: u32,
    e: Extent,
    inputs: &[Option<Value>],
    set: &[(&str, ParamValue)],
) -> Vec<Value> {
    let reg = tir_nodes::registry();
    let imp = reg.get(t).unwrap();
    let mut ins = inputs.to_vec();
    ins.resize(imp.schema().inputs.len(), None);
    cook(imp.as_ref(), n, e, &ins, set)
}

#[test]
fn deep_ridged_hollows_are_not_carried_through_landscape_erosion() {
    // The chain that left a 484 ha, 222 m deep hollow in Mountain Lakes: ridged noise warped
    // and remapped (a third of it in closed hollows up to 640 m deep), rising with its own
    // height, eroded for a million years at full strength. The valley floors barely rise, and
    // the solve led water through each hollow without ever filling it: 8–12 % of the map
    // stayed in hollows up to 100 m deep whatever the edge. Lakes are the graph's choice
    // (Rivers' lakes, Fill Sinks), not this node's.
    let (n, size) = (256u32, 8000.0f32);
    let e = Extent::square(size);
    let f = ParamValue::Float;
    let ridged = cook_type(
        "ridged_noise",
        n,
        e,
        &[],
        &[
            ("scale", f(3000.0)),
            ("height", f(1600.0)),
            ("octaves", ParamValue::Int(6)),
            ("seed", ParamValue::Int(5)),
        ],
    );
    let warped = cook_type(
        "warp",
        n,
        e,
        &[Some(ridged[0].clone())],
        &[("strength", f(500.0)), ("scale", f(2800.0))],
    );
    let ground = cook_type(
        "remap",
        n,
        e,
        &[Some(warped[0].clone())],
        &[("low", f(200.0)), ("high", f(1600.0)), ("curve", f(1.5))],
    );
    let (wet0, deep0) = hollows(ground[0].field().unwrap());
    assert!(
        wet0 > 0.2 && deep0 > 300.0,
        "{wet0} of the input, {deep0} m"
    );
    let up = cook_type(
        "uplift",
        n,
        e,
        &[Some(ground[0].clone())],
        &[("rate", f(800.0)), ("hardness", f(0.5))],
    );
    let inputs = [
        Some(ground[0].clone()),
        Some(up[0].clone()),
        Some(up[1].clone()),
    ];
    for edge in ["outlets", "fixed"] {
        let set = [
            ("age", f(1.0e6)),
            ("strength", f(1.0)),
            ("edge", ParamValue::Enum(edge.into())),
        ];
        let out = cook(&LandscapeErosion, n, e, &inputs, &set);
        let (wet, deepest) = hollows(out[0].field().unwrap());
        eprintln!(
            "{edge}: {:.3}% of the map in hollows, deepest {deepest:.2} m",
            100.0 * wet
        );
        assert!(wet <= 0.001, "{edge}: {:.2}% in hollows", 100.0 * wet);
        assert!(deepest <= 2.0, "{edge}: a hollow {deepest:.1} m deep");
        if edge == "outlets" {
            let again = cook(&LandscapeErosion, n, e, &inputs, &set);
            for (a, b) in out.iter().zip(&again) {
                let (a, b) = (a.field().unwrap(), b.field().unwrap());
                assert!(
                    a.data
                        .iter()
                        .zip(&b.data)
                        .all(|(p, q)| p.to_bits() == q.to_bits())
                );
            }
        }
    }
}

#[test]
fn uplift_takes_a_mask_block_as_an_absolute_rate() {
    let n = 64u32;
    let e = Extent::square(2560.0);
    assert!(Uplift.schema().inputs[0].accepts(DataKind::Mask));
    // A block at half strength: off "Stretch guide", it rises at half the rate, flat-topped.
    let inside = |x: u32, y: u32| (16..48).contains(&x) && (16..48).contains(&y);
    let block = Field::from_fn(n, n, e, |x, y| if inside(x, y) { 0.5 } else { 0.0 });
    let out = cook(
        &Uplift,
        n,
        e,
        &[Some(Value::Mask(block.into())), None, None],
        &[
            ("rate", ParamValue::Float(900.0)),
            ("normalise", ParamValue::Bool(false)),
        ],
    );
    let u = out[0].field().unwrap();
    for y in 0..n {
        for x in 0..n {
            let want = if inside(x, y) { 450.0 } else { 0.0 };
            assert_eq!(u.get(x, y), want, "{x},{y}");
        }
    }
}

/// How strongly the rills across a slope falling along y keep one pitch: the power spectrum of
/// each row (Hann window, mean removed), summed over the rows, at wavelengths of `lo`..`hi`
/// cells, as the share of that band's power in its strongest 2 % of wavelengths over the share
/// a flat spectrum gives (1 = no preferred pitch).
fn rill_pitch(f: &[f32], w: usize, h: usize, lo: f32, hi: f32) -> f64 {
    let mut power = vec![0.0f64; w / 2 + 1];
    for y in h / 8..h - h / 8 {
        let row = &f[y * w..(y + 1) * w];
        let mean = row.iter().map(|&v| v as f64).sum::<f64>() / w as f64;
        for (k, p) in power.iter_mut().enumerate() {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (x, &v) in row.iter().enumerate() {
                let win = 0.5 - 0.5 * (std::f64::consts::TAU * x as f64 / w as f64).cos();
                let a = std::f64::consts::TAU * (k * x) as f64 / w as f64;
                re += win * (v as f64 - mean) * a.cos();
                im += win * (v as f64 - mean) * a.sin();
            }
            *p += re * re + im * im;
        }
    }
    let mut band: Vec<f64> = (1..power.len())
        .filter(|&k| {
            let l = w as f32 / k as f32;
            l >= lo && l <= hi
        })
        .map(|k| power[k])
        .collect();
    band.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let top = ((band.len() as f64 * 0.02).ceil() as usize).max(1);
    let share = band[..top].iter().sum::<f64>() / band.iter().sum::<f64>();
    share / (top as f64 / band.len() as f64)
}

/// A smooth 19° slope falling along y with half a metre of fine roughness, 1 km at 4 m.
fn slope() -> (u32, Extent, Field) {
    let (n, size) = (256u32, 1024.0f32);
    let e = Extent::square(size);
    let f = tir_nodes::noise::Fractal {
        octaves: 4,
        lacunarity: 2.0,
        gain: 0.5,
        seed: 7,
    };
    let src = Field::from_fn(n, n, e, |x, y| {
        let p = e.world_at(x, y, n, n);
        0.35 * p[1] + 0.5 * f.fbm(p[0] / 12.0, p[1] / 12.0)
    });
    (n, e, src)
}

#[test]
fn surface_erosion_rills_do_not_keep_one_pitch() {
    // With one erodibility everywhere the rills settle at the single wavelength where
    // incision balances diffusion: 24.0 times a flat spectrum's share. Rock whose erodibility
    // wanders ±20 % spreads the pitch: 16.1.
    let (n, e, src) = slope();
    let out = cook(
        &SurfaceErosion,
        n,
        e,
        &[Some(Value::Height(src.into())), None],
        &[("spacing", ParamValue::Float(30.0))],
    );
    let cell = e.size_m[0] / n as f32;
    let pitch = rill_pitch(
        &out[0].field().unwrap().data,
        n as usize,
        n as usize,
        8.0 / cell,
        200.0 / cell,
    );
    eprintln!("rill pitch {pitch:.2}");
    assert!(pitch < 20.0, "rill pitch {pitch:.2}");
}

#[test]
fn surface_erosion_cooks_byte_for_byte_again() {
    let (n, e, src) = slope();
    let inputs = [Some(Value::Height(src.into())), None];
    let a = cook(&SurfaceErosion, n, e, &inputs, &[]);
    let b = cook(&SurfaceErosion, n, e, &inputs, &[]);
    for (x, y) in a.iter().zip(&b) {
        let (x, y) = (x.field().unwrap(), y.field().unwrap());
        assert!(
            x.data
                .iter()
                .zip(&y.data)
                .all(|(p, q)| p.to_bits() == q.to_bits())
        );
    }
}
