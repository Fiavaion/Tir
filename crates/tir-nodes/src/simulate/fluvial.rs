//! Fluvial erosion: the stream-power law with hillslope diffusion and talus relaxation.
//!
//! dz/dt = −K · A^m · S + D ∇²z, solved implicitly along the drainage tree after
//! Braun & Willett, "A very efficient O(n), implicit and parallel method to solve the stream
//! power equation", Geomorphology 180–181 (2013), with the receiver/stack construction from the
//! same paper. Drainage area A is in m², slope S is dimensionless, K in m^(1−2m)/yr. This is the
//! model that produces branching valley networks and converging ridges; it is deterministic,
//! unconditionally stable in the incision term and O(n) per step.

use crate::shapes::node;
use crate::simulate::flow::ROUTING_DEFAULT_SEED;
use crate::simulate::jitter::Jitter;
use crate::simulate::maps::{DRAINAGE, MapScale, data_map};
use crate::simulate::thermal::{Talus, repose_per_cell, thermal_step_with};
use crate::util::*;
use rayon::prelude::*;
use tir_core::hash::hash2;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

/// The eight neighbours: the four cardinal (0..4), then the four diagonal (4..8).
pub(crate) const NB: [(i64, i64); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (-1, 1),
    (1, -1),
    (-1, -1),
];

/// Steepest-descent receiver of every cell (its own index when it has no lower neighbour),
/// and the distance to it in metres.
pub(crate) fn receivers(h: &[f32], w: usize, hh: usize, mpp: f32) -> (Vec<u32>, Vec<f32>) {
    let mut rcv = vec![0u32; w * hh];
    let mut dist = vec![mpp; w * hh];
    rcv.par_chunks_mut(w)
        .zip(dist.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (rrow, drow))| {
            for x in 0..w {
                let i = y * w + x;
                let hc = h[i];
                let mut best = i;
                let mut best_s = 0.0f32;
                let mut best_d = mpp;
                for (dx, dy) in NB {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= hh as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    let d = if dx != 0 && dy != 0 {
                        mpp * std::f32::consts::SQRT_2
                    } else {
                        mpp
                    };
                    let s = (hc - h[j]) / d;
                    if s > best_s {
                        best_s = s;
                        best = j;
                        best_d = d;
                    }
                }
                rrow[x] = best as u32;
                drow[x] = best_d;
            }
        });
    (rcv, dist)
}

/// Seed of the scatter that chooses between the two neighbours bounding the true direction of
/// steepest descent (combined with the world position of the cell and the step), at the
/// default Erosion `seed`.
pub const SCATTER_SEED: u32 = 0x6772_6f76;

/// The random stream of [`receivers_ordered`] for one step: a cell's draw depends on its world
/// position (in cells from the world origin) and the seed only, never on tile or thread.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Scatter {
    /// World position of cell (0, 0), in cells.
    pub origin: [i32; 2],
    pub seed: u32,
}

impl Scatter {
    /// `seed` is the Erosion node's seed; at [`ROUTING_DEFAULT_SEED`] the stream is the one
    /// used before the node had a seed.
    pub fn new(extent: tir_core::Extent, mpp: f32, step: u32, seed: u32) -> Self {
        Scatter {
            origin: [
                (extent.origin_m[0] / mpp).round() as i32,
                (extent.origin_m[1] / mpp).round() as i32,
            ],
            seed: tir_core::hash::derive_seed(SCATTER_SEED, seed, ROUTING_DEFAULT_SEED)
                .wrapping_add(step.wrapping_mul(0x9e37_79b9)),
        }
    }
}

/// Facets of the D-infinity method: (cardinal, diagonal) neighbour pairs, as indices into `NB`.
const FACETS: [(usize, usize); 8] = [
    (0, 4),
    (0, 6),
    (1, 5),
    (1, 7),
    (2, 4),
    (2, 5),
    (3, 6),
    (3, 7),
];

/// The steepest of the eight triangular facets around a cell of height `hc` and the
/// neighbour drawn from it (Tarboton, "A new method for the determination of flow directions
/// and upslope areas in grid digital elevation models", Water Resources Research 33(2), 1997),
/// as indices into [`NB`]: the drawn one and the facet's other one. `height(k)` is the height
/// of neighbour `NB[k]`, `None` off the map; `u` in [0, 1) is the cell's draw. `None` where no
/// facet falls.
///
/// The true direction of steepest descent over a facet lies between its cardinal and its
/// diagonal neighbour at tan(α) = d2 / d1 from the cardinal (d1 the drop to the cardinal, d2
/// the drop on from it to the diagonal); the diagonal is drawn with probability tan(α), so a
/// path's mean heading is the true one at any angle. Where the steepest way down runs along
/// an edge of the facet, that edge's neighbour is taken. Facets are compared by squared drop
/// per cell, without square roots, so the GPU (fluvial_rcv's `steepest_facet`) makes the same
/// choice to the bit. Shared by Erosion's receivers ([`receivers_ordered`]) and the Rivers
/// node's wandering courses; Landscape Erosion's points off the grid use the same rule over
/// their true triangles ([`receivers_jittered`]).
pub(crate) fn steepest_facet(
    hc: f32,
    height: impl Fn(usize) -> Option<f32>,
    u: f32,
) -> Option<(usize, usize)> {
    let mut drawn = None;
    let mut best_s2 = 0.0f32;
    for (k1, k2) in FACETS {
        let (Some(h1), Some(h2)) = (height(k1), height(k2)) else {
            continue;
        };
        // Drop to the cardinal neighbour, then on across the facet to the diagonal.
        let d1 = hc - h1;
        let d2 = h1 - h2;
        let (s2, pick) = if d2 <= 0.0 {
            // Steepest along the cardinal edge.
            (if d1 > 0.0 { d1 * d1 } else { 0.0 }, k1)
        } else if d2 >= d1 {
            // Steepest along the diagonal edge.
            let dd = hc - h2;
            (if dd > 0.0 { 0.5 * dd * dd } else { 0.0 }, k2)
        } else {
            // Inside the facet at tan(α) = d2 / d1 from the cardinal.
            (d1 * d1 + d2 * d2, if u * d1 < d2 { k2 } else { k1 })
        };
        if s2 > best_s2 {
            best_s2 = s2;
            drawn = Some((pick, if pick == k1 { k2 } else { k1 }));
        }
    }
    drawn
}

/// Receiver of every cell for a simulation that routes over a surface refreshed only every
/// few steps, over `routed` (the current ground plus the routing offset from the last refresh)
/// among the neighbours that came before the cell on the refreshed surface `key` (lower, ties
/// by index).
///
/// Direction: steepest descent over the eight triangular facets around the cell (Tarboton,
/// "A new method for the determination of flow directions and upslope areas in grid digital
/// elevation models", Water Resources Research 33(2), 1997). The true direction usually lies
/// between a cardinal and a diagonal neighbour; one of the two is drawn, the diagonal with
/// probability tan(α) where α is the angle from the cardinal, so a flow path's mean heading is
/// the true one at any angle. Plain steepest descent (D8) sends every cell of a slope to the same
/// neighbour: flow lines lock to 0°, 45° and 90° and cut parallel grooves and combs. The draw
/// comes from `scatter` (world position + seed + step), so it is deterministic and changes from
/// step to step, which spreads the water of a smooth slope over it as it does in nature.
///
/// When the drawn neighbour is not before the cell on `key`, the cell falls back to steepest
/// descent among the neighbours that are. On the refresh step this is steepest descent over
/// the refreshed surface, which has no pits. Between refreshes the ground moves a little:
/// steepest descent alone then finds thousands of new pits (a lake's routing surface falls a
/// couple of centimetres per cell, so any deposit on its floor makes one), every pit ends its
/// drainage tree, and the outlet of a hollow stops seeing the hollow's water. Ordered by `key`,
/// every cell keeps a way out (the neighbour it drained to at the refresh), the receivers can
/// never form a loop, and a receiver may stand higher than the cell, which the incision treats
/// as still water.
pub(crate) fn receivers_ordered(
    routed: &[f32],
    key: &[f32],
    w: usize,
    hh: usize,
    mpp: f32,
    scatter: Scatter,
) -> (Vec<u32>, Vec<f32>) {
    let mut rcv = vec![0u32; w * hh];
    let mut dist = vec![mpp; w * hh];
    let diag = mpp * std::f32::consts::SQRT_2;
    rcv.par_chunks_mut(w)
        .zip(dist.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (rrow, drow))| {
            for x in 0..w {
                let i = y * w + x;
                let (hc, kc) = (routed[i], key[i]);
                let before = |j: usize| key[j] < kc || (key[j] == kc && j < i);
                let at = |k: usize| -> Option<usize> {
                    let (dx, dy) = NB[k];
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    (nx >= 0 && ny >= 0 && nx < w as i64 && ny < hh as i64)
                        .then(|| ny as usize * w + nx as usize)
                };
                // The steepest facet, compared by squared drop per cell (no square roots, so
                // the GPU makes the same choice), and the neighbour drawn from it.
                let u = hash2(
                    x as i32 + scatter.origin[0],
                    y as i32 + scatter.origin[1],
                    scatter.seed,
                );
                let drawn = steepest_facet(hc, |k| at(k).map(|j| routed[j]), u).map(|(k, _)| k);
                let mut best = i;
                let mut best_d = mpp;
                if let Some(k) = drawn {
                    let j = at(k).unwrap_or(i);
                    if before(j) {
                        best = j;
                        best_d = if k >= 4 { diag } else { mpp };
                    }
                }
                if best == i {
                    // Steepest descent among the neighbours before the cell on `key`.
                    let mut best_s = f32::NEG_INFINITY;
                    for k in 0..8 {
                        let Some(j) = at(k).filter(|&j| before(j)) else {
                            continue;
                        };
                        let d = if k >= 4 { diag } else { mpp };
                        let s = (hc - routed[j]) / d;
                        if s > best_s {
                            best_s = s;
                            best = j;
                            best_d = d;
                        }
                    }
                }
                rrow[x] = best as u32;
                drow[x] = best_d;
            }
        });
    (rcv, dist)
}

