//! What each simple node does to a small field, one behaviour apiece. The registry-wide test in
//! `src/lib.rs` checks that every node cooks, is deterministic and is documented; these check
//! that the result is the right one.

use std::sync::Arc;
use tir_core::{CancelToken, CookCtx, Extent, Field, ParamValue, Value};

const N: u32 = 33;

fn extent() -> Extent {
    Extent::square(3300.0)
}

fn hf(f: impl Fn(u32, u32) -> f32 + Sync) -> Value {
    Value::Height(Arc::new(Field::from_fn(N, N, extent(), f)))
}

fn mf(f: impl Fn(u32, u32) -> f32 + Sync) -> Value {
    Value::Mask(Arc::new(Field::from_fn(N, N, extent(), f)))
}

fn f(v: f32) -> ParamValue {
    ParamValue::Float(v)
}

/// Cook `ty` on `inputs` with `set` over the defaults; returns every output.
fn run(ty: &str, inputs: &[Option<Value>], set: &[(&str, ParamValue)]) -> Vec<Value> {
    try_run(ty, inputs, set).unwrap()
}

fn try_run(
    ty: &str,
    inputs: &[Option<Value>],
    set: &[(&str, ParamValue)],
) -> Result<Vec<Value>, tir_core::CookError> {
    let reg = tir_nodes::registry();
    let schema = reg.schema(ty).unwrap();
    let mut p = schema.default_params();
    for (k, v) in set {
        p.insert((*k).into(), v.clone());
    }
    let p = schema.normalise_params(&p);
    let cancel = CancelToken::new();
    let ctx = CookCtx {
        w: N,
        h: N,
        extent: extent(),
        cancel: &cancel,
        backend: None,
        project_dir: None,
    };
    reg.get(ty).unwrap().cook(&ctx, inputs, &p)
}

fn out(ty: &str, inputs: &[Option<Value>], set: &[(&str, ParamValue)]) -> Arc<Field> {
    run(ty, inputs, set)[0].field().unwrap().clone()
}

fn argmax(f: &Field) -> (u32, u32) {
    let i = (0..f.data.len())
        .max_by(|&a, &b| f.data[a].total_cmp(&f.data[b]))
        .unwrap();
    (i as u32 % f.w, i as u32 / f.w)
}

#[test]
fn plane_is_flat_at_its_height() {
    let p = out("plane", &[], &[("height", f(123.0))]);
    assert!(p.data.iter().all(|&v| v == 123.0));
}

#[test]
fn ridge_line_peaks_on_its_line_and_offset_moves_it() {
    let r = out(
        "ridge_line",
        &[],
        &[("angle", f(90.0)), ("width", f(500.0))],
    );
    // Angle 90: the crest line runs along y, through the centre column.
    assert_eq!(argmax(&r).0, N / 2);
    assert_eq!(r.get(3, 0), 0.0);
    assert_eq!(r.get(N / 2, 0), r.get(N / 2, N - 1));
    let moved = out(
        "ridge_line",
        &[],
        &[("angle", f(90.0)), ("width", f(500.0)), ("offset", f(20.0))],
    );
    assert!(argmax(&moved).0 + 3 < N / 2);
}

#[test]
fn dome_sits_where_it_is_placed() {
    let centre = out("dome", &[], &[("radius", f(600.0))]);
    assert_eq!(argmax(&centre), (N / 2, N / 2));
    let moved = out(
        "dome",
        &[],
        &[("radius", f(600.0)), ("x", f(25.0)), ("y", f(75.0))],
    );
    let (x, y) = argmax(&moved);
    assert!(
        (x as i32 - 8).abs() <= 1 && (y as i32 - 24).abs() <= 1,
        "{x},{y}"
    );
}

