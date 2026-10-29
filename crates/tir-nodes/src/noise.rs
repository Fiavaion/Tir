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

/// Unit gradient for a lattice point, one of 8 directions chosen by hash.
#[inline]
fn grad(ix: i32, iy: i32, seed: u32, dx: f32, dy: f32) -> f32 {
    let h = hash_u32(
        (ix as u32).wrapping_mul(0x9e3779b1)
            ^ (iy as u32).wrapping_mul(0x85ebca77)
            ^ seed.wrapping_mul(0xc2b2ae3d),
    ) & 7;
    match h {
        0 => dx + dy,
        1 => dx - dy,
        2 => -dx + dy,
        3 => -dx - dy,
        4 => dx * std::f32::consts::SQRT_2,
        5 => -dx * std::f32::consts::SQRT_2,
        6 => dy * std::f32::consts::SQRT_2,
        _ => -dy * std::f32::consts::SQRT_2,
    }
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
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let mut f1 = f32::INFINITY;
    let mut id = 0.0;
    for oy in -1..=1 {
        for ox in -1..=1 {
            let (cx, cy) = (ix + ox, iy + oy);
            let jx = hash2(cx, cy, seed);
            let jy = hash2(cx, cy, seed ^ 0x5bd1e995);
            let px = cx as f32 + 0.5 + (jx - 0.5) * jitter;
            let py = cy as f32 + 0.5 + (jy - 0.5) * jitter;
            let d = ((px - x) * (px - x) + (py - y) * (py - y)).sqrt();
            if d < f1 {
                f1 = d;
                id = hash2(cx, cy, seed ^ 0x2545);
            }
        }
    }
    (id, f1)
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
