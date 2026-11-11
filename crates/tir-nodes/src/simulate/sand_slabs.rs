//! Sand slabs: crescentic dunes grown by moving sand, not drawn.
//!
//! The cellular model of Werner (1995, "Eolian dunes: computer simulations and attractor
//! interpretation", Geology 23), as Paris et al. (2019, "Desertscapes simulation", Computer
//! Graphics Forum 38) use it for terrain: sand is a stack of slabs on a flat bed. Each step the
//! wind lifts a slab from cells of sand it reaches and carries it a hop downwind, where it lands
//! with a higher chance on sand than on bare ground, so sand gathers into dunes, and always in
//! the wind shadow a dune casts at 15°, so the lee builds a slip face. Sand steeper than the
//! angle of repose avalanches. What grows is what a real field shows: crescentic ridges of
//! uneven height whose crests bend, fork, end and join, with sharp brinks over 33° slip faces,
//! gentle backs and troughs of thinner sand.
//!
//! The grid is periodic and laid out in the wind's frame in units of the dune spacing, so the
//! field is a function of world position and the seed only: every resolution and every part of
//! a cook samples the same sand. Every random draw hashes the seed, the step and the cell;
//! steps are synchronous and heights are whole grains, so the result is the same on any number
//! of threads. The number of steps is fixed; no parameter counts them.

use rayon::prelude::*;
use std::sync::{Arc, Mutex};
use tir_core::hash::hash_u32;

/// Grains per cell of height difference at the angle of repose (33°) between side neighbours.
const REPOSE_GRAINS: i32 = 12;
/// Avalanche passes each step (what is left over slides the next step).
const PASSES: u32 = 4;
/// Steps the final surface averages over: slabs leave it rough at their own size, and the
/// dunes move less than a cell in this many steps.
const AVERAGE: u32 = 4;
/// Chance a slab stops on bare ground; on sand it is 0.6 (Werner 1995 uses 0.4 and 0.6).
const BARE_STICK: f32 = 0.3;
const SAND_STICK: f32 = 0.6;
/// Sand thinner than this (cells) is a film the wind keeps moving, not a cover: bare ground.
const SHEET: f32 = 0.12;
/// Grains in a slab the wind moves.
const SLAB: i32 = 3;
/// Cells to one dune spacing, cells the grid repeats over, the hop length, and steps.
pub(crate) const CELLS_PER_SPACING: f32 = 32.0;
pub(crate) const GRID: usize = 320;
const HOP: f32 = 4.0;
/// Slope of the windward backs (Lancaster 1995: 5-15°).
const BACK_DEG: f32 = 11.0;
/// Slope of a dune's flanks across the wind.
const FLANK_DEG: f32 = 20.0;
const STEPS: u32 = 520;

/// Height of one grain, in cells: `REPOSE_GRAINS` of them over one cell is the angle of repose.
fn grain_cells() -> f32 {
    33f32.to_radians().tan() / REPOSE_GRAINS as f32
}

/// What to grow: a sheet of sand under one wind, which gathers into crescentic ridges, or
/// into barchans where it is thin. Heights are in cells, so slopes are true.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SlabSpec {
    /// Mean sand depth, cells.
    pub depth: f32,
    /// How unevenly the sand lies over the field, 0..1.
    pub vary: f32,
    /// How far the wind swings either way, radians.
    pub spread: f32,
    pub seed: u32,
}

impl SlabSpec {
    /// The sheet before the wind works it, cells: thicker and thinner over broad patches,
    /// with a faint ripple at the dune spacing for the wind to work on.
    fn start(&self) -> Vec<f32> {
        let (n, seed) = (GRID, self.seed);
        let per = (n as f32 / CELLS_PER_SPACING).round();
        (0..n * n)
            .map(|i| {
                let (x, y) = ((i % n) as f32, (i / n) as f32);
                let patch = 0.5 * (wave(seed, 60, x) + wave(seed, 70, y))
                    + 0.5 * wave(seed, 80, x + y) * wave(seed, 90, x - y);
                let d = self.depth * (1.0 + 0.7 * self.vary * patch).max(0.1);
                let ph = per * x / n as f32 + 0.6 * wave(seed, 20, y);
                d * (1.0 + 0.4 * (std::f32::consts::TAU * ph).sin())
            })
            .collect()
    }
}

