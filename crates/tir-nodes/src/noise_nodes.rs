//! Noise nodes. Feature size is in metres; height is in metres; seeds are per node.
//!
//! Each takes an optional Direction (from a Path): wired, its features are stretched along it
//! by Stretch (see [`crate::direction`]); unwired, the node is exactly what it was before
//! Direction existed.

use crate::direction::{from_world_dir, opt_direction, stretched};
use crate::gpu::{NoiseMode, NoiseSpec};
use crate::noise::{Fractal, cells};
use crate::shapes::node;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema, Registry,
    Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(FractalNoise);
    r.register(RidgedNoise);
    r.register(Billow);
    r.register(Cells);
    r.register(Warp);
}

/// The optional Direction input every noise node takes, at pin `pin`.
fn direction_pin(s: NodeSchema) -> NodeSchema {
    s.input(PinSchema::optional("direction", DataKind::Direction))
}

/// How much a wired Direction stretches the features along it.
fn stretch_param(default: f32) -> ParamSchema {
    ParamSchema::float(
        "stretch",
        "Stretch",
        "How many times longer than wide the features grow along a wired Direction (from a Path). 1 keeps them round; with nothing wired it does nothing. At high Stretch, a line that bends more tightly than the features are long makes them look folded at the bend.",
        Unit::None,
        1.0,
        16.0,
        default,
    )
}

/// The typical value of each pattern (0..1), about which a stretched blend keeps its contrast
/// (`direction::stretched`). Measured over a wide area by `direction::tests::pattern_means`;
/// mirrored in `noise_gen_dir.wgsl`.
pub fn pattern_mean(mode: NoiseMode) -> f32 {
    match mode {
        NoiseMode::Fbm => 0.5,
        NoiseMode::Ridged => 0.68,
        NoiseMode::Billow => 0.18,
        NoiseMode::CellsCentres => 0.43,
        NoiseMode::CellsEdges => 0.27,
        NoiseMode::CellsInverted => 0.57,
    }
}

/// Cook a noise generator: on the GPU when there is one, else by `value` (the pattern, 0..1,
/// at noise coordinates), stretched along the Direction at pin 0 when one is wired.
fn generate(
    ctx: &CookCtx,
    inputs: &[Option<Value>],
    p: &Params,
    n: NoiseSpec,
    value: impl Fn(f32, f32) -> f32 + Sync,
) -> Result<Vec<Value>, CookError> {
    let (scale, hgt) = (n.scale, n.height);
    let Some(d) = opt_direction(inputs, 0) else {
        if let Some(g) = crate::gpu::noise_gen(ctx, &n) {
            return Ok(vec![height(g)]);
        }
        return Ok(vec![height(from_world(ctx, |x, y| {
            value(x / scale, y / scale) * hgt
        }))]);
    };
    let stretch = p_f32(p, "stretch").max(1.0);
    if let Some(g) = crate::gpu::noise_gen_dir(ctx, &n, stretch, d) {
        return Ok(vec![height(g)]);
    }
    let mean = pattern_mean(n.mode);
    Ok(vec![height(from_world_dir(ctx, d, |x, y, dv| {
        stretched(x / scale, y / scale, dv, stretch, mean, (0.0, 1.0), &value) * hgt
    }))])
}

/// The most detail layers a noise node adds; a graph edited by hand cannot ask for more.
const MAX_FRACTAL_OCTAVES: i32 = 12;
/// The most layers of finer swirls a Warp adds.
const MAX_WARP_OCTAVES: i32 = 8;

fn fractal_params(s: NodeSchema) -> NodeSchema {
    s.param(
        ParamSchema::float(
            "scale",
            "Feature size",
            "Size of the largest bumps.",
            Unit::Metres,
            1.0,
            100000.0,
            1500.0,
        )
        .key()
        .log(),
    )
    .param(
        ParamSchema::float(
            "height",
            "Height",
            "Vertical range of the noise.",
            Unit::Metres,
            0.0,
            9000.0,
            800.0,
        )
        .key(),
    )
    .param(ParamSchema::int(
        "octaves",
        "Detail",
        "How many layers of finer detail are added.",
        1,
        MAX_FRACTAL_OCTAVES,
        7,
    ))
    .param(
        ParamSchema::float(
            "roughness",
            "Roughness",
            "How strong the fine detail is compared with the large shapes.",
            Unit::Ratio,
            0.0,
            1.0,
            0.5,
        )
        .key(),
    )
    .param(ParamSchema::float(
        "lacunarity",
        "Lacunarity",
        "How much smaller each detail layer is than the last.",
        Unit::None,
        1.5,
        4.0,
        2.0,
    ))
    .param(ParamSchema::seed("seed"))
    .param(stretch_param(4.0))
}

