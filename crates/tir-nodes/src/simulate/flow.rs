//! Depression filling (Priority-Flood, Barnes, Lehman & Mulla, Computers & Geosciences 2014)
//! and flow accumulation (D8 after O'Callaghan & Mark 1984; MFD after Freeman 1991), all
//! implemented from the papers.

use crate::shapes::node;
use crate::util::*;
use rayon::prelude::*;
use std::cmp::{Ordering, Reverse};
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

/// Wavelength of the meanders water takes across flats (metres).
const MEANDER_M: f32 = 500.0;
/// Height of the low relief laid over the ground for routing (metres).
const RELIEF_M: f32 = 6.0;
/// Rise of a drained flat per cell of distance from its outlet (metres).
const FLAT_RISE: f32 = 0.02;

/// The world-position noise [`breached_surface`] lays over a grid. It depends only on the grid,
/// so a simulation that drains the same grid many times builds it once.
pub struct DrainageNoise {
    relief: Vec<f32>,
    pot: Vec<f32>,
}

impl DrainageNoise {
    pub fn new(w: u32, h: u32, extent: Extent, seed: u32) -> Self {
        let mpp = extent.metres_per_px(w).max(1e-6);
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
            (p[0] / MEANDER_M, p[1] / MEANDER_M)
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
    breached_surface_with(f, &DrainageNoise::new(f.w, f.h, f.extent, seed))
}

/// [`breached_surface`] with the noise built in advance.
pub fn breached_surface_with(f: &Field, noise: &DrainageNoise) -> Field {
    let (w, h) = (f.w as usize, f.h as usize);
    let ground = routing_ground(f, noise);
    let (out, parent, order) = flood(&ground, w, h, &noise.pot, None);
    carved(f, out, &parent, &order)
}

/// [`breached_surface_with`] where water leaves the map only at outlets: the border cells whose
/// catchment on the surface flooded from the whole border covers at least `min_cells` cells,
/// and always the one with the largest catchment. The rest of the border drains as the
/// interior does, into the map and along it to an outlet, as the land beyond the map's edge
/// would carry it. Returns the surface and which cells are outlets.
pub fn breached_surface_outlets(
    f: &Field,
    noise: &DrainageNoise,
    min_cells: f32,
) -> (Field, Vec<bool>) {
    let (w, h) = (f.w as usize, f.h as usize);
    let ground = routing_ground(f, noise);
    let (_, parent, order) = flood(&ground, w, h, &noise.pot, None);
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
    let (out, parent, order) = flood(&ground, w, h, &noise.pot, Some(&outlet));
    (carved(f, out, &parent, &order), outlet)
}

/// The ground breached routing floods: `f` with the low relief of `noise` on gentle slopes.
fn routing_ground(f: &Field, noise: &DrainageNoise) -> Vec<f32> {
    let (w, h) = (f.w as usize, f.h as usize);
    let mpp = f.extent.metres_per_px(f.w).max(1e-6);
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
/// starts at every border cell, or at the cells `seeds` marks.
fn flood(
    ground: &[f32],
    w: usize,
    h: usize,
    pot: &[f32],
    seeds: Option<&[bool]>,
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
                let step = if dx != 0 && dy != 0 {
                    std::f32::consts::SQRT_2
                } else {
                    1.0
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
/// the [`breached_surface`] as Erosion and Rivers route: down the real ground, and out of
/// hollows along their carved course. `drainage` seeds the routing noise ([`drainage_seed`]).
pub fn flow_accumulation(f: &Field, multi: bool, drainage: u32) -> Field {
    let filled = breached_surface(f, drainage);
    let (w, h) = (filled.w as usize, filled.h as usize);
    let n = w * h;
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        filled.data[b]
            .partial_cmp(&filled.data[a])
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.cmp(&b))
    });
    let mut acc = vec![1.0f32; n];
    for &i in &order {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        let hc = filled.data[i];
        let mut slopes = [0.0f32; 8];
        let mut targets = [usize::MAX; 8];
        let mut total = 0.0;
        let mut best = 0usize;
        let mut k = 0;
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    k += 1;
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                let dist = if dx != 0 && dy != 0 {
                    std::f32::consts::SQRT_2
                } else {
                    1.0
                };
                let s = (hc - filled.data[j]) / dist;
                if s > 0.0 {
                    slopes[k] = s;
                    targets[k] = j;
                    total += s;
                    if s > slopes[best] || targets[best] == usize::MAX {
                        best = k;
                    }
                }
                k += 1;
            }
        }
        if total <= 0.0 {
            continue;
        }
        if multi {
            for k in 0..8 {
                if targets[k] != usize::MAX {
                    acc[targets[k]] += acc[i] * slopes[k] / total;
                }
            }
        } else {
            acc[targets[best]] += acc[i];
        }
    }
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: acc,
    }
}

node!(
    FillSinks,
    NodeSchema::new(
        "fill_sinks",
        "Fill Sinks",
        "Simulate",
        "Fills hollows that would trap water, so lakes become flat and rivers can flow out."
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
            "Hollows deeper than this are left as lakes rather than filled.",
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
        let maxd = p_f32(p, "max_depth");
        let out = zip(&filled, src, |f, s| if f - s > maxd { s } else { f });
        let lakes = zip(&filled, src, |f, s| f - s);
        let (_, mx) = lakes.min_max();
        let lakes = lakes.map(move |v| {
            if mx > 0.0 {
                (v / mx).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        Ok(vec![height(out), mask(lakes)])
    }
);

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tir_core::Extent;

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
        let (surface, outlet) = breached_surface_outlets(&f, &noise, 300.0);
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
        let again = breached_surface_outlets(&f, &noise, 300.0);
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
