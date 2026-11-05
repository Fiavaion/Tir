//! Depression filling (Priority-Flood, Barnes, Lehman & Mulla, Computers & Geosciences 2014)
//! and flow accumulation (D8 after O'Callaghan & Mark 1984; MFD after Freeman 1991), all
//! implemented from the papers.

use crate::shapes::node;
use crate::simulate::maps::{MapScale, data_map};
use crate::util::*;
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use tir_core::{
    CookCtx, CookError, DataKind, Extent, Field, NodeImpl, NodeSchema, ParamSchema, Params,
    PinSchema, Unit, Value,
};

/// Heap key for Priority-Flood: height in the high half (f32 bits mapped so integer order is
/// numeric order), cell index in the low half. Popping the smallest key takes the lowest cell,
/// ties by index, so the result is deterministic; an integer key keeps the heap small and fast.
#[inline]
fn flood_key(h: f32, i: usize) -> Reverse<u64> {
    let b = h.to_bits();
    let ordered = if b & 0x8000_0000 != 0 {
        !b
    } else {
        b | 0x8000_0000
    };
    Reverse(((ordered as u64) << 32) | i as u64)
}

/// Fill every depression so water can always reach the border. `epsilon` > 0 adds a tiny
/// gradient across filled areas so flow routing has a direction.
pub fn fill_sinks(f: &Field, epsilon: f32) -> Field {
    fill_sinks_to(f, epsilon, &[])
}

/// [`fill_sinks`] where water also leaves at the `outlets` cells (true there), as at the border.
pub fn fill_sinks_to(f: &Field, epsilon: f32, outlets: &[bool]) -> Field {
    let (w, h) = (f.w as usize, f.h as usize);
    let mut out = f.data.clone();
    let mut done = vec![false; w * h];
    let mut heap = BinaryHeap::new();
    for (i, _) in outlets.iter().enumerate().filter(|(_, o)| **o) {
        done[i] = true;
        heap.push(flood_key(out[i], i));
    }
    for x in 0..w {
        for &y in &[0, h - 1] {
            let i = y * w + x;
            if !done[i] {
                done[i] = true;
                heap.push(flood_key(out[i], i));
            }
        }
    }
    for y in 0..h {
        for &x in &[0, w - 1] {
            let i = y * w + x;
            if !done[i] {
                done[i] = true;
                heap.push(flood_key(out[i], i));
            }
        }
    }
    while let Some(Reverse(key)) = heap.pop() {
        let i = (key & 0xffff_ffff) as usize;
        let ch = out[i];
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if done[j] {
                    continue;
                }
                done[j] = true;
                if out[j] < ch + epsilon {
                    out[j] = ch + epsilon;
                }
                heap.push(flood_key(out[j], j));
            }
        }
    }
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: out,
    }
}

/// Grade (rise over run) of a sediment-filled floor of [`FLOOR_GRADE_AREA_M2`]. Real valley
/// fills are never flat: a floodplain slopes down-valley at about 0.1–1 %, the large ones least.
const FLOOR_GRADE: f32 = 0.003;
/// Floor area (m²) at which the grade is [`FLOOR_GRADE`]; it falls with area^-0.45.
const FLOOR_GRADE_AREA_M2: f32 = 1.0e6;
const FLOOR_GRADE_EXPONENT: f32 = 0.45;
/// Gentlest and steepest grade of a filled floor.
const FLOOR_GRADE_RANGE: (f32, f32) = (0.001, 0.01);
/// Rise towards the valley sides per metre from them, against the down-valley grade.
const FLOOR_SIDE: f32 = 0.15;
/// Wavelength (m) of the patches of steeper and gentler floor that set where a river wanders
/// across it, and how much the grade varies between them (±share). The gentlest stays steeper
/// than the pull of the sides ([`FLOOR_SIDE`]), so the floor always falls towards its outlet.
/// Inside one patch the least-weighted courses are straight rays to the outlet: at 1000 m a
/// river ran ruler-straight across a floor for a kilometre; three octaves from 400 m bend it
/// every couple of hundred metres.
const FLOOR_WANDER_M: f32 = 400.0;
const FLOOR_WANDER: f32 = 0.6;
/// Seed of the patches at the default node seed.
const FLOOR_SEED: u32 = 0x666c_6f72;
/// Hollows shallower than this (m) are filled level, as the routing's low relief already
/// leads water across them; deeper ones are graded, taking the excess depth as their rise at
/// most. Grading the shallow hollows of a rough plain as well lowered the edge of an evenly
/// rising map by 40 m (the `landscape_edges` tests).
const FLOOR_MIN_DEPTH_M: f32 = 2.0;
/// Most grading passes: each grades the hollows the last one left (a tributary dammed where
/// the raised floor meets it).
const FLOOR_PASSES: usize = 8;

/// The 8 neighbours and the 8 a knight's move away, with their lengths in cells. Distances over
/// 16 neighbours are within 3 % of the straight-line ones (8 neighbours: 8 %), so their
/// steepest descent is not drawn to the grid's axes and diagonals.
const NB16: [(i64, i64, f32); 16] = [
    (1, 0, 1.0),
    (-1, 0, 1.0),
    (0, 1, 1.0),
    (0, -1, 1.0),
    (1, 1, std::f32::consts::SQRT_2),
    (-1, 1, std::f32::consts::SQRT_2),
    (1, -1, std::f32::consts::SQRT_2),
    (-1, -1, std::f32::consts::SQRT_2),
    (2, 1, 2.236_068),
    (1, 2, 2.236_068),
    (-2, 1, 2.236_068),
    (-1, 2, 2.236_068),
    (2, -1, 2.236_068),
    (1, -2, 2.236_068),
    (-2, -1, 2.236_068),
    (-1, -2, 2.236_068),
];