/// [`receivers_ordered`] on the points of `jitter`: `routed` and `key` hold the surfaces at the
/// points, and every facet is the triangle between the cell's point and two of its neighbours'
/// at their true positions. The direction of steepest descent over the facet is written as
/// a·e1 + b·e2 along its two edges; one of the two neighbours is drawn, the second with
/// probability b / (a + b), so a path's mean heading is the true one (on the square grid this
/// is Tarboton's tan(α)). Distances are between the points.
pub(crate) fn receivers_jittered(
    routed: &[f32],
    key: &[f32],
    w: usize,
    hh: usize,
    mpp: f32,
    scatter: Scatter,
    jitter: &Jitter,
) -> (Vec<u32>, Vec<f32>) {
    let mut rcv = vec![0u32; w * hh];
    let mut dist = vec![mpp; w * hh];
    rcv.par_chunks_mut(w)
        .zip(dist.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, (rrow, drow))| {
            for x in 0..w {
                let i = y * w + x;
                let (hc, kc) = (routed[i], key[i]);
                let before = |j: usize| key[j] < kc || (key[j] == kc && j < i);
                let at = |k: usize| -> Option<usize> {
                    let (dx, dy) = NB[k];
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    (nx >= 0 && ny >= 0 && nx < w as i64 && ny < hh as i64)
                        .then(|| ny as usize * w + nx as usize)
                };
                let u = hash2(
                    x as i32 + scatter.origin[0],
                    y as i32 + scatter.origin[1],
                    scatter.seed,
                );
                // The steepest facet (drop per cell) and the neighbour drawn from it.
                let mut drawn = None;
                let mut best_s = 0.0f32;
                for (k1, k2) in FACETS {
                    let (Some(j1), Some(j2)) = (at(k1), at(k2)) else {
                        continue;
                    };
                    let (e1, e2) = (jitter.step(i, j1), jitter.step(i, j2));
                    let (a1, a2) = (hc - routed[j1], hc - routed[j2]);
                    // Steepest along either edge.
                    let (s1, s2) = (a1 / e1[0].hypot(e1[1]), a2 / e2[0].hypot(e2[1]));
                    let (mut s, mut pick) = if s1 >= s2 { (s1, j1) } else { (s2, j2) };
                    let cross = e1[0] * e2[1] - e1[1] * e2[0];
                    if cross.abs() > 1e-3 {
                        // Steepest descent v over the facet: v·e1 = a1, v·e2 = a2.
                        let v = [
                            (a1 * e2[1] - a2 * e1[1]) / cross,
                            (e1[0] * a2 - e2[0] * a1) / cross,
                        ];
                        // v = a·e1 + b·e2: inside the facet when both are positive.
                        let a = (v[0] * e2[1] - v[1] * e2[0]) / cross;
                        let b = (e1[0] * v[1] - e1[1] * v[0]) / cross;
                        if a >= 0.0 && b >= 0.0 && a + b > 0.0 {
                            s = v[0].hypot(v[1]);
                            pick = if u * (a + b) < b { j2 } else { j1 };
                        }
                    }
                    if s > best_s {
                        best_s = s;
                        drawn = Some(pick);
                    }
                }
                let mut best = drawn.filter(|&j| before(j)).unwrap_or(i);
                if best == i {
                    // Steepest descent among the neighbours before the cell on `key`.
                    let mut best_s = f32::NEG_INFINITY;
                    for k in 0..8 {
                        let Some(j) = at(k).filter(|&j| before(j)) else {
                            continue;
                        };
                        let s = (hc - routed[j]) / jitter.len(i, j);
                        if s > best_s {
                            best_s = s;
                            best = j;
                        }
                    }
                }
                rrow[x] = best as u32;
                drow[x] = if best == i {
                    mpp
                } else {
                    mpp * jitter.len(i, best)
                };
            }
        });
    (rcv, dist)
}

/// Ground after a step whose solved heights are `solved`: the change from `before` is
/// spread with the 3×3 binomial kernel (1 2 1 / 2 4 2 / 1 2 1, renormalised at the map edge).
///
/// Water reaches each cell along one receiver, so the stream-power solve cuts every flow path
/// as a groove exactly one cell wide, made of steps along the grid axes and diagonals; with
/// little hillslope diffusion those grooves add up to combs and parallel rills locked to 0°,
/// 45° and 90°. A rill narrower than a cell is not resolved by the grid; spreading the change
/// over the cell's neighbours (the smallest nearly isotropic kernel) keeps the incision and
/// deposition of the step where they happen, removes the grid-scale grooves and leaves rills
/// a few cells wide that follow the real slope. Mirrored by the GPU kernel fluvial_spread.
pub(crate) fn spread(before: &[f32], solved: &[f32], w: usize, hh: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; w * hh];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let (mut acc, mut ws) = (0.0f32, 0.0f32);
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= hh as i64 {
                        continue;
                    }
                    let k = ((2 - dx.abs()) * (2 - dy.abs())) as f32;
                    let j = ny as usize * w + nx as usize;
                    acc += k * (before[j] - solved[j]);
                    ws += k;
                }
            }
            let i = y * w + x;
            *v = before[i] - acc / ws;
        }
    });
    out
}

/// The 9-point isotropic Laplacian (in cell units) of the height read by `at` at (x, y):
/// (4·cardinals + diagonals − 20·centre) / 6. The 5-point stencil smooths along the axes faster
/// than along the diagonals; this one has no preferred direction to second order. Mirrored by
/// the GPU kernel fluvial_diffuse.
pub(crate) fn laplacian9(at: impl Fn(i64, i64) -> f32, x: i64, y: i64) -> f32 {
    let card = at(x + 1, y) + at(x - 1, y) + at(x, y + 1) + at(x, y - 1);
    let diag = at(x + 1, y + 1) + at(x - 1, y + 1) + at(x + 1, y - 1) + at(x - 1, y - 1);
    (4.0 * card + diag - 20.0 * at(x, y)) / 6.0
}

/// Exponent of the slope in the multiple-flow-direction split of hillslope water (Freeman,
/// "Calculating catchment area with divergent flow based on a regular grid", Computers &
/// Geosciences 17(3), 1991), each neighbour's share weighted by a contour length in the manner
/// of Quinn et al., Hydrological Processes 5(1), 1991 ([`MFD_DIAGONAL`]).
pub const MFD_EXPONENT: f32 = 1.1;

/// Contour weight of a diagonal neighbour against a cardinal one. At 0.5 water spreads
/// sideways at the same rate per metre downhill on a slope facing along the grid and on one
/// facing along its diagonal (0.406 and 0.408 cells² per cell at exponent 1.1); Quinn's 0.71
/// spreads it 40% faster on the first, so gullies gathered more on diagonal slopes.
pub const MFD_DIAGONAL: f32 = 0.5;

/// Drainage area (m²) at which hillslope water gathers into a channel. Below it water spreads
/// over all lower neighbours; above it it runs to one receiver, so channels stay sharp.
pub const CHANNEL_AREA_M2: f32 = 2.0e4;

/// Hillslope water over the routing surface `key` (refreshed with it). Water spreads over every
/// lower neighbour (multiple flow directions, [`MFD_EXPONENT`]) until its drainage area
/// reaches [`CHANNEL_AREA_M2`]; from there it runs to the steepest one. Only neighbours before
/// the cell on `key` receive (lower, ties by index), so water never runs uphill and every path
/// ends at an outlet. Single-receiver routing on hillslopes cuts one-cell grooves along the
/// grid whose spacing is the cell size.
///
/// Per cell, in m²: positive on a channel cell, the hillslope water it gathers (its own cell
/// included), which each step passes down that step's channel receivers; negative on a
/// hillslope cell, minus its whole drainage area. See [`area_from_water`].
pub(crate) fn hillslope_water(key: &[f32], w: usize, hh: usize, mpp: f32) -> Vec<f32> {
    hillslope_water_with(key, w, hh, mpp, CHANNEL_AREA_M2, None)
}