#[test]
fn slope_ramp_rises_the_way_it_points() {
    let r = out("slope_ramp", &[], &[("rise", f(500.0)), ("angle", f(0.0))]);
    assert!(r.get(0, 5) < 20.0 && r.get(N - 1, 5) > 480.0);
    assert!(r.get(10, 0) == r.get(10, N - 1));
}

#[test]
fn island_falloff_is_land_in_the_middle_and_sea_at_the_edge() {
    let m = out(
        "island_falloff",
        &[],
        &[("radius", f(800.0)), ("falloff", f(500.0))],
    );
    assert_eq!(m.get(N / 2, N / 2), 1.0);
    assert_eq!(m.get(0, 0), 0.0);
}

#[test]
fn remap_moves_the_lowest_and_highest_points() {
    let h = hf(|x, _| x as f32 * 10.0);
    let r = out(
        "remap",
        &[Some(h)],
        &[("low", f(100.0)), ("high", f(200.0)), ("curve", f(1.0))],
    );
    let (lo, hi) = r.min_max();
    assert!((lo - 100.0).abs() < 1e-3 && (hi - 200.0).abs() < 1e-3);
}

#[test]
fn clamp_cuts_off_below_and_above() {
    let h = hf(|x, _| x as f32 * 10.0);
    let c = out("clamp", &[Some(h)], &[("min", f(50.0)), ("max", f(200.0))]);
    assert_eq!(c.min_max(), (50.0, 200.0));
}

#[test]
fn sharpen_exaggerates_a_bump_and_amount_zero_changes_nothing() {
    let h = hf(|x, y| if (x, y) == (16, 16) { 100.0 } else { 0.0 });
    let same = out(
        "sharpen",
        &[Some(h.clone())],
        &[("radius", f(300.0)), ("amount", f(0.0))],
    );
    assert_eq!(same.get(16, 16), 100.0);
    let sharp = out(
        "sharpen",
        &[Some(h)],
        &[("radius", f(300.0)), ("amount", f(1.0))],
    );
    assert!(sharp.get(16, 16) > 100.0);
}

#[test]
fn crest_sharpen_narrows_a_rounded_ridge_and_keeps_its_top_and_floor() {
    // A rounded east-west ridge 300 m high: a parabolic top over straight 30° flanks.
    let ridge = |x: u32, _y: u32| {
        let d = (x as f32 - 16.0).abs() * 100.0;
        if d < 300.0 {
            300.0 - d * d / 1000.0
        } else {
            (300.0 - 90.0 - (d - 300.0) * 0.6).max(0.0)
        }
    };
    let h = hf(ridge);
    let same = out(
        "crest_sharpen",
        &[Some(h.clone())],
        &[("width", f(500.0)), ("amount", f(0.0))],
    );
    let src = h.field().unwrap().clone();
    assert_eq!(same.data, src.data, "amount 0 changes nothing");
    let sharp = out(
        "crest_sharpen",
        &[Some(h)],
        &[("width", f(500.0)), ("amount", f(1.0))],
    );
    assert!(
        (sharp.get(16, 16) - 300.0).abs() < 1e-3,
        "the crest keeps its height"
    );
    assert_eq!(
        sharp.get(1, 16),
        src.get(1, 16),
        "the valley floor is untouched"
    );
    for (a, b) in sharp.data.iter().zip(&src.data) {
        assert!(*a <= b + 1e-3, "nothing rises: {a} > {b}");
    }
    // The shoulders are cut back: two cells off the crest the ground drops well further. (The
    // edge itself is rounded over a couple of cells, so on this coarse 100 m grid the first
    // cell off the crest is cut less than the second.)
    let drop = |f: &tir_core::Field, x: u32| f.get(16, 16) - f.get(x, 16);
    assert!(
        drop(&sharp, 17) > 1.3 * drop(&src, 17),
        "{} vs {}",
        drop(&sharp, 17),
        drop(&src, 17)
    );
    assert!(
        drop(&sharp, 18) > drop(&src, 18) + 10.0,
        "{} vs {}",
        drop(&sharp, 18),
        drop(&src, 18)
    );
    // Where the rounded top meets the straight flank (300 m out) the cut fades away instead
    // of stopping dead, which left a groove beside every crest: no cell of the flank is cut
    // more than 15 m (0.15 of a 100 m cell) deeper or shallower than its neighbour.
    let cut = |x: u32| sharp.get(x, 16) - src.get(x, 16);
    for x in 18..32 {
        let step = (cut(x + 1) - cut(x)).abs();
        assert!(
            step <= 15.0 + 1e-3,
            "cut changes {step} m between {x} and {}",
            x + 1
        );
    }
}

