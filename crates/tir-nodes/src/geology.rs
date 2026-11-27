//! Geology nodes: rock structure that erosion then reveals.

use crate::shapes::node;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, ParamValue, Params,
    PinSchema, Registry, Unit, Value,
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

/// Size of the wobble in the layer boundaries, in metres: benches undulate over about this
/// distance, so it reads the same at every resolution.
const WOBBLE_SCALE_M: f32 = 90.0;

/// Most layers a Strata node makes. A 9 km range of 2 m layers is about 4500, so this is far
/// past any real terrain and only stops an infinite or absurd height range from looping.
const MAX_LAYERS: usize = 65_536;

/// Layer boundaries from `lo` upwards, each layer `thickness` × (1 ± variation).
fn boundaries(lo: f32, hi: f32, thickness: f32, variation: f32, seed: u32) -> Vec<f32> {
    let mut b = vec![lo];
    let mut z = lo;
    let mut i = 0u32;
    while z < hi && b.len() < MAX_LAYERS {
        let r = hash01(seed.wrapping_mul(31).wrapping_add(i * 7919));
        z += thickness * (1.0 + (r * 2.0 - 1.0) * variation).max(0.15);
        b.push(z);
        i += 1;
    }
    b
}

/// Strata's layer patterns: random hardness per layer, or hard beds between soft ones.
const PATTERNS: [&str; 2] = ["random", "alternating"];

/// Hard beds between soft ones, counted in pairs from a datum at sea level so the beds stay put
/// when the land changes: pair `k` is soft from k × period, then hard for its last
/// `hard` × (1 ± variation) metres. The layer at height `v`: (index, is it hard).
fn alternating_at(v: f32, soft: f32, hard: f32, variation: f32, seed: u32) -> (i64, bool) {
    let period = soft + hard;
    let k = (v / period).floor();
    let ki = k as i64;
    let hk = hard_bed_thickness(ki, soft, hard, variation, seed);
    let hard_here = v - k * period >= period - hk;
    (2 * ki + hard_here as i64, hard_here)
}

/// Thickness of the hard bed of pair `k` in the alternating pattern.
fn hard_bed_thickness(k: i64, soft: f32, hard: f32, variation: f32, seed: u32) -> f32 {
    let period = soft + hard;
    let r = hash01(
        seed.wrapping_mul(31)
            .wrapping_add((k as u32).wrapping_mul(7919)),
    );
    (hard * (1.0 + (r * 2.0 - 1.0) * variation)).clamp(0.15 * hard, period - 0.15 * soft)
}

/// Half-width, in cells, of the filter a bed boundary is eased over (see [`tent_cdf`]): the
/// hardness changes over about 2.5 cells across the boundary, so a bed edge running at any
/// angle to the grid is a smooth line at its true position, not a staircase of whole cells.
const BED_FILTER_CELLS: f32 = 1.25;

/// Most bed periods (or layer thicknesses) the filter reaches either side: past this, on a
/// face so steep many beds pass through one cell, the share is already their mean.
const MAX_FILTER_SPAN: f32 = 64.0;

/// The share of a tent filter centred on `v` and reaching `r` either side that lies below `x`.
fn tent_cdf(x: f32, v: f32, r: f32) -> f32 {
    let t = ((x - v) / r).clamp(-1.0, 1.0);
    if t < 0.0 {
        0.5 * (1.0 + t) * (1.0 + t)
    } else {
        1.0 - 0.5 * (1.0 - t) * (1.0 - t)
    }
}

/// The share of the tent over `v ± r` that lies in hard beds of the alternating pattern
/// (`r` 0 or not finite: whether `v` itself is in a hard bed).
fn alternating_hard_share(v: f32, r: f32, soft: f32, hard: f32, variation: f32, seed: u32) -> f32 {
    if !(r > 0.0 && r.is_finite() && v.is_finite()) {
        return alternating_at(v, soft, hard, variation, seed).1 as u8 as f32;
    }
    let period = soft + hard;
    let r = r.min(MAX_FILTER_SPAN * period);
    let k0 = ((v - r) / period).floor() as i64;
    let k1 = ((v + r) / period).floor() as i64;
    (k0..=k1)
        .map(|k| {
            let top = (k + 1) as f32 * period;
            let hk = hard_bed_thickness(k, soft, hard, variation, seed);
            tent_cdf(top, v, r) - tent_cdf(top - hk, v, r)
        })
        .sum::<f32>()
        .clamp(0.0, 1.0)
}

/// The rise of `v` over one cell at every cell: the steeper step to a neighbour along x and
/// along y, combined (one-sided, so a crest or a trough still has its footprint).
pub(crate) fn rise_per_cell(v: &[f32], w: usize, h: usize) -> Vec<f32> {
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let c = v[i];
            let step = |j: usize| (v[j] - c).abs();
            let l = if x > 0 { step(i - 1) } else { 0.0 };
            let r = if x + 1 < w { step(i + 1) } else { 0.0 };
            let u = if y > 0 { step(i - w) } else { 0.0 };
            let d = if y + 1 < h { step(i + w) } else { 0.0 };
            l.max(r).hypot(u.max(d))
        })
        .collect()
}

/// The bearing the layers dip towards, clockwise from north (−y, the top of the map). Projects
/// saved on 14 Nov 2026 kept it under `dip_bearing`, measured from +y.
const DIP: &str = "tilt_direction";
const OLD_DIP: &str = "dip_bearing";

fn migrate_strata(old: &Params) -> Params {
    let mut p = old.clone();
    tir_core::migrate::move_bearing(&mut p, OLD_DIP, DIP, 360.0);
    p
}

fn migrate_strata_slider(old: &str) -> Option<tir_core::SliderRename> {
    (old == OLD_DIP).then_some(tir_core::migrate::bearing_slider(DIP, 360.0))
}

