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
    PinSchema, SliderRename, Unit, Value,
};

/// Angle of repose of dry sand.
pub(crate) const REPOSE_DEG: f32 = 33.0;
/// Slabs in a full-height dune: the slab is cut thin enough for about this many (and at most
/// a third of a repose slope's rise over one cell, as in Werner 1995), so small dunes on a
/// coarse grid are as finely layered as big ones.
const DUNE_SLABS: f32 = 14.0;
/// The smallest pile of sand kept as a dune: footprint across, in dune spacings, and height,
/// metres. Smaller ones are blown away.
const MIN_PILE_SPACINGS: f32 = 0.15;
const MIN_PILE_M: f32 = 0.5;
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

    /// The directions slip faces face, radians from the mean wind: down each wind of the
    /// regime.
    fn lee_sides(self) -> &'static [f32] {
        const L: f32 = LINEAR_HALF_DEG * std::f32::consts::PI / 180.0;
        const Q: f32 = std::f32::consts::FRAC_PI_2;
        match self {
            Form::Transverse | Form::Barchan => &[0.0],
            Form::Linear => &[L, -L],
            Form::Star => &[0.0, Q, 2.0 * Q, 3.0 * Q],
        }
    }

    /// Passes of the final smoothing along the mean wind and across it: mostly along the
    /// crest lines, which lie across the wind for transverse dunes and barchans and along it
    /// for linear ones; star dunes' arms run every way.
    fn smoothing(self) -> (usize, usize) {
        match self {
            Form::Transverse | Form::Barchan => (0, 6),
            Form::Linear => (6, 0),
            Form::Star => (2, 2),
        }
    }

    /// Mean sand depth over the dune height when Sand supply is left at 0: plentiful for
    /// transverse ridges, scarce for barchans.
    fn supply(self) -> f32 {
        match self {
            Form::Transverse => 0.25,
            Form::Barchan => 0.1,
            Form::Linear => 0.2,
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
            Form::Star => (e % 4) as f32 * std::f32::consts::FRAC_PI_2 + j,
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
#[allow(clippy::too_many_arguments)]
fn initial_sand(
    g: &Grid,
    form: Form,
    supply: f32,
    spacing: f32,
    h_slabs: f32,
    var: f32,
    seed: u32,
) -> Vec<i32> {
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
    // How much more (or less) sand than the form's own supply: patches and mounds grow with it.
    let more = supply / form.supply();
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
            let patchy = (1.0 + 1.6 * var * e).max(0.0);
            let mean = supply * patchy;
            let depth = match form {
                // Scarce sand: patches about a dune high with bare ground between.
                Form::Barchan => ((n - 0.05) * 4.0).clamp(0.0, 1.2) * patchy * more,
                // Tall mounds on a thin sheet, for the winds from all round to pull arms out of.
                Form::Star => mean * 0.15 + ((n - 0.05) * 4.0).clamp(0.0, 1.3) * patchy * more,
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
    // A lift carries as much sand as one of Werner's slabs (a third of a repose rise), so a
    // field cut into thinner slabs matures in the same number of steps.
    let lift_slabs = (w.repose / 3).max(1);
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
            'hops: for s in &hops {
                // Hops land on whole cells; rounding up or down by a hashed draw keeps the
                // mean hop exactly along the wind, whatever its angle to the grid.
                let (x0, y0) = (x, y);
                x += (hx + draw(g, i, j, s[0])).floor() as i64;
                y += (hy + draw(g, i, j, s[1])).floor() as i64;
                // A grain carried over a brink falls out of the wind at the first cell of the
                // lee it crosses, at the top of the slip face (grainfall), so faces build up
                // to the angle of repose instead of spreading over the whole shadow.
                let cells = (x - x0).abs().max((y - y0).abs()).max(1);
                for c in 1..=cells {
                    let cx = x0 + (x - x0) * c / cells;
                    let cy = y0 + (y - y0) * c / cells;
                    to = (cy.rem_euclid(nc) * na + cx.rem_euclid(na)) as usize;
                    if lee[to] {
                        break 'hops;
                    }
                }
                let stick = if h[to] > 0 { P_SAND } else { P_BARE };
                if draw(g, i, j, s[2]) < stick {
                    break;
                }
            }
            if to != k {
                let n = h[k].min(lift_slabs);
                delta[k].fetch_sub(n, Ordering::Relaxed);
                delta[to].fetch_add(n, Ordering::Relaxed);
            }
        }
    });
    w.h.par_iter_mut().zip(&w.delta).for_each(|(v, d)| {
        *v += d.swap(0, Ordering::Relaxed);
    });
}

