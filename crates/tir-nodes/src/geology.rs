//! Geology nodes: rock structure that erosion then reveals.

use crate::shapes::node;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(Strata);
    r.register(Plateau);
}

fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x >> 8) as f32 / 16_777_216.0
}

/// Layer boundaries from `lo` upwards, each layer `thickness` × (1 ± variation).
fn boundaries(lo: f32, hi: f32, thickness: f32, variation: f32, seed: u32) -> Vec<f32> {
    let mut b = vec![lo];
    let mut z = lo;
    let mut i = 0u32;
    while z < hi {
        let r = hash01(seed.wrapping_mul(31).wrapping_add(i * 7919));
        z += thickness * (1.0 + (r * 2.0 - 1.0) * variation).max(0.15);
        b.push(z);
        i += 1;
    }
    b
}

node!(
    Strata,
    NodeSchema::new(
        "strata",
        "Strata",
        "Shape",
        "Rock layers of different hardness. Feed the hardness into Erosion and the hard layers stand out as benches and cliffs while the soft ones crumble."
    )
    .beginner()
    .synonyms(&["layers", "geology", "sediment", "bedding", "hardness", "stratify", "rock"])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("hardness", DataKind::Mask))
    .output(PinSchema::new("layer", DataKind::Mask))
    .param(
        ParamSchema::float(
            "thickness",
            "Layer thickness",
            "Average vertical thickness of one rock layer.",
            Unit::Metres,
            2.0,
            1000.0,
            40.0
        ).key()
        .log()
    )
    .param(ParamSchema::float(
        "variation",
        "Thickness variation",
        "0 = every layer the same thickness, 1 = very uneven.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(ParamSchema::float(
        "contrast",
        "Hardness contrast",
        "How different the hard and soft layers are. 0 = all the same rock.",
        Unit::Ratio,
        0.0,
        1.0,
        0.7
    ).key())
    .param(ParamSchema::float(
        "tilt",
        "Tilt",
        "Dip of the layers from horizontal.",
        Unit::Degrees,
        0.0,
        45.0,
        0.0
    ).key())
    .param(ParamSchema::float(
        "tilt_direction",
        "Tilt direction",
        "Compass direction the layers dip towards.",
        Unit::Degrees,
        0.0,
        360.0,
        0.0
    ))
    .param(ParamSchema::float(
        "roughness",
        "Roughness",
        "Wobble in the layer boundaries, so benches are not perfectly level.",
        Unit::Ratio,
        0.0,
        1.0,
        0.3
    ))
    .param(ParamSchema::seed_with("seed", "Which layers are hard.", 3)),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let thickness = p_f32(p, "thickness").max(1.0);
        let variation = p_f32(p, "variation");
        let contrast = p_f32(p, "contrast");
        let tilt = p_f32(p, "tilt").to_radians().tan();
        let dir = p_f32(p, "tilt_direction").to_radians();
        let (dx, dy) = (dir.sin(), -dir.cos());
        let rough = p_f32(p, "roughness") * thickness;
        let seed = p_seed(p, "seed");
        let (lo, hi) = src.min_max();
        let ext = src.extent;
        let (cx, cy) = (
            ext.origin_m[0] + ext.size_m[0] * 0.5,
            ext.origin_m[1] + ext.size_m[1] * 0.5,
        );
        // Tilt moves the datum across the terrain; allow for that in the boundary range.
        let reach = tilt * (ext.size_m[0].max(ext.size_m[1])) + rough * 2.0;
        let b = boundaries(lo - reach, hi + reach, thickness, variation, seed);
        let layer_at = |v: f32| -> usize {
            match b.binary_search_by(|x| x.partial_cmp(&v).unwrap()) {
                Ok(i) => i,
                Err(i) => i.saturating_sub(1),
            }
        };
        let (w, h) = (src.w, src.h);
        let mut hard = Field::new(w, h, ext);
        let mut layer = Field::new(w, h, ext);
        let data: Vec<(f32, f32)> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let pw = ext.world_at(x, y, w, h);
                let wob = if rough > 0.0 {
                    crate::noise::gradient(pw[0] / 90.0, pw[1] / 90.0, seed ^ 0x51ed) * rough
                } else {
                    0.0
                };
                let v = src.get(x, y) + tilt * ((pw[0] - cx) * dx + (pw[1] - cy) * dy) + wob;
                let li = layer_at(v) as u32;
                let r = hash01(seed.wrapping_mul(977).wrapping_add(li.wrapping_mul(2654435761)));
                // Most layers middling; a few very hard (caprock) and a few very soft.
                let bias = (r - 0.5) * 2.0;
                let hv = 0.5 + 0.5 * bias.signum() * bias.abs().powf(0.6) * contrast;
                (hv.clamp(0.0, 1.0), hash01(li.wrapping_mul(7).wrapping_add(seed)))
            })
            .collect();
        for (i, (hv, lv)) in data.into_iter().enumerate() {
            hard.data[i] = hv;
            layer.data[i] = lv;
        }
        let _ = ctx;
        Ok(vec![mask(hard), mask(layer)])
    }
);

/// 1-D squared Euclidean distance transform (Felzenszwalb & Huttenlocher 2012).
fn edt_1d(f: &[f32], out: &mut [f32], arg: &mut [usize], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    let inter = |q: usize, p: usize| -> f32 {
        ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2.0 * (q as f32 - p as f32))
    };
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        let mut s = inter(q, v[k]);
        while s <= z[k] {
            k -= 1;
            s = inter(q, v[k]);
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }
    k = 0;
    for q in 0..n {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let d = q as f32 - v[k] as f32;
        out[q] = d * d + f[v[k]];
        arg[q] = v[k];
    }
}