fn fractal(p: &Params) -> Fractal {
    Fractal {
        octaves: p_i32(p, "octaves").clamp(1, MAX_FRACTAL_OCTAVES) as u32,
        lacunarity: p_f32(p, "lacunarity"),
        gain: p_f32(p, "roughness"),
        seed: p_seed(p, "seed"),
    }
}

/// The GPU settings of a fractal noise node in `mode`.
fn fractal_spec(f: &Fractal, p: &Params, mode: NoiseMode) -> NoiseSpec {
    NoiseSpec {
        mode,
        scale: p_f32(p, "scale").max(1e-3),
        height: p_f32(p, "height"),
        octaves: f.octaves,
        lacunarity: f.lacunarity,
        gain: f.gain,
        seed: f.seed,
        jitter: 1.0,
    }
}

node!(
    FractalNoise,
    fractal_params(direction_pin(
        NodeSchema::new(
            "fractal_noise",
            "Fractal Noise",
            "Noise",
            "Rolling random hills with finer detail layered on top."
        )
        .beginner()
        .synonyms(&["fbm", "perlin", "hills", "random", "bumps", "terrain"])
        .output(PinSchema::new("height", DataKind::Height))
    )),
    |ctx, inputs, p| {
        let f = fractal(p);
        let n = fractal_spec(&f, p, NoiseMode::Fbm);
        generate(ctx, inputs, p, n, |x, y| f.fbm(x, y) * 0.5 + 0.5)
    }
);

node!(
    RidgedNoise,
    fractal_params(direction_pin(
        NodeSchema::new(
            "ridged_noise",
            "Ridged Noise",
            "Noise",
            "Sharp mountain ridges and crests."
        )
        .beginner()
        .synonyms(&["ridge", "mountains", "alpine", "crest", "sharp"])
        .output(PinSchema::new("height", DataKind::Height))
    )),
    |ctx, inputs, p| {
        let f = fractal(p);
        let n = fractal_spec(&f, p, NoiseMode::Ridged);
        generate(ctx, inputs, p, n, |x, y| f.ridged(x, y))
    }
);

node!(
    Billow,
    fractal_params(direction_pin(
        NodeSchema::new(
            "billow",
            "Billow",
            "Noise",
            "Rounded, puffy forms like dunes or boulders."
        )
        .synonyms(&["puffy", "dunes", "clouds", "rounded", "boulders"])
        .output(PinSchema::new("height", DataKind::Height))
    )),
    |ctx, inputs, p| {
        let f = fractal(p);
        let n = fractal_spec(&f, p, NoiseMode::Billow);
        generate(ctx, inputs, p, n, |x, y| f.billow(x, y))
    }
);

