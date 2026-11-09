//! Shape-modifier nodes.

use crate::shapes::node;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(Remap);
    r.register(Terrace);
    r.register(Clamp);
    r.register(Blur);
    r.register(Sharpen);
    r.register(CrestSharpen);
    r.register(ErodeByMin);
    r.register(Transform);
    r.register(NormalizeToMetres);
    r.register(Invert);
}

node!(
    Remap,
    NodeSchema::new("remap", "Remap", "Modify", "Reshapes the height profile: raise the floor, lift the peaks, or bend the curve between them.")
        .beginner()
        .synonyms(&["curve", "levels", "gamma", "contrast", "stretch", "adjust"])
        .input(PinSchema::new("height", DataKind::Height))
        .effect_mask()
        .output(PinSchema::new("height", DataKind::Height))
        .param(ParamSchema::float("low", "New lowest", "Height the lowest point is moved to.", Unit::Metres, -5000.0, 9000.0, 0.0).key())
        .param(ParamSchema::float("high", "New highest", "Height the highest point is moved to.", Unit::Metres, -5000.0, 9000.0, 1000.0).key())
        .param(ParamSchema::float("curve", "Curve", "Below 1 lifts the mid-heights; above 1 flattens valleys and sharpens peaks.", Unit::None, 0.1, 6.0, 1.0).key().log())
        .param(ParamSchema::boolean("keep_range", "Keep original range", "Apply only the curve, keeping the existing lowest and highest heights.", false)),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (lo, hi) = src.min_max();
        let range = (hi - lo).max(1e-6);
        let (mut nlo, mut nhi, curve) = (p_f32(p, "low"), p_f32(p, "high"), p_f32(p, "curve"));
        if p_bool(p, "keep_range") {
            nlo = lo;
            nhi = hi;
        }
        Ok(vec![height(src.map(|v| nlo + (nhi - nlo) * ((v - lo) / range).clamp(0.0, 1.0).powf(curve)))])
    }
);

node!(
    Terrace,
    NodeSchema::new(
        "terrace",
        "Terrace",
        "Modify",
        "Cuts the slopes into flat steps, like rice terraces or layered rock."
    )
    .beginner()
    .synonyms(&["steps", "stairs", "layers", "strata", "plateau", "mesa"])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "step",
            "Step height",
            "Vertical distance between terraces.",
            Unit::Metres,
            1.0,
            5000.0,
            100.0
        ).key()
        .log()
    )
    .param(ParamSchema::float(
        "sharpness",
        "Sharpness",
        "0 = gentle waves, 1 = hard-edged steps.",
        Unit::Ratio,
        0.0,
        1.0,
        0.8
    ).key())
    .param(ParamSchema::float(
        "min_slope",
        "Only on slopes over",
        "Steps appear only where the ground is steeper than this, so flats stay flat. 0 = everywhere.",
        Unit::Degrees,
        0.0,
        80.0,
        0.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (step, sharp) = (p_f32(p, "step").max(1e-3), p_f32(p, "sharpness"));
        let min_slope = p_f32(p, "min_slope");
        let mpp = src.extent.metres_per_px(src.w);
        Ok(vec![height(Field::from_fn(src.w, src.h, src.extent, |x, y| {
            let v = src.get(x, y);
            let k = (v / step).floor();
            let t = v / step - k;
            // Blend between a linear ramp and a smoothstep-pinched one.
            let pinched = smoothstep(0.5 - 0.5 * (1.0 - sharp), 0.5 + 0.5 * (1.0 - sharp), t);
            let stepped = (k + pinched) * step;
            let slope = src.slope_deg(x, y);
            // Only on slopes steeper than `min_slope`, so plains and plateau tops stay smooth.
            let mut amount = if min_slope > 0.0 {
                smoothstep(min_slope - 6.0, min_slope + 6.0, slope)
            } else {
                1.0
            };
            // Anti-aliasing: where one step is narrower than about two cells the grid cannot
            // draw it and the steps break into stripes and dots, so leave the slope smooth there.
            // A finer grid keeps more of the steps.
            let gradient = slope.to_radians().tan().max(1e-6);
            let cells_per_step = step / (gradient * mpp);
            amount *= smoothstep(1.0, 2.5, cells_per_step);
            v + (stepped - v) * amount
        }))])
    }
);

