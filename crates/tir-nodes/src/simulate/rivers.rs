//! Rivers: channels carved where enough land drains through a cell, with a water surface that
//! the viewport draws at its own height (not a flat sea plane).

use crate::geology::nearest_to;
use crate::noise::Fractal;
use crate::shapes::node;
use crate::simulate::flow::{
    ROUTING_DEFAULT_SEED, breached_surface, drainage_seed, fill_sinks, fill_sinks_to,
};
use crate::simulate::fluvial::{receivers, stack};
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

fn vw_of(half_width: f32, valley: f32) -> f32 {
    half_width * (1.0 + 12.0 * valley)
}

/// Seed of the noise that varies the banks along a river, at the default Rivers `seed`.
const BANK_SEED: u32 = 0x6261_6e6b;

/// (drainage noise, bank noise) seeds for a Rivers `seed`; at [`ROUTING_DEFAULT_SEED`] they are
/// the fixed seeds Rivers used before it had a seed parameter.
fn stream_seeds(seed: u32) -> (u32, u32) {
    (
        drainage_seed(seed),
        tir_core::hash::derive_seed(BANK_SEED, seed, ROUTING_DEFAULT_SEED),
    )
}
/// Wavelength of that noise (metres).
const BANK_NOISE_M: f32 = 420.0;
/// Banks rise from a river no steeper than an angle that wanders between these (degrees)
/// with the bank roughness, or than the land around them if that is steeper: a cliff left
/// where a channel cut into a valley side slopes back instead.
const BANK_SLOPE_MIN: f32 = 15.0;
const BANK_SLOPE_MAX: f32 = 32.0;
/// How far from the channel's edge the bank slope is limited, in channel half widths; the
/// limit eases off over the outer half so it leaves no step where it ends.
const BANK_SLOPE_REACH: f32 = 4.0;
/// Cells over which "the land around" is smoothed for the bank slope limit.
const BANK_LAND_BLUR: f32 = 8.0;

/// Walls of a cut through a rim rise this much steeper than the land around it, and at least
/// as steep as reaching the cut's depth within `WALL_DEEP_M` (a deep cut is a gorge whatever
/// the land beside its floor), between `WALL_MIN` and `WALL_MAX` (radians).
const WALL_OVER_LAND: f32 = 1.5;
const WALL_DEEP_M: f32 = 150.0;
const WALL_MIN: f32 = 0.24; // 14°
const WALL_MAX: f32 = 1.05; // 60°
/// Cells either side over which the land's slope is measured for a cut's walls.
const WALL_REACH: usize = 4;

/// Rise over run of the walls of a cut `deep` metres below the ground at cell `s` (see
/// `WALL_OVER_LAND`).
fn wall_slope(src: &Field, s: usize, deep: f32) -> f32 {
    let (w, hh) = (src.w as usize, src.h as usize);
    let mpp = src.extent.metres_per_px(src.w).max(1e-6);
    let (x, y) = (s % w, s / w);
    let at = |x: usize, y: usize| src.data[y.min(hh - 1) * w + x.min(w - 1)];
    let (x0, x1) = (x.saturating_sub(WALL_REACH), (x + WALL_REACH).min(w - 1));
    let (y0, y1) = (y.saturating_sub(WALL_REACH), (y + WALL_REACH).min(hh - 1));
    let gx = (at(x1, y) - at(x0, y)) / ((x1 - x0).max(1) as f32 * mpp);
    let gy = (at(x, y1) - at(x, y0)) / ((y1 - y0).max(1) as f32 * mpp);
    ((gx * gx + gy * gy).sqrt() * WALL_OVER_LAND)
        .max(deep / WALL_DEEP_M)
        .clamp(WALL_MIN.tan(), WALL_MAX.tan())
}

/// Lower each bank cell so the ground rises from the river no steeper than `limit[c]` (rise
/// over run): a chamfer sweep from the cells nearer the river (`dist`, in cells). Ground that
/// already rises more gently is left alone, so nothing is dug out of gentle land, and nothing
/// is ever raised.
fn limit_bank_slope(mut h: Field, limit: &[f32], dist: &[f32], mpp: f32) -> Field {
    let (w, hh) = (h.w as usize, h.h as usize);
    let band: Vec<usize> = (0..w * hh).filter(|&c| limit[c].is_finite()).collect();
    const STEPS: [(i64, i64, f32); 8] = [
        (-1, 0, 1.0),
        (1, 0, 1.0),
        (0, -1, 1.0),
        (0, 1, 1.0),
        (-1, -1, std::f32::consts::SQRT_2),
        (1, -1, std::f32::consts::SQRT_2),
        (-1, 1, std::f32::consts::SQRT_2),
        (1, 1, std::f32::consts::SQRT_2),
    ];
    let relax = |c: usize, h: &mut [f32]| {
        let (x, y) = ((c % w) as i64, (c / w) as i64);
        for (dx, dy, len) in STEPS {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= hh as i64 {
                continue;
            }
            let nb = ny as usize * w + nx as usize;
            if dist[nb] < dist[c] {
                h[c] = h[c].min(h[nb] + limit[c] * len * mpp);
            }
        }
    };
    for _ in 0..2 {
        for &c in &band {
            relax(c, &mut h.data);
        }
        for &c in band.iter().rev() {
            relax(c, &mut h.data);
        }
    }
    h
}

/// A Guide mask for Rivers: where it is strong, a valley is carved along it before the water
/// is routed, so the river follows it wherever that valley runs downhill.
pub struct Guide<'a> {
    /// 0..1; the guide itself is where it is at least [`GUIDE_ON`].
    pub mask: &'a Field,
    /// How far the valley is cut below the land at full strength (metres).
    pub depth: f32,
    /// How wide the valley reaches beyond the guide itself (metres).
    pub width: f32,
    /// 0..1: 0 is no guide at all.
    pub strength: f32,
}

/// The mask counts as the guide itself where it is at least this.
const GUIDE_ON: f32 = 0.5;
/// How far a guided valley's line wanders either side of the guide, as a share of its width.
const GUIDE_WANDER: f32 = 0.45;
/// How much deeper the middle line of the guide is cut than its edge, as a share of the depth.
const GUIDE_AXIS: f32 = 0.1;
/// How much of the land's detail finer than a tenth of the width stays on a guided floor.
const GUIDE_DETAIL: f32 = 0.3;
/// Seed of the noise that varies a guided valley's width, depth and edge, at the default
/// Rivers `seed`.
const GUIDE_SEED: u32 = 0x6775_6964;

