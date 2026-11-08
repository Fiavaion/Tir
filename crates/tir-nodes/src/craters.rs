//! Crater Field: a surface peppered with impact craters of every size, as an airless world keeps
//! them.
//!
//! Sizes follow a power law: the number of craters at least `D` across falls as `D^-b` (Size
//! falloff `b`, about 2 on old, crater-saturated surfaces), so there are many small craters and
//! few big ones. Craters are placed per size class (each class spans a factor of two in
//! diameter) on a grid anchored to world position, a Poisson count with mean one in each grid
//! cell sized so its class has one crater per cell on average, with position, diameter and age
//! drawn from a hash of the cell, the class and the seed. Nothing depends on the tile, the
//! resolution's thread split or the map's extent: the same world point always gets the same
//! craters.
//!
//! Each crater is the Crater node's own profile (rim cliff over scree, flat floor, central peak
//! and terraces once it is large enough to be complex) with an ejecta blanket thinning as d⁻³.
//! It takes an age `t` between now and the Surface age `T`; soil creep since then (topographic
//! diffusion, κ about 5.5 m² per million years on the Moon, Fassett and Thomson 2014) has
//! softened it by a Gaussian of width √(2κt). A crater softened past about its own radius has
//! crept away, and the craters of that size seen today are the ones made since: the population
//! is in equilibrium, every state from crisp to a faint dimple equally common. So a crater of
//! radius `R` is softened by `min(√(2κT) / R, GONE) · √(t / T)` radii: on an old surface the
//! small craters run from fresh to ghostly while the big ones keep their rims. The Crater
//! spacing counts the craters you can see. Craters are drawn oldest first: a younger crater
//! erases most of what stood inside its rim and lays its own bowl and ejecta over the older
//! ones, so the young overprint the old.
//!
//! Craters with a radius under about one cell are left out (they would only alias), so a
//! coarse preview shows fewer of the smallest craters than a fine build.

use crate::shapes::{CraterShape, node};
use crate::util::*;
use tir_core::hash::{hash_u32, hash2};
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub const CRATER_FIELD: &str = "crater_field";

pub fn register(r: &mut Registry) {
    r.register(CraterField);
}

/// Topographic diffusivity of lunar regolith, m² per year (about 5.5 m² per million years).
const KAPPA_M2_PER_YEAR: f32 = 5.5e-6;
/// A fresh simple crater is about a fifth as deep as it is wide...
const DEPTH_PER_D: f32 = 0.2;
/// ...and its rim stands about 4% of its width above the plain.
const RIM_PER_D: f32 = 0.04;
/// Share of a fresh simple crater's rim-to-floor drop that is the rim cliff.
const WALL_SHARE: f32 = 0.35;
/// Angle of the scree under the rim cliff.
const SCREE_DEG: f32 = 32.0;
/// Ejecta thickness at the rim as a share of the rim height.
const EJECTA_PER_RIM: f32 = 0.5;
/// Craters wider than this are complex (flat floor, central peak, terraces); fully by twice it.
/// About the lunar transition diameter.
const COMPLEX_FROM_M: f32 = 15_000.0;
/// A crater's profile reaches this many radii out (the ejecta ends by 2.8).
const REACH: f32 = 3.0;
/// Samples in a crater's radial profile.
const LUT_N: usize = 256;
/// Share of the older relief inside its rim that a new crater erases.
const ERASE: f32 = 0.85;
/// The softest a crater gets, in radii: by then it has crept away to a faint dimple.
const GONE_AT: f32 = 1.0;
/// Size classes are at most this many (a factor of two each).
const MAX_CLASSES: u32 = 40;
/// Craters in one grid cell are at most this many (Poisson with mean one).
const MAX_PER_CELL: u32 = 6;

/// One impact: where, how wide (m) and how long ago (years).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Impact {
    pub pos: [f32; 2],
    pub diameter: f32,
    pub age: f32,
    /// Size class, grid cell and index in the cell: what the crater's own seed comes from, and
    /// the tie-break when two craters are the same age.
    key: (u32, i32, i32, u32),
}

/// The crater population a Crater Field draws from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Population {
    /// Smallest and largest diameters (m).
    pub min_d: f32,
    pub max_d: f32,
    /// Mean distance between neighbouring craters of the smallest size (m): there are
    /// 1 / spacing² craters per square metre at least `min_d` across.
    pub spacing: f32,
    /// Exponent of the cumulative size-frequency distribution, N(≥D) ∝ D^-slope.
    pub slope: f32,
    /// Surface age (years): craters are uniformly between 0 and this old.
    pub age: f32,
    pub seed: u32,
}