/// [`hillslope_water`] with the drainage area (m²) at which water gathers into a channel.
///
/// Cells are visited upstream first (descending `key`, ties by descending index) and each pulls
/// its water from the neighbours above it in that same order, so the sums are the same to the
/// bit as pushing each cell's water down in a sweep over the sorted cells (asserted by a test
/// against that sweep). Everything but the sums depends on `key` alone and runs in parallel:
/// the sort (as integers), each cell's spreading weights (`powf`, most of the cost) and its
/// steepest lower neighbour. Only the sums run in one thread, in batches whose inflow weights
/// are computed in parallel just before.
///
/// With `jitter`, `key` holds the routing surface at its points, and slopes run between them.
pub(crate) fn hillslope_water_with(
    key: &[f32],
    w: usize,
    hh: usize,
    mpp: f32,
    channel_area: f32,
    jitter: Option<&Jitter>,
) -> Vec<f32> {
    let n = w * hh;
    let cell_area = mpp * mpp;
    let diag = mpp * std::f32::consts::SQRT_2;
    // Length (m) of the edge from cell `i` to its neighbour `j` (direction `k`).
    let length = |i: usize, j: usize, k: usize| -> f32 {
        match jitter {
            Some(g) => mpp * g.len(i, j),
            None if k >= 4 => diag,
            None => mpp,
        }
    };
    // `j` comes before `i` on the routing surface: lower, ties by index.
    let before = |j: usize, i: usize| key[j] < key[i] || (key[j] == key[i] && j < i);
    // The neighbours of a cell on the map, with their direction.
    let around = |i: usize| {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        NB.iter().enumerate().filter_map(move |(k, (dx, dy))| {
            let (nx, ny) = (x + dx, y + dy);
            (nx >= 0 && ny >= 0 && nx < w as i64 && ny < hh as i64)
                .then(|| (k, ny as usize * w + nx as usize))
        })
    };
    // The spreading weight of the edge from cell `i` to its neighbour `j` (direction `k`).
    let weight = |i: usize, j: usize, k: usize| -> f32 {
        let contour = if k >= 4 { MFD_DIAGONAL } else { 1.0 };
        let s = (key[i] - key[j]) / length(i, j, k);
        if s > 0.0 {
            contour * s.powf(MFD_EXPONENT)
        } else {
            0.0
        }
    };
    // Upstream first: descending key, ties by descending index (the reverse of `before`),
    // sorted as integers (the f32 bits mapped so integer order is numeric order). −0 is
    // counted as +0, as `before` counts them equal: ordered apart, a −0 cell beside a +0 cell
    // would hand its water to a cell already done.
    let order: Vec<u32> = {
        let mut ks: Vec<u64> = key
            .par_iter()
            .enumerate()
            .map(|(i, &v)| {
                let b = (v + 0.0).to_bits();
                let o = if b & 0x8000_0000 != 0 {
                    !b
                } else {
                    b | 0x8000_0000
                };
                ((o as u64) << 32) | i as u64
            })
            .collect();
        ks.par_sort_unstable_by(|a, b| b.cmp(a));
        ks.par_iter().map(|&k| k as u32).collect()
    };
    // Per cell: the sum of its spreading weights (used while it is a hillslope cell) and the
    // direction of its steepest lower neighbour (`NO_RECEIVER` if none), as the sweep found
    // them. Kept in two narrow arrays: five bytes a cell.
    let (sums, best_dir): (Vec<f32>, Vec<u8>) = (0..n)
        .into_par_iter()
        .map(|i| {
            let mut sum = 0.0f32;
            let mut best = NO_RECEIVER;
            let mut best_s = f32::NEG_INFINITY;
            for (k, j) in around(i).filter(|&(_, j)| before(j, i)) {
                let s = (key[i] - key[j]) / length(i, j, k);
                if s > best_s {
                    best_s = s;
                    best = k as u8;
                }
                if s > 0.0 {
                    sum += weight(i, j, k);
                }
            }
            (sum, best)
        })
        .unzip();
    let mut total = vec![cell_area; n];
    let mut out = vec![0.0f32; n];
    const BATCH: usize = 1 << 18;
    let mut inflow: Vec<Inflow> = Vec::with_capacity(BATCH.min(n));
    for batch in order.chunks(BATCH) {
        // The neighbours above each cell, in the order the sweep reaches them, with the
        // weight each gives it.
        batch
            .par_iter()
            .map(|&i| {
                let i = i as usize;
                let mut f = Inflow {
                    from: [0; 8],
                    weight: [0.0; 8],
                    dir: [0; 8],
                    count: 0,
                };
                for (k, j) in around(i).filter(|&(_, j)| before(i, j)) {
                    let mut p = f.count as usize;
                    // Insertion sort, descending key then descending index.
                    while p > 0 && before(f.from[p - 1] as usize, j) {
                        f.from[p] = f.from[p - 1];
                        f.weight[p] = f.weight[p - 1];
                        f.dir[p] = f.dir[p - 1];
                        p -= 1;
                    }
                    f.from[p] = j as u32;
                    f.weight[p] = weight(j, i, OPPOSITE[k]);
                    f.dir[p] = OPPOSITE[k] as u8;
                    f.count += 1;
                }
                f
            })
            .collect_into_vec(&mut inflow);
        for (&i, f) in batch.iter().zip(&inflow) {
            let i = i as usize;
            let (mut t, mut gathered) = (cell_area, cell_area);
            for p in 0..f.count as usize {
                let (j, wt) = (f.from[p] as usize, f.weight[p]);
                let a = total[j];
                let channel = a >= channel_area;
                let sum = sums[j];
                if !channel && sum > 0.0 {
                    if wt > 0.0 {
                        let q = a * wt / sum;
                        t += q;
                        gathered += q;
                    }
                } else if best_dir[j] == f.dir[p] {
                    t += a;
                    if !channel {
                        gathered += a;
                    }
                }
            }
            total[i] = t;
            out[i] = if t >= channel_area { gathered } else { -t };
        }
    }
    out
}

/// The neighbours above a cell in [`hillslope_water_with`], the weight each gives it and the
/// direction from each to the cell.
struct Inflow {
    from: [u32; 8],
    weight: [f32; 8],
    dir: [u8; 8],
    count: u8,
}

/// A cell with no neighbour below it in [`hillslope_water_with`] (an outlet).
const NO_RECEIVER: u8 = u8::MAX;

/// Index into `NB` of the opposite direction.
const OPPOSITE: [usize; 8] = [1, 0, 3, 2, 7, 6, 5, 4];

/// Drainage area (m²) of a step: the channel cells' hillslope water ([`hillslope_water`])
/// summed down this step's receivers `rcv` in stack `order`, plus each hillslope cell's own
/// area. Mirrored on the GPU by fluvial_rcv (initial sums) and fluvial_hill.
pub(crate) fn area_from_water(water: &[f32], rcv: &[u32], order: &[u32], area: &mut [f32]) {
    area.iter_mut()
        .zip(water)
        .for_each(|(a, &v)| *a = v.max(0.0));
    for &i in order.iter().rev() {
        let r = rcv[i as usize] as usize;
        if r != i as usize {
            area[r] += area[i as usize];
        }
    }
    area.iter_mut()
        .zip(water)
        .for_each(|(a, &v)| *a += (-v).max(0.0));
}

/// Topological order: every cell appears after its receiver (Braun & Willett's stack).
pub(crate) fn stack(rcv: &[u32]) -> Vec<u32> {
    stack_segments(rcv).0
}

/// The stack plus the range of each root's tree in it. Trees are disjoint, so they can be
/// solved in parallel.
pub(crate) fn stack_segments(rcv: &[u32]) -> (Vec<u32>, Vec<(usize, usize)>) {
    let n = rcv.len();
    // CSR donor lists.
    let mut count = vec![0u32; n + 1];
    for (i, &r) in rcv.iter().enumerate() {
        if r as usize != i {
            count[r as usize + 1] += 1;
        }
    }
    for i in 0..n {
        count[i + 1] += count[i];
    }
    let mut fill = count.clone();
    let mut donors = vec![0u32; n];
    for (i, &r) in rcv.iter().enumerate() {
        if r as usize != i {
            donors[fill[r as usize] as usize] = i as u32;
            fill[r as usize] += 1;
        }
    }
    let mut order = Vec::with_capacity(n);
    let mut segments = Vec::new();
    let mut todo: Vec<u32> = Vec::new();
    for (i, &r) in rcv.iter().enumerate() {
        if r as usize == i {
            let start = order.len();
            todo.push(i as u32);
            while let Some(c) = todo.pop() {
                order.push(c);
                let (a, b) = (count[c as usize] as usize, count[c as usize + 1] as usize);
                todo.extend_from_slice(&donors[a..b]);
            }
            segments.push((start, order.len()));
        }
    }
    (order, segments)
}

/// A raw pointer that may be shared across threads. Used to write disjoint drainage trees of
/// one array from parallel tasks; every caller must guarantee the index sets never overlap.
#[derive(Clone, Copy)]
struct SharedMut<T>(*mut T);
unsafe impl<T> Sync for SharedMut<T> {}
unsafe impl<T> Send for SharedMut<T> {}
impl<T> SharedMut<T> {
    /// # Safety
    /// `i` must be in bounds and no other thread may touch index `i` at the same time.
    unsafe fn at(self, i: usize) -> &'static mut T {
        unsafe { &mut *self.0.add(i) }
    }
}

/// Steps between refreshes of the routing surface (Priority-Flood is serial and costs more
/// than a step of the rest).
pub const ROUTE_EVERY: u32 = 16;

/// A hollow whose lowest way out is over the map edge drains off the map to its floor once the
/// edge stands this far above it (more than the routing surface's low relief).
pub const EDGE_SPILL_M: f32 = 12.0;

/// Talus steps per erosion step. The cut of one step can leave walls far steeper than the
/// scree angle (one-cell gorge walls, which the grid holds along its axes); a single step of
/// the isotropic talus relaxation leaves most of them standing.
pub const TALUS_SUBSTEPS: u32 = 4;

