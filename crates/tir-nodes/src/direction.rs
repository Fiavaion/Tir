//! Reading a Direction input (ADVANCED-PLAN decision 5): stretching noise along it, and the
//! colours it previews in. Mirrored in `tir-kernels/noise_gen_dir.wgsl`; keep the arithmetic
//! the same so CPU and GPU agree.
//!
//! **Stretching without seams.** Squeezing the sample coordinates along the local direction,
//! q = A(θ(p))·p, cannot be done with a direction that changes from place to place: A changes
//! with θ, and far from the origin a small turn of θ moves q a long way, so the pattern tears.
//! Instead the half-turn of possible axes is cut into [`BINS`] fixed ones. Each fixed axis k has
//! one constant squeeze A_k = R_k · diag(1/stretch, 1) · R_kᵀ for the whole map, so noise
//! sampled at A_k·p is a seamless pattern stretched along axis k. A cell blends the two fixed
//! axes either side of its own, by how close it is to each, and blends that with the round
//! pattern by the Direction's strength. Every weight changes smoothly with the direction, so
//! the result has no seams; features are at most half a bin (7.5°) off the drawn axis.
//!
//! Blending two unrelated patterns flattens them (the average of two random values varies less
//! than either), so the blend is rescaled about the pattern's typical value by
//! 1/√(Σ weight²), which keeps the contrast the same wherever the blend is.
//!
//! Every axis is sign-free (θ and θ + 180° are the same bin), as Direction requires.

use std::sync::Arc;
use tir_core::{CookCtx, DirectionField, Field, Value};

/// Fixed axes over half a turn: 15° apart.
pub const BINS: u32 = 12;

/// The optional Direction input at pin `i`.
pub fn opt_direction(inputs: &[Option<Value>], i: usize) -> Option<&Arc<DirectionField>> {
    inputs
        .get(i)
        .and_then(|v| v.as_ref())
        .and_then(|v| v.direction())
}

/// The direction at pixel (x, y) of the cook, from a field cooked at the same size (the usual
/// case) or, failing that, the nearest cell of it at that world point.
#[inline]
pub fn dir_at(d: &DirectionField, ctx: &CookCtx, x: u32, y: u32, world: [f32; 2]) -> [f32; 3] {
    if d.w == ctx.w && d.h == ctx.h && d.extent == ctx.extent {
        d.get(x, y)
    } else {
        d.at_world(world[0], world[1])
    }
}

/// Build a field from a function of the pixel's world position and its direction.
pub fn from_world_dir(
    ctx: &CookCtx,
    d: &DirectionField,
    f: impl Fn(f32, f32, [f32; 3]) -> f32 + Sync,
) -> Field {
    let (w, h, e) = (ctx.w, ctx.h, ctx.extent);
    Field::from_fn(w, h, e, |x, y| {
        let p = e.world_at(x, y, w, h);
        f(p[0], p[1], dir_at(d, ctx, x, y, p))
    })
}

/// The squeeze of fixed axis `k`: (cos, sin) of its angle.
#[inline]
pub fn bin_axis(k: u32) -> (f32, f32) {
    let a = k as f32 * (std::f32::consts::PI / BINS as f32);
    (a.cos(), a.sin())
}

/// (x, y) squeezed by `inv` (1 / stretch) along the axis (c, s), unchanged across it.
#[inline]
pub fn squeeze(x: f32, y: f32, c: f32, s: f32, inv: f32) -> (f32, f32) {
    let along = (x * c + y * s) * inv;
    let across = -x * s + y * c;
    (along * c - across * s, along * s + across * c)
}

/// How a cell with direction `d` mixes the round pattern and two fixed axes:
/// (round weight, first axis, its weight, second axis, its weight).
#[inline]
pub fn weights(d: [f32; 3]) -> (f32, u32, f32, u32, f32) {
    let s = d[2].clamp(0.0, 1.0);
    // The axis angle in [0, 180°), as a position among the fixed axes.
    let mut a = d[1].atan2(d[0]);
    if a < 0.0 {
        a += std::f32::consts::PI;
    }
    let t = a * (BINS as f32 / std::f32::consts::PI);
    let k0 = t.floor();
    let f = t - k0;
    let k0 = (k0 as i32).rem_euclid(BINS as i32) as u32;
    (1.0 - s, k0, s * (1.0 - f), (k0 + 1) % BINS, s * f)
}