impl Population {
    /// Craters per square metre at least `d` across.
    pub fn cumulative(&self, d: f32) -> f32 {
        (self.spacing * self.spacing).recip() * (d / self.min_d).powf(-self.slope)
    }

    /// Every crater whose reach overlaps the world box `[x0, y0, x1, y1]` and whose size class
    /// reaches `smallest` (m) across, oldest first.
    pub fn impacts(&self, region: [f32; 4], smallest: f32) -> Vec<Impact> {
        let mut out = Vec::new();
        let (b, max_d) = (self.slope, self.max_d.max(self.min_d));
        let mut lo = self.min_d;
        let mut k = 0u32;
        while lo < max_d * 0.9999 && k < MAX_CLASSES {
            let hi = (lo * 2.0).min(max_d);
            let n = self.cumulative(lo) - self.cumulative(hi);
            if hi >= smallest && n > 0.0 {
                // One crater per cell on average.
                let cell = n.recip().sqrt();
                let margin = REACH * 0.65 * hi;
                let ix0 = ((region[0] - margin) / cell).floor() as i32;
                let ix1 = ((region[2] + margin) / cell).floor() as i32;
                let iy0 = ((region[1] - margin) / cell).floor() as i32;
                let iy1 = ((region[3] + margin) / cell).floor() as i32;
                let class_seed =
                    self.seed.wrapping_mul(0x9e37_79b9) ^ (k + 1).wrapping_mul(0x85eb_ca6b);
                let (a, z) = (lo.powf(-b), hi.powf(-b));
                for iy in iy0..=iy1 {
                    for ix in ix0..=ix1 {
                        let count = poisson_one(hash2(ix, iy, class_seed ^ 0x51ed));
                        for j in 0..count {
                            let s = class_seed ^ (j + 1).wrapping_mul(0xc2b2_ae35);
                            let u = |salt: u32| hash2(ix, iy, s ^ salt);
                            out.push(Impact {
                                pos: [(ix as f32 + u(0x11)) * cell, (iy as f32 + u(0x12)) * cell],
                                // Inverse of the truncated power law within the class.
                                diameter: (a - u(0x13) * (a - z)).powf(-1.0 / b),
                                age: self.age * u(0x14),
                                key: (k, ix, iy, j),
                            });
                        }
                    }
                }
            }
            lo = hi;
            k += 1;
        }
        // Oldest first, so younger craters are laid over older ones.
        out.sort_by(|p, q| q.age.total_cmp(&p.age).then(p.key.cmp(&q.key)));
        out
    }
}

/// A Poisson count with mean one, from a uniform `u` in 0..1.
fn poisson_one(u: f32) -> u32 {
    let mut p = (-1.0f32).exp();
    let mut cdf = p;
    let mut n = 0;
    while u > cdf && n < MAX_PER_CELL {
        n += 1;
        p /= n as f32;
        cdf += p;
    }
    n
}

/// One crater ready to lay on the map: its shape (for the rim's wobble), its softened radial
/// profiles and how fresh it still is.
struct Stamp {
    shape: CraterShape,
    centre: [f32; 2],
    /// Height without ejecta, ejecta thickness, and rock hardness, `reach` radii out.
    body: Vec<f32>,
    ejecta: Vec<f32>,
    hard: Vec<f32>,
    reach: f32,
    /// Softening width over the radius.
    soft: f32,
    /// 1 for a fresh crater, 0 once soil creep has rounded it off.
    fresh: f32,
    hummocks: crate::noise::Fractal,
}