/// A grown field: sand height (cells) on a `GRID` × `GRID` periodic grid, x downwind.
pub(crate) struct SlabField {
    pub h: Vec<f32>,
    /// The dunes' height, cells: the 98th percentile of the sand.
    pub top: f32,
}

impl SlabField {
    /// Height at fractional cell (`x`, `y`), wrapping round, by Catmull-Rom interpolation.
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        let n = GRID as i64;
        let (fx, fy) = (x.floor(), y.floor());
        let (tx, ty) = (x - fx, y - fy);
        let (ix, iy) = (fx as i64, fy as i64);
        let at = |i: i64, j: i64| self.h[(j.rem_euclid(n) * n + i.rem_euclid(n)) as usize];
        let w = |t: f32| {
            let (t2, t3) = (t * t, t * t * t);
            [
                -0.5 * t3 + t2 - 0.5 * t,
                1.5 * t3 - 2.5 * t2 + 1.0,
                -1.5 * t3 + 2.0 * t2 + 0.5 * t,
                0.5 * t3 - 0.5 * t2,
            ]
        };
        let (wx, wy) = (w(tx), w(ty));
        let mut s = 0.0;
        for (j, wyj) in wy.iter().enumerate() {
            let mut r = 0.0;
            for (i, wxi) in wx.iter().enumerate() {
                r += wxi * at(ix + i as i64 - 1, iy + j as i64 - 1);
            }
            s += wyj * r;
        }
        s
    }
}

/// A uniform 0..1 draw for `cell` at `step`, for `purpose`.
#[inline]
fn rnd(seed: u32, step: u32, cell: u32, purpose: u32) -> f32 {
    let h = hash_u32(
        hash_u32(seed ^ purpose.wrapping_mul(0x9e37_79b9))
            ^ step.wrapping_mul(0x85eb_ca77)
            ^ cell.wrapping_mul(0xc2b2_ae3d),
    );
    (hash_u32(h ^ cell) >> 8) as f32 / 16_777_216.0
}

/// A smooth wave round the grid at `t` (cells): a few whole turns of random phase and size, so
/// it joins up across the wrap. Roughly −1..1.
fn wave(seed: u32, purpose: u32, t: f32) -> f32 {
    let mut v = 0.0;
    for k in 1..=4u32 {
        let a = rnd(seed, 0, k, purpose) / k as f32;
        let ph = rnd(seed, 0, k, purpose + 1) * std::f32::consts::TAU;
        v += a * (std::f32::consts::TAU * k as f32 * t / GRID as f32 + ph).sin();
    }
    v
}

/// The grown field for `spec`, from a small cache: a preview, a build and every node with the
/// same sand share one run.
pub(crate) fn grown(spec: SlabSpec) -> Arc<SlabField> {
    static CACHE: Mutex<Vec<(SlabSpec, Arc<SlabField>)>> = Mutex::new(Vec::new());
    if let Some((_, f)) = CACHE.lock().unwrap().iter().find(|(s, _)| *s == spec) {
        return f.clone();
    }
    let f = Arc::new(grow(spec));
    let mut c = CACHE.lock().unwrap();
    if c.len() >= 8 {
        c.remove(0);
    }
    c.push((spec, f.clone()));
    f
}

