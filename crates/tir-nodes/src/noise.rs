//! Noise primitives as pure functions of world coordinates. Mirrored in `tir-kernels/noise.wgsl`;
//! keep the arithmetic order identical so CPU and GPU agree within float tolerance.
//!
//! Gradient noise after Perlin (2002, "Improving Noise"); fBm / ridged / billow after Musgrave
//! (Ebert et al., *Texturing & Modeling*, 3rd ed.); cellular noise after Worley (SIGGRAPH 1996).
//! Implemented from the descriptions, not from any library source.

use tir_core::hash::{hash_u32, hash2};

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Gradients of the lattice points: 16 directions at (k + ½) × 22.5°, of length √2. None lies
/// along an axis or a diagonal: with an axis gradient at both ends of a lattice edge the noise
/// is zero along the whole edge, and ridged noise (1 − |n|) then lays a crest on that straight
/// lattice line, which erosion turns into ruler-straight ridges and valleys kilometres long.
const GRADS: [[f32; 2]; 16] = [
    [1.387_039_9, 0.275_899_4],
    [1.175_875_6, 0.785_695],
    [0.785_695, 1.175_875_6],
    [0.275_899_4, 1.387_039_9],
    [-0.275_899_4, 1.387_039_9],
    [-0.785_695, 1.175_875_6],
    [-1.175_875_6, 0.785_695],
    [-1.387_039_9, 0.275_899_4],
    [-1.387_039_9, -0.275_899_4],
    [-1.175_875_6, -0.785_695],
    [-0.785_695, -1.175_875_6],
    [-0.275_899_4, -1.387_039_9],
    [0.275_899_4, -1.387_039_9],
    [0.785_695, -1.175_875_6],
    [1.175_875_6, -0.785_695],
    [1.387_039_9, -0.275_899_4],
];

/// The gradient of a lattice point (one of [`GRADS`], chosen by hash) dotted with the offset.
#[inline]
fn grad(ix: i32, iy: i32, seed: u32, dx: f32, dy: f32) -> f32 {
    let h = hash_u32(
        (ix as u32).wrapping_mul(0x9e3779b1)
            ^ (iy as u32).wrapping_mul(0x85ebca77)
            ^ seed.wrapping_mul(0xc2b2ae3d),
    ) & 15;
    let g = GRADS[h as usize];
    g[0] * dx + g[1] * dy
}

/// Gradient noise in roughly [-1, 1].
pub fn gradient(x: f32, y: f32, seed: u32) -> f32 {
    let fx = x.floor();
    let fy = y.floor();
    let (ix, iy) = (fx as i32, fy as i32);
    let (tx, ty) = (x - fx, y - fy);
    let (u, v) = (fade(tx), fade(ty));
    let n00 = grad(ix, iy, seed, tx, ty);
    let n10 = grad(ix + 1, iy, seed, tx - 1.0, ty);
    let n01 = grad(ix, iy + 1, seed, tx, ty - 1.0);
    let n11 = grad(ix + 1, iy + 1, seed, tx - 1.0, ty - 1.0);
    lerp(lerp(n00, n10, u), lerp(n01, n11, u), v) * std::f32::consts::FRAC_1_SQRT_2
}

pub struct Fractal {
    pub octaves: u32,
    pub lacunarity: f32,
    pub gain: f32,
    pub seed: u32,
}

impl Fractal {
    /// Standard fBm in roughly [-1, 1].
    pub fn fbm(&self, x: f32, y: f32) -> f32 {
        let mut sum = 0.0;
        let mut amp = 1.0;
        let mut norm = 0.0;
        let (mut px, mut py) = (x, y);
        for o in 0..self.octaves {
            sum += gradient(px, py, self.seed.wrapping_add(o * 1013)) * amp;
            norm += amp;
            amp *= self.gain;
            px *= self.lacunarity;
            py *= self.lacunarity;
        }
        sum / norm
    }

    /// Ridged multifractal in [0, 1]: sharp crests.
    pub fn ridged(&self, x: f32, y: f32) -> f32 {
        let mut sum = 0.0;
        let mut amp = 1.0;
        let mut norm = 0.0;
        let mut weight = 1.0f32;
        let (mut px, mut py) = (x, y);
        for o in 0..self.octaves {
            let n = 1.0 - gradient(px, py, self.seed.wrapping_add(o * 1013)).abs();
            let n = n * n * weight;
            weight = (n * 2.0).clamp(0.0, 1.0);
            sum += n * amp;
            norm += amp;
            amp *= self.gain;
            px *= self.lacunarity;
            py *= self.lacunarity;
        }
        (sum / norm).clamp(0.0, 1.0)
    }

