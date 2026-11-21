//! Rivers: channels carved where enough land drains through a cell, with a water surface that
//! the viewport draws at its own height (not a flat sea plane).

use crate::geology::nearest_to;
use crate::noise::Fractal;
use crate::shapes::node;
use crate::simulate::flow::{
    ROUTING_DEFAULT_SEED, breached_surface, drainage_seed, fill_sinks, fill_sinks_to,
};
use crate::simulate::fluvial::{receivers, stack};
use crate::simulate::maps::{MapScale, data_map};
use crate::util::*;
use rayon::prelude::*;
use tir_core::hash::hash2;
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
pub(crate) fn stream_seeds(seed: u32) -> (u32, u32) {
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
/// The bank slope limit reaches at least this many valley floor widths (beyond the channel)
/// from the channel's edge, so its full strength covers the floor's edge.
const FLOOR_EDGE_REACH: f32 = 3.0;
/// Distance (m) over which "the land around" is smoothed for the bank slope limit: about the
/// width of a valley side's smallest gullies, so the limit follows the side, not its ribs.
const BANK_LAND_BLUR_M: f32 = 64.0;

/// The bed slope at which a river has the width its drainage area gives it (rise over run).
const REF_SLOPE: f32 = 0.02;
/// Width follows the slope as (slope / REF_SLOPE)^-0.2, held between these factors: narrower
/// on a steep reach, wider on a gentle one. The depth is not scaled with it: a deeper channel
/// on steep ground upset the lakes' flat surfaces, and the same depth in a narrower channel
/// already reads as a deeper cut.
const SLOPE_FACTOR_MIN: f32 = 0.6;
const SLOPE_FACTOR_MAX: f32 = 1.6;
/// Distance (m) downstream over which a river's bed slope is measured: a reach, long enough
/// that one riffle or terrace edge does not set the width; and at least
/// [`SLOPE_REACH_WIDTHS`] of the river's widths.
const SLOPE_REACH_M: f32 = 48.0;
/// A wide river's bed slope is measured over this many of its widths. Over a fixed 48 m the
/// slope under a 300 m wide river changed with every bump of the ground beneath its course,
/// and its width with it: the banks came out as a row of even scallops.
const SLOPE_REACH_WIDTHS: f32 = 4.0;
/// A channel narrower than a cell is carved in proportion to the share of the cell it covers
/// (the cell's mean depth), but as if it were at least this wide (m), so the water stays
/// continuous along a thin headwater stream.
const MIN_CARVE_WIDTH_M: f32 = 1.2;

/// How the environment scales the width at cell `i`: the bed slope over `reach` metres
/// downstream. Width goes as (slope / REF_SLOPE)^-0.2.
fn slope_factor(ground: &[f32], rcv: &[u32], i: usize, w: usize, mpp: f32, reach: f32) -> f32 {
    let mut at = i;
    let mut run = 0.0f32;
    while run < reach {
        let next = rcv[at] as usize;
        if next == at {
            break;
        }
        let dx = (at % w).abs_diff(next % w) as f32;
        let dy = (at / w).abs_diff(next / w) as f32;
        run += dx.hypot(dy) * mpp;
        at = next;
    }
    let slope = if run > 0.0 {
        ((ground[i] - ground[at]) / run).max(0.0)
    } else {
        0.0
    };
    (slope.max(1e-4) / REF_SLOPE)
        .powf(-0.2)
        .clamp(SLOPE_FACTOR_MIN, SLOPE_FACTOR_MAX)
}

/// Walls of a cut through a rim rise this much steeper than the land around it, and at least
/// as steep as reaching the cut's depth within `WALL_DEEP_M` (a deep cut is a gorge whatever
/// the land beside its floor), between `WALL_MIN` and `WALL_MAX` (radians).
const WALL_OVER_LAND: f32 = 1.5;
const WALL_DEEP_M: f32 = 150.0;
const WALL_MIN: f32 = 0.24; // 14°
const WALL_MAX: f32 = 1.05; // 60°
/// A river's bank steeper than this is a cliff the carving left, and is cut back to it
/// (radians); see `taper_carving`.
const BANK_CLIFF: f32 = 1.31; // 75°
/// Distance (m) either side over which the land's slope is measured for a cut's walls.
const WALL_REACH_M: f32 = 32.0;
const WALL_REACH_CUTS: f32 = 4.0;

/// Rise over run of the walls of a cut `deep` metres below the ground at cell `s` (see
/// `WALL_OVER_LAND`).
fn wall_slope(src: &Field, s: usize, deep: f32) -> f32 {
    let (w, hh) = (src.w as usize, src.h as usize);
    let mpp = src.cell_m();
    let reach = ((WALL_REACH_M / mpp).round() as usize).max(1);
    let (x, y) = (s % w, s / w);
    let at = |x: usize, y: usize| src.data[y.min(hh - 1) * w + x.min(w - 1)];
    let (x0, x1) = (x.saturating_sub(reach), (x + reach).min(w - 1));
    let (y0, y1) = (y.saturating_sub(reach), (y + reach).min(hh - 1));
    let gx = (at(x1, y) - at(x0, y)) / ((x1 - x0).max(1) as f32 * mpp);
    let gy = (at(x, y1) - at(x, y0)) / ((y1 - y0).max(1) as f32 * mpp);
    ((gx * gx + gy * gy).sqrt() * WALL_OVER_LAND)
        .max(deep / WALL_DEEP_M)
        .clamp(WALL_MIN.tan(), WALL_MAX.tan())
}

/// Lower each bank cell so the ground rises to it no steeper than `limit[c]` (rise over run)
/// from the lower ground around it, by the [`Front`] (fast marching, along the true direction
/// of the rise). Ground that already rises more gently is left alone, so nothing is dug out of
/// gentle land, and nothing is ever raised.
fn limit_bank_slope(mut h: Field, limit: &[f32]) -> Field {
    let (w, hh) = (h.w as usize, h.h as usize);
    let mpp = h.cell_m();
    // The bank cells and the cells beside them, where fronts can start.
    let mut seed = vec![false; w * hh];
    for c in (0..w * hh).filter(|&c| limit[c].is_finite()) {
        seed[c] = true;
        for j in grid_near(c, w, hh).into_iter().flatten() {
            seed[j] = true;
        }
    }
    // Any neighbour holds a bank cell down, also one farther from the river: where the banks
    // of two rivers meet, each laid back from its own river only, they met in a cliff along
    // the line halfway between the rivers.
    let front = Front {
        w,
        hh,
        mpp,
        limit: &|j| limit[j],
        floor: &|_| f32::NEG_INFINITY,
        from: &|_, _| true,
        accept: &|_, _| true,
    };
    // The fronts carry the height they start from out along the slope unchanged, so any
    // unevenness where they start (the channel's edge falling on whole cells, small bumps of the
    // ground) ran out across the bank in straight lines square to the river. They run over the
    // ground smoothed over a few metres instead. Where they lay the bank back the bank takes
    // their height; elsewhere the ground keeps its own, eased between over the first metre the
    // fronts lower.
    let smooth = gaussian_blur(&h, BANK_FRONT_SMOOTH_M / mpp).data;
    let mut laid = smooth.clone();
    front.lower(&mut laid, (0..w * hh).filter(|&c| seed[c]));
    for ((v, s), l) in h.data.iter_mut().zip(smooth).zip(laid) {
        let k = smoothstep(0.0, 1.0, s - l);
        *v += (v.min(l) - *v) * k;
    }
    h
}

/// Distance (m) over which the ground the bank slope limit's fronts run over is smoothed.
const BANK_FRONT_SMOOTH_M: f32 = 12.0;

/// The four neighbours of cell `c` on a `w`×`hh` grid (none beyond the edge).
fn grid_near(c: usize, w: usize, hh: usize) -> [Option<usize>; 4] {
    let (x, y) = (c % w, c / w);
    [
        (x > 0).then(|| c - 1),
        (x + 1 < w).then(|| c + 1),
        (y > 0).then(|| c - w),
        (y + 1 < hh).then(|| c + w),
    ]
}

/// A slope limit laid over ground by fast marching (Sethian, "A fast marching level set method
/// for monotonically advancing fronts", PNAS 93, 1996): every cell `j` is lowered until the
/// ground rises to it from the lower ground around it no steeper than `limit(j)` (rise over
/// run, infinite: `j` is left as it is), in the true direction of the rise, not along the
/// grid. Each cell's own height is where a front starts, so ground that already rises more
/// gently is left alone, and nothing is ever raised.
///
/// A chamfer sweep (each cell no higher than one of its eight neighbours plus the limit over
/// the step) does the same along the grid's eight directions only: what it laid back came out
/// as flat facets with straight edges at 0°, 45° and 90°, streaked along rows and columns, and
/// the finer the grid the sharper the lines.
struct Front<'a> {
    w: usize,
    hh: usize,
    mpp: f32,
    limit: &'a (dyn Fn(usize) -> f32 + Sync),
    /// No cell is lowered below this.
    floor: &'a (dyn Fn(usize) -> f32 + Sync),
    /// Whether ground at `k` may hold down its neighbour `j`.
    from: &'a (dyn Fn(usize, usize) -> bool + Sync),
    /// Whether `j` takes the height `v` the front brings.
    accept: &'a (dyn Fn(usize, f32) -> bool + Sync),
}

impl Front<'_> {
    /// Lower `h` from fronts starting at the `seeds`; returns the cells the floor held up.
    fn lower(&self, h: &mut [f32], seeds: impl Iterator<Item = usize>) -> Vec<bool> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        let (w, hh) = (self.w, self.hh);
        let n = w * hh;
        // Lowest first: the height's bits made to order as the floats do, then the cell.
        let key = |v: f32, c: usize| {
            let b = v.to_bits();
            let ordered = if b & 0x8000_0000 != 0 {
                !b
            } else {
                b | 0x8000_0000
            };
            Reverse(((ordered as u64) << 32) | c as u64)
        };
        let mut heap: BinaryHeap<_> = seeds.map(|c| key(h[c], c)).collect();
        let mut done = vec![false; n];
        let mut held = vec![false; n];
        while let Some(Reverse(k)) = heap.pop() {
            let c = (k & 0xffff_ffff) as usize;
            if done[c] {
                continue;
            }
            done[c] = true;
            for j in grid_near(c, w, hh).into_iter().flatten() {
                if done[j] || !(self.from)(c, j) {
                    continue;
                }
                let limit = (self.limit)(j);
                if !limit.is_finite() {
                    continue;
                }
                // The lowest settled neighbour that may hold `j` down, across and along the grid.
                let (x, y) = (j % w, j / w);
                let lowest = |a: Option<usize>, b: Option<usize>| {
                    [a, b]
                        .into_iter()
                        .flatten()
                        .filter(|&k| done[k] && (self.from)(k, j))
                        .map(|k| h[k])
                        .fold(f32::INFINITY, f32::min)
                };
                let ux = lowest((x > 0).then(|| j - 1), (x + 1 < w).then(|| j + 1));
                let uy = lowest((y > 0).then(|| j - w), (y + 1 < hh).then(|| j + w));
                let f = limit * self.mpp;
                let (lo, hi) = (ux.min(uy), ux.max(uy));
                // The plane through both neighbours rising at the limit, or along one of them.
                let v = if hi - lo < f {
                    0.5 * (lo + hi + (2.0 * f * f - (hi - lo) * (hi - lo)).sqrt())
                } else {
                    lo + f
                };
                if v < h[j] {
                    let floor = (self.floor)(j);
                    let v = if v < floor {
                        held[j] = true;
                        floor
                    } else {
                        v
                    };
                    if v < h[j] && (self.accept)(j, v) {
                        h[j] = v;
                        heap.push(key(v, j));
                    }
                }
            }
        }
        held
    }
}

/// Distance (m) over which the settings a cell's carving takes from the river are smoothed
/// (see [`ProfileSettings`]).
const PROFILE_SMOOTH_M: f32 = 12.0;

/// What shapes the carving at each cell: the water level, half width, depth, the ground and
/// how far the level was lowered at the river, and the slope of a cut's walls.
///
/// Each is the value at the cell's nearest course cell, smoothed over [`PROFILE_SMOOTH_M`].
/// Taken plainly from the nearest course cell, they change in a step wherever another course
/// cell becomes the nearest: straight lines out from the river across its floor and up its
/// banks and walls, and a straight seam where two reaches of a bend are equally near. A
/// step of a metre is a soft edge on cells of seven metres but a cliff on cells of under
/// two, so the carving grew sharper lines as the resolution rose. Smoothed over a fixed
/// distance, every setting changes gradually across those lines and the carved shape is the
/// same at any resolution.
struct ProfileSettings {
    level: Vec<f32>,
    half: Vec<f32>,
    depth: Vec<f32>,
    ground: Vec<f32>,
    lowered: Vec<f32>,
    wall: Vec<f32>,
    /// Bend asymmetry ([`bends`] on flat floors, times the width variation).
    bend: Vec<f32>,
}

impl ProfileSettings {
    #[allow(clippy::too_many_arguments)]
    fn new(
        src: &Field,
        idx: &[u32],
        cross: &[f32],
        half: &[f32],
        dep: &[f32],
        level: &[f32],
        wall: &[f32],
        fill: f32,
        bend: &[f32],
    ) -> ProfileSettings {
        let sigma = PROFILE_SMOOTH_M / src.cell_m();
        let smooth = |at: &(dyn Fn(usize) -> f32 + Sync)| -> Vec<f32> {
            let f = Field {
                w: src.w,
                h: src.h,
                extent: src.extent,
                data: (0..idx.len()).into_par_iter().map(at).collect(),
            };
            gaussian_blur(&f, sigma).data
        };
        let s = |c: usize| idx[c] as usize;
        ProfileSettings {
            level: smooth(&|c| cross[c]),
            half: smooth(&|c| half[s(c)]),
            depth: smooth(&|c| dep[s(c)]),
            ground: smooth(&|c| src.data[s(c)]),
            lowered: smooth(&|c| src.data[s(c)] - dep[s(c)] * (1.0 - fill) - level[s(c)]),
            wall: smooth(&|c| wall[s(c)]),
            bend: smooth(&|c| bend[s(c)]),
        }
    }
}

/// Make the carving end in walls no steeper than a cut's (`WALL_MAX`) instead of in a cliff.
///
/// Each cell is carved for its nearest course cell only, and how far the carving reaches is
/// judged on the ground at that course cell, not at the cell. Where the land beside a river
/// stands far higher than the ground at the river (the side of a deep hollow the river crosses
/// on its floor, land nearer another course, the rim of a cut) the carving stopped at an edge
/// and left a cliff as high as the land above it: hundreds of metres, one cell wide, in eroded
/// mountains. Here a cell may rise above a neighbour by at most the rise the land had between
/// them plus a `WALL_MAX` wall (a chamfer sweep), so the carving never adds more than a 60°
/// rise to the slope the land already had: the cut fades out over a wall instead of ending at
/// an edge. Land that was not carved beside it, or that already stood lower, is left alone,
/// and channels (`rmask` 1) keep their beds. A river's banks (`rmask` between 0 and 1) keep
/// the shape the river gave them unless they stand as a cliff steeper than `BANK_CLIFF`: their
/// heights decide whether a river sits above the land beside it (perched), so a steep bank is
/// left as it is and only a sheer one is cut back, to `BANK_CLIFF`.
///
/// No cell is lowered below the water level of its own nearest river (`level`, plus the
/// 0.3 m the banks start above it): where a side stream runs on the land above a deep cut, the
/// cut's walls stop at its banks, so the stream is never left standing above a lower floor
/// beside it (perched) and its water never stands above its banks. There the carving on the
/// cut's side is filled back instead (never above the land it was carved from), so the wall
/// still climbs to the stream's banks at no more than `WALL_MAX`: the cut is a little narrower
/// below the stream rather than ending in a cliff under it.
fn taper_carving(
    height: &mut [f32],
    src: &[f32],
    rmask: &[f32],
    level: &[f32],
    w: usize,
    hh: usize,
    mpp: f32,
) {
    let n = w * hh;
    let wall = WALL_MAX.tan();
    if height.iter().zip(src).all(|(&h, &s)| h >= s - wall * mpp) {
        return;
    }
    let land = land_slope(src, w, hh, mpp);
    let cliff = BANK_CLIFF.tan();
    // Lower the land above the carving; the front starts from every carved cell. Cells a
    // river's level kept up are `held`.
    let lower = Front {
        w,
        hh,
        mpp,
        limit: &|j| {
            if rmask[j] >= 1.0 {
                f32::INFINITY
            } else if rmask[j] > 0.0 {
                cliff + land[j]
            } else {
                wall + land[j]
            }
        },
        floor: &|j| level[j] + 0.3,
        from: &|_, _| true,
        accept: &|_, _| true,
    };
    let carved: Vec<usize> = (0..n).filter(|&c| height[c] < src[c]).collect();
    let held = lower.lower(height, carved.into_iter());
    if !held.iter().any(|&b| b) {
        return;
    }
    // Below a cell kept up by its river the cut's wall cannot rise to it, so the land on the
    // cut's side is raised back (never above the land it was carved from) until it climbs to
    // that cell at no more than the same wall: the same front over the ground turned upside
    // down, starting at the held cells.
    let mut lift: Vec<f32> = (0..n)
        .map(|c| if held[c] { -height[c] } else { f32::INFINITY })
        .collect();
    let raise = Front {
        w,
        hh,
        mpp,
        limit: &|j| {
            if rmask[j] >= 1.0 {
                f32::INFINITY
            } else {
                wall + land[j]
            }
        },
        floor: &|j| -src[j],
        from: &|_, _| true,
        accept: &|j, v| -v > height[j],
    };
    raise.lower(&mut lift, (0..n).filter(|&c| held[c]));
    for (h, l) in height.iter_mut().zip(lift) {
        *h = h.max(-l);
    }
}

