//! Solid noise: patterns of a point in space (x, y and height, all metres), for detail laid out
//! on rock faces. A pattern of plan position alone is stretched up a steep face, one plan metre
//! there spanning many metres of height, so every crag and groove is drawn out into a vertical
//! streak. Sampled where the ground surface cuts through it, a solid pattern has features of the
//! same size on a wall as on gentle ground, and anything that follows height (beds, ledges)
//! runs level along the face. This is the solid texturing of Peachey and Perlin (SIGGRAPH 1985).
//!
//! Gradient noise after Perlin (2002, "Improving Noise"), with the eight cube-diagonal gradients
//! (none has a zero component, so no lattice edge is zero all along: see [`crate::noise`]) and the
//! space turned by a fixed rotation first, so the lattice's planes do not lie level with height
//! contours. Cellular noise after Worley (SIGGRAPH 1996). Implemented from the descriptions.

use tir_core::hash::{hash_u32, hash2};

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// A fixed rotation (about 37° about the axis (1, 2, 3)/√14), so no lattice plane is level.
const ROT: [[f32; 3]; 3] = [
    [0.813_018_7, -0.453_759_1, 0.364_833_2],
    [0.511_291_8, 0.856_168_2, -0.074_542_8],
    [-0.278_534_1, 0.247_140_9, 0.928_084_1],
];

#[inline]
fn turn(x: f32, y: f32, z: f32) -> (f32, f32, f32) {
    (
        ROT[0][0] * x + ROT[0][1] * y + ROT[0][2] * z,
        ROT[1][0] * x + ROT[1][1] * y + ROT[1][2] * z,
        ROT[2][0] * x + ROT[2][1] * y + ROT[2][2] * z,
    )
}

#[inline]
fn lattice_hash(ix: i32, iy: i32, iz: i32, seed: u32) -> u32 {
    hash_u32(
        (ix as u32).wrapping_mul(0x9e37_79b1)
            ^ (iy as u32).wrapping_mul(0x85eb_ca77)
            ^ (iz as u32).wrapping_mul(0x27d4_eb2f)
            ^ seed.wrapping_mul(0xc2b2_ae3d),
    )
}

#[inline]
fn grad(ix: i32, iy: i32, iz: i32, seed: u32, dx: f32, dy: f32, dz: f32) -> f32 {
    let h = lattice_hash(ix, iy, iz, seed);
    let sx = if h & 1 == 0 { dx } else { -dx };
    let sy = if h & 2 == 0 { dy } else { -dy };
    let sz = if h & 4 == 0 { dz } else { -dz };
    sx + sy + sz
}

/// Solid gradient noise in roughly [-1, 1], at a point in noise units.
pub fn gradient3(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let (x, y, z) = turn(x, y, z);
    let (fx, fy, fz) = (x.floor(), y.floor(), z.floor());
    let (ix, iy, iz) = (fx as i32, fy as i32, fz as i32);
    let (tx, ty, tz) = (x - fx, y - fy, z - fz);
    let (u, v, w) = (fade(tx), fade(ty), fade(tz));
    let g = |a: i32, b: i32, c: i32| {
        grad(
            ix + a,
            iy + b,
            iz + c,
            seed,
            tx - a as f32,
            ty - b as f32,
            tz - c as f32,
        )
    };
    let x00 = lerp(g(0, 0, 0), g(1, 0, 0), u);
    let x10 = lerp(g(0, 1, 0), g(1, 1, 0), u);
    let x01 = lerp(g(0, 0, 1), g(1, 0, 1), u);
    let x11 = lerp(g(0, 1, 1), g(1, 1, 1), u);
    // The cube-diagonal gradients reach about ±1.5 at most; scaled to about ±1.
    lerp(lerp(x00, x10, v), lerp(x01, x11, v), w) * 0.66
}