/// Fills every closed hollow of `f` with a graded floor instead of a flat lid, and returns the
/// heights and which cells were raised. `epsilon` is the rise per cell of the fill that finds
/// the hollows and of the last fill that guarantees every cell drains ([`fill_sinks`]); the
/// floors themselves fall towards their outlet at a real grade.
///
/// A sediment fill levelled at its spill height is dead flat, and nothing in nature is: on a
/// flat, routing has no direction but what the grid gives it, and water rules straight lines
/// along the grid's axes and diagonals. Each floor here is laid as the sum of
/// - the distance (m) from its outlet over the floor (Barnes, Lehman & Mulla, "An efficient
///   assignment of drainage direction over flat surfaces", Computers & Geosciences 2014:
///   towards lower terrain), over 16 neighbours so it is nearly Euclidean, each metre weighted
///   by patches of steeper and gentler floor (world position seeded by `seed`,
///   [`FLOOR_WANDER_M`]), and
/// - [`FLOOR_SIDE`] times how much nearer a valley side the cell is than the floor's centre line
///   (Barnes et al.'s away from higher terrain),
///
/// times the floor's grade (from its area, [`FLOOR_GRADE`]), above its outlet. Water follows
/// the least-weighted course to the outlet, which bends around the steeper patches as a river
/// wanders across its floodplain; every cell lies above the cell it is reached from by more
/// than the sides can take back, so the floor always falls towards the outlet. The floor stands
/// above the spill height by the grade times its length, as an aggraded valley floor does, but
/// never by more than the hollow was deeper than [`FLOOR_MIN_DEPTH_M`].
pub(crate) fn graded_fill(f: &Field, epsilon: f32, seed: u32) -> (Vec<f32>, Vec<bool>) {
    let mut cur = f.clone();
    let mut any = vec![false; f.data.len()];
    let wander = crate::noise::Fractal {
        octaves: 3,
        lacunarity: 2.0,
        gain: 0.5,
        seed: tir_core::hash::derive_seed(FLOOR_SEED, seed, ROUTING_DEFAULT_SEED),
    };
    for _ in 0..FLOOR_PASSES {
        let level = fill_sinks(&cur, epsilon);
        let raised: Vec<bool> = level
            .data
            .iter()
            .zip(&cur.data)
            .map(|(l, h)| l > h)
            .collect();
        if !raised.iter().any(|&r| r) {
            break;
        }
        grade_floors(&mut cur, &level.data, &raised, &wander);
        any.iter_mut().zip(&raised).for_each(|(a, &r)| *a |= r);
    }
    // Whatever the passes left (rarely anything) drains as an epsilon fill does.
    let last = fill_sinks(&cur, epsilon);
    any.iter_mut()
        .zip(last.data.iter().zip(&cur.data))
        .for_each(|(a, (l, h))| *a |= l > h);
    (last.data, any)
}