#[test]
fn crest_sharpen_leaves_a_bend_in_a_long_flank_alone() {
    // A long west-facing flank whose slope eases from 1.0 to 0.5 through a rounded bend 200 m
    // wide: convex, but no crest (the land keeps rising beyond the bend). Cutting there laid
    // steps along every flank, parallel to the ridges.
    let flank = |x: u32, _y: u32| {
        let d = x as f32 * 100.0 - 1600.0;
        if d < -100.0 {
            d + 12.5
        } else if d > 100.0 {
            0.5 * d + 12.5
        } else {
            0.75 * d - d * d / 800.0
        }
    };
    let src = hf(flank);
    let sharp = out(
        "crest_sharpen",
        &[Some(src.clone())],
        &[("width", f(500.0)), ("amount", f(1.0))],
    );
    let src = src.field().unwrap().clone();
    let worst = sharp
        .data
        .iter()
        .zip(&src.data)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(worst < 2.0, "the flank was cut {worst} m");
}

#[test]
fn erode_by_min_shrinks_a_spike_and_max_widens_it() {
    let h = hf(|x, y| if (x, y) == (16, 16) { 100.0 } else { 0.0 });
    let r = [("radius", f(200.0))];
    let min = out(
        "erode_min",
        &[Some(h.clone())],
        &[r[0].clone(), ("mode", ParamValue::Enum("min".into()))],
    );
    assert_eq!(min.min_max().1, 0.0);
    let max = out(
        "erode_min",
        &[Some(h)],
        &[r[0].clone(), ("mode", ParamValue::Enum("max".into()))],
    );
    assert_eq!(max.get(17, 16), 100.0);
}

#[test]
fn transform_moves_the_terrain_by_the_metres_asked() {
    // 100 m a cell; moving 200 m east puts the value from two cells west under each cell.
    let h = hf(|x, _| x as f32 * 10.0);
    let t = out("transform", &[Some(h)], &[("offset_x", f(200.0))]);
    assert!((t.get(10, 5) - 80.0).abs() < 0.5, "{}", t.get(10, 5));
}

#[test]
fn normalize_puts_the_ends_at_exact_heights() {
    let h = hf(|x, y| 37.0 + (x + y) as f32);
    let n = out(
        "normalize",
        &[Some(h)],
        &[("low", f(0.0)), ("high", f(1000.0))],
    );
    let (lo, hi) = n.min_max();
    assert!(lo.abs() < 1e-3 && (hi - 1000.0).abs() < 1e-2);
}

#[test]
fn invert_turns_a_mask_inside_out() {
    let m = mf(|x, _| x as f32 / (N - 1) as f32);
    let i = out("invert", &[Some(m)], &[]);
    assert!((i.get(0, 0) - 1.0).abs() < 1e-6 && i.get(N - 1, 0).abs() < 1e-6);
}

#[test]
fn switch_picks_a_or_b_and_complains_when_b_is_missing() {
    let (a, b) = (hf(|_, _| 1.0), hf(|_, _| 2.0));
    let ins = [Some(a.clone()), Some(b)];
    assert_eq!(
        out("switch", &ins, &[("use_b", ParamValue::Bool(false))]).get(0, 0),
        1.0
    );
    assert_eq!(
        out("switch", &ins, &[("use_b", ParamValue::Bool(true))]).get(0, 0),
        2.0
    );
    let e = try_run(
        "switch",
        &[Some(a), None],
        &[("use_b", ParamValue::Bool(true))],
    );
    assert!(matches!(e, Err(tir_core::CookError::MissingInput(_))));
}

