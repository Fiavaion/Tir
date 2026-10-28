//! Noise nodes. Feature size is in metres; height is in metres; seeds are per node.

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
        .log(),
    )
    .param(ParamSchema::float(
        "height",
        "Height",
        "Vertical range of the noise.",
        Unit::Metres,
        0.0,
        9000.0,
        800.0,
    ))
    .param(ParamSchema::int(
        "octaves",
        "Detail",
        "How many layers of finer detail are added.",
        1,
        12,
        7,
    ))
    .param(ParamSchema::float(
        "roughness",
        "Roughness",
        "How strong the fine detail is compared with the large shapes.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5,
    ))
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
}

fn fractal(p: &Params) -> (Fractal, f32, f32) {
    (
        Fractal {
            octaves: p_i32(p, "octaves").max(1) as u32,
            lacunarity: p_f32(p, "lacunarity"),
            gain: p_f32(p, "roughness"),
            seed: p_seed(p, "seed"),
        },
        p_f32(p, "scale").max(1e-3),
        p_f32(p, "height"),
    )
}

node!(
    FractalNoise,
    fractal_params(
        NodeSchema::new(
            "fractal_noise",
            "Fractal Noise",
            "Noise",
            "Rolling random hills with finer detail layered on top."
        )
        .beginner()
        .synonyms(&["fbm", "perlin", "hills", "random", "bumps", "terrain"])
        .output(PinSchema::new("height", DataKind::Height))
    ),
    |ctx, inputs, p| {
        let (f, scale, hgt) = fractal(p);
        if let Some(g) = crate::gpu::noise_gen(
            ctx,
            crate::gpu::NoiseMode::Fbm,
            scale,
            hgt,
            f.octaves,
            f.lacunarity,
            f.gain,
            f.seed,
            1.0,
        ) {
            return Ok(vec![height(g)]);
        }
        Ok(vec![height(from_world(ctx, |x, y| {
            (f.fbm(x / scale, y / scale) * 0.5 + 0.5) * hgt
        }))])
    }
);

node!(
    RidgedNoise,
    fractal_params(
        NodeSchema::new(
            "ridged_noise",
            "Ridged Noise",
            "Noise",
            "Sharp mountain ridges and crests."
        )
        .beginner()
        .synonyms(&["ridge", "mountains", "alpine", "crest", "sharp"])
        .output(PinSchema::new("height", DataKind::Height))
    ),
    |ctx, inputs, p| {
        let (f, scale, hgt) = fractal(p);
        if let Some(g) = crate::gpu::noise_gen(
            ctx,
            crate::gpu::NoiseMode::Ridged,
            scale,
            hgt,
            f.octaves,
            f.lacunarity,
            f.gain,
            f.seed,
            1.0,
        ) {
            return Ok(vec![height(g)]);
        }
        Ok(vec![height(from_world(ctx, |x, y| {
            f.ridged(x / scale, y / scale) * hgt
        }))])
    }
);

node!(
    Billow,
    fractal_params(
        NodeSchema::new(
            "billow",
            "Billow",
            "Noise",
            "Rounded, puffy forms like dunes or boulders."
        )
        .synonyms(&["puffy", "dunes", "clouds", "rounded", "boulders"])
        .output(PinSchema::new("height", DataKind::Height))
    ),
    |ctx, inputs, p| {
        let (f, scale, hgt) = fractal(p);
        if let Some(g) = crate::gpu::noise_gen(
            ctx,
            crate::gpu::NoiseMode::Billow,
            scale,
            hgt,
            f.octaves,
            f.lacunarity,
            f.gain,
            f.seed,
            1.0,
        ) {
            return Ok(vec![height(g)]);
        }
        Ok(vec![height(from_world(ctx, |x, y| {
            f.billow(x / scale, y / scale) * hgt
        }))])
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
        .log()
    )
    .param(ParamSchema::float(
        "height",
        "Height",
        "Vertical range of the pattern.",
        Unit::Metres,
        0.0,
        9000.0,
        600.0
    ))
    .param(ParamSchema::enumeration(
        "mode",
        "Pattern",
        "Which distance to use: to the nearest centre, the edges between cells, or inverted.",
        &["centres", "edges", "inverted"],
        0
    ))
    .param(ParamSchema::float(
        "jitter",
        "Irregularity",
        "0 = a regular grid, 1 = fully random cells.",
        Unit::Ratio,
        0.0,
        1.0,
        1.0
    ))
    .param(ParamSchema::seed("seed")),
    |ctx, inputs, p| {
        let (scale, hgt, jitter, seed) = (
            p_f32(p, "scale").max(1e-3),
            p_f32(p, "height"),
            p_f32(p, "jitter"),
            p_seed(p, "seed"),
        );
        let mode = p_str(p, "mode").to_string();
        let gmode = match mode.as_str() {
            "edges" => crate::gpu::NoiseMode::CellsEdges,
            "inverted" => crate::gpu::NoiseMode::CellsInverted,
            _ => crate::gpu::NoiseMode::CellsCentres,
        };
        if let Some(g) = crate::gpu::noise_gen(ctx, gmode, scale, hgt, 1, 2.0, 0.5, seed, jitter) {
            return Ok(vec![height(g)]);
        }
        Ok(vec![height(from_world(ctx, |x, y| {
            let (f1, f2) = cells(x / scale, y / scale, seed, jitter);
            let v = match mode.as_str() {
                "edges" => (f2 - f1).clamp(0.0, 1.0),
                "inverted" => 1.0 - f1.clamp(0.0, 1.0),
                _ => f1.clamp(0.0, 1.0),
            };
            v * hgt
        }))])
    }
);

// Domain warp after Quilez: f(p + h(p)). Displaces the input by a noise offset in metres.
node!(
    Warp,
    NodeSchema::new(
        "warp",
        "Warp",
        "Noise",
        "Pushes the terrain around with swirling noise, turning straight lines into natural curves."
    )
    .beginner()
    .synonyms(&[
        "distort",
        "swirl",
        "twist",
        "domain warp",
        "bend",
        "natural"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::float(
        "strength",
        "Strength",
        "How far points are pushed.",
        Unit::Metres,
        0.0,
        20000.0,
        300.0
    ))
    .param(
        ParamSchema::float(
            "scale",
            "Swirl size",
            "Size of the swirls.",
            Unit::Metres,
            1.0,
            100000.0,
            2000.0
        )
        .log()
    )
    .param(ParamSchema::int(
        "octaves",
        "Detail",
        "How many layers of finer swirls.",
        1,
        8,
        3
    ))
    .param(ParamSchema::seed("seed"))
    .reach(20000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (strength, scale, seed) = (
            p_f32(p, "strength"),
            p_f32(p, "scale").max(1e-3),
            p_seed(p, "seed"),
        );
        let f = Fractal {
            octaves: p_i32(p, "octaves").max(1) as u32,
            lacunarity: 2.0,
            gain: 0.5,
            seed,
        };
        let g = Fractal {
            seed: seed.wrapping_add(7919),
            ..f
        };
        Ok(vec![height(from_world(ctx, |x, y| {
            let dx = f.fbm(x / scale, y / scale) * strength;
            let dy = g.fbm(x / scale, y / scale) * strength;
            src.sample_world(x + dx, y + dy)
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
}