/// One pass of [`graded_fill`]: lays the cells `raised` (by the fill to `level`) as graded floors.
fn grade_floors(cur: &mut Field, level: &[f32], raised: &[bool], wander: &crate::noise::Fractal) {
    let (w, h) = (cur.w as usize, cur.h as usize);
    let n = w * h;
    let mpp = cur.cell_m();
    let at = |x: i64, y: i64| -> Option<usize> {
        (x >= 0 && y >= 0 && x < w as i64 && y < h as i64).then(|| y as usize * w + x as usize)
    };
    let xy = |i: usize| ((i % w) as i64, (i / w) as i64);
    // Floors: connected raised cells, labelled in index order.
    let mut label = vec![u32::MAX; n];
    let mut cells: Vec<u32> = vec![];
    for s in 0..n {
        if !raised[s] || label[s] != u32::MAX {
            continue;
        }
        let id = cells.len() as u32;
        let mut count = 0u32;
        let mut stack = vec![s];
        label[s] = id;
        while let Some(i) = stack.pop() {
            count += 1;
            let (x, y) = xy(i);
            for &(dx, dy, _) in &NB16[..8] {
                if let Some(j) = at(x + dx, y + dy).filter(|&j| raised[j] && label[j] == u32::MAX) {
                    label[j] = id;
                    stack.push(j);
                }
            }
        }
        cells.push(count);
    }
    // Distance (m) over the floor from its outlets (lower ground next to it) and from its
    // sides (higher ground next to it), and the outlet height each cell drains to.
    let dijkstra = |seeds: &[(usize, f32, f32)], cost: Option<&[f32]>| -> (Vec<f32>, Vec<f32>) {
        let mut d = vec![f32::INFINITY; n];
        let mut base = vec![0.0f32; n];
        let mut heap = BinaryHeap::new();
        for &(i, di, b) in seeds {
            if di < d[i] {
                d[i] = di;
                base[i] = b;
                heap.push(flood_key(di, i));
            }
        }
        while let Some(Reverse(key)) = heap.pop() {
            let i = (key & 0xffff_ffff) as usize;
            if flood_key(d[i], i) != Reverse(key) {
                continue;
            }
            let (x, y) = xy(i);
            for &(dx, dy, len) in &NB16 {
                let Some(j) = at(x + dx, y + dy).filter(|&j| raised[j]) else {
                    continue;
                };
                // A knight's move passes between two cells: one of them must be floor.
                if dx.abs() + dy.abs() == 3 {
                    let a = at(x + dx / 2, y + dy / 2);
                    let b = at(x + dx.signum(), y + dy.signum());
                    if !(a.is_some_and(|a| raised[a]) || b.is_some_and(|b| raised[b])) {
                        continue;
                    }
                }
                let k = cost.map_or(1.0, |c| 0.5 * (c[i] + c[j]));
                let dj = d[i] + k * len * mpp;
                if dj < d[j] {
                    d[j] = dj;
                    base[j] = base[i];
                    heap.push(flood_key(dj, j));
                }
            }
        }
        (d, base)
    };
    let (mut outlets, mut sides) = (vec![], vec![]);
    for i in (0..n).filter(|&i| raised[i]) {
        let (x, y) = xy(i);
        for &(dx, dy, len) in &NB16[..8] {
            let Some(k) = at(x + dx, y + dy).filter(|&k| !raised[k]) else {
                continue;
            };
            if cur.data[k] < level[i] {
                outlets.push((i, len * mpp, cur.data[k]));
            } else {
                sides.push((i, 0.5 * len * mpp, 0.0));
            }
        }
    }
    let extent = cur.extent;
    let cost: Vec<f32> = (0..n)
        .into_par_iter()
        .map(|i| {
            if !raised[i] {
                return 1.0;
            }
            let p = extent.world_at((i % w) as u32, (i / w) as u32, w as u32, h as u32);
            let v = wander.fbm(p[0] / FLOOR_WANDER_M, p[1] / FLOOR_WANDER_M);
            // fBm seldom leaves ±0.4: stretched so the patches span the whole range.
            1.0 + FLOOR_WANDER * (2.5 * v).clamp(-1.0, 1.0)
        })
        .collect();
    let (down, base) = dijkstra(&outlets, Some(&cost));
    let (side, _) = dijkstra(&sides, None);
    // Each floor's widest half-width and grade.
    let mut half = vec![0.0f32; cells.len()];
    for i in (0..n).filter(|&i| raised[i] && side[i].is_finite()) {
        let r = label[i] as usize;
        half[r] = half[r].max(side[i]);
    }
    let rise: Vec<f32> = (0..n)
        .into_par_iter()
        .map(|i| {
            if !raised[i] || !down[i].is_finite() {
                return 0.0;
            }
            let towards_side = if side[i].is_finite() {
                half[label[i] as usize] - side[i]
            } else {
                0.0
            };
            down[i] + FLOOR_SIDE * towards_side
        })
        .collect();
    // A floor rises above its spill no more than the hollow was deeper than
    // [`FLOOR_MIN_DEPTH_M`]: a deep valley fill takes its whole grade; a hollow shallower than
    // that (or a flat that was never one) is filled level as before, and the routing's low
    // relief leads water across it as it does across any gentle ground. Between the two the
    // grade grows with the depth, so the land changes smoothly with the ground it fills.
    let (mut depth, mut top) = (vec![0.0f32; cells.len()], vec![0.0f32; cells.len()]);
    for i in (0..n).filter(|&i| raised[i]) {
        let r = label[i] as usize;
        depth[r] = depth[r].max(level[i] - cur.data[i]);
        top[r] = top[r].max(rise[i]);
    }
    let grade: Vec<f32> = cells
        .iter()
        .enumerate()
        .map(|(r, &c)| {
            let area = c as f32 * mpp * mpp;
            let g = (FLOOR_GRADE * (area / FLOOR_GRADE_AREA_M2).powf(-FLOOR_GRADE_EXPONENT))
                .clamp(FLOOR_GRADE_RANGE.0, FLOOR_GRADE_RANGE.1);
            g.min((depth[r] - FLOOR_MIN_DEPTH_M).max(0.0) / top[r].max(1e-6))
        })
        .collect();
    let data = &mut cur.data;
    data.par_iter_mut().enumerate().for_each(|(i, v)| {
        if !raised[i] {
            return;
        }
        if !down[i].is_finite() {
            // Every floor has an outlet; a cell without one keeps the plain fill.
            *v = level[i];
            return;
        }
        *v = (base[i] + grade[label[i] as usize] * rise[i]).max(level[i]);
    });
}

/// Seed of the noise that steers water across flat ground at the default `seed` of the nodes
/// that route water (Erosion, Rivers, Flow / Wetness). The noise is a function of world
/// position and seed only, so a terrain always drains the same way for one seed.
pub const DRAINAGE_SEED: u32 = 0x7269_7672;

/// Default `seed` of the nodes that route water; it gives exactly [`DRAINAGE_SEED`], the
/// fixed seed they used before they had a seed parameter.
pub const ROUTING_DEFAULT_SEED: u32 = 1;

/// The drainage-noise seed for a routing node's `seed` parameter.
pub fn drainage_seed(seed: u32) -> u32 {
    tir_core::hash::derive_seed(DRAINAGE_SEED, seed, ROUTING_DEFAULT_SEED)
}

/// Wavelength of the meanders water takes across flats (metres): about the meander length of
/// a lowland river a few tens of metres wide (Leopold & Wolman: 10-14 channel widths).
const MEANDER_M: f32 = 500.0;
/// Height of the low relief laid over the ground for routing (metres): the swells of a real
/// flood plain, enough to steer water on gentle ground and far below any valley side.
pub(crate) const RELIEF_M: f32 = 6.0;
/// Rise of a drained flat per cell of distance from its outlet (metres). Per cell on purpose:
/// it only orders the routing key (the breached surface is never output ground), and it must
/// stay well above f32's resolution at 9 km (about 1 mm) on any grid, which a grade in metres
/// per metre would not on fine cells.
const FLAT_RISE: f32 = 0.02;

/// The world-position noise [`breached_surface`] lays over a grid. It depends only on the grid,
/// so a simulation that drains the same grid many times builds it once.
pub struct DrainageNoise {
    relief: Vec<f32>,
    pot: Vec<f32>,
}

impl DrainageNoise {
    pub fn new(w: u32, h: u32, extent: Extent, seed: u32) -> Self {
        Self::new_at(w, h, extent, seed, None)
    }