pub struct FluvialParams {
    /// Incision coefficient K (m^(1−2m)/yr).
    pub k: f32,
    /// Drainage-area exponent m (n = 1).
    pub m: f32,
    /// Hillslope diffusivity D (m²/yr).
    pub diffusion: f32,
    /// Angle of repose for talus relaxation (degrees); 0 disables.
    pub talus_deg: f32,
    /// Share of eroded rock that is deposited in the channel below when the gradient drops
    /// (0 = detachment-limited).
    pub deposition: f32,
    /// Uplift (m/yr); keeps relief alive over long ages.
    pub uplift: f32,
    /// The node's seed: which way the gullies wander (receiver draw and drainage noise).
    pub seed: u32,
}

pub struct FluvialResult {
    pub height: Vec<f32>,
    /// Drainage area (m²).
    pub area: Vec<f32>,
    /// Cumulative lowering (m).
    pub wear: Vec<f32>,
    /// Cumulative raising from deposition and diffusion (m).
    pub deposit: Vec<f32>,
}

/// Run `steps` iterations covering `years` of time.
pub fn fluvial(
    src: &Field,
    p: &FluvialParams,
    years: f32,
    steps: u32,
    hardness: Option<&Field>,
    tick: impl FnMut() -> Result<(), CookError>,
) -> Result<FluvialResult, CookError> {
    fluvial_with(
        src,
        p,
        years,
        steps,
        hardness,
        &FluvialExtra::default(),
        tick,
    )
}

/// What Landscape Erosion and Surface Erosion set beyond [`FluvialParams`]. The default is
/// Erosion's: uniform uplift from `FluvialParams::uplift` and [`CHANNEL_AREA_M2`].
pub struct FluvialExtra<'a> {
    /// Uplift of every cell (m/yr), in place of the uniform `FluvialParams::uplift`.
    pub uplift: Option<&'a [f32]>,
    /// Drainage area (m²) at which hillslope water gathers into a channel.
    pub channel_area: f32,
    /// How the map edge behaves.
    pub edge: EdgeMode,
    /// Closed hollows fill with the sediment their water brings in ([`fill_hollows`]).
    pub fill_hollows: bool,
    /// The heights stand at these points, not at the cell centres: water is routed and slopes
    /// and distances are measured between them ([`receivers_jittered`]).
    pub jitter: Option<&'a Jitter>,
    /// Each cell's talus repose drop (from `thermal::repose_per_cell`), in place of the scree
    /// angle everywhere; used only with a hardness.
    pub repose: Option<&'a [f32]>,
}

impl Default for FluvialExtra<'_> {
    fn default() -> Self {
        FluvialExtra {
            uplift: None,
            channel_area: CHANNEL_AREA_M2,
            edge: EdgeMode::Fixed,
            fill_hollows: false,
            jitter: None,
            repose: None,
        }
    }
}

/// Rise (m) per cell across a filled hollow, towards its spill point, so water crossing it
/// always has a way out. Larger than f32 resolves at any terrain height up to 8 km.
pub const HOLLOW_FILL_RISE_M: f32 = 1.0e-3;

/// Fills every closed hollow of `h` (on `like`'s grid) with sediment as a graded valley floor
/// that falls towards its spill point at a real grade (`flow::graded_fill`; swells seeded by
/// world position and `seed`), adds what it lays down to `deposit` and returns which cells it
/// buried deeper than the routing's low relief (`flow::RELIEF_M`).
///
/// The solve is detachment-limited: what it removes leaves the map, and the breached routing
/// leads a hollow's water through it along its lowest course out, so nothing fills the hollow
/// but uplift. Where the floor rises slower than its sill is cut (the low ground of a stretched
/// uplift guide does not rise at all) a hollow is carried for ever, hundreds of metres deep. A
/// real lake traps the sediment of its catchment until it is full and its river runs over the
/// fill; over the hundreds of thousands of years Landscape Erosion runs, it is taken as full.
pub(crate) fn fill_hollows(
    h: &mut Vec<f32>,
    like: &Field,
    deposit: &mut [f32],
    seed: u32,
) -> Vec<bool> {
    let (filled, _) = crate::simulate::flow::graded_fill(
        &Field {
            w: like.w,
            h: like.h,
            extent: like.extent,
            data: h.clone(),
        },
        HOLLOW_FILL_RISE_M,
        seed,
    );
    let mut buried = vec![false; h.len()];
    for (((d, b), &before), &after) in deposit
        .iter_mut()
        .zip(&mut buried)
        .zip(h.iter())
        .zip(&filled)
    {
        *d += after - before;
        *b = after - before > crate::simulate::flow::RELIEF_M;
    }
    *h = filled;
    buried
}

/// What the map edge does while the land erodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeMode {
    /// Every border cell is an outlet that rises only with the uplift it is given; a hollow
    /// spilling over the edge cuts its sill down (Erosion's edge).
    Fixed,
    /// Every border cell is an outlet that rises with its uplift and is cut, like any channel,
    /// towards its starting height one cell beyond the map (the base level outside).
    Lowered,
    /// Water leaves only where the catchments draining off the map are large (see
    /// [`OUTLET_AREA_M2`]); those outlets are cut towards their starting height as in
    /// `Lowered`, and the rest of the border rises and erodes as the interior does.
    Outlets,
}

/// Catchment (m²) over which water leaving the map in [`EdgeMode::Outlets`] keeps an outlet.
/// Smaller streams at the edge join their neighbours inside the map, as they would beyond it.
pub const OUTLET_AREA_M2: f32 = 2.0e5;

/// Longest stretch of border (m) in [`EdgeMode::Outlets`] without an outlet, where a stream
/// (a catchment of at least the channel area) reaches it: water running along the border to a
/// far outlet ruled straight channels down the side of the map. Short enough that a stream
/// joins its neighbour within a few hundred metres, long enough that the edge is not cut down
/// all along as a lowered edge is.
pub const OUTLET_SPACING_M: f32 = 600.0;