node!(
    Strata,
    NodeSchema::new(
        "strata",
        "Strata",
        "Modify",
        "Rock layers of different hardness. Feed the hardness into Thermal Erode or Erosion (with Hard rock steepening) and the hard layers stand as cliffs and ledges while the soft ones slump to scree; the Layer output tells the beds apart for colouring. Wire an Exposure mask to show the layers only where the rock is bare: a scree apron or soil hides them."
    )
    .beginner()
    .synonyms(&["layers", "geology", "sediment", "bedding", "hardness", "stratify", "rock"])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("exposure", DataKind::Mask))
    .output(PinSchema::new("hardness", DataKind::Mask))
    .output(PinSchema::new("layer", DataKind::Mask))
    .migrate(migrate_strata)
    .migrate_slider(migrate_strata_slider)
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
        DIP,
        "Tilt direction",
        "Compass bearing the layers dip towards, clockwise from north at the top of the map (0 north, 90 east, 180 south).",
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
    .param(ParamSchema::seed_with("seed", "Which layers are hard.", 3))
    .param(ParamSchema::enumeration(
        "pattern",
        "Pattern",
        "Random: every layer its own hardness. Alternating: hard beds (cliff formers) between soft ones (slope formers), as in a canyon wall.",
        &PATTERNS,
        0
    ))
    .param(
        ParamSchema::float(
            "hard_thickness",
            "Hard bed thickness",
            "In the alternating pattern, how thick each hard bed is; Layer thickness is then the soft layer between two hard beds.",
            Unit::Metres,
            1.0,
            1000.0,
            15.0
        )
        .log()
        .when("pattern", ParamValue::Enum(PATTERNS[1].into()))
    ),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        // Where the rock shows: 1 bare layers, 0 buried (scree, soil) and one rock throughout.
        let exposure = opt_field(inputs, 1).map(|m| fit(ctx, m));
        let thickness = p_f32(p, "thickness").max(1.0);
        let variation = p_f32(p, "variation");
        let contrast = p_f32(p, "contrast");
        let tilt = p_f32(p, "tilt").to_radians().tan();
        // A bearing from north (−y) turning east (+x): (sin b, −cos b).
        let dir = p_f32(p, DIP).to_radians();
        let (dx, dy) = (dir.sin(), -dir.cos());
        let rough = p_f32(p, "roughness") * thickness;
        let seed = p_seed(p, "seed");
        let alternate = p_str(p, "pattern") == PATTERNS[1];
        let hard_t = p_f32(p, "hard_thickness").max(1.0);
        let (lo, hi) = src.min_max();
        let ext = src.extent;
        let (cx, cy) = (
            ext.origin_m[0] + ext.size_m[0] * 0.5,
            ext.origin_m[1] + ext.size_m[1] * 0.5,
        );
        // Tilt moves the datum across the terrain; allow for that in the boundary range.
        let reach = tilt * (ext.size_m[0].max(ext.size_m[1])) + rough * 2.0;
        let b = if alternate {
            Vec::new()
        } else {
            boundaries(lo - reach, hi + reach, thickness, variation, seed)
        };
        let layer_at = |v: f32| -> usize {
            match b.binary_search_by(|x| x.total_cmp(&v)) {
                Ok(i) => i,
                Err(i) => i.saturating_sub(1),
            }
        };
        let (w, h) = (src.w, src.h);
        let mut hard = Field::new(w, h, ext);
        let mut layer = Field::new(w, h, ext);
        // Each cell's height in the pile of layers.
        let vs: Vec<f32> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let pw = ext.world_at(x, y, w, h);
                let wob = if rough > 0.0 {
                    crate::noise::gradient(pw[0] / WOBBLE_SCALE_M, pw[1] / WOBBLE_SCALE_M, seed ^ 0x51ed) * rough
                } else {
                    0.0
                };
                src.get(x, y) + tilt * ((pw[0] - cx) * dx + (pw[1] - cy) * dy) + wob
            })
            .collect();
        // A cell covers the pile from about `v − rise` to `v + rise`: its hardness is the mean
        // over that span, so a bed's edge eases across the grid at its true place.
        let rise = rise_per_cell(&vs, w as usize, h as usize);
        // Most layers middling; a few very hard (caprock) and a few very soft.
        let random_bias = |li: u32| {
            let r = hash01(seed.wrapping_mul(977).wrapping_add(li.wrapping_mul(2654435761)));
            let bias = (r - 0.5) * 2.0;
            bias.signum() * bias.abs().powf(0.6)
        };
        let random_filtered = |v: f32, r: f32| -> f32 {
            if !(r > 0.0 && r.is_finite() && v.is_finite()) {
                return random_bias(layer_at(v) as u32);
            }
            let r = r.min(MAX_FILTER_SPAN * thickness);
            let mut i = layer_at(v - r);
            let mut sum = 0.0;
            loop {
                let lo = if i == 0 { f32::NEG_INFINITY } else { b[i] };
                let hi = b.get(i + 1).copied().unwrap_or(f32::INFINITY);
                sum += random_bias(i as u32) * (tent_cdf(hi, v, r) - tent_cdf(lo, v, r));
                if hi >= v + r || i + 1 >= b.len() {
                    break sum;
                }
                i += 1;
            }
        };
        let data: Vec<(f32, f32)> = (0..(w * h) as usize)
            .into_par_iter()
            .map(|i| {
                let (v, r) = (vs[i], BED_FILTER_CELLS * rise[i]);
                let shown = exposure.as_ref().map_or(1.0, |m| m.data[i].clamp(0.0, 1.0));
                let (li, bias) = if alternate {
                    let (k, _) = alternating_at(v, thickness, hard_t, variation, seed);
                    let share = alternating_hard_share(v, r, thickness, hard_t, variation, seed);
                    (k as u32, 2.0 * share - 1.0)
                } else {
                    (layer_at(v) as u32, random_filtered(v, r))
                };
                let hv = 0.5 + 0.5 * bias * contrast * shown;
                (hv.clamp(0.0, 1.0), hash01(li.wrapping_mul(7).wrapping_add(seed)))
            })
            .collect();
        for (i, (hv, lv)) in data.into_iter().enumerate() {
            hard.data[i] = hv;
            layer.data[i] = lv;
        }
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
        "Generate",
        "Raises a mask into a flat-topped plateau: a steep caprock cliff on top of a scree apron that runs down to the plain. The classic mesa and butte profile."
    )
    .beginner()
    .synonyms(&["mesa", "butte", "table", "cliff", "escarpment", "apron", "flat top", "caprock"])
    .input(PinSchema::new("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("hardness", DataKind::Mask))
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
        "Slope of the scree apron at the foot of the cliff; it eases out onto the plain.",
        Unit::Degrees,
        5.0,
        60.0,
        30.0
    ))
    .param(ParamSchema::float(
        "cliff_width",
        "Cliff width",
        "Horizontal width of the cliff face, centred on the mask's edge. A tall cliff is widened so its face stays below the Steepest face.",
        Unit::Metres,
        1.0,
        2000.0,
        30.0
    ))
    .param(ParamSchema::float(
        "max_face",
        "Steepest face",
        "The steepest the cliff face may run; a tall cliff is widened to stay under it. Sheer sandstone walls stand near 78°, softer rock nearer 60°.",
        Unit::Degrees,
        45.0,
        MAX_FACE_DEG,
        DEFAULT_FACE_DEG
    ))
    .param(ParamSchema::float(
        "lip",
        "Lip rounding",
        "How much of the cliff face rounds over at its lip and foot. 1 = a soft S-shaped face; lower gives a sheer wall with a crisp edge (0.2 is a fresh caprock).",
        Unit::Ratio,
        0.0,
        1.0,
        1.0
    ))
    .param(ParamSchema::float(
        "toe",
        "Apron toe",
        "How much of the scree apron's drop eases out onto the plain. 1 = the whole apron curves out from the cliff foot; lower gives a straight scree slope at the Apron angle with a short curved toe, like a talus cone.",
        Unit::Ratio,
        0.0,
        1.0,
        1.0
    )),
    |ctx, inputs, p| {
        let m = input_field(inputs, 0, "mask")?;
        let (top, floor) = (p_f32(p, "top"), p_f32(p, "floor"));
        let cliff = p_f32(p, "cliff").clamp(0.0, 1.0);
        let tan_a = p_f32(p, "apron").to_radians().tan().max(1e-3);
        let mpp = m.extent.metres_per_px(m.w);
        let drop = (top - floor).max(0.0);
        let cliff_h = drop * cliff;
        let apron_h = drop - cliff_h;
        // The face is a smoothstep (steepest 1.5 × cliff / width) over the apron's own slope;
        // it never runs steeper than the Steepest face, nor narrower than three cells.
        let max_face = p_f32(p, "max_face").clamp(45.0, MAX_FACE_DEG);
        let room = (max_face.to_radians().tan() - tan_a).max(0.5);
        // The face: a smoothstep (steepest 1.5 × its mean slope), or with a lip under 1 a
        // straight face eased in and out over that share of its width (steepest 1 / (1 − lip/2)).
        let lip = p_f32(p, "lip").clamp(0.0, 1.0);
        let face = Face::new(lip);
        let cw = p_f32(p, "cliff_width")
            .max(3.0 * mpp)
            .max(face.peak * cliff_h / room);
        // The apron is concave: its drop is apron × t(2 − t) over a run `run`, starting at the
        // apron angle halfway down the cliff and easing out level onto the plain. With a toe
        // under 1 it runs straight at the apron angle and eases out over that share of its drop.
        let toe = p_f32(p, "toe").clamp(0.0, 1.0);
        let run = 2.0 * apron_h / tan_a;
        let sd = soft_signed_distance(m, 0.15 * cw / mpp);
        let profile = |s_m: f32| -> (f32, f32) {
            let c = cliff_h * face.at(s_m, cw);
            let a = if toe < 1.0 {
                eased_slope(s_m.max(0.0), apron_h, tan_a, toe)
            } else {
                let t = if run > 0.0 {
                    (s_m / run).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                apron_h * t * (2.0 - t)
            };
            let d = c + a;
            // Caprock: hard through the top and the cliff, soft from the cliff foot down.
            let hard = 0.15
                + 0.85 * (1.0 - smoothstep(0.7 * cliff_h, cliff_h + 0.1 * apron_h, d));
            (top - d, hard)
        };
        let (hs, ks): (Vec<f32>, Vec<f32>) = sd.par_iter().map(|&s| profile(s * mpp)).unzip();
        let field = |data| Field {
            w: m.w,
            h: m.h,
            extent: m.extent,
            data,
        };
        Ok(vec![height(field(hs)), mask(field(ks))])
    }
);