/// The ground with a valley carved along `g`.
///
/// The valley is cut up to `depth` below the land smoothed over half its width, out to half its
/// width beyond the guide, falling gently to the guide's middle line. Its width, depth and edge
/// and that line wander with noise in world coordinates (seeded by the Rivers seed), and a blur
/// a few hundredths of its width across takes the cell steps off it, so it never reads as a
/// ruled trench. A hollow of the land's own deeper than the cut (a crater, a lake basin) is
/// left as it is.
///
/// It is kept only as deep as it drains: every hollow the cut would open (at a guide's end,
/// where it crosses a valley, where the land along it rises) is filled back to its spill
/// height, and never above the land. Draining into one of the land's own deep hollows counts:
/// those stay for Rivers' lakes and gorges, as without a guide. So the carve adds no hollow
/// of its own, and water routed over the new ground follows the guide wherever it runs
/// downhill and leaves it where it would climb.
fn guide_valley(src: &Field, g: &Guide, seed: u32) -> Field {
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.extent.metres_per_px(src.w).max(1e-6);
    let strength = g.strength.clamp(0.0, 1.0);
    let on: Vec<bool> = g.mask.data.iter().map(|&m| m >= GUIDE_ON).collect();
    let depth = g.depth.max(0.0) * strength;
    let width = g.width.max(mpp);
    if depth <= 0.0 || !on.iter().any(|&b| b) {
        return src.clone();
    }
    let (dist, _) = nearest_to(&on, w, hh);
    // How far inside the guide each cell lies (cells; 0 outside it).
    let off: Vec<bool> = on.iter().map(|&b| !b).collect();
    let (inner, _) = nearest_to(&off, w, hh);
    let hollow = deep_hollows(src, depth);
    // The floor follows the land smoothed over half the valley's width, so the spurs and side
    // gullies the guide crosses do not leave it rising and falling. The land's own detail,
    // finer than a tenth of the width, stays on the floor: a perfectly smooth floor would let
    // the water run down it in ruled grid lines.
    let smooth = smooth_over(src, 0.5 * width / mpp);
    let coarse = smooth_over(src, 0.1 * width / mpp);
    let gseed = tir_core::hash::derive_seed(GUIDE_SEED, seed, ROUTING_DEFAULT_SEED);
    let wave = (2.0 * width).max(300.0);
    let carve: Vec<f32> = (0..n)
        .into_par_iter()
        .map(|c| {
            // Widest reach: half the width, swollen 40%, plus the edge's and the line's wander.
            // A hollow deeper than the cut is left as it is.
            if hollow[c] || dist[c] * mpp > 0.95 * width {
                return 0.0;
            }
            let (x, y) = (c % w, c / w);
            let [wx, wy] = src.extent.world_at(x as u32, y as u32, src.w, src.h);
            let noise = |k: u32, size: f32| {
                Fractal {
                    octaves: 3,
                    lacunarity: 2.0,
                    gain: 0.5,
                    seed: gseed.wrapping_add(k),
                }
                .fbm(wx / size, wy / size)
            };
            // The valley's line wanders either side of the guide, over half a valley width,
            // so a straight stretch of guide does not give a ruled valley.
            let shift = |k: u32, at: usize, n: usize| {
                let s = GUIDE_WANDER * width * noise(k, 0.25 * wave) / mpp;
                (at as f32 + s).round().clamp(0.0, n as f32 - 1.0) as usize
            };
            let at = shift(4, y, hh) * w + shift(3, x, w);
            let d = dist[at] * mpp;
            // Across the guide itself (a drawn path's mask is as wide as the path) the floor
            // falls gently to its middle line, so the river follows that wandering line
            // instead of running straight down a flat floor.
            let axis = GUIDE_AXIS * depth * (inner[at] * mpp / (0.15 * width)).min(1.0);
            let half = 0.5 * width * (1.0 + 0.4 * noise(0, wave)).max(0.4);
            // The edge wanders; the guide itself stays at full depth.
            let t = d * (1.0 + 0.3 * noise(2, wave * 0.25)).max(0.4) / half;
            if t >= 1.0 {
                return 0.0;
            }
            // Deepest on the guide and falling towards it all the way across, so the lowest
            // line of the valley is the guide even where the land slopes across it; level with
            // the land at the edge.
            let p = (1.0 - t).powi(2);
            let floor = smooth.data[c] - depth * (1.0 + 0.15 * noise(1, wave)).max(0.5);
            let keep = GUIDE_DETAIL * (src.data[c] - coarse.data[c]);
            (src.data[c] - keep - floor).max(0.0) * p + axis
        })
        .collect();
    let carve = smooth_over(
        &Field {
            w: src.w,
            h: src.h,
            extent: src.extent,
            data: carve,
        },
        0.03 * width / mpp,
    );
    let cut = zip(src, &carve, |s, c| s - c);
    // Only the hollows the cut opens are filled back. The land's own deep hollows (a crater,
    // a lake basin) are left to Rivers' lakes and gorges, as without a guide: water reaching
    // one is home, so a cut running down into it is not filled up to its spill into a shelf
    // along its wall.
    zip(&fill_sinks_to(&cut, 0.0, &hollow), src, f32::min)
}

/// The cells of the hollows in `f` deeper than `depth` at their deepest: those a guide's cut
/// could not drain. Shallower ones (the small pits any noisy land has) count as land.
fn deep_hollows(f: &Field, depth: f32) -> Vec<bool> {
    let (w, h) = (f.w as usize, f.h as usize);
    let filled = fill_sinks(f, 0.0);
    let wet: Vec<bool> = (0..w * h).map(|i| filled.data[i] > f.data[i]).collect();
    let mut out = vec![false; w * h];
    let mut seen = vec![false; w * h];
    for s in 0..w * h {
        if seen[s] || !wet[s] {
            continue;
        }
        seen[s] = true;
        let (mut todo, mut cells, mut deepest) = (vec![s], vec![], 0.0f32);
        while let Some(i) = todo.pop() {
            cells.push(i);
            deepest = deepest.max(filled.data[i] - f.data[i]);
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if wet[j] && !seen[j] {
                        seen[j] = true;
                        todo.push(j);
                    }
                }
            }
        }
        if deepest > depth {
            for i in cells {
                out[i] = true;
            }
        }
    }
    out
}

/// `f` smoothed over about `radius_px` cells: three box filters each way (close to a Gaussian
/// of that sigma), from running sums, so a wide radius costs no more than a narrow one.
fn smooth_over(f: &Field, radius_px: f32) -> Field {
    let r = radius_px.round().max(1.0) as usize;
    let (w, h) = (f.w as usize, f.h as usize);
    // One box filter along a run of values, the end values carried on beyond either end.
    let pass = |data: &mut [f32]| {
        let len = data.len();
        let mut acc = Vec::with_capacity(len + 1);
        acc.push(0.0f64);
        for (k, &v) in data.iter().enumerate() {
            acc.push(acc[k] + v as f64);
        }
        let (first, last) = (data[0] as f64, data[len - 1] as f64);
        // Sum of the first `a` values, extended by the end values beyond either end.
        let sum = |a: i64| -> f64 {
            if a <= 0 {
                a as f64 * first
            } else if a as usize > len {
                acc[len] + (a as usize - len) as f64 * last
            } else {
                acc[a as usize]
            }
        };
        for (k, v) in data.iter_mut().enumerate() {
            let (lo, hi) = (k as i64 - r as i64, k as i64 + r as i64 + 1);
            *v = ((sum(hi) - sum(lo)) / (2 * r + 1) as f64) as f32;
        }
    };
    let mut out = f.data.clone();
    for _ in 0..3 {
        out.par_chunks_mut(w).for_each(pass);
        // Columns: each copied out, filtered and copied back by its own task.
        let mut cols = vec![0.0f32; w * h];
        cols.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
            for (y, v) in col.iter_mut().enumerate() {
                *v = out[y * w + x];
            }
            pass(col);
        });
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                *v = cols[x * h + y];
            }
        });
    }
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: out,
    }
}

/// No lake at this cell (see [`lakes`]).
const NO_LAKE: u32 = u32::MAX;