/// [`fluvial`] with the settings of [`FluvialExtra`].
pub fn fluvial_with(
    src: &Field,
    p: &FluvialParams,
    years: f32,
    steps: u32,
    hardness: Option<&Field>,
    extra: &FluvialExtra,
    mut tick: impl FnMut() -> Result<(), CookError>,
) -> Result<FluvialResult, CookError> {
    let uplift_at = |i: usize| extra.uplift.map_or(p.uplift, |u| u[i]);
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.cell_m();
    let cell_area = mpp * mpp;
    let mut h = src.data.clone();
    let mut wear = vec![0.0f32; n];
    let mut deposit = vec![0.0f32; n];
    let mut area = vec![cell_area; n];
    let dt = years / steps.max(1) as f32;
    let hard: Vec<f32> = match hardness {
        Some(m) => m.data.iter().map(|v| (1.0 - v).clamp(0.0, 1.0)).collect(),
        None => vec![1.0; n],
    };
    let tan_talus = p.talus_deg.to_radians().tan();
    let talus_rad = if p.talus_deg > 0.0 {
        p.talus_deg.to_radians()
    } else {
        1.2
    };
    let mut sed = vec![0.0f32; n];
    // Water leaves closed hollows: routing runs over the breached surface (the real ground,
    // with each hollow draining along the lowest course out over its rim and flats draining
    // along natural courses), so all of a basin's water reaches its outlet and the outlet is
    // cut down over time while the slopes inside the basin are eroded like any other, instead
    // of every hollow becoming a lake with nothing flowing out or a lid under which nothing is
    // cut. The surface is refreshed every few steps; between refreshes its offset from the
    // ground (`lake`) is carried along and the refreshed surface (`key`) orders the receivers.
    let mut lake = vec![0.0f32; n];
    let mut key = vec![0.0f32; n];
    let mut water = vec![0.0f32; n];
    // Outlets added for their spacing ([`OUTLET_SPACING_M`]): water leaves there freely.
    let mut free = vec![false; n];
    let mut noise = crate::simulate::flow::DrainageNoise::new_at(
        src.w,
        src.h,
        src.extent,
        crate::simulate::flow::drainage_seed(p.seed),
        extra.jitter,
    );
    for step in 0..steps {
        tick()?;
        if step % ROUTE_EVERY == 0 {
            // Hollows are filled before the water is routed, so the solve and the routing see
            // the same ground: no cell lies under still water the incision cannot reach.
            if extra.fill_hollows {
                let floor = fill_hollows(&mut h, src, &mut deposit, p.seed);
                noise.calm(&floor);
            }
            let ground = Field {
                w: src.w,
                h: src.h,
                extent: src.extent,
                data: h.clone(),
            };
            let route = match extra.edge {
                EdgeMode::Outlets => {
                    let (route, _, spaced) = crate::simulate::flow::breached_surface_outlets(
                        &ground,
                        &noise,
                        OUTLET_AREA_M2 / cell_area,
                        (OUTLET_SPACING_M / mpp).round() as usize,
                        extra.channel_area / cell_area,
                        extra.jitter,
                    );
                    free = spaced;
                    route
                }
                EdgeMode::Fixed | EdgeMode::Lowered => {
                    crate::simulate::flow::breached_surface_with(&ground, &noise, extra.jitter)
                }
            };
            lake.iter_mut()
                .zip(route.data.iter().zip(&h))
                .for_each(|(l, (&f, &hh))| *l = f - hh);
            key = route.data;
            water = hillslope_water_with(&key, w, hh, mpp, extra.channel_area, extra.jitter);
        }
        let routed: Vec<f32> = h.iter().zip(&lake).map(|(&v, &l)| v + l).collect();
        let scatter = Scatter::new(src.extent, mpp, step, p.seed);
        let (rcv, dist) = match extra.jitter {
            Some(g) => receivers_jittered(&routed, &key, w, hh, mpp, scatter, g),
            None => receivers_ordered(&routed, &key, w, hh, mpp, scatter),
        };
        let (order, segments) = stack_segments(&rcv);
        // Drainage area: hillslope water spread, channel water down the receivers.
        area_from_water(&water, &rcv, &order, &mut area);
        // Implicit incision along the stack, receivers first. With deposition, part of what a
        // cell removes is handed to its receiver as sediment and dropped where capacity falls.
        let before = h.clone();
        sed.iter_mut().for_each(|s| *s = 0.0);
        // Each root's tree is independent of every other tree, so the trees are solved in
        // parallel. Within a tree the order is receivers first.
        let hp = SharedMut(h.as_mut_ptr());
        let sp = SharedMut(sed.as_mut_ptr());
        let dp = SharedMut(deposit.as_mut_ptr());
        segments.par_iter().for_each(|&(a, b)| {
            for &i in &order[a..b] {
                let i = i as usize;
                let r = rcv[i] as usize;
                // SAFETY: `i` and `r` belong to this tree only; trees never share a cell, and
                // `i != r` below so no two references alias.
                if r == i {
                    // An outlet on the map edge. Where a hollow spills over the edge, the edge
                    // cell is its sill, and the land beyond is taken to fall to the hollow's
                    // floor (the height the breached surface gives the course there): the sill
                    // is cut down by the hollow's water as an inside sill is. Without this the
                    // edge would hold every such hollow at its spill height for ever.
                    let (x, y) = (i % w, i / w);
                    let edge = x == 0 || y == 0 || x == w - 1 || y == hh - 1;
                    let up = before[i] + uplift_at(i) * dt;
                    let f = p.k * hard[i] * area[i].powf(p.m) * dt / mpp;
                    let new = match extra.edge {
                        EdgeMode::Fixed if edge && before[i] - key[i] > EDGE_SPILL_M => {
                            (up + f * key[i]) / (1.0 + f)
                        }
                        EdgeMode::Fixed => up,
                        // The water runs on off the map to the base level: the ground there
                        // stays at the height the map's edge started at, or lower where a
                        // hollow spills over the edge (as for a fixed edge).
                        // A stream leaving where no large catchment does: the land beyond rises
                        // with the map, so the bed beyond is taken level with the edge cell and
                        // the water leaves without cutting it below. Cut to the base level, or
                        // on at the slope the stream reaches the edge with, these outlets
                        // lowered the edge band by 114 m and 84 m in `landscape_edges`.
                        EdgeMode::Outlets if edge && free[i] => {
                            let mut base = before[i];
                            if before[i] - key[i] > EDGE_SPILL_M {
                                base = base.min(key[i]);
                            }
                            (up + f * base) / (1.0 + f)
                        }
                        EdgeMode::Lowered | EdgeMode::Outlets if edge => {
                            let mut base = src.data[i].min(before[i]);
                            if before[i] - key[i] > EDGE_SPILL_M {
                                base = base.min(key[i]);
                            }
                            (up + f * base) / (1.0 + f)
                        }
                        EdgeMode::Lowered | EdgeMode::Outlets => up,
                    };
                    unsafe { *hp.at(i) = new };
                    continue;
                }
                let (hi, hr, si, sr, di) =
                    unsafe { (hp.at(i), hp.at(r), sp.at(i), sp.at(r), dp.at(i)) };
                // Stream power acts in channels. On free faces steeper than the scree angle
                // rockfall takes over, so incision rolls off there (this also stops D8 routing
                // scoring every cliff with parallel rills).
                let face = ((before[i] - before[r]) / dist[i]).atan();
                // A real channel keeps cutting through a steep rim (a gorge, a waterfall); only
                // hillslope cells with little water give up on free faces.
                let channel = smoothstep(20.0, 200.0, area[i] / cell_area);
                let roll =
                    1.0 - (1.0 - channel) * smoothstep(talus_rad + 0.09, talus_rad + 0.44, face);
                let f = p.k * hard[i] * roll * area[i].powf(p.m) * dt / dist[i];
                // In a hollow the receiver can stand higher than the cell (the course climbs
                // to the outlet): the water is still and nothing is cut, but sediment still
                // passes through.
                let target = hr.min(before[i]);
                let new = (before[i] + uplift_at(i) * dt + f * target) / (1.0 + f);
                let removed = (before[i] - new).max(0.0);
                *hi = new.max(target);
                // Sediment: receive from donors (accumulated in `sed`), carry on to the receiver.
                let carry = (*si + removed) * p.deposition;
                // Capacity falls where the slope to the receiver is gentle: drop a share.
                let slope = ((*hi - target) / dist[i]).max(0.0);
                let drop = carry * (1.0 - (slope / 0.08).min(1.0));
                *hi += drop * 0.25;
                *di += drop * 0.25;
                *sr += carry - drop;
            }
        });
        // The incision a cell's water makes is spread over its footprint: see `spread`.
        h = spread(&before, &h, w, hh);
        for i in 0..n {
            let d = before[i] - h[i];
            if d > 0.0 {
                wear[i] += d;
            }
        }
        // Hillslope diffusion: explicit, sub-stepped for stability.
        if p.diffusion > 0.0 {
            let c_total = p.diffusion * dt / cell_area;
            // Explicit 2-D diffusion is stable for c <= 0.25 per sub-step; never cap the
            // sub-step count or fine grids (small cells, large c_total) blow up to NaN.
            let sub = (c_total / 0.2).ceil().clamp(1.0, 400.0) as u32;
            let c = c_total / sub as f32;
            for _ in 0..sub {
                let prev = h.clone();
                h.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                    for (x, v) in row.iter_mut().enumerate() {
                        let at = |xx: i64, yy: i64| -> f32 {
                            let xx = xx.clamp(0, w as i64 - 1) as usize;
                            let yy = yy.clamp(0, hh as i64 - 1) as usize;
                            prev[yy * w + xx]
                        };
                        let (xi, yi) = (x as i64, y as i64);
                        *v = prev[y * w + x] + c * laplacian9(at, xi, yi);
                    }
                });
                for i in 0..n {
                    let d = h[i] - prev[i];
                    if d > 0.0 {
                        deposit[i] += d;
                    } else {
                        wear[i] -= d;
                    }
                }
            }
        }
        // Talus relaxation, each cell at its own repose drop where hardness sets it.
        let talus = match extra.repose.filter(|_| hardness.is_some()) {
            Some(r) => Talus::PerCell(r),
            None => Talus::Uniform(tan_talus * mpp),
        };
        if p.talus_deg > 0.0 {
            for _ in 0..TALUS_SUBSTEPS {
                let f = Field {
                    w: src.w,
                    h: src.h,
                    extent: src.extent,
                    data: h,
                };
                let out = thermal_step_with(&f, talus, 0.5, hardness);
                for i in 0..n {
                    let d = out.data[i] - f.data[i];
                    if d > 0.0 {
                        deposit[i] += d;
                    } else {
                        wear[i] -= d;
                    }
                }
                h = out.data;
            }
        }
    }
    // The steps since the last refresh can leave small hollows: filled as on a refresh.
    if extra.fill_hollows && steps > 0 {
        fill_hollows(&mut h, src, &mut deposit, p.seed);
    }
    Ok(FluvialResult {
        height: h,
        area,
        wear,
        deposit,
    })
}

/// Erosion's Wear map: 1 at this many metres of ground cut away.
pub const EROSION_WEAR_FULL_M: f32 = 200.0;
/// Erosion's Deposit map: 1 at this many metres of sediment laid down.
pub const EROSION_DEPOSIT_FULL_M: f32 = 50.0;