/// fBm of [`gradient3`] in roughly [-1, 1]: `octaves`, each twice as fine and half as strong.
pub fn fbm3(octaves: u32, x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut k) = (0.0, 1.0, 0.0, 1.0);
    for o in 0..octaves {
        sum += gradient3(x * k, y * k, z * k, seed.wrapping_add(o * 1013)) * amp;
        norm += amp;
        amp *= 0.5;
        k *= 2.0;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

/// Ridged multifractal of [`gradient3`] in [0, 1]: sharp crests, as [`crate::noise::Fractal::ridged`].
pub fn ridged3(octaves: u32, x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut k, mut weight) = (0.0, 1.0, 0.0, 1.0, 1.0f32);
    for o in 0..octaves {
        let n = 1.0 - gradient3(x * k, y * k, z * k, seed.wrapping_add(o * 1013)).abs();
        let n = n * n * weight;
        weight = (n * 2.0).clamp(0.0, 1.0);
        sum += n * amp;
        norm += amp;
        amp *= 0.5;
        k *= 2.0;
    }
    if norm > 0.0 {
        (sum / norm).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// The solid Worley cell holding a point (noise units, not turned): its random value in [0, 1).
pub fn cell_id3(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let (ix, iy, iz) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
    let mut best = f32::INFINITY;
    let mut id = 0.0;
    for oz in -1..=1 {
        for oy in -1..=1 {
            for ox in -1..=1 {
                let (cx, cy, cz) = (ix + ox, iy + oy, iz + oz);
                let s = seed ^ (cz as u32).wrapping_mul(0x68e3_1da4);
                let px = cx as f32 + hash2(cx, cy, s);
                let py = cy as f32 + hash2(cx, cy, s ^ 0x5bd1_e995);
                let pz = cz as f32 + hash2(cx, cy, s ^ 0x7f4a_7c15);
                let d = (px - x) * (px - x) + (py - y) * (py - y) + (pz - z) * (pz - z);
                if d < best {
                    best = d;
                    id = hash2(cx, cy, s ^ 0x2545_f491);
                }
            }
        }
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rotation_is_a_rotation() {
        for (i, a) in ROT.iter().enumerate() {
            for (j, b) in ROT.iter().enumerate() {
                let d: f32 = a.iter().zip(b).map(|(p, q)| p * q).sum();
                let want = if i == j { 1.0 } else { 0.0 };
                assert!((d - want).abs() < 1e-4, "{i} {j}: {d}");
            }
        }
    }

    /// The noise stays in range, averages about zero, and is as varied up the z axis as along x
    /// (the pattern is the same size whichever way a face runs through it).
    #[test]
    fn solid_noise_is_bounded_and_alike_in_every_direction() {
        let (mut sum, mut k) = (0.0f64, 0.0f64);
        let (mut along_x, mut along_z) = (0.0f32, 0.0f32);
        for a in 0..80 {
            for b in 0..80 {
                let (x, y) = (a as f32 * 0.37, b as f32 * 0.41);
                let v = gradient3(x, y, 0.3 * x - 0.2 * y, 7);
                assert!(v.abs() <= 1.0, "{v}");
                sum += v as f64;
                k += 1.0;
                along_x += (gradient3(x + 0.25, y, 5.0, 7) - gradient3(x, y, 5.0, 7)).abs();
                along_z += (gradient3(x, 5.0, y + 0.25, 7) - gradient3(x, 5.0, y, 7)).abs();
            }
        }
        assert!((sum / k).abs() < 0.05, "mean {}", sum / k);
        let r = along_x / along_z;
        assert!((0.8..1.25).contains(&r), "x {along_x} z {along_z}");
        for i in 0..200 {
            let p = i as f32 * 0.731;
            assert!((0.0..=1.0).contains(&ridged3(3, p, -p, 0.5 * p, 3)));
            assert!(fbm3(4, p, 0.3 * p, -p, 3).abs() <= 1.0);
            let id = cell_id3(p, 2.0 * p, -p, 3);
            assert!((0.0..1.0).contains(&id));
        }
    }

    #[test]
    fn the_seed_changes_the_pattern() {
        let differ = (0..100)
            .filter(|&i| {
                let p = i as f32 * 0.53;
                (gradient3(p, 0.7 * p, -p, 1) - gradient3(p, 0.7 * p, -p, 2)).abs() > 0.05
            })
            .count();
        assert!(differ > 60, "{differ}");
    }
}