/// Grows the field: a sheet of sand, a little uneven, worked by the wind.
pub(crate) fn grow(spec: SlabSpec) -> SlabField {
    let n = GRID;
    let nn = n * n;
    let g = grain_cells();
    let tan_shadow = 15f32.to_radians().tan() / g;
    let seed = spec.seed;
    // The layout, with slab-sized grain.
    let mut h: Vec<i32> = spec
        .start()
        .iter()
        .enumerate()
        .map(|(k, &v)| {
            let r = rnd(seed, 0, k as u32, 1);
            (v / g + (r - 0.5) * SLAB as f32).max(0.0).round() as i32
        })
        .collect();
    let mut shadow = vec![false; nn];
    let mut s = vec![0f32; nn];
    let mut land = vec![u32::MAX; nn];
    let mut next = vec![0i32; nn];
    let mut mean = vec![0f32; nn];
    for step in 1..=STEPS {
        let theta = spec.spread * (2.0 * rnd(seed, step, 0, 2) - 1.0);
        let (ux, uy) = (theta.cos(), theta.sin());
        shade(&h, ux, uy, tan_shadow, &mut s, &mut shadow);
        // Lift and carry: half the cells of sand in the wind lose a slab each step.
        let (hh, sh) = (&h, &shadow);
        land.par_iter_mut().enumerate().for_each(|(k, l)| {
            *l = u32::MAX;
            let ck = k as u32;
            if hh[k] < SLAB || sh[k] || rnd(seed, step, ck, 3) >= 0.5 {
                return;
            }
            let (mut px, mut py) = ((k % n) as f32, (k / n) as f32);
            for hop in 0..24u32 {
                px += HOP * ux;
                py += HOP * uy;
                let jx = (px + rnd(seed, step, ck, 10 + 2 * hop)).floor() as i64;
                let jy = (py + rnd(seed, step, ck, 11 + 2 * hop)).floor() as i64;
                let j = (jy.rem_euclid(n as i64) as usize) * n + jx.rem_euclid(n as i64) as usize;
                let stick = if hh[j] >= SLAB {
                    SAND_STICK
                } else {
                    BARE_STICK
                };
                if sh[j] || hop == 23 || rnd(seed, step, ck, 100 + hop) < stick {
                    *l = j as u32;
                    return;
                }
            }
        });
        for (k, &l) in land.iter().enumerate() {
            if l != u32::MAX {
                h[k] -= SLAB;
                h[l as usize] += SLAB;
            }
        }
        avalanche(&mut h, &mut next, PASSES);
        if step + AVERAGE > STEPS {
            for (m, &v) in mean.iter_mut().zip(&h) {
                *m += v as f32;
            }
        }
    }
    let k = g / AVERAGE as f32;
    let mut h: Vec<f32> = mean.iter().map(|&v| v * k).collect();
    backs(&mut h);
    smooth(&mut h, 8);
    // The last slab or so of sand the wind keeps moving over bare ground is not a cover.
    for v in h.iter_mut() {
        *v = (*v - SHEET).max(0.0);
    }
    let mut sorted = h.clone();
    sorted.sort_by(f32::total_cmp);
    let top = sorted[sorted.len() * 98 / 100];
    SlabField { h, top }
}

/// Lays the windward backs and the flanks at their gentle slopes. The slab model has no wind
/// speed-up over a dune (Momiji et al. 2000), so it builds backs and flanks as steep as the
/// slip faces; a real dune stands on sand rising to its crest at `BACK_DEG` from upwind,
/// steepening to `FLANK_DEG` from either side. Every cell is raised to the lowest that slope
/// allows below the sand downwind and to the side of it; the slip faces, downwind of the
/// crests, are left as the avalanches made them.
fn backs(h: &mut [f32]) {
    let n = GRID;
    let (back, flank) = (BACK_DEG.to_radians(), FLANK_DEG.to_radians());
    // Steps to cells downwind (x+) and to the side, and the fall over each.
    let steps: Vec<(usize, usize, f32)> =
        [(1, 0), (1, 1), (1, -1), (2, 1), (2, -1), (1, 2), (1, -2)]
            .iter()
            .map(|&(dx, dy): &(i64, i64)| {
                let phi = (dy.abs() as f32).atan2(dx as f32) / std::f32::consts::FRAC_PI_2;
                let slope = (back + (flank - back) * phi).tan();
                let len = ((dx * dx + dy * dy) as f32).sqrt();
                (dx as usize, dy.rem_euclid(n as i64) as usize, len * slope)
            })
            .collect();
    let side = flank.tan();
    // Columns from downwind to upwind, twice round so the slopes reach across the wrap.
    for _ in 0..2 {
        for x in (0..n).rev() {
            for y in 0..n {
                let mut v = h[y * n + x];
                for &(dx, dy, fall) in &steps {
                    v = v.max(h[((y + dy) % n) * n + (x + dx) % n] - fall);
                }
                h[y * n + x] = v;
            }
            // Along the column, both ways.
            for pass in 0..2 {
                for i in 0..2 * n {
                    let y = if pass == 0 { i % n } else { n - 1 - i % n };
                    let prev = if pass == 0 {
                        (y + n - 1) % n
                    } else {
                        (y + 1) % n
                    };
                    let v = h[prev * n + x] - side;
                    if v > h[y * n + x] {
                        h[y * n + x] = v;
                    }
                }
            }
        }
    }
}

