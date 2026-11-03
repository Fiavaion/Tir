//! Thermal (talus) erosion after Musgrave, Kolb & Mace (SIGGRAPH 1989): material above the
//! angle of repose slides downhill. Written as isotropic non-linear diffusion so a 45° slope and
//! an axis-aligned one relax alike: the excess is judged on the downhill gradient magnitude
//! (Scharr's 3×3 stencil, Scharr 2000) and moved over the 9-point isotropic Laplacian's edges (cardinal
//! 4/20, diagonal 1/20). Each edge carries one flux, computed identically from both ends, so
//! mass is conserved. Each edge also responds to its own drop, so one-cell spikes and
//! checkerboards (zero central difference) relax too; gather formulation, deterministic and parallel.

use crate::shapes::node;
use crate::simulate::steps_for_age;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

/// Neighbour offsets and their weight in the 9-point isotropic Laplacian (weights sum to 1).
const NB: [(i64, i64, f32); 8] = [
    (1, 0, 0.2),
    (-1, 0, 0.2),
    (0, 1, 0.2),
    (0, -1, 0.2),
    (1, 1, 0.05),
    (-1, 1, 0.05),
    (1, -1, 0.05),
    (-1, -1, 0.05),
];

/// Share of a cell's downhill slope above the angle of repose: 1 − talus/|∇h|, 0 below it.
/// |∇h| is the height change per cell from Scharr's stencil (edges clamped) over neighbours
/// capped at the cell's own height, doubled: on a plane that is exactly the full gradient, but
/// higher ground (a hard cliff above a soft foot) cannot make a cell shed what its own drops
/// to lower neighbours would not.
fn excess_share(h: &Field, x: i64, y: i64, talus: f32) -> f32 {
    let (w, hh) = (h.w as i64, h.h as i64);
    let c = h.get(x as u32, y as u32);
    let at = |dx: i64, dy: i64| {
        h.get(
            (x + dx).clamp(0, w - 1) as u32,
            (y + dy).clamp(0, hh - 1) as u32,
        )
        .min(c)
    };
    let gx = (3.0 * (at(1, -1) - at(-1, -1))
        + 10.0 * (at(1, 0) - at(-1, 0))
        + 3.0 * (at(1, 1) - at(-1, 1)))
        / 32.0;
    let gy = (3.0 * (at(-1, 1) - at(-1, -1))
        + 10.0 * (at(0, 1) - at(0, -1))
        + 3.0 * (at(1, 1) - at(1, -1)))
        / 32.0;
    let g = 2.0 * (gx * gx + gy * gy).sqrt();
    if g > talus { 1.0 - talus / g } else { 0.0 }
}

/// Share of one edge's drop above the repose drop `limit` (talus × edge length), 0 below it.
fn edge_share(dh: f32, limit: f32) -> f32 {
    let a = dh.abs();
    if a > limit { 1.0 - limit / a } else { 0.0 }
}

/// One thermal step. `talus` is tan(angle) × metres per pixel, i.e. the height drop per cell at
/// the angle of repose. `rate` (at most 1) is the share of the excess moved per step. A hard
/// cell (`hardness` 1) gives nothing up but still receives.
pub fn thermal_step(h: &Field, talus: f32, rate: f32, hardness: Option<&Field>) -> Field {
    let (w, hh) = (h.w as i64, h.h as i64);
    let share = shares(h, talus);
    let soft = |i: usize| hardness.map(|m| 1.0 - m.data[i]).unwrap_or(1.0);
    let mut out = h.clone();
    out.data
        .par_chunks_mut(h.w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                let (xi, yi) = (x as i64, y as i64);
                let i = y * h.w as usize + x;
                let c = h.data[i];
                let mut flux = 0.0f32;
                for (dx, dy, wk) in NB {
                    let (nx, ny) = (xi + dx, yi + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= hh {
                        continue;
                    }
                    let j = ny as usize * h.w as usize + nx as usize;
                    let dh = h.data[j] - c;
                    // The higher end of the edge gives; its hardness holds the material back.
                    let give = if dh > 0.0 { soft(j) } else { soft(i) };
                    let s = edge_coef(share[i], share[j], dh, talus, dx, dy);
                    flux += wk * s * give * dh;
                }
                *v = c + rate * flux;
            }
        });
    out
}