/// The pattern `noise` (a function of noise coordinates, typically `mean` on average) at
/// (x, y), stretched `stretch` times along direction `d`. Where the strength is 0 this is
/// exactly `noise(x, y)`; the result is clamped to `range`.
#[inline]
pub fn stretched(
    x: f32,
    y: f32,
    d: [f32; 3],
    stretch: f32,
    mean: f32,
    range: (f32, f32),
    noise: impl Fn(f32, f32) -> f32,
) -> f32 {
    let (w_round, k0, w0, k1, w1) = weights(d);
    if w_round >= 1.0 || stretch <= 1.0 {
        return noise(x, y);
    }
    let inv = 1.0 / stretch;
    let mut sum = 0.0;
    let mut sq = 0.0;
    for (k, w) in [(k0, w0), (k1, w1)] {
        if w > 0.0 {
            let (c, s) = bin_axis(k);
            let (qx, qy) = squeeze(x, y, c, s, inv);
            sum += w * (noise(qx, qy) - mean);
            sq += w * w;
        }
    }
    if w_round > 0.0 {
        sum += w_round * (noise(x, y) - mean);
        sq += w_round * w_round;
    }
    (mean + sum / sq.sqrt()).clamp(range.0, range.1)
}

/// The colour a direction previews in (sRGB): the hue says which way the axis runs (the same
/// for both ends of it, so east and west are one colour), the brightness how strongly.
pub fn preview_rgb(d: [f32; 3]) -> [u8; 3] {
    let s = d[2].clamp(0.0, 1.0);
    // Twice the angle, so a half turn goes once round the colour wheel.
    let mut a = (2.0 * d[1] * d[0]).atan2(d[0] * d[0] - d[1] * d[1]);
    if a < 0.0 {
        a += std::f32::consts::TAU;
    }
    let h = a / std::f32::consts::TAU * 6.0;
    let x = 1.0 - ((h % 2.0) - 1.0).abs();
    let (r, g, b) = match h as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    [r, g, b].map(|c: f32| (c * s * 255.0).round() as u8)
}

/// Shared by the consumers' tests: direction fields and a measure of how stretched a pattern is.
#[cfg(test)]
pub(crate) mod testing {
    use tir_core::{DirectionField, Extent, Field};

    /// The same axis, at `deg` degrees from east, everywhere, at strength `s`.
    pub fn uniform(w: u32, extent: Extent, deg: f32, s: f32) -> DirectionField {
        let a = deg.to_radians();
        let [x, y] = tir_core::axis(a.cos(), a.sin());
        let mut d = DirectionField::new(w, w, extent);
        d.data.fill([x, y, s]);
        d
    }

    /// An axis that turns through `half_turns` half turns across the map, at a strength that
    /// rises from none at the bottom to full at the top.
    pub fn turning(w: u32, extent: Extent, half_turns: f32) -> DirectionField {
        let mut d = DirectionField::new(w, w, extent);
        for y in 0..w {
            for x in 0..w {
                let a = half_turns * std::f32::consts::PI * x as f32 / w as f32;
                let [ax, ay] = tir_core::axis(a.cos(), a.sin());
                d.data[(y * w + x) as usize] = [ax, ay, y as f32 / (w - 1) as f32];
            }
        }
        d
    }

    /// Correlation between the pattern and itself moved `lag` metres along the axis at `deg`
    /// degrees, and the same across it: (along, across). Long features keep their correlation
    /// along and lose it across.
    pub fn anisotropy(f: &Field, deg: f32, lag: f32) -> (f64, f64) {
        let a = deg.to_radians();
        let u = [a.cos(), a.sin()];
        let n = [-u[1], u[0]];
        let corr = |v: [f32; 2]| {
            let e = f.extent;
            let (mut xs, mut ys) = (vec![], vec![]);
            for y in 0..f.h {
                for x in 0..f.w {
                    let p = e.world_at(x, y, f.w, f.h);
                    let q = [p[0] + v[0] * lag, p[1] + v[1] * lag];
                    let inside = (0..2).all(|i| {
                        q[i] > e.origin_m[i] + lag * 0.1
                            && q[i] < e.origin_m[i] + e.size_m[i] - lag * 0.1
                    });
                    if inside {
                        xs.push(f.get(x, y) as f64);
                        ys.push(f.sample_world(q[0], q[1]) as f64);
                    }
                }
            }
            let m = xs.len() as f64;
            let (mx, my) = (xs.iter().sum::<f64>() / m, ys.iter().sum::<f64>() / m);
            let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
            for (a, b) in xs.iter().zip(&ys) {
                sab += (a - mx) * (b - my);
                saa += (a - mx) * (a - mx);
                sbb += (b - my) * (b - my);
            }
            sab / (saa * sbb).sqrt()
        };
        (corr(u), corr(n))
    }