node!(
    Clamp,
    NodeSchema::new(
        "clamp",
        "Clamp",
        "Modify",
        "Cuts off anything below or above two heights, flattening it. Good for sea level."
    )
    .synonyms(&[
        "limit",
        "flatten",
        "cut",
        "sea level",
        "floor",
        "ceiling",
        "water"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "min",
            "Minimum",
            "Nothing goes below this.",
            Unit::Metres,
            -5000.0,
            9000.0,
            0.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "max",
            "Maximum",
            "Nothing goes above this.",
            Unit::Metres,
            -5000.0,
            9000.0,
            9000.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (lo, hi) = (p_f32(p, "min"), p_f32(p, "max"));
        Ok(vec![height(src.map(|v| v.clamp(lo, hi.max(lo))))])
    }
);

node!(
    Blur,
    NodeSchema::new(
        "blur",
        "Blur",
        "Modify",
        "Softens the terrain, smoothing away small bumps."
    )
    .synonyms(&["smooth", "soften", "gaussian", "round"])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "radius",
            "Radius",
            "How wide the smoothing reaches.",
            Unit::Metres,
            0.0,
            10000.0,
            50.0
        )
        .key()
        .log()
    )
    .reach(10000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let sigma = p_f32(p, "radius") * ctx.px_per_metre() / 2.0;
        Ok(vec![height(gaussian_blur(src, sigma))])
    }
);

node!(
    Sharpen,
    NodeSchema::new(
        "sharpen",
        "Sharpen",
        "Modify",
        "Exaggerates small details by subtracting a blurred copy."
    )
    .synonyms(&["detail", "enhance", "crisp", "unsharp"])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "radius",
            "Radius",
            "Size of the details to enhance.",
            Unit::Metres,
            0.0,
            10000.0,
            50.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "amount",
            "Amount",
            "Strength of the effect.",
            Unit::Ratio,
            0.0,
            4.0,
            1.0
        )
        .key()
    )
    .reach(10000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let sigma = p_f32(p, "radius") * ctx.px_per_metre() / 2.0;
        let amount = p_f32(p, "amount");
        let b = gaussian_blur(src, sigma);
        Ok(vec![height(zip(src, &b, |v, bv| v + (v - bv) * amount))])
    }
);

/// How far below its own height Crest Sharpen cuts a point near a rounded crest, in metres
/// (zero or negative), at amount 1. `s` is the slope and `k` the curvature (1/m, positive when
/// convex) across the crest, `w` the crest width. Near a rounded top the ground lies `x = s / k`
/// from the crest line. The cut `−m·x·(1 − x/w)²` with `m = k·w/2` meets the crest line with a
/// slope of `m`, so the top becomes an edge, and fades out with zero slope at `x = w`, so the
/// flank below has no step. The crest line itself, straight flanks and hollows are left alone:
/// summits keep their height and nothing rises.
fn crest_cut(s: f32, k: f32, w: f32) -> f32 {
    if k <= 0.0 {
        return 0.0;
    }
    let x = s / k;
    if x >= w {
        return 0.0;
    }
    let u = 1.0 - x / w;
    -0.5 * k * w * x * u * u
}

/// The cuts `raw` (zero or negative) kept as they are on the cells marked `true`, and spread
/// over the rest so that the cut never changes by more than `step` metres a cell (√2 `step` on
/// a diagonal): the lowest of each fixed cut plus `step` per cell of distance, never above
/// zero. Two chamfer sweeps, so the result is exact for that metric and deterministic.
fn lipschitz_fade(w: u32, h: u32, raw: &[(f32, bool)], step: f32) -> Vec<f32> {
    let (w, h) = (w as usize, h as usize);
    let mut e: Vec<f32> = raw
        .iter()
        .map(|&(c, fixed)| if fixed { c.min(0.0) } else { 0.0 })
        .collect();
    let diag = step * std::f32::consts::SQRT_2;
    let back = [
        (-1i64, 0i64, step),
        (-1, -1, diag),
        (0, -1, step),
        (1, -1, diag),
    ];
    for pass in 0..2 {
        for k in 0..w * h {
            let i = if pass == 0 { k } else { w * h - 1 - k };
            if raw[i].1 {
                continue;
            }
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let mut v = e[i];
            for &(dx, dy, c) in &back {
                let (dx, dy) = if pass == 0 { (dx, dy) } else { (-dx, -dy) };
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                    v = v.min(e[ny as usize * w + nx as usize] + c);
                }
            }
            e[i] = v.min(0.0);
        }
    }
    e
}