    /// The noise at the points of `jitter` (one per cell, off the cell centres), or at the cell
    /// centres.
    pub(crate) fn new_at(
        w: u32,
        h: u32,
        extent: Extent,
        seed: u32,
        jitter: Option<&crate::simulate::jitter::Jitter>,
    ) -> Self {
        let mpp = extent.cell_m(w);
        let fr = |seed| crate::noise::Fractal {
            octaves: 2,
            lacunarity: 2.0,
            gain: 0.4,
            seed,
        };
        let (relief, flat) = (fr(seed), fr(seed ^ 0x5bd1_e995));
        // Potential in cells. Its slope often exceeds the distance's one cell per cell: the
        // noise, not the grid, has to decide the course.
        let amp = MEANDER_M / mpp * 3.0;
        let at = |i: usize| {
            let p = extent.world_at(i as u32 % w, i as u32 / w, w, h);
            let o = jitter.map_or([0.0; 2], |j| j.offset(i));
            (
                (p[0] + o[0] * mpp) / MEANDER_M,
                (p[1] + o[1] * mpp) / MEANDER_M,
            )
        };
        let n = (w * h) as usize;
        DrainageNoise {
            relief: (0..n)
                .into_par_iter()
                .map(|i| {
                    let (u, v) = at(i);
                    RELIEF_M * relief.fbm(u, v)
                })
                .collect(),
            pot: (0..n)
                .into_par_iter()
                .map(|i| {
                    let (u, v) = at(i);
                    amp * flat.fbm(u, v)
                })
                .collect(),
        }
    }

    /// No low relief on the `cells` marked true, for good: there a graded floor ([`graded_fill`])
    /// buried the ground deeper than the relief, and leads water by its own slope. A few metres
    /// of relief on a wide floor that falls a metre a kilometre only digs pits whose way out
    /// runs straight along the grid. Shallow fills keep the relief, as natural gentle ground
    /// does.
    pub fn calm(&mut self, cells: &[bool]) {
        self.relief
            .iter_mut()
            .zip(cells)
            .filter(|(_, c)| **c)
            .for_each(|(r, _)| *r = 0.0);
    }
}

/// Ground slope (rise over run) below which the low relief steers breached routing; above it
/// the relief fades out, so on real slopes water follows the ground.
const BREACH_RELIEF_SLOPE: f32 = 0.03;

/// Surface for steepest-descent routing that follows the real ground downhill and breaches
/// hollows instead of filling them: Priority-Flood with carving (Soille 2004, "Optimal removal
/// of spurious pits in grid digital elevation models"; Barnes et al. 2014 describe the same
/// flood order), implemented from the papers.
///
/// The flood starts at the border and always takes the lowest open cell. Where it reaches
/// lower ground than the cell it came from, it runs down into the hollow along the lowest
/// course instead of laying a lid at the spill height, so every cell keeps its own height.
/// Each cell drains to the cell that flooded it; afterwards every cell on the course from a
/// hollow's floor back to its spill point is lowered just below the cell upstream of it. That
/// course is the cut through the rim (a gorge, once Rivers carves it); everywhere else the
/// surface is the ground.
///
/// Flats drain along natural courses. Priority-Flood with a constant epsilon (Barnes et al.
/// 2014) raises a flat by one step per cell of distance from its outlet, and steepest descent on
/// that distance runs in straight lines along the grid axes and diagonals, joined by 45° and
/// 90° turns: the long ruled lines across valley floors. Here each step's rise is the step
/// length plus the change in a smooth noise potential (world coordinates, seeded by the noise's
/// seed), eased towards a small floor where the noise falls faster than the distance rises, so
/// every cell still drains to the outlet but the gradient swings smoothly and water crossing a
/// flat meanders by a few centimetres per cell. A few metres of low relief (`RELIEF_M`) does the
/// same on slopes of a degree or two, where steepest descent on a smooth plane also rules
/// straight lines; it fades out by a ground slope of `BREACH_RELIEF_SLOPE`, so it never sends
/// water across a real hillside.
pub fn breached_surface(f: &Field, seed: u32) -> Field {
    breached_surface_with(f, &DrainageNoise::new(f.w, f.h, f.extent, seed), None)
}

/// [`breached_surface`] with the noise built in advance. With `jitter`, `f` holds the ground at
/// its points and the flood measures its steps between them.
pub fn breached_surface_with(
    f: &Field,
    noise: &DrainageNoise,
    jitter: Option<&crate::simulate::jitter::Jitter>,
) -> Field {
    let (w, h) = (f.w as usize, f.h as usize);
    let ground = routing_ground(f, noise);
    let (out, parent, order) = flood(&ground, w, h, &noise.pot, None, jitter);
    carved(f, out, &parent, &order)
}