/// Smooth the slabs' lumps away: `passes` of linear diffusion over the torus between
/// neighbours along the mean wind (`along`) or across it. Smoothing along the crest lines
/// evens out the slabs without rounding the profile a section across the crest shows, so
/// brinks and slip faces keep their shape, and what is left of the roughness lies across the
/// wind, as ripples do. Each edge carries one flux, so no sand is made or lost.
fn smooth(f: &mut Vec<f32>, g: &Grid, along: bool, passes: usize) {
    // `ring` order: (1, 0), (−1, 0) are along the wind, (0, 1), (0, −1) across it.
    let pair = if along { 0..2 } else { 2..4 };
    let mut next = vec![0.0f32; f.len()];
    for _ in 0..passes {
        let cur = &*f;
        next.par_chunks_mut(g.na).enumerate().for_each(|(j, row)| {
            for (i, v) in row.iter_mut().enumerate() {
                let c = cur[j * g.na + i];
                let n = ring(g, i, j);
                let s: f32 = n[pair.clone()].iter().map(|&q| cur[q] - c).sum();
                *v = c + 0.25 * s;
            }
        });
        std::mem::swap(f, &mut next);
    }
}

/// Blow away piles of sand too small to be dunes: any patch standing more than `sheet` slabs
/// high whose footprint is under `min_cells` cells, or which stands less than `min_relief`
/// slabs above the ground round it, is levelled to that ground. Patches are 8-connected over
/// the torus, found in a fixed order, so the result does not depend on threads.
fn remove_piles(h: &mut [f32], g: &Grid, sheet: f32, min_cells: usize, min_relief: f32) {
    let n = h.len();
    let mut seen = vec![false; n];
    let mut patch = Vec::new();
    let mut stack = Vec::new();
    for start in 0..n {
        if seen[start] || h[start] <= sheet {
            continue;
        }
        patch.clear();
        stack.push(start);
        seen[start] = true;
        let (mut top, mut ground) = (f32::NEG_INFINITY, f32::INFINITY);
        while let Some(k) = stack.pop() {
            patch.push(k);
            top = top.max(h[k]);
            for q in ring(g, k % g.na, k / g.na) {
                if h[q] > sheet {
                    if !seen[q] {
                        seen[q] = true;
                        stack.push(q);
                    }
                } else {
                    ground = ground.min(h[q]);
                }
            }
        }
        if !ground.is_finite() {
            continue;
        }
        if patch.len() < min_cells || top - ground < min_relief {
            for &k in &patch {
                h[k] = ground;
            }
        }
    }
}

/// Where a crest stands near one simulation cell, for rebuilding its brink sharp at the output's
/// resolution: the brink's height (slabs), the cell's distance downwind of it (cells, along the
/// grid axis the face was found on; negative upwind), and the windward slope (slabs per cell).
#[derive(Clone, Copy)]
struct Roof {
    brink: f32,
    d: f32,
    rise: f32,
}