/// How steeply the land `src` rises at each cell (rise over run, its steepest way): the
/// steeper step to a neighbour along x and along y, combined.
fn land_slope(src: &[f32], w: usize, hh: usize, mpp: f32) -> Vec<f32> {
    (0..w * hh)
        .into_par_iter()
        .map(|c| {
            let [l, r, u, d] = grid_near(c, w, hh).map(|k| src[k.unwrap_or(c)]);
            let gx = (src[c] - l).abs().max((r - src[c]).abs());
            let gy = (src[c] - u).abs().max((d - src[c]).abs());
            gx.hypot(gy) / mpp
        })
        .collect()
}

/// A Guide mask for Rivers: water near it is steered along it wherever that is still downhill.
/// It changes only which way water goes; the river carves its own channel as any river does.
pub struct Guide<'a> {
    /// 0..1; the guide itself is where it is at least [`GUIDE_ON`].
    pub mask: &'a Field,
    /// How far either side of the guide water is drawn onto it, from one side to the other
    /// (metres).
    pub width: f32,
    /// 0..1: 0 is no guide at all.
    pub strength: f32,
}

/// Mixed into the drainage seed for the per-cell draw of [`wandering_receivers`].
const WANDER_SALT: u32 = 0x7761_6e64;

/// Downstream neighbours that follow the true way down at any angle instead of ruling straight
/// lines.
///
/// Steepest descent to one of eight neighbours (`rcv`) sends every cell of a smooth slope the
/// same way, so a course across it is a dead straight line along a grid axis or diagonal that
/// turns only by 45°. Breached routing breaks that up with its low relief only on ground flatter
/// than about 2°; on the smooth steeper ground of eroded and glaciated land (aprons, trough
/// floors, broad valley sides) the courses were ruled lines, and the carved channel shows them.
/// Here the true direction of steepest descent on `route` (D-infinity, Tarboton, "A new method
/// for the determination of flow directions and upslope areas in grid digital elevation models",
/// Water Resources Research 33(2), 1997) picks the two neighbours either side of it, and one is
/// drawn in proportion to how close it lies (a hash of the cell's world position and `seed`, the
/// node's drainage seed; Erosion's own facet draw, `fluvial::steepest_facet`), so a
/// course runs at the true angle and bends with the ground. Only a neighbour strictly lower on
/// `route` is taken (then the other one, then `rcv`): water never climbs the routing surface and
/// the courses can never loop. Only the rivers (drainage area at least `a0` by `rcv`) and the
/// cells on their way down do this; the hillsides keep `rcv`, so their water does not gather
/// into new streams the draw would make on a smooth slope.
#[allow(clippy::too_many_arguments)]
fn wandering_receivers(
    route: &[f32],
    rcv: &[u32],
    hollow: &[bool],
    extent: tir_core::Extent,
    w: usize,
    h: usize,
    a0: f32,
    seed: u32,
) -> Vec<u32> {
    use crate::simulate::fluvial::{NB, steepest_facet};
    let mpp = extent.cell_m(w as u32);
    let seed = seed ^ WANDER_SALT;
    // World position of cell (0, 0) in cells, so the draw does not depend on the tile.
    let origin = [
        (extent.origin_m[0] / mpp).round() as i32,
        (extent.origin_m[1] / mpp).round() as i32,
    ];
    let step = |i: usize| -> u32 {
        if rcv[i] as usize == i || hollow[i] {
            return rcv[i];
        }
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        let at = |k: usize| {
            let (nx, ny) = (x + NB[k].0, y + NB[k].1);
            (nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64)
                .then(|| ny as usize * w + nx as usize)
        };
        let hc = route[i];
        let u = hash2(x as i32 + origin[0], y as i32 + origin[1], seed);
        // The neighbour drawn from the steepest facet, then the facet's other one, then `rcv`.
        let Some((first, second)) = steepest_facet(hc, |k| at(k).map(|j| route[j]), u) else {
            return rcv[i];
        };
        [first, second]
            .into_iter()
            .filter_map(at)
            .find(|&j| route[j] < hc && !hollow[j])
            .map_or(rcv[i], |j| j as u32)
    };
    // The river cells by steepest descent, and every cell on the way down from them.
    let (_, _, river) = drain(rcv, mpp, a0);
    let mut out = rcv.to_vec();
    let starts: Vec<usize> = (0..w * h).filter(|&i| river[i]).collect();
    let first: Vec<u32> = starts.par_iter().map(|&i| step(i)).collect();
    let mut on = river;
    for (&i, &r) in starts.iter().zip(&first) {
        out[i] = r;
    }
    for &i in &starts {
        let mut j = out[i] as usize;
        while !on[j] {
            on[j] = true;
            out[j] = step(j);
            j = out[j] as usize;
        }
    }
    out
}

/// The mask counts as the guide itself where it is at least this.
const GUIDE_ON: f32 = 0.5;
/// At full strength a step may fall this share of the steepest way down and still be taken to
/// stay on the guide; at strength 0 only the steepest is taken. (A step 45° off the fall line
/// of a plane falls 0.71 of the steepest; one along a contour, nothing.)
const GUIDE_FOLLOW: f32 = 0.5;
/// Water is steered along the guide only onto ground at most `GUIDE_LOW_M` above the lowest
/// ground within `GUIDE_LOW_REACH_M`: a river does not run along a bench or a valley side
/// above a lower floor beside it.
const GUIDE_LOW_M: f32 = 12.0;
const GUIDE_LOW_REACH_M: f32 = 150.0;
/// Nor, tilt or no tilt, so that it stands more than this above the lowest ground within
/// `GUIDE_LOW_REACH_M` across the way it runs on: a river that high above the land beside it
/// runs along a valley side or a terrace's tread, not a floor. The water check's limit; it is
/// judged on the land Rivers is given, which the river's own channel only lowers.
const GUIDE_PERCHED_M: f32 = 20.0;

/// How hard the guide pulls water at each cell: on the guide 1 plus how far inside it the cell
/// lies (so the middle line pulls hardest), falling from 1 to 0 over `reach` metres outside
/// it, and 0 beyond.
fn guide_pull(mask: &Field, reach: f32) -> Vec<f32> {
    let (w, h) = (mask.w as usize, mask.h as usize);
    let mpp = mask.cell_m();
    let on: Vec<bool> = mask.data.iter().map(|&m| m >= GUIDE_ON).collect();
    if !on.iter().any(|&b| b) {
        return vec![0.0; w * h];
    }
    let off: Vec<bool> = on.iter().map(|&b| !b).collect();
    let (outside, _) = nearest_to(&on, w, h);
    let (inside, _) = nearest_to(&off, w, h);
    let reach = reach.max(mpp);
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            if on[i] {
                1.0 + inside[i] * mpp / reach
            } else {
                (1.0 - outside[i] * mpp / reach).max(0.0)
            }
        })
        .collect()
}

/// Whether a step onto cell `j` in direction (`dx`, `dy`) stays on low ground: the ground
/// across the step, within `GUIDE_LOW_REACH_M` either side, is nowhere more than `GUIDE_LOW_M`
/// below where the land's general slope there would put it. A step along a bench or a valley
/// side above a lower floor beside it is not; a step across a plain tilted however steeply,
/// where the ground across the step falls only with the tilt, is.
///
/// The general slope is the secant across the reach in x and in y, so a step in the land
/// beside the cell (a bench's edge) still shows as lower ground than the slope would put there.
fn low_across(ground: &Field, j: usize, dx: i64, dy: i64, mpp: f32) -> bool {
    let (w, h) = (ground.w as i64, ground.h as i64);
    let (xi, yi) = (j as i64 % w, j as i64 / w);
    let (x, y) = (xi as f32, yi as f32);
    let len = ((dx * dx + dy * dy) as f32).sqrt();
    let (px, py) = (-dy as f32 / len, dx as f32 / len);
    let steps = (GUIDE_LOW_REACH_M / mpp).ceil().max(1.0) as i32;
    let at = |x: i64, y: i64| ground.get(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32);
    let secant = |lo: i64, hi: i64, f: &dyn Fn(i64) -> f32| {
        if hi > lo {
            (f(hi) - f(lo)) / ((hi - lo) as f32 * mpp)
        } else {
            0.0
        }
    };
    let r = steps as i64;
    let (x0, x1) = ((xi - r).max(0), (xi + r).min(w - 1));
    let (y0, y1) = ((yi - r).max(0), (yi + r).min(h - 1));
    let gx = secant(x0, x1, &|x| at(x, yi));
    let gy = secant(y0, y1, &|y| at(xi, y));
    // How the general slope changes the ground per cell across the step.
    let tilt = (gx * px + gy * py) * mpp;
    let here = ground.data[j];
    (1..=steps).all(|t| {
        [-1.0f32, 1.0].iter().all(|side| {
            let s = t as f32 * side;
            let sx = (x + px * s).round().clamp(0.0, (w - 1) as f32) as u32;
            let sy = (y + py * s).round().clamp(0.0, (h - 1) as f32) as u32;
            ground.get(sx, sy) >= here + tilt * s - GUIDE_LOW_M
        })
    })
}

/// [`low_across`] the step (`dx`, `dy`) and the two steps 45° either side of it: the way a
/// river runs a few cells on can turn by a step from the one it takes.
fn low_around(ground: &Field, j: usize, dx: i64, dy: i64, mpp: f32) -> bool {
    // The eight steps in turn: rotating (dx, dy) by 45° one way and the other.
    let turn = |dx: i64, dy: i64| ((dx - dy).signum(), (dx + dy).signum());
    let back = |dx: i64, dy: i64| ((dx + dy).signum(), (dy - dx).signum());
    let (ax, ay) = turn(dx, dy);
    let (bx, by) = back(dx, dy);
    low_across(ground, j, dx, dy, mpp)
        && low_across(ground, j, ax, ay, mpp)
        && low_across(ground, j, bx, by, mpp)
}

/// Downstream neighbours with the guide. Every step still goes downhill on the routing surface
/// `route`, so water never climbs. Where the guide pulls on a cell or a neighbour, among the
/// neighbours that fall at least `follow` of the steepest way down and stay on low ground
/// ([`low_across`] on `ground`), the one the guide pulls hardest is taken (ties to the
/// steeper). Elsewhere, and where no neighbour qualifies, `rcv` (steepest
/// descent) stands.
fn guided_receivers(
    route: &[f32],
    rcv: &[u32],
    pull: &[f32],
    ground: &Field,
    follow: f32,
    w: usize,
    h: usize,
) -> Vec<u32> {
    let mpp = ground.cell_m();
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let near = |f: &dyn Fn(usize) -> bool| {
                (-1..=1i64).any(|dy| {
                    (-1..=1i64).any(|dx| {
                        let (nx, ny) = (x + dx, y + dy);
                        nx >= 0
                            && ny >= 0
                            && nx < w as i64
                            && ny < h as i64
                            && f(ny as usize * w + nx as usize)
                    })
                })
            };
            let steep = rcv[i] as usize;
            if steep == i || !near(&|j| pull[j] > 0.0) {
                return rcv[i];
            }
            let fall = |j: usize| {
                let d = if (j % w) as i64 != x && (j / w) as i64 != y {
                    std::f32::consts::SQRT_2
                } else {
                    1.0
                };
                (route[i] - route[j]) / d
            };
            let need = follow * fall(steep);
            let mut best = (steep, pull[steep], fall(steep));
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    let (nx, ny) = (x + dx, y + dy);
                    if (dx == 0 && dy == 0) || nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64
                    {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    let f = fall(j);
                    // On level ground (a terrace's tread, a filled flat) the routing surface
                    // falls only by its tie-break, and a step along the level is not downhill:
                    // the ground itself must fall too.
                    if f > 0.0
                        && f >= need
                        && ground.data[j] < ground.data[i]
                        && (pull[j], f) > (best.1, best.2)
                        && low_around(ground, j, dx, dy, mpp)
                    {
                        best = (j, pull[j], f);
                    }
                }
            }
            best.0 as u32
        })
        .collect()
}

/// Steering never sets a river high on a hillside or a bench. Where a river cell (drainage
/// area at least `a0`) on the way down from a steered cell stands perched ([`perched_on`]),
/// and the land unguided has no perched river there, every steered cell above it goes the
/// steepest way down instead (`steepest`). Undoing steering moves water, so until none is
/// left. The unguided river counts as perched there only by the water check's measure
/// ([`perched_course`]): by the steering's stricter one, an unguided stream that drops off a
/// terrace tread soon counted as perched, and a guided river kept along the tread was let be.
/// And a river perched by that measure only because of steering further down (on Terraced
/// Hills, a steered cell below kept a river on the tread) has the steered cells below it
/// undone too.
fn keep_off_benches(
    ground: &Field,
    steepest: &[u32],
    mut rcv: Vec<u32>,
    mpp: f32,
    a0: f32,
) -> Vec<u32> {
    let n = rcv.len();
    let (_, _, free) = drain(steepest, mpp, a0);
    let free_high: Vec<bool> = (0..n)
        .into_par_iter()
        .map(|c| {
            free[c]
                && perched_course(ground, steepest, c, GUIDE_PERCHED_M, GUIDE_LOW_REACH_M)
                    == Some(true)
        })
        .collect();
    loop {
        let (order, _, inside) = drain(&rcv, mpp, a0);
        // Downstream of a steered cell: donors come before their receivers in reverse order.
        let mut guided = vec![false; n];
        for &i in order.iter().rev() {
            let i = i as usize;
            guided[i] |= rcv[i] != steepest[i];
            let r = rcv[i] as usize;
            if guided[i] && r != i {
                guided[r] = true;
            }
        }
        let high: Vec<bool> = (0..n)
            .into_par_iter()
            .map(|c| guided[c] && inside[c] && !free_high[c] && perched_on(ground, &rcv, c))
            .collect();
        // Whether the way down from a cell reaches one: receivers come first in order.
        let mut reaches = vec![false; n];
        for &i in &order {
            let i = i as usize;
            let r = rcv[i] as usize;
            reaches[i] = high[i] || (r != i && reaches[r]);
        }
        let mut undo: Vec<usize> = (0..n)
            .filter(|&i| reaches[i] && rcv[i] != steepest[i])
            .collect();
        // Steering below a river can perch it too: a steered cell downstream keeps it running
        // along a terrace tread it would have dropped off. Where a river is perched by the
        // water check's measure and was not unguided, the steered cells on its way down within
        // that measure's reach (twice `GUIDE_LOW_REACH_M`) go the steepest way instead.
        let ahead = (4.0 * GUIDE_LOW_REACH_M / mpp).ceil() as usize;
        let perched_below: Vec<usize> = (0..n)
            .into_par_iter()
            .filter(|&c| {
                inside[c]
                    && !high[c]
                    && !free_high[c]
                    && perched_course(ground, &rcv, c, GUIDE_PERCHED_M, GUIDE_LOW_REACH_M)
                        == Some(true)
            })
            .collect();
        for c in perched_below {
            let mut j = c;
            for _ in 0..ahead {
                if rcv[j] != steepest[j] {
                    undo.push(j);
                }
                let r = rcv[j] as usize;
                if r == j {
                    break;
                }
                j = r;
            }
        }
        undo.sort_unstable();
        undo.dedup();
        if undo.is_empty() {
            return rcv;
        }
        for i in undo {
            rcv[i] = steepest[i];
        }
    }
}

