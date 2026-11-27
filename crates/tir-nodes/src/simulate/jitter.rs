//! The irregular point set Landscape Erosion grows its valleys on: one point per coarse cell,
//! moved off the cell's centre by a smooth warp and a random jitter.
//!
//! On a square grid every flow path is a chain of steps along the grid's axes and diagonals, and
//! a chain of equal steps is a ruled line. However the receivers are drawn, the incision a
//! channel makes deepens the groove it runs in, so channels lock on to those eight directions
//! and valleys run ruler-straight for kilometres (Red Blob Games, "Procedural river drainage
//! basins", §7.3). An irregular point set has no preferred direction (Cordonnier, Braun, Cani,
//! Benes, Galin, Peytavie & Guérin, "Large Scale Terrain Generation from Tectonic Uplift and
//! Fluvial Erosion", Computer Graphics Forum 35(2), 2016; Schott, Paris, Fournier, Guérin &
//! Galin, "Large-scale terrain authoring through interactive erosion simulation", ACM ToG
//! 42(5), 2023): here each point keeps its cell's eight neighbours, but every height is the
//! ground at the point, and every slope and distance runs between the true positions, so the
//! steps of a path point every way.
//!
//! Jitter alone is not enough: a row of jittered points is still a chain of nearly collinear
//! edges, and a groove that forms along one stays on it (on a plane falling 4° off an axis the
//! valleys came out at 2.4°, in 30-cell straight runs). A smooth warp of a few cells over a
//! kilometre or so ([`WARP_CELLS`], [`WARP_WAVELENGTH_CELLS`]) bends every row and column into
//! a gentle curve, so a channel that does follow one wanders as a real one does (on that plane
//! the valleys came out at 4°, wavy). The warp is smooth, so the routing surface, the hollow
//! filling, the hillslope diffusion and the talus work on the cell indices unchanged: at the
//! scale of a cell their error is the warp's local stretch and the jitter. Across the map edge
//! the warp fades out within [`WARP_EDGE_CELLS`], so the border points stay on the border.
//! Warp and jitter depend on the world position and the node's seed (and, near the edge, on
//! where the edge is), never on the output resolution.

use crate::simulate::flow::ROUTING_DEFAULT_SEED;
use rayon::prelude::*;
use tir_core::Extent;
use tir_core::hash::{derive_seed, hash2};

/// Largest random offset of a point from its warped position, in cells along each axis.
pub const JITTER: f32 = 0.3;

/// Largest warp of a point from its cell's centre, in cells along each axis.
pub const WARP_CELLS: f32 = 2.5;

/// Wavelength of the warp's broadest swells, in cells.
pub const WARP_WAVELENGTH_CELLS: f32 = 24.0;

/// Cells over which the warp across the map edge fades out.
pub const WARP_EDGE_CELLS: f32 = 6.0;

/// Seed of the offsets at the default node seed.
const JITTER_SEED: u32 = 0x6a69_7474;

/// Spread (cells) of the Gaussian weights that lay values at the points back on the cell
/// centres.
pub const GATHER_SIGMA: f32 = 0.5;

/// Cells around a cell's own point searched for the points near its centre.
const GATHER_REACH: i64 = 3;

/// One point per cell of a `w`×`h` grid, each moved off the cell's centre.
pub struct Jitter {
    w: usize,
    h: usize,
    /// Offset of each point from its cell's centre, in cells.
    off: Vec<[f32; 2]>,
}