/// [`breached_surface_with`] where water leaves the map only at outlets: the border cells whose
/// catchment on the surface flooded from the whole border covers at least `min_cells` cells,
/// always the one with the largest catchment, and, along every `spacing` cells of border with
/// no outlet, its largest catchment if that covers `spaced_cells` cells. The rest of the border
/// drains as the interior does, into the map and along it to an outlet, as the land beyond the
/// map's edge would carry it. Without the spacing, a stream reaching the edge far from an
/// outlet ran along the border row to it: a ruler-straight channel down the side of the map.
/// Returns the surface, which cells are outlets and which of those were added for the spacing.
pub fn breached_surface_outlets(
    f: &Field,
    noise: &DrainageNoise,
    min_cells: f32,
    spacing: usize,
    spaced_cells: f32,
    jitter: Option<&crate::simulate::jitter::Jitter>,
) -> (Field, Vec<bool>, Vec<bool>) {
    let (w, h) = (f.w as usize, f.h as usize);
    let ground = routing_ground(f, noise);
    let (_, parent, order) = flood(&ground, w, h, &noise.pot, None, jitter);
    // Each cell's border cell (parents are flooded before their children) and the catchments.
    let mut root = vec![0u32; w * h];
    let mut cells = vec![0u32; w * h];
    for &i in &order {
        let p = parent[i as usize];
        let r = if p == u32::MAX { i } else { root[p as usize] };
        root[i as usize] = r;
        cells[r as usize] += 1;
    }
    let mut outlet = vec![false; w * h];
    let mut largest = (0u32, usize::MAX);
    for (i, &c) in cells.iter().enumerate() {
        if c > 0 && c as f32 >= min_cells {
            outlet[i] = true;
        }
        if c > largest.0 {
            largest = (c, i);
        }
    }
    if largest.1 != usize::MAX {
        outlet[largest.1] = true;
    }
    // The border once round, clockwise from the top-left corner, in stretches of `spacing`.
    let mut rim: Vec<usize> = (0..w).collect();
    rim.extend((1..h).map(|y| y * w + w - 1));
    if h > 1 {
        rim.extend((0..w - 1).rev().map(|x| (h - 1) * w + x));
    }
    if w > 1 {
        rim.extend((1..h - 1).rev().map(|y| y * w));
    }
    let mut spaced = vec![false; w * h];
    for stretch in rim.chunks(spacing.max(1)) {
        if stretch.iter().any(|&i| outlet[i]) {
            continue;
        }
        // The largest catchment of the stretch, ties to the first.
        let best = stretch
            .iter()
            .copied()
            .fold(None, |b: Option<usize>, i| match b {
                Some(j) if cells[j] >= cells[i] => Some(j),
                _ => Some(i),
            });
        if let Some(i) = best.filter(|&i| cells[i] as f32 >= spaced_cells) {
            outlet[i] = true;
            spaced[i] = true;
        }
    }
    let (out, parent, order) = flood(&ground, w, h, &noise.pot, Some(&outlet), jitter);
    (carved(f, out, &parent, &order), outlet, spaced)
}

/// The ground breached routing floods: `f` with the low relief of `noise` on gentle slopes.
fn routing_ground(f: &Field, noise: &DrainageNoise) -> Vec<f32> {
    let (w, h) = (f.w as usize, f.h as usize);
    let mpp = f.cell_m();
    let at = |x: usize, y: usize| f.data[y.min(h - 1) * w + x.min(w - 1)];
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let gx = (at(x + 1, y) - at(x.saturating_sub(1), y)) / (2.0 * mpp);
            let gy = (at(x, y + 1) - at(x, y.saturating_sub(1))) / (2.0 * mpp);
            let s = (gx * gx + gy * gy).sqrt();
            let k = (1.0 - s / BREACH_RELIEF_SLOPE).clamp(0.0, 1.0);
            f.data[i] + noise.relief[i] * k * k
        })
        .collect()
}

/// The flooded heights `out` with the course out of every hollow carved.
fn carved(f: &Field, mut out: Vec<f32>, parent: &[u32], order: &[u32]) -> Field {
    // Children are flooded after their parents: walking the flood order backwards lowers each
    // parent below every cell that drains into it, which only changes the courses out of hollows.
    for &i in order.iter().rev() {
        let p = parent[i as usize];
        if p != u32::MAX {
            let below = just_below(out[i as usize]);
            let q = &mut out[p as usize];
            *q = q.min(below);
        }
    }
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: out,
    }
}

/// A height a little below `x`, by more than f32 resolves at any terrain height.
#[inline]
fn just_below(x: f32) -> f32 {
    x - (x.abs() * 4.0e-7).max(1.0e-4)
}

/// The Priority-Flood of [`breached_surface`]: the flooded heights (cells below the flood level
/// keep their own height instead of being raised to it), each cell's parent (the cell that
/// flooded it; `u32::MAX` where the flood starts) and the order cells were flooded in. The flood
/// starts at every border cell, or at the cells `seeds` marks. With `jitter`, a step is the
/// distance between the two points.
fn flood(
    ground: &[f32],
    w: usize,
    h: usize,
    pot: &[f32],
    seeds: Option<&[bool]>,
    jitter: Option<&crate::simulate::jitter::Jitter>,
) -> (Vec<f32>, Vec<u32>, Vec<u32>) {
    let n = w * h;
    let mut out = vec![f32::INFINITY; n];
    let mut parent = vec![u32::MAX; n];
    let mut order = Vec::with_capacity(n);
    let mut done = vec![false; n];
    let mut heap = BinaryHeap::new();
    for i in 0..n {
        let (x, y) = (i % w, i / w);
        let seed = match seeds {
            Some(s) => s[i],
            None => x == 0 || y == 0 || x == w - 1 || y == h - 1,
        };
        if seed {
            out[i] = ground[i];
            done[i] = true;
            heap.push(flood_key(out[i], i));
        }
    }
    while let Some(Reverse(key)) = heap.pop() {
        let i = (key & 0xffff_ffff) as usize;
        order.push(i as u32);
        let ch = out[i];
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if done[j] {
                    continue;
                }
                done[j] = true;
                let step = match jitter {
                    Some(g) => g.len(i, j),
                    None if dx != 0 && dy != 0 => std::f32::consts::SQRT_2,
                    None => 1.0,
                };
                // Where the noise falls faster than the distance rises, the rise eases smoothly
                // towards a floor instead of being clipped: a clipped rise is a constant, and a
                // constant rise brings the ruled lines back. The floor keeps every cell strictly
                // above the cell it drains to (FLAT_RISE * 0.15 is 3 mm; f32 resolves that at
                // 9 km).
                let r = step + pot[j] - pot[i];
                let knee = 0.5 * step;
                // The eased rise never exceeds max(r, knee): ground above that wins outright.
                // Ground below the flood level keeps its height.
                let cand = if ground[j] < ch || ground[j] >= ch + FLAT_RISE * r.max(knee) {
                    ground[j]
                } else {
                    let rise = if r >= knee {
                        r
                    } else {
                        (knee * ((r - knee) / knee).exp()).max(0.15 * step)
                    };
                    ground[j].max(ch + FLAT_RISE * rise)
                };
                parent[j] = i as u32;
                out[j] = cand;
                heap.push(flood_key(cand, j));
            }
        }
    }
    (out, parent, order)
}