/// Whether cell `i` stands more than `GUIDE_PERCHED_M` above the lowest ground within
/// `GUIDE_LOW_REACH_M` across the way water runs from it, three steps on along `rcv`: the
/// steering's own test, stricter than the water check's ([`perched_course`]), which also
/// lets a stream dropping down to that ground soon pass.
fn perched_on(ground: &Field, rcv: &[u32], i: usize) -> bool {
    let w = ground.w as usize;
    let mut d = i;
    for _ in 0..3 {
        d = rcv[d] as usize;
    }
    let (dx, dy) = (
        (d % w) as f32 - (i % w) as f32,
        (d / w) as f32 - (i / w) as f32,
    );
    let len = (dx * dx + dy * dy).sqrt();
    if len == 0.0 {
        return false;
    }
    let (px, py) = (-dy / len, dx / len);
    let (x, y) = ((i % w) as f32, (i / w) as f32);
    let floor = ground.data[i] - GUIDE_PERCHED_M;
    let steps = (GUIDE_LOW_REACH_M / ground.cell_m()).ceil().max(1.0) as i32;
    (1..=steps).any(|t| {
        [-1.0f32, 1.0].iter().any(|side| {
            let s = t as f32 * side;
            let sx = (x + px * s).round().clamp(0.0, ground.w as f32 - 1.0) as u32;
            let sy = (y + py * s).round().clamp(0.0, ground.h as f32 - 1.0) as u32;
            ground.get(sx, sy) < floor
        })
    })
}

/// Whether the river at cell `i`, running on along `rcv`, is perched: more than `limit_m`
/// above the lowest ground within `reach_m` across its way (perpendicular to the direction
/// three steps on), where that ground also lies below the lowest bed the river itself reaches
/// within twice `reach_m` downstream. The river's own course further down, and the cells
/// beside it, are left out: a bend that turns back within reach lies lower by its own fall (a
/// cell above a hairpin read 30 m perched over its own course 11 steps on). A stream crossing
/// a steep slope obliquely, or dropping down a valley side to the floor, reaches that level
/// soon and is not held up on the side (on a 60 % slope a river 17° off the fall line saw the
/// ground 150 m across fall 27 m; a side stream 25 m over the main river was at its level
/// within 250 m); one running along a valley side or a terrace's tread at a gentle grade stays
/// above it. `None` where the water goes nowhere three steps on.
///
/// The water check (`tir_cli::water`) counts perched rivers by it, and the Rivers node lets a
/// guided river stand high only where the unguided one is perched by it ([`keep_off_benches`]).
pub fn perched_course(
    ground: &Field,
    rcv: &[u32],
    i: usize,
    limit_m: f32,
    reach_m: f32,
) -> Option<bool> {
    let w = ground.w as usize;
    let reach = (reach_m / ground.cell_m()).ceil().max(1.0) as i32;
    let mut d = i;
    for _ in 0..3 {
        d = rcv[d] as usize;
    }
    let (dx, dy) = (
        (d % w) as f32 - (i % w) as f32,
        (d / w) as f32 - (i / w) as f32,
    );
    let len = (dx * dx + dy * dy).sqrt();
    if len == 0.0 {
        return None;
    }
    let (px, py) = (-dy / len, dx / len);
    let (x, y) = ((i % w) as f32, (i / w) as f32);
    // The river's own way down, and the lowest bed on it within twice the reach.
    let mut own = std::collections::HashSet::new();
    let (mut c, mut along, mut bed_ahead) = (i, 0.0f32, ground.data[i]);
    for _ in 0..4 * reach {
        own.insert(c);
        if along <= 2.0 * reach as f32 {
            bed_ahead = bed_ahead.min(ground.data[c]);
        }
        let next = rcv[c] as usize;
        if next == c {
            break;
        }
        let (sx, sy) = (
            (next % w) as f32 - (c % w) as f32,
            (next / w) as f32 - (c / w) as f32,
        );
        along += sx.hypot(sy);
        c = next;
    }
    let beside_own = |sx: u32, sy: u32| {
        (-1i64..=1).any(|oy| {
            (-1i64..=1).any(|ox| {
                let (nx, ny) = (sx as i64 + ox, sy as i64 + oy);
                nx >= 0
                    && ny >= 0
                    && (nx as u32) < ground.w
                    && (ny as u32) < ground.h
                    && own.contains(&(ny as usize * w + nx as usize))
            })
        })
    };
    let mut floor = ground.data[i];
    for t in 1..=reach {
        for side in [-1.0f32, 1.0] {
            let s = t as f32 * side;
            let sx = (x + px * s).round().clamp(0.0, ground.w as f32 - 1.0) as u32;
            let sy = (y + py * s).round().clamp(0.0, ground.h as f32 - 1.0) as u32;
            if !beside_own(sx, sy) {
                floor = floor.min(ground.get(sx, sy));
            }
        }
    }
    Some(ground.data[i] - floor > limit_m && floor < bed_ahead)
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
    across(src, rcv, i, reach, mpp).map_or(f32::INFINITY, |(lo, _)| lo)
}

/// Lowest and highest ground across the channel at river cell `i`, out to `reach` metres
/// either side, as [`bank_floor`] samples it; `None` on a steep reach.
fn across(src: &Field, rcv: &[u32], i: usize, reach: f32, mpp: f32) -> Option<(f32, f32)> {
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
        return None;
    }
    let (px, py) = (-dy / len, dx / len);
    let (x, y) = ((i % w) as f32, (i / w) as f32);
    let steps = (reach / mpp).ceil().max(1.0) as i32;
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for t in 1..=steps {
        for side in [-1.0f32, 1.0] {
            let d = t as f32 * side;
            let sx = (x + px * d).round().clamp(0.0, src.w as f32 - 1.0) as u32;
            let sy = (y + py * d).round().clamp(0.0, src.h as f32 - 1.0) as u32;
            let g = src.get(sx, sy);
            lo = lo.min(g);
            hi = hi.max(g);
        }
    }
    Some((lo, hi))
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

/// Distance (m) downstream over which a course's water level is averaged (see
/// [`ease_steps_downstream`]).
const LEVEL_EASE_M: f32 = 3.0 * PROFILE_SMOOTH_M;

/// The water level at each course cell outside a lake, averaged over the course's next
/// [`LEVEL_EASE_M`] downstream (by distance along it). The settled level runs in flats and
/// steps (a riffle, a terrace edge, where the ground under the course dips); the average turns
/// each step into a ramp of a fixed length. Only water downstream is averaged, which never
/// stands higher, so no level rises and none climbs downstream. A lake keeps its flat level.
fn ease_steps_downstream(
    level: &[f32],
    inside: &[bool],
    lake: &[u32],
    rcv: &[u32],
    w: usize,
    mpp: f32,
) -> Vec<f32> {
    (0..level.len())
        .into_par_iter()
        .map(|i| {
            if !inside[i] || lake[i] != NO_LAKE {
                return level[i];
            }
            let (mut at, mut run, mut sum) = (i, 0.0f32, 0.0f32);
            while run < LEVEL_EASE_M {
                let next = rcv[at] as usize;
                if next == at || !inside[next] {
                    break;
                }
                let dx = (at % w).abs_diff(next % w) as f32;
                let dy = (at / w).abs_diff(next / w) as f32;
                let step = (dx.hypot(dy) * mpp).min(LEVEL_EASE_M - run);
                // The level over the step, taken as a straight run between its ends.
                sum += step * 0.5 * (level[at] + level[next]);
                run += step;
                at = next;
            }
            if run > 0.0 { sum / run } else { level[i] }
        })
        .collect()
}

/// Deepest dent in a river's water that [`settle_dents`] fills (metres).
const DENT_M: f32 = 1.0;

/// Least water (m) over the bed of a course cell outside the lakes.
const COURSE_FILM_M: f32 = 0.1;
/// Deepest hole beside a river that the sea may leave below the river's water (metres).
const SEA_DENT_M: f32 = 8.0;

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

/// What a dry cell of a water surface holds (as the Rivers node writes it).
pub(crate) const NO_WATER: f32 = -1.0e9;

/// Cells the open sea reaches: ground below `level` joined to the map's border through other
/// ground below `level` (side neighbours; a river cut below the level counts). Flooded from
/// the border in a fixed order, so the answer never depends on threads. A hollow below the
/// level that no such path reaches is enclosed: the sea does not fill it.
pub fn open_sea(ground: &Field, level: f32) -> Vec<bool> {
    let (w, h) = (ground.w as usize, ground.h as usize);
    let low = |i: usize| ground.data[i] < level;
    let mut open = vec![false; w * h];
    let mut todo = std::collections::VecDeque::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if (x == 0 || y == 0 || x + 1 == w || y + 1 == h) && low(i) {
                open[i] = true;
                todo.push_back(i);
            }
        }
    }
    while let Some(i) = todo.pop_front() {
        let (x, y) = (i % w, i / w);
        let mut visit = |j: usize| {
            if !open[j] && low(j) {
                open[j] = true;
                todo.push_back(j);
            }
        };
        if x > 0 {
            visit(i - 1);
        }
        if x + 1 < w {
            visit(i + 1);
        }
        if y > 0 {
            visit(i - w);
        }
        if y + 1 < h {
            visit(i + w);
        }
    }
    open
}

/// Cells the Sea floods: the open sea ([`open_sea`]), or with `hollows` every cell below
/// `level`.
pub fn sea_reach(ground: &Field, level: f32, hollows: bool) -> Vec<bool> {
    if hollows {
        ground.data.iter().map(|&g| g < level).collect()
    } else {
        open_sea(ground, level)
    }
}

/// The Sea's water surface: `level` over the open sea and the land, merged with the river
/// water where that stands higher. Hollows below the level cut off from the border stay dry
/// (lakes come from the Rivers node) unless `hollows` fills them too. Where a river cut below
/// sea level runs into the sea above it, a hole in its banks would hold the sea below the river
/// beside it: such a hole fills to the river. The sea itself never rises above its level.
pub fn sea_water(ground: &Field, river: Option<&Field>, level: f32, hollows: bool) -> Field {
    let open = sea_reach(ground, level, hollows);
    let enclosed = |i: usize| ground.data[i] < level && !open[i];
    let Some(river) = river else {
        let mut out = ground.map(|_| level);
        for (i, v) in out.data.iter_mut().enumerate() {
            if enclosed(i) {
                *v = NO_WATER;
            }
        }
        return out;
    };
    let mut merged = river.map(|v| v.max(level));
    for (i, v) in merged.data.iter_mut().enumerate() {
        if enclosed(i) {
            *v = river.data[i];
        }
    }
    let holes = sea_holes(ground, river, level);
    let sea: Vec<bool> = (0..holes.len())
        .map(|i| open[i] && river.data[i] < level && !holes[i])
        .collect();
    // River water in an enclosed hollow below the level no longer ends in the sea there: a
    // dent it leaves fills to its spill height, as beside a river cut below sea level.
    let settle: Vec<bool> = (0..holes.len()).map(|i| holes[i] || enclosed(i)).collect();
    settle_dents(merged, ground, &sea, Some(&settle), SEA_DENT_M)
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
    /// Water depth as a data map, 1 at [`DEPTH_FULL_M`].
    pub depth: Field,
    /// River cells: enough land drains through them.
    pub course: Vec<bool>,
    /// Cells inside the carved channel, whatever its width (the `rivers` mask is fractional
    /// where a channel is narrower than a pixel).
    pub channel: Vec<bool>,
    /// Each cell's downstream neighbour along the courses (its own index at the border).
    pub receiver: Vec<u32>,
    /// Cells inside a lake.
    pub lake: Vec<bool>,
}

/// `min_area_m2`: drainage area at which a stream counts as a river. The channel is
/// `start_width` wide at that area and grows with the square root of the drainage area (hydraulic
/// geometry), reaching `mouth_width` at the largest drainage area on the map; a steep reach is
/// narrower, a gentle one wider ([`slope_factor`]). A channel narrower
/// than a pixel is carved and masked in proportion to the pixel it covers. `depth` applies at
/// the start and grows with the drainage area to the 0.2 power, up to four times. `valley`
/// widens a gentle valley floor.
/// `seed` picks the routing across flats and the bank roughness ([`stream_seeds`]). A `guide`
/// steers the courses near it along it where that is still downhill ([`guided_receivers`]).
/// The width is the one its flow gives it, with no variation along the course
/// ([`rivers_varied`] with `width_variation` 0).
#[allow(clippy::too_many_arguments)]
pub fn rivers(
    src: &Field,
    min_area_m2: f32,
    start_width: f32,
    mouth_width: f32,
    depth: f32,
    valley: f32,
    fill: f32,
    lake_depth: f32,
    bank_noise: f32,
    seed: u32,
    guide: Option<&Guide>,
) -> RiverResult {
    rivers_varied(
        src,
        min_area_m2,
        start_width,
        mouth_width,
        depth,
        valley,
        fill,
        lake_depth,
        bank_noise,
        0.0,
        seed,
        guide,
    )
}

/// [`rivers`] with `width_variation` (0 to 1): how much the width wanders along a course
/// (pools and narrows), widens round bends, and on flat floors how much steeper the bank
/// outside a bend stands than the bar inside it.
#[allow(clippy::too_many_arguments)]
pub fn rivers_varied(
    src: &Field,
    min_area_m2: f32,
    start_width: f32,
    mouth_width: f32,
    depth: f32,
    valley: f32,
    fill: f32,
    lake_depth: f32,
    bank_noise: f32,
    width_variation: f32,
    seed: u32,
    guide: Option<&Guide>,
) -> RiverResult {
    let (drainage, bank_seed) = stream_seeds(seed);
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.cell_m();
    let a0 = min_area_m2.max(mpp * mpp);
    let Courses {
        filled,
        rcv,
        order,
        area,
        inside,
    } = route_courses(src, a0, drainage, guide);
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
            channel: vec![false; n],
            course: inside,
            receiver: rcv,
            lake: vec![false; n],
        };
    }
    rivers_on_courses(
        src,
        RiverCourses {
            filled,
            rcv,
            order,
            area,
            inside,
            a0,
        },
        start_width,
        mouth_width,
        depth,
        valley,
        fill,
        lake_depth,
        bank_noise,
        width_variation,
        bank_seed,
    )
}

/// The river courses Rivers routes on `src`: each cell's downstream neighbour, the topological
/// order (receivers first), drainage areas and the river cells (area at least `a0`), and the
/// plainly filled surface hollows are measured on. `drainage` is the routing seed
/// ([`stream_seeds`]). Meanders, Delta and the other channel nodes find the same rivers the
/// Rivers node after them will draw.
pub(crate) struct Courses {
    pub filled: Field,
    pub rcv: Vec<u32>,
    pub order: Vec<u32>,
    pub area: Vec<f32>,
    pub inside: Vec<bool>,
}

