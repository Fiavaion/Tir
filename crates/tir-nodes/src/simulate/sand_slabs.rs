//! Sand slabs: dunes grown by moving sand, not drawn.
//!
//! The cellular model of Werner (1995, "Eolian dunes: computer simulations and attractor
//! interpretation", Geology 23), as Paris et al. (2019, "Desertscapes simulation", Computer
//! Graphics Forum 38) use it for terrain: sand is a stack of slabs on a flat bed. Each step the
//! wind lifts a slab from cells of sand it reaches and carries it a hop downwind, where it lands
//! with a higher chance on sand than on bare ground, so sand gathers into dunes, and always in
//! the wind shadow a dune casts at 15°, so the lee builds a slip face. Sand steeper than the
//! angle of repose avalanches. A slab lifted from high on a dune hops further, as the wind
//! speeds up over it (Momiji et al. 2000), which lays the windward backs at a gentle slope.
//! What grows is what a real field shows. Under one wind: crescentic ridges of uneven height
//! whose crests bend, fork, end and join, with sharp brinks over 33° slip faces, or barchans
//! where sand is scarce. Under two winds from either side: long linear ridges along their
//! mean. Under winds from three sides in turn: star dunes, peaks whose arms join into a net.
//! The dunes grow on a coarse grid, then the grid is doubled twice and the sand worked a
//! little more each time, so the brinks are as sharp as the finest grid.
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
/// Cells a slab's hop lengthens by for each cell of height it is lifted from: the wind speeds
/// up over a dune (Momiji et al. 2000, "Simulation of the effect of wind speedup in the
/// formation of transverse dune fields", Earth Surface Processes and Landforms 25), which
/// wears the top of the windward side and lays the back at a gentle slope.
const SPEEDUP: f32 = 0.22;
/// Finer grids: after the dunes have grown, the grid is doubled this many times and the sand
/// worked these many more steps each time, so the brinks are as sharp as the finest grid and
/// smaller dunes start on the backs of the big ones.
const FINE_STEPS: [u32; 2] = [60, 24];
/// Passes of the final evening-out, on the finest grid.
const SMOOTH: u32 = 4;
/// Steps the wind keeps to one direction before it turns, where there is more than one.
const SEASON: u32 = 3;
/// Steps each of a star dune's winds blows for.
const ROUND_SEASON: u32 = 8;
/// Half the angle between the two winds that build linear dunes (Rubin & Hunter 1987: ridges
/// run along the mean of two winds more than 90° apart).
const TWO_HALF_DEG: f32 = 78.0;

/// The winds that work the sand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Winds {
    /// One wind: crescentic ridges across it, or barchans where the sand is thin.
    One,
    /// Two winds in turn from either side of the grid's x axis: linear ridges along it.
    Two,
    /// Winds from three sides in turn: star dunes, peaks joined by crests into a net.
    Round,
}

impl Winds {
    /// Steps on the first grid: forms under several winds take longer to gather.
    fn steps(self) -> u32 {
        match self {
            Winds::One => 520,
            Winds::Two => 900,
            Winds::Round => 1500,
        }
    }
}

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
    pub winds: Winds,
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
                let ph = match self.winds {
                    Winds::One => per * x / n as f32 + 0.6 * wave(seed, 20, y),
                    Winds::Two => per * y / n as f32 + 0.6 * wave(seed, 20, x),
                    Winds::Round => return d,
                };
                d * (1.0 + 0.4 * (std::f32::consts::TAU * ph).sin())
            })
            .collect()
    }

    /// The way the wind blows at `step`, radians from the grid's x axis.
    fn wind(&self, step: u32) -> f32 {
        let swing = self.spread * (2.0 * rnd(self.seed, step, 0, 2) - 1.0);
        let season = step / SEASON;
        match self.winds {
            Winds::One => swing,
            Winds::Two => {
                let side = if season.is_multiple_of(2) { 1.0 } else { -1.0 };
                side * TWO_HALF_DEG.to_radians() + 0.3 * swing
            }
            // Longer seasons and the whole swing: each wind has time to build its own slip
            // faces, so the peaks grow sinuous arms and not flat-sided pyramids.
            Winds::Round => [0.0, 2.2, -2.0][((step / ROUND_SEASON) % 3) as usize] + swing,
        }
    }
}