node!(
    Erosion,
    NodeSchema::new(
        "erosion",
        "Erosion",
        "Simulate",
        "Rivers cut valleys and the slopes between them soften: the main way to make terrain look real. Its maps are in fixed units: Flow runs from a hillside's own water (1000 m² draining through) to a big river (100 km²), Wear is 1 at 200 m cut away and Deposit 1 at 50 m laid down."
    )
    .beginner()
    .synonyms(&[
        "rivers",
        "valleys",
        "fluvial",
        "stream power",
        "incision",
        "erode",
        "weather",
        "realistic",
        "gullies"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("hardness", DataKind::Mask))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("flow", DataKind::Mask))
    .output(PinSchema::new("wear", DataKind::Mask).change())
    .output(PinSchema::new("deposit", DataKind::Mask).change())
    .param(ParamSchema::float(
        "age",
        "Age",
        "How long the rivers have been cutting. Real valleys take tens of thousands of years.",
        Unit::Years,
        0.0,
        2_000_000.0,
        100_000.0
    ).key())
    .param(ParamSchema::float(
        "strength",
        "River cutting",
        "How easily running water cuts rock (0.5 is average rock).",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ).key())
    .param(ParamSchema::float(
        "smoothing",
        "Slope softening",
        "How fast soil creeps downhill and rounds the ridges (0 keeps ridges sharp).",
        Unit::Ratio,
        0.0,
        1.0,
        0.3
    ).key())
    .param(ParamSchema::float(
        "talus",
        "Scree angle",
        "Slopes steeper than this crumble into scree. 0 turns it off.",
        Unit::Degrees,
        0.0,
        89.0,
        38.0
    ))
    .param(ParamSchema::float(
        "deposition",
        "Deposition",
        "How much of the loosened rock settles in the valley floors instead of washing away.",
        Unit::Ratio,
        0.0,
        1.0,
        0.4
    ))
    .param(ParamSchema::float(
        "detail",
        "Detail",
        "How finely the age is divided: more gives finer channels and takes longer.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Changes which way the small gullies wander, without changing how much the land wears down.",
        ROUTING_DEFAULT_SEED
    ))
    .param(ParamSchema::float(
        "hard_steepen",
        "Hard rock steepening",
        "How much steeper than the Scree angle hard rock stands: fully hard rock up to this many degrees steeper (85° at most), softer rock in between, so hard layers keep their cliffs. Needs a hardness input. 0 = hardness only slows the wear.",
        Unit::Degrees,
        0.0,
        60.0,
        0.0
    ))
    .reach(100000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let hardness = opt_field(inputs, 1).map(|m| (**m).clone());
        let repose = repose_per_cell(
            p_f32(p, "talus"),
            p_f32(p, "hard_steepen"),
            src.cell_m(),
            hardness.as_ref(),
        );
        let age = p_f32(p, "age");
        let steps = (20.0 + 100.0 * p_f32(p, "detail")).round() as u32;
        // K scaled so strength 0.5 at m = 0.5 carves a few hundred metres over 100 k years
        // in a 1 km² catchment, which matches published rates of 1e-6..1e-4 m^0/yr.
        let params = FluvialParams {
            k: p_f32(p, "strength") * 4e-5,
            m: 0.5,
            diffusion: p_f32(p, "smoothing") * 0.05,
            talus_deg: p_f32(p, "talus"),
            deposition: p_f32(p, "deposition"),
            uplift: 0.0,
            seed: p_seed_or(p, "seed", ROUTING_DEFAULT_SEED),
        };
        let steps = if age > 0.0 { steps } else { 0 };
        let hard = hardness.as_ref();
        let r = match crate::gpu::erosion(ctx, src, &params, age, steps, hard, repose.as_deref())
        {
            Some(r) => r,
            None => {
                // No GPU, GPU refused (e.g. buffer too large) or cancelled: CPU reference.
                ctx.cancel.check()?;
                let extra = FluvialExtra {
                    repose: repose.as_deref(),
                    ..FluvialExtra::default()
                };
                fluvial_with(src, &params, age, steps, hard, &extra, || {
                    ctx.cancel.check()
                })?
            }
        };
        let height_out = Field {
            w: ctx.w,
            h: ctx.h,
            extent: ctx.extent,
            data: r.height,
        };
        let map = |v: &[f32], s: MapScale| mask(data_map(ctx.w, ctx.h, ctx.extent, v, s));
        Ok(vec![
            height(height_out),
            map(&r.area, DRAINAGE),
            map(&r.wear, MapScale::Linear { full: EROSION_WEAR_FULL_M }),
            map(&r.deposit, MapScale::Linear { full: EROSION_DEPOSIT_FULL_M }),
        ])
    }
);

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn stack_puts_receivers_before_donors() {
        // 1-D chain 3 -> 2 -> 1 -> 0 (0 is base level).
        let rcv = vec![0u32, 0, 1, 2];
        let s = stack(&rcv);
        assert_eq!(s, vec![0, 1, 2, 3]);
    }

    #[test]
    fn flow_on_a_plane_heads_down_the_true_slope() {
        // A plane falling towards 30° from the x axis. Steepest descent sends every cell to the
        // same neighbour (45° here); the drawn receivers must average to the true heading.
        let (w, h, mpp) = (96usize, 96usize, 10.0f32);
        let a = 30f32.to_radians();
        let hgt: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                1000.0 - 0.3 * mpp * (x * a.cos() + y * a.sin())
            })
            .collect();
        let scatter = Scatter::new(Extent::square(960.0), mpp, 5, 1);
        let (rcv, _) = receivers_ordered(&hgt, &hgt, w, h, mpp, scatter);
        let (mut sx, mut sy) = (0.0f64, 0.0f64);
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let r = rcv[y * w + x] as usize;
                sx += (r % w) as f64 - x as f64;
                sy += (r / w) as f64 - y as f64;
            }
        }
        let heading = sy.atan2(sx).to_degrees();
        assert!((heading - 30.0).abs() < 1.5, "mean heading {heading:.1}°");
        // Deterministic for a step, different from step to step.
        assert_eq!(rcv, receivers_ordered(&hgt, &hgt, w, h, mpp, scatter).0);
        let other = Scatter::new(Extent::square(960.0), mpp, 6, 1);
        assert_ne!(rcv, receivers_ordered(&hgt, &hgt, w, h, mpp, other).0);
    }

    #[test]
    fn flow_between_jittered_points_heads_down_the_true_slope() {
        let (w, h, mpp) = (96usize, 96usize, 10.0f32);
        let e = Extent::square(960.0);
        let jit = Jitter::new(w as u32, h as u32, e, 1);
        for deg in [4.0f32, 30.0] {
            let a = deg.to_radians();
            let hgt: Vec<f32> = (0..w * h)
                .map(|i| {
                    let p = jit.pos(i);
                    1000.0 - 0.3 * mpp * (p[0] * a.cos() + p[1] * a.sin())
                })
                .collect();
            // Paths followed from the left edge over many steps' draws: their mean heading.
            let (mut sx, mut sy) = (0.0f64, 0.0f64);
            for step in 0..20 {
                let scatter = Scatter::new(e, mpp, step, 1);
                let (rcv, _) = receivers_jittered(&hgt, &hgt, w, h, mpp, scatter, &jit);
                for y0 in (6..h / 2).step_by(2) {
                    let mut i = y0 * w + 2;
                    let start = jit.pos(i);
                    for _ in 0..50 {
                        i = rcv[i] as usize;
                    }
                    let end = jit.pos(i);
                    sx += (end[0] - start[0]) as f64;
                    sy += (end[1] - start[1]) as f64;
                }
            }
            let heading = sy.atan2(sx).to_degrees();
            eprintln!("fall line {deg}°: mean heading {heading:.2}°");
            assert!(
                (heading - deg as f64).abs() < 1.0,
                "mean heading {heading:.1}°"
            );
        }
    }

    #[test]
    fn the_default_seed_draws_the_streams_erosion_drew_before_it_had_a_seed() {
        // The constants and step formula Erosion used before it had a seed parameter.
        let (e, mpp) = (Extent::square(960.0), 10.0);
        for step in [0u32, 1, 7, 119] {
            let old = SCATTER_SEED.wrapping_add(step.wrapping_mul(0x9e37_79b9));
            assert_eq!(Scatter::new(e, mpp, step, ROUTING_DEFAULT_SEED).seed, old);
            assert_ne!(Scatter::new(e, mpp, step, 2).seed, old);
        }
        assert_eq!(
            crate::simulate::flow::drainage_seed(ROUTING_DEFAULT_SEED),
            crate::simulate::flow::DRAINAGE_SEED
        );
        // A project saved before the seed existed has no `seed`: it cooks as the default.
        assert_eq!(
            p_seed_or(&Params::new(), "seed", ROUTING_DEFAULT_SEED),
            ROUTING_DEFAULT_SEED
        );
    }

    #[test]
    fn the_seed_moves_the_gullies_but_not_how_much_the_land_wears_down() {
        let e = Extent::square(3000.0);
        let f = crate::noise::Fractal {
            octaves: 5,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 9,
        };
        let src = Field::from_fn(96, 96, e, |x, y| {
            300.0 * f.fbm(x as f32 / 30.0, y as f32 / 30.0) + 4.0 * y as f32
        });
        let run = |seed| {
            let p = FluvialParams {
                k: 4e-5,
                m: 0.5,
                diffusion: 0.01,
                talus_deg: 38.0,
                deposition: 0.3,
                uplift: 0.0,
                seed,
            };
            fluvial(&src, &p, 100_000.0, 40, None, || Ok(())).unwrap()
        };
        let (a, b) = (run(1), run(2));
        assert_ne!(a.height, b.height, "another seed, other gullies");
        assert_eq!(b.height, run(2).height, "same seed, same terrain");
        let wear = |r: &FluvialResult| r.wear.iter().map(|&v| v as f64).sum::<f64>();
        let (wa, wb) = (wear(&a), wear(&b));
        assert!(
            (wa - wb).abs() < 0.05 * wa,
            "total wear {wa:.0} vs {wb:.0} m"
        );
    }

    #[test]
    fn spread_keeps_the_change_and_widens_a_one_cell_groove() {
        let (w, h) = (9usize, 9usize);
        let before = vec![100.0f32; w * h];
        let mut solved = before.clone();
        // A one-cell groove along x = 4, cut 4 m.
        for y in 0..h {
            solved[y * w + 4] -= 4.0;
        }
        let out = spread(&before, &solved, w, h);
        let cut = |v: &[f32]| v.iter().map(|&x| 100.0 - x).sum::<f32>();
        assert!((cut(&out) - cut(&solved)).abs() < 1e-3);
        let row = 4 * w;
        assert!((before[row + 4] - out[row + 4] - 2.0).abs() < 1e-5);
        assert!((before[row + 3] - out[row + 3] - 1.0).abs() < 1e-5);
        assert!((before[row + 5] - out[row + 5] - 1.0).abs() < 1e-5);
        assert_eq!(out[row + 2], 100.0);
    }

    /// 8-fold harmonic of the fine relief's gradient orientation: 0 when the grooves run every
    /// way, 1 when they all run along the grid axes and diagonals.
    fn grid_lock(f: &[f32], w: usize, h: usize) -> f64 {
        let blur = crate::util::gaussian_blur(
            &Field {
                w: w as u32,
                h: h as u32,
                extent: Extent::square(w as f32),
                data: f.to_vec(),
            },
            3.0,
        );
        let fine: Vec<f32> = f.iter().zip(&blur.data).map(|(a, b)| a - b).collect();
        let (mut s, mut s8) = (0.0f64, 0.0f64);
        for y in 4..h - 4 {
            for x in 4..w - 4 {
                let i = y * w + x;
                let gx = (fine[i + 1] - fine[i - 1]) as f64;
                let gy = (fine[i + w] - fine[i - w]) as f64;
                let m = gx * gx + gy * gy;
                s += m;
                s8 += m * (8.0 * gy.atan2(gx)).cos();
            }
        }
        s8 / s.max(1e-30)
    }

    #[test]
    fn erosion_grooves_are_not_locked_to_the_grid() {
        // A rough slope like the badlands Scene's, with no hillslope diffusion. Single-receiver
        // routing scored it with parallel grooves along the axes and diagonals.
        let e = Extent::square(512.0);
        let f = crate::noise::Fractal {
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 3,
        };
        let src = crate::util::from_world(
            &CookCtx {
                w: 128,
                h: 128,
                extent: e,
                cancel: &tir_core::CancelToken::new(),
                backend: None,
                project_dir: None,
            },
            |x, y| 60.0 * f.fbm(x / 300.0, y / 300.0) + 0.4 * (x * 0.8 + y * 0.6),
        );
        let p = FluvialParams {
            k: 4e-5,
            m: 0.5,
            diffusion: 0.0,
            talus_deg: 50.0,
            deposition: 0.1,
            uplift: 0.0,
            seed: 1,
        };
        let r = fluvial(&src, &p, 150_000.0, 120, None, || Ok(())).unwrap();
        let lock = grid_lock(&r.height, 128, 128);
        // Measured: 0.31 with steepest-descent receivers and no spreading, 0.19 now.
        assert!(lock < 0.24, "grid lock {lock:.3}");
    }

    /// Orientation of the fine relief (height minus a Gaussian blur of `sigma` cells) as the
    /// audit's metrics.py measures it, with gradient angles taken from `frame_deg`:
    /// (axis-lock: share of gradient energy within ±3° of 0° and 90° over the share a uniform
    /// spread gives, so 1 = isotropic; aniso: the 2θ harmonic, 0 isotropic and 1 combed;
    /// RMS of the fine relief), over the map less a margin of `m` cells.
    pub(crate) fn fine_orientation(
        f: &[f32],
        w: usize,
        h: usize,
        m: usize,
        sigma: f32,
        frame_deg: f64,
    ) -> [f64; 3] {
        let blur = crate::util::gaussian_blur(
            &Field {
                w: w as u32,
                h: h as u32,
                extent: Extent::square(w as f32),
                data: f.to_vec(),
            },
            sigma,
        );
        let fine: Vec<f32> = f.iter().zip(&blur.data).map(|(a, b)| a - b).collect();
        let (mut tot, mut axis, mut re, mut im, mut rms, mut cnt) =
            (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for y in m..h - m {
            for x in m..w - m {
                let i = y * w + x;
                let gx = 0.5 * (fine[i + 1] - fine[i - 1]) as f64;
                let gy = 0.5 * (fine[i + w] - fine[i - w]) as f64;
                let e = gx * gx + gy * gy;
                let th = (gy.atan2(gx).to_degrees() - frame_deg).rem_euclid(180.0);
                if th.rem_euclid(90.0).min(90.0 - th.rem_euclid(90.0)) < 3.0 {
                    axis += e;
                }
                tot += e;
                re += e * (2.0 * th.to_radians()).cos();
                im += e * (2.0 * th.to_radians()).sin();
                rms += (fine[i] as f64).powi(2);
                cnt += 1.0;
            }
        }
        [
            axis / tot.max(1e-30) / (12.0 / 180.0),
            (re * re + im * im).sqrt() / tot.max(1e-30),
            (rms / cnt).sqrt(),
        ]
    }

    #[test]
    fn a_tilted_plane_erodes_alike_whichever_way_it_faces() {
        // A rough plane tilted towards 0° and 45°: the same ground turned about its centre.
        // Erosion that does not depend on the grid cuts the same relief whichever way the
        // plane faces. Measured in the plane's own frame, gullies along the fall line lock the
        // gradient to the frame's axes; grid-locked erosion locks it harder when the frame is
        // the grid's (before: axis-lock 4.94 at 0° against 3.66 at 45°, relief 7.35 against
        // 7.82 m over the whole map; 4.57 against 1.72 and 7.99 against 9.25 m in its middle).
        let (n, mpp) = (160usize, 5.0f32);
        let c = n as f32 * mpp / 2.0;
        let run = |deg: f32, seed: u32| {
            let f = crate::noise::Fractal {
                octaves: 5,
                lacunarity: 2.0,
                gain: 0.5,
                seed,
            };
            let (s, co) = deg.to_radians().sin_cos();
            let src = Field::from_fn(
                n as u32,
                n as u32,
                Extent::square(n as f32 * mpp),
                |x, y| {
                    // Ground coordinates of the cell in the plane's own frame.
                    let (px, py) = (x as f32 * mpp - c, y as f32 * mpp - c);
                    let (u, v) = (px * co + py * s, -px * s + py * co);
                    400.0 - 0.45 * u + 25.0 * f.fbm(u / 220.0 + 3.1, v / 220.0 + 1.7)
                },
            );
            let p = FluvialParams {
                k: 4e-5,
                m: 0.5,
                diffusion: 0.005,
                talus_deg: 30.0,
                deposition: 0.3,
                uplift: 0.0,
                seed: 1,
            };
            fluvial(&src, &p, 120_000.0, 64, None, || Ok(()))
                .unwrap()
                .height
        };
        // The middle of the map only: the map's square edge drains the two differently.
        let (m, sigma) = (n / 4, 8.0);
        let at0 = fine_orientation(&run(0.0, 7), n, n, m, sigma, 0.0);
        let at45 = fine_orientation(&run(45.0, 7), n, n, m, sigma, 45.0);
        eprintln!("0°: {at0:.3?}, 45°: {at45:.3?}");
        let lock = at0[0] / at45[0];
        assert!(
            (1.0 / 1.25..=1.25).contains(&lock),
            "axis-lock {:.2} at 0° against {:.2} at 45°",
            at0[0],
            at45[0]
        );
        // Same relief whichever way it faces (in the plane's own frame), to within 17 %. With
        // the noise's off-axis gradients the 45° plane keeps 8–16 % more fine relief at seeds 7,
        // 8 and 9 (9.8 against 11.4 m here): what is left of the grid's own anisotropy in the
        // solve, which the earlier noise happened to keep under 10 %.
        assert!(
            (at0[2] - at45[2]).abs() < 0.17 * at0[2],
            "fine relief {:.2} m at 0°, {:.2} m at 45°",
            at0[2],
            at45[2]
        );
        assert!(
            (at0[1] - at45[1]).abs() < 0.08,
            "combing {:.3} at 0°, {:.3} at 45°",
            at0[1],
            at45[1]
        );
    }

    #[test]
    fn gullies_on_a_rough_cone_run_every_way() {
        // Water runs off a cone in every direction, so the gullies cut in it should too:
        // no more gradient along the grid axes than a uniform spread gives.
        let (n, mpp) = (160usize, 5.0f32);
        let f = crate::noise::Fractal {
            octaves: 5,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 11,
        };
        let c = n as f32 * mpp / 2.0;
        let src = Field::from_fn(
            n as u32,
            n as u32,
            Extent::square(n as f32 * mpp),
            |x, y| {
                let (px, py) = (x as f32 * mpp - c, y as f32 * mpp - c);
                400.0 - 0.45 * (px * px + py * py).sqrt() + 25.0 * f.fbm(px / 220.0, py / 220.0)
            },
        );
        let p = FluvialParams {
            k: 4e-5,
            m: 0.5,
            diffusion: 0.005,
            talus_deg: 30.0,
            deposition: 0.3,
            uplift: 0.0,
            seed: 1,
        };
        let r = fluvial(&src, &p, 120_000.0, 64, None, || Ok(())).unwrap();
        let [lock, _, rms] = fine_orientation(&r.height, n, n, 10, 8.0, 0.0);
        eprintln!("cone: axis-lock {lock:.3}, fine relief {rms:.2} m");
        assert!(lock <= 1.15, "axis-lock {lock:.3}");
    }

    #[test]
    fn rivers_cut_valleys_and_mass_only_moves_down() {
        let e = Extent::square(4000.0);
        let src = Field::from_fn(64, 64, e, |x, y| {
            let (fx, fy) = (x as f32 / 63.0 - 0.5, y as f32 / 63.0 - 0.5);
            1500.0 * (1.0 - (fx * fx + fy * fy).sqrt() * 1.6).max(0.0)
                + 30.0 * ((x * 7 + y * 13) % 11) as f32 / 11.0
        });
        let p = FluvialParams {
            k: 2e-5,
            m: 0.5,
            diffusion: 0.01,
            talus_deg: 38.0,
            deposition: 0.3,
            uplift: 0.0,
            seed: 1,
        };
        let r = fluvial(&src, &p, 100_000.0, 30, None, || Ok(())).unwrap();
        let before: f32 = src.data.iter().sum();
        let after: f32 = r.height.iter().sum();
        assert!(after < before, "erosion must lower the terrain");
        assert!(r.height.iter().all(|v| v.is_finite()));
        // Drainage area grows downhill: the centre peak drains one cell, the edge drains more.
        let cell = (4000.0f32 / 64.0).powi(2);
        assert!(r.area[32 * 64 + 32] < 3.0 * cell);
        let max_area = r.area.iter().cloned().fold(0.0f32, f32::max);
        assert!(max_area > 100.0 * cell, "max area {max_area}");
        assert!(r.wear.iter().any(|&v| v > 1.0));
    }
}