node!(
    CrestSharpen,
    NodeSchema::new(
        "crest_sharpen",
        "Crest Sharpen",
        "Modify",
        "Turns rounded ridge tops into sharp crests and knife-edge ridges by cutting back their shoulders; summits and valley floors keep their height."
    )
    .synonyms(&[
        "arete",
        "sharpen ridges",
        "knife edge",
        "crest",
        "ridge line",
        "horn",
        "jagged",
        "peaks"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "width",
            "Crest width",
            "How wide the rounded ridge tops are that get sharpened. Wider reaches further down the flanks.",
            Unit::Metres,
            10.0,
            2000.0,
            150.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "amount",
            "Amount",
            "How sharp the crests become: 1 cuts a rounded top to a straight-sided edge, 2 cuts the shoulders back further (0 leaves the land as it is).",
            Unit::Ratio,
            0.0,
            2.0,
            1.0
        )
        .key()
    )
    .reach(2000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let amount = p_f32(p, "amount").clamp(0.0, 2.0);
        let r = (p_f32(p, "width") * ctx.px_per_metre()).round() as i64;
        if amount <= 0.0 || r < 1 {
            return Ok(vec![Value::Height(src.clone())]);
        }
        // Slope and curvature from a copy smoothed to a quarter of the width, so the crest's
        // shape is measured and not the small bumps on it; the cut goes onto the full detail.
        let width = p_f32(p, "width");
        let b = gaussian_blur(src, r as f32 / 4.0);
        let d = ctx.metres_per_px().max(1e-3);
        let (w, h) = (b.w as i64, b.h as i64);
        let at = |x: i64, y: i64| b.get(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32);
        let grad_x = Field::from_fn(b.w, b.h, b.extent, |x, y| {
            let (x, y) = (x as i64, y as i64);
            (at(x + 1, y) - at(x - 1, y)) / (2.0 * d)
        });
        let grad_y = Field::from_fn(b.w, b.h, b.extent, |x, y| {
            let (x, y) = (x as i64, y as i64);
            (at(x, y + 1) - at(x, y - 1)) / (2.0 * d)
        });
        // The cut, and whether each cell lies on a rounded top within reach of its crest.
        let raw: Vec<(f32, bool)> = (0..(b.w * b.h) as usize)
            .into_par_iter()
            .map(|i| {
            let (x, y) = ((i % b.w as usize) as u32, (i / b.w as usize) as u32);
            // Pixel centres, as `Field::sample` takes them.
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (x, y) = (x as i64, y as i64);
            let c = at(x, y);
            let gx = grad_x.get(x as u32, y as u32);
            let gy = grad_y.get(x as u32, y as u32);
            let hxx = (at(x + 1, y) - 2.0 * c + at(x - 1, y)) / (d * d);
            let hyy = (at(x, y + 1) - 2.0 * c + at(x, y - 1)) / (d * d);
            let hxy = (at(x + 1, y + 1) - at(x + 1, y - 1) - at(x - 1, y + 1)
                + at(x - 1, y - 1))
                / (4.0 * d * d);
            // The most convex principal curvature and the direction across the crest.
            let (m, r) = (0.5 * (hxx + hyy), (0.25 * (hxx - hyy).powi(2) + hxy * hxy).sqrt());
            let k1 = m - r;
            let (ex, ey) = if hxy.abs() > 1e-12 {
                (hxy, k1 - hxx)
            } else if hxx <= hyy {
                (1.0, 0.0)
            } else {
                (0.0, 1.0)
            };
            let n = (ex * ex + ey * ey).sqrt().max(1e-12);
            let (ex, ey) = (ex / n, ey / n);
            let signed = gx * ex + gy * ey;
            let across = signed.abs();
            let cut = crest_cut(across, -k1, width);
            if cut == 0.0 {
                return (0.0, k1 < 0.0 && across < 1e-6);
            }
            // Only a real crest: where the rounded top this point seems to lie below is, the
            // slope across it must have died away. A convex bend in a long flank (the land
            // rises on beyond it) curves like a crest but has none, and cutting it laid steps
            // along every flank, parallel to the ridges.
            let x_px = across / -k1 / d;
            let s = signed.signum();
            let (cx, cy) = (px + s * ex * x_px, py + s * ey * x_px);
            let at_crest = (grad_x.sample(cx, cy) * ex + grad_y.sample(cx, cy) * ey).abs();
            let real = 1.0 - smoothstep(0.2, 0.5, at_crest / across.max(1e-6));
            // A doubtful crest is not held at its own cut: the fade below decides it.
            (amount * cut * real, real >= 0.5)
        })
        .collect();
        ctx.cancel.check()?;
        // Where the rounded top gives way to a straight flank the curvature, and with it the
        // cut, stops within a cell or two, which left a groove beside every crest. Beyond the
        // rounded tops the cut fades out instead, rising at most `FADE` metres per metre.
        const FADE: f32 = 0.15;
        let cut = lipschitz_fade(b.w, b.h, &raw, FADE * d);
        let cut = Field::from_data(b.w, b.h, b.extent, cut).expect("same size");
        Ok(vec![height(zip(src, &cut, |v, c| v + c))])
    }
);