impl Stamp {
    fn new(imp: &Impact, pop: &Population, variation: f32) -> Stamp {
        let d = imp.diameter;
        let (k, ix, iy, j) = imp.key;
        let own = hash_u32(pop.seed ^ hash_u32(k ^ hash_u32(ix as u32 ^ hash_u32(iy as u32 ^ j))));
        let c = smoothstep(COMPLEX_FROM_M, 2.0 * COMPLEX_FROM_M, d);
        let depth = d * DEPTH_PER_D * (1.0 - 0.5 * c);
        let rim = d * RIM_PER_D;
        let shape = CraterShape::new(depth, rim, 0.5 * d, imp.pos, variation, c, own).with_wall(
            (depth + rim) * WALL_SHARE * (1.0 - c),
            SCREE_DEG,
            0.0,
            0.01 * d,
            own,
        );
        let r = shape.radius;
        let lifetime = ((2.0 * KAPPA_M2_PER_YEAR * pop.age).sqrt() / r).min(GONE_AT);
        let soft = if pop.age > 0.0 {
            lifetime * (imp.age / pop.age).clamp(0.0, 1.0).sqrt()
        } else {
            0.0
        };
        let reach = REACH + 2.0 * soft;
        let step = reach / (LUT_N - 1) as f32;
        let at = |i: usize| i as f32 * step;
        let mut body: Vec<f32> = (0..LUT_N).map(|i| shape.radial(at(i), r, 1.0)).collect();
        let mut hard: Vec<f32> = (0..LUT_N)
            .map(|i| shape.hardness_radial(at(i), r, 1.0))
            .collect();
        // The ejecta blanket: thickest at the rim, thinning as d⁻³ (McGetchin et al. 1973) to
        // nothing by 2.8 radii, eased in over the top of the wall.
        let thick = EJECTA_PER_RIM * rim;
        let mut ejecta: Vec<f32> = (0..LUT_N)
            .map(|i| {
                let d = at(i);
                thick
                    * smoothstep(0.92, 1.0, d)
                    * d.max(1.0).powi(-3)
                    * (1.0 - smoothstep(2.0, 2.8, d))
            })
            .collect();
        let sigma = soft / step;
        for v in [&mut body, &mut hard, &mut ejecta] {
            blur_radial(v, sigma);
        }
        Stamp {
            shape,
            centre: imp.pos,
            body,
            ejecta,
            hard,
            reach,
            soft,
            fresh: 1.0 - smoothstep(0.0, 0.6, soft),
            hummocks: crate::noise::Fractal {
                octaves: 3,
                lacunarity: 2.0,
                gain: 0.5,
                seed: own ^ 0x6a3c_e7a1,
            },
        }
    }

    fn lut(&self, v: &[f32], d: f32) -> f32 {
        let t = (d / self.reach).clamp(0.0, 1.0) * (LUT_N - 1) as f32;
        let i = (t as usize).min(LUT_N - 2);
        let f = t - i as f32;
        v[i] + (v[i + 1] - v[i]) * f
    }
}

/// Soften a radial profile by about a Gaussian `sigma` samples wide (three box blurs, so the
/// cost does not grow with the width): mirrored through the centre, zero past the end (the
/// profile has died away there).
fn blur_radial(v: &mut [f32], sigma: f32) {
    if sigma < 0.3 {
        return;
    }
    // Three boxes of half-width r have the variance of a Gaussian of sigma when
    // 3 · ((2r + 1)² - 1) / 12 = sigma².
    let r = ((((4.0 * sigma * sigma + 1.0).sqrt()) - 1.0) * 0.5)
        .round()
        .max(1.0) as usize;
    let n = v.len();
    let mut ext = vec![0.0f32; n + 2 * r];
    let mut sums = vec![0.0f32; n + 2 * r + 1];
    for _ in 0..3 {
        for (k, e) in ext.iter_mut().enumerate() {
            let j = k as i64 - r as i64;
            *e = if j < 0 {
                v[((-j) as usize).min(n - 1)]
            } else if (j as usize) < n {
                v[j as usize]
            } else {
                0.0
            };
        }
        for (k, e) in ext.iter().enumerate() {
            sums[k + 1] = sums[k] + e;
        }
        let width = (2 * r + 1) as f32;
        for (i, o) in v.iter_mut().enumerate() {
            *o = (sums[i + 2 * r + 1] - sums[i]) / width;
        }
    }
}