#[cfg(test)]
mod water_tests {
    use super::*;
    use tir_core::Extent;

    /// The sweep in sorted order that [`hillslope_water_with`] replaced: the reference its
    /// output must match to the bit.
    fn hillslope_water_sorted(key: &[f32], w: usize, hh: usize, mpp: f32) -> Vec<f32> {
        let n = w * hh;
        let cell_area = mpp * mpp;
        let diag = mpp * std::f32::consts::SQRT_2;
        let mut order: Vec<u32> = (0..n as u32).collect();
        order.par_sort_unstable_by(|&a, &b| {
            key[b as usize].total_cmp(&key[a as usize]).then(b.cmp(&a))
        });
        let mut total = vec![cell_area; n];
        let mut gathered = vec![cell_area; n];
        let mut out = vec![0.0f32; n];
        for &i in &order {
            let i = i as usize;
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let kc = key[i];
            let a = total[i];
            let channel = a >= CHANNEL_AREA_M2;
            out[i] = if channel { gathered[i] } else { -a };
            let mut wts = [0.0f32; 8];
            let mut nbs = [usize::MAX; 8];
            let mut sum = 0.0f32;
            let mut best = usize::MAX;
            let mut best_s = f32::NEG_INFINITY;
            for (k, (dx, dy)) in NB.iter().enumerate() {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= hh as i64 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if !(key[j] < kc || (key[j] == kc && j < i)) {
                    continue;
                }
                let (d, contour) = if k >= 4 {
                    (diag, MFD_DIAGONAL)
                } else {
                    (mpp, 1.0)
                };
                let s = (kc - key[j]) / d;
                if s > best_s {
                    best_s = s;
                    best = j;
                }
                if !channel && s > 0.0 {
                    wts[k] = contour * s.powf(MFD_EXPONENT);
                    nbs[k] = j;
                    sum += wts[k];
                }
            }
            if best == usize::MAX {
                continue;
            }
            if sum > 0.0 {
                for k in 0..8 {
                    if wts[k] > 0.0 {
                        let q = a * wts[k] / sum;
                        total[nbs[k]] += q;
                        gathered[nbs[k]] += q;
                    }
                }
            } else {
                total[best] += a;
                if !channel {
                    gathered[best] += a;
                }
            }
        }
        out
    }