/// Find every brink down the wind `(ux, uy)` (unit, in grid cells) and record a [`Roof`] on
/// the cells along the wind around it: three upwind and eight down its face. A brink is the
/// first cell of a slip face going downwind: the land one cell downwind lies more than `drop`
/// slabs below it, and it does not lie that far below the land one cell upwind. The land
/// between cells is read bilinearly, so the wind need not follow a grid axis. Its exact place
/// is where the windward slope, carried on through the two cells upwind, meets a face at
/// `repose` slabs a cell through the first face cell, so the grid's rounding of the top does
/// not lower it. Where two brinks claim a cell the higher wins.
fn roofs(h: &[f32], g: &Grid, (ux, uy): (f32, f32), drop: f32, repose: f32) -> Vec<Option<Roof>> {
    let (na, nc) = (g.na as i64, g.nc as i64);
    let idx = |i: i64, j: i64| (j.rem_euclid(nc) * na + i.rem_euclid(na)) as usize;
    let sample = |x: f32, y: f32| {
        let (i, j) = (x.floor(), y.floor());
        let (tx, ty) = (x - i, y - j);
        let (i, j) = (i as i64, j as i64);
        let a = h[idx(i, j)] * (1.0 - tx) + h[idx(i + 1, j)] * tx;
        let b = h[idx(i, j + 1)] * (1.0 - tx) + h[idx(i + 1, j + 1)] * tx;
        a * (1.0 - ty) + b * ty
    };
    let mut out: Vec<Option<Roof>> = vec![None; h.len()];
    for j in 0..nc {
        for i in 0..na {
            let (x, y) = (i as f32, j as f32);
            let at = |o: f32| sample(x + o * ux, y + o * uy);
            let (top, next) = (h[idx(i, j)], at(1.0));
            if top - next <= drop || at(-1.0) - top > drop {
                continue;
            }
            let rise = ((at(-1.0) - at(-3.0)) / 2.0).max(0.0);
            // Back: at(−1) + rise·(x + 1); face: next − repose·(x − 1); x in cells from here.
            let xb = ((next + repose - at(-1.0) - rise) / (rise + repose)).clamp(-1.0, 1.0);
            let brink = (at(-1.0) + rise * (xb + 1.0)).clamp(top, top + repose);
            for o in -3..=8i64 {
                let (ci, cj) = (
                    (x + o as f32 * ux).round() as i64,
                    (y + o as f32 * uy).round() as i64,
                );
                let k = idx(ci, cj);
                // The cell's own distance downwind of the brink.
                let d = (ci - i) as f32 * ux + (cj - j) as f32 * uy - xb;
                if out[k].is_none_or(|r| r.brink < brink) {
                    out[k] = Some(Roof { brink, d, rise });
                }
            }
        }
    }
    // The faces start on whole cells, so neighbouring lines' brinks step by a cell; average
    // each brink with its neighbours along the crest (across the wind) so the edge runs smooth.
    let (pi, pj) = ((-uy).round() as i64, ux.round() as i64);
    let (pi, pj) = if (pi, pj) == (0, 0) { (0, 1) } else { (pi, pj) };
    for pass in 0..3 {
        let prev = out.clone();
        for j in 0..nc {
            for i in 0..na {
                let k = idx(i, j);
                let Some(mut r) = prev[k] else { continue };
                let (mut n, mut brink, mut d) = (1.0, r.brink, r.d);
                for s in [-1, 1] {
                    if let Some(q) = prev[idx(i + s * pi, j + s * pj)] {
                        n += 1.0;
                        brink += q.brink;
                        // Read across to this cell: the neighbour may sit a little up or down
                        // the wind.
                        d += q.d - (s * pi) as f32 * ux - (s * pj) as f32 * uy;
                    }
                }
                // A brink with no neighbour along the crest is a lone pile's, not a dune's.
                if pass == 0 && n < 1.5 {
                    out[k] = None;
                    continue;
                }
                r.brink = brink / n;
                r.d = d / n;
                out[k] = Some(r);
            }
        }
    }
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
    /// Mean depth of loose sand, metres; 0 for the form's own.
    pub supply: f32,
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
        h: initial_sand(
            &g,
            form,
            if p.supply > 0.0 {
                p.supply / p.height.max(1e-3)
            } else {
                form.supply()
            },
            p.spacing,
            h_slabs,
            p.variation,
            p.seed,
        ),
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
    // Piles too small to be dunes blow away; then the slabs' lumps are smoothed.
    let across = MIN_PILE_SPACINGS * p.spacing / g.cell;
    remove_piles(
        &mut sand,
        &g,
        (0.1 * h_slabs).max(1.0),
        (across * across) as usize,
        MIN_PILE_M / slab,
    );
    ctx.cancel.check()?;
    let (along, across) = form.smoothing();
    smooth(&mut sand, &g, true, along);
    smooth(&mut sand, &g, false, across);
    // The brinks, found on the grid where the slip faces start, down each wind.
    let rep = repose as f32;
    let sides: Vec<Vec<Option<Roof>>> = form
        .lee_sides()
        .iter()
        .map(|&s| roofs(&sand, &g, (s.cos(), s.sin()), 0.75 * rep, rep))
        .collect();
    ctx.cancel.check()?;
    let (na, nc) = (g.na as i64, g.nc as i64);
    let wrap = |i: i64, j: i64| (j.rem_euclid(nc) * na + i.rem_euclid(na)) as usize;
    let at = |i: i64, j: i64| sand[wrap(i, j)];
    let out = Field::from_fn(ctx.w, ctx.h, ctx.extent, |px, py| {
        let [x, y] = ctx.extent.world_at(px, py, ctx.w, ctx.h);
        let (fa, fc) = g.at(x, y);
        let (i, j) = (fa.floor(), fc.floor());
        let (tx, ty) = (fa - i, fc - j);
        let (i, j) = (i as i64, j as i64);
        // The land: a cubic B-spline through the grid, smooth between cells and never
        // overshooting them; it keeps planes plane but rounds the brinks.
        let (wx, wy) = (bspline(tx), bspline(ty));
        let mut s = 0.0;
        for (b, wy) in wy.iter().enumerate() {
            let row: f32 = (0..4)
                .map(|a| wx[a] * at(i + a as i64 - 1, j + b as i64 - 1))
                .sum();
            s += wy * row;
        }
        // Near a brink, the roof it stands on: the windward slope and the face at repose
        // meeting in a sharp edge. Brink height and distance are interpolated between the
        // four cells round the point, so the edge follows the crest smoothly, as sharp as
        // the output's cells.
        for roof in &sides {
            let corners = [
                (roof[wrap(i, j)], (1.0 - tx) * (1.0 - ty)),
                (roof[wrap(i + 1, j)], tx * (1.0 - ty)),
                (roof[wrap(i, j + 1)], (1.0 - tx) * ty),
                (roof[wrap(i + 1, j + 1)], tx * ty),
            ];
            let (mut brink, mut d, mut rise, mut have) = (0.0, 0.0, 0.0, 0.0);
            for (r, w) in corners {
                if let Some(r) = r {
                    brink += w * r.brink;
                    d += w * r.d;
                    rise += w * r.rise;
                    have += w;
                }
            }
            if have < 1e-3 {
                continue;
            }
            let (brink, d, rise) = (brink / have, d / have, rise / have);
            let roof = brink - (-d * rise).max(d * rep);
            // Faded in from the edges of the cells that carry the brink, so the rebuilt edge
            // joins the land round it without a step.
            let fade = have * smoothstep(-3.0, -1.5, d);
            s = s.max(s + fade * (roof - s));
        }
        s * slab
    });
    drop(sand);
    drop(sides);
    // Any face that ends up steeper than repose (one oblique to the grid axis its brink was
    // found on) is laid back.
    Ok(avalanche(&out, REPOSE_DEG.to_radians().tan()))
}

