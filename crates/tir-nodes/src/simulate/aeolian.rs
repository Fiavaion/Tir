//! Dunes: wind-blown sand grown by Werner's cellular slab model (B. T. Werner, "Eolian dunes:
//! computer simulations and attractor interpretation", Geology 23(12), 1995), as extended to
//! terrain scale by Paris et al. ("Desertscape Simulation", Computer Graphics Forum 38(7),
//! 2019). Implemented from the papers.
//!
//! Sand is a stack of slabs on a grid. Each step the wind picks slabs up from sand that is not
//! in the lee of a crest, carries each one a hop of a few cells downwind and drops it, with a
//! better chance on sand than on bare ground and always in a crest's wind shadow (the zone
//! below a 15° line from the crest). Sand steeper than the angle of repose avalanches down. From
//! these rules alone the dunes get gentle windward backs, sharp brinks, slip faces at the angle
//! of repose, crests that fork, end and merge, bare interdune flats, and the form the wind
//! regime and the sand supply call for: barchans where sand is scarce, transverse ridges where
//! it is plentiful, linear ridges under two winds and star dunes under winds from all round.
//!
//! The grid is laid out along the mean wind and anchored to world coordinates, its cell set by
//! the dune spacing alone, so a preview and a build (any resolution) simulate the same sand and
//! only sample it differently. It wraps round at its edges (a torus), so there is no seam, and
//! where a large field of small dunes would need too many cells it repeats a smaller patch.
//! Every random choice hashes the cell's world index, the step and the seed, and slabs move
//! as integer counts, so the result is the same on any number of threads.

use crate::shapes::{avalanche, node};
use crate::util::*;
use rayon::prelude::*;
use std::sync::atomic::{AtomicI32, Ordering};
use tir_core::hash::{hash_u32, hash2};
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, ParamValue, Params,
    PinSchema, Unit, Value,
};

/// Angle of repose of dry sand.
pub(crate) const REPOSE_DEG: f32 = 33.0;
/// Slabs in a full-height dune: the slab is cut thin enough for about this many (and at most
/// a third of a repose slope's rise over one cell, as in Werner 1995), so small dunes on a
/// coarse grid are as finely layered as big ones.
const DUNE_SLABS: f32 = 14.0;
/// Final smoothing: a height difference of this share of a repose slope's rise over one cell
/// is one standard deviation, so one-slab roughness is smoothed and slip faces are kept.
const SMOOTH_SHARE: f32 = 1.0;
/// Passes of that smoothing.
const SMOOTH_PASSES: usize = 2;
/// The wind shadow below a crest (Werner 1995).
const SHADOW_DEG: f32 = 15.0;
/// Chance a hopping slab stops on sand, and on bare ground (Werner 1995).
const P_SAND: f32 = 0.6;
const P_BARE: f32 = 0.4;
/// Chance per step that a cell of sand out of the wind shadow loses a slab.
const P_LIFT: f32 = 0.45;
/// Most hops one slab makes before it settles wherever it is.
const MAX_HOPS: u32 = 24;
/// Hop length, in grid cells (Werner 1995).
const HOP_CELLS: f32 = 5.0;
/// Most grid cells along either side.
const MAX_SIDE: usize = 1024;
/// Steps of wind the sand is shaped by: about three turnovers of a dune's sand.
const STEPS: u32 = 320;
/// Steps the wind keeps one direction before it shifts.
const EPOCH: u32 = 8;
/// Half the angle between the two winds that build linear dunes (Rubin & Hunter 1987:
/// ridges lie along the resultant when the winds diverge by more than 90°).
const LINEAR_HALF_DEG: f32 = 65.0;
/// Avalanche passes per step; the rest of a slide finishes in the steps after.
const SLIDES_PER_STEP: u32 = 3;

/// The wind regime and sand supply a dune form stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Transverse,
    Barchan,
    Linear,
    Star,
}

impl Form {
    fn parse(s: &str) -> Form {
        match s {
            "barchan" => Form::Barchan,
            "linear" => Form::Linear,
            "star" => Form::Star,
            _ => Form::Transverse,
        }
    }

    /// Mean sand depth over the dune height: plentiful for transverse ridges, scarce for
    /// barchans.
    fn supply(self) -> f32 {
        match self {
            Form::Transverse => 0.42,
            Form::Barchan => 0.1,
            Form::Linear => 0.3,
            Form::Star => 0.3,
        }
    }

    /// Grid cells per dune spacing, and the fewest allowed before the grid repeats a patch
    /// instead of coarsening. A barchan's horns only form when it is some thirty cells
    /// across, so isolated dunes need a finer grid than ridges.
    fn cells_per_spacing(self) -> (f32, f32) {
        match self {
            Form::Barchan => (80.0, 56.0),
            _ => (40.0, 24.0),
        }
    }