/// Lakes in the hollows a river runs through: the connected cells the sink fill raised, seeded
/// from river cells. A hollow no deeper than `max_depth` fills to its spill level, with the
/// terrain as its shore. A deeper one holds a lake `max_depth` deep on its floor, and the river
/// leaves it through a gorge cut in the rim down to that lake. Returns each cell's lake (or
/// [`NO_LAKE`]) and each lake's surface height.
fn lakes(
    filled: &[f32],
    src: &[f32],
    inside: &[bool],
    max_depth: f32,
    w: usize,
    h: usize,
) -> (Vec<u32>, Vec<f32>) {
    let wet = |i: usize| filled[i] - src[i] > 0.5;
    let mut lake = vec![NO_LAKE; w * h];
    let mut surface = Vec::new();
    let mut seen = vec![false; w * h];
    for seed in 0..w * h {
        if seen[seed] || !inside[seed] || !wet(seed) {
            continue;
        }
        seen[seed] = true;
        let (mut todo, mut cells, mut floor) = (vec![seed], vec![], f32::INFINITY);
        while let Some(i) = todo.pop() {
            cells.push(i);
            floor = floor.min(src[i]);
            let (x, y) = (i % w, i / w);
            for (ok, j) in [
                (x > 0, i.wrapping_sub(1)),
                (x + 1 < w, i + 1),
                (y > 0, i.wrapping_sub(w)),
                (y + 1 < h, i + w),
            ] {
                if ok && !seen[j] && wet(j) {
                    seen[j] = true;
                    todo.push(j);
                }
            }
        }
        let top = filled[seed].min(floor + max_depth);
        if max_depth <= 0.0 || top <= floor + 0.5 {
            continue;
        }
        let id = surface.len() as u32;
        for i in cells {
            if src[i] < top || top >= filled[seed] {
                lake[i] = id;
            }
        }
        surface.push(top);
    }
    (lake, surface)
}

/// Topological order (receivers first), drainage area and river cells for receivers `rcv`.
fn drain(rcv: &[u32], mpp: f32, a0: f32) -> (Vec<u32>, Vec<f32>, Vec<bool>) {
    let order = stack(rcv);
    let mut area = vec![mpp * mpp; rcv.len()];
    for &i in order.iter().rev() {
        let r = rcv[i as usize] as usize;
        if r != i as usize {
            area[r] += area[i as usize];
        }
    }
    let inside = area.iter().map(|&a| a >= a0).collect();
    (order, area, inside)
}

/// Course slope above which the banks are not checked (see [`bank_floor`]).
const BANK_SLOPE: f32 = 0.05;

/// Lowest ground across the channel at river cell `i`, out to `reach` metres either side:
/// sampled along the perpendicular to the course a few cells downstream.
fn bank_floor(src: &Field, rcv: &[u32], i: usize, reach: f32, mpp: f32) -> f32 {
    let w = src.w as usize;
    let mut k = i;
    for _ in 0..3 {
        k = rcv[k] as usize;
    }
    let (dx, dy) = (
        (k % w) as f32 - (i % w) as f32,
        (k / w) as f32 - (i / w) as f32,
    );
    let len = (dx * dx + dy * dy).sqrt();
    // On a steep reach the banks stand above the water anyway, and a sideways step off a
    // course that runs in 45° steps lands downstream, not on a bank.
    if len == 0.0 || (src.data[i] - src.data[k]) / (len * mpp) > BANK_SLOPE {
        return f32::INFINITY;
    }
    let (px, py) = (-dy / len, dx / len);
    let (x, y) = ((i % w) as f32, (i / w) as f32);
    let steps = (reach / mpp).ceil().max(1.0) as i32;
    let mut lo = f32::INFINITY;
    for t in 1..=steps {
        for side in [-1.0f32, 1.0] {
            let d = t as f32 * side;
            let sx = (x + px * d).round().clamp(0.0, src.w as f32 - 1.0) as u32;
            let sy = (y + py * d).round().clamp(0.0, src.h as f32 - 1.0) as u32;
            lo = lo.min(src.get(sx, sy));
        }
    }
    lo
}

/// Running minimum of the water level from upstream to downstream along the river courses:
/// water never climbs. `order` lists receivers before donors.
fn settle_downstream(level: &mut [f32], inside: &[bool], rcv: &[u32], order: &[u32]) {
    for &i in order.iter().rev() {
        let (i, r) = (i as usize, rcv[i as usize] as usize);
        if r != i && inside[i] && inside[r] {
            level[r] = level[r].min(level[i]);
        }
    }
}

/// Deepest dent in a river's water that [`settle_dents`] fills (metres).
const DENT_M: f32 = 1.0;
/// Deepest hole beside a river that the sea may leave below the river's water (metres).
const SEA_DENT_M: f32 = 5.0;

/// Smoothing the water along a course and holding a lake flat can leave a few wet cells a few
/// centimetres below every way out (a channel cell just upstream of a lake, a channel cell
/// beside a lake's shore): water that would have to climb to leave. Such a dent, up to `max`
/// deep, fills to its spill height and stands there as a tiny pool. The way out is over the
/// top surface (the water where wet, else the ground) to the border or an `outlets` cell (a
/// lake). `only`: the cells that may be filled (all wet cells when `None`).
fn settle_dents(
    mut water: Field,
    ground: &Field,
    outlets: &[bool],
    only: Option<&[bool]>,
    max: f32,
) -> Field {
    let wet = |w: f32, g: f32| w > g + 0.05;
    let top = zip(&water, ground, f32::max);
    let out = fill_sinks_to(&top, 0.0, outlets);
    for (i, v) in water.data.iter_mut().enumerate() {
        let climb = out.data[i] - top.data[i];
        let may = only.is_none_or(|o| o[i]);
        if may && wet(*v, ground.data[i]) && climb > 0.0 && climb <= max {
            *v = out.data[i];
        }
    }
    water
}

/// The Sea's water surface: `level` everywhere, merged with the river water where that stands
/// higher. Where a river cut below sea level runs into the sea above it, a hole in its banks
/// would hold the sea below the river beside it: such a hole fills to the river. The sea itself
/// never rises above its level.
pub fn sea_water(ground: &Field, river: Option<&Field>, level: f32) -> Field {
    let Some(river) = river else {
        return ground.map(|_| level);
    };
    let merged = river.map(|v| v.max(level));
    let holes = sea_holes(ground, river, level);
    let sea: Vec<bool> = (0..holes.len())
        .map(|i| ground.data[i] < level && river.data[i] < level && !holes[i])
        .collect();
    settle_dents(merged, ground, &sea, Some(&holes), SEA_DENT_M)
}

/// Cells the Sea may lift above its level: small pools of sea (ground below `level`, no river
/// water above it) cut off from the open sea and lying against river water that stands above
/// the level, such as a hole in the bank of a river cut below sea level. The open sea (a pool
/// touching the border, or the largest pool) and pools nowhere near such a river keep the
/// level exactly.
pub fn sea_holes(ground: &Field, river: &Field, level: f32) -> Vec<bool> {
    let (w, h) = (ground.w as usize, ground.h as usize);
    let n = w * h;
    let sea: Vec<bool> = (0..n)
        .map(|i| ground.data[i] < level && river.data[i] < level)
        .collect();
    let above = |j: usize| river.data[j] >= level && river.data[j] > ground.data[j] + 0.05;
    let mut comp = vec![u32::MAX; n];
    // (cells, touches the border, lies against river water above the level)
    let mut comps: Vec<(Vec<usize>, bool, bool)> = Vec::new();
    for s in 0..n {
        if !sea[s] || comp[s] != u32::MAX {
            continue;
        }
        let id = comps.len() as u32;
        let (mut cells, mut border, mut river_side) = (Vec::new(), false, false);
        comp[s] = id;
        let mut todo = vec![s];
        while let Some(i) = todo.pop() {
            cells.push(i);
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            border |= x == 0 || y == 0 || x == w as i64 - 1 || y == h as i64 - 1;
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if sea[j] && comp[j] == u32::MAX {
                        comp[j] = id;
                        todo.push(j);
                    } else if !sea[j] && above(j) {
                        river_side = true;
                    }
                }
            }
        }
        comps.push((cells, border, river_side));
    }
    let largest = (0..comps.len()).max_by_key(|&c| (comps[c].0.len(), usize::MAX - c));
    let mut out = vec![false; n];
    for (c, (cells, border, river_side)) in comps.iter().enumerate() {
        if *river_side && !*border && Some(c) != largest {
            for &i in cells {
                out[i] = true;
            }
        }
    }
    out
}