/// Projects saved before the wind had a variability kept a 0–1 Sinuosity; the crests' wander
/// now comes from the wind swinging, so it becomes a swing of 5–55°.
const DUNES_SINUOSITY_BASE_DEG: f32 = 5.0;
const DUNES_SINUOSITY_DEG: f32 = 50.0;

fn migrate_dunes(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(s) = p.remove("sinuosity") {
        p.entry("wind_spread".into())
            .or_insert(ParamValue::Float(
                DUNES_SINUOSITY_BASE_DEG + DUNES_SINUOSITY_DEG * s.as_f32().clamp(0.0, 1.0),
            ));
    }
    p
}

/// A promoted Sinuosity slider (0-1) becomes a Wind variability slider over the same 5-55 degrees
/// the param maps to.
fn migrate_dunes_slider(old: &str) -> Option<SliderRename> {
    (old == "sinuosity").then_some(SliderRename {
        param: "wind_spread",
        scale: DUNES_SINUOSITY_DEG,
        offset: DUNES_SINUOSITY_BASE_DEG,
        unit: None,
    })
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
    .param(ParamSchema::float(
        "supply",
        "Sand supply",
        &format!(
            "How much loose sand there is, as its mean depth over the whole field. Little sand makes crescents on bare ground, plenty makes linked ridges. 0 = what the dune form usually has (about {} of the dune height for transverse ridges, {} for barchans).",
            Form::Transverse.supply(),
            Form::Barchan.supply()
        ),
        Unit::Metres,
        0.0,
        500.0,
        0.0
    ))
    .migrate(migrate_dunes)
    .migrate_slider(migrate_dunes_slider),
    |ctx, _inputs, p| {
        let form = Form::parse(p_str(p, "form"));
        let params = DuneParams {
            spacing: p_f32(p, "wavelength").max(1.0),
            height: p_f32(p, "height"),
            direction: p_f32(p, "direction"),
            spread: p_f32(p, "wind_spread"),
            variation: p_f32(p, "variation").clamp(0.0, 1.0),
            supply: p_f32(p, "supply").max(0.0),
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
        // Nor combed: crest directions spread, though transverse ridges do run across the wind,
        // more continuous since grains fall at the brink (the audit found 0.85 on the old erg).
        let aniso = crate::relief_metrics::aniso(&fl, 150.0);
        assert!(aniso <= 0.75, "anisotropy {aniso}");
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

    /// Brinks are razor edges at the output's resolution, not the simulation's: going downwind
    /// from a crest's summit, the slip face (steeper than 25°) starts within two output cells,
    /// though a simulation cell here is more than three output cells across.
    #[test]
    fn brinks_are_sharp_at_output_resolution() {
        let fl = transverse(1024, 90.0);
        let cell = fl.extent.metres_per_px(fl.w);
        let face = 25f32.to_radians().tan() * cell;
        let mut widths = vec![];
        for y in (0..fl.h).step_by(8) {
            for x in 1..fl.w - 16 {
                let c = fl.get(x, y);
                // A summit with a slip face more than 3 m deep below it.
                if !(c >= fl.get(x - 1, y) && c > fl.get(x + 1, y)) || c - fl.get(x + 15, y) < 3.0 {
                    continue;
                }
                if let Some(w) = (x..x + 15).position(|i| fl.get(i, y) - fl.get(i + 1, y) > face) {
                    widths.push(w);
                }
            }
        }
        assert!(widths.len() > 50, "only {} crests", widths.len());
        widths.sort_unstable();
        let median = widths[widths.len() / 2];
        assert!(median <= 2, "median brink {median} cells wide");
    }

    /// No piles too small to be dunes: every patch of sand more than half a metre high covers
    /// at least (0.15 × spacing)², here on transverse ridges and on linear ones.
    #[test]
    fn no_isolated_tiny_piles() {
        let lin = cook(
            256,
            1200.0,
            &[
                ("wavelength", f(150.0)),
                ("height", f(15.0)),
                ("form", ParamValue::Enum("linear".into())),
            ],
        );
        for fl in [transverse(256, 90.0), lin] {
            let cell = fl.extent.metres_per_px(fl.w);
            let least = ((0.15 * 150.0 / cell).powi(2)) as usize;
            let (w, h) = (fl.w as i64, fl.h as i64);
            let mut seen = vec![false; fl.data.len()];
            for start in 0..fl.data.len() {
                if seen[start] || fl.data[start] <= 0.5 {
                    continue;
                }
                let (mut size, mut edge, mut stack) = (0usize, false, vec![start]);
                seen[start] = true;
                while let Some(k) = stack.pop() {
                    size += 1;
                    let (x, y) = (k as i64 % w, k as i64 / w);
                    edge |= x == 0 || y == 0 || x == w - 1 || y == h - 1;
                    for (dx, dy) in [
                        (1, 0),
                        (-1, 0),
                        (0, 1),
                        (0, -1),
                        (1, 1),
                        (-1, -1),
                        (1, -1),
                        (-1, 1),
                    ] {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx < 0 || ny < 0 || nx >= w || ny >= h {
                            continue;
                        }
                        let q = (ny * w + nx) as usize;
                        if !seen[q] && fl.data[q] > 0.5 {
                            seen[q] = true;
                            stack.push(q);
                        }
                    }
                }
                // A patch the field's edge cuts may be a dune's corner.
                assert!(
                    edge || size >= least,
                    "a pile of {size} cells (least {least})"
                );
            }
        }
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

    /// A fictional old project: a Dunes node with a promoted Sinuosity slider (0-1) opens with a
    /// Wind variability slider over the 5-55 degrees the saved value maps to.
    #[test]
    fn a_promoted_sinuosity_slider_becomes_a_wind_variability_slider() {
        let reg = crate::registry();
        let mut g = tir_core::Graph::new();
        let mut old = Params::new();
        old.insert("sinuosity".into(), f(0.5));
        let id = g.add_node("dunes", old, [0.0, 0.0]);
        let mut sliders = vec![tir_core::Promoted {
            node: id,
            param: "sinuosity".into(),
            label: "Sinuosity".into(),
            min: 0.0,
            max: 1.0,
            unit: Unit::Ratio,
            help: String::new(),
            section: None,
        }];
        tir_core::migrate::project(&mut g, &mut sliders, &reg);
        assert_eq!(sliders[0].param, "wind_spread");
        assert_eq!((sliders[0].min, sliders[0].max), (5.0, 55.0));
        assert_eq!(g.nodes[&id].params["wind_spread"].as_f32(), 30.0);
        assert!(!g.nodes[&id].params.contains_key("sinuosity"));
    }

    /// The Sand supply help quotes the numbers the code uses.
    #[test]
    fn sand_supply_help_quotes_the_forms_supply() {
        let schema = Dunes.schema();
        let help = &schema.param_schema("supply").unwrap().help;
        assert!(help.contains("about 0.25 of the dune height"), "{help}");
        assert!(help.contains("0.1 for barchans"), "{help}");
    }
}