/// The excess share of every cell (see [`excess_share`]).
fn shares(h: &Field, talus: f32) -> Vec<f32> {
    let mut share = vec![0.0f32; h.data.len()];
    share
        .par_chunks_mut(h.w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                *v = excess_share(h, x as i64, y as i64, talus);
            }
        });
    share
}

/// One edge's share of its drop that moves. The gradient judges smooth slopes; the edge's own
/// drop catches relief that alternates cell to cell, where central differences cancel. Both are
/// symmetric in the two ends, so the flux is too.
fn edge_coef(share_i: f32, share_j: f32, dh: f32, talus: f32, dx: i64, dy: i64) -> f32 {
    let dist = if dx != 0 && dy != 0 {
        std::f32::consts::SQRT_2
    } else {
        1.0
    };
    (0.5 * (share_i + share_j)).max(edge_share(dh, talus * dist))
}

/// Default height (m) above which a hard cliff gives way.
pub const DEFAULT_CLIFF_M: f32 = 60.0;

/// Steps between cliff-collapse checks in [`thermal_run`].
pub const COLLAPSE_EVERY: u32 = 8;

/// Relaxation sweeps of the talus envelope: far enough to reach the foot of a cliff `cliff` m
/// high whose debris rests at `talus` m per cell.
pub fn envelope_sweeps(talus: f32, cliff: f32) -> u32 {
    ((cliff / talus.max(1e-3)).ceil() + 2.0).clamp(1.0, 64.0) as u32
}

/// One thermal step over rock that carries loose debris. Hardness protects bedrock only: what a
/// cell has received (`loose`, a thickness in metres, updated in place) moves again at the
/// normal talus, so a hard cell's outflow is its loose layer plus its soft share of the rest.
/// Each edge still carries one flux, judged by its upper end, so mass is conserved exactly.
pub fn thermal_step_loose(
    h: &Field,
    loose: &mut [f32],
    talus: f32,
    rate: f32,
    hardness: &Field,
) -> Field {
    let (w, hh) = (h.w as i64, h.h as i64);
    let wu = h.w as usize;
    let share = shares(h, talus);
    // How much of a cell's outflow at full mobility actually leaves: loose first, then the
    // bedrock's soft share.
    let mut give = vec![0.0f32; h.data.len()];
    give.par_chunks_mut(wu).enumerate().for_each(|(y, row)| {
        for (x, g) in row.iter_mut().enumerate() {
            let i = y * wu + x;
            let c = h.data[i];
            let mut out = 0.0f32;
            for (dx, dy, wk) in NB {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx >= w || ny >= hh {
                    continue;
                }
                let j = ny as usize * wu + nx as usize;
                let dh = h.data[j] - c;
                if dh < 0.0 {
                    let s = edge_coef(share[i], share[j], dh, talus, dx, dy);
                    out -= rate * (wk * s * dh);
                }
            }
            let soft = 1.0 - hardness.data[i];
            *g = if out > 0.0 {
                let m = out.min(loose[i]);
                (m + soft * (out - m)) / out
            } else {
                soft
            };
        }
    });
    let mut next = h.clone();
    next.data
        .par_chunks_mut(wu)
        .zip(loose.par_chunks_mut(wu))
        .enumerate()
        .for_each(|(y, (row, lrow))| {
            for x in 0..row.len() {
                let i = y * wu + x;
                let c = h.data[i];
                let (mut gained, mut lost) = (0.0f32, 0.0f32);
                for (dx, dy, wk) in NB {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= hh {
                        continue;
                    }
                    let j = ny as usize * wu + nx as usize;
                    let dh = h.data[j] - c;
                    let g = if dh > 0.0 { give[j] } else { give[i] };
                    let f = rate * (wk * edge_coef(share[i], share[j], dh, talus, dx, dy) * g * dh);
                    if f > 0.0 {
                        gained += f;
                    } else {
                        lost -= f;
                    }
                }
                row[x] = c + (gained - lost);
                lrow[x] = (lrow[x] - lost).max(0.0) + gained;
            }
        });
    next
}