    /// Steps the wind keeps one direction before it shifts: winds from all round shift often.
    fn epoch(self) -> u32 {
        match self {
            Form::Star => 3,
            _ => EPOCH,
        }
    }

    /// The wind's direction for epoch `e`, radians from the mean wind: `jitter` is a uniform
    /// −1..1 draw, `spread` the variability in radians.
    fn wind(self, e: u32, jitter: f32, spread: f32) -> f32 {
        let j = jitter * spread;
        match self {
            Form::Transverse | Form::Barchan => j,
            Form::Linear => {
                let side = if e.is_multiple_of(2) { 1.0 } else { -1.0 };
                side * LINEAR_HALF_DEG.to_radians() + j
            }
            Form::Star => (e % 3) as f32 * std::f32::consts::TAU / 3.0 + j,
        }
    }
}

/// The simulation grid: `na` cells along the mean wind, `nc` across it, of `cell` metres,
/// cell (0, 0) at world index (`i0`, `j0`) in the wind's frame.
#[derive(Clone, Copy, Debug)]
struct Grid {
    na: usize,
    nc: usize,
    cell: f32,
    i0: i64,
    j0: i64,
    /// Unit wind vector (towards) in world axes.
    wa: (f32, f32),
}

impl Grid {
    /// The grid for dunes `spacing` apart over `extent`, with the wind towards `(dx, dy)`,
    /// `(per, least)` cells per spacing wanted and allowed.
    fn new(
        extent: tir_core::Extent,
        spacing: f32,
        (dx, dy): (f32, f32),
        (per, least): (f32, f32),
    ) -> Grid {
        let [ox, oy] = extent.origin_m;
        let [sx, sy] = extent.size_m;
        let corners = [(ox, oy), (ox + sx, oy), (ox, oy + sy), (ox + sx, oy + sy)];
        let along = |x: f32, y: f32| x * dx + y * dy;
        let across = |x: f32, y: f32| -x * dy + y * dx;
        let span = |f: &dyn Fn(f32, f32) -> f32| {
            corners
                .iter()
                .map(|&(x, y)| f(x, y))
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                })
        };
        let (a_lo, a_hi) = span(&along);
        let (c_lo, c_hi) = span(&across);
        // `per` cells a spacing where MAX_SIDE allows, never fewer than `least` (past that the
        // grid repeats a patch instead).
        let longest = (a_hi - a_lo).max(c_hi - c_lo).max(1e-3);
        let cell = (spacing / per)
            .max(longest / MAX_SIDE as f32)
            .min(spacing / least)
            .max(1e-3);
        let i0 = (a_lo / cell).floor() as i64;
        let j0 = (c_lo / cell).floor() as i64;
        let side =
            |hi: f32, i0: i64| (((hi / cell).ceil() as i64 - i0 + 1).max(8) as usize).min(MAX_SIDE);
        Grid {
            na: side(a_hi, i0),
            nc: side(c_hi, j0),
            cell,
            i0,
            j0,
            wa: (dx, dy),
        }
    }

    fn len(&self) -> usize {
        self.na * self.nc
    }

    /// A world point in grid cells (continuous, cell centres at integers), not yet wrapped.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = self.wa;
        let a = x * dx + y * dy;
        let c = -x * dy + y * dx;
        (
            a / self.cell - self.i0 as f32 - 0.5,
            c / self.cell - self.j0 as f32 - 0.5,
        )
    }
}

/// The random stream for one `purpose` at one `step`: mixed into every draw of that step.
#[inline]
fn stream(seed: u32, step: u32, purpose: u32) -> u32 {
    seed ^ hash_u32(step.wrapping_mul(0x9e37_79b9) ^ purpose)
}

/// A uniform 0..1 draw for cell (`i`, `j`) in world index, from stream `s`. The hashes are
/// nested, not XORed side by side, so no two cells or streams share a sequence.
#[inline]
fn draw(g: &Grid, i: usize, j: usize, s: u32) -> f32 {
    let x = (g.i0 + i as i64) as u32;
    let y = (g.j0 + j as i64) as u32;
    let h = hash_u32(hash_u32(hash_u32(s) ^ x).wrapping_add(y));
    (h >> 8) as f32 / 16_777_216.0
}

