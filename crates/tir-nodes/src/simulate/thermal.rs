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
    let mut share = vec![0.0f32; h.data.len()];
    share
        .par_chunks_mut(h.w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                *v = excess_share(h, x as i64, y as i64, talus);
            }
        });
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
                    let dist = if dx != 0 && dy != 0 {
                        std::f32::consts::SQRT_2
                    } else {
                        1.0
                    };
                    // The gradient judges smooth slopes; the edge's own drop catches relief that
                    // alternates cell to cell, where central differences cancel. Both are
                    // symmetric in the two ends, so the flux is too.
                    let own = edge_share(dh, talus * dist);
                    let s = (0.5 * (share[i] + share[j])).max(own);
                    flux += wk * s * give * dh;
                }
                *v = c + rate * flux;
            }
        });
    out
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
    .reach(2000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let hardness = opt_field(inputs, 1);
        let talus = p_f32(p, "angle").to_radians().tan() * ctx.metres_per_px();
        let steps = steps_for_age(p_f32(p, "age"), 10.0, ctx.w);
        let rate = p_f32(p, "rate");
        let h = match crate::gpu::thermal(ctx, src, talus, rate, steps, hardness.map(|v| &**v)) {
            Some(g) => g,
            None => {
                // No GPU, GPU refused (e.g. buffer too large) or cancelled: CPU reference.
                ctx.cancel.check()?;
                let mut h = (**src).clone();
                for _ in 0..steps {
                    ctx.cancel.check()?;
                    h = thermal_step(&h, talus, rate, hardness.map(|v| &**v));
                }
                h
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
}