    /// Billow in [0, 1]: rounded, puffy forms.
    pub fn billow(&self, x: f32, y: f32) -> f32 {
        let mut sum = 0.0;
        let mut amp = 1.0;
        let mut norm = 0.0;
        let (mut px, mut py) = (x, y);
        for o in 0..self.octaves {
            sum += gradient(px, py, self.seed.wrapping_add(o * 1013)).abs() * amp;
            norm += amp;
            amp *= self.gain;
            px *= self.lacunarity;
            py *= self.lacunarity;
        }
        (sum / norm).clamp(0.0, 1.0)
    }
}

/// A per-cell random value in [0, 1) for the Worley cell containing (x, y), plus the F1
/// distance, for patchwork colouring.
pub fn cell_id(x: f32, y: f32, seed: u32, jitter: f32) -> (f32, f32) {
    let (id, p) = cell_point(x, y, seed, jitter);
    (
        id,
        ((p[0] - x) * (p[0] - x) + (p[1] - y) * (p[1] - y)).sqrt(),
    )
}

/// The Worley cell containing (x, y): its random value in [0, 1) and its feature point (in the
/// same units as x and y).
pub fn cell_point(x: f32, y: f32, seed: u32, jitter: f32) -> (f32, [f32; 2]) {
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let mut f1 = f32::INFINITY;
    let mut id = 0.0;
    let mut at = [x, y];
    for oy in -1..=1 {
        for ox in -1..=1 {
            let (cx, cy) = (ix + ox, iy + oy);
            let jx = hash2(cx, cy, seed);
            let jy = hash2(cx, cy, seed ^ 0x5bd1e995);
            let px = cx as f32 + 0.5 + (jx - 0.5) * jitter;
            let py = cy as f32 + 0.5 + (jy - 0.5) * jitter;
            let d = (px - x) * (px - x) + (py - y) * (py - y);
            if d < f1 {
                f1 = d;
                id = hash2(cx, cy, seed ^ 0x2545);
                at = [px, py];
            }
        }
    }
    (id, at)
}

/// The three Worley cells nearest (x, y), nearest first: each one's random value in [0, 1) (as
/// `cell_point` gives it) and its feature point.
pub fn three_cells(x: f32, y: f32, seed: u32, jitter: f32) -> [(f32, [f32; 2]); 3] {
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let mut best = [(f32::INFINITY, 0.0, [x, y]); 3];
    for oy in -1..=1 {
        for ox in -1..=1 {
            let (cx, cy) = (ix + ox, iy + oy);
            let jx = hash2(cx, cy, seed);
            let jy = hash2(cx, cy, seed ^ 0x5bd1e995);
            let px = cx as f32 + 0.5 + (jx - 0.5) * jitter;
            let py = cy as f32 + 0.5 + (jy - 0.5) * jitter;
            let d = (px - x) * (px - x) + (py - y) * (py - y);
            let c = (d, hash2(cx, cy, seed ^ 0x2545), [px, py]);
            if let Some(k) = best.iter().position(|b| d < b.0) {
                best.copy_within(k..2, k + 1);
                best[k] = c;
            }
        }
    }
    best.map(|(_, id, p)| (id, p))
}