#[test]
fn choose_by_mask_takes_b_only_above_the_threshold() {
    let (a, b) = (hf(|_, _| 1.0), hf(|_, _| 2.0));
    let m = mf(|x, _| if x < 16 { 0.2 } else { 0.8 });
    let c = out(
        "choose_by_mask",
        &[Some(a), Some(b), Some(m)],
        &[("threshold", f(0.5))],
    );
    assert_eq!((c.get(3, 3), c.get(30, 3)), (1.0, 2.0));
}

#[test]
fn height_select_is_white_between_its_heights_only() {
    let h = hf(|x, _| x as f32 * 100.0);
    let m = out(
        "height_select",
        &[Some(h)],
        &[
            ("min", f(1000.0)),
            ("max", f(2000.0)),
            ("softness", f(10.0)),
        ],
    );
    // x = 15 is 1500 m: inside; x = 2 is 200 m and x = 30 is 3000 m: outside.
    assert_eq!((m.get(2, 0), m.get(15, 0), m.get(30, 0)), (0.0, 1.0, 0.0));
}

#[test]
fn curvature_finds_a_ridge_crest_and_a_valley_floor() {
    let ridge = hf(|x, _| 300.0 - (x as f32 - 16.0).abs() * 30.0);
    let r = out(
        "curvature",
        &[Some(ridge.clone())],
        &[
            ("mode", ParamValue::Enum("ridges".into())),
            ("radius", f(300.0)),
        ],
    );
    assert!(
        r.get(16, 10) > r.get(6, 10) + 0.1,
        "{} vs {}",
        r.get(16, 10),
        r.get(6, 10)
    );
    let v = out(
        "curvature",
        &[Some(ridge)],
        &[
            ("mode", ParamValue::Enum("valleys".into())),
            ("radius", f(300.0)),
        ],
    );
    assert_eq!(v.get(16, 10), 0.0);
}

#[test]
fn aspect_selects_slopes_facing_the_chosen_direction() {
    // Rises to the east, so the ground faces west (bearing 270).
    let h = hf(|x, _| x as f32 * 50.0);
    let west = out(
        "aspect",
        &[Some(h.clone())],
        &[("bearing", f(270.0)), ("softness", f(60.0))],
    );
    let east = out(
        "aspect",
        &[Some(h)],
        &[("bearing", f(90.0)), ("softness", f(60.0))],
    );
    assert!(west.get(16, 16) > 0.99 && east.get(16, 16) < 0.01);
}

#[test]
fn flow_wetness_lights_the_valley_floor_more_than_the_slopes() {
    let v = hf(|x, y| (x as f32 - 16.0).abs() * 40.0 + (N - y) as f32 * 5.0);
    let m = out("flow_wetness", &[Some(v)], &[("strength", f(0.1))]);
    assert!(
        m.get(16, 2) > m.get(3, 2),
        "{} vs {}",
        m.get(16, 2),
        m.get(3, 2)
    );
    assert!(m.data.iter().all(|v| (0.0..=1.0).contains(v)));
}

#[test]
fn occlusion_marks_a_hollow_and_not_the_flat() {
    let h = hf(|x, y| {
        let d = ((x as f32 - 16.0).powi(2) + (y as f32 - 16.0).powi(2)).sqrt();
        (d * 20.0).min(200.0)
    });
    let m = out("occlusion", &[Some(h)], &[("radius", f(400.0))]);
    assert!(m.get(16, 16) > 0.1 && m.get(1, 1) < 0.01);
}

#[test]
fn note_cooks_to_nothing() {
    assert!(run("note", &[], &[]).is_empty());
}