pub struct RiverResult {
    pub height: Field,
    pub water: Field,
    pub rivers: Field,
    pub depth: Field,
    /// River cells: enough land drains through them.
    pub course: Vec<bool>,
    /// Each cell's downstream neighbour along the courses (its own index at the border).
    pub receiver: Vec<u32>,
    /// Cells inside a lake.
    pub lake: Vec<bool>,
}

/// `min_area_m2`: drainage area at which a stream counts as a river. `width`/`depth` apply at
/// that area and grow with the square root of the area. `valley` widens a gentle valley floor.
/// `seed` picks the routing across flats and the bank roughness ([`stream_seeds`]). With a
/// `guide`, the rivers run over the ground with its valley carved ([`guide_valley`]), which is
/// the height they return.
#[allow(clippy::too_many_arguments)]
pub fn rivers(
    src: &Field,
    min_area_m2: f32,
    width: f32,
    depth: f32,
    valley: f32,
    fill: f32,
    lake_depth: f32,
    bank_noise: f32,
    seed: u32,
    guide: Option<&Guide>,
) -> RiverResult {
    let carved = guide.map(|g| guide_valley(src, g, seed));
    let src = carved.as_ref().unwrap_or(src);
    let (drainage, bank_seed) = stream_seeds(seed);
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.extent.metres_per_px(src.w).max(1e-6);
    // Hollows are measured on the plainly filled surface. Courses follow the real ground
    // downhill and leave every hollow through a cut in its rim; across flats they meander
    // instead of ruling grid lines.
    let filled = fill_sinks(src, 0.0);
    let route = breached_surface(src, drainage);
    let (rcv, _) = receivers(&route.data, w, hh, mpp);
    let a0 = min_area_m2.max(mpp * mpp);
    let (order, area, inside) = drain(&rcv, mpp, a0);
    let none = Field {
        w: src.w,
        h: src.h,
        extent: src.extent,
        data: vec![-1.0e9; n],
    };
    if !inside.iter().any(|&b| b) {
        return RiverResult {
            height: src.clone(),
            water: none,
            rivers: Field::new(src.w, src.h, src.extent),
            depth: Field::new(src.w, src.h, src.extent),
            course: inside,
            receiver: rcv,
            lake: vec![false; n],
        };
    }
    let (lake, surface) = lakes(&filled.data, &src.data, &inside, lake_depth, w, hh);
    // Per river cell: half width, channel depth and water level. The level sits below the
    // ground at the cell and below the lowest bank across the channel, so the banks hold the
    // water; downstream it never rises, so where a course climbs out of a hollow over its rim
    // the channel is cut down through the rim instead of the water running uphill.
    let mut half = vec![0.0f32; n];
    let mut dep = vec![0.0f32; n];
    let mut level = vec![0.0f32; n];
    for i in 0..n {
        if inside[i] {
            let s = (area[i] / a0).powf(0.35);
            half[i] = (width * 0.5 * s).max(mpp * 0.75);
            dep[i] = (depth * s.sqrt()).min(depth * 4.0);
            level[i] = if lake[i] != NO_LAKE {
                surface[lake[i] as usize] - depth * (1.0 - fill)
            } else {
                let own = src.data[i] - dep[i] * (1.0 - fill);
                own.min(bank_floor(src, &rcv, i, half[i] + mpp, mpp) - 0.25)
            };
        }
    }
    settle_downstream(&mut level, &inside, &rcv, &order);
    // A lake is flat: its surface is the lowest level any river cell in it reached.
    let mut lake_level: Vec<f32> = surface.iter().map(|s| s - depth * (1.0 - fill)).collect();
    for i in 0..n {
        if lake[i] != NO_LAKE && inside[i] {
            let l = &mut lake_level[lake[i] as usize];
            *l = l.min(level[i]);
        }
    }
    for i in 0..n {
        if inside[i] && lake[i] != NO_LAKE {
            level[i] = lake_level[lake[i] as usize];
        }
    }
    settle_downstream(&mut level, &inside, &rcv, &order);
    // Below its spill a hollow can hold several pools; only those the river runs through hold
    // water, so no pond is left standing below a dry sill.
    let mut pool = vec![NO_LAKE; n];
    let mut todo: Vec<usize> = (0..n)
        .filter(|&i| inside[i] && lake[i] != NO_LAKE)
        .collect();
    for &i in &todo {
        pool[i] = lake[i];
    }
    while let Some(i) = todo.pop() {
        let l = lake[i];
        let (x, y) = (i % w, i / w);
        for (ok, j) in [
            (x > 0, i.wrapping_sub(1)),
            (x + 1 < w, i + 1),
            (y > 0, i.wrapping_sub(w)),
            (y + 1 < hh, i + w),
        ] {
            if ok && pool[j] == NO_LAKE && lake[j] == l && src.data[j] < lake_level[l as usize] {
                pool[j] = l;
                todo.push(j);
            }
        }
    }
    // Parameters come from the nearest true river cell; the distance comes from a smoothed
    // outline of the channel, so the 45° steps of steepest-descent routing round off.
    let (_, idx) = nearest_to(&inside, w, hh);
    let outline = gaussian_blur(
        &Field {
            w: src.w,
            h: src.h,
            extent: src.extent,
            data: inside.iter().map(|&b| if b { 1.0 } else { 0.0 }).collect(),
        },
        1.6,
    );
    // Union with the true cells so one-cell streams survive the blur.
    let rounded: Vec<bool> = outline
        .data
        .iter()
        .zip(&inside)
        .map(|(&v, &b)| b || v >= 0.42)
        .collect();
    let (dist, _) = nearest_to(&rounded, w, hh);
    // Across a channel the water is level: a cell takes the mean level of the course cells
    // within the channel's half width of it (on a steep reach, the single nearest course cell
    // can sit a step up- or downstream of a neighbour across the channel). Only courses at least
    // half as big count, so a small stream joining a river does not lift the river; and never
    // above the nearest course cell, so where a river steps down (below a confluence or a
    // lake's outlet) the mean does not lift the water above what flows into it.
    let cross: Vec<f32> = (0..n)
        .into_par_iter()
        .map(|c| {
            let s = idx[c] as usize;
            let reach = half[s] + mpp;
            if dist[c] * mpp > reach {
                return level[s];
            }
            let r = (reach / mpp).ceil() as i64;
            let (cx, cy) = ((c % w) as i64, (c / w) as i64);
            let (mut sum, mut cnt) = (0.0f64, 0u32);
            for y in (cy - r).max(0)..=(cy + r).min(hh as i64 - 1) {
                for x in (cx - r).max(0)..=(cx + r).min(w as i64 - 1) {
                    let j = y as usize * w + x as usize;
                    let (dx, dy) = ((x - cx) as f32, (y - cy) as f32);
                    if inside[j]
                        && area[j] >= 0.5 * area[s]
                        && (dx * dx + dy * dy).sqrt() * mpp <= reach
                    {
                        sum += level[j] as f64;
                        cnt += 1;
                    }
                }
            }
            if cnt == 0 {
                level[s]
            } else {
                ((sum / cnt as f64) as f32).min(level[s])
            }
        })
        .collect();
    let hmin = src.min_max().0;
    let bank = 20.0f32.to_radians().tan();
    // Where the channel is cut deeper than its banks reach (through a rim), walls rise from the
    // top of the banks to the ground, as steep as the land around the cut and no steeper: a
    // gorge among cliffs, a soft-sided cut through grassy hills (a 60° wall there reads as a
    // dug trench). The land's steepness is the slope of the ground across a few cells.
    let wall_of = |s: usize, deep: f32| wall_slope(src, s, deep);
    let mut height = src.data.clone();
    let mut water = vec![0.0f32; n];
    let mut outside = vec![0.0f32; n];
    let mut drop = vec![0.0f32; n];
    let mut gorge = vec![0.0f32; n];
    let mut rmask = vec![0.0f32; n];
    // Per cell, the steepest a bank may rise towards it (rise over run; infinite away from
    // the banks).
    let mut bank_limit = vec![f32::INFINITY; n];
    let land = gaussian_blur(src, BANK_LAND_BLUR);
    for c in 0..n {
        let s = idx[c] as usize;
        let d = dist[c] * mpp;
        let hw = half[s];
        let lv = cross[c];
        let bed = lv - dep[s] * fill;
        if d <= hw {
            let t = d / hw;
            height[c] = height[c].min(bed + dep[s] * t * t);
            rmask[c] = 1.0;
        } else {
            // Bank roughness: the valley floor's width and the banks' steepness wander along
            // the river (noise in world coordinates), so the line where the bank meets the
            // land does not run at one distance from the water.
            let [wx, wy] = src
                .extent
                .world_at((c % w) as u32, (c / w) as u32, src.w, src.h);
            let rough = |k: u32| {
                Fractal {
                    octaves: 3,
                    lacunarity: 2.0,
                    gain: 0.5,
                    seed: bank_seed.wrapping_add(k),
                }
                .fbm(wx / BANK_NOISE_M, wy / BANK_NOISE_M)
                    * bank_noise
            };
            let (r0, r1, r2) = (rough(0), rough(1), rough(2));
            let vw = vw_of(hw, valley) * (1.0 + 0.8 * r0).max(0.3);
            let bank = bank * (1.0 + 0.6 * r1).max(0.4);
            // Only where the level was lowered below the cell's own (out of a hollow, over a
            // rim) is the channel a cut through the ground; a channel as deep as its Depth asks
            // keeps its own banks. In a cut the banks are no steeper than its walls.
            let lowered = src.data[s] - dep[s] * (1.0 - fill) - level[s] > 0.5;
            let wall = if lowered {
                wall_of(s, src.data[s] - lv)
            } else {
                1.0
            };
            let bank = if lowered { bank.min(wall) } else { bank };
            let top = lv + 0.3 + (vw - hw) * bank;
            let cut = if lowered { src.data[s] - top } else { 0.0 };
            if d < vw {
                height[c] = height[c].min(lv + 0.3 + (d - hw) * bank);
            } else if cut > 0.0 && d < vw + 1.5 * cut / wall {
                height[c] = height[c].min(top + (d - vw) * wall);
            }
            rmask[c] = (1.0 - (d - hw) / hw.max(1.0)).clamp(0.0, 1.0);
            // A cut through a rim keeps its whole cross-section: banks and walls up to the
            // ground, not just the channel.
            if cut > 0.0 && d < vw + 1.5 * cut / wall {
                gorge[c] = 1.0;
            }
            // Where the channel is cut into a valley side, its bank would stand as a cliff at
            // one distance from the water along the whole river; the bank slope limit (after
            // this loop) lays it back. The angle wanders with the bank roughness.
            // How far back the bank is laid wanders too, so its top edge is no line either.
            let reach = BANK_SLOPE_REACH * hw * (1.0 + 1.2 * r0).clamp(0.3, 2.0);
            let out = (d - hw) / reach.max(mpp);
            if out < 1.0 {
                let (x, y) = ((c % w) as u32, (c / w) as u32);
                let around = land.slope_deg(x, y).to_radians().tan();
                let angle =
                    BANK_SLOPE_MIN + (BANK_SLOPE_MAX - BANK_SLOPE_MIN) * (0.5 + r2).clamp(0.0, 1.0);
                let t = angle.to_radians().tan().max(around * 1.1);
                let ease = ((out - 0.5) / 0.5).max(0.0);
                bank_limit[c] = t * (1.0 + 30.0 * ease * ease);
            }
        }
        // How far the water surface is extrapolated away from the channel; it slopes down
        // there (below) so it stays hidden under the banks instead of flooding the next valley.
        let out = (d - hw).max(0.0);
        outside[c] = out;
        drop[c] = out * 0.12 + (d - vw_of(hw, valley) * 2.0).max(0.0).powi(2) * 0.05;
        water[c] = lv;
        if pool[c] != NO_LAKE {
            outside[c] = 0.0;
            drop[c] = 0.0;
        }
    }
    let mk = |data: Vec<f32>| Field {
        w: src.w,
        h: src.h,
        extent: src.extent,
        data,
    };
    // Steepest-descent paths turn in 45° steps; a one-cell blur inside the channel takes the
    // staircase off the banks and the water surface.
    let rmask = mk(rmask);
    let raw = mk(height);
    let carved = gaussian_blur(&raw, 1.0);
    let keep = zip(&rmask, &gaussian_blur(&mk(gorge), 1.0), f32::max);
    let height = zip3(&mk(src.data.clone()), &carved, &keep, |s, c, m| {
        s + (c - s) * m
    });
    let height = zip(&height, &carved, |h, c| h.min(c.max(h - 1.0)));
    let height = limit_bank_slope(height, &bank_limit, &dist, mpp);
    // Under the water the blur must not lift the bed: in a narrow cut through steep ground it
    // would dam the channel. The bed there is hidden, so its staircase does not show.
    let height = zip3(
        &height,
        &raw,
        &rmask,
        |h, r, m| if m >= 1.0 { h.min(r) } else { h },
    );
    // The level is smoothed before the surface drops away beside the channel: blurring the
    // dropped surface would pull the water at the channel's edges below the level. Smoothing
    // only ever lowers it, so a step down (below a confluence) is not lifted into a sill that
    // the water upstream would have to climb.
    let level_field = mk(water);
    let water = zip(&gaussian_blur(&level_field, 1.0), &level_field, f32::min);
    // Never far below the terrain: the viewport draws the water as a grid, and vertices
    // kilometres underground make triangles that cover the screen. Off the channel and its
    // lakes the ground decides: where the land beside a river is lower than the river, the
    // extrapolated surface would stand above it as a slab with sheer sides. The rest of a lake's
    // hollow keeps the lake's surface where the ground covers it, so the drawn surface meets the
    // shore flat instead of dropping away under it.
    let water = Field {
        data: (0..n)
            .map(|c| {
                let v = (water.data[c] - drop[c]).max(hmin - 50.0);
                if pool[c] != NO_LAKE {
                    return v.max(lake_level[pool[c] as usize]);
                }
                let h = height.data[c];
                if lake[c] != NO_LAKE && h >= lake_level[lake[c] as usize] {
                    return lake_level[lake[c] as usize];
                }
                let out = outside[c];
                if out > 0.0 {
                    v.min(h - 2.0 - out * 0.5).max(hmin - 50.0)
                } else {
                    v
                }
            })
            .collect(),
        ..water
    };
    let in_pool: Vec<bool> = pool.iter().map(|&p| p != NO_LAKE).collect();
    let water = settle_dents(water, &height, &in_pool, None, DENT_M);
    let depth = zip(&water, &height, |w, h| (w - h).max(0.0));
    let dmax = depth.data.iter().cloned().fold(0.0f32, f32::max).max(1e-6);
    RiverResult {
        height,
        water,
        rivers: rmask,
        depth: depth.map(|v| v / dmax),
        course: inside,
        receiver: rcv,
        lake: lake.iter().map(|&l| l != NO_LAKE).collect(),
    }
}