node!(
    Cells,
    NodeSchema::new(
        "cells",
        "Cells",
        "Noise",
        "A pattern of cells, good for mesas, craters and cracked ground."
    )
    .beginner()
    .synonyms(&["worley", "voronoi", "cellular", "mesa", "cracks", "plates"])
    .input(PinSchema::optional("direction", DataKind::Direction))
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "scale",
            "Cell size",
            "Typical width of one cell.",
            Unit::Metres,
            1.0,
            100000.0,
            1200.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "height",
            "Height",
            "Vertical range of the pattern.",
            Unit::Metres,
            0.0,
            9000.0,
            600.0
        )
        .key()
    )
    .param(
        ParamSchema::enumeration(
            "mode",
            "Pattern",
            "Which distance to use: to the nearest centre, the edges between cells, or inverted.",
            &["centres", "edges", "inverted"],
            0
        )
        .key()
    )
    .param(ParamSchema::float(
        "jitter",
        "Irregularity",
        "0 = a regular grid, 1 = fully random cells.",
        Unit::Ratio,
        0.0,
        1.0,
        1.0
    ))
    .param(ParamSchema::seed("seed"))
    .param(stretch_param(3.0)),
    |ctx, inputs, p| {
        let (scale, hgt, jitter, seed) = (
            p_f32(p, "scale").max(1e-3),
            p_f32(p, "height"),
            p_f32(p, "jitter"),
            p_seed(p, "seed"),
        );
        let mode = match p_str(p, "mode") {
            "edges" => NoiseMode::CellsEdges,
            "inverted" => NoiseMode::CellsInverted,
            _ => NoiseMode::CellsCentres,
        };
        let n = NoiseSpec {
            mode,
            scale,
            height: hgt,
            octaves: 1,
            lacunarity: 2.0,
            gain: 0.5,
            seed,
            jitter,
        };
        generate(ctx, inputs, p, n, |x, y| {
            let (f1, f2) = cells(x, y, seed, jitter);
            match mode {
                NoiseMode::CellsEdges => (f2 - f1).clamp(0.0, 1.0),
                NoiseMode::CellsInverted => 1.0 - f1.clamp(0.0, 1.0),
                _ => f1.clamp(0.0, 1.0),
            }
        })
    }
);