/// The starting sand, in slabs: `supply` of the dune height `h_slabs` deep on average, in
/// mounds about a dune spacing across (drawn out across the wind for transverse dunes and
/// along it for linear ones, so the wind has less to reorganise), more or less of it across
/// the field by `var`.
fn initial_sand(g: &Grid, form: Form, spacing: f32, h_slabs: f32, var: f32, seed: u32) -> Vec<i32> {
    let bumps = crate::noise::Fractal {
        octaves: 2,
        lacunarity: 2.0,
        gain: 0.4,
        seed: seed ^ 0x5a4d,
    };
    let envelope = crate::noise::Fractal {
        octaves: 2,
        lacunarity: 2.0,
        gain: 0.5,
        seed: seed ^ 0x77,
    };
    let supply = form.supply();
    // Bump size along and across the wind, in spacings.
    let (sa, sc) = match form {
        Form::Transverse => (0.8, 2.0),
        Form::Linear => (2.5, 0.8),
        Form::Barchan => (1.0, 1.0),
        Form::Star => (0.8, 0.8),
    };
    let s = stream(seed, u32::MAX, 7);
    let mut h = vec![0i32; g.len()];
    h.par_chunks_mut(g.na).enumerate().for_each(|(j, row)| {
        let c = ((g.j0 + j as i64) as f32 + 0.5) * g.cell;
        for (i, v) in row.iter_mut().enumerate() {
            let a = ((g.i0 + i as i64) as f32 + 0.5) * g.cell;
            let n = bumps.fbm(a / (spacing * sa), c / (spacing * sc));
            let e = envelope.fbm(a / (spacing * 5.0), c / (spacing * 5.0));
            let mean = supply * (1.0 + 1.6 * var * e).max(0.0);
            let depth = match form {
                // Scarce sand: patches about a dune high with bare ground between.
                Form::Barchan => ((n - 0.05) * 4.0).clamp(0.0, 1.2) * (mean / supply),
                // Mounds a dune high on a thin sheet, for the winds to pull arms out of.
                Form::Star => mean * 0.4 + ((n + 0.05) * 3.0).clamp(0.0, 0.9) * (mean / supply),
                _ => (mean + 0.6 * n).max(0.0),
            };
            *v = (depth * h_slabs + draw(g, i, j, s)).floor() as i32;
        }
    });
    h
}

/// Which cells lie in the lee of a crest when the wind blows along `theta` (radians in the
/// grid's frame): those below a line falling at `decay` slabs per cell from any cell upwind.
/// Swept along straight lines of the wind over the torus, each line twice round so the
/// shadow cast across the wrap is counted.
fn shadow(h: &[i32], g: &Grid, theta: f32, decay: f32) -> Vec<bool> {
    let (ux, uy) = (theta.cos(), theta.sin());
    // Walk along the major axis (the one nearer the wind); the minor index drifts by `t` per cell.
    let x_major = ux.abs() >= uy.abs();
    let (nm, nl) = if x_major { (g.na, g.nc) } else { (g.nc, g.na) };
    let (t, forward) = if x_major {
        (uy / ux, ux > 0.0)
    } else {
        (ux / uy, uy > 0.0)
    };
    let fall = decay * (1.0 + t * t).sqrt();
    let idx = move |m: usize, l: usize| {
        if x_major { l * g.na + m } else { m * g.na + l }
    };
    // Step `k` along a line: its major index and its minor offset.
    let major = move |k: usize| {
        let k = k % nm;
        if forward { k } else { nm - 1 - k }
    };
    let offset = move |k: usize| (k as f32 * t).round() as i64;
    let mut lines = vec![false; nm * nl];
    lines.par_chunks_mut(nm).enumerate().for_each(|(l, out)| {
        let mut s = f32::NEG_INFINITY;
        let mut prev = f32::NEG_INFINITY;
        for k in 0..2 * nm {
            let m = major(k);
            let li = (l as i64 + offset(k)).rem_euclid(nl as i64) as usize;
            let here = h[idx(m, li)] as f32;
            s = s.max(prev) - fall;
            if k >= nm {
                out[m] = s > here;
            }
            prev = here;
        }
    });
    // Back from (line, major) to cells: on the second lap the cell at major `m` and minor `li`
    // lies on line `li − offset(k)`.
    let mut out = vec![false; g.len()];
    out.par_chunks_mut(g.na).enumerate().for_each(|(j, row)| {
        for (i, v) in row.iter_mut().enumerate() {
            let (m, li) = if x_major { (i, j) } else { (j, i) };
            let k = nm + if forward { m } else { nm - 1 - m };
            let l = (li as i64 - offset(k)).rem_euclid(nl as i64) as usize;
            *v = lines[l * nm + m];
        }
    });
    out
}