/// [`rivers`] with a Rivers node's parameters (filled in to their defaults) and the mask wired
/// into its Guide, if any.
pub fn rivers_with(src: &Field, guide: Option<&Field>, p: &Params) -> RiverResult {
    let guide = guide.map(|mask| Guide {
        mask,
        depth: p_f32(p, "guide_depth"),
        width: p_f32(p, "guide_width"),
        strength: p_f32(p, "guide_strength"),
    });
    rivers(
        src,
        p_f32(p, "min_area") * 1.0e6,
        p_f32(p, "width"),
        p_f32(p, "depth"),
        p_f32(p, "valley"),
        p_f32(p, "fill"),
        p_f32(p, "lake_depth"),
        p_f32(p, "bank_noise"),
        p_seed_or(p, "seed", ROUTING_DEFAULT_SEED),
        guide.as_ref(),
    )
}

node!(
    Rivers,
    NodeSchema::new(
        "rivers",
        "Rivers",
        "Simulate",
        "Carves river channels where enough land drains through, and gives them a water surface the viewport can draw. A Guide mask leads them along a line you drew."
    )
    .beginner()
    .synonyms(&[
        "river",
        "stream",
        "creek",
        "water",
        "channel",
        "lake",
        "flow",
        "guide",
        "drawn river",
        "river path",
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional_mask_only("guide"))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("water", DataKind::Height))
    .output(PinSchema::new("rivers", DataKind::Mask))
    .output(PinSchema::new("depth", DataKind::Mask))
    .param(
        ParamSchema::float(
            "min_area",
            "Catchment to start a river",
            "How much land (in square kilometres) must drain through a point before it becomes a river.",
            Unit::Ratio,
            0.01,
            200.0,
            1.0
        )
        .log()
    )
    .param(ParamSchema::float(
        "width",
        "Width",
        "Width of a river at the starting catchment; bigger rivers are wider.",
        Unit::Metres,
        2.0,
        500.0,
        25.0
    ))
    .param(ParamSchema::float(
        "depth",
        "Depth",
        "Depth of the channel at the starting catchment.",
        Unit::Metres,
        0.5,
        100.0,
        5.0
    ))
    .param(ParamSchema::float(
        "valley",
        "Valley floor",
        "0 = just the channel, 1 = a wide flat floodplain either side.",
        Unit::Ratio,
        0.0,
        1.0,
        0.3
    ))
    .param(ParamSchema::float(
        "fill",
        "How full",
        "How much of the channel depth is water: 1 = brim full, 0.1 = a stream at the bottom of a gorge.",
        Unit::Ratio,
        0.05,
        1.0,
        0.85
    ))
    .param(ParamSchema::float(
        "lake_depth",
        "Lakes up to",
        "Hollows a river runs through fill as lakes up to this deep. A deeper hollow keeps a lake this deep on its floor, and the river cuts a gorge through the rim down to it.",
        Unit::Metres,
        0.0,
        500.0,
        30.0
    ))
    .param(ParamSchema::float(
        "bank_noise",
        "Bank roughness",
        "Varies the width and steepness of the banks along the river, so they do not follow the water as one even line. 0 = even banks.",
        Unit::Ratio,
        0.0,
        1.0,
        0.6
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Changes the river's exact course across flat ground and the wobble of its banks, without changing how big it is.",
        ROUTING_DEFAULT_SEED
    ))
    .param(ParamSchema::float(
        "guide_depth",
        "Guide depth",
        "How deep a valley is cut along the Guide, at full strength. It is never cut deeper than water can drain out of it.",
        Unit::Metres,
        0.0,
        200.0,
        25.0
    ))
    .param(ParamSchema::float(
        "guide_width",
        "Guide width",
        "How far the valley along the Guide reaches beyond the guide itself, from one side to the other.",
        Unit::Metres,
        20.0,
        3000.0,
        400.0
    ))
    .param(ParamSchema::float(
        "guide_strength",
        "Guide strength",
        "How strongly the Guide leads the river: 0 = not at all, 1 = a valley cut to the full Guide depth.",
        Unit::Ratio,
        0.0,
        1.0,
        1.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let r = rivers_with(src, opt_field(inputs, 1).map(|f| &**f), p);
        let _ = ctx;
        Ok(vec![height(r.height), height(r.water), mask(r.rivers), mask(r.depth)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    /// Land rising 0.05 to +x along a low crest at y = 40 (it falls 0.02 to either side), with
    /// a ridge 30 m high across the crest at x = 64; a guide along the crest from x = 8 to
    /// x = 120: up the slope, along the crest and over the ridge. Water left alone runs off the
    /// crest sideways; the land has no hollow.
    fn guided_case() -> (Field, Field) {
        let e = Extent::square(1280.0);
        let land = Field::from_fn(128, 80, e, |x, y| {
            let across = (y as f32 - 40.0).abs();
            let ridge = 30.0
                * (1.0 - (x as f32 - 64.0).abs() / 10.0).max(0.0)
                * (1.0 - across / 25.0).max(0.0);
            100.0 + 0.5 * x as f32 - 0.2 * across + ridge
        });
        let guide = Field::from_fn(128, 80, e, |x, y| {
            if (8..120).contains(&x) && (y as i32 - 40).abs() <= 1 {
                1.0
            } else {
                0.0
            }
        });
        (land, guide)
    }

    #[test]
    fn a_guide_carves_a_valley_that_only_lowers_and_adds_no_hollow() {
        let (land, mask) = guided_case();
        let g = Guide {
            mask: &mask,
            depth: 20.0,
            width: 300.0,
            strength: 1.0,
        };
        let carved = guide_valley(&land, &g, ROUTING_DEFAULT_SEED);
        let at = |f: &Field, x: u32, y: u32| f.data[(y * 128 + x) as usize];
        // Never raised; cut on the guide, untouched far from it.
        assert!(carved.data.iter().zip(&land.data).all(|(c, l)| c <= l));
        assert!(at(&land, 32, 40) - at(&carved, 32, 40) > 10.0);
        assert_eq!(at(&carved, 32, 5), at(&land, 32, 5));
        // The land had no hollow and the carve adds none: water drains from every cell.
        assert_eq!(fill_sinks(&land, 0.0).data, land.data);
        let filled = fill_sinks(&carved, 0.0);
        assert!(
            filled
                .data
                .iter()
                .zip(&carved.data)
                .all(|(f, c)| f - c < 1e-3)
        );
        // Over the ridge the guide is cut down below the ridge's top.
        assert!(at(&carved, 64, 40) < at(&land, 64, 40) - 10.0);
        // Same seed, same valley; another seed moves its wander.
        assert_eq!(
            carved.data,
            guide_valley(&land, &g, ROUTING_DEFAULT_SEED).data
        );
        assert_ne!(carved.data, guide_valley(&land, &g, 9).data);
        // Strength 0 is no guide at all.
        let none = Guide { strength: 0.0, ..g };
        let flat = guide_valley(&land, &none, ROUTING_DEFAULT_SEED);
        assert_eq!(flat.data, land.data);
    }

    #[test]
    fn a_guided_river_runs_down_its_guide_and_never_climbs() {
        let (land, mask) = guided_case();
        let g = Guide {
            mask: &mask,
            depth: 20.0,
            width: 300.0,
            strength: 1.0,
        };
        let r = rivers(
            &land,
            300.0 * 300.0,
            20.0,
            3.0,
            0.3,
            0.85,
            30.0,
            0.6,
            1,
            Some(&g),
        );
        // Unguided, the water runs off the crest to either side. Guided, one river runs down
        // the crest along the guide, through the cut in the ridge, within 40 m of the line,
        // from where enough land drains into the valley (near x = 90) to the guide's low end.
        for x in (20u32..88).step_by(3) {
            let near = (36..=44).any(|y| r.course[(y * 128 + x) as usize]);
            assert!(near, "river along the guide at x = {x}");
        }
        let free = rivers(
            &land,
            300.0 * 300.0,
            20.0,
            3.0,
            0.3,
            0.85,
            30.0,
            0.6,
            1,
            None,
        );
        assert!((20..112).all(|x| !(38..=42).any(|y| free.course[y * 128 + x])));
        let inner = |i: usize| (1..127).contains(&(i % 128)) && (1..79).contains(&(i / 128));
        for i in 0..r.course.len() {
            let k = r.receiver[i] as usize;
            if r.course[i] && r.course[k] && k != i && inner(k) {
                assert!(
                    r.water.data[k] <= r.water.data[i] + 0.01,
                    "water climbs at {i}"
                );
            }
        }
        assert!(r.height.data.iter().zip(&land.data).all(|(h, l)| h <= l));
    }

    #[test]
    fn smoothing_keeps_a_plane_and_flattens_a_bump() {
        let e = Extent::square(640.0);
        let plane = Field::from_fn(64, 64, e, |x, y| 3.0 * x as f32 - y as f32);
        let s = smooth_over(&plane, 5.0);
        // Three passes reach 15 cells; beyond that from the edges a plane is kept exactly.
        for y in 16..48 {
            for x in 16..48 {
                let i = (y * 64 + x) as usize;
                assert!((s.data[i] - plane.data[i]).abs() < 1e-3);
            }
        }
        let bump = Field::from_fn(
            64,
            64,
            e,
            |x, y| if (x, y) == (32, 32) { 100.0 } else { 0.0 },
        );
        let s = smooth_over(&bump, 4.0);
        let total: f32 = s.data.iter().sum();
        assert!((total - 100.0).abs() < 0.01 && s.data[32 * 64 + 32] < 5.0);
    }

    #[test]
    fn the_default_seed_is_the_routing_and_banks_rivers_had_before_it_had_a_seed() {
        use crate::simulate::flow::DRAINAGE_SEED;
        assert_eq!(
            stream_seeds(ROUTING_DEFAULT_SEED),
            (DRAINAGE_SEED, BANK_SEED)
        );
        let (d, b) = stream_seeds(2);
        assert!(d != DRAINAGE_SEED && b != BANK_SEED);
    }

    #[test]
    fn the_seed_changes_the_course_across_a_flat_and_the_banks() {
        // The flat valley floor of the meander test: the course across it is the noise's choice.
        let (w, h) = (96u32, 64u32);
        let f = Field::from_fn(w, h, Extent::square(960.0), |x, y| {
            let dy = (y as f32 - 32.0).abs();
            100.0 + x as f32 * 0.02 + (dy - 12.0).max(0.0) * 3.0
        });
        let run = |seed| rivers(&f, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 30.0, 1.0, seed, None);
        let (a, b) = (run(1), run(2));
        assert_ne!(a.height.data, b.height.data);
        assert_eq!(b.height.data, run(2).height.data);
    }

    #[test]
    fn river_runs_down_a_tilted_valley() {
        // A V-shaped valley sloping towards x = 0: every column drains to the trough, which
        // drains out at the left edge.
        let (w, h) = (96u32, 64u32);
        let f = Field::from_fn(w, h, Extent::square(960.0), |x, y| {
            let dy = (y as f32 - 32.0).abs();
            x as f32 * 0.5 + dy * 2.0 + 100.0
        });
        let r = rivers(&f, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 30.0, 0.0, 1, None);
        let mid = |x: u32| (32 * w + x) as usize;
        // Channel carved and wet along the trough, with a water surface above the bed.
        assert!(r.height.data[mid(10)] < f.data[mid(10)]);
        assert!(r.water.data[mid(10)] > r.height.data[mid(10)]);
        assert!(r.rivers.data[mid(10)] > 0.9);
        // Water flows downhill: surface lower towards the outlet.
        assert!(r.water.data[mid(5)] <= r.water.data[mid(60)]);
        // Hillside stays dry: water level below ground away from the valley.
        let hill = (4 * w + 60) as usize;
        assert!(r.water.data[hill] < r.height.data[hill]);
    }

    #[test]
    fn banks_cut_into_a_steep_valley_side_are_laid_back_and_roughness_leaves_the_water() {
        // A river much wider than its valley floor, whose lower sides are 39° walls: the
        // channel cuts into them. The banks must rise back to the land without a cliff, and
        // Bank roughness may move the banks but never the water in the channel.
        let (w, h) = (96u32, 96u32);
        let f = Field::from_fn(w, h, Extent::square(960.0), |x, y| {
            let dy = (y as f32 - 48.0).abs();
            x as f32 * 0.5 + dy.min(6.0) * 8.0 + (dy - 6.0).max(0.0) * 2.0 + 100.0
        });
        let even = rivers(&f, 50.0 * 50.0, 120.0, 4.0, 0.3, 0.85, 30.0, 0.0, 1, None);
        let rough = rivers(&f, 50.0 * 50.0, 120.0, 4.0, 0.3, 0.85, 30.0, 1.0, 1, None);
        for r in [&even, &rough] {
            let mut steepest = 0.0f32;
            for x in 10..86u32 {
                for y in 1..h - 1 {
                    let i = (y * w + x) as usize;
                    if r.rivers.data[i] >= 1.0 {
                        continue;
                    }
                    let rise = (r.height.data[i + w as usize] - r.height.data[i - w as usize])
                        .abs()
                        / 20.0;
                    steepest = steepest.max(rise.atan().to_degrees());
                }
            }
            assert!(steepest < 30.0, "bank {steepest:.0}°");
        }
        assert!(
            even.height
                .data
                .iter()
                .zip(&rough.height.data)
                .any(|(a, b)| (a - b).abs() > 0.5),
            "roughness moves the banks"
        );
        for i in 0..(w * h) as usize {
            if even.course[i] {
                assert_eq!(even.water.data[i], rough.water.data[i], "water at {i}");
            }
        }
    }

    #[test]
    fn no_water_stands_above_lower_land_beside_the_river() {
        // A river trough at y = 20 next to a basin 40 m lower: the basin must stay dry instead
        // of carrying the river's surface across as a slab with sheer sides.
        let (w, h) = (96u32, 64u32);
        let f = Field::from_fn(w, h, Extent::square(960.0), |x, y| {
            if y < 36 {
                x as f32 * 0.5 + (y as f32 - 20.0).abs() * 2.0 + 100.0
            } else {
                x as f32 * 0.1 + 60.0
            }
        });
        let r = rivers(&f, 300.0 * 300.0, 20.0, 4.0, 0.3, 0.85, 30.0, 0.0, 1, None);
        let trough = (20 * w + 10) as usize;
        assert!(
            r.water.data[trough] > r.height.data[trough],
            "the river is wet"
        );
        for i in 0..r.water.data.len() {
            if r.rivers.data[i] < 0.99 {
                assert!(
                    r.water.data[i] < r.height.data[i],
                    "water above ground off the channel at cell {i}"
                );
            }
        }
    }

    #[test]
    fn a_river_meanders_across_a_flat_floor() {
        // The river used to cross this floor as one straight line up from the outlet.
        let f = crate::simulate::flow::tests::flat_basin();
        let r = rivers(&f, 200.0 * 200.0, 2.0, 1.0, 0.0, 0.85, 0.0, 0.0, 1, None);
        let chan: Vec<bool> = r.rivers.data.iter().map(|&v| v >= 0.99).collect();
        assert!(chan.iter().filter(|&&c| c).count() > 100, "a river forms");
        let run = crate::simulate::flow::tests::longest_grid_line(&chan, 200, 200);
        assert!(run < 30, "straight run of {run} cells across the flat");
    }

    /// The tilted valley of `river_runs_down_a_tilted_valley` with a round hollow `pit` metres
    /// deep and `radius` cells across on the trough at x = 48.
    fn valley(pit: f32, radius: f32) -> Field {
        Field::from_fn(96, 64, Extent::square(960.0), move |x, y| {
            let r = ((x as f32 - 48.0).powi(2) + (y as f32 - 32.0).powi(2)).sqrt();
            let v = x as f32 * 0.5 + (y as f32 - 32.0).abs() * 2.0 + 100.0;
            v - pit * (1.0 - r / radius).max(0.0)
        })
    }

    #[test]
    fn a_river_leaves_a_deep_basin_through_a_cut_in_its_rim() {
        // The river runs down into a 200 m hollow 600 m across and must leave it over the rim.
        // It used to run down to the floor and climb back out, the water surface climbing too.
        let f = valley(200.0, 30.0);
        let r = rivers(&f, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 30.0, 0.0, 1, None);
        let w = 96usize;
        let mut i = 32 * w + 90;
        assert!(r.course[i], "a river starts upstream");
        let mut steps = 0;
        let mut cut = 0.0f32;
        while r.receiver[i] as usize != i {
            let k = r.receiver[i] as usize;
            assert!(r.course[k]);
            assert!(
                r.water.data[k] <= r.water.data[i] + 0.01,
                "water climbs {:.2} m from {},{} to {},{}",
                r.water.data[k] - r.water.data[i],
                i % w,
                i / w,
                k % w,
                k / w
            );
            assert!(
                r.water.data[k] > r.height.data[k],
                "wet at {},{}",
                k % w,
                k / w
            );
            cut = cut.max(f.data[k] - r.height.data[k]);
            i = k;
            steps += 1;
        }
        assert!(
            i.is_multiple_of(w),
            "the river reaches the outlet at x = 0, ends at {}",
            i % w
        );
        assert!(steps > 80);
        // The rim (about 120 m) is cut down to the lake on the floor (about -45 m).
        assert!(cut > 100.0, "rim cut by {cut} m");
    }

    #[test]
    fn shallow_hollows_become_lakes_and_deep_basins_keep_a_lake_on_their_floor() {
        let centre = (32 * 96 + 48) as usize;
        let shallow = valley(15.0, 8.0);
        let r = rivers(
            &shallow,
            50.0 * 50.0,
            20.0,
            4.0,
            0.3,
            0.85,
            30.0,
            0.0,
            1,
            None,
        );
        assert!(
            r.water.data[centre] - r.height.data[centre] > 5.0,
            "hollow fills"
        );
        let deep = valley(200.0, 30.0);
        let r = rivers(&deep, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 30.0, 0.0, 1, None);
        let d = r.water.data[centre] - r.height.data[centre];
        assert!(
            d > 15.0 && d < 45.0,
            "a lake about 30 m deep on the floor, {d} m"
        );
        let r = rivers(
            &deep,
            50.0 * 50.0,
            20.0,
            4.0,
            0.3,
            0.85,
            500.0,
            0.0,
            1,
            None,
        );
        assert!(
            r.water.data[centre] - r.height.data[centre] > 100.0,
            "allowed: a deep lake"
        );
    }
}

node!(
    Sea,
    NodeSchema::new(
        "sea",
        "Sea",
        "Simulate",
        "Floods everything below a chosen level with a sea the viewport draws, and gives a shore mask for beaches."
    )
    .beginner()
    .synonyms(&["ocean", "lake", "sea level", "coast", "shore", "beach", "flood", "water"])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("water", DataKind::Height))
    .output(PinSchema::new("water", DataKind::Height))
    .output(PinSchema::new("shore", DataKind::Mask))
    .output(PinSchema::new("depth", DataKind::Mask))
    .param(ParamSchema::float(
        "level",
        "Sea level",
        "Height of the water surface.",
        Unit::Metres,
        -1000.0,
        9000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "shore",
        "Shore width",
        "How far above the water the shore mask reaches.",
        Unit::Metres,
        0.0,
        500.0,
        20.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let level = p_f32(p, "level");
        let shore = p_f32(p, "shore").max(0.01);
        let water = sea_water(src, opt_field(inputs, 1).map(|f| &**f), level);
        let shore = src.map(|h| 1.0 - smoothstep(level, level + shore, h));
        let depth = src.map(|h| ((level - h) / 100.0).clamp(0.0, 1.0));
        let _ = ctx;
        Ok(vec![height(water), mask(shore), mask(depth)])
    }
);

#[cfg(test)]
mod sea_and_wall_tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn an_inland_sea_keeps_its_level_exactly() {
        // A shallow closed bowl (rim about 13 m), flooded by a Sea at 10 m. A river runs in
        // from the edge in a channel cut to 9 m, its water at 10.5 m, and a small pool lies cut
        // off beside it. Over the river the sea could "spill" at 10.5 m, so filling every
        // flooded cell to its spill lifted the whole sea to 10.5 m. The open sea stays at
        // exactly 10 m; only river water, and the pool beside the river (`sea_holes`), stand
        // higher, the pool by no more than `SEA_DENT_M`.
        let (w, h) = (128u32, 128u32);
        let chan = |x: u32, y: u32| (62..66).contains(&x) && y < 40;
        let pool = |x: u32, y: u32| (66..69).contains(&x) && (10..13).contains(&y);
        let ground = Field::from_fn(w, h, Extent::square(1280.0), |x, y| {
            let r = ((x as f32 - 64.0).powi(2) + (y as f32 - 64.0).powi(2)).sqrt();
            if chan(x, y) {
                9.0
            } else if pool(x, y) {
                9.5
            } else {
                0.2 * r
            }
        });
        let river = Field::from_fn(w, h, Extent::square(1280.0), |x, y| {
            if chan(x, y) { 10.5 } else { -1.0e9 }
        });
        let level = 10.0;
        let sea = sea_water(&ground, Some(&river), level);
        let holes = sea_holes(&ground, &river, level);
        let (mut sea_cells, mut lifted) = (0, 0);
        for (i, &v) in sea.data.iter().enumerate() {
            if v > level && v != river.data[i] {
                assert!(holes[i], "sea above its level at cell {i}: {v}");
                assert!(v <= level + SEA_DENT_M);
                lifted += 1;
            }
            if ground.data[i] < level && river.data[i] < level && !holes[i] {
                assert_eq!(v, level, "sea not at its level at cell {i}");
                sea_cells += 1;
            }
        }
        assert!(sea_cells > 1000, "{sea_cells} sea cells");
        assert_eq!(lifted, 9, "the pool beside the river fills to it");
        assert!(sea_cells > 500, "{sea_cells} sea cells");
    }

    #[test]
    fn cut_walls_follow_the_land_and_deep_cuts_stay_steep() {
        let gentle = Field::from_fn(64, 64, Extent::square(640.0), |x, _| 0.5 * x as f32);
        let steep = Field::from_fn(64, 64, Extent::square(640.0), |x, _| 12.0 * x as f32);
        let c = 32 * 64 + 32;
        let tan = |deg: f32| deg.to_radians().tan();
        // A shallow cut through gentle land: soft, grassy walls.
        assert!(wall_slope(&gentle, c, 10.0) < tan(20.0));
        // The same cut through steep land: as steep as the land asks, up to 60°.
        assert!(wall_slope(&steep, c, 10.0) > tan(55.0));
        // A deep cut is a gorge even where the land beside its floor is gentle.
        assert!(wall_slope(&gentle, c, 500.0) > tan(55.0));
        assert!(wall_slope(&steep, c, 500.0) <= WALL_MAX.tan() + 1e-6);
    }
}