    #[test]
    fn a_negative_zero_beside_a_zero_loses_no_water() {
        // Cell 1 at −0 stands "above" cell 0 at +0 (equal, higher index). Sorted by total
        // order −0 came after +0, so its water reached a cell already done and was lost.
        let key = [0.0f32, -0.0, 1.0];
        let out = hillslope_water(&key, 3, 1, 1.0);
        assert_eq!(out[0], -3.0, "the outlet drains all three cells: {out:?}");
    }

    #[test]
    fn hillslope_water_matches_the_sorted_sweep_to_the_bit() {
        // Rough ground with hollows and dead-flat patches (ties), drained and raw.
        let (n, mpp) = (160usize, 7.5f32);
        let f = crate::noise::Fractal {
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 5,
        };
        let src = Field::from_fn(
            n as u32,
            n as u32,
            Extent::square(n as f32 * mpp),
            |x, y| {
                let v = 120.0 * f.fbm(x as f32 / 40.0, y as f32 / 40.0) + 0.3 * y as f32;
                if (60..90).contains(&x) && (20..50).contains(&y) {
                    50.0
                } else {
                    v
                }
            },
        );
        let key = crate::simulate::flow::breached_surface(&src, 1).data;
        for k in [&key, &src.data] {
            let a = hillslope_water(k, n, n, mpp);
            let b = hillslope_water_sorted(k, n, n, mpp);
            let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&a), bits(&b));
            assert!(a.iter().any(|&v| v > 0.0) && a.iter().any(|&v| v < 0.0));
        }
    }
}

#[cfg(test)]
mod stability_tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn strong_diffusion_on_a_fine_grid_stays_finite() {
        // 6 km over 1009 cells with the Highland Moor settings used to produce NaN because the
        // explicit diffusion sub-step count was capped.
        let f = Field::from_fn(1009, 64, Extent::square(6000.0), |x, y| {
            ((x as f32) * 0.05).sin() * 200.0 + (y as f32) * 2.0
        });
        let p = FluvialParams {
            k: 0.5 * 4e-5,
            m: 0.5,
            diffusion: 0.45 * 0.05,
            talus_deg: 33.0,
            deposition: 0.7,
            uplift: 0.0,
            seed: 1,
        };
        let r = fluvial(&f, &p, 250000.0, 4, None, || Ok(())).unwrap();
        assert!(r.height.iter().all(|v| v.is_finite()));
    }
}

#[cfg(test)]
mod basin_tests {
    use super::*;
    use crate::simulate::flow::fill_sinks;
    use tir_core::Extent;

    fn params() -> FluvialParams {
        FluvialParams {
            k: 0.5 * 4e-5,
            m: 0.5,
            diffusion: 0.005,
            talus_deg: 38.0,
            deposition: 0.4,
            uplift: 0.0,
            seed: 1,
        }
    }

    fn deepest_hollow(f: &Field, h: &[f32]) -> f32 {
        let f = Field {
            data: h.to_vec(),
            ..f.clone()
        };
        let filled = fill_sinks(&f, 0.0);
        filled
            .data
            .iter()
            .zip(&f.data)
            .map(|(a, b)| a - b)
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_hollow_spilling_over_the_map_edge_is_cut_down_and_drains() {
        // A cone-shaped hollow, 50 m cells, floor at 100 m; its lowest way out is over the
        // north edge at 340 m. A fixed edge held it 240 m deep for ever.
        let f = Field::from_fn(96, 96, Extent::square(4800.0), |x, y| {
            let r = ((x as f32 - 48.0).powi(2) + (y as f32 - 40.0).powi(2)).sqrt();
            100.0 + 6.0 * r
        });
        let before = deepest_hollow(&f, &f.data);
        assert!(before > 230.0);
        let r = fluvial(&f, &params(), 100_000.0, 60, None, || Ok(())).unwrap();
        let after = deepest_hollow(&f, &r.height);
        assert!(after < 0.5 * before, "hollow {before:.0} m -> {after:.0} m");
        let sill = 48;
        assert!(
            f.data[sill] - r.height[sill] > 100.0,
            "edge sill {} -> {}",
            f.data[sill],
            r.height[sill]
        );
    }

    #[test]
    fn the_outlet_of_a_dammed_valley_sees_all_its_water_and_is_cut() {
        // A valley falling to the y = 0 edge at 6 %, dammed by a 200 m ridge across it at y = 40. With the
        // routing surface refreshed only every 16 steps, deposits on the lake floor made pits
        // that ended the drainage trees short of the dam, so on most steps the sill saw almost
        // none of the valley's water.
        let f = Field::from_fn(128, 128, Extent::square(6400.0), |x, y| {
            let v = (x as f32 - 64.0).abs() * 50.0 * 0.15;
            let base = y as f32 * 50.0 * 0.06 + v;
            base + 200.0 * (-((y as f32 - 40.0) / 3.0).powi(2)).exp()
        });
        let mut p = params();
        p.deposition = 0.7;
        // 20 steps: the last is not a refresh step.
        let r = fluvial(&f, &p, 20_000.0, 20, None, || Ok(())).unwrap();
        let cell = 50.0f32 * 50.0;
        // Everything above the dam drains through it.
        let upstream = (87 * 128) as f32 * cell;
        let through = (0..128)
            .map(|x| r.area[36 * 128 + x])
            .fold(0.0f32, f32::max);
        assert!(
            through > 0.9 * upstream,
            "{:.0} of {:.0} cells pass the dam",
            through / cell,
            upstream / cell
        );
        let (sill0, sill1) = (f.get(64, 40), r.height[40 * 128 + 64]);
        assert!(sill0 - sill1 > 50.0, "sill {sill0:.0} -> {sill1:.0}");
    }
}