/// Lay the craters of `pop` over `base`: (height, crater mask, hardness).
fn crater_field(
    ctx: &CookCtx,
    base: Option<&Field>,
    pop: &Population,
    variation: f32,
) -> Result<(Field, Field, Field), CookError> {
    let (w, h, e) = (ctx.w, ctx.h, ctx.extent);
    let cell = ctx.cell_m();
    let mut hs = base.cloned().unwrap_or_else(|| Field::new(w, h, e));
    let mut craters = Field::new(w, h, e);
    let mut hardness = Field::new(w, h, e);
    let region = [
        e.origin_m[0],
        e.origin_m[1],
        e.origin_m[0] + e.size_m[0],
        e.origin_m[1] + e.size_m[1],
    ];
    // A crater needs a radius of about a cell to show; it is fully drawn from 2.5 cells.
    let impacts = pop.impacts(region, 2.0 * cell);
    let (mx, my) = (e.size_m[0] / w as f32, e.size_m[1] / h as f32);
    for (n, imp) in impacts.iter().enumerate() {
        if n.is_multiple_of(256) {
            ctx.cancel.check()?;
        }
        let r = 0.5 * imp.diameter;
        let shown = smoothstep(cell, 2.5 * cell, r);
        if shown <= 0.0 {
            continue;
        }
        let st = Stamp::new(imp, pop, variation);
        let r = st.shape.radius;
        // The rim wobbles out by at most about a quarter of the variation.
        let out = st.reach * r * (1.0 + 0.25 * variation);
        let [cx, cy] = st.centre;
        let px0 = (((cx - out - e.origin_m[0]) / mx).floor() as i64).max(0);
        let px1 = (((cx + out - e.origin_m[0]) / mx).ceil() as i64).min(w as i64 - 1);
        let py0 = (((cy - out - e.origin_m[1]) / my).floor() as i64).max(0);
        let py1 = (((cy + out - e.origin_m[1]) / my).ceil() as i64).min(h as i64 - 1);
        if px0 > px1 || py0 > py1 {
            continue;
        }
        // The level the crater was dug from: the old ground at its centre and round its floor.
        let mut reference = hs.sample_world(cx, cy);
        for q in 0..8 {
            let a = q as f32 * std::f32::consts::FRAC_PI_4;
            reference += hs.sample_world(cx + 0.7 * r * a.cos(), cy + 0.7 * r * a.sin());
        }
        reference /= 9.0;
        let scale = 0.15 * r;
        for y in py0..=py1 {
            for x in px0..=px1 {
                let p = e.world_at(x as u32, y as u32, w, h);
                let (d, _, lift) = st.shape.polar(p[0], p[1]);
                if d >= st.reach {
                    continue;
                }
                let i = y as usize * w as usize + x as usize;
                let mut body = st.lut(&st.body, d);
                if body > 0.0 {
                    body *= lift.max(0.0);
                }
                let mut ej = st.lut(&st.ejecta, d);
                if ej > 0.0 {
                    let hum = 0.65 + 0.6 * st.hummocks.fbm(p[0] / scale, p[1] / scale);
                    ej *= hum.max(0.0);
                }
                let inside = (1.0 - smoothstep(0.8 - st.soft, 1.0 + st.soft, d)) * ERASE * shown;
                let old = hs.data[i];
                hs.data[i] = old + inside * (reference - old) + (body + ej) * shown;
                let bowl = (1.0 - smoothstep(0.85, 1.0, d)) * st.fresh * shown;
                craters.data[i] = (craters.data[i] * (1.0 - inside)).max(bowl);
                let k = st.lut(&st.hard, d).clamp(0.0, 1.0) * st.fresh * shown;
                hardness.data[i] = (hardness.data[i] * (1.0 - inside)).max(k);
            }
        }
    }
    Ok((hs, craters, hardness))
}

/// Defaults: the smallest crater 40 m across, the largest 2 km, about 120 m between
/// neighbouring small craters, a falloff of 2 and a surface 500 million years old.
const MIN_D_DEFAULT: f32 = 40.0;
const MAX_D_DEFAULT: f32 = 2000.0;
const SPACING_DEFAULT: f32 = 120.0;
const SLOPE_DEFAULT: f32 = 2.0;
const AGE_DEFAULT: f32 = 5.0e8;

fn population(p: &Params) -> Population {
    let min_d = p_f32(p, "min_diameter").max(1.0);
    Population {
        min_d,
        max_d: p_f32(p, "max_diameter").max(min_d),
        spacing: p_f32(p, "spacing").max(1.0),
        slope: p_f32(p, "slope").clamp(0.5, 6.0),
        age: p_f32(p, "age").max(0.0),
        seed: p_seed_or(p, "seed", 1),
    }
}