/// The neighbours of cell `k` on the wrapping grid: right, left, down, up and the diagonals.
#[inline]
fn around(k: usize) -> [usize; 8] {
    let n = GRID;
    let (x, y) = (k % n, k / n);
    let (xr, xl) = (
        if x + 1 == n { 0 } else { x + 1 },
        if x == 0 { n - 1 } else { x - 1 },
    );
    let (yd, yu) = (
        if y + 1 == n { 0 } else { y + 1 },
        if y == 0 { n - 1 } else { y - 1 },
    );
    [
        y * n + xr,
        y * n + xl,
        yd * n + x,
        yu * n + x,
        yd * n + xr,
        yu * n + xl,
        yu * n + xr,
        yd * n + xl,
    ]
}

/// Marks the cells in the wind shadow of the sand upwind: below a line falling at `tan`
/// (grains per cell) from some cell upwind. `s` is scratch.
fn shade(h: &[i32], ux: f32, uy: f32, tan: f32, s: &mut [f32], out: &mut [bool]) {
    let n = GRID;
    // March along the axis the wind runs closest to a whole cell at a time, reading the line
    // before between its two nearest cells.
    let along_x = ux.abs() >= uy.abs();
    let (major, minor) = if along_x { (ux, uy) } else { (uy, ux) };
    let k = minor / major.abs();
    let drop = tan * (1.0 + k * k).sqrt();
    let idx = |m: usize, q: usize| -> usize {
        let m = if major > 0.0 { m } else { n - 1 - m };
        if along_x { q * n + m } else { m * n + q }
    };
    s.fill(f32::NEG_INFINITY);
    // Twice round, so the shadow cast across the wrap is in.
    for lap in 0..2 {
        for m in 0..n {
            if lap == 0 && m == 0 {
                continue;
            }
            let pm = (m + n - 1) % n;
            for q in 0..n {
                let pq = q as f32 - k;
                let q0 = pq.floor();
                let t = pq - q0;
                let q0 = (q0 as i64).rem_euclid(n as i64) as usize;
                let q1 = if q0 + 1 == n { 0 } else { q0 + 1 };
                let (a, b) = (idx(pm, q0), idx(pm, q1));
                let up = (h[a] as f32).max(s[a]) * (1.0 - t) + (h[b] as f32).max(s[b]) * t;
                s[idx(m, q)] = up - drop;
            }
        }
    }
    for (o, (&sv, &hv)) in out.iter_mut().zip(s.iter().zip(h)) {
        *o = sv > hv as f32;
    }
}

/// Lets sand steeper than the angle of repose slide to lower neighbours, all cells at once,
/// until none is or `passes` run out.
fn avalanche(h: &mut [i32], next: &mut [i32], passes: u32) {
    let side = REPOSE_GRAINS;
    let diag = (REPOSE_GRAINS as f32 * std::f32::consts::SQRT_2).round() as i32;
    let flux = |d: i32, i: usize| {
        let e = d - if i < 4 { side } else { diag };
        if e > 0 { (e + 9) / 10 } else { 0 }
    };
    for _ in 0..passes {
        let hh: &[i32] = h;
        let moved = next
            .par_chunks_mut(GRID)
            .enumerate()
            .map(|(y, row)| {
                let mut any = false;
                for (x, out) in row.iter_mut().enumerate() {
                    let k = y * GRID + x;
                    let c = hh[k];
                    let mut v = c;
                    for (i, j) in around(k).into_iter().enumerate() {
                        let o = hh[j];
                        v += flux(o - c, i) - flux(c - o, i);
                    }
                    any |= v != c;
                    *out = v;
                }
                any
            })
            .reduce(|| false, |a, b| a || b);
        h.copy_from_slice(next);
        if !moved {
            break;
        }
    }
}