    /// The largest step between neighbouring cells, as a share of the field's range.
    pub fn worst_step(f: &Field) -> f32 {
        let (lo, hi) = f.min_max();
        let mut worst = 0.0f32;
        for y in 0..f.h - 1 {
            for x in 0..f.w - 1 {
                let v = f.get(x, y);
                worst = worst
                    .max((f.get(x + 1, y) - v).abs())
                    .max((f.get(x, y + 1) - v).abs());
            }
        }
        worst / (hi - lo).max(1e-6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::Fractal;

    fn f() -> Fractal {
        Fractal {
            octaves: 5,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 3,
        }
    }

    #[test]
    fn no_strength_is_the_round_pattern_exactly() {
        let n = f();
        for i in 0..50 {
            let (x, y) = (i as f32 * 0.37 - 4.0, i as f32 * 0.21 + 1.0);
            let round = n.fbm(x, y);
            for d in [[1.0, 0.0, 0.0], [0.6, 0.8, 0.0], [0.0, 1.0, 0.0]] {
                let v = stretched(x, y, d, 4.0, 0.0, (-1.0, 1.0), |a, b| n.fbm(a, b));
                assert_eq!(v.to_bits(), round.to_bits());
            }
            // Stretch 1 is round too, at any strength.
            let v = stretched(x, y, [0.6, 0.8, 1.0], 1.0, 0.0, (-1.0, 1.0), |a, b| {
                n.fbm(a, b)
            });
            assert_eq!(v.to_bits(), round.to_bits());
        }
    }

    #[test]
    fn weights_are_sign_free_and_change_smoothly_with_the_angle() {
        for i in 0..720 {
            let a = i as f32 * 0.5f32.to_radians();
            let d = [a.cos(), a.sin(), 0.8];
            let neg = [-d[0], -d[1], 0.8];
            let (r, k0, w0, k1, w1) = weights(d);
            let (r2, j0, v0, j1, v1) = weights(neg);
            assert!((r - 0.2).abs() < 1e-6 && (r2 - 0.2).abs() < 1e-6);
            assert!((w0 + w1 - 0.8).abs() < 1e-5);
            // The same mix of the same axes, whichever way the arrow points.
            let mix = |k0: u32, w0: f32, k1: u32, w1: f32| {
                let mut m = [0.0f32; BINS as usize];
                m[k0 as usize] += w0;
                m[k1 as usize] += w1;
                m
            };
            let (m1, m2) = (mix(k0, w0, k1, w1), mix(j0, v0, j1, v1));
            for k in 0..BINS as usize {
                assert!((m1[k] - m2[k]).abs() < 1e-4, "{i}: {m1:?} vs {m2:?}");
            }
        }
        // Across a fixed axis the weights hand over without a jump.
        let eps = 1e-4f32;
        let at = |a: f32| {
            let (_, k0, w0, k1, w1) = weights([a.cos(), a.sin(), 1.0]);
            let mut m = [0.0f32; BINS as usize];
            m[k0 as usize] += w0;
            m[k1 as usize] += w1;
            m
        };
        let edge = std::f32::consts::PI / BINS as f32 * 3.0;
        let (lo, hi) = (at(edge - eps), at(edge + eps));
        for k in 0..BINS as usize {
            assert!((lo[k] - hi[k]).abs() < 1e-2, "{lo:?} vs {hi:?}");
        }
    }

    #[test]
    fn the_preview_colour_is_the_same_for_both_ends_and_dark_without_strength() {
        for i in 0..36 {
            let a = (i as f32 * 10.0).to_radians();
            let d = [a.cos(), a.sin(), 1.0];
            let p = preview_rgb(d);
            let q = preview_rgb([-d[0], -d[1], 1.0]);
            for c in 0..3 {
                assert!((p[c] as i32 - q[c] as i32).abs() <= 1, "{p:?} vs {q:?}");
            }
            assert!(p.contains(&255));
            assert_eq!(preview_rgb([d[0], d[1], 0.0]), [0, 0, 0]);
        }
        assert_ne!(preview_rgb([1.0, 0.0, 1.0]), preview_rgb([0.0, 1.0, 1.0]));
    }

    /// The typical value of each pattern, which `stretched` blends about. Run with
    /// `cargo test -p tir-nodes direction::tests::pattern_means -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn pattern_means() {
        let n = Fractal {
            octaves: 7,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 1,
        };
        let (mut a, mut b, mut c, mut d, mut e) = (0.0f64, 0.0, 0.0, 0.0, 0.0);
        let k = 400;
        for i in 0..k {
            for j in 0..k {
                let (x, y) = (i as f32 * 0.173, j as f32 * 0.161);
                a += (n.fbm(x, y) * 0.5 + 0.5) as f64;
                b += n.ridged(x, y) as f64;
                c += n.billow(x, y) as f64;
                let (f1, f2) = crate::noise::cells(x, y, 1, 1.0);
                d += f1.clamp(0.0, 1.0) as f64;
                e += (f2 - f1).clamp(0.0, 1.0) as f64;
            }
        }
        let m = (k * k) as f64;
        eprintln!(
            "fbm {} ridged {} billow {} cells {} edges {}",
            a / m,
            b / m,
            c / m,
            d / m,
            e / m
        );
    }
}