/// See [`Courses`].
pub(crate) fn route_courses(src: &Field, a0: f32, drainage: u32, guide: Option<&Guide>) -> Courses {
    let guide = guide.filter(|g| g.strength > 0.0);
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.cell_m();
    // Hollows are measured on the plainly filled surface. Courses follow the real ground
    // downhill and leave every hollow through a cut in its rim; across flats they meander
    // instead of ruling grid lines.
    let filled = fill_sinks(src, 0.0);
    let route = breached_surface(src, drainage);
    let (steepest, _) = receivers(&route.data, w, hh, mpp);
    // Courses run down smooth ground at its true angle instead of ruling grid lines; where that
    // would leave a river standing high on a hillside, the steepest way down stands.
    // Into, across and out of hollows (where lakes lie) the courses stay as the breached routing
    // leads them, a few cells clear of the hollow too, so lakes keep the inflows and outlet
    // they are shaped around.
    let in_hollow: Vec<bool> = (0..n).map(|i| filled.data[i] > src.data[i]).collect();
    let hollow: Vec<bool> = nearest_to(&in_hollow, w, hh)
        .0
        .iter()
        .map(|&d| d <= 3.0)
        .collect();
    let wandered = wandering_receivers(
        &route.data,
        &steepest,
        &hollow,
        src.extent,
        w,
        hh,
        a0,
        drainage,
    );
    let mut rcv = keep_off_benches(src, &steepest, wandered, mpp, a0);
    if let Some(g) = guide {
        let pull = guide_pull(g.mask, 0.5 * g.width);
        let follow = 1.0 - (1.0 - GUIDE_FOLLOW) * g.strength.min(1.0);
        let steered = guided_receivers(&route.data, &rcv, &pull, src, follow, w, hh);
        rcv = keep_off_benches(src, &rcv, steered, mpp, a0);
    }
    let (order, area, inside) = drain(&rcv, mpp, a0);
    debug_assert_eq!(inside.len(), n);
    Courses {
        filled,
        rcv,
        order,
        area,
        inside,
    }
}

/// [`Courses`] with the catchment that starts a river.
struct RiverCourses {
    filled: Field,
    rcv: Vec<u32>,
    order: Vec<u32>,
    area: Vec<f32>,
    inside: Vec<bool>,
    a0: f32,
}

/// The width's wander along a course: noise at this many channel widths' wavelength (held
/// between the two lengths, m), scaled as exp(amp * variation * noise).
const WIDTH_NOISE_SALT: u32 = 0x7769_6474;
const WIDTH_NOISE_WIDTHS: f32 = 14.0;
const WIDTH_NOISE_MIN_M: f32 = 80.0;
const WIDTH_NOISE_MAX_M: f32 = 2500.0;
const WIDTH_NOISE_AMP: f32 = 1.6;
/// A bend is measured over this many channel widths up- and downstream (held between the two
/// counts of cells) and is full at a turn of `BEND_FULL_DEG`.
const BEND_REACH_WIDTHS: f32 = 2.0;
const BEND_REACH_MIN: f32 = 4.0;
const BEND_REACH_MAX: f32 = 40.0;
const BEND_FULL_DEG: f32 = 50.0;
/// The width spreads (by its wander or round a bend) fully on land gentler than this (degrees,
/// smoothed over `BANK_LAND_BLUR_M`) and not at all on land steeper than `CONFINED_DEG`.
const OPEN_FLOOR_DEG: f32 = 5.0;
const CONFINED_DEG: f32 = 15.0;
/// Round a full bend the water is this much wider, at width variation 1.
const BEND_WIDEN: f32 = 0.8;
/// Outside a full bend at width variation 1 the cross-section's exponent is exp(this) times
/// two (deep to the bank) and inside exp(-this) times two (a bar); banks steeper or gentler by
/// `BEND_BANK` per unit.
const BEND_PROFILE: f32 = 0.9;
const BEND_BANK: f32 = 1.5;
/// A floor flatter than this (degrees, the land smoothed over `BANK_LAND_BLUR_M`) shows the
/// bank and bar of a bend fully; steeper than `STEEP_FLOOR_DEG`, not at all.
const FLAT_FLOOR_DEG: f32 = 2.0;
const STEEP_FLOOR_DEG: f32 = 8.0;

/// Off the channel the water surface stays at least this far under the ground (m), and a
/// further half metre per metre out.
const SHORE_MARGIN_M: f32 = 0.25;

/// Rounds of smoothing along a course for its centre line: enough to take out the 45° steps
/// (a wiggle two or three cells long), not the wandering of a course across a flat.
const LINE_ROUNDS: usize = 4;
/// How far (cells) the centre line may leave its course cells at most; [`centre_lines`] keeps
/// it inside the channel, and narrower for a narrow one.
const LINE_REACH_MAX: f32 = 2.5;
/// Cells searched round the nearest course cell for the nearest piece of centre line.
const LINE_WINDOW: i64 = 4;
/// Beyond this distance (cells) from a course the distance eases from the line's to the
/// course cells' (they differ by at most [`LINE_REACH_MAX`]), so far-off banks cost nothing.
const LINE_NEAR: f32 = 24.0;
const LINE_FAR: f32 = 48.0;
/// A channel's half width is drawn at least this many cells, however narrow the river: a line
/// passes within 0.71 cells of some cell centre everywhere, so a stream narrower than a cell
/// has no gaps between cells. Its depth is still scaled to its width.
const CHANNEL_MIN_HALF: f32 = 0.71;

/// Per course cell, the biggest course flowing into it (`u32::MAX` at a course's head).
fn main_donor(inside: &[bool], rcv: &[u32], area: &[f32]) -> Vec<u32> {
    let mut up = vec![u32::MAX; inside.len()];
    for i in 0..inside.len() {
        let r = rcv[i] as usize;
        if !inside[i] || r == i || !inside[r] {
            continue;
        }
        let u = up[r];
        if u == u32::MAX || area[i] > area[u as usize] {
            up[r] = i as u32;
        }
    }
    up
}

/// How sharply each course cell's course turns (signed: positive turning right, seen from
/// above with north up, so the outside of the bend is on the left), from the course a few
/// channel widths up- and downstream: 1 at [`BEND_FULL_DEG`] or more. `width` is a channel
/// width (m) per course cell.
fn bends(inside: &[bool], rcv: &[u32], up: &[u32], width: &[f32], w: usize, mpp: f32) -> Vec<f32> {
    (0..inside.len())
        .into_par_iter()
        .map(|i| {
            if !inside[i] {
                return 0.0;
            }
            let k =
                (BEND_REACH_WIDTHS * width[i] / mpp).clamp(BEND_REACH_MIN, BEND_REACH_MAX) as usize;
            let (mut a, mut b) = (i, i);
            for _ in 0..k {
                match up[a] {
                    u32::MAX => break,
                    u => a = u as usize,
                }
            }
            for _ in 0..k {
                let r = rcv[b] as usize;
                if r == b || !inside[r] {
                    break;
                }
                b = r;
            }
            if a == i || b == i {
                return 0.0;
            }
            let at = |j: usize| [(j % w) as f32, (j / w) as f32];
            let (pa, pi, pb) = (at(a), at(i), at(b));
            let (ux, uy) = (pi[0] - pa[0], pi[1] - pa[1]);
            let (dx, dy) = (pb[0] - pi[0], pb[1] - pi[1]);
            let turn = (ux * dy - uy * dx).atan2(ux * dx + uy * dy);
            (turn / BEND_FULL_DEG.to_radians()).clamp(-1.0, 1.0)
        })
        .collect()
}

/// Smoothed centre lines of the courses: per course cell a position (in cells, x right, y down)
/// near its centre. Each round moves a cell towards the mean of its downstream neighbour and
/// the biggest course flowing into it, so the 45° steps of the routing even out; a cell never
/// strays further from its centre than half a cell on a narrow stream, nor so far on a wide
/// one that it leaves the channel. Mouths (and the map border) stay put.
fn centre_lines(
    inside: &[bool],
    rcv: &[u32],
    up: &[u32],
    half: &[f32],
    w: usize,
    hh: usize,
    mpp: f32,
) -> Vec<[f32; 2]> {
    let n = w * hh;
    let home = |i: usize| [(i % w) as f32, (i / w) as f32];
    let reach: Vec<f32> = (0..n)
        .map(|i| {
            if inside[i] {
                (half[i].max(CHANNEL_MIN_HALF * mpp) / mpp - 0.75).clamp(0.5, LINE_REACH_MAX)
            } else {
                0.0
            }
        })
        .collect();
    let mut p: Vec<[f32; 2]> = (0..n).map(home).collect();
    let mut next = p.clone();
    for _ in 0..LINE_ROUNDS {
        next.par_iter_mut().enumerate().for_each(|(i, q)| {
            if !inside[i] {
                return;
            }
            let r = rcv[i] as usize;
            if r == i || !inside[r] {
                return;
            }
            let dn = p[r];
            let un = if up[i] != u32::MAX {
                p[up[i] as usize]
            } else {
                p[i]
            };
            let h = home(i);
            let mut dx = 0.25 * (un[0] + 2.0 * p[i][0] + dn[0]) - h[0];
            let mut dy = 0.25 * (un[1] + 2.0 * p[i][1] + dn[1]) - h[1];
            let l = (dx * dx + dy * dy).sqrt();
            if l > reach[i] {
                dx *= reach[i] / l;
                dy *= reach[i] / l;
            }
            *q = [h[0] + dx, h[1] + dy];
        });
        std::mem::swap(&mut p, &mut next);
    }
    p
}