/// Evens out the grain the slabs leave, and the dunes too small to hold a slip face of their
/// own, keeping the slip faces of the dunes sharp: a cell takes the mean of itself and its side
/// neighbours, except across a step steeper than 20° on a dune's slip face (steeper than 28°
/// with nearly two cells of relief round it).
fn smooth(h: &mut [f32], passes: u32) {
    let gentle = 20f32.to_radians().tan();
    let steep = 28f32.to_radians().tan();
    let n = GRID;
    // Relief round each cell, over five cells.
    let face: Vec<bool> = (0..h.len())
        .into_par_iter()
        .map(|k| {
            let (x, y) = (k % n, k / n);
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for dy in 0..5 {
                for dx in 0..5 {
                    let v = h[((y + n + dy - 2) % n) * n + (x + n + dx - 2) % n];
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            let c = h[k];
            let steep = around(k)[..4].iter().any(|&j| (h[j] - c).abs() > steep);
            steep && hi - lo > 1.8
        })
        .collect();
    let mut next = vec![0f32; h.len()];
    for pass in 0..passes {
        let hh: &[f32] = h;
        // The first passes even out the steps slabs leave on the faces too.
        let all = pass < 2;
        next.par_iter_mut().enumerate().for_each(|(k, o)| {
            let c = hh[k];
            let (mut sum, mut w) = (c, 1.0);
            for &j in &around(k)[..4] {
                if all || (hh[j] - c).abs() < gentle || !(face[k] || face[j]) {
                    sum += hh[j];
                    w += 1.0;
                }
            }
            *o = sum / w;
        });
        h.copy_from_slice(&next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(seed: u32) -> SlabSpec {
        SlabSpec {
            depth: 1.0,
            vary: 0.5,
            spread: 0.3,
            seed,
        }
    }

    /// Byte-identical on one thread and on many; another seed grows other dunes.
    #[test]
    fn the_same_sand_on_any_number_of_threads() {
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| grow(spec(3)));
        let many = grow(spec(3));
        assert!(
            one.h
                .iter()
                .zip(&many.h)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        assert!(grown(spec(4)).h != many.h);
    }

    /// Writes a hillshade of a grown field for eyeballing: `cargo test --release -p tir-nodes
    /// sand_slabs::tests::dump -- --ignored --nocapture` with TIR_DUNE_DUMP set to a folder.
    #[test]
    #[ignore]
    fn dump() {
        let Ok(dir) = std::env::var("TIR_DUNE_DUMP") else {
            return;
        };
        for (name, depth) in [("thin", 0.5), ("plenty", 1.2)] {
            let t = std::time::Instant::now();
            let f = grow(SlabSpec {
                depth,
                vary: 0.6,
                spread: 0.3,
                seed: 1,
            });
            eprintln!("{name}: {:?}", t.elapsed());
            write_shade(&f, &format!("{dir}/{name}.png"));
        }
    }

    fn write_shade(f: &SlabField, path: &str) {
        let n = GRID;
        let (lo, hi) =
            f.h.iter()
                .fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        let mut sorted = f.h.clone();
        sorted.sort_by(f32::total_cmp);
        eprintln!(
            "height {lo:.2}..{hi:.2} cells, p50 {:.2} p95 {:.2}",
            sorted[sorted.len() / 2],
            sorted[sorted.len() * 95 / 100]
        );
        let mut img = image::RgbImage::new(n as u32, n as u32);
        for y in 0..n {
            for x in 0..n {
                let at = |i: usize, j: usize| f.h[(j % n) * n + (i % n)];
                let gx = at(x + 1, y) - at(x + n - 1, y);
                let gy = at(x, y + 1) - at(x, y + n - 1);
                let (lx, ly, lz) = (-0.8f32, -0.3f32, 0.5f32);
                let (nx, ny, nz) = (-gx * 0.5, -gy * 0.5, 1.0);
                let l = (nx * nx + ny * ny + nz * nz).sqrt();
                let d = ((nx * lx + ny * ly + nz * lz) / l / (lx * lx + ly * ly + lz * lz).sqrt())
                    .max(0.0);
                let t = (at(x, y) - lo) / (hi - lo).max(1e-6);
                let v = (40.0 + 215.0 * d) * (0.75 + 0.25 * t);
                let c = |m: f32| (v * m).min(255.0) as u8;
                img.put_pixel(x as u32, y as u32, image::Rgb([c(1.0), c(0.8), c(0.6)]));
            }
        }
        img.save(path).unwrap();
    }
}