/// Contributing area in cells (each cell contributes 1 plus everything upstream), routed over
/// the [`breached_surface`] with Erosion's routing (`fluvial`): `multi` spreads hillslope water
/// over every lower neighbour until it gathers into a channel at
/// [`crate::simulate::fluvial::CHANNEL_AREA_M2`], as Erosion does; without it every cell runs
/// to its steepest lower neighbour. `drainage` seeds the routing noise ([`drainage_seed`]).
pub fn flow_accumulation(f: &Field, multi: bool, drainage: u32) -> Field {
    use crate::simulate::fluvial::{
        CHANNEL_AREA_M2, area_from_water, hillslope_water_with, receivers, stack,
    };
    let route = breached_surface(f, drainage);
    let (w, h) = (f.w as usize, f.h as usize);
    let mpp = f.cell_m();
    let channel = if multi { CHANNEL_AREA_M2 } else { 0.0 };
    let water = hillslope_water_with(&route.data, w, h, mpp, channel, None);
    let (rcv, _) = receivers(&route.data, w, h, mpp);
    let mut area = vec![0.0f32; w * h];
    area_from_water(&water, &rcv, &stack(&rcv), &mut area);
    let cell = mpp * mpp;
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: area.iter().map(|a| a / cell).collect(),
    }
}

/// Fill Sinks' Lakes map: 1 at this many metres of fill.
pub const LAKE_FULL_M: f32 = 100.0;