/// Hard cliffs taller than `cliff` m fail: wherever a cell stands more than `cliff` above the
/// talus slope rising from any lower cell, the excess turns to loose debris (bedrock becomes
/// loose in place, so mass is untouched). The talus envelope is relaxed over the 8 neighbours.
pub fn collapse(h: &Field, loose: &mut [f32], talus: f32, cliff: f32) {
    let (w, hh) = (h.w as i64, h.h as i64);
    let wu = h.w as usize;
    let mut g = h.data.clone();
    for _ in 0..envelope_sweeps(talus, cliff) {
        let mut next = g.clone();
        next.par_chunks_mut(wu).enumerate().for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                let mut m = g[y * wu + x];
                for (dx, dy, _) in NB {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= hh {
                        continue;
                    }
                    let dist = if dx != 0 && dy != 0 {
                        std::f32::consts::SQRT_2
                    } else {
                        1.0
                    };
                    m = m.min(g[ny as usize * wu + nx as usize] + talus * dist);
                }
                *v = m;
            }
        });
        g = next;
    }
    // Only an exposed face fails, and at most by its drop to the lowest neighbour, so a cliff
    // gives way from the face back as its scree piles up at the foot.
    loose.par_chunks_mut(wu).enumerate().for_each(|(y, row)| {
        for (x, l) in row.iter_mut().enumerate() {
            let i = y * wu + x;
            let mut low = h.data[i];
            for (dx, dy, _) in NB {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx >= 0 && ny >= 0 && nx < w && ny < hh {
                    low = low.min(h.data[ny as usize * wu + nx as usize]);
                }
            }
            let fail = (h.data[i] - g[i] - cliff).min(h.data[i] - low);
            *l = l.max(fail);
        }
    });
}

/// The CPU reference of Thermal Erode over hard rock: `steps` of [`thermal_step_loose`], with a
/// [`collapse`] check before every [`COLLAPSE_EVERY`]th.
pub fn thermal_run(
    src: &Field,
    talus: f32,
    rate: f32,
    steps: u32,
    hardness: &Field,
    cliff: f32,
    cancel: &tir_core::CancelToken,
) -> Result<Field, CookError> {
    let mut h = src.clone();
    let mut loose = vec![0.0f32; h.data.len()];
    for step in 0..steps {
        cancel.check()?;
        if step % COLLAPSE_EVERY == 0 {
            collapse(&h, &mut loose, talus, cliff);
        }
        h = thermal_step_loose(&h, &mut loose, talus, rate, hardness);
    }
    Ok(h)
}