node!(
    ErodeByMin,
    NodeSchema::new(
        "erode_min",
        "Erode By Min",
        "Modify",
        "Shrinks peaks by taking the lowest height nearby (or the highest, to widen plateaus)."
    )
    .synonyms(&["morphology", "shrink", "grow", "dilate", "widen"])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "radius",
            "Radius",
            "How far to look for the lowest point.",
            Unit::Metres,
            0.0,
            5000.0,
            30.0
        )
        .key()
    )
    .param(
        ParamSchema::enumeration(
            "mode",
            "Mode",
            "Min shrinks, max grows.",
            &["min", "max"],
            0
        )
        .key()
    )
    .reach(5000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let r = (p_f32(p, "radius") * ctx.px_per_metre()).round() as i64;
        Ok(vec![height(morph(src, r, p_str(p, "mode") == "max"))])
    }
);

node!(
    Transform,
    NodeSchema::new(
        "transform",
        "Transform",
        "Modify",
        "Moves, rotates and scales the terrain in world space."
    )
    .synonyms(&[
        "move", "rotate", "scale", "offset", "shift", "stretch", "tile"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "offset_x",
            "Move X",
            "Shift across.",
            Unit::Metres,
            -100000.0,
            100000.0,
            0.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "offset_y",
            "Move Y",
            "Shift up.",
            Unit::Metres,
            -100000.0,
            100000.0,
            0.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "rotate",
            "Rotate",
            "Turn around the centre.",
            Unit::Degrees,
            -180.0,
            180.0,
            0.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "scale",
        "Scale",
        "Enlarge (above 100 %) or shrink.",
        Unit::Percent,
        1.0,
        1000.0,
        100.0
    ))
    .param(ParamSchema::boolean(
        "mirror",
        "Mirror edges",
        "Reflect the terrain beyond its edges instead of stretching the border.",
        false
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (ox, oy, s) = (
            p_f32(p, "offset_x"),
            p_f32(p, "offset_y"),
            p_f32(p, "scale") / 100.0,
        );
        let a = -p_f32(p, "rotate").to_radians();
        let (ca, sa) = (a.cos(), a.sin());
        let mirror = p_bool(p, "mirror");
        let e = ctx.extent;
        let (cx, cy) = (
            e.origin_m[0] + e.size_m[0] * 0.5,
            e.origin_m[1] + e.size_m[1] * 0.5,
        );
        Ok(vec![height(from_world(ctx, |x, y| {
            let (dx, dy) = ((x - cx - ox) / s, (y - cy - oy) / s);
            let (mut sx, mut sy) = (cx + dx * ca - dy * sa, cy + dx * sa + dy * ca);
            if mirror {
                sx = reflect(sx, e.origin_m[0], e.size_m[0]);
                sy = reflect(sy, e.origin_m[1], e.size_m[1]);
            }
            src.sample_world(sx, sy)
        }))])
    }
);

fn reflect(v: f32, origin: f32, size: f32) -> f32 {
    let t = ((v - origin) / size).rem_euclid(2.0);
    origin + if t > 1.0 { 2.0 - t } else { t } * size
}

node!(
    NormalizeToMetres,
    NodeSchema::new(
        "normalize",
        "Normalize To Metres",
        "Modify",
        "Stretches the terrain so its lowest point and highest point sit at exact heights; its Mask output is the land as a 0–1 mask, lowest black and highest white."
    )
    .synonyms(&[
        "fit",
        "range",
        "height range",
        "scale height",
        "stretch",
        "height to mask",
        "height as mask"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    // A height used as a mask: scaled to 0..1 over its own range, as a Height wired into a
    // Mask input was before project format 2 (see `tir_core::height_mask`).
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(
        ParamSchema::float(
            "low",
            "Lowest",
            "Height for the lowest point.",
            Unit::Metres,
            -5000.0,
            9000.0,
            0.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "high",
            "Highest",
            "Height for the highest point.",
            Unit::Metres,
            -5000.0,
            9000.0,
            1000.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (lo, hi) = src.min_max();
        let range = (hi - lo).max(1e-6);
        let (nlo, nhi) = (p_f32(p, "low"), p_f32(p, "high"));
        Ok(vec![
            height(src.map(|v| nlo + (nhi - nlo) * (v - lo) / range)),
            mask(src.normalised()),
        ])
    }
);

node!(
    Invert,
    NodeSchema::new(
        "invert",
        "Invert",
        "Modify",
        "Turns a mask inside out: white becomes black."
    )
    .synonyms(&["not", "flip", "negative", "reverse"])
    .input(PinSchema::new("mask", DataKind::Mask))
    .output(PinSchema::new("mask", DataKind::Mask)),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "mask")?;
        Ok(vec![mask(src.map(|v| 1.0 - v))])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tir_core::{CancelToken, Extent};

    #[test]
    fn terrace_quantises_with_full_sharpness() {
        let cancel = CancelToken::new();
        let e = Extent::square(8.0);
        let ctx = CookCtx {
            w: 8,
            h: 1,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let src = Value::Height(Arc::new(Field::from_fn(8, 1, e, |x, _| x as f32 * 37.0)));
        let mut p = Terrace.schema().default_params();
        p.insert("sharpness".into(), tir_core::ParamValue::Float(1.0));
        let out = Terrace.cook(&ctx, &[Some(src)], &p).unwrap();
        for v in &out[0].field().unwrap().data {
            assert!((v / 100.0 - (v / 100.0).round()).abs() < 1e-4, "{v}");
        }
    }

    #[test]
    fn terrace_fades_where_steps_are_too_narrow_for_the_grid() {
        let cancel = CancelToken::new();
        // 64 cells over 640 m: 10 m per cell. A 100 m step on a 1:1 slope is 10 cells wide
        // and is kept; a 10 m step on the same slope is one cell wide and is left smooth.
        let e = Extent::square(640.0);
        let ctx = CookCtx {
            w: 64,
            h: 1,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mpp = e.metres_per_px(64);
        let src = Field::from_fn(64, 1, e, |x, _| x as f32 * mpp + 3.0);
        let cook = |step: f32| {
            let mut p = Terrace.schema().default_params();
            p.insert("sharpness".into(), tir_core::ParamValue::Float(1.0));
            p.insert("step".into(), tir_core::ParamValue::Float(step));
            let out = Terrace
                .cook(&ctx, &[Some(Value::Height(Arc::new(src.clone())))], &p)
                .unwrap();
            out[0].field().unwrap().clone()
        };
        let wide = cook(100.0);
        let changed = (2..62).filter(|&x| (wide.get(x, 0) - src.get(x, 0)).abs() > 1.0);
        assert!(changed.count() > 30, "wide steps are drawn");
        let narrow = cook(10.0);
        for x in 2..62 {
            assert!((narrow.get(x, 0) - src.get(x, 0)).abs() < 1e-3, "x={x}");
        }
    }

    #[test]
    fn blur_preserves_mean_and_reduces_variance() {
        let cancel = CancelToken::new();
        let e = Extent::square(64.0);
        let ctx = CookCtx {
            w: 64,
            h: 64,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let src = Field::from_fn(64, 64, e, |x, y| ((x * 7 + y * 13) % 5) as f32);
        let mean = src.data.iter().sum::<f32>() / 4096.0;
        let mut p = Blur.schema().default_params();
        p.insert("radius".into(), tir_core::ParamValue::Float(4.0));
        let out = Blur
            .cook(&ctx, &[Some(Value::Height(Arc::new(src.clone())))], &p)
            .unwrap();
        let f = out[0].field().unwrap();
        let mean2 = f.data.iter().sum::<f32>() / 4096.0;
        assert!((mean - mean2).abs() < 0.05);
        let var =
            |d: &[f32], m: f32| d.iter().map(|v| (v - m).powi(2)).sum::<f32>() / d.len() as f32;
        assert!(var(&f.data, mean2) < var(&src.data, mean) * 0.5);
    }
}