/// Euclidean distance (in cells) from every cell to the nearest cell where `inside` is true,
/// and that nearest cell's index. Everything is `INF`/0 when no cell is inside.
pub fn nearest_to(inside: &[bool], w: usize, h: usize) -> (Vec<f32>, Vec<u32>) {
    const INF: f32 = 1e20;
    let m = h.max(w);
    let mut g = vec![0.0f32; w * h];
    let mut ys = vec![0u32; w * h];
    let mut f = vec![0.0f32; m];
    let mut out = vec![0.0f32; m];
    let mut arg = vec![0usize; m];
    let mut v = vec![0usize; m];
    let mut z = vec![0.0f32; m + 1];
    for x in 0..w {
        for y in 0..h {
            f[y] = if inside[y * w + x] { 0.0 } else { INF };
        }
        edt_1d(&f[..h], &mut out[..h], &mut arg[..h], &mut v, &mut z);
        for y in 0..h {
            g[y * w + x] = out[y];
            ys[y * w + x] = arg[y] as u32;
        }
    }
    let mut d = vec![0.0f32; w * h];
    let mut idx = vec![0u32; w * h];
    for y in 0..h {
        f[..w].copy_from_slice(&g[y * w..y * w + w]);
        edt_1d(&f[..w], &mut out[..w], &mut arg[..w], &mut v, &mut z);
        for x in 0..w {
            d[y * w + x] = out[x].min(INF).sqrt();
            let sx = arg[x];
            idx[y * w + x] = ys[y * w + sx] * w as u32 + sx as u32;
        }
    }
    (d, idx)
}

/// Euclidean distance (in cells) from every cell to the nearest cell where `inside` is true.
pub fn distance_to(inside: &[bool], w: usize, h: usize) -> Vec<f32> {
    nearest_to(inside, w, h).0
}

node!(
    Plateau,
    NodeSchema::new(
        "plateau",
        "Plateau",
        "Shapes",
        "Raises a mask into a flat-topped plateau: a vertical cliff of caprock on top of a scree apron that runs down to the plain. The classic mesa and butte profile."
    )
    .beginner()
    .synonyms(&["mesa", "butte", "table", "cliff", "escarpment", "apron", "flat top"])
    .input(PinSchema::new("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::float(
        "top",
        "Top height",
        "Height of the flat top.",
        Unit::Metres,
        -1000.0,
        9000.0,
        400.0
    ).key())
    .param(ParamSchema::float(
        "floor",
        "Floor height",
        "Height of the plain the plateau stands on.",
        Unit::Metres,
        -1000.0,
        9000.0,
        100.0
    ).key())
    .param(ParamSchema::float(
        "cliff",
        "Cliff share",
        "How much of the drop is vertical caprock cliff; the rest is scree apron.",
        Unit::Ratio,
        0.0,
        1.0,
        0.35
    ).key())
    .param(ParamSchema::float(
        "apron",
        "Apron angle",
        "Slope of the scree apron below the cliff.",
        Unit::Degrees,
        5.0,
        60.0,
        30.0
    )),
    |ctx, inputs, p| {
        let m = input_field(inputs, 0, "mask")?;
        let (top, floor) = (p_f32(p, "top"), p_f32(p, "floor"));
        let cliff = p_f32(p, "cliff").clamp(0.0, 1.0);
        let tan_a = p_f32(p, "apron").to_radians().tan().max(1e-3);
        let (w, h) = (m.w as usize, m.h as usize);
        let inside: Vec<bool> = m.data.iter().map(|&v| v >= 0.5).collect();
        let mpp = m.extent.metres_per_px(m.w);
        let d = distance_to(&inside, w, h);
        let drop = (top - floor).max(0.0);
        let cliff_h = drop * cliff;
        let apron_h = drop - cliff_h;
        let data: Vec<f32> = d
            .iter()
            .map(|&dc| {
                let dm = dc * mpp;
                if dm <= 0.0 {
                    top
                } else {
                    // Half a cell of cliff keeps the edge vertical at any resolution.
                    let fall = cliff_h + dm.max(0.0) * tan_a;
                    (top - fall).max(floor).max(top - cliff_h - apron_h)
                }
            })
            .collect();
        let _ = ctx;
        Ok(vec![height(Field {
            w: m.w,
            h: m.h,
            extent: m.extent,
            data,
        })])
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_cover_range_and_are_increasing() {
        let b = boundaries(0.0, 1000.0, 40.0, 0.5, 3);
        assert!(b[0] <= 0.0 && *b.last().unwrap() >= 1000.0);
        assert!(b.windows(2).all(|p| p[1] > p[0]));
        // Same seed, same layers.
        assert_eq!(b, boundaries(0.0, 1000.0, 40.0, 0.5, 3));
    }

    #[test]
    fn distance_transform_is_euclidean() {
        let (w, h) = (9, 7);
        let mut inside = vec![false; w * h];
        inside[3 * w + 4] = true;
        let d = distance_to(&inside, w, h);
        assert_eq!(d[3 * w + 4], 0.0);
        assert!((d[3 * w + 7] - 3.0).abs() < 1e-4);
        assert!((d[0] - (16.0f32 + 9.0).sqrt()).abs() < 1e-4);
        assert!((d[6 * w + 8] - 5.0).abs() < 1e-4);
        let mut two = inside.clone();
        two[0] = true;
        let (_, idx) = nearest_to(&two, w, h);
        assert_eq!(idx[1], 0);
        assert_eq!(idx[6 * w + 8], (3 * w + 4) as u32);
    }
}