impl Jitter {
    /// The points of the `w`×`h` grid over `extent` for a node's `seed`: the warp is smooth
    /// noise at the cell's world position, the jitter a hash of its world position in cells,
    /// both seeded by `seed`.
    pub fn new(w: u32, h: u32, extent: Extent, seed: u32) -> Self {
        let mpp = extent.metres_per_px(w).max(1e-6);
        let origin = [
            (extent.origin_m[0] / mpp).round() as i32,
            (extent.origin_m[1] / mpp).round() as i32,
        ];
        let s = derive_seed(JITTER_SEED, seed, ROUTING_DEFAULT_SEED);
        let swell = |k: u32| crate::noise::Fractal {
            octaves: 2,
            lacunarity: 2.0,
            gain: 0.5,
            seed: s.wrapping_add(k),
        };
        let (sx, sy) = (swell(0x51ed_270b), swell(0x2c1b_3c6d));
        let wave = WARP_WAVELENGTH_CELLS * mpp;
        let (wu, hu) = (w, h);
        let (w, h) = (w as usize, h as usize);
        let off = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let p = extent.world_at(x as u32, y as u32, wu, hu);
                let (u, v) = (p[0] / wave, p[1] / wave);
                // fBm seldom leaves ±0.5: doubled, so the warp spans its range.
                let warp =
                    |f: &crate::noise::Fractal| WARP_CELLS * (2.0 * f.fbm(u, v)).clamp(-1.0, 1.0);
                // Distance (cells) from the cell's centre to the map edge, across each axis.
                let edge = |c: usize, n: usize| (c as f32 + 0.5).min(n as f32 - 0.5 - c as f32);
                let fade = |d: f32| crate::util::smoothstep(0.0, WARP_EDGE_CELLS, d);
                let (gx, gy) = (x as i32 + origin[0], y as i32 + origin[1]);
                [
                    warp(&sx) * fade(edge(x, w)) + JITTER * (2.0 * hash2(gx, gy, s) - 1.0),
                    warp(&sy) * fade(edge(y, h))
                        + JITTER * (2.0 * hash2(gx, gy, s ^ 0x5bd1_e995) - 1.0),
                ]
            })
            .collect();
        Jitter { w, h, off }
    }

    /// Offset of point `i` from its cell's centre, in cells.
    #[inline]
    pub fn offset(&self, i: usize) -> [f32; 2] {
        self.off[i]
    }

    /// Position of point `i` in cells (cell centres at index + 0.5).
    #[inline]
    pub fn pos(&self, i: usize) -> [f32; 2] {
        let o = self.off[i];
        [
            (i % self.w) as f32 + 0.5 + o[0],
            (i / self.w) as f32 + 0.5 + o[1],
        ]
    }

    /// The step from point `i` to point `j`, in cells.
    #[inline]
    pub fn step(&self, i: usize, j: usize) -> [f32; 2] {
        let (a, b) = (self.pos(i), self.pos(j));
        [b[0] - a[0], b[1] - a[1]]
    }

    /// Distance from point `i` to point `j`, in cells.
    #[inline]
    pub fn len(&self, i: usize, j: usize) -> f32 {
        let s = self.step(i, j);
        s[0].hypot(s[1])
    }

    /// The points within [`GATHER_REACH`] cells of the points near cell `c`'s centre: their
    /// indices and their offsets from the centre.
    fn near(&self, c: usize) -> impl Iterator<Item = (usize, f32, f32)> + '_ {
        let (w, h) = (self.w as i64, self.h as i64);
        let (cx, cy) = ((c % self.w) as i64, (c / self.w) as i64);
        let (qx, qy) = (cx as f32 + 0.5, cy as f32 + 0.5);
        // The points near the centre lie about the cell's own warp back from it.
        let o = self.off[c];
        let (bx, by) = (cx - o[0].round() as i64, cy - o[1].round() as i64);
        let xs = (bx - GATHER_REACH).max(0)..=(bx + GATHER_REACH).min(w - 1);
        ((by - GATHER_REACH).max(0)..=(by + GATHER_REACH).min(h - 1)).flat_map(move |y| {
            xs.clone().map(move |x| {
                let j = (y * w + x) as usize;
                let p = self.pos(j);
                (j, p[0] - qx, p[1] - qy)
            })
        })
    }

    /// Values at the points laid on the cell centres as the largest within a cell of each
    /// centre (the nearest point's where none is). For drainage area: a channel is a chain of
    /// single points, never more than about 1.5 cells apart, so every centre within a cell of
    /// its course sees it and it comes out as an unbroken band; a weighted mean beads it,
    /// darker where it passes between centres.
    pub fn to_grid_max(&self, v: &[f32]) -> Vec<f32> {
        (0..self.w * self.h)
            .into_par_iter()
            .map(|c| {
                let (mut top, mut nearest) = (f32::NEG_INFINITY, (f32::INFINITY, v[c]));
                for (j, dx, dy) in self.near(c) {
                    let d2 = dx * dx + dy * dy;
                    if d2 <= 1.0 {
                        top = top.max(v[j]);
                    }
                    if d2 < nearest.0 {
                        nearest = (d2, v[j]);
                    }
                }
                if top > f32::NEG_INFINITY {
                    top
                } else {
                    nearest.1
                }
            })
            .collect()
    }

    /// Values at the points laid on the cell centres: at each centre, the plane fitted to the
    /// nearby points by least squares, each weighted by a Gaussian of [`GATHER_SIGMA`] cells
    /// (moving least squares of degree one), so a plane comes back exactly. Where the points
    /// give no plane, their weighted mean.
    pub fn to_grid(&self, v: &[f32]) -> Vec<f32> {
        let k = -0.5 / (GATHER_SIGMA * GATHER_SIGMA);
        (0..self.w * self.h)
            .into_par_iter()
            .map(|c| {
                // Weighted sums for the normal equations of v ≈ a + b·dx + c·dy.
                let mut m = [0.0f64; 6]; // Σw, Σw·dx, Σw·dy, Σw·dx², Σw·dx·dy, Σw·dy²
                let mut r = [0.0f64; 3]; // Σw·v, Σw·v·dx, Σw·v·dy
                for (j, dx, dy) in self.near(c) {
                    let wt = (k * (dx * dx + dy * dy)).exp() as f64;
                    let (dx, dy, vj) = (dx as f64, dy as f64, v[j] as f64);
                    m[0] += wt;
                    m[1] += wt * dx;
                    m[2] += wt * dy;
                    m[3] += wt * dx * dx;
                    m[4] += wt * dx * dy;
                    m[5] += wt * dy * dy;
                    r[0] += wt * vj;
                    r[1] += wt * vj * dx;
                    r[2] += wt * vj * dy;
                }
                if m[0] <= 0.0 {
                    return v[c];
                }
                // Solve [[m0 m1 m2] [m1 m3 m4] [m2 m4 m5]] · [a b c] = r for a (Cramer).
                let det = m[0] * (m[3] * m[5] - m[4] * m[4]) - m[1] * (m[1] * m[5] - m[4] * m[2])
                    + m[2] * (m[1] * m[4] - m[3] * m[2]);
                let det_a = r[0] * (m[3] * m[5] - m[4] * m[4]) - m[1] * (r[1] * m[5] - m[4] * r[2])
                    + m[2] * (r[1] * m[4] - m[3] * r[2]);
                // Ill-conditioned (the points nearly on a line, at the map's corners): the mean.
                if det.abs() > 1e-6 * m[0] * m[0] * m[0] {
                    (det_a / det) as f32
                } else {
                    (r[0] / m[0]) as f32
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_follow_the_world_position_and_the_seed() {
        let a = Jitter::new(64, 64, Extent::square(2560.0), 1);
        let most = WARP_CELLS + JITTER;
        assert!(
            a.off
                .iter()
                .all(|o| o[0].abs() <= most && o[1].abs() <= most)
        );
        // Border points stay near the border line: little but jitter across it.
        for y in 0..64 {
            assert!(a.off[y * 64][0].abs() <= JITTER + 0.1);
        }
        assert_ne!(a.off, Jitter::new(64, 64, Extent::square(2560.0), 2).off);
        // Neighbouring points never come close: the warp is smooth.
        let mut nearest = f32::INFINITY;
        for y in 0..63 {
            for x in 0..63 {
                let i = y * 64 + x;
                nearest = nearest.min(a.len(i, i + 1)).min(a.len(i, i + 64));
            }
        }
        // (0.19 cells at the closest here: warp and jitter never fold the lattice.)
        assert!(nearest > 0.15, "neighbouring points {nearest} cells apart");
        // Away from the edges, a map whose origin lies 4 cells east sees the same jitter 4
        // cells along (the warp fades at the edges, so compare the interior's jitter share).
        let shifted = Extent {
            origin_m: [160.0, 0.0],
            size_m: [2560.0, 2560.0],
        };
        let b = Jitter::new(64, 64, shifted, 1);
        for y in 10..54 {
            for x in 10..50 {
                let (p, q) = (a.off[y * 64 + x + 4], b.off[y * 64 + x]);
                assert!((p[0] - q[0]).abs() < 1e-4 && (p[1] - q[1]).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn to_grid_keeps_a_constant_and_a_plane() {
        let j = Jitter::new(48, 48, Extent::square(1920.0), 3);
        let flat = j.to_grid(&vec![7.0; 48 * 48]);
        assert!(flat.iter().all(|&v| (v - 7.0).abs() < 1e-4));
        let plane: Vec<f32> = (0..48 * 48)
            .map(|i| {
                let p = j.pos(i);
                3.0 * p[0] - 2.0 * p[1]
            })
            .collect();
        let g = j.to_grid(&plane);
        let mut worst = 0.0f32;
        for y in 0..48 {
            for x in 0..48 {
                let want = 3.0 * (x as f32 + 0.5) - 2.0 * (y as f32 + 0.5);
                worst = worst.max((g[y * 48 + x] - want).abs());
            }
        }
        assert!(worst < 1e-2, "plane off by {worst}");
    }
}