node!(
    ThermalErode,
    NodeSchema::new(
        "thermal_erode",
        "Thermal Erode",
        "Simulate",
        "Loose rock slides down steep slopes until they settle at a natural angle, forming scree."
    )
    .beginner()
    .synonyms(&[
        "talus", "scree", "slide", "slope", "crumble", "weather", "cliff"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("hardness", DataKind::Mask))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("scree", DataKind::Mask).change())
    .param(
        ParamSchema::float(
            "angle",
            "Repose angle",
            "Slopes steeper than this crumble. Sand rests near 30°, rock nearer 45°.",
            Unit::Degrees,
            5.0,
            85.0,
            35.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "age",
            "Age",
            "How long the weathering has been going on.",
            Unit::Years,
            0.0,
            20000.0,
            500.0
        )
        .key()
        .log()
    )
    .param(ParamSchema::float(
        "rate",
        "Rate",
        "How readily material moves each step.",
        Unit::Ratio,
        0.05,
        1.0,
        0.5
    ))
    .param(ParamSchema::float(
        "cliff",
        "Cliff height",
        "Hard cliffs taller than this give way and fall as scree. Needs a hardness input.",
        Unit::Metres,
        5.0,
        2000.0,
        DEFAULT_CLIFF_M
    ))
    .reach(2000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let hardness = opt_field(inputs, 1).map(|v| &**v);
        let talus = p_f32(p, "angle").to_radians().tan() * ctx.metres_per_px();
        let steps = steps_for_age(p_f32(p, "age"), 10.0, ctx.w);
        let rate = p_f32(p, "rate");
        // Projects saved before the param existed take the default.
        let cliff = p
            .get("cliff")
            .map(|v| v.as_f32())
            .unwrap_or(DEFAULT_CLIFF_M);
        let gpu = match hardness {
            Some(hd) => crate::gpu::thermal_loose(ctx, src, talus, rate, steps, hd, cliff),
            None => crate::gpu::thermal(ctx, src, talus, rate, steps, None),
        };
        let h = match gpu {
            Some(g) => g,
            None => {
                // No GPU, GPU refused (e.g. buffer too large) or cancelled: CPU reference.
                ctx.cancel.check()?;
                match hardness {
                    Some(hd) => thermal_run(src, talus, rate, steps, hd, cliff, ctx.cancel)?,
                    None => {
                        let mut h = (**src).clone();
                        for _ in 0..steps {
                            ctx.cancel.check()?;
                            h = thermal_step(&h, talus, rate, None);
                        }
                        h
                    }
                }
            }
        };
        ctx.cancel.check()?;
        let deposits = zip(&h, src, |a, b| (a - b).max(0.0));
        let (_, mx) = deposits.min_max();
        let scree = deposits.map(move |v| {
            if mx > 0.0 {
                (v / mx).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        Ok(vec![height(h), mask(scree)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn thermal_conserves_mass_and_flattens_a_spike() {
        let e = Extent::square(32.0);
        let mut h = Field::new(32, 32, e);
        h.set(16, 16, 100.0);
        let total: f32 = h.data.iter().sum();
        let mut cur = h.clone();
        for _ in 0..50 {
            cur = thermal_step(&cur, 0.5, 0.5, None);
        }
        let total2: f32 = cur.data.iter().sum();
        assert!((total - total2).abs() < 1e-2, "mass {total} → {total2}");
        assert!(cur.get(16, 16) < 50.0);
        assert!(cur.get(17, 16) > 0.0);
    }

    /// Bilinear sample of `f` at fractional cell coordinates.
    fn sample(f: &Field, x: f32, y: f32) -> f32 {
        let (x0, y0) = (x.floor(), y.floor());
        let (tx, ty) = (x - x0, y - y0);
        let (x0, y0) = (x0 as u32, y0 as u32);
        let a = f.get(x0, y0) * (1.0 - tx) + f.get(x0 + 1, y0) * tx;
        let b = f.get(x0, y0 + 1) * (1.0 - tx) + f.get(x0 + 1, y0 + 1) * tx;
        a * (1.0 - ty) + b * ty
    }

    #[test]
    fn talus_relaxes_a_cone_into_a_round_cone() {
        // A steep cone (3 m per cell against a talus of 1 m per cell). Relaxing each of the
        // eight neighbours against talus × its distance settles slopes at 22.5° from the
        // grid up to 8% steeper than along the axes and diagonals: the cone turns octagonal.
        let n = 97u32;
        let c = 48.0f32;
        let h = Field::from_fn(n, n, Extent::square(n as f32), |x, y| {
            let r = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            (60.0 - 3.0 * r).max(0.0)
        });
        let mut cur = h;
        for _ in 0..600 {
            cur = thermal_step(&cur, 1.0, 0.5, None);
        }
        // The 8-fold harmonic of the height around rings, as a shift of the contour in cells
        // (height harmonic over the radial slope there).
        let mut worst = 0.0f32;
        for r in [12.0f32, 18.0, 24.0] {
            let k = 128;
            let (mut re, mut im, mut mean) = (0.0f32, 0.0f32, 0.0f32);
            let mut slope = 0.0f32;
            for i in 0..k {
                let t = i as f32 / k as f32 * std::f32::consts::TAU;
                let (s, co) = t.sin_cos();
                let v = sample(&cur, c + r * co, c + r * s);
                mean += v / k as f32;
                re += v * (8.0 * t).cos() * 2.0 / k as f32;
                im += v * (8.0 * t).sin() * 2.0 / k as f32;
                slope += (sample(&cur, c + (r - 1.0) * co, c + (r - 1.0) * s)
                    - sample(&cur, c + (r + 1.0) * co, c + (r + 1.0) * s))
                    / 2.0
                    / k as f32;
            }
            assert!(
                mean > 1.0 && slope > 0.1,
                "ring {r}: height {mean}, slope {slope}"
            );
            worst = worst.max((re * re + im * im).sqrt() / slope);
        }
        assert!(worst < 0.15, "contours are {worst:.2} cells out of round");
    }

    #[test]
    fn thermal_conserves_mass_on_asymmetric_terrain() {
        let e = Extent::square(32.0);
        let h = Field::from_fn(32, 32, e, |x, y| {
            (x as f32 * 0.7).sin() * 9.0
                + (y as f32 * 0.31).cos() * 5.0
                + x as f32 * 0.4
                + if x > 20 && y < 9 { 25.0 } else { 0.0 }
        });
        let total: f32 = h.data.iter().sum();
        let mut cur = h;
        for _ in 0..50 {
            cur = thermal_step(&cur, 0.5, 0.5, None);
        }
        let total2: f32 = cur.data.iter().sum();
        assert!((total - total2).abs() < 0.05, "mass {total} → {total2}");
    }

    /// Steepest drop across any edge, per unit distance, in units of the talus drop.
    fn steepest(f: &Field, talus: f32) -> f32 {
        let mut m = 0.0f32;
        for y in 0..f.h {
            for x in 0..f.w {
                for (dx, dy, d) in [
                    (1i64, 0i64, 1.0f32),
                    (0, 1, 1.0),
                    (1, 1, std::f32::consts::SQRT_2),
                    (1, -1, std::f32::consts::SQRT_2),
                ] {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= f.w as i64 || ny >= f.h as i64 {
                        continue;
                    }
                    let dh = (f.get(x, y) - f.get(nx as u32, ny as u32)).abs();
                    m = m.max(dh / d / talus);
                }
            }
        }
        m
    }

    fn relax(f: &Field, steps: usize, hardness: Option<&Field>) -> Field {
        let mut cur = f.clone();
        for _ in 0..steps {
            cur = thermal_step(&cur, 1.0, 0.5, hardness);
        }
        cur
    }

    fn mass(f: &Field) -> f64 {
        f.data.iter().map(|v| *v as f64).sum()
    }

    fn alternating_cases() -> Vec<(&'static str, Field)> {
        let e = Extent::square(32.0);
        vec![
            (
                "checkerboard",
                Field::from_fn(32, 32, e, |x, y| if (x + y) % 2 == 0 { 10.0 } else { 0.0 }),
            ),
            (
                "stripes",
                Field::from_fn(32, 32, e, |x, _| if (x / 2) % 2 == 0 { 10.0 } else { 0.0 }),
            ),
            (
                "spike",
                Field::from_fn(
                    32,
                    32,
                    e,
                    |x, y| {
                        if x == 16 && y == 16 { 10.0 } else { 0.0 }
                    },
                ),
            ),
        ]
    }

    #[test]
    fn alternating_relief_relaxes_to_the_talus_slope() {
        for (name, f) in alternating_cases() {
            let before = steepest(&f, 1.0);
            let after = steepest(&relax(&f, 500, None), 1.0);
            assert!(before > 5.0, "{name}: test relief too gentle ({before})");
            assert!(after < 1.1, "{name}: steepest edge is {after:.2} x talus");
        }
    }

    #[test]
    fn alternating_relief_conserves_mass_with_and_without_hardness() {
        let e = Extent::square(32.0);
        let hard = Field::from_fn(
            32,
            32,
            e,
            |x, y| {
                if (x * 7 + y * 3) % 5 == 0 { 1.0 } else { 0.3 }
            },
        );
        for (name, f) in alternating_cases() {
            for hd in [None, Some(&hard)] {
                let out = relax(&f, 200, hd);
                let (a, b) = (mass(&f), mass(&out));
                assert!((a - b).abs() < 0.05, "{name}: mass {a} -> {b}");
            }
        }
    }

    #[test]
    fn a_hard_cell_in_a_spike_keeps_its_height() {
        let e = Extent::square(32.0);
        let f = Field::from_fn(
            32,
            32,
            e,
            |x, y| {
                if x == 16 && y == 16 { 10.0 } else { 0.0 }
            },
        );
        let hard = Field::from_fn(32, 32, e, |x, y| if x == 16 && y == 16 { 1.0 } else { 0.0 });
        let out = relax(&f, 50, Some(&hard));
        assert_eq!(out.get(16, 16), 10.0);
    }

    /// Distance in cells outside the hard caprock block (cells 24..=39 on both axes).
    fn out_of_cap(x: i64, y: i64) -> f32 {
        let d = |v: i64| ((v as f32 - 31.5).abs() - 8.0).max(0.0);
        d(x).hypot(d(y))
    }

    /// A hard caprock block, 40 high, standing on a soft apron that falls away from its foot
    /// (`foot` high) at `slope` per cell.
    fn caprock(foot: f32, slope: f32) -> (Field, Field) {
        let e = Extent::square(64.0);
        let f = Field::from_fn(64, 64, e, |x, y| match out_of_cap(x as i64, y as i64) {
            0.0 => 40.0,
            d => (foot - slope * d).max(0.0),
        });
        let hard = Field::from_fn(64, 64, e, |x, y| {
            if out_of_cap(x as i64, y as i64) == 0.0 {
                1.0
            } else {
                0.0
            }
        });
        (f, hard)
    }

    #[test]
    fn a_hard_cliff_does_not_wear_the_apron_resting_below_it() {
        // Every soft slope is below the angle of repose; the cliff above is hard. Nothing moves.
        let (f, hard) = caprock(15.0, 0.8);
        let out = relax(&f, 300, Some(&hard));
        let moved = f
            .data
            .iter()
            .zip(&out.data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(moved < 0.01, "the resting apron moved by {moved}");
    }

    #[test]
    fn a_hard_caprock_does_not_undercut_its_soft_apron() {
        // A steep soft apron under a hard cap relaxes to the talus slope right up to the cliff
        // foot: no bench worn flat under the cliff, no pits, no one-cell walls.
        let (f, hard) = caprock(25.0, 3.0);
        let out = relax(&f, 800, Some(&hard));
        assert!((mass(&f) - mass(&out)).abs() < 0.05, "mass changed");
        let soft = |x: i64, y: i64| hard.get(x as u32, y as u32) == 0.0;
        let at = |x: i64, y: i64| out.get(x as u32, y as u32);
        let (mut undercut, mut walls, mut steep) = (0.0f32, 0usize, 0.0f32);
        for y in 1..63i64 {
            for x in 1..63i64 {
                if !soft(x, y) {
                    continue;
                }
                let (hc, d) = (at(x, y), out_of_cap(x, y));
                for (dx, dy) in [(1i64, 0i64), (0, 1), (1, 1), (1, -1)] {
                    let dist = if dx != 0 && dy != 0 {
                        std::f32::consts::SQRT_2
                    } else {
                        1.0
                    };
                    let (a, b) = ((x + dx, y + dy), (x - dx, y - dy));
                    let (ha, hb) = (at(a.0, a.1), at(b.0, b.1));
                    // A one-cell wall: a soft cell standing above both neighbours on a line.
                    if soft(a.0, a.1) && soft(b.0, b.1) && hc - ha > dist && hc - hb > dist {
                        walls += 1;
                    }
                    for (p, hp) in [(a, ha), (b, hb)] {
                        if !soft(p.0, p.1) {
                            continue;
                        }
                        // Undercut: lower than a neighbour farther from the cap.
                        if out_of_cap(p.0, p.1) > d {
                            undercut = undercut.max((hp - hc) / dist);
                        }
                        steep = steep.max((hc - hp).abs() / dist);
                    }
                }
            }
        }
        assert_eq!(walls, 0, "{walls} one-cell walls at the cliff foot");
        assert!(
            undercut <= 0.1,
            "a soft cell sits {undercut:.2} x talus below its outer neighbour"
        );
        assert!(
            steep < 1.1,
            "the apron's steepest edge is {steep:.2} x talus"
        );
        // Mid-face foot cells (x = 23 and 40 on row 32) fall to the next cell at about talus.
        for (foot, outer) in [(23, 22), (40, 41)] {
            let drop = at(foot, 32) - at(outer, 32);
            assert!(
                drop > 0.8,
                "foot cell {foot} drops only {drop:.2} to the next cell"
            );
        }
    }

    /// The node's reference over hard rock, talus 1 m per cell.
    fn run_hard(f: &Field, steps: u32, hard: &Field, cliff: f32) -> Field {
        thermal_run(
            f,
            1.0,
            0.5,
            steps,
            hard,
            cliff,
            &tir_core::CancelToken::new(),
        )
        .unwrap()
    }

    #[test]
    fn debris_slides_off_hard_rock() {
        // A hard face at twice the angle of repose, with a soft pile on its crest. The pile's
        // debris must run down the face to the soft floor, not pile up on the hard rock.
        let e = Extent::square(64.0);
        let f = Field::from_fn(64, 64, e, |x, _| match x {
            0..4 => 2.0 * 40.0 + 30.0,
            4..40 => 2.0 * (40 - x) as f32,
            _ => 0.0,
        });
        let hard = Field::from_fn(
            64,
            64,
            e,
            |x, _| if (4..40).contains(&x) { 1.0 } else { 0.0 },
        );
        let out = run_hard(&f, 1500, &hard, 1.0e4);
        assert!((mass(&f) - mass(&out)).abs() < 0.5, "mass changed");
        // Debris may rest on hard rock only where the slope lets it: the scree heap at the foot
        // buries the lowest part of the face, but no face still steeper than talus keeps any.
        let grew = (0..64u32)
            .flat_map(|y| (4..40u32).map(move |x| (x, y)))
            .filter(|&(x, y)| out.get(x, y) - out.get(x + 1, y) > 1.5)
            .map(|(x, y)| out.get(x, y) - f.get(x, y))
            .fold(0.0f32, f32::max);
        assert!(
            grew < 1.0,
            "a steep hard cell grew {grew:.2} m under debris"
        );
        let floor: f32 = (0..64u32)
            .flat_map(|y| (40..64u32).map(move |x| (x, y)))
            .map(|(x, y)| out.get(x, y))
            .sum();
        assert!(floor > 1000.0, "only {floor:.0} m3 reached the floor");
    }

    #[test]
    fn a_tall_hard_cliff_collapses_to_the_critical_height() {
        // A hard block 100 high on soft ground; cliffs above 30 give way and fall as scree.
        let e = Extent::square(64.0);
        let inside = |x: u32, y: u32| (24..40).contains(&x) && (24..40).contains(&y);
        let f = Field::from_fn(64, 64, e, |x, y| if inside(x, y) { 100.0 } else { 0.0 });
        let hard = Field::from_fn(64, 64, e, |x, y| if inside(x, y) { 1.0 } else { 0.0 });
        let cliff = 30.0;
        let out = run_hard(&f, 2000, &hard, cliff);
        assert!((mass(&f) - mass(&out)).abs() < 0.5, "mass changed");
        // Height over the talus slope rising from any lower cell (Euclidean distance).
        let mut relief = 0.0f32;
        for i in 0..out.data.len() {
            let (xi, yi) = ((i % 64) as f32, (i / 64) as f32);
            for (j, hj) in out.data.iter().enumerate() {
                let d = ((j % 64) as f32 - xi).hypot((j / 64) as f32 - yi);
                relief = relief.max(out.data[i] - hj - d);
            }
        }
        assert!(
            relief < 1.15 * cliff && relief > 0.7 * cliff,
            "the cliff stands {relief:.1} m over its talus foot"
        );
    }
}