/// Distance (cells) from each cell's centre to the nearest centre line ([`centre_lines`]: the
/// pieces from each course cell to its downstream neighbour), and the course cell at the nearer
/// end of that piece. Far from any course it eases into the plain distance to the course cells.
fn distance_to_lines(
    inside: &[bool],
    rcv: &[u32],
    line: &[[f32; 2]],
    w: usize,
    hh: usize,
) -> (Vec<f32>, Vec<u32>) {
    let (d0, near) = nearest_to(inside, w, hh);
    (0..w * hh)
        .into_par_iter()
        .map(|c| {
            if d0[c] >= LINE_FAR {
                return (d0[c], near[c]);
            }
            let (cx, cy) = ((c % w) as f32, (c / w) as f32);
            let s = near[c] as usize;
            let (sx, sy) = ((s % w) as i64, (s / w) as i64);
            let (mut best, mut at) = (f32::INFINITY, near[c]);
            for y in (sy - LINE_WINDOW).max(0)..=(sy + LINE_WINDOW).min(hh as i64 - 1) {
                for x in (sx - LINE_WINDOW).max(0)..=(sx + LINE_WINDOW).min(w as i64 - 1) {
                    let j = y as usize * w + x as usize;
                    if !inside[j] {
                        continue;
                    }
                    let r = rcv[j] as usize;
                    let a = line[j];
                    let b = if r != j && inside[r] { line[r] } else { a };
                    let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
                    let len2 = ex * ex + ey * ey;
                    let t = if len2 > 1e-12 {
                        (((cx - a[0]) * ex + (cy - a[1]) * ey) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let (px, py) = (a[0] + t * ex - cx, a[1] + t * ey - cy);
                    let d = (px * px + py * py).sqrt();
                    if d < best {
                        best = d;
                        at = if t > 0.5 { r as u32 } else { j as u32 };
                    }
                }
            }
            if !best.is_finite() {
                return (d0[c], near[c]);
            }
            let k = smoothstep(LINE_NEAR, LINE_FAR, d0[c]);
            (best + (d0[c] - best) * k, at)
        })
        .unzip()
}

/// The channels, banks and water of [`rivers`] on courses already routed (at least one river
/// cell).
#[allow(clippy::too_many_arguments)]
fn rivers_on_courses(
    src: &Field,
    courses: RiverCourses,
    start_width: f32,
    mouth_width: f32,
    depth: f32,
    valley: f32,
    fill: f32,
    lake_depth: f32,
    bank_noise: f32,
    vary: f32,
    bank_seed: u32,
) -> RiverResult {
    let RiverCourses {
        filled,
        rcv,
        order,
        area,
        inside,
        a0,
    } = courses;
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.cell_m();
    let (lake, surface) = lakes(&filled.data, &src.data, &inside, lake_depth, w, hh);
    // Per river cell: half width, channel depth and water level. The level sits below the
    // ground at the cell and below the lowest bank across the channel, so the banks hold the
    // water; downstream it never rises, so where a course climbs out of a hollow over its rim
    // the channel is cut down through the rim instead of the water running uphill.
    let mut half = vec![0.0f32; n];
    let mut dep = vec![0.0f32; n];
    let mut cover = vec![0.0f32; n];
    let mut level = vec![0.0f32; n];
    let a_max = (0..n)
        .filter(|&i| inside[i])
        .map(|i| area[i])
        .fold(a0, f32::max);
    // Width goes with the square root of the drainage area, interpolated so the start is
    // `start_width` and the largest river on the map ends at `mouth_width`.
    let grow_max = (a_max / a0).sqrt() - 1.0;
    let mouth_width = mouth_width.max(start_width);
    let by_area: Vec<f32> = (0..n)
        .map(|i| {
            if !inside[i] {
                return 0.0;
            }
            let grow = if grow_max > 1e-6 {
                (((area[i] / a0).sqrt() - 1.0) / grow_max).clamp(0.0, 1.0)
            } else {
                0.0
            };
            start_width + (mouth_width - start_width) * grow
        })
        .collect();
    let up = main_donor(&inside, &rcv, &area);
    let turn = bends(&inside, &rcv, &up, &by_area, w, mpp);
    let land = gaussian_blur(src, BANK_LAND_BLUR_M / mpp);
    // Width wanders along a course with noise in world coordinates, at a wavelength of some
    // channel widths, so pools and narrows come and go along the river.
    let width_noise = Fractal {
        octaves: 2,
        lacunarity: 2.0,
        gain: 0.5,
        seed: bank_seed.wrapping_add(WIDTH_NOISE_SALT),
    };
    // Per course cell, how far the bank outside a bend stands steeper than the bar inside:
    // the bend's sharpness, on flat floors only (a river in a valley winds round its spurs).
    let mut bend_floor = vec![0.0f32; n];
    for i in 0..n {
        if inside[i] {
            let ratio = area[i] / a0;
            let by_area = by_area[i];
            let reach = SLOPE_REACH_M.max(SLOPE_REACH_WIDTHS * by_area);
            let sf = slope_factor(&src.data, &rcv, i, w, mpp, reach);
            let [wx, wy] = src
                .extent
                .world_at((i % w) as u32, (i / w) as u32, src.w, src.h);
            let wave = (WIDTH_NOISE_WIDTHS * by_area).clamp(WIDTH_NOISE_MIN_M, WIDTH_NOISE_MAX_M);
            let wander = (WIDTH_NOISE_AMP * vary * width_noise.fbm(wx / wave, wy / wave)).exp();
            let (x, y) = ((i % w) as u32, (i / w) as u32);
            let slope = land.slope_deg(x, y);
            let flat = 1.0 - smoothstep(FLAT_FLOOR_DEG, STEEP_FLOOR_DEG, slope);
            // A meander on a flat floor widens round its bends; a river in a valley winds round
            // its spurs at its own width (widened there, its banks reached out under a side
            // stream and left it standing above the land they had lowered).
            let bend = 1.0 + BEND_WIDEN * vary * turn[i].abs() * flat;
            // A river between steep sides (a gorge, a cut through a rim) narrows but does not
            // spread: widened there, it undercut the land beside it and left side streams
            // standing high above its floor.
            let open = 1.0 - smoothstep(OPEN_FLOOR_DEG, CONFINED_DEG, slope);
            let spread = wander * bend;
            // It spreads across its floor only: where the ground across the wider channel
            // rises more than a channel's depth, the wider channel would cut into the valley's
            // sides (and leave a side stream on a terrace above standing over a lowered floor).
            // A reach too steep to measure across has no floor to spread over.
            let spread = if spread > 1.0 {
                let reach = 0.5 * by_area * sf * spread + mpp;
                let floor = across(src, &rcv, i, reach, mpp).map_or(0.0, |(_, hi)| {
                    1.0 - smoothstep(0.5 * depth, depth, hi - src.data[i])
                });
                1.0 + (spread - 1.0) * open * floor
            } else {
                spread
            };
            let wid = by_area * sf * spread;
            bend_floor[i] = turn[i] * flat * vary;
            half[i] = 0.5 * wid;
            // A channel narrower than a pixel counts in the mask in proportion to its width.
            cover[i] = (wid / mpp).min(1.0);
            // It also carves in proportion, but by the width the drainage area gives, not the
            // slope-scaled one: that only ever grows downstream, so the bed never steps up
            // where the slope factor jumps (at the edge of a terrace) and water stays continuous.
            let carve = (by_area.max(MIN_CARVE_WIDTH_M) / mpp).min(1.0);
            dep[i] = (depth * ratio.powf(0.2)).min(depth * 4.0) * carve;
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
    let level = ease_steps_downstream(&level, &inside, &lake, &rcv, w, mpp);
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
    // The channel is drawn round a smoothed centre line through the courses, not round the
    // course cells: steepest-descent routing turns in 45° steps, and distance to the cells
    // drew those steps as a staircase along narrow streams and a serrated edge along wide ones.
    // Distance is to the line, to a fraction of a cell; a cell's parameters come from the
    // course cell at the nearer end of the nearest piece of line.
    let line = centre_lines(&inside, &rcv, &up, &half, w, hh, mpp);
    let (dist, idx) = distance_to_lines(&inside, &rcv, &line, w, hh);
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
    let wall_s: Vec<f32> = (0..n)
        .into_par_iter()
        .map(|s| {
            if inside[s] {
                wall_slope(src, s, src.data[s] - cross[s])
            } else {
                0.0
            }
        })
        .collect();
    let mut profile = ProfileSettings::new(
        src,
        &idx,
        &cross,
        &half,
        &dep,
        &level,
        &wall_s,
        fill,
        &bend_floor,
    );
    // Smoothing can lift a course's water a little where a steep reach meets a gentle one, and
    // pull it down above a small lake with a steep outlet: a lake keeps its own level, no course
    // above a lake stands below that lake, and no course's water climbs downstream.
    let mut lake_below = vec![f32::NEG_INFINITY; n];
    for &i in &order {
        let (i, r) = (i as usize, rcv[i as usize] as usize);
        if !inside[i] {
            continue;
        }
        if lake[i] != NO_LAKE {
            profile.level[i] = level[i];
            lake_below[i] = level[i];
        } else if r != i {
            lake_below[i] = lake_below[r];
            profile.level[i] = profile.level[i].max(lake_below[i]);
        }
    }
    settle_downstream(&mut profile.level, &inside, &rcv, &order);
    let mut height = src.data.clone();
    let mut water = vec![0.0f32; n];
    let mut outside = vec![0.0f32; n];
    let mut drop = vec![0.0f32; n];
    let mut gorge = vec![0.0f32; n];
    let mut rmask = vec![0.0f32; n];
    // Per cell, the steepest a bank may rise towards it (rise over run; infinite away from
    // the banks).
    let mut bank_limit = vec![f32::INFINITY; n];
    for c in 0..n {
        let d = dist[c] * mpp;
        let hw = profile.half[c].max(CHANNEL_MIN_HALF * mpp);
        let lv = profile.level[c];
        let dp = profile.depth[c];
        let bed = lv - dp * fill;
        // Outside a bend (positive) the channel stays deep up to a steep bank; inside it, the
        // bed rises early into a low bar under a gentle bank.
        let outer = {
            let s = idx[c] as usize;
            let a = match up[s] {
                u32::MAX => line[s],
                u => line[u as usize],
            };
            let r = rcv[s] as usize;
            let b = if r != s && inside[r] {
                line[r]
            } else {
                line[s]
            };
            let (ox, oy) = ((c % w) as f32 - line[s][0], (c / w) as f32 - line[s][1]);
            let side = (b[0] - a[0]) * oy - (b[1] - a[1]) * ox;
            if side == 0.0 {
                0.0
            } else {
                -side.signum() * profile.bend[c]
            }
        };
        if d <= hw {
            let t = d / hw;
            height[c] = height[c].min(bed + dp * t.powf(2.0 * (BEND_PROFILE * outer).exp()));
            rmask[c] = 1.0;
            // A channel cut through a rim is part of the cut. Left out, the cut's mask dipped
            // where it was blurred (below) at the channel's edge, and the cells there kept part
            // of the uncut ground: teeth standing proud along both banks.
            if profile.lowered[c] > 0.25 && profile.ground[c] > lv + 0.3 {
                gorge[c] = 1.0;
            }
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
            let bank = bank * (1.0 + 0.6 * r1).max(0.4) * (1.0 + BEND_BANK * outer).clamp(0.4, 2.5);
            // Only where the level was lowered below the cell's own (out of a hollow, over a
            // rim) is the channel a cut through the ground; a channel as deep as its Depth asks
            // keeps its own banks. In a cut the banks are no steeper than its walls. The cut
            // fades in over half a metre of lowering, so its walls do not start at an edge.
            let lowered = smoothstep(0.25, 0.75, profile.lowered[c]);
            let wall = profile.wall[c];
            let bank = bank + (bank.min(wall) - bank) * lowered;
            let top = lv + 0.3 + (vw - hw) * bank;
            let cut = lowered * (profile.ground[c] - top);
            if d < vw {
                height[c] = height[c].min(lv + 0.3 + (d - hw) * bank);
            } else if cut > 0.0 && d < vw + WALL_REACH_CUTS * cut / wall {
                height[c] = height[c].min(top + (d - vw) * wall);
            }
            rmask[c] = (1.0 - (d - hw) / hw.max(1.0)).clamp(0.0, 1.0);
            // A cut through a rim keeps its whole cross-section: banks and walls up to the
            // ground, not just the channel.
            if cut > 0.0 && d < vw + WALL_REACH_CUTS * cut / wall {
                gorge[c] = 1.0;
            }
            // Where the channel is cut into a valley side, its bank would stand as a cliff at
            // one distance from the water along the whole river; the bank slope limit (after
            // this loop) lays it back. The angle wanders with the bank roughness.
            // How far back the bank is laid wanders too, so its top edge is no line either.
            // It also reaches well past the valley floor's edge: there a valley side standing
            // over the floor was left as a one-cell step along the river, a dark scratch.
            let reach = (BANK_SLOPE_REACH * hw * (1.0 + 1.2 * r0).clamp(0.3, 2.0))
                .max(FLOOR_EDGE_REACH * (vw - hw));
            let out = (d - hw) / reach.max(mpp);
            if out < 1.0 {
                let (x, y) = ((c % w) as u32, (c / w) as u32);
                let around = land.slope_deg(x, y).to_radians().tan();
                let angle =
                    BANK_SLOPE_MIN + (BANK_SLOPE_MAX - BANK_SLOPE_MIN) * (0.5 + r2).clamp(0.0, 1.0);
                let t = angle.to_radians().tan().max(around * 1.1);
                // Over the outer half the limit eases off, and it has no bound at the reach's
                // end: with a finite limit there, ground laid back inside the reach stood below
                // the land just beyond it as a cliff along the reach's edge.
                let ease = ((out - 0.5) / 0.5).max(0.0);
                bank_limit[c] = t * (1.0 + 30.0 * ease * ease / (1.0 - ease).max(1e-3));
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
    // The mask handed on is fractional where a channel is narrower than a pixel; the carving
    // below still uses the full-strength mask.
    let channel: Vec<bool> = rmask.iter().map(|&v| v >= 1.0).collect();
    // A stream narrower than a cell is carved [`CHANNEL_MIN_HALF`] cells either side of its
    // line, but masked as what it covers: its width's share of a cell, spread over the cells
    // within one cell of the line (summed across the stream, its width in cells), so the mask
    // does not widen a thin stream into a band.
    let shown: Vec<f32> = (0..n)
        .map(|c| {
            let cv = cover[idx[c] as usize];
            let wide = rmask[c] * cv;
            let thin = cv * (1.0 - dist[c]).max(0.0);
            thin + (wide - thin) * smoothstep(0.35, CHANNEL_MIN_HALF, profile.half[c] / mpp)
        })
        .collect();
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
    let height = limit_bank_slope(height, &bank_limit);
    // Under the water the blur must not lift the bed: in a narrow cut through steep ground it
    // would dam the channel. The bed there is hidden, so its staircase does not show.
    let mut height = zip3(
        &height,
        &raw,
        &rmask,
        |h, r, m| if m >= 1.0 { h.min(r) } else { h },
    );
    taper_carving(
        &mut height.data,
        &src.data,
        &rmask.data,
        &profile.level,
        w,
        hh,
        mpp,
    );
    // The blur and the bank limit can pull a course cell beside a terrace riser or a deep
    // neighbour below the cell downstream of it: the bed would step up along the river. The bed
    // of a river never rises downstream (water leaving a lake over its sill is left alone), so
    // each cell is cut down to the lowest bed upstream of it.
    for &i in order.iter().rev() {
        let (i, r) = (i as usize, rcv[i as usize] as usize);
        if r != i && inside[i] && inside[r] && lake[i] == NO_LAKE && lake[r] == NO_LAKE {
            height.data[r] = height.data[r].min(height.data[i]);
        }
    }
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
                // A lake is flat, also where its nearest river cell is the one flowing in
                // above it: the inflow meets the lake at the lake's level.
                if pool[c] != NO_LAKE {
                    return lake_level[pool[c] as usize].max(hmin - 50.0);
                }
                let h = height.data[c];
                // Nor does the rest of its hollow fall below it where a channel was cut through
                // the shore: the nearest river there may be the outlet, already lower.
                if lake[c] != NO_LAKE
                    && (h >= lake_level[lake[c] as usize] || v < lake_level[lake[c] as usize])
                {
                    return lake_level[lake[c] as usize];
                }
                // The margin starts small at the channel's edge: the view finds the shore where
                // the level meets the ground between cells, and a surface dropped two metres in
                // the first cell off the channel pinned the shore to the wet cells' centres, a
                // zigzag along every bank. Beside a bank that rises above the water the drop
                // (above) keeps it under the ground anyway.
                let out = outside[c];
                if out > 0.0 {
                    v.min(h - SHORE_MARGIN_M - out * 0.5).max(hmin - 50.0)
                } else {
                    v
                }
            })
            .collect(),
        ..water
    };
    // Every cell of a course outside the lakes holds at least a film of water. Where a
    // headwater a small part of a cell wide zig-zags across a valley's axis, the smoothed level
    // can sit a few centimetres under the bed of one cell, a dry gap in the stream. The bed
    // never rises downstream, so the film never makes water climb. Nor does the blur above leave
    // a course standing below the lake it flows into.
    let mut water = water;
    for c in 0..n {
        if inside[c] && lake[c] == NO_LAKE && pool[c] == NO_LAKE {
            water.data[c] = water.data[c]
                .max(height.data[c] + COURSE_FILM_M)
                .max(lake_below[c]);
        }
    }
    let in_pool: Vec<bool> = pool.iter().map(|&p| p != NO_LAKE).collect();
    let water = settle_dents(water, &height, &in_pool, None, DENT_M);
    let depth = zip(&water, &height, |w, h| (w - h).max(0.0));
    RiverResult {
        height,
        water,
        rivers: mk(shown),
        depth: data_map(
            src.w,
            src.h,
            src.extent,
            &depth.data,
            MapScale::Linear { full: DEPTH_FULL_M },
        ),
        channel,
        course: inside,
        receiver: rcv,
        lake: lake.iter().map(|&l| l != NO_LAKE).collect(),
    }
}

/// Depth map: 1 at this much water (m), a deep river or a lake.
pub const DEPTH_FULL_M: f32 = 20.0;

/// Rivers' water with the water of a channel node before it (Meanders' oxbow lakes, Braided
/// River's side channels) laid in: `extra` counts where it stood above the ground Rivers was
/// `given` and above Rivers' own water, off Rivers' own channel (where the river's water
/// stands). Rivers only lowers the ground, so such water still lies on it; the channel nodes
/// make it flat (a lake) or falling downstream (a channel), so it never runs uphill. Returns the
/// water and its depth map.
pub fn merge_water(r: &RiverResult, given: &Field, extra: &Field) -> (Field, Field) {
    let mut water = r.water.clone();
    for (c, v) in water.data.iter_mut().enumerate() {
        let e = extra.data[c];
        if !r.channel[c] && e > given.data[c] + 0.05 && e > *v {
            *v = e;
        }
    }
    let depth = zip(&water, &r.height, |w, h| (w - h).max(0.0));
    let depth = data_map(
        given.w,
        given.h,
        given.extent,
        &depth.data,
        MapScale::Linear { full: DEPTH_FULL_M },
    );
    (water, depth)
}

/// [`rivers`] with a Rivers node's parameters (filled in to their defaults) and the mask wired
/// into its Guide, if any.
pub fn rivers_with(src: &Field, guide: Option<&Field>, p: &Params) -> RiverResult {
    let guide = guide.map(|mask| Guide {
        mask,
        width: p_f32(p, "guide_width"),
        strength: p_f32(p, "guide_strength"),
    });
    rivers_varied(
        src,
        p_f32(p, "min_area") * 1.0e6,
        p_f32(p, "start_width"),
        p_f32(p, "mouth_width"),
        p_f32(p, "depth"),
        p_f32(p, "valley"),
        p_f32(p, "fill"),
        p_f32(p, "lake_depth"),
        p_f32(p, "bank_noise"),
        p_f32(p, "width_variation"),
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
        "Carves river channels where enough land drains through, and gives them a water surface the viewport can draw. A Guide mask leads them along a line you drew, where the land lets water flow along it. Wire the Water of a Meanders or Braided River node before it into Water to keep their oxbow lakes and side channels. The Depth map is in fixed units: 1 at 20 m of water."
    )
    .beginner()
    .migrate(tir_core::migrate::rivers_width)
    .migrate_slider(tir_core::migrate::rivers_width_slider)
    .synonyms(&[
        "river",
        "stream",
        "tributary",
        "widen",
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
    .input(PinSchema::optional("water", DataKind::Height))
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
        ).key()
        .log()
    )
    .param(ParamSchema::float(
        "start_width",
        "Start width",
        "Width of a river where it begins, at the catchment that starts it. Small streams stay about this narrow.",
        Unit::Metres,
        0.5,
        100.0,
        2.0
    ).key())
    .param(ParamSchema::float(
        "mouth_width",
        "Mouth width",
        "Width the biggest river on the map reaches at its mouth. Rivers widen as streams join them, and a steep reach is narrower than a gentle one.",
        Unit::Metres,
        2.0,
        1000.0,
        50.0
    ).key())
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
    .param(ParamSchema::float(
        "width_variation",
        "Width variation",
        "How much the river's width changes along its course: wider pools and narrower runs, wider water round bends, and on flat floors a steep bank outside each bend and a low bar inside it. 0 = the width its flow gives it, with even banks.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Changes the river's exact course across flat ground and the wobble of its banks, without changing how big it is.",
        ROUTING_DEFAULT_SEED
    ))
    .param(ParamSchema::float(
        "guide_width",
        "Guide width",
        "How far either side of the Guide water is drawn onto it, from one side to the other.",
        Unit::Metres,
        20.0,
        3000.0,
        400.0
    ))
    .param(ParamSchema::float(
        "guide_strength",
        "Guide strength",
        "How strongly the Guide leads the river: 0 = not at all, 1 = the river takes any way downhill that keeps it on the Guide. The river follows the line only where the land lets water flow along it.",
        Unit::Ratio,
        0.0,
        1.0,
        1.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let r = rivers_with(src, opt_field(inputs, 1).map(|f| &**f), p);
        let _ = ctx;
        let (water, depth) = match opt_field(inputs, 2) {
            Some(extra) => merge_water(&r, src, extra),
            None => (r.water, r.depth),
        };
        Ok(vec![height(r.height), height(water), mask(r.rivers), mask(depth)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    /// A valley 2.56 km long falling east, with a floor 160 m wide dipping gently to the middle
    /// row, so one river runs its length, grows as the sides drain into it, and has room on its
    /// floor to widen.
    fn valley_case() -> Field {
        let e = Extent {
            origin_m: [0.0, 0.0],
            size_m: [2560.0, 640.0],
        };
        Field::from_fn(256, 64, e, |x, y| {
            let dy = (y as f32 - 32.0).abs();
            300.0 - 0.4 * x as f32 + 0.1 * dy + 3.0 * (dy - 8.0).max(0.0)
        })
    }

    /// The river's width in each column (cells it fills at half its peak strength or more).
    fn widths(r: &RiverResult, w: usize, hh: usize) -> Vec<f32> {
        let peak = r.rivers.data.iter().cloned().fold(0.0f32, f32::max);
        (0..w)
            .map(|x| {
                (0..hh)
                    .filter(|&y| r.rivers.data[y * w + x] >= 0.5 * peak)
                    .count() as f32
            })
            .collect()
    }

    #[test]
    fn width_variation_makes_pools_and_narrows_along_a_river() {
        let f = valley_case();
        let run =
            |v: f32| rivers_varied(&f, 0.05e6, 20.0, 80.0, 3.0, 0.0, 0.85, 0.0, 0.0, v, 1, None);
        let (even, varied) = (run(0.0), run(1.0));
        let (w0, w1) = (widths(&even, 256, 64), widths(&varied, 256, 64));
        // Over the river's lower half, where it is a few cells wide: the even river widens
        // steadily, the varied one by more and less than that from place to place.
        let ratio: Vec<f32> = (128..240)
            .filter(|&x| w0[x] >= 3.0)
            .map(|x| w1[x] / w0[x])
            .collect();
        assert!(ratio.len() > 60, "a river forms: {w0:?}");
        let mean = ratio.iter().sum::<f32>() / ratio.len() as f32;
        let sd =
            (ratio.iter().map(|r| (r - mean).powi(2)).sum::<f32>() / ratio.len() as f32).sqrt();
        assert!(sd / mean > 0.08, "width barely wanders: {ratio:?}");
        assert!(
            (0.6..1.6).contains(&mean),
            "width variation changes the river's size, not just its shape: mean ratio {mean}"
        );
        // With no variation the width only grows downstream.
        let steps_down = (129..240).filter(|&x| w0[x] + 1.0 < w0[x - 1]).count();
        assert_eq!(steps_down, 0, "the even river narrows downstream: {w0:?}");
    }

    /// In a V valley, with no floor to spread across, a varied river narrows in places but never
    /// widens into its sides.
    #[test]
    fn width_variation_does_not_widen_a_river_into_its_valley_sides() {
        let e = Extent {
            origin_m: [0.0, 0.0],
            size_m: [2560.0, 640.0],
        };
        // Falling 4% and 6% along the valley (either side of the reach steepness at which
        // the ground across a course is no longer measured).
        for fall in [0.4f32, 0.6] {
            let f = Field::from_fn(256, 64, e, |x, y| {
                300.0 - fall * x as f32 + 3.0 * (y as f32 - 32.0).abs()
            });
            let run = |v: f32| {
                rivers_varied(&f, 0.05e6, 20.0, 80.0, 3.0, 0.0, 0.85, 0.0, 0.0, v, 1, None)
            };
            let (even, varied) = (run(0.0), run(1.0));
            let (w0, w1) = (widths(&even, 256, 64), widths(&varied, 256, 64));
            let wider = (128..240).filter(|&x| w1[x] > w0[x]).count();
            assert_eq!(
                wider, 0,
                "falling {fall}: widened into the valley's sides: {w0:?} {w1:?}"
            );
        }
    }

    /// Round a bend on a flat floor the channel is deeper towards the bank outside the bend
    /// than at the same distance towards the bar inside it.
    #[test]
    fn a_bend_has_its_steep_bank_outside_and_its_bar_inside() {
        let e = Extent {
            origin_m: [0.0, 0.0],
            size_m: [2560.0, 640.0],
        };
        // A floor falling 0.5% to the east, the river held to a wave by low sides.
        let centre = |x: f32| 32.0 + 12.0 * (std::f32::consts::TAU * x / 128.0).sin();
        let f = Field::from_fn(256, 64, e, |x, y| {
            300.0 - 0.05 * x as f32 + 0.3 * (y as f32 - centre(x as f32)).abs()
        });
        let run =
            |v: f32| rivers_varied(&f, 0.05e6, 20.0, 80.0, 3.0, 0.0, 0.85, 0.0, 0.0, v, 1, None);
        // Outside minus inside, one and two cells either side of the deepest cell, at the
        // wave's apexes (the outside is north at x = 96 and 224, south at x = 160).
        let lean = |r: &RiverResult| -> f32 {
            let mut sum = 0.0;
            for (x, outside) in [(96usize, -1i64), (160, 1), (224, -1)] {
                let col: Vec<f32> = (0..64).map(|y| r.height.data[y * 256 + x]).collect();
                let low = (0..64).min_by(|&a, &b| col[a].total_cmp(&col[b])).unwrap() as i64;
                for k in 1..=2i64 {
                    let (o, i) = ((low + outside * k) as usize, (low - outside * k) as usize);
                    sum += col[o] - col[i];
                }
            }
            sum
        };
        // Without width variation the bend makes no difference across the channel.
        let (even, varied) = (lean(&run(0.0)), lean(&run(1.0)));
        assert!(
            varied < even - 0.5,
            "outside minus inside: {varied:.2} m with bends, {even:.2} m without"
        );
    }

    /// A course running east, then turning south (to the right, seen from above with north
    /// up), then running south.
    #[test]
    fn a_right_turn_is_a_positive_bend() {
        let (w, hh) = (40usize, 40usize);
        let n = w * hh;
        let mut inside = vec![false; n];
        let mut rcv: Vec<u32> = (0..n as u32).collect();
        let mut area = vec![0.0f32; n];
        let mut chain: Vec<(usize, usize)> = (2..20).map(|x| (x, 5)).collect();
        chain.extend((6..30).map(|y| (19, y)));
        for (k, &(x, y)) in chain.iter().enumerate() {
            let i = y * w + x;
            inside[i] = true;
            area[i] = 1.0 + k as f32;
            if let Some(&(nx, ny)) = chain.get(k + 1) {
                rcv[i] = (ny * w + nx) as u32;
            }
        }
        let up = main_donor(&inside, &rcv, &area);
        let turn = bends(&inside, &rcv, &up, &vec![1.0; n], w, 1.0);
        assert!(turn[5 * w + 19] > 0.9, "the corner: {}", turn[5 * w + 19]);
        assert!(
            turn[5 * w + 8].abs() < 1e-6,
            "the straight run: {}",
            turn[5 * w + 8]
        );
    }

    /// A course stepping east, south-east, east, south-east… (the way steepest descent runs
    /// along a line at 27°): its centre line runs straight along that line, not round the steps,
    /// and the distance across it is the same at every step.
    #[test]
    fn centre_line_runs_straight_through_a_staircase_of_cells() {
        let (w, hh) = (48usize, 40usize);
        let n = w * hh;
        let mut inside = vec![false; n];
        let mut rcv: Vec<u32> = (0..n as u32).collect();
        let mut area = vec![0.0f32; n];
        let mut chain = vec![(2usize, 10usize)];
        for k in 0..40 {
            let (x, y) = *chain.last().unwrap();
            chain.push((x + 1, y + (k % 2)));
        }
        for (k, &(x, y)) in chain.iter().enumerate() {
            let i = y * w + x;
            inside[i] = true;
            area[i] = 1.0 + k as f32;
            if let Some(&(nx, ny)) = chain.get(k + 1) {
                rcv[i] = (ny * w + nx) as u32;
            }
        }
        let half = vec![1.0f32; n];
        let up = main_donor(&inside, &rcv, &area);
        let line = centre_lines(&inside, &rcv, &up, &half, w, hh, 1.0);
        // The staircase's own cells stand 0.22 cells either side of its mean line
        // y = 9.75 + (x - 2) / 2.
        let off = |x: f32, y: f32| ((y - 9.75) - (x - 2.0) * 0.5) / 1.25f32.sqrt();
        let mut worst = 0.0f32;
        for &(x, y) in &chain[8..chain.len() - 8] {
            let p = line[y * w + x];
            worst = worst.max(off(p[0], p[1]).abs());
        }
        assert!(
            worst < 0.06,
            "centre line still steps: {worst} cells off the line"
        );
        // Cells three cells above the line (perpendicular) all measure about three cells.
        let (dist, _) = distance_to_lines(&inside, &rcv, &line, w, hh);
        let mut ds = Vec::new();
        for x in 12..36 {
            let y = 9.75 + (x as f32 - 2.0) * 0.5 - 3.0 * 1.25f32.sqrt();
            let yi = y.round() as usize;
            let want = -off(x as f32, yi as f32);
            ds.push(dist[yi * w + x] - want);
        }
        let spread = ds.iter().cloned().fold(f32::MIN, f32::max)
            - ds.iter().cloned().fold(f32::MAX, f32::min);
        assert!(
            spread < 0.15,
            "distance across the line steps: spread {spread} cells"
        );
    }

    /// A plane falling 0.05 towards x = 0 and a guide drawn across it at about 27° to the
    /// fall line, from (118, 10) to (10, 65), 3 cells wide.
    fn slanted_case() -> (Field, Field) {
        let e = Extent::square(1280.0);
        let land = Field::from_fn(128, 80, e, |x, _| 100.0 + 0.5 * x as f32);
        let guide = Field::from_fn(128, 80, e, |x, y| {
            // Distance from the line through (118, 10) and (10, 65), in cells.
            let (ax, ay, bx, by) = (118.0f32, 10.0f32, 10.0f32, 65.0f32);
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((x as f32 - ax) * dx + (y as f32 - ay) * dy) / (dx * dx + dy * dy))
                .clamp(0.0, 1.0);
            let d = (x as f32 - ax - t * dx).hypot(y as f32 - ay - t * dy);
            if d <= 1.5 { 1.0 } else { 0.0 }
        });
        (land, guide)
    }

    fn line_y(x: u32) -> f32 {
        10.0 + (118.0 - x as f32) * 55.0 / 108.0
    }

    #[test]
    fn a_guide_steers_water_along_it_and_never_uphill() {
        let (land, mask) = slanted_case();
        let g = Guide {
            mask: &mask,
            width: 300.0,
            strength: 1.0,
        };
        let run = |guide| {
            rivers(
                &land,
                200.0 * 200.0,
                20.0,
                80.0,
                3.0,
                0.3,
                0.85,
                30.0,
                0.6,
                1,
                guide,
            )
        };
        let (guided, free) = (run(Some(&g)), run(None));
        // Guided, one river runs along the line from where enough water has gathered on it.
        for x in (20u32..80).step_by(4) {
            let y = line_y(x).round() as i64;
            let near = (y - 3..=y + 3).any(|y| guided.course[(y as u32 * 128 + x) as usize]);
            assert!(near, "river on the line at x = {x}");
        }
        // Unguided it runs straight down the fall line, not along the line.
        let along = (20u32..80)
            .step_by(4)
            .filter(|&x| {
                let y = line_y(x).round() as i64;
                (y - 3..=y + 3).any(|y| free.course[(y as u32 * 128 + x) as usize])
            })
            .count();
        assert!(
            along <= 3,
            "unguided river along the line at {along} places"
        );
        // Every step goes downhill on the ground, and the water never climbs.
        for (i, &r) in guided.receiver.iter().enumerate() {
            let r = r as usize;
            if r != i {
                assert!(land.data[r] <= land.data[i], "step uphill at {i}");
            }
            if guided.course[i] && guided.course[r] && r != i && !r.is_multiple_of(128) {
                assert!(
                    guided.water.data[r] <= guided.water.data[i] + 0.01,
                    "water climbs at {i}"
                );
            }
        }
    }

    #[test]
    fn low_ground_is_judged_across_the_step_not_along_it() {
        // A valley floor at 100 m running along y, between benches 30 m higher, 10 m cells,
        // all of it falling 0.1 towards y = 0 (steeper than the low-ground height over the
        // reach, so a test along the fall line would refuse everything).
        let e = Extent::square(600.0);
        let land = Field::from_fn(60, 60, e, |x, y| {
            let base = if (30..40).contains(&x) { 100.0 } else { 130.0 };
            base + 1.0 * y as f32
        });
        let at = |x: usize, y: usize| y * 60 + x;
        // Down the floor (south): low, though the floor falls 15 m within the reach.
        assert!(low_across(&land, at(35, 30), 0, -1, 10.0));
        // Down a bench 50 m beside the floor: the floor across it is 30 m lower.
        assert!(!low_across(&land, at(25, 30), 0, -1, 10.0));
        // 250 m out the bench is the lowest ground about.
        assert!(low_across(&land, at(5, 30), 0, -1, 10.0));
        // Plains tilted 2% to 25%: every step on them is on low ground, diagonal ones too
        // (across a diagonal step the ground falls with the tilt by up to 0.7 × 150 m × tilt).
        for tilt in [0.02f32, 0.08, 0.15, 0.25] {
            let plain = Field::from_fn(60, 60, e, |_, y| 10.0 * tilt * y as f32);
            for (dx, dy) in [(0, -1), (1, -1), (-1, -1), (1, 0)] {
                assert!(
                    low_around(&plain, at(30, 30), dx, dy, 10.0),
                    "a {tilt} plain, step ({dx}, {dy})"
                );
            }
        }
    }

    #[test]
    fn steering_never_sets_a_river_high_on_a_hillside() {
        // Plains falling towards y = 0, 10 m cells; the guide is a band running diagonally
        // across them, so following it means running 45° off the fall line. Across that way,
        // within 150 m, the ground falls 0.7 × 150 m × tilt: 11 m on a 10% plain, within the
        // water check's 20 m, and 28 m on a 25% plain, where a river would be perched.
        let (w, h) = (60usize, 60usize);
        let e = Extent::square(600.0);
        let band = Field::from_fn(60, 60, e, |x, y| {
            if (x as i32 - y as i32).abs() <= 2 {
                1.0
            } else {
                0.0
            }
        });
        let pull = guide_pull(&band, 100.0);
        let i = 30 * w + 30;
        let diagonal = |s: &[u32]| {
            let j = s[i] as usize;
            (j % w != 30, j / w)
        };
        for (tilt, kept) in [(0.10f32, true), (0.25, false)] {
            let ground = Field::from_fn(60, 60, e, |_, y| 10.0 * tilt * y as f32);
            let route = ground.data.clone();
            let rcv = crate::simulate::fluvial::receivers(&route, w, h, 10.0).0;
            let s = guided_receivers(&route, &rcv, &pull, &ground, GUIDE_FOLLOW, w, h);
            // Every cell a river (area at least one cell).
            let s = keep_off_benches(&ground, &rcv, s, 10.0, 100.0);
            assert_eq!(diagonal(&s), (kept, 29), "a {tilt} plain");
            // None is left perched.
            assert!((0..w * h).all(|c| !perched_on(&ground, &s, c)));
        }
    }

    #[test]
    fn steering_takes_only_downhill_steps_steep_enough_and_prefers_the_middle() {
        // A ramp falling 0.1 towards x = 0. From (10, 10) the steepest step is west; the guide
        // pulls north-west (still downhill) and north (level: never taken).
        let (w, h) = (20usize, 20usize);
        let e = Extent::square(200.0);
        let ground = Field::from_fn(20, 20, e, |x, _| x as f32);
        let route = ground.data.clone();
        let rcv = crate::simulate::fluvial::receivers(&route, w, h, 10.0).0;
        let i = 10 * w + 10;
        let mut pull = vec![0.0f32; w * h];
        pull[9 * w + 9] = 1.5; // north-west
        pull[9 * w + 10] = 2.0; // north, level
        pull[10 * w + 9] = 1.0; // west, steepest
        let full = guided_receivers(&route, &rcv, &pull, &ground, GUIDE_FOLLOW, w, h);
        assert_eq!(full[i] as usize, 9 * w + 9, "the guide's pull, downhill");
        // At strength 0 (follow 1) only the steepest step qualifies.
        let none = guided_receivers(&route, &rcv, &pull, &ground, 1.0, w, h);
        assert_eq!(none[i], rcv[i]);
        // A neighbour on a bench (a trench 40 m deep runs beside it, parallel to the step, so
        // across it) is never steered onto.
        let bench = Field::from_fn(20, 20, e, |x, y| {
            if (x as i32 - y as i32 - 4).abs() <= 1 {
                x as f32 - 40.0
            } else {
                x as f32
            }
        });
        let kept = guided_receivers(&route, &rcv, &pull, &bench, GUIDE_FOLLOW, w, h);
        assert_eq!(kept[i], rcv[i], "not onto a bench");
        // Far from the guide nothing changes.
        assert_eq!(full[3 * w + 15], rcv[3 * w + 15]);
        // The pull is strongest on the guide's middle line and fades to nothing at its reach.
        let band = Field::from_fn(
            20,
            20,
            e,
            |_, y| if (8..=12).contains(&y) { 1.0 } else { 0.0 },
        );
        let p = guide_pull(&band, 50.0);
        let at = |y: usize| p[y * 20 + 5];
        assert!(at(10) > at(9) && at(9) > at(8) && at(8) >= 1.0);
        assert!(at(7) < 1.0 && at(7) > at(6) && at(6) > 0.0 && at(2) == 0.0);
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
        let run = |seed| {
            rivers(
                &f,
                50.0 * 50.0,
                20.0,
                20.0 * 4.0,
                4.0,
                0.3,
                0.85,
                30.0,
                1.0,
                seed,
                None,
            )
        };
        let (a, b) = (run(1), run(2));
        assert_ne!(a.height.data, b.height.data);
        assert_eq!(b.height.data, run(2).height.data);
    }

    #[test]
    fn a_river_is_alike_at_two_resolutions() {
        // The same 2.5 km valley at 20 m and 10 m cells: the bank smoothing, the reach the
        // slope is measured over, the thinnest carved width and the cut walls are in metres, so
        // the water's area, the ground carved and the depth map agree.
        let size = 2560.0f32;
        let valley = |n: u32| {
            let e = Extent::square(size);
            Field::from_fn(n, n, e, |x, y| {
                let [wx, wy] = e.world_at(x, y, n, n);
                let floor = 1280.0 + (wx / 400.0).sin() * 120.0;
                wx * 0.05 + (wy - floor).abs() * 0.15 + (wy / 90.0).sin() * 2.0 + 100.0
            })
        };
        let run = |n: u32| {
            let f = valley(n);
            let r = rivers(&f, 2.0e5, 4.0, 40.0, 4.0, 0.3, 0.85, 30.0, 0.6, 1, None);
            let cell2 = (size / n as f32).powi(2) as f64;
            let wet: f64 = r.rivers.data.iter().map(|&v| v as f64).sum::<f64>() * cell2;
            let carved: f64 = f
                .data
                .iter()
                .zip(&r.height.data)
                .map(|(a, b)| (a - b).max(0.0) as f64)
                .sum::<f64>()
                * cell2;
            let deep: f64 = r.depth.data.iter().map(|&v| v as f64).sum::<f64>() * cell2;
            (wet, carved, deep)
        };
        let (a, b) = (run(128), run(256));
        // The carved volume keeps a cell-scale part: the one-cell smoothing that takes the 45°
        // staircase of the courses off the banks spreads the cut about a cell wider on coarser
        // cells, so it is held looser (measured: 37 % more ground carved at 20 m cells).
        for (name, x, y, tol) in [
            ("wet area", a.0, b.0, 0.3),
            ("carved", a.1, b.1, 0.45),
            ("depth", a.2, b.2, 0.3),
        ] {
            eprintln!("{name}: {x:.0} at 20 m cells, {y:.0} at 10 m");
            assert!(x > 0.0, "{name}: nothing at 20 m cells");
            assert!(
                (x - y).abs() / x.max(y) < tol,
                "{name}: {x:.0} at 20 m cells, {y:.0} at 10 m"
            );
        }
    }

    /// Bends in a river's floor: |h(i-1) - 2 h(i) + h(i+1)| along x and along y in `r`, at the
    /// cells of its river mask `on`, largest first. On a smooth surface they shrink as the
    /// square of the cell, at a crease (a channel's edge) as the cell, and at a step not at all.
    fn floor_bends(r: &Field, on: &Field) -> Vec<f32> {
        let (w, h) = (r.w as usize, r.h as usize);
        let carved = |i: usize| on.data[i] > 0.0;
        let mut bends: Vec<f32> = (0..r.data.len())
            .filter(|&i| carved(i))
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let along_x = (x > 0 && x + 1 < w).then(|| (i - 1, i + 1));
                let along_y = (y > 0 && y + 1 < h).then(|| (i - w, i + w));
                [along_x, along_y]
                    .into_iter()
                    .flatten()
                    .filter(move |&(a, b)| carved(a) && carved(b))
                    .map(move |(a, b)| (r.data[a] - 2.0 * r.data[i] + r.data[b]).abs())
            })
            .collect();
        bends.sort_by(|a, b| b.total_cmp(a));
        bends
    }

    #[test]
    fn a_wide_valley_floor_has_no_steps_that_sharpen_on_a_finer_grid() {
        // A wide winding canyon floor with broad banks (Wadi Canyon's settings) at 20 m and
        // 10 m cells. Each cell's carving used to take its level, width and walls from its
        // nearest course cell alone, so they changed in a step wherever another course cell
        // became the nearest: straight lines across the floor and up the banks. A step is as
        // tall on finer cells, so the sharpest bends in the floor barely eased on the finer
        // grid; on a smooth floor they fall by a half (creases) to three quarters. Measured,
        // the 99.5th percentile bend: before the fix 20.3 m at 20 m cells and 11.8 m at 10 m
        // (0.58); after it 12.3 m and 5.4 m (0.44).
        let size = 2560.0f32;
        let run = |n: u32| {
            let e = Extent::square(size);
            let f = Field::from_fn(n, n, e, |x, y| {
                let [wx, wy] = e.world_at(x, y, n, n);
                let floor = 1280.0 + (wx / 300.0).sin() * 260.0;
                let rough = Fractal {
                    octaves: 4,
                    lacunarity: 2.0,
                    gain: 0.5,
                    seed: 5,
                }
                .fbm(wx / 160.0, wy / 160.0);
                wx * 0.03 + (wy - floor).abs() * 0.35 + rough * 6.0 + 100.0
            });
            let r = rivers(&f, 2.0e5, 3.0, 320.0, 3.0, 0.6, 0.15, 0.0, 0.6, 1, None);
            floor_bends(&r.height, &r.rivers)
        };
        let (coarse, fine) = (run(128), run(256));
        let at = |s: &[f32], q: f32| s[((1.0 - q) * s.len() as f32) as usize];
        for q in [0.99, 0.995, 0.999] {
            eprintln!(
                "q{q}: {:.2} m at 20 m cells, {:.2} m at 10 m",
                at(&coarse, q),
                at(&fine, q)
            );
        }
        let (a, b) = (at(&coarse, 0.995), at(&fine, 0.995));
        assert!(
            b < 0.5 * a,
            "the sharpest bends {a:.2} m at 20 m cells, {b:.2} m at 10 m"
        );
    }

    /// How much the carving of `f` into `r` faces along the grid: the share of its slope
    /// (weighted by steepness, cells outside the river mask `on`) whose direction lies within
    /// 1° of 0°, 45°, 90° or 135°, over the share an even spread of directions would put there.
    fn grid_facing(f: &Field, r: &Field, on: &Field) -> f32 {
        let (w, h) = (f.w as usize, f.h as usize);
        let cut = |i: usize| f.data[i] - r.data[i];
        let (mut near, mut all) = (0.0f64, 0.0f64);
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                if cut(i) < 0.5 || on.data[i] > 0.0 {
                    continue;
                }
                let gx = 0.5 * (cut(i + 1) - cut(i - 1));
                let gy = 0.5 * (cut(i + w) - cut(i - w));
                let mag = gx.hypot(gy) as f64;
                let deg = gy.atan2(gx).to_degrees().rem_euclid(45.0);
                if deg < 1.0 || deg > 44.0 {
                    near += mag;
                }
                all += mag;
            }
        }
        (near / all / (2.0 / 45.0)) as f32
    }

    #[test]
    fn carved_banks_and_walls_do_not_face_along_the_grid() {
        // Banks laid back and cuts tapered cell by cell from one of the eight neighbours came
        // out as flat facets facing 0°, 45° and 90°, with straight edges and streaks along the
        // rows and columns. Two cases: a wide winding canyon (Wadi Canyon's settings), and a
        // rough plateau whose river leaves a 400 m hollow through a cut, with side streams
        // beside it. Measured (1 = no preference): the canyon 1.57 with the eight-neighbour
        // sweeps, 1.26 now; the cut 3.44 with them, 1.88 with only the bank limit marched,
        // 1.27 now.
        let rough = Fractal {
            octaves: 5,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 4,
        };
        let e = Extent::square(2560.0);
        let canyon = Field::from_fn(256, 256, e, |x, y| {
            let [wx, wy] = e.world_at(x, y, 256, 256);
            let floor = 1280.0 + (wx / 300.0).sin() * 260.0;
            wx * 0.05 + (wy - floor).abs() * 0.5 + rough.fbm(wx / 300.0, wy / 300.0) * 60.0 + 100.0
        });
        let r = rivers(
            &canyon, 2.0e5, 3.0, 320.0, 3.0, 0.6, 0.15, 0.0, 0.6, 1, None,
        );
        let a = grid_facing(&canyon, &r.height, &r.rivers);
        let rim = Field::from_fn(256, 256, e, |x, y| {
            let r = ((x as f32 - 160.0).powi(2) + (y as f32 - 128.0).powi(2)).sqrt();
            1000.0 + 0.4 * x as f32 + 40.0 * rough.fbm(x as f32 / 40.0, y as f32 / 40.0)
                - 400.0 * (1.0 - r / 72.0).max(0.0)
        });
        let r = rivers(&rim, 3.0e4, 10.0, 120.0, 6.0, 0.3, 0.85, 30.0, 0.6, 1, None);
        let b = grid_facing(&rim, &r.height, &r.rivers);
        eprintln!("facing along the grid: canyon {a:.2}, cut {b:.2}");
        assert!(
            a < 1.45,
            "the canyon's carving faces along the grid {a:.2}x"
        );
        assert!(b < 1.45, "the cut's carving faces along the grid {b:.2}x");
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
        let r = rivers(
            &f,
            50.0 * 50.0,
            20.0,
            20.0 * 4.0,
            4.0,
            0.3,
            0.85,
            30.0,
            0.0,
            1,
            None,
        );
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
    fn a_river_starts_thin_and_widens_downstream_with_water_all_along() {
        // Tilted valley, 1 km cells. Start 40 m (4% of a cell), mouth 800 m.
        let (w, h) = (96usize, 64usize);
        let f = Field::from_fn(96, 64, Extent::square(96000.0), |x, y| {
            x as f32 * 0.5 + (y as f32 - 32.0).abs() * 2.0 + 100.0
        });
        let r = rivers(&f, 4.0e8, 40.0, 800.0, 4.0, 0.3, 0.85, 30.0, 0.0, 1, None);
        let at = |x: usize| r.rivers.data[32 * w + x];
        let (head, mid, mouth) = (at(88), at(50), at(4));
        assert!(
            head < 0.2,
            "a headwater stream is a fraction of a cell: {head}"
        );
        assert!(head < mid && mid < mouth, "widens: {head} {mid} {mouth}");
        assert!(
            mouth > 3.0 * head,
            "the trunk is clearly wider: {head} to {mouth}"
        );
        // Water along the whole course, with no gap, even where it is thin.
        for i in 0..w * h {
            if r.course[i] {
                assert!(
                    r.water.data[i] > r.height.data[i] + 0.02,
                    "dry gap in the course at ({}, {})",
                    i % w,
                    i / w
                );
            }
        }
    }

    #[test]
    fn a_steep_reach_is_narrower_than_a_gentle_one() {
        let w = 40usize;
        let rcv: Vec<u32> = (0..w).map(|x| (x + 1).min(w - 1) as u32).collect();
        let on = |slope: f32| {
            let ground: Vec<f32> = (0..w).map(|x| 500.0 - x as f32 * 10.0 * slope).collect();
            slope_factor(&ground, &rcv, 5, w, 10.0, SLOPE_REACH_M)
        };
        assert!(on(0.3) < on(0.02) && on(0.02) < on(0.001));
        assert!((on(0.02) - 1.0).abs() < 1e-3);
        assert!(on(0.3) >= SLOPE_FACTOR_MIN && on(0.0) <= SLOPE_FACTOR_MAX);
    }

    #[test]
    fn a_project_saved_with_one_width_loads_with_a_start_and_a_mouth_width() {
        use tir_core::ParamValue;
        let schema = Rivers.schema();
        let mut old = Params::new();
        old.insert("width".into(), ParamValue::Float(10.0));
        old.insert("min_area".into(), ParamValue::Float(2.0));
        let p = schema.normalise_params(&old);
        assert_eq!(p["start_width"].as_f32(), 10.0);
        assert_eq!(p["mouth_width"].as_f32(), 50.0);
        assert_eq!(p["min_area"].as_f32(), 2.0);
        assert!(!p.contains_key("width"));
        // An absurd old width is clamped by the schema, not a panic.
        old.insert("width".into(), ParamValue::Float(5000.0));
        let p = schema.normalise_params(&old);
        assert_eq!(p["start_width"].as_f32(), 100.0);
        assert_eq!(p["mouth_width"].as_f32(), 1000.0);
        // New params win over a stray width.
        old.insert("start_width".into(), ParamValue::Float(3.0));
        let p = schema.normalise_params(&old);
        assert_eq!(p["start_width"].as_f32(), 3.0);
        // And the node runs on the migrated params.
        let f = Field::from_fn(32, 32, Extent::square(320.0), |x, _| x as f32);
        let _ = rivers_with(&f, None, &p);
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
        let even = rivers(
            &f,
            50.0 * 50.0,
            120.0,
            120.0 * 4.0,
            4.0,
            0.3,
            0.85,
            30.0,
            0.0,
            1,
            None,
        );
        let rough = rivers(
            &f,
            50.0 * 50.0,
            120.0,
            120.0 * 4.0,
            4.0,
            0.3,
            0.85,
            30.0,
            1.0,
            1,
            None,
        );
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
        let r = rivers(
            &f,
            300.0 * 300.0,
            20.0,
            20.0 * 4.0,
            4.0,
            0.3,
            0.85,
            30.0,
            0.0,
            1,
            None,
        );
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
        let r = rivers(
            &f,
            200.0 * 200.0,
            2.0,
            2.0 * 4.0,
            1.0,
            0.0,
            0.85,
            0.0,
            0.0,
            1,
            None,
        );
        // The river as drawn: a stream narrower than a cell is masked as a faint fringe either
        // side of its line, which would join into a straight band at any strength above zero.
        let peak = r.rivers.data.iter().cloned().fold(0.0f32, f32::max);
        let chan: Vec<bool> = r.rivers.data.iter().map(|&v| v >= 0.5 * peak).collect();
        assert!(chan.iter().filter(|&&c| c).count() > 100, "a river forms");
        let run = crate::simulate::flow::tests::longest_grid_line(&chan, 200, 200);
        assert!(run < 30, "straight run of {run} cells across the flat");
    }

    #[test]
    fn a_river_down_a_smooth_slope_is_not_a_ruled_line() {
        // A smooth slope falling 12% (7°, too steep for the routing relief that breaks up flats)
        // towards a heading 25° off the x axis, as eroded and glaciated land leaves aprons and
        // trough floors. Steepest descent sent every cell to its east neighbour, so the river
        // down it was one dead straight grid line (the ruled channels of Alpine Range).
        let (w, h) = (160usize, 160usize);
        let (dx, dy) = (25f32.to_radians().cos(), 25f32.to_radians().sin());
        let f = Field::from_fn(160, 160, Extent::square(1600.0), |x, y| {
            500.0 - 1.2 * (x as f32 * dx + y as f32 * dy)
        });
        let r = rivers(&f, 1.0e3, 2.0, 8.0, 2.0, 0.0, 0.85, 0.0, 0.0, 1, None);
        // The course from near the top corner until it reaches the map's edge.
        let (mut i, mut steps) = (10 * w + 2, vec![]);
        while r.receiver[i] as usize != i
            && (1..w - 1).contains(&(i % w))
            && (1..h - 1).contains(&(i / w))
        {
            let j = r.receiver[i] as usize;
            assert!(f.data[j] < f.data[i], "step uphill at {i}");
            steps.push((
                (j % w) as i64 - (i % w) as i64,
                (j / w) as i64 - (i / w) as i64,
            ));
            i = j;
        }
        assert!(
            steps.len() > 100,
            "a course across the map: {}",
            steps.len()
        );
        assert!(
            r.course.iter().filter(|&&c| c).count() > 100,
            "a river forms"
        );
        // No long run of identical steps: the course is not ruled along a grid line.
        let run = steps
            .chunk_by(|a, b| a == b)
            .map(|c| c.len())
            .max()
            .unwrap_or(0);
        assert!(run < 20, "straight run of {run} cells down the slope");
        // And on average it runs straight down the fall line, not along the grid.
        let (sx, sy) = steps
            .iter()
            .fold((0i64, 0i64), |a, s| (a.0 + s.0, a.1 + s.1));
        let heading = (sy as f32).atan2(sx as f32).to_degrees();
        assert!((heading - 25.0).abs() < 4.0, "heading {heading}°");
        assert_eq!(
            r.receiver,
            rivers(&f, 1.0e3, 2.0, 8.0, 2.0, 0.0, 0.85, 0.0, 0.0, 1, None).receiver
        );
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
        let r = rivers(
            &f,
            50.0 * 50.0,
            20.0,
            20.0 * 4.0,
            4.0,
            0.3,
            0.85,
            30.0,
            0.0,
            1,
            None,
        );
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
    fn a_deep_low_river_never_rises_out_of_its_lake() {
        // Deep basins, a deep channel and little water in it: the lake's level can fall far
        // below the land's lowest point, where the drawn water is held 50 m below it. A lake's
        // water must be held there too, or it stands below the river leaving it.
        for (pit, radius) in [(200.0, 30.0), (400.0, 30.0), (120.0, 12.0)] {
            let f = valley(pit, radius);
            let r = rivers(
                &f,
                50.0 * 50.0,
                20.0,
                20.0 * 4.0,
                100.0,
                0.3,
                0.05,
                30.0,
                0.0,
                1,
                None,
            );
            for i in 0..r.course.len() {
                let k = r.receiver[i] as usize;
                if r.course[i] && r.lake[i] && r.course[k] && !r.lake[k] && k != i {
                    assert!(
                        r.water.data[k] <= r.water.data[i] + 0.01,
                        "a {pit} m basin: water rises {:.1} m from ({}, {}) to ({}, {})",
                        r.water.data[k] - r.water.data[i],
                        i % 96,
                        i / 96,
                        k % 96,
                        k / 96
                    );
                }
            }
        }
    }

    #[test]
    fn water_above_a_small_lake_with_a_steep_outlet_never_sinks_below_it() {
        // A river in a straight valley meets a hollow under a metre deep just above a steep
        // reach. The smoothed water of the course above the lake reaches past the lake and down
        // the steep reach; it used to end up metres below the lake, in a hollow of its own.
        let f = Field::from_fn(96, 96, Extent::square(800.0), |x, y| {
            let axis = match x {
                39 => 199.4,
                38 => 200.1,
                x if x < 38 => 200.1 - 3.0 * (38 - x) as f32,
                x => 200.0 + 0.2 * (x - 40) as f32,
            };
            axis + 3.0 * (y as f32 - 48.0).abs()
        });
        let r = rivers(&f, 40_000.0, 2.0, 75.0, 2.0, 0.3, 0.85, 80.0, 0.0, 1, None);
        let mut inflows = 0;
        for i in 0..r.course.len() {
            let k = r.receiver[i] as usize;
            if r.course[i] && !r.lake[i] && k != i && r.lake[k] {
                inflows += 1;
                assert!(
                    r.water.data[i] >= r.water.data[k] - 0.01,
                    "water at ({}, {}) stands {:.2} m below the lake it flows into",
                    i % 96,
                    i / 96,
                    r.water.data[k] - r.water.data[i]
                );
            }
        }
        assert!(inflows > 0, "no river flows into a lake");
    }

    #[test]
    fn a_lake_is_flat_even_beside_the_river_flowing_in() {
        // Rivers running down into hollows of several depths and widths, some over steep walls:
        // over every cell of a lake whose land lies below the lake's surface, the water is that
        // one level. Such cells near an inflow used to take the river's higher water instead,
        // tilting the lake up towards it.
        let mut lakes_seen = 0;
        for (pit, radius) in [(15.0, 8.0), (30.0, 12.0), (60.0, 10.0), (120.0, 25.0)] {
            let f = valley(pit, radius);
            let r = rivers(
                &f,
                50.0 * 50.0,
                20.0,
                20.0 * 4.0,
                4.0,
                0.3,
                0.85,
                30.0,
                0.6,
                1,
                None,
            );
            let (w, h) = (96usize, 64usize);
            let wet = |i: usize| r.lake[i] && r.water.data[i] > r.height.data[i] + 0.05;
            let mut seen = vec![false; w * h];
            for s in 0..w * h {
                if seen[s] || !wet(s) {
                    continue;
                }
                seen[s] = true;
                let (mut todo, mut cells) = (vec![s], vec![]);
                while let Some(i) = todo.pop() {
                    cells.push(i);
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
                lakes_seen += 1;
                let lo = cells
                    .iter()
                    .map(|&i| r.water.data[i])
                    .fold(f32::INFINITY, f32::min);
                for &i in &cells {
                    if f.data[i] < lo {
                        assert!(
                            r.water.data[i] - lo < 1e-3,
                            "the lake in a {pit} m hollow stands at {lo:.2} m but at {:.2} m over ({}, {})",
                            r.water.data[i],
                            i % w,
                            i / w
                        );
                    }
                }
            }
        }
        assert!(lakes_seen >= 3, "{lakes_seen} lakes");
    }

    #[test]
    fn shallow_hollows_become_lakes_and_deep_basins_keep_a_lake_on_their_floor() {
        let centre = (32 * 96 + 48) as usize;
        let shallow = valley(15.0, 8.0);
        let r = rivers(
            &shallow,
            50.0 * 50.0,
            20.0,
            80.0,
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
        let r = rivers(
            &deep,
            50.0 * 50.0,
            20.0,
            20.0 * 4.0,
            4.0,
            0.3,
            0.85,
            30.0,
            0.0,
            1,
            None,
        );
        let d = r.water.data[centre] - r.height.data[centre];
        assert!(
            d > 15.0 && d < 45.0,
            "a lake about 30 m deep on the floor, {d} m"
        );
        let r = rivers(
            &deep,
            50.0 * 50.0,
            20.0,
            80.0,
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
        "Floods the ground below a chosen level that is open to the map's edge with a sea the viewport draws, and gives a shore mask for beaches. Hollows cut off from the edge stay dry."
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
    ).key())
    .param(ParamSchema::float(
        "shore",
        "Shore width",
        "How far above the water the shore mask reaches.",
        Unit::Metres,
        0.0,
        500.0,
        20.0
    ).key())
    .param(ParamSchema::boolean(
        "hollows",
        "Fill hollows",
        "Also flood hollows below the level that are cut off from the map's edge, like a water table filling every dip with a lake.",
        false
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let level = p_f32(p, "level");
        let shore = p_f32(p, "shore").max(0.01);
        let hollows = p_bool(p, "hollows");
        let water = sea_water(src, opt_field(inputs, 1).map(|f| &**f), level, hollows);
        // Enclosed hollows below the level are land unless filled: no shore, no depth.
        let open = sea_reach(src, level, hollows);
        let dry = |i: usize| src.data[i] < level && !open[i];
        let mut shore = src.map(|h| 1.0 - smoothstep(level, level + shore, h));
        let mut depth = src.map(|h| ((level - h) / 100.0).clamp(0.0, 1.0));
        for i in 0..src.data.len() {
            if dry(i) {
                shore.data[i] = 0.0;
                depth.data[i] = 0.0;
            }
        }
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
        let sea = sea_water(&ground, Some(&river), level, false);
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
    fn the_sea_floods_only_hollows_open_to_the_border() {
        // Ground falls from 20 m on the left to -20 m on the right edge (the open sea). A
        // closed hollow at -5 m sits up on the land, ringed by ground at 10 m: below the sea
        // level of 0 m but cut off from the border, so it stays dry. A notch at -2 m joins a
        // second hollow to the sea, which floods it.
        let (w, h) = (64u32, 64u32);
        let pond = |x: u32, y: u32| (10..16).contains(&x) && (10..16).contains(&y);
        let bay = |x: u32, y: u32| (10..16).contains(&x) && (40..46).contains(&y);
        let notch = |x: u32, y: u32| x >= 16 && (42..44).contains(&y);
        let ground = Field::from_fn(w, h, Extent::square(640.0), |x, y| {
            if pond(x, y) || bay(x, y) {
                -5.0
            } else if notch(x, y) && x < 40 {
                -2.0
            } else {
                (20.0 - x as f32 * 0.8).min(10.0 + (40.0 - x as f32).max(0.0))
            }
        });
        let level = 0.0;
        for river in [
            None,
            Some(Field::from_fn(w, h, Extent::square(640.0), |_, _| -1.0e9)),
        ] {
            let sea = sea_water(&ground, river.as_ref(), level, false);
            let wet = |x: u32, y: u32| sea.get(x, y) > ground.get(x, y);
            assert!(!wet(12, 12), "the enclosed hollow stays dry");
            assert!(wet(12, 42), "the hollow joined to the sea floods");
            assert_eq!(sea.get(12, 42), level);
            assert!(wet(30, 42), "the notch floods");
            assert!(wet(63, 5) && wet(63, 60), "the open sea floods");
            // Fill hollows: a water table that floods the enclosed hollow too.
            let table = sea_water(&ground, river.as_ref(), level, true);
            assert_eq!(table.get(12, 12), level, "Fill hollows floods it");
        }
        // Deterministic: the same answer twice.
        assert_eq!(open_sea(&ground, level), open_sea(&ground, level));
    }

    #[test]
    fn land_beside_a_carved_river_rises_no_steeper_than_a_cut_wall() {
        // A rough plateau with a 400 m hollow: the river leaves the hollow through a deep cut
        // and side streams on the plateau run beside it. Each cell was carved only for its
        // nearest course cell, out to a reach judged on the ground at that course cell, so the
        // carving stopped at an edge (where a side stream was nearer, or where the hollow's side
        // rose above the valley floor) and left cliffs hundreds of metres high.
        let f = crate::noise::Fractal {
            octaves: 5,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 4,
        };
        let src = Field::from_fn(128, 128, Extent::square(2560.0), |x, y| {
            let r = ((x as f32 - 80.0).powi(2) + (y as f32 - 64.0).powi(2)).sqrt();
            1000.0 + 0.8 * x as f32 + 40.0 * f.fbm(x as f32 / 20.0, y as f32 / 20.0)
                - 400.0 * (1.0 - r / 36.0).max(0.0)
        });
        let r = rivers(
            &src,
            3.0e4,
            30.0,
            30.0 * 4.0,
            6.0,
            0.3,
            0.85,
            30.0,
            0.0,
            1,
            None,
        );
        let (w, h) = (128usize, 128usize);
        let mpp = 20.0f32;
        let cut = |i: usize| src.data[i] - r.height.data[i];
        let deepest = (0..w * h).map(cut).fold(0.0f32, f32::max);
        assert!(deepest > 150.0, "the rim is cut, {deepest:.0} m");
        // Beside the channel the carving adds no more than a cut's wall to the land's own
        // slope (its steepest way) between two cells.
        let limit = WALL_MAX.tan() * mpp + 0.5;
        let land = land_slope(&src.data, w, h, mpp);
        let mut worst = 0.0f32;
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let i = y * w + x;
                for j in [i + 1, i + w] {
                    if r.rivers.data[i] > 0.0 || r.rivers.data[j] > 0.0 {
                        continue;
                    }
                    let step = (r.height.data[i] - r.height.data[j]).abs();
                    worst = worst.max(step - land[i].max(land[j]) * mpp);
                }
            }
        }
        assert!(worst <= limit, "the carving adds a step of {worst:.0} m");
    }

    #[test]
    fn the_walls_of_a_cut_stop_at_the_banks_of_a_stream_beside_it() {
        // Flat land at 1000 m, a gorge carved to 600 m over x < 10 (its channel at x <= 2,
        // water at 590 m) and a side stream in a channel at x = 14 (water at 997 m). Lowering
        // the land between them to a 60° wall from the gorge took the stream's banks hundreds
        // of metres below its water: the stream stood perched on a rib above the gorge.
        let (w, hh, mpp) = (32usize, 16usize, 10.0f32);
        let n = w * hh;
        let src = vec![1000.0f32; n];
        let mut height = src.clone();
        let mut rmask = vec![0.0f32; n];
        let mut level = vec![997.0f32; n];
        for c in 0..n {
            let x = c % w;
            if x < 10 {
                height[c] = 600.0;
                level[c] = 590.0;
            }
            if x <= 2 {
                rmask[c] = 1.0;
                height[c] = 585.0;
            }
            if x == 14 {
                rmask[c] = 1.0;
                height[c] = 995.0;
            }
        }
        taper_carving(&mut height, &src, &rmask, &level, w, hh, mpp);
        let fall = WALL_MAX.tan() * mpp;
        for c in 0..n {
            assert!(height[c] <= src[c], "raised above the land at {c}");
            if rmask[c] < 1.0 {
                assert!(
                    height[c] >= level[c] + 0.29,
                    "x = {}: {:.0} m, below its river's water at {:.0} m",
                    c % w,
                    height[c],
                    level[c]
                );
            }
            // No cliff between two cells off the channels.
            if c % w + 1 < w && rmask[c] < 1.0 && rmask[c + 1] < 1.0 {
                let step = (height[c] - height[c + 1]).abs();
                assert!(step <= fall + 0.01, "a {step:.0} m step at x = {}", c % w);
            }
        }
        // The channels keep their beds.
        assert_eq!(height[2], 585.0);
        assert_eq!(height[14], 995.0);
    }

    /// A river leaving a deep hollow through a cut in its rim, its trough at 27° or 45° to the
    /// grid. The cut's walls rise from the banks: no carved cell beside the channel stands
    /// above the next cell landward of it, and the bank's edge is a smooth line. The cell at
    /// the channel's edge was in neither the channel nor the cut, so it kept part of the
    /// uncut ground (hundreds of metres up) and was only cut back to a 75° cliff over the
    /// water: a row of teeth standing proud along both banks.
    #[test]
    fn banks_cut_through_a_rim_at_any_angle_rise_from_the_water_without_teeth() {
        let n = 128usize;
        for deg in [27.0f32, 45.0] {
            let (s, c) = deg.to_radians().sin_cos();
            let src = Field::from_fn(n as u32, n as u32, Extent::square(1280.0), |x, y| {
                let (dx, dy) = (x as f32 - 64.0, y as f32 - 64.0);
                let (u, v) = (dx * c + dy * s, -dx * s + dy * c);
                let r = (dx * dx + dy * dy).sqrt();
                u * 0.5 + v.abs() * 6.0 + 100.0 - 200.0 * (1.0 - r / 30.0).max(0.0)
            });
            let r = rivers(
                &src,
                3.0e4,
                40.0,
                40.0 * 2.0,
                4.0,
                0.3,
                0.85,
                30.0,
                0.0,
                1,
                None,
            );
            let deepest = (0..n * n)
                .map(|i| src.data[i] - r.height.data[i])
                .fold(0.0f32, f32::max);
            assert!(deepest > 80.0, "{deg}°: the rim is cut, {deepest:.0} m");
            // Distance (cells) from the channel; a carved cell beside it may stand no higher
            // than any neighbour farther from the channel.
            let channel: Vec<bool> = r.channel.clone();
            let dist = crate::geology::distance_to(&channel, n, n);
            let mut worst = (0.0f32, 0usize);
            for i in 0..n * n {
                let (x, y) = ((i % n) as i64, (i / n) as i64);
                // Only the cut through the rim (carved deep), downstream of the hollow and its
                // lake, clear of the map's border (where the cut runs off it).
                let (dx, dy) = (x as f32 - 64.0, y as f32 - 64.0);
                let outlet = dx * c + dy * s < 0.0 && dx.hypot(dy) > 34.0;
                let inner = (6..n as i64 - 6).contains(&x) && (6..n as i64 - 6).contains(&y);
                if !outlet
                    || !inner
                    || channel[i]
                    || dist[i] > 4.0
                    || r.height.data[i] >= src.data[i] - 20.0
                {
                    continue;
                }
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= n as i64 || ny >= n as i64 {
                        continue;
                    }
                    let j = ny as usize * n + nx as usize;
                    if dist[j] >= dist[i] + 0.5 {
                        let up = r.height.data[i] - r.height.data[j];
                        if up > worst.0 {
                            worst = (up, i);
                        }
                    }
                }
            }
            assert!(
                // The river falls along its course, so a cell may stand a little above a
                // neighbour downstream of it.
                worst.0 < 1.0,
                "{deg}°: a bank cell at {},{} stands {:.1} m above the land behind it",
                worst.1 % n,
                worst.1 / n,
                worst.0
            );
        }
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