/// The steepest a Plateau cliff face runs by default, degrees.
const DEFAULT_FACE_DEG: f32 = 72.0;
/// The steepest face the Steepest face setting allows: still several cells wide, and no step
/// between neighbours over cell × tan 80° (the audit's one-cell-wall gate).
const MAX_FACE_DEG: f32 = 78.0;

/// A cliff face's profile across its width: 0 at the lip side, 1 at the foot.
struct Face {
    /// Share of the width eased in and out; 1 is the original smoothstep.
    lip: f32,
    /// The steepest slope over the mean slope.
    peak: f32,
}

impl Face {
    fn new(lip: f32) -> Self {
        let peak = if lip >= 1.0 {
            1.5
        } else {
            1.0 / (1.0 - 0.5 * lip)
        };
        Face { lip, peak }
    }

    /// The share of the drop at `s` m from the face's centre line, for a face `w` m wide.
    fn at(&self, s: f32, w: f32) -> f32 {
        if self.lip >= 1.0 {
            return smoothstep(-0.5 * w, 0.5 * w, s);
        }
        let t = (s / w + 0.5).clamp(0.0, 1.0);
        let e = 0.5 * self.lip;
        if e <= 0.0 {
            return t;
        }
        // Straight at slope `self.peak`, eased by a parabola over the first and last `e`.
        let k = self.peak;
        if t < e {
            k * t * t / (2.0 * e)
        } else if t > 1.0 - e {
            1.0 - k * (1.0 - t) * (1.0 - t) / (2.0 * e)
        } else {
            k * (t - 0.5 * e)
        }
    }
}