/// `filled` where the hollow a cell lies in (the cells raised above `src`, 8-connected) is at
/// most `max_depth` deep at its deepest, `src` elsewhere: a hollow is filled whole or left whole.
pub fn fill_shallow_hollows(src: &Field, filled: &Field, max_depth: f32) -> Field {
    let (w, h) = (src.w as usize, src.h as usize);
    let n = w * h;
    let raised: Vec<bool> = (0..n).map(|i| filled.data[i] > src.data[i]).collect();
    let mut keep = vec![true; n];
    let mut seen = vec![false; n];
    let mut todo = Vec::new();
    let mut members = Vec::new();
    for start in 0..n {
        if !raised[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        todo.push(start);
        members.clear();
        let mut deepest = 0.0f32;
        while let Some(i) = todo.pop() {
            members.push(i);
            deepest = deepest.max(filled.data[i] - src.data[i]);
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            for (dx, dy) in crate::simulate::fluvial::NB {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if raised[j] && !seen[j] {
                    seen[j] = true;
                    todo.push(j);
                }
            }
        }
        if deepest > max_depth {
            for &i in &members {
                keep[i] = false;
            }
        }
    }
    Field {
        data: (0..n)
            .map(|i| if keep[i] { filled.data[i] } else { src.data[i] })
            .collect(),
        ..src.clone()
    }
}

node!(
    FillSinks,
    NodeSchema::new(
        "fill_sinks",
        "Fill Sinks",
        "Simulate",
        "Fills hollows that would trap water, so lakes become flat and rivers can flow out. Its Lakes map is the depth filled, in fixed units: 1 at 100 m."
    )
    .synonyms(&[
        "lakes",
        "pits",
        "depressions",
        "fill",
        "hollows",
        "flat water"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("lakes", DataKind::Mask).change())
    .param(
        ParamSchema::float(
            "max_depth",
            "Maximum fill",
            "Hollows deeper than this at their deepest are left as they are, open pits, rather than filled. The default fills every hollow.",
            Unit::Metres,
            0.0,
            9000.0,
            9000.0
        )
        .key()
    )
    .reach(100000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let filled = fill_sinks(src, 0.0);
        let out = fill_shallow_hollows(src, &filled, p_f32(p, "max_depth"));
        let depth: Vec<f32> = out.data.iter().zip(&src.data).map(|(o, s)| o - s).collect();
        let lakes = data_map(
            ctx.w,
            ctx.h,
            ctx.extent,
            &depth,
            MapScale::Linear { full: LAKE_FULL_M },
        );
        Ok(vec![height(out), mask(lakes)])
    }
);

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn a_hollow_too_deep_is_left_whole_not_filled_round_its_rim() {
        // One hollow 30 m deep at its centre, shallow at its rim: with a 10 m limit it is left
        // as it is everywhere, not filled in a ring round the rim.
        let e = Extent::square(32.0);
        let f = Field::from_fn(32, 32, e, |x, y| {
            let r = (x as f32 - 16.0).hypot(y as f32 - 16.0);
            if r < 10.0 { 70.0 + 3.0 * r } else { 100.0 }
        });
        let filled = fill_sinks(&f, 0.0);
        let out = fill_shallow_hollows(&f, &filled, 10.0);
        assert_eq!(out.data, f.data);
        let all = fill_shallow_hollows(&f, &filled, 40.0);
        assert_eq!(all.data, filled.data);
    }

    #[test]
    fn flow_accumulation_counts_every_cell_once_down_the_shared_routing() {
        // A plane tilted towards the corner (0, 0), its one lowest cell: every cell's water
        // reaches it exactly once, however it spreads on the way.
        let f = Field::from_fn(16, 8, Extent::square(160.0), |x, y| {
            x as f32 * 2.0 + y as f32 * 0.1
        });
        for multi in [false, true] {
            let acc = flow_accumulation(&f, multi, DRAINAGE_SEED);
            assert!(acc.data.iter().all(|&a| a >= 1.0 - 1e-3), "{multi}");
            let out = acc.get(0, 0);
            assert!(
                (out - 128.0).abs() < 1e-2,
                "{multi}: {out} cells reach the outlet"
            );
        }
    }

    #[test]
    fn fill_sinks_raises_a_pit_to_its_spill_height() {
        let e = Extent::square(8.0);
        let mut f = Field::from_fn(8, 8, e, |_, _| 10.0);
        f.set(3, 3, 1.0);
        f.set(4, 3, 2.0);
        let out = fill_sinks(&f, 0.0);
        assert_eq!(out.get(3, 3), 10.0);
        assert_eq!(out.get(4, 3), 10.0);
        assert_eq!(out.get(0, 0), 10.0);
    }

    /// Longest run of `chan` cells along one grid axis or diagonal.
    pub(crate) fn longest_grid_line(chan: &[bool], w: usize, h: usize) -> usize {
        let mut best = 0;
        for (dx, dy) in [(1i64, 0i64), (0, 1), (1, 1), (1, -1)] {
            for i in 0..w * h {
                let (x, y) = ((i % w) as i64, (i / w) as i64);
                let (px, py) = (x - dx, y - dy);
                let starts = px < 0
                    || py < 0
                    || px >= w as i64
                    || py >= h as i64
                    || !chan[py as usize * w + px as usize];
                if !chan[i] || !starts {
                    continue;
                }
                let (mut x, mut y, mut n) = (x, y, 0);
                while x >= 0 && y >= 0 && x < w as i64 && y < h as i64 {
                    if !chan[y as usize * w + x as usize] {
                        break;
                    }
                    n += 1;
                    x += dx;
                    y += dy;
                }
                best = best.max(n);
            }
        }
        best
    }

    /// A 4 km basin with a dead-flat floor (a filled hollow or a valley floor) draining through
    /// a gap in its rim at the bottom edge.
    pub(crate) fn flat_basin() -> Field {
        Field::from_fn(200, 200, Extent::square(4000.0), |x, y| {
            let (fx, fy) = (x as f32 / 200.0 - 0.5, y as f32 / 200.0 - 0.5);
            let gap = (95..105).contains(&x) && y > 150;
            if (fx * fx + fy * fy).sqrt() > 0.45 && !gap {
                150.0
            } else {
                100.0
            }
        })
    }

    #[test]
    fn water_crosses_a_flat_without_ruling_straight_lines() {
        // Constant-epsilon filling drained this floor along dead-straight grid lines: a trunk
        // running 80+ cells straight up from the outlet, fed by 45° diagonals.
        let f = flat_basin();
        let acc = flow_accumulation(&f, false, DRAINAGE_SEED);
        let chan: Vec<bool> = acc.data.iter().map(|&a| a >= 300.0).collect();
        assert!(chan.iter().filter(|&&c| c).count() > 100, "a channel forms");
        let run = longest_grid_line(&chan, 200, 200);
        assert!(run < 30, "straight run of {run} cells across the flat");
        // Everything still drains: the outlet gathers most of the basin.
        let outlet = (100..200).map(|y| acc.get(100, y)).fold(0.0f32, f32::max);
        assert!(outlet > 15_000.0, "outlet drains {outlet} cells");
    }

    #[test]
    fn breached_surface_leads_every_cell_of_a_flat_downhill() {
        let f = flat_basin();
        let r = breached_surface(&f, DRAINAGE_SEED);
        let w = 200usize;
        for y in 1..199usize {
            for x in 1..199usize {
                let c = r.data[y * w + x];
                let lower = (-1..=1i64).any(|dy| {
                    (-1..=1i64).any(|dx| {
                        r.data[(y as i64 + dy) as usize * w + (x as i64 + dx) as usize] < c
                    })
                });
                assert!(lower, "pit at {x},{y}");
            }
        }
        // Deterministic and a function of world position only.
        assert_eq!(r.data, breached_surface(&f, DRAINAGE_SEED).data);
    }

    #[test]
    fn breached_surface_cuts_one_course_out_of_a_hollow_and_keeps_the_ground() {
        // A cone-shaped pit, 30% slopes: filling it would lay a lid over the whole cone.
        let f = Field::from_fn(64, 64, Extent::square(640.0), |x, y| {
            let r = ((x as f32 - 32.0).powi(2) + (y as f32 - 32.0).powi(2)).sqrt();
            100.0 + 3.0 * r
        });
        let r = breached_surface(&f, DRAINAGE_SEED);
        let w = 64usize;
        for y in 1..63usize {
            for x in 1..63usize {
                let c = r.data[y * w + x];
                let lower = (-1..=1i64).any(|dy| {
                    (-1..=1i64).any(|dx| {
                        r.data[(y as i64 + dy) as usize * w + (x as i64 + dx) as usize] < c
                    })
                });
                assert!(lower, "pit at {x},{y}");
            }
        }
        // Only the course from the floor out to the border is lowered (and the dead-flat apex
        // gets its few metres of low relief); the rest is the ground.
        let changed = r.data.iter().zip(&f.data).filter(|(a, b)| a != b).count();
        assert!(changed < 40, "{changed} cells changed");
        assert!(r.data.iter().zip(&f.data).all(|(a, b)| a - b <= RELIEF_M));
        assert_eq!(r.data, breached_surface(&f, DRAINAGE_SEED).data);
    }

    #[test]
    fn a_filled_hollow_is_a_graded_floor_that_water_crosses_without_ruled_lines() {
        // A bowl 30 m deep, 2.9 km across, spilling through a gap in its rim to the south.
        let n = 160usize;
        let f = Field::from_fn(n as u32, n as u32, Extent::square(3200.0), |x, y| {
            let (fx, fy) = (x as f32 / 160.0 - 0.5, y as f32 / 160.0 - 0.5);
            let r = (fx * fx + fy * fy).sqrt() / 0.45;
            if r < 1.0 {
                100.0 - 30.0 * (1.0 - r * r)
            } else if (77..83).contains(&x) && y > 80 {
                100.0
            } else {
                150.0
            }
        });
        let (g, raised) = graded_fill(&f, 1.0e-3, ROUTING_DEFAULT_SEED);
        assert_eq!(
            (g.clone(), raised.clone()),
            graded_fill(&f, 1.0e-3, ROUTING_DEFAULT_SEED)
        );
        // The hollow (the flat rim, never a hollow, is only led off as a plain fill would).
        let floor: Vec<usize> = (0..n * n).filter(|&i| f.data[i] < 100.0).collect();
        assert!(floor.iter().all(|&i| raised[i]));
        assert!(floor.len() > 10_000, "{} cells filled", floor.len());
        // No flats: every floor cell falls to a neighbour at 0.02 % or more (a lid filled at
        // a millimetre a cell falls at 0.005 %), and the floor stays sediment, not a lake: it
        // never sinks below the ground or the spill.
        let mpp = 20.0f32;
        for &i in &floor {
            let (x, y) = ((i % n) as i64, (i / n) as i64);
            let fall = (-1..=1i64)
                .flat_map(|dy| (-1..=1i64).map(move |dx| (dx, dy)))
                .filter(|&d| d != (0, 0))
                .map(|(dx, dy)| {
                    let j = (y + dy) as usize * n + (x + dx) as usize;
                    (g[i] - g[j]) / (mpp * ((dx * dx + dy * dy) as f32).sqrt())
                })
                .fold(f32::NEG_INFINITY, f32::max);
            assert!(fall >= 2.0e-4, "flat at {x},{y}: falls {fall}");
            assert!(g[i] >= f.data[i] && g[i] >= 100.0);
        }
        // The course from the far side of the floor to the outlet, as Landscape Erosion routes
        // it, is not a ruled line: on a lid filled at a constant epsilon it runs 100+ cells
        // straight down the grid.
        let (rcv, _) = crate::simulate::fluvial::receivers_ordered(
            &g,
            &g,
            n,
            n,
            mpp,
            crate::simulate::fluvial::Scatter::new(f.extent, mpp, 0, ROUTING_DEFAULT_SEED),
        );
        let mut course = vec![false; n * n];
        let mut i = 14 * n + 80;
        while raised[i] {
            course[i] = true;
            assert_ne!(rcv[i] as usize, i);
            i = rcv[i] as usize;
        }
        let steps = course.iter().filter(|&&c| c).count();
        let run = longest_grid_line(&course, n, n);
        assert!(
            steps > 60 && run < 24,
            "{steps} cells, straight run of {run}"
        );
    }

    #[test]
    fn flow_accumulates_downhill() {
        let e = Extent::square(16.0);
        let f = Field::from_fn(16, 16, e, |x, _| (16 - x) as f32);
        let acc = flow_accumulation(&f, false, DRAINAGE_SEED);
        assert!(acc.get(15, 8) > acc.get(0, 8));
        assert_eq!(acc.get(0, 8), 1.0);
        let total: f32 = acc.data.iter().sum();
        assert!(total >= 256.0);
    }

    #[test]
    fn with_few_outlets_every_cell_still_drains_off_the_map() {
        // Rough hills with closed hollows: water may leave only at the outlets, so every other
        // cell, the rest of the border included, needs a way down to one of them.
        let n = 96usize;
        let e = Extent::square(3840.0);
        let fr = crate::noise::Fractal {
            octaves: 5,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 11,
        };
        let f = Field::from_fn(n as u32, n as u32, e, |x, y| {
            300.0 * fr.fbm(x as f32 / 30.0, y as f32 / 30.0)
        });
        let noise = DrainageNoise::new(f.w, f.h, f.extent, 3);
        let (surface, outlet, _) =
            breached_surface_outlets(&f, &noise, 300.0, usize::MAX, 0.0, None);
        let on_border = |i: usize| {
            let (x, y) = (i % n, i / n);
            x == 0 || y == 0 || x == n - 1 || y == n - 1
        };
        let outlets: Vec<usize> = (0..n * n).filter(|&i| outlet[i]).collect();
        let border = (0..n * n).filter(|&i| on_border(i)).count();
        assert!(!outlets.is_empty() && outlets.iter().all(|&i| on_border(i)));
        assert!(outlets.len() < border / 4, "{} outlets", outlets.len());
        for i in (0..n * n).filter(|&i| !outlet[i]) {
            let (x, y) = ((i % n) as i64, (i / n) as i64);
            let lower = (-1..=1i64).any(|dy| {
                (-1..=1i64).any(|dx| {
                    let (nx, ny) = (x + dx, y + dy);
                    (0..n as i64).contains(&nx)
                        && (0..n as i64).contains(&ny)
                        && surface.data[ny as usize * n + nx as usize] < surface.data[i]
                })
            });
            assert!(lower, "cell {x},{y} holds its water");
        }
        // Same input, same surface.
        let again = breached_surface_outlets(&f, &noise, 300.0, usize::MAX, 0.0, None);
        assert_eq!(again.1, outlet);
        assert!(
            again
                .0
                .data
                .iter()
                .zip(&surface.data)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
    }
}