// Domain warp after Quilez: f(p + h(p)). Displaces the input by a noise offset in metres.
// With a Direction wired it combs instead: the push is noise as long as the swirls along the
// direction and Stretch times narrower across it, kept only along it, so neighbouring strips
// are pushed different distances and the land is drawn out into streaks that follow it.
node!(
    Warp,
    NodeSchema::new(
        "warp",
        "Warp",
        "Noise",
        "Pushes the terrain around with swirling noise, turning straight lines into natural curves; wire in a Direction to comb the land into streaks along it."
    )
    .beginner()
    .synonyms(&[
        "distort",
        "swirl",
        "twist",
        "domain warp",
        "bend",
        "natural",
        "comb",
        "streak"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("direction", DataKind::Direction))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::float(
        "strength",
        "Strength",
        "How far points are pushed.",
        Unit::Metres,
        0.0,
        20000.0,
        300.0
    ).key())
    .param(
        ParamSchema::float(
            "scale",
            "Swirl size",
            "Size of the swirls.",
            Unit::Metres,
            1.0,
            100000.0,
            2000.0
        ).key()
        .log()
    )
    .param(ParamSchema::int(
        "octaves",
        "Detail",
        "How many layers of finer swirls.",
        1,
        MAX_WARP_OCTAVES,
        3
    ))
    .param(ParamSchema::seed("seed"))
    .param(ParamSchema::float(
        "stretch",
        "Stretch",
        "How many times narrower than long the combed streaks are along a wired Direction (from a Path). With nothing wired it does nothing.",
        Unit::None,
        1.0,
        16.0,
        4.0
    ))
    .reach(20000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (strength, scale, seed) = (
            p_f32(p, "strength"),
            p_f32(p, "scale").max(1e-3),
            p_seed(p, "seed"),
        );
        let f = Fractal {
            octaves: p_i32(p, "octaves").clamp(1, MAX_WARP_OCTAVES) as u32,
            lacunarity: 2.0,
            gain: 0.5,
            seed,
        };
        let g = Fractal {
            seed: seed.wrapping_add(7919),
            ..f
        };
        let Some(d) = opt_direction(inputs, 1) else {
            return Ok(vec![height(from_world(ctx, |x, y| {
                let dx = f.fbm(x / scale, y / scale) * strength;
                let dy = g.fbm(x / scale, y / scale) * strength;
                src.sample_world(x + dx, y + dy)
            }))]);
        };
        let stretch = p_f32(p, "stretch").max(1.0);
        Ok(vec![height(from_world_dir(ctx, d, |x, y, dv| {
            let (u, v) = (x / scale, y / scale);
            let dx = f.fbm(u, v) * strength;
            let dy = g.fbm(u, v) * strength;
            let s = dv[2].clamp(0.0, 1.0);
            if s <= 0.0 {
                return src.sample_world(x + dx, y + dy);
            }
            // Teeth as long as the swirls and Stretch times narrower across, so neighbouring
            // strips are pushed different distances and the land is drawn out into streaks.
            let (cu, cv) = (u * stretch, v * stretch);
            let cx = stretched(cu, cv, dv, stretch, 0.0, (-1.0, 1.0), |a, b| f.fbm(a, b));
            let cy = stretched(cu, cv, dv, stretch, 0.0, (-1.0, 1.0), |a, b| g.fbm(a, b));
            // Only the part of the push along the axis, which does not depend on which way
            // the axis points; √2 keeps it as far on average as the round push.
            let along = (cx * dv[0] + cy * dv[1]) * std::f32::consts::SQRT_2 * strength;
            let px = dx + (along * dv[0] - dx) * s;
            let py = dy + (along * dv[1] - dy) * s;
            src.sample_world(x + px, y + py)
        }))])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent};

    #[test]
    fn seeds_change_pattern_but_not_range() {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 64,
            h: 64,
            extent: Extent::square(5000.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = FractalNoise.schema().default_params();
        let a = FractalNoise.cook(&ctx, &[], &p).unwrap();
        p.insert("seed".into(), tir_core::ParamValue::Int(2));
        let b = FractalNoise.cook(&ctx, &[], &p).unwrap();
        let (fa, fb) = (a[0].field().unwrap(), b[0].field().unwrap());
        assert_ne!(fa.data, fb.data);
        let (lo, hi) = fa.min_max();
        assert!(
            lo >= 0.0 && hi <= 800.0 && hi - lo > 200.0,
            "range {lo}..{hi}"
        );
    }

    #[test]
    fn a_hand_edited_huge_octave_count_is_held_to_the_schema_maximum() {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 16,
            h: 16,
            extent: Extent::square(5000.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let cook = |octaves: i32| {
            let mut p = FractalNoise.schema().default_params();
            p.insert("octaves".into(), tir_core::ParamValue::Int(octaves));
            FractalNoise.cook(&ctx, &[], &p).unwrap()[0]
                .field()
                .unwrap()
                .data
                .clone()
        };
        assert_eq!(cook(i32::MAX), cook(MAX_FRACTAL_OCTAVES));
        assert_eq!(cook(-5), cook(1));
    }

    use crate::direction::testing::{anisotropy, turning, uniform, worst_step};
    use std::sync::Arc;
    use tir_core::ParamValue;

    fn ctx<'a>(cancel: &'a CancelToken, w: u32, size: f32) -> CookCtx<'a> {
        CookCtx {
            w,
            h: w,
            extent: Extent::square(size),
            cancel,
            backend: None,
            project_dir: None,
        }
    }

    fn bits(v: &[Value]) -> Vec<u32> {
        v[0].field()
            .unwrap()
            .data
            .iter()
            .map(|x| x.to_bits())
            .collect()
    }

    fn cook(t: &str, ctx: &CookCtx, inputs: &[Option<Value>], p: &Params) -> Arc<tir_core::Field> {
        let reg = crate::registry();
        reg.get(t).unwrap().cook(ctx, inputs, p).unwrap()[0]
            .field()
            .unwrap()
            .clone()
    }

    /// The noise nodes with nothing wired give exactly the bytes their formulas gave before
    /// they had a Direction input, whether the input is missing or empty.
    #[test]
    fn unwired_noise_is_byte_identical_to_before() {
        let cancel = CancelToken::new();
        let c = ctx(&cancel, 97, 7000.0);
        let reg = crate::registry();
        for t in ["fractal_noise", "ridged_noise", "billow"] {
            let imp = reg.get(t).unwrap();
            let mut p = imp.schema().default_params();
            p.insert("seed".into(), ParamValue::Int(17));
            p.insert("octaves".into(), ParamValue::Int(5));
            p.insert("stretch".into(), ParamValue::Float(9.0));
            let f = fractal(&p);
            let (scale, hgt) = (p_f32(&p, "scale"), p_f32(&p, "height"));
            let before = from_world(&c, |x, y| match t {
                "fractal_noise" => (f.fbm(x / scale, y / scale) * 0.5 + 0.5) * hgt,
                "ridged_noise" => f.ridged(x / scale, y / scale) * hgt,
                _ => f.billow(x / scale, y / scale) * hgt,
            });
            let want: Vec<u32> = before.data.iter().map(|x| x.to_bits()).collect();
            assert_eq!(bits(&imp.cook(&c, &[], &p).unwrap()), want, "{t}");
            assert_eq!(bits(&imp.cook(&c, &[None], &p).unwrap()), want, "{t}");
        }
        for mode in ["centres", "edges", "inverted"] {
            let mut p = Cells.schema().default_params();
            p.insert("mode".into(), ParamValue::Enum(mode.into()));
            p.insert("jitter".into(), ParamValue::Float(0.8));
            let (scale, hgt, seed) = (p_f32(&p, "scale"), p_f32(&p, "height"), p_seed(&p, "seed"));
            let before = from_world(&c, |x, y| {
                let (f1, f2) = cells(x / scale, y / scale, seed, 0.8);
                let v = match mode {
                    "edges" => (f2 - f1).clamp(0.0, 1.0),
                    "inverted" => 1.0 - f1.clamp(0.0, 1.0),
                    _ => f1.clamp(0.0, 1.0),
                };
                v * hgt
            });
            let want: Vec<u32> = before.data.iter().map(|x| x.to_bits()).collect();
            assert_eq!(
                bits(&Cells.cook(&c, &[None], &p).unwrap()),
                want,
                "cells {mode}"
            );
        }
    }

    #[test]
    fn unwired_warp_is_byte_identical_to_before() {
        let cancel = CancelToken::new();
        let c = ctx(&cancel, 97, 7000.0);
        let src = Arc::new(from_world(&c, |x, y| (x * 0.003).sin() * 300.0 + y * 0.05));
        let mut p = Warp.schema().default_params();
        p.insert("strength".into(), ParamValue::Float(700.0));
        let (strength, scale, seed) = (700.0, p_f32(&p, "scale"), p_seed(&p, "seed"));
        let f = Fractal {
            octaves: p_i32(&p, "octaves") as u32,
            lacunarity: 2.0,
            gain: 0.5,
            seed,
        };
        let g = Fractal {
            seed: seed.wrapping_add(7919),
            ..f
        };
        let before = from_world(&c, |x, y| {
            let dx = f.fbm(x / scale, y / scale) * strength;
            let dy = g.fbm(x / scale, y / scale) * strength;
            src.sample_world(x + dx, y + dy)
        });
        let want: Vec<u32> = before.data.iter().map(|x| x.to_bits()).collect();
        let h = Some(Value::Height(src));
        assert_eq!(
            bits(&Warp.cook(&c, std::slice::from_ref(&h), &p).unwrap()),
            want
        );
        assert_eq!(bits(&Warp.cook(&c, &[h, None], &p).unwrap()), want);
    }

    /// A Direction with no strength anywhere changes nothing, wired or not.
    #[test]
    fn a_direction_without_strength_changes_nothing() {
        let cancel = CancelToken::new();
        let c = ctx(&cancel, 64, 6000.0);
        let none = Some(Value::Direction(Arc::new(uniform(64, c.extent, 30.0, 0.0))));
        for t in ["fractal_noise", "ridged_noise", "billow", "cells"] {
            let p = crate::registry().schema(t).unwrap().default_params();
            assert_eq!(
                cook(t, &c, &[None], &p).data,
                cook(t, &c, std::slice::from_ref(&none), &p).data,
                "{t}"
            );
        }
        let src = Some(Value::Height(Arc::new(from_world(&c, |x, y| {
            (x * 0.004).sin() * (y * 0.003).cos() * 200.0
        }))));
        let p = Warp.schema().default_params();
        assert_eq!(
            cook("warp", &c, &[src.clone(), None], &p).data,
            cook("warp", &c, &[src, none], &p).data
        );
    }

    #[test]
    fn wired_noise_stretches_its_features_along_the_direction() {
        let cancel = CancelToken::new();
        let c = ctx(&cancel, 192, 16000.0);
        for t in ["fractal_noise", "ridged_noise", "billow", "cells"] {
            let p = crate::registry().schema(t).unwrap().default_params();
            let lag = 0.5 * p_f32(&p, "scale");
            let round = cook(t, &c, &[None], &p);
            for deg in [0.0, 37.0, 90.0, 128.0] {
                let (ra, rx) = anisotropy(&round, deg, lag);
                assert!((ra - rx).abs() < 0.12, "{t} round at {deg}°: {ra} vs {rx}");
                let d = Some(Value::Direction(Arc::new(uniform(192, c.extent, deg, 1.0))));
                let long = cook(t, &c, &[d], &p);
                let (a, x) = anisotropy(&long, deg, lag);
                assert!(
                    a > x + 0.3 && a > 0.6,
                    "{t} at {deg}°: along {a}, across {x}"
                );
                // About as varied as the round pattern: the blend keeps its contrast.
                let sd = |f: &tir_core::Field| {
                    let m = f.data.iter().sum::<f32>() / f.data.len() as f32;
                    (f.data.iter().map(|v| (v - m) * (v - m)).sum::<f32>() / f.data.len() as f32)
                        .sqrt()
                };
                let ratio = sd(&long) / sd(&round);
                assert!(ratio > 0.6 && ratio < 1.5, "{t} at {deg}°: spread {ratio}");
            }
        }
    }

    /// A direction that turns leaves no seams: the steepest step is about that of the pattern
    /// stretched along any one fixed axis. Turning a half turn across the 16 km map (a broad
    /// bend) it is within 40 % of it. Turning five half turns (a bend about as tight as the
    /// features are long) the fixed axes hand over within a few hundred metres, which is
    /// continuous but steeper: up to 1.6 times for the fractals and 3.2 times for the smooth
    /// cones of Cells.
    #[test]
    fn a_turning_direction_leaves_no_seams() {
        let cancel = CancelToken::new();
        let c = ctx(&cancel, 256, 16000.0);
        for t in ["fractal_noise", "ridged_noise", "billow", "cells"] {
            let p = crate::registry().schema(t).unwrap().default_params();
            // The steepest step of the pattern stretched along any one axis, or round.
            let mut limit = worst_step(&cook(t, &c, &[None], &p));
            for k in 0..12 {
                let d = Some(Value::Direction(Arc::new(uniform(
                    256,
                    c.extent,
                    k as f32 * 15.0 + 7.5,
                    1.0,
                ))));
                limit = limit.max(worst_step(&cook(t, &c, &[d], &p)));
            }
            for (turns, most) in [(1.0, 1.4), (5.0, 3.5)] {
                let dir = Some(Value::Direction(Arc::new(turning(256, c.extent, turns))));
                let turned = worst_step(&cook(t, &c, &[dir], &p));
                assert!(
                    turned < limit * most,
                    "{t}, {turns} half turns: step {turned} vs {limit}"
                );
            }
        }
    }

    /// Combing pushes neighbouring strips different distances along the axis, so the land
    /// stays correlated along the direction and loses it across: streaks that follow it.
    #[test]
    fn wired_warp_combs_the_land_along_the_direction() {
        let cancel = CancelToken::new();
        let c = ctx(&cancel, 192, 12000.0);
        let reg = crate::registry();
        let mut tp = reg.schema("fractal_noise").unwrap().default_params();
        tp.insert("scale".into(), ParamValue::Float(500.0));
        let src = Some(Value::Height(cook("fractal_noise", &c, &[None], &tp)));
        let mut p = Warp.schema().default_params();
        p.insert("strength".into(), ParamValue::Float(900.0));
        p.insert("scale".into(), ParamValue::Float(3000.0));
        let round = cook("warp", &c, &[src.clone(), None], &p);
        for deg in [15.0, 100.0] {
            let (ra, rx) = anisotropy(&round, deg, 150.0);
            assert!((ra - rx).abs() < 0.1, "round at {deg}°: {ra} vs {rx}");
            let d = Some(Value::Direction(Arc::new(uniform(192, c.extent, deg, 1.0))));
            for (stretch, gain) in [(4.0, 0.1), (8.0, 0.2)] {
                p.insert("stretch".into(), ParamValue::Float(stretch));
                let combed = cook("warp", &c, &[src.clone(), d.clone()], &p);
                let (a, x) = anisotropy(&combed, deg, 150.0);
                assert!(
                    (a - x) - (ra - rx) > gain && a >= ra - 0.05,
                    "stretch {stretch} at {deg}°: along {a}, across {x} (round {ra}, {rx})"
                );
            }
        }
    }
}