/// A grown field: sand height (cells of the first grid) on a periodic grid `n` × `n`, `per`
/// to a cell of the first grid each way, x downwind.
pub(crate) struct SlabField {
    pub h: Vec<f32>,
    pub n: usize,
    per: f32,
    /// The dunes' height, cells: the 98th percentile of the sand.
    pub top: f32,
}

impl SlabField {
    /// Height at fractional cell (`x`, `y`) of the first grid, wrapping round, by Catmull-Rom
    /// interpolation.
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        let n = self.n as i64;
        let (x, y) = ((x + 0.5) * self.per - 0.5, (y + 0.5) * self.per - 0.5);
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

/// Grows the field: a sheet of sand, a little uneven, worked by the wind on the first grid,
/// then on finer ones.
pub(crate) fn grow(spec: SlabSpec) -> SlabField {
    let g = grain_cells();
    let seed = spec.seed;
    let mut n = GRID;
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
    let mut step = 0;
    let mut mean = vec![];
    work(&mut h, n, spec, &mut step, spec.winds.steps(), None);
    for (i, &more) in FINE_STEPS.iter().enumerate() {
        h = finer(&h, n, seed, i as u32);
        n *= 2;
        if i + 1 == FINE_STEPS.len() {
            mean = vec![0f32; n * n];
            work(&mut h, n, spec, &mut step, more, Some(&mut mean));
        } else {
            work(&mut h, n, spec, &mut step, more, None);
        }
    }
    let per = (n / GRID) as f32;
    let k = g / AVERAGE as f32;
    let mut h: Vec<f32> = mean.iter().map(|&v| v * k).collect();
    match spec.winds {
        Winds::One => reshape(&mut h, n),
        _ => smooth(&mut h, n, SMOOTH),
    }
    // Heights back in cells of the first grid. The last slab or so of sand the wind keeps
    // moving over bare ground is not a cover.
    for v in h.iter_mut() {
        *v = (*v / per - SHEET).max(0.0);
    }
    let mut sorted = h.clone();
    sorted.sort_by(f32::total_cmp);
    let top = sorted[sorted.len() * 98 / 100];
    SlabField { h, n, per, top }
}

/// The sand on a grid twice as fine: the same surface, so twice the grains high.
fn finer(h: &[i32], n: usize, seed: u32, stage: u32) -> Vec<i32> {
    let m = 2 * n;
    (0..m * m)
        .into_par_iter()
        .map(|k| {
            let (fx, fy) = (
                ((k % m) as f32 + 0.5) / 2.0 - 0.5,
                ((k / m) as f32 + 0.5) / 2.0 - 0.5,
            );
            let (x0, y0) = (fx.floor(), fy.floor());
            let (tx, ty) = (fx - x0, fy - y0);
            let at = |i: i64, j: i64| {
                h[(j.rem_euclid(n as i64) as usize) * n + i.rem_euclid(n as i64) as usize] as f32
            };
            let (i, j) = (x0 as i64, y0 as i64);
            let v = (at(i, j) * (1.0 - tx) + at(i + 1, j) * tx) * (1.0 - ty)
                + (at(i, j + 1) * (1.0 - tx) + at(i + 1, j + 1) * tx) * ty;
            (2.0 * v + rnd(seed, 7000 + stage, k as u32, 7) - 0.5)
                .round()
                .max(0.0) as i32
        })
        .collect()
}

/// The wind works the sand on an `n` × `n` grid for `steps` steps, counted on from `step`.
/// The last `AVERAGE` surfaces are summed into `mean`, if given.
fn work(
    h: &mut [i32],
    n: usize,
    spec: SlabSpec,
    step: &mut u32,
    steps: u32,
    mut mean: Option<&mut [f32]>,
) {
    let nn = n * n;
    let seed = spec.seed;
    let g = grain_cells();
    let tan_shadow = 15f32.to_radians().tan() / g;
    let mut shadow = vec![false; nn];
    let mut s = vec![0f32; nn];
    let mut land = vec![u32::MAX; nn];
    let mut next = vec![0i32; nn];
    for i in 0..steps {
        *step += 1;
        let step = *step;
        let theta = spec.wind(step);
        let (ux, uy) = (theta.cos(), theta.sin());
        shade(h, n, ux, uy, tan_shadow, &mut s, &mut shadow);
        // Lift and carry: half the cells of sand in the wind lose a slab each step.
        let (hh, sh): (&[i32], &[bool]) = (h, &shadow);
        land.par_iter_mut().enumerate().for_each(|(k, l)| {
            *l = u32::MAX;
            let ck = k as u32;
            if hh[k] < SLAB || sh[k] || rnd(seed, step, ck, 3) >= 0.5 {
                return;
            }
            let (mut px, mut py) = ((k % n) as f32, (k / n) as f32);
            let mut from = k;
            for hop in 0..24u32 {
                let reach = HOP + SPEEDUP * g * hh[from] as f32;
                px += reach * ux;
                py += reach * uy;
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
                from = j;
            }
        });
        for (k, &l) in land.iter().enumerate() {
            if l != u32::MAX {
                h[k] -= SLAB;
                h[l as usize] += SLAB;
            }
        }
        avalanche(h, n, &mut next, PASSES);
        if let Some(m) = mean.as_deref_mut()
            && i + AVERAGE >= steps
        {
            for (m, &v) in m.iter_mut().zip(h.iter()) {
                *m += v as f32;
            }
        }
    }
}

/// The neighbours of cell `k` on the wrapping grid: right, left, down, up and the diagonals.
#[inline]
fn around(k: usize, n: usize) -> [usize; 8] {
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
fn shade(h: &[i32], n: usize, ux: f32, uy: f32, tan: f32, s: &mut [f32], out: &mut [bool]) {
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
fn avalanche(h: &mut [i32], n: usize, next: &mut [i32], passes: u32) {
    let side = REPOSE_GRAINS;
    let diag = (REPOSE_GRAINS as f32 * std::f32::consts::SQRT_2).round() as i32;
    let flux = |d: i32, i: usize| {
        let e = d - if i < 4 { side } else { diag };
        if e > 0 { (e + 9) / 10 } else { 0 }
    };
    for _ in 0..passes {
        let hh: &[i32] = h;
        let moved = next
            .par_chunks_mut(n)
            .enumerate()
            .map(|(y, row)| {
                let mut any = false;
                for (x, out) in row.iter_mut().enumerate() {
                    let k = y * n + x;
                    let c = hh[k];
                    let mut v = c;
                    for (i, j) in around(k, n).into_iter().enumerate() {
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

/// Cells (of the finest grid) the sand is evened out over before it is reshaped: about a
/// twentieth of the dune spacing, so the dunes keep their plan and lose the slabs' grain.
const BODY_BLUR: usize = 5;
/// Cells either way along the wind the floor between dunes is read over: under half a spacing.
const FLOOR_REACH: usize = 44;
/// The steepest a dune's windward back rises to its crest, degrees (real ones: 8° to 15°).
const BACK_DEG: f32 = 11.0;
/// A dune standing this many cells (of the finest grid) above the floor between dunes is half
/// way to a slip face; at twice it the face is whole, and under it there is none.
const FACE_MIN: f32 = 2.5;
/// Height above the floor (cells of the finest grid) over which a dune's foot feathers out.
const TOE: f32 = 4.0;

/// Gives dunes grown under one wind (x downwind) the cross-section real ones have. The slabs
/// settle where dunes stand, how tall, and how their crests bend, fork and end, but on a grid
/// this coarse they leave lumpy tops and stepped faces (Paris et al. 2019 say the same of
/// theirs: the dunes "lack sharp ridges"). So the grown sand is kept as the dunes' plan only:
/// - it is evened out, which leaves smooth windward backs;
/// - along the wind, everything past a crest is taken away down to the next trough;
/// - from every crest a slip face falls at the angle of repose (33°), downwind and to the
///   sides, to that floor: one clean brink, one face at one angle, a flat between dunes.
fn reshape(h: &mut [f32], n: usize) {
    blur(h, n, BODY_BLUR);
    let repose = 33f32.to_radians().tan();
    // The floor the dunes stand on: the lowest sand within reach along the wind, evened out.
    let mut floor = vec![0f32; h.len()];
    floor
        .par_chunks_mut(n)
        .zip(h.par_chunks(n))
        .for_each(|(o, s)| {
            for (x, v) in o.iter_mut().enumerate() {
                *v = (0..=2 * FLOOR_REACH)
                    .map(|d| s[(x + n - FLOOR_REACH + d) % n])
                    .fold(f32::MAX, f32::min);
            }
        });
    blur(&mut floor, n, 2 * BODY_BLUR);
    // The windward backs: no higher than a slope of `BACK_DEG` rising to the crest downwind,
    // so a dune with a great deal of sand is a long back up to its brink, not a flat top.
    let back = BACK_DEG.to_radians().tan();
    let mut ramp = vec![f32::MIN; h.len()];
    ramp.par_chunks_mut(n)
        .zip(h.par_chunks(n))
        .for_each(|(o, s)| {
            for (x, v) in o.iter_mut().enumerate() {
                let (a, b, c) = (s[(x + n - 1) % n], s[x], s[(x + 1) % n]);
                if b >= a && c < b {
                    *v = b;
                }
            }
        });
    cones(&mut ramp, n, back, false);
    h.par_iter_mut()
        .zip(ramp.par_iter().zip(floor.par_iter()))
        .for_each(|(v, (&r, &f))| *v = v.min(r).max(f.min(*v)));
    // The slopes meet in creases where a crest bends: evened out, the back is one surface.
    blur(h, n, BODY_BLUR / 2 + 1);
    // The foot of the back feathers into the floor: sand low on a dune is evened out further.
    let mut wide = h.to_vec();
    blur(&mut wide, n, 2 * BODY_BLUR);
    h.par_iter_mut()
        .zip(wide.par_iter().zip(floor.par_iter()))
        .for_each(|(v, (&b, &f))| {
            let t = ((*v - f) / TOE).clamp(0.0, 1.0);
            *v = b + (*v - b) * t * t * (3.0 - 2.0 * t);
        });
    // The windward backs, and the floor where the sand falls away downwind.
    let mut out = vec![0f32; h.len()];
    out.par_chunks_mut(n)
        .zip(h.par_chunks(n).zip(floor.par_chunks(n)))
        .for_each(|(o, (s, f))| {
            // The sand's height at the next trough downwind of each cell.
            let mut dip = vec![0f32; n];
            let mut low = s.iter().copied().fold(f32::MAX, f32::min);
            for k in (0..2 * n).rev() {
                let x = k % n;
                if s[(x + 1) % n] >= s[x] {
                    low = s[x];
                }
                dip[x] = low;
            }
            // How far each cell's crest is one with a slip face: a swell or a shoulder that
            // stands less than `FACE_MIN` cells above the dip past it keeps its rounded lee.
            let mut cut = vec![0f32; n];
            let mut w = 0.0;
            for k in 0..2 * n {
                let x = k % n;
                let (a, b, c) = (s[(x + n - 1) % n], s[x], s[(x + 1) % n]);
                if b >= a && c < b {
                    let t = ((b - dip[x]) / FACE_MIN - 1.0).clamp(0.0, 1.0);
                    w = t * t * (3.0 - 2.0 * t);
                }
                cut[x] = w;
            }
            for (x, v) in o.iter_mut().enumerate() {
                let (a, b, c) = (s[(x + n - 1) % n], s[x], s[(x + 1) % n]);
                let z = s[(x + n - 2) % n];
                // Past a crest the sand is taken down to the dip ahead, or to the floor
                // between dunes where that is higher: a crest on a dune's back does not
                // open a pit in it.
                let under = f[x].max(dip[x]).min(b);
                // The crest lies between cells: where the parabola through three of them
                // peaks. The face starts there, so it does not step from row to row.
                let peak = |a: f32, b: f32, c: f32| {
                    let d = (0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-6)).clamp(-0.5, 0.5);
                    (d, b - 0.25 * (a - c) * d)
                };
                *v = if b >= a && c < b {
                    // The crest's own cell.
                    let (d, top) = peak(a, b, c);
                    b.min(top + repose * d.min(0.0))
                } else if b >= a {
                    b
                } else if a >= z {
                    // The first cell past the crest.
                    let (d, top) = peak(z, a, b);
                    (top - repose * (1.0 - d)).max(under)
                } else {
                    under
                };
                *v = b + (*v - b) * cut[x];
            }
        });
    // Slip faces: a cone at repose under every point, over the half of the grid downwind.
    cones(&mut out, n, repose, true);
    h.copy_from_slice(&out);
}

/// Raises `h` to the cones falling at `slope` (cells per cell) from every point of it, over
/// the half of the wrapping grid downwind of the point (`down`) or upwind of it. Swept column
/// by column, twice round the wrap.
fn cones(h: &mut [f32], n: usize, slope: f32, down: bool) {
    let diag = slope * std::f32::consts::SQRT_2;
    let column = |k: usize| if down { k % n } else { n - 1 - k % n };
    let last = column(2 * n - 1);
    let mut prev: Vec<f32> = (0..n).map(|y| h[y * n + last]).collect();
    let mut col = vec![0f32; n];
    for k in 0..2 * n {
        let x = column(k);
        for (y, c) in col.iter_mut().enumerate() {
            let (up, dn) = (prev[(y + n - 1) % n], prev[(y + 1) % n]);
            *c = h[y * n + x].max(prev[y] - slope).max(up.max(dn) - diag);
        }
        for _ in 0..2 {
            for y in 0..n {
                col[y] = col[y].max(col[(y + n - 1) % n] - slope);
            }
            for y in (0..n).rev() {
                col[y] = col[y].max(col[(y + 1) % n] - slope);
            }
        }
        for (y, &c) in col.iter().enumerate() {
            h[y * n + x] = c;
        }
        prev.copy_from_slice(&col);
    }
}

/// Evens `h` out over about `r` cells each way on the wrapping grid: three running means
/// along x, then along y.
fn blur(h: &mut [f32], n: usize, r: usize) {
    let w = (2 * r + 1) as f32;
    let mut next = vec![0f32; h.len()];
    for axis in 0..2 {
        for _ in 0..3 {
            let hh: &[f32] = h;
            next.par_chunks_mut(n).enumerate().for_each(|(y, o)| {
                let at = |x: usize| {
                    if axis == 0 {
                        hh[y * n + x % n]
                    } else {
                        hh[(x % n) * n + y]
                    }
                };
                let mut sum: f32 = (0..=2 * r).map(|d| at(n - r + d)).sum();
                for (x, v) in o.iter_mut().enumerate() {
                    *v = sum / w;
                    sum += at(x + r + 1) - at(x + n - r);
                }
            });
            if axis == 0 {
                h.copy_from_slice(&next);
            } else {
                // `next` holds columns as rows: turn it back.
                h.par_chunks_mut(n).enumerate().for_each(|(y, o)| {
                    for (x, v) in o.iter_mut().enumerate() {
                        *v = next[x * n + y];
                    }
                });
            }
        }
    }
}

/// Evens out the grain the slabs leave, and the dunes too small to hold a slip face of their
/// own, keeping the slip faces of the dunes sharp: a cell takes the mean of itself and its side
/// neighbours, except across a step steeper than 20° on a dune's slip face (steeper than 28°
/// with nearly two cells of relief round it).
fn smooth(h: &mut [f32], n: usize, passes: u32) {
    let gentle = 20f32.to_radians().tan();
    let steep = 28f32.to_radians().tan();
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
            let steep = around(k, n)[..4].iter().any(|&j| (h[j] - c).abs() > steep);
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
            for &j in &around(k, n)[..4] {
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
            winds: Winds::One,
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
        let only = std::env::var("TIR_DUNE_ONLY").unwrap_or_default();
        for (name, depth, winds) in [
            ("thin", 0.5, Winds::One),
            ("plenty", 1.2, Winds::One),
            ("two", 0.6, Winds::Two),
            ("round", 1.0, Winds::Round),
        ] {
            if !only.is_empty() && !only.split(',').any(|o| o == name) {
                continue;
            }
            let t = std::time::Instant::now();
            let f = grow(SlabSpec {
                depth,
                vary: 0.6,
                spread: 0.3,
                winds,
                seed: 1,
            });
            eprintln!("{name}: {:?}", t.elapsed());
            write_shade(&f, &format!("{dir}/{name}.png"));
        }
    }

    fn write_shade(f: &SlabField, path: &str) {
        let n = f.n;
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
                let (nx, ny, nz) = (-gx * 0.5 * f.per, -gy * 0.5 * f.per, 1.0);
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