/// Cellular (Worley) noise: returns (F1, F2) distances in cell units.
pub fn cells(x: f32, y: f32, seed: u32, jitter: f32) -> (f32, f32) {
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let mut f1 = f32::INFINITY;
    let mut f2 = f32::INFINITY;
    for oy in -1..=1 {
        for ox in -1..=1 {
            let (cx, cy) = (ix + ox, iy + oy);
            let jx = hash2(cx, cy, seed);
            let jy = hash2(cx, cy, seed ^ 0x5bd1e995);
            let px = cx as f32 + 0.5 + (jx - 0.5) * jitter;
            let py = cy as f32 + 0.5 + (jy - 0.5) * jitter;
            let d = ((px - x) * (px - x) + (py - y) * (py - y)).sqrt();
            if d < f1 {
                f2 = f1;
                f1 = d;
            } else if d < f2 {
                f2 = d;
            }
        }
    }
    (f1, f2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_noise_is_bounded_and_seeded() {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for i in 0..200 {
            for j in 0..200 {
                let v = gradient(i as f32 * 0.37, j as f32 * 0.29, 5);
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        assert!(
            lo >= -1.0 && hi <= 1.0 && hi > 0.3 && lo < -0.3,
            "range {lo}..{hi}"
        );
        assert_ne!(gradient(1.3, 2.7, 1), gradient(1.3, 2.7, 2));
        assert_eq!(gradient(1.3, 2.7, 1), gradient(1.3, 2.7, 1));
    }

    #[test]
    fn no_lattice_line_is_a_zero_line() {
        // The axis gradients the noise had before made it zero along a whole lattice edge one
        // edge in sixteen; ridged noise put a ruler-straight crest there.
        let mut zero_edges = 0;
        for i in -40..40 {
            for j in -40..40 {
                let along = |t: f32| gradient(i as f32, j as f32 + t, 3).abs();
                if (1..10).all(|k| along(k as f32 / 10.0) < 1e-6) {
                    zero_edges += 1;
                }
            }
        }
        assert_eq!(zero_edges, 0);
    }

    #[test]
    fn the_new_gradients_keep_the_noise_statistics() {
        // The gradient set before (4 diagonals and 4 axes, all of length √2) as the reference.
        let old = |x: f32, y: f32, seed: u32| {
            let g = |ix: i32, iy: i32, dx: f32, dy: f32| -> f32 {
                let h = hash_u32(
                    (ix as u32).wrapping_mul(0x9e3779b1)
                        ^ (iy as u32).wrapping_mul(0x85ebca77)
                        ^ seed.wrapping_mul(0xc2b2ae3d),
                ) & 7;
                let r = std::f32::consts::SQRT_2;
                [
                    dx + dy,
                    dx - dy,
                    -dx + dy,
                    -dx - dy,
                    dx * r,
                    -dx * r,
                    dy * r,
                    -dy * r,
                ][h as usize]
            };
            let (fx, fy) = (x.floor(), y.floor());
            let (ix, iy, tx, ty) = (fx as i32, fy as i32, x - fx, y - fy);
            let (u, v) = (fade(tx), fade(ty));
            let a = lerp(g(ix, iy, tx, ty), g(ix + 1, iy, tx - 1.0, ty), u);
            let b = lerp(
                g(ix, iy + 1, tx, ty - 1.0),
                g(ix + 1, iy + 1, tx - 1.0, ty - 1.0),
                u,
            );
            lerp(a, b, v) * std::f32::consts::FRAC_1_SQRT_2
        };
        let stats = |f: &dyn Fn(f32, f32) -> f32| {
            let (mut s, mut s2, mut lo, mut hi) =
                (0.0f64, 0.0f64, f32::INFINITY, f32::NEG_INFINITY);
            let n = 400 * 400;
            for i in 0..400 {
                for j in 0..400 {
                    let v = f(i as f32 * 0.173, j as f32 * 0.131);
                    s += v as f64;
                    s2 += (v * v) as f64;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            let mean = s / n as f64;
            ((s2 / n as f64 - mean * mean).sqrt(), mean, lo, hi)
        };
        let (sn, mn, lon, hin) = stats(&|x, y| gradient(x, y, 11));
        let (so, mo, loo, hio) = stats(&|x, y| old(x, y, 11));
        eprintln!(
            "new: sd {sn:.4} mean {mn:.4} range {lon:.3}..{hin:.3}; old: sd {so:.4} mean {mo:.4} range {loo:.3}..{hio:.3}"
        );
        assert!(
            (sn / so - 1.0).abs() < 0.1,
            "spread {sn:.4} against {so:.4}"
        );
        assert!(mn.abs() < 0.02 && lon >= -1.0 && hin <= 1.0);
    }

    #[test]
    fn fractals_stay_in_range() {
        let f = Fractal {
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 9,
        };
        for i in 0..100 {
            let (x, y) = (i as f32 * 0.113, i as f32 * 0.071);
            assert!((-1.0..=1.0).contains(&f.fbm(x, y)));
            assert!((0.0..=1.0).contains(&f.ridged(x, y)));
            assert!((0.0..=1.0).contains(&f.billow(x, y)));
        }
        let (f1, f2) = cells(3.3, 4.4, 1, 1.0);
        assert!(f1 >= 0.0 && f2 >= f1);
    }
}