/// Drop `u` m down a slope that falls `drop` m: straight at `tan` over the first 1 − `toe` of
/// the drop, then eased level (a parabola) over the rest, which takes twice the run.
fn eased_slope(u: f32, drop: f32, tan: f32, toe: f32) -> f32 {
    let l1 = drop * (1.0 - toe) / tan;
    let l2 = 2.0 * drop * toe / tan;
    if u < l1 {
        tan * u
    } else if u < l1 + l2 {
        let v = u - l1;
        drop * (1.0 - toe) + tan * v - tan * v * v / (2.0 * l2)
    } else {
        drop
    }
}

/// Signed distance in cells to the mask's 0.5 contour (negative inside), found to a fraction of
/// a cell: each cell on the edge places the contour by one Newton step along the mask's
/// gradient, every cell measures to its nearest edge cell's contour point, and the result is
/// blurred by `blur_cells` (at least two) so no trace of the grid is left.
fn soft_signed_distance(m: &Field, blur_cells: f32) -> Vec<f32> {
    let (w, h) = (m.w as usize, m.h as usize);
    let ms = crate::util::gaussian_blur(m, 1.0);
    let at = |x: i64, y: i64| ms.get_clamped(x, y);
    let inside: Vec<bool> = ms.data.iter().map(|&v| v >= 0.5).collect();
    let edge: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().any(|&(dx, dy)| {
                let (nx, ny) = (x + dx, y + dy);
                nx >= 0
                    && ny >= 0
                    && (nx as usize) < w
                    && (ny as usize) < h
                    && inside[ny as usize * w + nx as usize] != inside[i]
            })
        })
        .collect();
    if !edge.iter().any(|&e| e) {
        let far = (w + h) as f32;
        let v = if inside.first().copied().unwrap_or(false) {
            -far
        } else {
            far
        };
        return vec![v; w * h];
    }
    // Where the contour crosses near each edge cell, in cell coordinates.
    let point: Vec<[f32; 2]> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            if !edge[i] {
                return [x as f32, y as f32];
            }
            let gx = 0.5 * (at(x + 1, y) - at(x - 1, y));
            let gy = 0.5 * (at(x, y + 1) - at(x, y - 1));
            let g2 = gx * gx + gy * gy;
            let (mut ox, mut oy) = if g2 > 1e-8 {
                let k = (0.5 - ms.data[i]) / g2;
                (k * gx, k * gy)
            } else {
                (0.0, 0.0)
            };
            let len = ox.hypot(oy);
            if len > 1.0 {
                ox /= len;
                oy /= len;
            }
            [x as f32 + ox, y as f32 + oy]
        })
        .collect();
    let (_, idx) = nearest_to(&edge, w, h);
    let sd: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let q = point[idx[i] as usize];
            let d = ((i % w) as f32 - q[0]).hypot((i / w) as f32 - q[1]);
            if inside[i] { -d } else { d }
        })
        .collect();
    let f = Field {
        w: m.w,
        h: m.h,
        extent: m.extent,
        data: sd,
    };
    crate::util::gaussian_blur(&f, blur_cells.max(2.0)).data
}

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
    fn an_endless_or_not_a_number_height_cannot_hang_or_panic_strata() {
        // An endless range stops at the layer cap.
        assert!(boundaries(0.0, f32::INFINITY, 2.0, 0.0, 1).len() <= MAX_LAYERS);
        let cancel = tir_core::CancelToken::new();
        let extent = tir_core::Extent::square(1000.0);
        let ctx = CookCtx {
            w: 8,
            h: 8,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut src = Field::from_fn(8, 8, extent, |x, y| (x + y) as f32 * 10.0);
        src.data[9] = f32::NAN;
        let input = [Some(height(src))];
        let out = Strata
            .cook(&ctx, &input, &Strata.schema().default_params())
            .unwrap();
        assert_eq!(out.len(), 2);
    }

    /// The alternating pattern: hard beds of the set thickness between soft layers, fixed in
    /// height (anchored at sea level), and the hardness is two-valued.
    #[test]
    fn alternating_strata_give_hard_beds_between_soft_layers() {
        let (soft, hard) = (30.0, 10.0);
        // Exact without variation: hard for the last 10 m of every 40 m.
        for z in [-75.0f32, -45.0, 5.0, 29.0, 31.0, 39.5, 41.0, 395.0] {
            let want = (z - (z / 40.0).floor() * 40.0) >= 30.0;
            assert_eq!(alternating_at(z, soft, hard, 0.0, 3).1, want, "at {z} m");
        }
        // Through a ramp the hardness output alternates between two values.
        let cancel = tir_core::CancelToken::new();
        let extent = tir_core::Extent::square(400.0);
        let ctx = CookCtx {
            w: 64,
            h: 8,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let ramp = Field::from_fn(64, 8, extent, |x, _| x as f32 * 5.0);
        let mut p = Strata.schema().default_params();
        p.insert("pattern".into(), ParamValue::Enum("alternating".into()));
        p.insert("thickness".into(), ParamValue::Float(soft));
        p.insert("hard_thickness".into(), ParamValue::Float(hard));
        p.insert("variation".into(), ParamValue::Float(0.0));
        p.insert("roughness".into(), ParamValue::Float(0.0));
        p.insert("contrast".into(), ParamValue::Float(1.0));
        let out = Strata.cook(&ctx, &[Some(height(ramp)), None], &p).unwrap();
        let k = out[0].field().unwrap();
        let row: Vec<f32> = (0..64).map(|x| k.get(x, 0)).collect();
        // Soft between the beds, the two-cell beds hard, eased only across a boundary.
        assert!(row.iter().all(|v| (0.0..=1.0).contains(v)), "{row:?}");
        assert!(row.iter().filter(|&&v| v == 0.0).count() >= 16, "{row:?}");
        assert!(row.iter().fold(0.0f32, |m, &v| m.max(v)) > 0.9, "{row:?}");
        let hard_cells: f32 = row.iter().sum();
        // 320 m of ramp: a quarter of it in hard beds.
        assert!(
            (12.0..=20.0).contains(&hard_cells),
            "{hard_cells} hard cells"
        );
        let switches = row
            .windows(2)
            .filter(|w| (w[0] >= 0.25) != (w[1] >= 0.25))
            .count();
        assert!(switches >= 14, "only {switches} bed boundaries");
    }

    /// A bed's edge is band-limited to the grid: where beds cross the grid at 27° or 45°, the
    /// hardness's half-way contour runs within a third of a cell of the true boundary, and no
    /// cell along it stands out as a tooth. Per-cell hardness put it on whole cells: a
    /// staircase whose steps hard-rock steepening turned into a row of teeth along every
    /// cliff band.
    #[test]
    fn a_bed_edge_at_any_angle_to_the_grid_is_a_straight_line() {
        let n = 160u32;
        let cancel = tir_core::CancelToken::new();
        let extent = tir_core::Extent::square(n as f32 - 1.0);
        let ctx = CookCtx {
            w: n,
            h: n,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = Strata.schema().default_params();
        p.insert("pattern".into(), ParamValue::Enum("alternating".into()));
        for (k, v) in [
            ("thickness", 30.0),
            ("hard_thickness", 10.0),
            ("variation", 0.0),
            ("roughness", 0.0),
            ("contrast", 1.0),
        ] {
            p.insert(k.into(), ParamValue::Float(v));
        }
        for deg in [27.0f32, 45.0] {
            // Ground rising 0.4 m per cell along `nrm`; the soft-to-hard boundary at 30 m.
            let nrm = [deg.to_radians().cos(), deg.to_radians().sin()];
            let o = [40.0f32, 40.0];
            let ground = Field::from_fn(n, n, extent, |x, y| {
                30.0 + 0.4 * ((x as f32 - o[0]) * nrm[0] + (y as f32 - o[1]) * nrm[1])
            });
            let out = Strata
                .cook(&ctx, &[Some(height(ground)), None], &p)
                .unwrap();
            let k = out[0].field().unwrap();
            let offs = crate::relief_metrics::edge_offsets(k, 0.5, o, nrm, 6.0);
            assert!(offs.len() > 60, "{deg}°: only {} crossings", offs.len());
            let worst = offs.iter().fold(0.0f32, |m, d| m.max(d.abs()));
            assert!(worst < 1.0 / 3.0, "{deg}°: the edge wanders {worst} cells");
            // Of the bed's full step (0 to 1); a staircase stands out by up to half of it.
            let tooth = crate::relief_metrics::edge_tooth(k, o, nrm, 4.0);
            assert!(tooth < 0.2, "{deg}°: teeth {tooth} high along the edge");
        }
    }

    /// Alternating beds on a gentle ramp, tilted 8°; `set` on top of that.
    fn tilted(set: &[(&str, f32)]) -> (Params, Field, Vec<Value>) {
        let cancel = tir_core::CancelToken::new();
        let extent = tir_core::Extent::square(2000.0);
        let ctx = CookCtx {
            w: 48,
            h: 48,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let ramp = Field::from_fn(48, 48, extent, |x, y| (x + 2 * y) as f32 * 3.0);
        let mut p = Params::new();
        p.insert("pattern".into(), ParamValue::Enum("alternating".into()));
        p.insert("tilt".into(), ParamValue::Float(8.0));
        p.insert("variation".into(), ParamValue::Float(0.0));
        p.insert("roughness".into(), ParamValue::Float(0.0));
        for (k, v) in set {
            p.insert((*k).into(), ParamValue::Float(*v));
        }
        let n = Strata.schema().normalise_params(&p);
        let out = Strata
            .cook(&ctx, &[Some(height(ramp.clone())), None], &n)
            .unwrap();
        (p, ramp, out)
    }

    /// Strata as it cooked before 14 Nov 2026: the dip a bearing `d` from −y.
    fn old_hardness(ramp: &Field, d: f32) -> Vec<f32> {
        let p = Strata.schema().default_params();
        let tilt = 8f32.to_radians().tan();
        let dir = d.to_radians();
        let (dx, dy) = (dir.sin(), -dir.cos());
        let (soft, hard) = (p_f32(&p, "thickness"), p_f32(&p, "hard_thickness"));
        let contrast = p_f32(&p, "contrast");
        let ext = ramp.extent;
        let (cx, cy) = (
            ext.origin_m[0] + ext.size_m[0] * 0.5,
            ext.origin_m[1] + ext.size_m[1] * 0.5,
        );
        let vs: Vec<f32> = (0..ramp.w * ramp.h)
            .map(|i| {
                let (x, y) = (i % ramp.w, i / ramp.w);
                let pw = ext.world_at(x, y, ramp.w, ramp.h);
                ramp.get(x, y) + tilt * ((pw[0] - cx) * dx + (pw[1] - cy) * dy) + 0.0
            })
            .collect();
        let rise = rise_per_cell(&vs, ramp.w as usize, ramp.h as usize);
        vs.iter()
            .zip(&rise)
            .map(|(&v, &r)| {
                let share = alternating_hard_share(
                    v,
                    BED_FILTER_CELLS * r,
                    soft,
                    hard,
                    0.0,
                    p_seed(&p, "seed"),
                );
                (0.5 + 0.5 * (2.0 * share - 1.0) * contrast * 1.0).clamp(0.0, 1.0)
            })
            .collect()
    }

    #[test]
    fn projects_saved_by_each_older_tir_cook_the_same_and_convert_once() {
        // Before 14 Nov 2026 the dip was saved from −y under `tilt_direction` (as now); on
        // 14 Nov from +y under `dip_bearing`.
        for d in [
            None,
            Some(0.0),
            Some(30.0),
            Some(90.0),
            Some(180.0),
            Some(225.0),
            Some(301.25),
            Some(359.0),
        ] {
            for (key, v) in [
                (DIP, d),
                (
                    OLD_DIP,
                    d.map(|d| tir_core::migrate::flip_bearing(d, 360.0)),
                ),
            ] {
                let set: Vec<(&str, f32)> = v.map(|v| (key, v)).into_iter().collect();
                let (p, ramp, out) = tilted(&set);
                let once = Strata.schema().migrate_params(&p);
                assert_eq!(Strata.schema().migrate_params(&once), once, "{d:?}");
                assert!(!once.contains_key(OLD_DIP));
                let got = &out[0].field().unwrap().data;
                let want = old_hardness(&ramp, d.unwrap_or(0.0));
                assert!(
                    got.iter()
                        .zip(&want)
                        .all(|(a, b)| a.to_bits() == b.to_bits()),
                    "{key} {d:?} differs"
                );
            }
        }
        let r = Strata.schema().migrate_slider_for(OLD_DIP).unwrap();
        assert_eq!((r.param, r.range(0.0, 360.0)), (DIP, (0.0, 360.0)));
    }

    /// Tilt direction is a bearing from north (−y, the top of the map) turning east. Beds that dip
    /// towards a bearing lie lower in that direction, so level ground there cuts the beds that
    /// lie higher in the pile: the same beds as level beds under ground rising that way.
    #[test]
    fn layers_dip_towards_the_bearing_from_north() {
        let beds = |tilt_deg: f32, bearing: f32, ground: &(dyn Fn([f32; 2]) -> f32 + Sync)| {
            let cancel = tir_core::CancelToken::new();
            let extent = tir_core::Extent::square(2000.0);
            let ctx = CookCtx {
                w: 32,
                h: 32,
                extent,
                cancel: &cancel,
                backend: None,
                project_dir: None,
            };
            let mut p = Strata.schema().default_params();
            p.insert("pattern".into(), ParamValue::Enum("alternating".into()));
            p.insert("tilt".into(), ParamValue::Float(tilt_deg));
            p.insert(DIP.into(), ParamValue::Float(bearing));
            p.insert("roughness".into(), ParamValue::Float(0.0));
            p.insert("variation".into(), ParamValue::Float(0.0));
            let land = Field::from_fn(32, 32, extent, |x, y| ground(extent.world_at(x, y, 32, 32)));
            let out = Strata.cook(&ctx, &[Some(height(land)), None], &p).unwrap();
            out[1].field().unwrap().data.clone()
        };
        let c = 1000.0 + tir_core::Extent::square(2000.0).origin_m[1];
        let rise = 10f32.to_radians().tan();
        let level = |_: [f32; 2]| 0.0;
        let north_up = |pw: [f32; 2]| rise * (c - pw[1]);
        let east_up = |pw: [f32; 2]| rise * (pw[0] - c);
        // Rounding in the turned plane may move a boundary across the odd cell.
        let differ = |a: &[f32], b: &[f32]| a.iter().zip(b).filter(|(x, y)| x != y).count();
        let a = beds(10.0, 0.0, &level);
        assert!(differ(&a, &beds(0.0, 0.0, &north_up)) <= 2, "dipping north");
        assert!(differ(&a, &beds(0.0, 0.0, &east_up)) > 100);
        let b = beds(10.0, 90.0, &level);
        assert!(differ(&b, &beds(0.0, 0.0, &east_up)) <= 2, "dipping east");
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

    use crate::relief_metrics::{axis_lock, max_step, pct_steeper_than};
    use tir_core::{CancelToken, Extent, ParamValue};

    const PLATEAU_N: u32 = 384;
    const PLATEAU_SIZE: f32 = 6000.0;

    /// Plateau on a hard 0/1 `inside` mask with the given top, floor and cliff share.
    fn plateau(
        inside: impl Fn(f32, f32) -> bool + Sync,
        top: f32,
        floor: f32,
        cliff: f32,
    ) -> Vec<Value> {
        let extent = Extent::square(PLATEAU_SIZE);
        let m = Field::from_fn(PLATEAU_N, PLATEAU_N, extent, |x, y| {
            let p = extent.world_at(x, y, PLATEAU_N, PLATEAU_N);
            if inside(p[0], p[1]) { 1.0 } else { 0.0 }
        });
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: PLATEAU_N,
            h: PLATEAU_N,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = Plateau.schema().default_params();
        p.insert("top".into(), ParamValue::Float(top));
        p.insert("floor".into(), ParamValue::Float(floor));
        p.insert("cliff".into(), ParamValue::Float(cliff));
        Plateau.cook(&ctx, &[Some(mask(m))], &p).unwrap()
    }

    fn ellipse(deg: f32) -> impl Fn(f32, f32) -> bool + Sync {
        let (s, c) = deg.to_radians().sin_cos();
        move |x: f32, y: f32| {
            let (dx, dy) = (x - 3000.0, y - 3000.0);
            let (u, v) = (dx * c + dy * s, -dx * s + dy * c);
            (u / 1800.0).powi(2) + (v / 1000.0).powi(2) <= 1.0
        }
    }

    /// The audit gates for designed cliffs: at most 1% of cells over 75° and no step between
    /// neighbours over cell × tan 80°, whichever way the mesa lies, for a low mesa and a tall
    /// table mountain. The old Plateau dropped the whole cliff in one cell.
    #[test]
    fn plateau_cliffs_are_never_one_cell_walls_at_any_angle() {
        let cell = PLATEAU_SIZE / PLATEAU_N as f32;
        for (top, floor, cliff) in [(400.0, 100.0, 0.35), (1250.0, 250.0, 0.7)] {
            for deg in [0.0, 22.5, 45.0] {
                let out = plateau(ellipse(deg), top, floor, cliff);
                let f = out[0].field().unwrap();
                let steep = pct_steeper_than(f, 75.0);
                let step = max_step(f);
                assert!(steep <= 1.0, "{top}/{cliff} at {deg}°: {steep}% over 75°");
                assert!(
                    step <= cell * 80f32.to_radians().tan(),
                    "{top}/{cliff} at {deg}°: a {step} m step in a {cell} m cell"
                );
                let (lo, hi) = f.min_max();
                assert!(
                    (hi - top).abs() < 1.0 && (lo - floor).abs() < 1.0,
                    "{lo}..{hi}"
                );
            }
        }
    }

    /// Steepest face: raised to its limit, a tall cliff stands steeper than the default 72°
    /// (sheer sandstone walls) but still never drops in one cell; left alone it is unchanged.
    #[test]
    fn steepest_face_makes_sheer_walls_that_are_still_several_cells_wide() {
        let cell = PLATEAU_SIZE / PLATEAU_N as f32;
        let cook = |face: Option<f32>| {
            let extent = Extent::square(PLATEAU_SIZE);
            let m = Field::from_fn(PLATEAU_N, PLATEAU_N, extent, |x, y| {
                let p = extent.world_at(x, y, PLATEAU_N, PLATEAU_N);
                if (p[0] - 3000.0).hypot(p[1] - 3000.0) <= 1500.0 {
                    1.0
                } else {
                    0.0
                }
            });
            let cancel = CancelToken::new();
            let ctx = CookCtx {
                w: PLATEAU_N,
                h: PLATEAU_N,
                extent,
                cancel: &cancel,
                backend: None,
                project_dir: None,
            };
            let mut p = Plateau.schema().default_params();
            for (k, v) in [
                ("top", 1250.0),
                ("floor", 250.0),
                ("cliff", 0.7),
                ("lip", 0.1),
            ] {
                p.insert(k.into(), ParamValue::Float(v));
            }
            if let Some(f) = face {
                p.insert("max_face".into(), ParamValue::Float(f));
            }
            Plateau.cook(&ctx, &[Some(mask(m))], &p).unwrap()[0]
                .field()
                .unwrap()
                .as_ref()
                .clone()
        };
        let default = cook(None);
        assert_eq!(default.data, cook(Some(72.0)).data);
        let sheer = cook(Some(78.0));
        assert!(pct_steeper_than(&sheer, 74.0) > pct_steeper_than(&default, 74.0));
        assert!(pct_steeper_than(&default, 74.0) == 0.0);
        let step = max_step(&sheer);
        assert!(
            step <= cell * 80f32.to_radians().tan(),
            "a {step} m step in a {cell} m cell"
        );
    }

    /// A round mask gives a round mesa: the mid-cliff contour is a circle to a fraction of a
    /// cell (no staircase from thresholding the mask at 0.5).
    #[test]
    fn a_round_mask_gives_a_round_mesa() {
        let out = plateau(
            |x, y| (x - 3000.0).hypot(y - 3000.0) <= 1500.0,
            400.0,
            100.0,
            0.35,
        );
        let f = out[0].field().unwrap();
        let level = 400.0 - 0.5 * 300.0 * 0.35;
        let radii: Vec<f32> = (0..72)
            .map(|k| {
                let a = (k as f32 * 5.0).to_radians();
                let at = |r: f32| f.sample_world(3000.0 + r * a.cos(), 3000.0 + r * a.sin());
                let (mut lo, mut hi) = (500.0f32, 2500.0f32);
                for _ in 0..40 {
                    let mid = 0.5 * (lo + hi);
                    if at(mid) > level {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                0.5 * (lo + hi)
            })
            .collect();
        let mean = radii.iter().sum::<f32>() / radii.len() as f32;
        let spread = radii.iter().fold(0.0f32, |m, r| m.max((r - mean).abs()));
        let cell = PLATEAU_SIZE / PLATEAU_N as f32;
        assert!(
            spread <= 0.35 * cell,
            "contour wanders {spread} m about {mean} m"
        );
        // Not locked to the grid: a round mesa's slopes face every way alike.
        let lock = axis_lock(f, 40.0);
        assert!(lock <= 1.15, "axis-lock {lock}");
    }

    /// With a crisp lip and a short toe the butte is a sheer wall over a straight talus slope:
    /// most of the wall within a few degrees of 72°, the apron near its angle for most of its
    /// run, and still no cell over the audit limits.
    #[test]
    fn a_crisp_lip_and_short_toe_give_a_wall_over_a_straight_talus() {
        let extent = Extent::square(PLATEAU_SIZE);
        let m = Field::from_fn(PLATEAU_N, PLATEAU_N, extent, |x, y| {
            let p = extent.world_at(x, y, PLATEAU_N, PLATEAU_N);
            if (p[0] - 3000.0).hypot(p[1] - 3000.0) <= 1200.0 {
                1.0
            } else {
                0.0
            }
        });
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: PLATEAU_N,
            h: PLATEAU_N,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = Plateau.schema().default_params();
        for (k, v) in [
            ("top", 500.0),
            ("floor", 100.0),
            ("cliff", 0.5),
            ("apron", 33.0),
        ] {
            p.insert(k.into(), ParamValue::Float(v));
        }
        let soft = Plateau.cook(&ctx, &[Some(mask(m.clone()))], &p).unwrap();
        p.insert("lip".into(), ParamValue::Float(0.2));
        p.insert("toe".into(), ParamValue::Float(0.25));
        let crisp = Plateau.cook(&ctx, &[Some(mask(m))], &p).unwrap();
        let (fs, fc) = (soft[0].field().unwrap(), crisp[0].field().unwrap());
        let cell = PLATEAU_SIZE / PLATEAU_N as f32;
        assert!(pct_steeper_than(fc, 75.0) <= 1.0);
        assert!(max_step(fc) <= cell * 80f32.to_radians().tan());
        // A profile outwards along x every 5 m: slope angles.
        let angles = |f: &Field| -> Vec<f32> {
            (0..300)
                .map(|k| {
                    let x = 3000.0 + 1000.0 + k as f32 * 5.0;
                    let d = f.sample_world(x, 3000.0) - f.sample_world(x + 5.0, 3000.0);
                    (d / 5.0).atan().to_degrees()
                })
                .collect()
        };
        let (a_soft, a_crisp) = (angles(fs), angles(fc));
        let wall = |a: &[f32]| a.iter().filter(|&&d| d > 60.0).count();
        assert!(
            wall(&a_crisp) * 5 < wall(&a_soft) * 6 + 5 && wall(&a_crisp) >= 6,
            "wall {} m crisp, {} m soft",
            5 * wall(&a_crisp),
            5 * wall(&a_soft)
        );
        // The crisp face is narrower for the same drop: fewer metres between 45° and 60°.
        let shoulder = |a: &[f32]| a.iter().filter(|&&d| (40.0..60.0).contains(&d)).count();
        assert!(
            shoulder(&a_crisp) < shoulder(&a_soft),
            "shoulder {} crisp, {} soft",
            shoulder(&a_crisp),
            shoulder(&a_soft)
        );
        // Talus: more of the apron within 28..36° than on the concave default.
        let talus = |a: &[f32]| a.iter().filter(|&&d| (28.0..36.0).contains(&d)).count();
        assert!(
            talus(&a_crisp) > 2 * talus(&a_soft),
            "talus run {} m crisp, {} m soft",
            5 * talus(&a_crisp),
            5 * talus(&a_soft)
        );
    }

    #[test]
    fn the_face_and_slope_profiles_run_from_zero_to_one() {
        for lip in [0.0, 0.2, 0.6, 1.0] {
            let f = Face::new(lip);
            assert!(f.at(-100.0, 50.0).abs() < 1e-6 && (f.at(100.0, 50.0) - 1.0).abs() < 1e-6);
            let v: Vec<f32> = (0..=100).map(|k| f.at(k as f32 - 50.0, 80.0)).collect();
            assert!(v.windows(2).all(|w| w[1] >= w[0] - 1e-6), "lip {lip}");
            // The steepest step matches `peak` times the mean.
            let steep = v.windows(2).map(|w| w[1] - w[0]).fold(0.0f32, f32::max) * 80.0;
            assert!(steep <= f.peak * 1.01, "lip {lip}: {steep} over {}", f.peak);
        }
        for toe in [0.0, 0.25, 1.0] {
            assert!((eased_slope(1e6, 100.0, 0.65, toe) - 100.0).abs() < 1e-3);
            assert!((eased_slope(1.0, 100.0, 0.65, toe) - 0.65).abs() < 0.01);
        }
    }

    /// Below the cliff the apron is concave, steepest at the cliff foot and easing out onto
    /// the plain, and the caprock output is hard on the mesa and soft on the apron.
    #[test]
    fn the_apron_is_concave_and_the_caprock_is_hard() {
        let out = plateau(
            |x, y| (x - 3000.0).hypot(y - 3000.0) <= 1200.0,
            400.0,
            100.0,
            0.35,
        );
        let f = out[0].field().unwrap();
        let hard = out[1].field().unwrap();
        assert!(matches!(out[1], Value::Mask(_)));
        assert!(hard.data.iter().all(|v| (0.0..=1.0).contains(v)));
        // A profile outwards along the x axis, every 10 m.
        let prof: Vec<f32> = (0..250)
            .map(|k| f.sample_world(3000.0 + 1000.0 + k as f32 * 10.0, 3000.0))
            .collect();
        assert!(
            prof.windows(2).all(|p| p[1] <= p[0] + 1e-3),
            "falls monotonically"
        );
        // Where the apron runs (below the cliff foot, above the plain), slopes ease outwards.
        let foot = 400.0 - 300.0 * 0.35;
        let apron: Vec<f32> = prof
            .windows(2)
            .filter(|p| p[0] < foot - 15.0 && p[1] > 100.0 + 15.0)
            .map(|p| p[0] - p[1])
            .collect();
        assert!(apron.len() > 8, "apron too short: {}", apron.len());
        let (first, last) = (apron[1], apron[apron.len() - 2]);
        assert!(
            first > 1.5 * last,
            "not concave: {first} then {last} m per 10 m"
        );
        assert!(hard.sample_world(3000.0, 3000.0) > 0.9);
        let apron_x = prof.iter().position(|&z| z < foot - 40.0).unwrap();
        assert!(hard.sample_world(4000.0 + apron_x as f32 * 10.0, 3000.0) < 0.35);
    }
}