node!(
    CraterField,
    NodeSchema::new(
        CRATER_FIELD,
        "Crater Field",
        "Generate",
        "Covers the land with impact craters of every size, many small and few large, the young ones laid over the old and the old ones worn soft, like the Moon."
    )
    .synonyms(&[
        "craters",
        "cratered",
        "moon",
        "lunar",
        "mercury",
        "impacts",
        "meteor",
        "regolith",
        "airless",
        "pockmarked"
    ])
    .input(PinSchema::optional("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("craters", DataKind::Mask))
    .output(PinSchema::new("hardness", DataKind::Mask))
    .param(
        ParamSchema::float(
            "min_diameter",
            "Smallest crater",
            "Width of the smallest craters, rim to rim.",
            Unit::Metres,
            5.0,
            5000.0,
            MIN_D_DEFAULT
        )
        .log()
    )
    .param(
        ParamSchema::float(
            "max_diameter",
            "Largest crater",
            "Width of the largest craters, rim to rim. Big craters are rare: a small map may have none this size.",
            Unit::Metres,
            10.0,
            50000.0,
            MAX_D_DEFAULT
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "spacing",
            "Crater spacing",
            "Typical distance between neighbouring craters of the smallest size. Smaller packs the surface with more craters.",
            Unit::Metres,
            5.0,
            20000.0,
            SPACING_DEFAULT
        )
        .key()
        .log()
    )
    .param(ParamSchema::float(
        "slope",
        "Size falloff",
        "How quickly craters get rarer as they get bigger: craters at least twice as wide are 2 to the power of this fewer. About 2 on old surfaces; higher leaves mostly small craters.",
        Unit::None,
        1.0,
        4.0,
        SLOPE_DEFAULT
    ))
    .param(
        ParamSchema::float(
            "age",
            "Surface age",
            "How long the surface has been hit. Each crater is somewhere between new and this old, and creeping dust has softened it since: small old craters fade away, big ones keep their rims.",
            Unit::Years,
            0.0,
            4.5e9,
            AGE_DEFAULT
        )
        .key()
        .log()
    )
    .param(ParamSchema::float(
        "variation",
        "Variation",
        "How far each crater strays from a perfect circle and from the typical depth and rim.",
        Unit::Ratio,
        0.0,
        1.0,
        0.3
    ))
    .param(ParamSchema::seed_with("seed", "Where the craters fall.", 1)),
    |ctx, inputs, p| {
        let base = opt_field(inputs, 0).map(|f| &**f);
        let (hs, craters, hardness) =
            crater_field(ctx, base, &population(p), p_f32(p, "variation").clamp(0.0, 1.0))?;
        Ok(vec![height(hs), mask(craters), mask(hardness)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent, ParamValue};

    fn pop() -> Population {
        Population {
            min_d: 40.0,
            max_d: 5000.0,
            spacing: 120.0,
            slope: 2.0,
            age: 5.0e8,
            seed: 3,
        }
    }

    /// Counts per size follow the power law: N(≥D) ∝ D^-slope within sampling error.
    #[test]
    fn crater_counts_follow_the_size_falloff() {
        for slope in [1.6f32, 2.0, 2.8] {
            let p = Population { slope, ..pop() };
            let all = p.impacts([0.0, 0.0, 40_000.0, 40_000.0], 0.0);
            // Only those centred in the box, so the margins do not skew the count.
            let inside: Vec<_> = all
                .iter()
                .filter(|i| {
                    (0.0..40_000.0).contains(&i.pos[0]) && (0.0..40_000.0).contains(&i.pos[1])
                })
                .collect();
            let area = 40_000.0f32 * 40_000.0;
            for d in [40.0f32, 80.0, 160.0, 320.0] {
                let n = inside.iter().filter(|i| i.diameter >= d).count() as f32;
                let want = p.cumulative(d) * area - p.cumulative(5000.0) * area;
                let tol = 4.0 * want.sqrt() + 0.03 * want;
                assert!(
                    (n - want).abs() < tol,
                    "slope {slope}, D ≥ {d}: {n} craters, expected {want:.0}"
                );
            }
            // The fitted slope between 40 m and 160 m.
            let n40 = inside.iter().filter(|i| i.diameter >= 40.0).count() as f32;
            let n160 = inside.iter().filter(|i| i.diameter >= 160.0).count() as f32;
            let fitted = (n40 / n160).ln() / 4.0f32.ln();
            assert!(
                (fitted - slope).abs() < 0.12,
                "slope {slope}: fitted {fitted}"
            );
            assert!(inside.iter().all(|i| (40.0..=5000.0).contains(&i.diameter)));
        }
    }

    /// The population is anchored to the world: the craters over a box are the same whether it
    /// is asked for alone or as part of a bigger box, and oldest come first.
    #[test]
    fn craters_are_placed_by_world_position_not_by_tile() {
        let p = pop();
        let small = p.impacts([1000.0, 2000.0, 3000.0, 4000.0], 0.0);
        let big = p.impacts([-5000.0, -5000.0, 9000.0, 9000.0], 0.0);
        let centred = |v: &[Impact]| -> Vec<Impact> {
            v.iter()
                .filter(|i| {
                    (1000.0..3000.0).contains(&i.pos[0]) && (2000.0..4000.0).contains(&i.pos[1])
                })
                .copied()
                .collect()
        };
        let (a, b) = (centred(&small), centred(&big));
        assert!(a.len() > 100, "{}", a.len());
        assert_eq!(a, b);
        assert!(small.windows(2).all(|w| w[0].age >= w[1].age));
        let other = Population { seed: 4, ..p }.impacts([1000.0, 2000.0, 3000.0, 4000.0], 0.0);
        assert_ne!(centred(&other), a);
    }

    fn cook(n: u32, size: f32, set: &[(&str, ParamValue)]) -> Vec<Value> {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent: Extent::square(size),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = CraterField.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        CraterField.cook(&ctx, &[], &p).unwrap()
    }

    /// Byte-identical twice; craters dig bowls below the plain and raise rims above it; the
    /// crater mask marks the bowls; an older surface has softer, shallower small craters.
    #[test]
    fn a_crater_field_is_deterministic_pitted_and_softens_with_age() {
        let young = [("age", ParamValue::Float(1.0e6))];
        let a = cook(256, 4000.0, &young);
        let b = cook(256, 4000.0, &young);
        for (x, y) in a.iter().zip(&b) {
            let (x, y) = (x.field().unwrap(), y.field().unwrap());
            assert!(
                x.data
                    .iter()
                    .zip(&y.data)
                    .all(|(p, q)| p.to_bits() == q.to_bits())
            );
        }
        let h = a[0].field().unwrap();
        let (lo, hi) = h.min_max();
        assert!(lo < -20.0 && hi > 3.0, "{lo}..{hi}");
        let m = a[1].field().unwrap();
        let pitted = m.data.iter().filter(|v| **v > 0.5).count() as f32 / m.data.len() as f32;
        assert!((0.05..0.95).contains(&pitted), "{pitted}");
        // Where the mask marks a bowl the ground is low.
        let (mut inb, mut nb, mut out, mut no) = (0.0, 0.0, 0.0, 0.0);
        for (v, k) in h.data.iter().zip(&m.data) {
            if *k > 0.8 {
                inb += v;
                nb += 1.0;
            } else if *k < 0.05 {
                out += v;
                no += 1.0;
            }
        }
        assert!(
            inb / nb < out / no - 5.0,
            "bowls {} vs plain {}",
            inb / nb,
            out / no
        );
        // Relief from crater to crater: an old surface is smoother.
        let rough = |f: &Field| {
            let mut s = 0.0;
            for y in 1..f.h - 1 {
                for x in 1..f.w - 1 {
                    s += (4.0 * f.get(x, y)
                        - f.get(x - 1, y)
                        - f.get(x + 1, y)
                        - f.get(x, y - 1)
                        - f.get(x, y + 1))
                    .abs();
                }
            }
            s
        };
        let old = cook(256, 4000.0, &[("age", ParamValue::Float(3.0e9))]);
        assert!(
            rough(old[0].field().unwrap()) < 0.7 * rough(h),
            "an old surface is not softer"
        );
    }

    /// A base wired in is cratered, not replaced: far from any crater it is unchanged.
    #[test]
    fn craters_are_laid_over_the_wired_ground() {
        let cancel = CancelToken::new();
        let e = Extent::square(3000.0);
        let ctx = CookCtx {
            w: 96,
            h: 96,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let base = Field::from_fn(96, 96, e, |x, _| 1000.0 + x as f32);
        let mut p = CraterField.schema().default_params();
        p.insert("spacing".into(), ParamValue::Float(2000.0));
        let out = CraterField
            .cook(
                &ctx,
                &[Some(Value::Height(std::sync::Arc::new(base.clone())))],
                &p,
            )
            .unwrap();
        let f = out[0].field().unwrap();
        let same = f
            .data
            .iter()
            .zip(&base.data)
            .filter(|(a, b)| (*a - *b).abs() < 1e-3)
            .count();
        assert!(same > 96 * 96 / 3, "{same}");
        assert!(f.min_max().0 > 800.0);
    }
}