/// The indices of the eight neighbours of cell (`i`, `j`) over the torus, at offsets
/// (1, 0), (−1, 0), (0, 1), (0, −1), (1, 1), (−1, −1), (1, −1), (−1, 1): the first four are
/// the sides, and the opposite of neighbour `d` is `d ^ 1`.
#[inline]
fn ring(g: &Grid, i: usize, j: usize) -> [usize; 8] {
    let me = j * g.na;
    let up = if j == 0 { g.nc - 1 } else { j - 1 } * g.na;
    let dn = if j + 1 == g.nc { 0 } else { j + 1 } * g.na;
    let l = if i == 0 { g.na - 1 } else { i - 1 };
    let r = if i + 1 == g.na { 0 } else { i + 1 };
    [
        me + r,
        me + l,
        dn + i,
        up + i,
        dn + r,
        up + l,
        up + r,
        dn + l,
    ]
}

/// The working buffers of a run, kept across its steps, and its slab rules.
struct Work {
    /// Slabs a cell may stand above a side neighbour, and a diagonal one (×√2, rounded down,
    /// so a diagonal face stands a little gentler), before it avalanches.
    repose: i32,
    repose_diag: i32,
    /// How far the wind shadow falls per cell, slabs.
    decay: f32,
    h: Vec<i32>,
    next: Vec<i32>,
    /// Per cell, what an avalanche pass sends: `amount << 3 | direction`, 0 for nothing.
    send: Vec<i32>,
    delta: Vec<AtomicI32>,
}

/// One avalanche pass: every cell standing more than the repose rise above a neighbour sends
/// sand to its steepest such neighbour (ties broken by a hashed draw, so no direction is
/// favoured). Every cell reads the same heights and gathers what its neighbours send, so the
/// pass is order-free. Returns how many cells slid.
fn slide(w: &mut Work, g: &Grid, seed: u32, pass: u32) -> usize {
    let h = &w.h;
    let s = stream(seed, pass, 11);
    let (repose, repose_diag) = (w.repose, w.repose_diag);
    let moved: usize = w
        .send
        .par_chunks_mut(g.na)
        .enumerate()
        .map(|(j, row)| {
            let mut moved = 0;
            for (i, out) in row.iter_mut().enumerate() {
                *out = 0;
                let c = h[j * g.na + i];
                if c <= repose {
                    continue;
                }
                let n = ring(g, i, j);
                let hn = n.map(|q| h[q]);
                if c - hn.iter().copied().min().unwrap_or(c) <= repose {
                    continue;
                }
                // Steepness in thousandths of a slab per cell, times 8, plus a hashed turn of
                // the direction index so equal slopes are picked without bias.
                let mut best = (0i64, 0usize, 0i32);
                let t = (draw(g, i, j, s) * 8.0) as usize;
                for (d, &hq) in hn.iter().enumerate() {
                    let drop = c - hq;
                    let (limit, per) = if d < 4 {
                        (repose, 1000)
                    } else {
                        (repose_diag, 707)
                    };
                    if drop <= limit {
                        continue;
                    }
                    let score = (drop as i64 * per) * 8 + ((d + t) % 8) as i64;
                    if score > best.0 {
                        best = (score, d, ((drop - limit + 1) / 2).clamp(1, c));
                    }
                }
                if best.0 > 0 {
                    *out = best.2 << 3 | best.1 as i32;
                    moved += 1;
                }
            }
            moved
        })
        .sum();
    if moved == 0 {
        return 0;
    }
    let send = &w.send;
    w.next
        .par_chunks_mut(g.na)
        .enumerate()
        .for_each(|(j, row)| {
            for (i, v) in row.iter_mut().enumerate() {
                let k = j * g.na + i;
                let mut s = h[k] - (send[k] >> 3);
                for (d, q) in ring(g, i, j).into_iter().enumerate() {
                    let o = send[q];
                    if o != 0 && (o & 7) as usize == d ^ 1 {
                        s += o >> 3;
                    }
                }
                *v = s;
            }
        });
    std::mem::swap(&mut w.h, &mut w.next);
    moved
}

/// One step of wind blowing along `theta` (radians in the grid's frame).
fn blow(w: &mut Work, g: &Grid, theta: f32, seed: u32, step: u32) {
    let lee = shadow(&w.h, g, theta, w.decay);
    let (hx, hy) = (HOP_CELLS * theta.cos(), HOP_CELLS * theta.sin());
    let (na, nc) = (g.na as i64, g.nc as i64);
    let lift = stream(seed, step, 1);
    let hops: Vec<[u32; 3]> = (0..MAX_HOPS)
        .map(|k| [0, 1, 2].map(|q| stream(seed, step, 2 + 3 * k + q)))
        .collect();
    let (h, delta) = (&w.h, &w.delta);
    (0..g.nc).into_par_iter().for_each(|j| {
        for i in 0..g.na {
            let k = j * g.na + i;
            if h[k] <= 0 || lee[k] || draw(g, i, j, lift) >= P_LIFT {
                continue;
            }
            let (mut x, mut y) = (i as i64, j as i64);
            let mut to = k;
            for s in &hops {
                // Hops land on whole cells; rounding up or down by a hashed draw keeps the
                // mean hop exactly along the wind, whatever its angle to the grid.
                x += (hx + draw(g, i, j, s[0])).floor() as i64;
                y += (hy + draw(g, i, j, s[1])).floor() as i64;
                to = (y.rem_euclid(nc) * na + x.rem_euclid(na)) as usize;
                if lee[to] {
                    break;
                }
                let stick = if h[to] > 0 { P_SAND } else { P_BARE };
                if draw(g, i, j, s[2]) < stick {
                    break;
                }
            }
            if to != k {
                delta[k].fetch_sub(1, Ordering::Relaxed);
                delta[to].fetch_add(1, Ordering::Relaxed);
            }
        }
    });
    w.h.par_iter_mut().zip(&w.delta).for_each(|(v, d)| {
        *v += d.swap(0, Ordering::Relaxed);
    });
}

/// Smooth away the slabs' one-slab roughness but not the slip faces: a 5×5 bilateral pass over
/// the torus (Tomasi & Manduchi 1998), weighting neighbours down by how far their height is
/// from the cell's, `range` slabs being one standard deviation.
fn smooth(f: &[f32], g: &Grid, range: f32) -> Vec<f32> {
    let (na, nc) = (g.na as i64, g.nc as i64);
    let space: Vec<f32> = (0..25)
        .map(|k| {
            let (dx, dy) = ((k % 5 - 2) as f32, (k / 5 - 2) as f32);
            (-(dx * dx + dy * dy) / (2.0 * 1.2 * 1.2)).exp()
        })
        .collect();
    let inv = 1.0 / (2.0 * range * range);
    let mut out = vec![0.0f32; f.len()];
    out.par_chunks_mut(g.na).enumerate().for_each(|(j, row)| {
        for (i, v) in row.iter_mut().enumerate() {
            let c = f[j * g.na + i];
            let (mut s, mut ws) = (0.0, 0.0);
            for (k, sp) in space.iter().enumerate() {
                let (dx, dy) = (k as i64 % 5 - 2, k as i64 / 5 - 2);
                let q =
                    ((j as i64 + dy).rem_euclid(nc) * na + (i as i64 + dx).rem_euclid(na)) as usize;
                let d = f[q] - c;
                let wt = sp * (-d * d * inv).exp();
                s += wt * f[q];
                ws += wt;
            }
            *v = s / ws;
        }
    });
    out
}
/// Uniform cubic B-spline weights at fraction `t` for the taps at −1, 0, 1 and 2.
#[inline]
fn bspline(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    let u = 1.0 - t;
    [
        u * u * u / 6.0,
        (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0,
        (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0,
        t3 / 6.0,
    ]
}

/// What the Dunes node simulates, from its params.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DuneParams {
    pub spacing: f32,
    pub height: f32,
    /// Compass direction the wind blows towards, degrees.
    pub direction: f32,
    /// How far the wind swings either way, degrees.
    pub spread: f32,
    pub variation: f32,
    pub seed: u32,
}

/// The sand's height over `ctx`'s extent, metres.
fn dune_field(ctx: &CookCtx, form: Form, p: DuneParams) -> Result<Field, CookError> {
    let dir = p.direction.to_radians();
    let g = Grid::new(
        ctx.extent,
        p.spacing.max(1.0),
        (dir.sin(), -dir.cos()),
        form.cells_per_spacing(),
    );
    // A repose slope's rise over one cell, and how many slabs it is cut into.
    let rise = g.cell * REPOSE_DEG.to_radians().tan();
    let repose = (DUNE_SLABS * rise / p.height.max(1e-3))
        .round()
        .clamp(3.0, 16.0) as i32;
    let slab = rise / repose as f32;
    let h_slabs = (p.height.max(0.0) / slab).min(4000.0);
    let n = g.len();
    let mut w = Work {
        repose,
        repose_diag: (repose as f32 * std::f32::consts::SQRT_2) as i32,
        decay: SHADOW_DEG.to_radians().tan() / REPOSE_DEG.to_radians().tan() * repose as f32,
        h: initial_sand(&g, form, p.spacing, h_slabs, p.variation, p.seed),
        next: vec![0; n],
        send: vec![0; n],
        delta: (0..n).map(|_| AtomicI32::new(0)).collect(),
    };
    let spread = p.spread.clamp(0.0, 180.0).to_radians();
    for step in 0..STEPS {
        if step % 16 == 0 {
            ctx.cancel.check()?;
        }
        let e = step / form.epoch();
        let jitter = 2.0 * hash2(e as i32, 0, p.seed ^ 0x77_696e) - 1.0;
        blow(&mut w, &g, form.wind(e, jitter, spread), p.seed, step);
        for pass in 0..SLIDES_PER_STEP {
            if slide(&mut w, &g, p.seed, step * SLIDES_PER_STEP + pass) == 0 {
                break;
            }
        }
    }
    // Let the last slides finish.
    for pass in 0..4 * MAX_SIDE as u32 {
        if pass % 64 == 0 {
            ctx.cancel.check()?;
        }
        if slide(&mut w, &g, p.seed, u32::MAX - pass) == 0 {
            break;
        }
    }
    let mut sand: Vec<f32> = w.h.iter().map(|&v| v as f32).collect();
    drop(w);
    let range = SMOOTH_SHARE * repose as f32;
    for _ in 0..SMOOTH_PASSES {
        sand = smooth(&sand, &g, range);
    }
    for v in &mut sand {
        *v *= slab;
    }
    let (na, nc) = (g.na as i64, g.nc as i64);
    let at = |i: i64, j: i64| sand[(j.rem_euclid(nc) * na + i.rem_euclid(na)) as usize];
    // Sampled with a cubic B-spline: smooth between grid cells, never overshooting them.
    let out = Field::from_fn(ctx.w, ctx.h, ctx.extent, |px, py| {
        let [x, y] = ctx.extent.world_at(px, py, ctx.w, ctx.h);
        let (fa, fc) = g.at(x, y);
        let (i, j) = (fa.floor(), fc.floor());
        let (wx, wy) = (bspline(fa - i), bspline(fc - j));
        let (i, j) = (i as i64, j as i64);
        let mut s = 0.0;
        for (b, wy) in wy.iter().enumerate() {
            let row: f32 = (0..4)
                .map(|a| wx[a] * at(i + a as i64 - 1, j + b as i64 - 1))
                .sum();
            s += wy * row;
        }
        s
    });
    // Sampled finer than the grid, a slip face can still overshoot the angle of repose by a
    // hair where the spline patches meet; lay any such cell back.
    Ok(avalanche(&out, REPOSE_DEG.to_radians().tan()))
}

/// Projects saved before the wind had a variability kept a 0–1 Sinuosity; the crests' wander
/// now comes from the wind swinging, so it becomes a swing of 5–55°.
fn migrate_dunes(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(s) = p.remove("sinuosity") {
        p.entry("wind_spread".into())
            .or_insert(ParamValue::Float(5.0 + 50.0 * s.as_f32().clamp(0.0, 1.0)));
    }
    p
}

node!(
    Dunes,
    NodeSchema::new(
        "dunes",
        "Dunes",
        "Generate",
        "A field of sand dunes grown by the wind: gentle windward backs, sharp crests and steep slip faces, with crests that fork, end and merge."
    )
    .beginner()
    .approximate()
    .synonyms(&[
        "sand", "desert", "erg", "dune sea", "barchan", "seif", "star dune", "aeolian", "wind",
    ])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "wavelength",
            "Dune spacing",
            "About how far apart the crests grow.",
            Unit::Metres,
            10.0,
            5000.0,
            300.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "height",
            "Dune height",
            "About how high the dunes grow above the ground between them; sets how much sand there is.",
            Unit::Metres,
            0.5,
            500.0,
            30.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "direction",
        "Wind direction",
        "Compass direction the wind blows towards; the steep slip faces are on that side.",
        Unit::Degrees,
        0.0,
        360.0,
        90.0
    ))
    .param(ParamSchema::float(
        "wind_spread",
        "Wind variability",
        "How far the wind swings either side of its direction. A steady wind gives straighter crests; a swinging one makes them wander, fork and break up.",
        Unit::Degrees,
        0.0,
        90.0,
        25.0
    ))
    .param(
        ParamSchema::enumeration(
            "form",
            "Dune form",
            "Transverse: plenty of sand and one wind, linked ridges across it. Barchan: little sand, crescents with horns pointing downwind. Linear: two winds from either side, long ridges along their mean. Star: winds from all round, peaks with arms.",
            &["transverse", "barchan", "linear", "star"],
            0
        )
        .key()
    )
    .param(ParamSchema::seed_with("seed", "Which pattern of dunes.", 1))
    .param(ParamSchema::float(
        "variation",
        "Variation",
        "How unevenly the sand is spread over the field, so some dunes grow bigger than others. 0 = the same supply everywhere.",
        Unit::Ratio,
        0.0,
        1.0,
        0.2
    ))
    .migrate(migrate_dunes),
    |ctx, _inputs, p| {
        let form = Form::parse(p_str(p, "form"));
        let params = DuneParams {
            spacing: p_f32(p, "wavelength").max(1.0),
            height: p_f32(p, "height"),
            direction: p_f32(p, "direction"),
            spread: p_f32(p, "wind_spread"),
            variation: p_f32(p, "variation").clamp(0.0, 1.0),
            seed: p_seed(p, "seed"),
        };
        Ok(vec![height(dune_field(ctx, form, params)?)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent};

    fn f(v: f32) -> ParamValue {
        ParamValue::Float(v)
    }

    fn cook(n: u32, size_m: f32, set: &[(&str, ParamValue)]) -> Field {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent: Extent::square(size_m),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = Dunes.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        let out = Dunes.cook(&ctx, &[], &p).unwrap();
        (**out[0].field().unwrap()).clone()
    }

    /// Transverse dunes 150 m apart and 12 m high with the wind towards `direction`, over
    /// 1.2 km: eight spacings, a 320-cell grid.
    fn transverse(n: u32, direction: f32) -> Field {
        cook(
            n,
            1200.0,
            &[
                ("wavelength", f(150.0)),
                ("height", f(12.0)),
                ("direction", f(direction)),
            ],
        )
    }

    /// The steepest step to any of a cell's eight neighbours, as a slope.
    fn steepest(fl: &Field) -> f32 {
        let cell = fl.extent.metres_per_px(fl.w);
        let mut worst = 0.0f32;
        for y in 0..fl.h - 1 {
            for x in 0..fl.w - 1 {
                let c = fl.get(x, y);
                let s = (fl.get(x + 1, y) - c)
                    .abs()
                    .max((fl.get(x, y + 1) - c).abs())
                    .max((fl.get(x + 1, y + 1) - c).abs() / std::f32::consts::SQRT_2)
                    .max((fl.get(x + 1, y) - fl.get(x, y + 1)).abs() / std::f32::consts::SQRT_2);
                worst = worst.max(s / cell);
            }
        }
        worst
    }

    /// No slope, in any form, stands steeper than the angle of repose (33°), give or take the
    /// 3% the final repose limit measures distance by.
    #[test]
    fn slip_faces_never_pass_the_angle_of_repose() {
        let limit = (REPOSE_DEG + 1.5).to_radians().tan();
        let e = |s: &str| ParamValue::Enum(s.into());
        for (form, wl, hgt) in [
            ("transverse", 150.0, 12.0),
            ("barchan", 300.0, 15.0),
            ("linear", 150.0, 15.0),
            ("star", 200.0, 30.0),
        ] {
            let fl = cook(
                384,
                1200.0,
                &[
                    ("wavelength", f(wl)),
                    ("height", f(hgt)),
                    ("direction", f(35.0)),
                    ("form", e(form)),
                ],
            );
            let s = steepest(&fl);
            assert!(s <= limit, "{form}: a {:.1}° face", s.atan().to_degrees());
            // Flanks bend; no flat facets (the audit found 9.9% on the old star dunes; real
            // sand seas about 1%).
            let planar = crate::relief_metrics::planar_pct(&fl);
            assert!(planar < 3.0, "{form}: {planar}% flat facets");
            assert!(
                s >= 28f32.to_radians().tan(),
                "{form}: no slip face ({:.1}°)",
                s.atan().to_degrees()
            );
        }
    }

    /// With the wind towards the east, the slip faces (steeper than 28°) face east, the lee,
    /// many times more often than west, and the windward backs average a gentle 3–15°.
    #[test]
    fn crests_are_gentle_upwind_and_steep_downwind() {
        let fl = transverse(400, 90.0);
        let cell = fl.extent.metres_per_px(fl.w);
        let steep = 28f32.to_radians().tan();
        let (mut lee, mut stoss, mut back, mut backs) = (0usize, 0usize, 0.0f64, 0usize);
        for y in 0..fl.h {
            for x in 1..fl.w - 1 {
                let dhdx = (fl.get(x + 1, y) - fl.get(x - 1, y)) / (2.0 * cell);
                if dhdx < -steep {
                    lee += 1;
                } else if dhdx > steep {
                    stoss += 1;
                } else if dhdx > 0.02 {
                    back += f64::from(dhdx.atan().to_degrees());
                    backs += 1;
                }
            }
        }
        let back = back / backs.max(1) as f64;
        let msg = format!(
            "{lee} steep lee cells, {stoss} steep windward, backs {back:.1}°, range {:?}",
            fl.min_max()
        );
        assert!(lee > 3 * stoss.max(1), "{msg}");
        assert!(back > 3.0 && back < 15.0, "{msg}");
    }

    /// The same land at any resolution: a preview and a build sample one simulation, so they
    /// agree wherever they are both sampled.
    #[test]
    fn resolutions_agree() {
        let coarse = transverse(160, 70.0);
        let fine = transverse(320, 70.0);
        let (mut diff, mut size) = (0.0f64, 0.0f64);
        for y in 0..coarse.h {
            for x in 0..coarse.w {
                let [wx, wy] = coarse.extent.world_at(x, y, coarse.w, coarse.h);
                diff += f64::from((fine.sample_world(wx, wy) - coarse.get(x, y)).abs());
                size += f64::from(coarse.get(x, y).abs());
            }
        }
        assert!(diff < 0.08 * size, "differ by {:.1}%", 100.0 * diff / size);
    }

    /// Byte-identical on one thread and on many, and the seed changes the dunes.
    #[test]
    fn deterministic_on_any_number_of_threads() {
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| transverse(128, 50.0));
        let many = transverse(128, 50.0);
        assert!(
            one.data
                .iter()
                .zip(&many.data)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        let other = cook(
            128,
            1200.0,
            &[
                ("wavelength", f(150.0)),
                ("height", f(12.0)),
                ("direction", f(50.0)),
                ("seed", ParamValue::Int(7)),
            ],
        );
        assert!(other.data != many.data);
    }

    /// No trace of a grid: with the wind at an angle to both the field and the simulation's
    /// grid axes, gradient energy within 3° of the field's axes is no more than a uniform
    /// spread puts there (the audit's gate, 1.15).
    #[test]
    fn no_grid_alignment() {
        let fl = transverse(400, 30.0);
        let lock = crate::relief_metrics::axis_lock(&fl, 60.0);
        assert!(lock <= 1.15, "axis lock {lock}");
        // Nor combed: crest directions spread (the audit found 0.85 on the old erg).
        let aniso = crate::relief_metrics::aniso(&fl, 150.0);
        assert!(aniso <= 0.6, "anisotropy {aniso}");
    }

    /// Crest lines lie across the wind for transverse dunes and along it for linear ones: the
    /// gradients (across the crests) point along the wind for one and across it for the other.
    #[test]
    fn transverse_ridges_cross_the_wind_and_linear_ones_follow_it() {
        let along = |fl: &Field, deg: f32| -> f32 {
            // Mean of cos 2(θ − wind) over gradients, weighted by their squared length.
            let w = deg.to_radians();
            let (wx, wy) = (w.sin(), -w.cos());
            let (mut s, mut t) = (0.0f64, 0.0f64);
            for y in 1..fl.h - 1 {
                for x in 1..fl.w - 1 {
                    let gx = f64::from(fl.get(x + 1, y) - fl.get(x - 1, y));
                    let gy = f64::from(fl.get(x, y + 1) - fl.get(x, y - 1));
                    let g2 = gx * gx + gy * gy;
                    if g2 == 0.0 {
                        continue;
                    }
                    let c = (gx * f64::from(wx) + gy * f64::from(wy)).powi(2) / g2;
                    s += g2 * (2.0 * c - 1.0);
                    t += g2;
                }
            }
            (s / t.max(1e-30)) as f32
        };
        let tr = transverse(256, 40.0);
        let lin = cook(
            256,
            1200.0,
            &[
                ("wavelength", f(150.0)),
                ("height", f(15.0)),
                ("direction", f(40.0)),
                ("form", ParamValue::Enum("linear".into())),
            ],
        );
        let (a, b) = (along(&tr, 40.0), along(&lin, 40.0));
        assert!(a > 0.2, "transverse {a}");
        assert!(b < -0.1, "linear {b}");
    }

    /// Scarce sand leaves bare ground between the dunes: a barchan field is mostly bare, a
    /// transverse one much less so.
    #[test]
    fn barchans_stand_on_bare_ground() {
        let bare = |fl: &Field| {
            let (_, hi) = fl.min_max();
            fl.data.iter().filter(|&&v| v < 0.03 * hi).count() as f32 / fl.data.len() as f32
        };
        let b = cook(
            192,
            1200.0,
            &[
                ("wavelength", f(300.0)),
                ("height", f(15.0)),
                ("form", ParamValue::Enum("barchan".into())),
            ],
        );
        let t = transverse(192, 90.0);
        assert!(bare(&b) > 0.6, "barchans: {:.0}% bare", 100.0 * bare(&b));
        assert!(bare(&b) > bare(&t) + 0.2);
    }

    /// Projects saved with Sinuosity open with the wind swinging 5° plus 50° per unit of it.
    #[test]
    fn sinuosity_migrates_to_wind_variability() {
        let mut old = Params::new();
        old.insert("sinuosity".into(), f(0.5));
        let p = Dunes.schema().migrate_params(&old);
        assert!(!p.contains_key("sinuosity"));
        assert_eq!(p["wind_spread"].as_f32(), 30.0);
        // A project that already has the new param keeps it.
        old.insert("wind_spread".into(), f(12.0));
        assert_eq!(
            Dunes.schema().migrate_params(&old)["wind_spread"].as_f32(),
            12.0
        );
    }
}
