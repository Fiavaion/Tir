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
/// A river's bank steeper than this is a cliff the carving left, and is cut back to it
/// (radians); see `taper_carving`.
const BANK_CLIFF: f32 = 1.31; // 75°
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

/// The lowest value a cell may take that rises no more than `f` per cell from its neighbours
/// along x (the lower of them, `a`) and along y (`b`): the upwind update of the eikonal equation
/// |grad u| = f (Godunov). Unlike a chamfer step to each of the 8 neighbours, it is exact for
/// a front at any angle to the grid, so a limit swept with it rounds into circles and straight
/// lines at any angle instead of octagons. Never more than `f` above `a` or `b`.
fn eikonal_step(a: f32, b: f32, f: f32) -> f32 {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    if !lo.is_finite() {
        return f32::INFINITY;
    }
    if !hi.is_finite() || hi - lo >= f {
        lo + f
    } else {
        0.5 * (lo + hi + (2.0 * f * f - (hi - lo) * (hi - lo)).sqrt())
    }
}

/// Visit every cell in the four raster orders (fast sweeping), twice over.
fn sweep(w: usize, hh: usize, mut visit: impl FnMut(usize, usize)) {
    for _ in 0..2 {
        for (fx, fy) in [(false, false), (true, false), (false, true), (true, true)] {
            for j in 0..hh {
                let y = if fy { hh - 1 - j } else { j };
                for i in 0..w {
                    let x = if fx { w - 1 - i } else { i };
                    visit(x, y);
                }
            }
        }
    }
}

/// The lower of the two neighbours of (`x`, `y`) along x and along y of `v(c)`; infinite where
/// there is none (`v` returns infinity for a neighbour that does not count).
fn upwind(x: usize, y: usize, w: usize, hh: usize, v: impl Fn(usize) -> f32) -> (f32, f32) {
    let c = y * w + x;
    let a = if x > 0 { v(c - 1) } else { f32::INFINITY }.min(if x + 1 < w {
        v(c + 1)
    } else {
        f32::INFINITY
    });
    let b = if y > 0 { v(c - w) } else { f32::INFINITY }.min(if y + 1 < hh {
        v(c + w)
    } else {
        f32::INFINITY
    });
    (a, b)
}

/// Lower each bank cell so the ground rises from the river no steeper than `limit[c]` (rise
/// over run), measured away from the river (from cells nearer it, `dist` in cells): an eikonal
/// sweep, so the limit is the same in every direction. Ground that already rises more gently
/// is left alone, so nothing is dug out of gentle land, and nothing is ever raised.
fn limit_bank_slope(mut h: Field, limit: &[f32], dist: &[f32], mpp: f32) -> Field {
    let (w, hh) = (h.w as usize, h.h as usize);
    if !limit.iter().any(|l| l.is_finite()) {
        return h;
    }
    let u = &mut h.data;
    sweep(w, hh, |x, y| {
        let c = y * w + x;
        if !limit[c].is_finite() {
            return;
        }
        let (a, b) = upwind(x, y, w, hh, |nb| {
            if dist[nb] < dist[c] {
                u[nb]
            } else {
                f32::INFINITY
            }
        });
        let v = eikonal_step(a, b, limit[c] * mpp);
        if v < u[c] {
            u[c] = v;
        }
    });
    h
}

/// Walls of a cut: where a channel is cut through the ground, the land beside it is lowered so
/// it rises from the carving (`height` below `src`) no steeper than `rise[c]` (rise over run;
/// infinite where there are no walls). An eikonal sweep from the carved cells, so the walls
/// are the same in every direction and run smoothly along the river, whichever course cell is
/// nearest; nothing is raised. Off the channels (`rmask` under 1) no cell is lowered below the
/// water of its own nearest river (`level`) plus 0.3 m, so a stream beside a cut is never left
/// perched above it (see [`taper_carving`]).
#[allow(clippy::too_many_arguments)]
fn raise_walls(
    height: &mut [f32],
    src: &[f32],
    rise: &[f32],
    rmask: &[f32],
    level: &[f32],
    w: usize,
    hh: usize,
    mpp: f32,
) {
    if !rise.iter().any(|r| r.is_finite()) {
        return;
    }
    let mut wall: Vec<f32> = height
        .iter()
        .zip(src)
        .map(|(&h, &s)| if h < s - 0.01 { h } else { f32::INFINITY })
        .collect();
    sweep(w, hh, |x, y| {
        let c = y * w + x;
        if !rise[c].is_finite() {
            return;
        }
        let (a, b) = upwind(x, y, w, hh, |nb| wall[nb]);
        let mut v = eikonal_step(a, b, rise[c] * mpp);
        if rmask[c] < 1.0 {
            v = v.max(level[c] + 0.3);
        }
        if v < wall[c] {
            wall[c] = v;
        }
    });
    for (h, v) in height.iter_mut().zip(wall) {
        *h = h.min(v);
    }
}

/// The lowest a cell may stand under the rule of [`taper_carving`]: no more than `f` per cell
/// above the ground beside it (`h`), plus the rise the land (`src`) has towards it. That is the
/// looser of two eikonal limits, one on the height and one on how deep it is carved.
fn taper_bound(x: usize, y: usize, w: usize, hh: usize, h: &[f32], src: &[f32], f: f32) -> f32 {
    let (a, b) = upwind(x, y, w, hh, |nb| h[nb]);
    let (da, db) = upwind(x, y, w, hh, |nb| h[nb] - src[nb]);
    eikonal_step(a, b, f).max(src[y * w + x] + eikonal_step(da, db, f))
}

/// Make the carving end in walls no steeper than a cut's (`WALL_MAX`) instead of in a cliff.
///
/// Where the land beside a river stands far higher than the ground at the river (the side of a
/// deep hollow the river crosses on its floor, land nearer another course, the rim of a cut)
/// the carving can stop at an edge and leave a cliff as high as the land above it. Here a cell
/// may rise above the ground beside it by at most the rise the land had there plus a
/// `WALL_MAX` wall, so the carving never adds more than a 60° rise to the slope the land
/// already had: the cut fades out over a wall instead of ending at an edge. The limit is swept
/// as an eikonal (the same in every direction), not cell to cell along 8 directions. Land that
/// was not carved beside it, or that already stood lower, is left alone, and channels
/// (`rmask` 1) keep their beds. A river's banks (`rmask` between 0 and 1) keep the shape the river gave
/// them unless they stand as a cliff steeper than `BANK_CLIFF`: their heights decide whether a
/// river sits above the land beside it (perched), so a steep bank is left as it is and only a
/// sheer one is cut back, to `BANK_CLIFF`.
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
    let fall = WALL_MAX.tan() * mpp;
    if height.iter().zip(src).all(|(&h, &s)| h >= s - fall) {
        return;
    }
    // Lower the land above the carving; `held` marks cells a river's level kept up.
    let mut held = vec![false; n];
    let cliff = BANK_CLIFF.tan() * mpp;
    sweep(w, hh, |x, y| {
        let c = y * w + x;
        if rmask[c] >= 1.0 {
            return;
        }
        let rise = if rmask[c] > 0.0 { cliff } else { fall };
        let v = taper_bound(x, y, w, hh, height, src, rise);
        if v < height[c] {
            let floor = level[c] + 0.3;
            if v < floor {
                held[c] = true;
            }
            height[c] = height[c].min(v.max(floor));
        }
    });
    if !held.iter().any(|&b| b) {
        return;
    }
    // Below a cell kept up by its river the cut's wall cannot rise to it, so the land on the
    // cut's side is raised back (never above the land it was carved from) until it climbs to
    // that cell at no more than the same wall. The same sweep on the heights turned upside
    // down: `sunk` is minus the raised height.
    let mut sunk: Vec<f32> = (0..n)
        .map(|c| if held[c] { -height[c] } else { f32::INFINITY })
        .collect();
    let deep: Vec<f32> = src.iter().map(|s| -s).collect();
    sweep(w, hh, |x, y| {
        let c = y * w + x;
        if rmask[c] >= 1.0 {
            return;
        }
        let v = (-taper_bound(x, y, w, hh, &sunk, &deep, fall)).min(src[c]);
        if v > -sunk[c] && v > height[c] {
            sunk[c] = -v;
        }
    });
    for (h, s) in height.iter_mut().zip(sunk) {
        *h = h.max(-s);
    }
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
    let mpp = mask.extent.metres_per_px(mask.w).max(1e-6);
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
    let mpp = ground.extent.metres_per_px(ground.w).max(1e-6);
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
/// left.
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
        .map(|c| free[c] && perched_on(ground, steepest, c, mpp))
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
            .map(|c| guided[c] && inside[c] && !free_high[c] && perched_on(ground, &rcv, c, mpp))
            .collect();
        // Whether the way down from a cell reaches one: receivers come first in order.
        let mut reaches = vec![false; n];
        for &i in &order {
            let i = i as usize;
            let r = rcv[i] as usize;
            reaches[i] = high[i] || (r != i && reaches[r]);
        }
        let undo: Vec<usize> = (0..n)
            .filter(|&i| reaches[i] && rcv[i] != steepest[i])
            .collect();
        if undo.is_empty() {
            return rcv;
        }
        for i in undo {
            rcv[i] = steepest[i];
        }
    }
}

/// Whether cell `i` stands more than `GUIDE_PERCHED_M` above the lowest ground within
/// `GUIDE_LOW_REACH_M` across the way water runs from it, three steps on along `rcv` (as the
/// water check measures a perched river).
fn perched_on(ground: &Field, rcv: &[u32], i: usize, mpp: f32) -> bool {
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
    let steps = (GUIDE_LOW_REACH_M / mpp).ceil().max(1.0) as i32;
    (1..=steps).any(|t| {
        [-1.0f32, 1.0].iter().any(|side| {
            let s = t as f32 * side;
            let sx = (x + px * s).round().clamp(0.0, ground.w as f32 - 1.0) as u32;
            let sy = (y + py * s).round().clamp(0.0, ground.h as f32 - 1.0) as u32;
            ground.get(sx, sy) < floor
        })
    })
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

/// Course cells either side of a point over which a river's centre line and attributes are
/// averaged: enough to round the 45° steps of steepest-descent routing into a smooth line.
const LINE_STEPS: usize = 4;
/// Points of the centre line a cell looks up and down a course from the course cells nearest it.
const LINE_LOOK: usize = 2;
/// Distances (cells) at which a cell beside a wide channel also looks for courses, in eight
/// directions, out to twice the channel's half width: another course's channel can reach it
/// though a nearer course lies between.
const RINGS: [i64; 11] = [2, 3, 4, 6, 8, 11, 16, 23, 32, 45, 64];
/// Most stretches of centre line a cell is carved for.
const MAX_NEAR: usize = 9 * (2 * LINE_LOOK + 1) + RINGS.len() * 8 * 3;
/// No point (see [`CentreLine`]).
const NO_PT: u32 = u32::MAX;

/// A point of a river's centre line: a course cell's position (in cells) and the river's
/// attributes there, averaged along the course.
#[derive(Clone, Copy)]
struct LinePt {
    x: f32,
    y: f32,
    /// Water level; never rises downstream.
    level: f32,
    half: f32,
    dep: f32,
    /// The ground under the course.
    ground: f32,
    /// Rise over run of the walls of a cut here ([`wall_slope`]).
    wall: f32,
    /// The next point downstream (its own index where the course ends).
    next: u32,
    /// The next point upstream along the biggest course flowing in ([`NO_PT`] at a source).
    up: u32,
}

/// The rivers' centre lines: one point per course cell, joined downstream.
struct CentreLine {
    pts: Vec<LinePt>,
    /// Each cell's point ([`NO_PT`] off the courses).
    id: Vec<u32>,
}

impl CentreLine {
    #[allow(clippy::too_many_arguments)]
    fn new(
        src: &Field,
        inside: &[bool],
        rcv: &[u32],
        area: &[f32],
        half: &[f32],
        dep: &[f32],
        level: &[f32],
        lake: &[u32],
        order: &[u32],
    ) -> Self {
        let (w, n) = (src.w as usize, inside.len());
        let mut id = vec![NO_PT; n];
        let cells: Vec<usize> = (0..n).filter(|&i| inside[i]).collect();
        for (p, &i) in cells.iter().enumerate() {
            id[i] = p as u32;
        }
        let next: Vec<u32> = cells
            .iter()
            .enumerate()
            .map(|(p, &i)| {
                let r = rcv[i] as usize;
                if r != i && inside[r] { id[r] } else { p as u32 }
            })
            .collect();
        // Upstream along the biggest course flowing in (ties to the lower cell index).
        let mut up = vec![NO_PT; cells.len()];
        for (p, &i) in cells.iter().enumerate() {
            let q = next[p] as usize;
            if q != p && (up[q] == NO_PT || area[i] > area[cells[up[q] as usize]]) {
                up[q] = p as u32;
            }
        }
        let mpp = src.extent.metres_per_px(src.w).max(1e-6);
        let mut pts: Vec<LinePt> = cells
            .par_iter()
            .enumerate()
            .map(|(p, &i)| {
                // The same number of points either way, so a course's ends stay put.
                let mut down = [0u32; LINE_STEPS];
                let mut upw = [0u32; LINE_STEPS];
                let (mut nd, mut nu) = (0, 0);
                let mut q = p;
                while nd < LINE_STEPS && next[q] as usize != q {
                    q = next[q] as usize;
                    down[nd] = q as u32;
                    nd += 1;
                }
                q = p;
                while nu < LINE_STEPS && up[q] != NO_PT {
                    q = up[q] as usize;
                    upw[nu] = q as u32;
                    nu += 1;
                }
                let m = nd.min(nu);
                let mut acc = [0.0f64; 7];
                let mut total = 0.0f64;
                let mut add = |c: usize, wt: f64| {
                    let vals = [
                        (c % w) as f64,
                        (c / w) as f64,
                        level[c] as f64,
                        half[c] as f64,
                        dep[c] as f64,
                        src.data[c] as f64,
                        wall_slope(src, c, src.data[c] - level[c]) as f64,
                    ];
                    for (a, v) in acc.iter_mut().zip(vals) {
                        *a += wt * v;
                    }
                    total += wt;
                };
                add(i, (LINE_STEPS + 1) as f64);
                for k in 0..m {
                    let wt = (LINE_STEPS - k) as f64;
                    add(cells[down[k] as usize], wt);
                    add(cells[upw[k] as usize], wt);
                }
                let v = |k: usize| (acc[k] / total) as f32;
                // A lake is flat; elsewhere the averaged level never lifts the water above
                // its own level (the banks hold that).
                let lv = if lake[i] != NO_LAKE {
                    level[i]
                } else {
                    v(2).min(level[i])
                };
                LinePt {
                    x: v(0),
                    y: v(1),
                    level: lv,
                    half: v(3).max(mpp * 0.75),
                    dep: v(4),
                    ground: v(5),
                    wall: v(6),
                    next: next[p],
                    up: up[p],
                }
            })
            .collect();
        // Water never climbs: donors come before receivers in reverse order.
        for &i in order.iter().rev() {
            let p = id[i as usize];
            if p == NO_PT {
                continue;
            }
            let q = pts[p as usize].next as usize;
            if q != p as usize {
                pts[q].level = pts[q].level.min(pts[p as usize].level);
            }
        }
        CentreLine { pts, id }
    }
}

/// What carving gives one cell (see [`CarveCtx::carve`]).
struct Carved {
    height: f32,
    rmask: f32,
    gorge: f32,
    bank_limit: f32,
    dist: f32,
    level: f32,
    outside: f32,
    drop: f32,
    /// Rise over run of the walls of a cut at the cell (infinite: no walls).
    wall_rise: f32,
}

/// Everything [`CarveCtx::carve`] needs to carve a cell.
struct CarveCtx<'a> {
    src: &'a Field,
    land: &'a Field,
    line: &'a CentreLine,
    idx: &'a [u32],
    pool: &'a [u32],
    bank: f32,
    valley: f32,
    fill: f32,
    bank_noise: f32,
    bank_seed: u32,
    mpp: f32,
}

impl CarveCtx<'_> {
    /// Carve cell (`x`, `y`) for the stretches of centre line near it: those from the course
    /// cells nearest it and its eight neighbours, and `LINE_LOOK` points up and down from each,
    /// and beside a wide channel those nearest cells on `RINGS` around it.
    /// Each stretch, from a point to the next downstream, gives a cross-section from the
    /// distance to it and the attributes where the cell projects onto it; the cell takes the
    /// lowest.
    fn carve(&self, x: usize, y: usize) -> Carved {
        let (src, line) = (self.src, self.line);
        let (w, hh) = (src.w as usize, src.h as usize);
        let c = y * w + x;
        let mpp = self.mpp;
        let mut cand = [0u32; MAX_NEAR];
        let mut nc = 0;
        let mut push = |p: u32| {
            if !cand[..nc].contains(&p) {
                cand[nc] = p;
                nc += 1;
            }
        };
        let mut widest = 0.0f32;
        for dy in -1..=1i64 {
            for dx in -1..=1i64 {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= hh as i64 {
                    continue;
                }
                let p0 = line.id[self.idx[ny as usize * w + nx as usize] as usize];
                push(p0);
                let mut q = p0;
                for _ in 0..LINE_LOOK {
                    q = line.pts[q as usize].next;
                    push(q);
                }
                q = p0;
                for _ in 0..LINE_LOOK {
                    q = line.pts[q as usize].up;
                    if q == NO_PT {
                        break;
                    }
                    push(q);
                }
                widest = widest.max(line.pts[p0 as usize].half);
            }
        }
        let reach = (2.0 * widest / mpp).ceil() as i64;
        for &r in RINGS.iter().take_while(|&&r| r <= reach) {
            let s = (r as f32 * std::f32::consts::FRAC_1_SQRT_2).round() as i64;
            for (dx, dy) in [
                (r, 0),
                (-r, 0),
                (0, r),
                (0, -r),
                (s, s),
                (s, -s),
                (-s, s),
                (-s, -s),
            ] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= hh as i64 {
                    continue;
                }
                let p0 = line.id[self.idx[ny as usize * w + nx as usize] as usize];
                let pt = &line.pts[p0 as usize];
                push(p0);
                push(pt.next);
                if pt.up != NO_PT {
                    push(pt.up);
                }
            }
        }
        // Bank roughness: the valley floor's width and the banks' steepness wander along the
        // river (noise in world coordinates), so the line where the bank meets the land does
        // not run at one distance from the water.
        let [wx, wy] = src.extent.world_at(x as u32, y as u32, src.w, src.h);
        let rough = |k: u32| {
            Fractal {
                octaves: 3,
                lacunarity: 2.0,
                gain: 0.5,
                seed: self.bank_seed.wrapping_add(k),
            }
            .fbm(wx / BANK_NOISE_M, wy / BANK_NOISE_M)
                * self.bank_noise
        };
        let (r0, r1, r2) = (rough(0), rough(1), rough(2));
        let here = src.data[c];
        let (cx, cy) = (x as f32, y as f32);
        let mut out = Carved {
            height: here,
            rmask: 0.0,
            gorge: 0.0,
            bank_limit: f32::INFINITY,
            dist: f32::INFINITY,
            level: 0.0,
            outside: 0.0,
            drop: 0.0,
            wall_rise: f32::INFINITY,
        };
        // (distance in metres, level, half width, wall rise) per stretch.
        let mut near = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); MAX_NEAR];
        for (k, &p) in cand[..nc].iter().enumerate() {
            let a = &line.pts[p as usize];
            let b = &line.pts[a.next as usize];
            let (ex, ey) = (b.x - a.x, b.y - a.y);
            let len2 = ex * ex + ey * ey;
            let t = if len2 > 1e-12 {
                (((cx - a.x) * ex + (cy - a.y) * ey) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (cx - a.x - t * ex).hypot(cy - a.y - t * ey) * mpp;
            let at = |f: fn(&LinePt) -> f32| f(a) + (f(b) - f(a)) * t;
            let lv = at(|p| p.level);
            let hw = at(|p| p.half);
            let dp = at(|p| p.dep);
            let vw = vw_of(hw, self.valley) * (1.0 + 0.8 * r0).max(0.3);
            // Only where the level was lowered below the course's own (out of a hollow, over a
            // rim) is the channel a cut through the ground, with walls; a channel as deep as
            // its Depth asks keeps its own banks. How far it was lowered eases the one into
            // the other. In a cut the banks are no steeper than its walls.
            let ground = at(|p| p.ground);
            let cutting = smoothstep(0.5, 1.5, ground - dp * (1.0 - self.fill) - lv);
            let wall = at(|p| p.wall);
            let bank = self.bank * (1.0 + 0.6 * r1).max(0.4);
            let bank = bank + (bank.min(wall) - bank) * cutting;
            // The channel's rim: where its bed meets the banks, at least 0.3 m above the water.
            let rim = lv + (dp * (1.0 - self.fill)).max(0.3);
            let top = rim + (vw - hw) * bank;
            let cut = (ground - top).max(0.0) * cutting;
            // The walls rise from the top of the banks to the ground: as steep as `wall` for
            // as far as the old cut reached (1.5 × its depth over the wall), then steepening
            // fast, so they never reach far beyond. Swept after the carving ([`raise_walls`]).
            let rise = if cut > 0.0 {
                let reach = 1.5 * cut / wall;
                wall * (1.0 + ((d - vw).max(0.0) / reach).powi(2))
            } else {
                f32::INFINITY
            };
            near[k] = (d, lv, hw, rise);
            let (h, rm, g) = if d <= hw {
                let s = d / hw;
                let bed = lv - dp * self.fill;
                (bed + (rim - bed) * s * s, 1.0, 0.0)
            } else if d < vw {
                let h = rim + (d - hw) * bank;
                // A cut through a rim keeps its whole cross-section: banks and walls up to
                // the ground, not just the channel.
                let g = cut.min(1.0) * (here - h).clamp(0.0, 1.0);
                (h, (1.0 - (d - hw) / hw.max(1.0)).clamp(0.0, 1.0), g)
            } else {
                (f32::INFINITY, 0.0, 0.0)
            };
            out.height = out.height.min(h);
            out.rmask = out.rmask.max(rm);
            out.gorge = out.gorge.max(g);
            out.dist = out.dist.min(d);
        }
        // A course cell is always cut to its own bed: the water's way down is never dammed,
        // even where the smoothed line passes further from it than the flat of the bed.
        let own = line.id[c];
        if own != NO_PT {
            let p = &line.pts[own as usize];
            out.height = out.height.min(p.level - p.dep * self.fill);
            out.rmask = 1.0;
        }
        let near = &near[..nc];
        let d = out.dist;
        let &(_, level, hw, rise) = near.iter().find(|n| n.0 == d).expect("a nearest stretch");
        out.wall_rise = rise;
        out.level = level;
        out.dist = d / mpp;
        if d > hw {
            // Where the channel is cut into a valley side, its bank would stand as a cliff at
            // one distance from the water along the whole river; the bank slope limit (after
            // the carving) lays it back. The angle wanders with the bank roughness, and how
            // far back the bank is laid wanders too, so its top edge is no line either.
            let reach = BANK_SLOPE_REACH * hw * (1.0 + 1.2 * r0).clamp(0.3, 2.0);
            let o = (d - hw) / reach.max(mpp);
            if o < 1.0 {
                let around = self.land.slope_deg(x as u32, y as u32).to_radians().tan();
                let angle =
                    BANK_SLOPE_MIN + (BANK_SLOPE_MAX - BANK_SLOPE_MIN) * (0.5 + r2).clamp(0.0, 1.0);
                let t = angle.to_radians().tan().max(around * 1.1);
                let ease = ((o - 0.5) / 0.5).max(0.0);
                out.bank_limit = t * (1.0 + 30.0 * ease * ease);
            }
        }
        // How far the water surface is extrapolated away from the channel; it slopes down
        // there (later) so it stays hidden under the banks instead of flooding the next valley.
        if self.pool[c] == NO_LAKE {
            let o = (d - hw).max(0.0);
            out.outside = o;
            out.drop = o * 0.12 + (d - vw_of(hw, self.valley) * 2.0).max(0.0).powi(2) * 0.05;
        }
        out
    }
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
/// `seed` picks the routing across flats and the bank roughness ([`stream_seeds`]). A `guide`
/// steers the courses near it along it where that is still downhill ([`guided_receivers`]).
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
    let guide = guide.filter(|g| g.strength > 0.0);
    let (drainage, bank_seed) = stream_seeds(seed);
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.extent.metres_per_px(src.w).max(1e-6);
    // Hollows are measured on the plainly filled surface. Courses follow the real ground
    // downhill and leave every hollow through a cut in its rim; across flats they meander
    // instead of ruling grid lines.
    let filled = fill_sinks(src, 0.0);
    let route = breached_surface(src, drainage);
    let (mut rcv, _) = receivers(&route.data, w, hh, mpp);
    let a0 = min_area_m2.max(mpp * mpp);
    if let Some(g) = guide {
        let pull = guide_pull(g.mask, 0.5 * g.width);
        let follow = 1.0 - (1.0 - GUIDE_FOLLOW) * g.strength.min(1.0);
        let steered = guided_receivers(&route.data, &rcv, &pull, src, follow, w, hh);
        rcv = keep_off_benches(src, &rcv, steered, mpp, a0);
    }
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
    let line = CentreLine::new(
        src, &inside, &rcv, &area, &half, &dep, &level, &lake, &order,
    );
    // Each cell is carved for the stretches of centre line near it (those of the courses
    // nearest it and of its neighbours, a few points up and down each), and takes the lowest
    // of the cross-sections they give: every cross-section is a function of the distance to a
    // smooth line and of attributes that run smoothly along it, so nothing jumps where the
    // nearest course cell changes.
    let (_, idx) = nearest_to(&inside, w, hh);
    let hmin = src.min_max().0;
    let bank = 20.0f32.to_radians().tan();
    let land = gaussian_blur(src, BANK_LAND_BLUR);
    let mut height = src.data.clone();
    let mut rmask = vec![0.0f32; n];
    let mut gorge = vec![0.0f32; n];
    // Per cell, the steepest a bank may rise towards it (rise over run; infinite away from
    // the banks).
    let mut bank_limit = vec![f32::INFINITY; n];
    // Distance to the nearest centre line, in cells.
    let mut dist = vec![0.0f32; n];
    // The water level across the channel: the level on the nearest centre line, where the
    // cell projects onto it.
    let mut cross = vec![0.0f32; n];
    let mut outside = vec![0.0f32; n];
    let mut drop = vec![0.0f32; n];
    let mut wall_rise = vec![f32::INFINITY; n];
    let ctx = CarveCtx {
        src,
        land: &land,
        line: &line,
        idx: &idx,
        pool: &pool,
        bank,
        valley,
        fill,
        bank_noise,
        bank_seed,
        mpp,
    };
    height
        .par_chunks_mut(w)
        .zip(rmask.par_chunks_mut(w))
        .zip(gorge.par_chunks_mut(w))
        .zip(bank_limit.par_chunks_mut(w))
        .zip(dist.par_chunks_mut(w))
        .zip(cross.par_chunks_mut(w))
        .zip(outside.par_chunks_mut(w))
        .zip(drop.par_chunks_mut(w))
        .zip(wall_rise.par_chunks_mut(w))
        .enumerate()
        .for_each(|(y, ((((((((h, rm), g), bl), di), cr), ou), dr), wr))| {
            for x in 0..w {
                let o = ctx.carve(x, y);
                h[x] = h[x].min(o.height);
                rm[x] = o.rmask;
                g[x] = o.gorge;
                bl[x] = o.bank_limit;
                di[x] = o.dist;
                cr[x] = o.level;
                ou[x] = o.outside;
                dr[x] = o.drop;
                wr[x] = o.wall_rise;
            }
        });
    // Water never climbs along a course.
    settle_downstream(&mut cross, &inside, &rcv, &order);
    // Off the channels a cell may be carved for another river's stretch nearby, but never below
    // the water of its own nearest river (plus the 0.3 m its banks start above it): that would
    // leave its own river perched above the land beside it.
    for c in 0..n {
        if rmask[c] < 1.0 && height[c] < cross[c] + 0.3 {
            height[c] = src.data[c].min(cross[c] + 0.3);
        }
    }
    let water = cross.clone();
    let mk = |data: Vec<f32>| Field {
        w: src.w,
        h: src.h,
        extent: src.extent,
        data,
    };
    // A one-cell blur inside the channel smooths the cross-section where it meets the cell
    // grid.
    let rmask = mk(rmask);
    let raw = mk(height);
    let carved = gaussian_blur(&raw, 1.0);
    let keep = zip(&rmask, &gaussian_blur(&mk(gorge), 1.0), f32::max);
    let height = zip3(&mk(src.data.clone()), &carved, &keep, |s, c, m| {
        s + (c - s) * m
    });
    let mut height = zip(&height, &carved, |h, c| h.min(c.max(h - 1.0)));
    raise_walls(
        &mut height.data,
        &src.data,
        &wall_rise,
        &rmask.data,
        &cross,
        w,
        hh,
        mpp,
    );
    let height = limit_bank_slope(height, &bank_limit, &dist, mpp);
    // Under the water the blur must not lift the bed: in a narrow cut through steep ground it
    // would dam the channel. The bed there is hidden, so its staircase does not show.
    let mut height = zip3(
        &height,
        &raw,
        &rmask,
        |h, r, m| if m >= 1.0 { h.min(r) } else { h },
    );
    taper_carving(&mut height.data, &src.data, &rmask.data, &cross, w, hh, mpp);
    // The bed along a course never rises downstream (outside lakes): where the cell-by-cell
    // course and its smoothed centre line disagree about the ground, the course is cut down
    // to the bed upstream of it.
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
        "Carves river channels where enough land drains through, and gives them a water surface the viewport can draw. A Guide mask leads them along a line you drew, where the land lets water flow along it."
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
        ).key()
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
    ).key())
    .param(ParamSchema::float(
        "depth",
        "Depth",
        "Depth of the channel at the starting catchment.",
        Unit::Metres,
        0.5,
        100.0,
        5.0
    ).key())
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
        Ok(vec![height(r.height), height(r.water), mask(r.rivers), mask(r.depth)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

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
            assert!((0..w * h).all(|c| !perched_on(&ground, &s, c, 10.0)));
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
    fn a_deep_low_river_never_rises_out_of_its_lake() {
        // Deep basins, a deep channel and little water in it: the lake's level can fall far
        // below the land's lowest point, where the drawn water is held 50 m below it. A lake's
        // water must be held there too, or it stands below the river leaving it.
        for (pit, radius) in [(200.0, 30.0), (400.0, 30.0), (120.0, 12.0)] {
            let f = valley(pit, radius);
            let r = rivers(&f, 50.0 * 50.0, 20.0, 100.0, 0.3, 0.05, 30.0, 0.0, 1, None);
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
    fn a_lake_is_flat_even_beside_the_river_flowing_in() {
        // Rivers running down into hollows of several depths and widths, some over steep walls:
        // over every cell of a lake whose land lies below the lake's surface, the water is that
        // one level. Such cells near an inflow used to take the river's higher water instead,
        // tilting the lake up towards it.
        let mut lakes_seen = 0;
        for (pit, radius) in [(15.0, 8.0), (30.0, 12.0), (60.0, 10.0), (120.0, 25.0)] {
            let f = valley(pit, radius);
            let r = rivers(&f, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 30.0, 0.6, 1, None);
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
    ).key())
    .param(ParamSchema::float(
        "shore",
        "Shore width",
        "How far above the water the shore mask reaches.",
        Unit::Metres,
        0.0,
        500.0,
        20.0
    ).key()),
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
        let r = rivers(&src, 3.0e4, 30.0, 6.0, 0.3, 0.85, 30.0, 0.0, 1, None);
        let (w, h) = (128usize, 128usize);
        let mpp = 20.0f32;
        let cut = |i: usize| src.data[i] - r.height.data[i];
        let deepest = (0..w * h).map(cut).fold(0.0f32, f32::max);
        assert!(deepest > 150.0, "the rim is cut, {deepest:.0} m");
        // Beside the channel the carving adds no more than a cut's wall to the land's own
        // step between two cells.
        let limit = WALL_MAX.tan() * mpp + 0.5;
        let mut worst = 0.0f32;
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let i = y * w + x;
                for j in [i + 1, i + w] {
                    if r.rivers.data[i] > 0.0 || r.rivers.data[j] > 0.0 {
                        continue;
                    }
                    let step = (r.height.data[i] - r.height.data[j]).abs();
                    worst = worst.max(step - (src.data[i] - src.data[j]).abs());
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

#[cfg(test)]
mod continuous_tests {
    use super::*;
    use crate::simulate::fluvial::tests::fine_orientation;
    use tir_core::Extent;

    const N: u32 = 256;
    const CELL: f32 = 4.0;

    /// A valley falling 2% along a line through the map's centre at `deg` to the x axis, its
    /// sides rising 12% either side of the line (rounded over 20 m at the bottom), with bumps
    /// of a few metres on it (so the river cuts through some and its banks vary), 4 m cells.
    fn straight_valley(deg: f32) -> Field {
        let (s, c) = deg.to_radians().sin_cos();
        let bumps = crate::noise::Fractal {
            octaves: 4,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 3,
        };
        Field::from_fn(N, N, Extent::square(N as f32 * CELL), move |x, y| {
            let (px, py) = ((x as f32 - 127.5) * CELL, (y as f32 - 127.5) * CELL);
            let (u, v) = (px * c + py * s, -px * s + py * c);
            300.0 + 0.02 * u + 0.12 * (v * v + 400.0).sqrt() + 3.0 * bumps.fbm(u / 150.0, v / 150.0)
        })
    }

    fn carve(f: &Field, bank_noise: f32) -> RiverResult {
        rivers(f, 5.0e4, 25.0, 5.0, 0.3, 0.85, 30.0, bank_noise, 1, None)
    }

    /// Percent of cells (less a margin of `m`) that are kinks on straight lines, as the audit's
    /// metrics.py `linkink` counts them: the slope angle changes by more than 20° across two
    /// cells, and the kinks around lie along one line (structure-tensor coherence over 0.85).
    fn straight_kinks(f: &Field, m: usize) -> f32 {
        let (w, h) = (f.w as usize, f.h as usize);
        let cell = f.extent.metres_per_px(f.w);
        // numpy.gradient: central differences inside, one-sided at the edges.
        let grad = |z: &[f32], x: usize, y: usize| {
            let d = |a: usize, n: usize, at: &dyn Fn(usize) -> f32| {
                let (lo, hi) = (a.saturating_sub(1), (a + 1).min(n - 1));
                (at(hi) - at(lo)) / (hi - lo) as f32
            };
            (d(x, w, &|i| z[y * w + i]), d(y, h, &|j| z[j * w + x]))
        };
        let slope: Vec<f32> = (0..w * h)
            .map(|i| {
                let (gx, gy) = grad(&f.data, i % w, i / w);
                ((gx * gx + gy * gy).sqrt() / cell).atan().to_degrees()
            })
            .collect();
        let mut kink = vec![0.0f32; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                let ds = (slope[i + 1] - slope[i - 1])
                    .abs()
                    .max((slope[i + w] - slope[i - w]).abs());
                kink[i] = if ds > 20.0 { 1.0 } else { 0.0 };
            }
        }
        let field = |data: Vec<f32>| Field {
            w: f.w,
            h: f.h,
            extent: f.extent,
            data,
        };
        let dens = gaussian_blur(&field(kink.clone()), 3.0);
        let (mut jxx, mut jyy, mut jxy) = (vec![0.0; w * h], vec![0.0; w * h], vec![0.0; w * h]);
        for i in 0..w * h {
            let (jx, jy) = grad(&dens.data, i % w, i / w);
            jxx[i] = jx * jx;
            jyy[i] = jy * jy;
            jxy[i] = jx * jy;
        }
        let (jxx, jyy, jxy) = (
            gaussian_blur(&field(jxx), 6.0),
            gaussian_blur(&field(jyy), 6.0),
            gaussian_blur(&field(jxy), 6.0),
        );
        let (mut on, mut all) = (0usize, 0usize);
        for y in m..h - m {
            for x in m..w - m {
                let i = y * w + x;
                let (a, b, c) = (jxx.data[i], jyy.data[i], jxy.data[i]);
                let coh = ((a - b).powi(2) + 4.0 * c * c).sqrt() / (a + b + 1e-12);
                all += 1;
                on += usize::from(kink[i] > 0.0 && coh > 0.85);
            }
        }
        100.0 * on as f32 / all as f32
    }

    #[test]
    fn a_straight_valley_carves_alike_at_any_angle_to_the_grid() {
        // A river down a straight valley at 0°, 17° and 45° to the grid. Carved from single
        // nearest course cells along a staircase course, the channel came out combed across
        // the valley and ribbed along it. Fine relief is measured in the grid's frame (at 0°
        // the valley lies along the grid, so it is measured against the diagonals instead).
        for (deg, frame) in [(0.0f32, 45.0f64), (17.0, 0.0), (45.0, 0.0)] {
            let f = straight_valley(deg);
            let r = carve(&f, 0.6);
            assert!(
                r.rivers.data.iter().filter(|&&v| v >= 1.0).count() > 400,
                "a river at {deg}°"
            );
            let [lock, _, _] =
                fine_orientation(&r.height.data, N as usize, N as usize, 32, 10.0, frame);
            let kinks = straight_kinks(&r.height, 32);
            assert!(
                lock <= 1.15 && kinks <= 0.05,
                "a valley at {deg}°: axis-lock {lock:.2}, straight kinks {kinks:.3}%"
            );
        }
    }

    /// A valley curving through a quarter circle 600 m across about the map's bottom-left
    /// corner, falling 3% along it towards the bottom edge, its sides rising 12%.
    fn curved_valley() -> Field {
        Field::from_fn(N, N, Extent::square(N as f32 * CELL), |x, y| {
            let (dx, dy) = (x as f32 * CELL, N as f32 * CELL - y as f32 * CELL);
            let (r, phi) = (dx.hypot(dy), dy.atan2(dx));
            300.0 + 0.03 * 600.0 * phi + 0.12 * ((r - 600.0).powi(2) + 400.0).sqrt()
        })
    }

    #[test]
    fn a_curved_river_has_a_smooth_floor() {
        // Sections across the curved valley every 8 m along it, from upstream down. The floor
        // (the lowest point of each section) never rises downstream, and the shape of the
        // channel changes smoothly from one section to the next: no scallops where the
        // nearest course cell changes. Sections near a side stream are left out: the shape
        // changes there.
        let f = curved_valley();
        let r = rivers(&f, 1.5e5, 25.0, 5.0, 0.3, 0.85, 30.0, 0.0, 1, None);
        let n = (N * N) as usize;
        let pos = |i: usize| {
            (
                (i % N as usize) as f32 * CELL,
                (i / N as usize) as f32 * CELL,
            )
        };
        // Radius and angle about the bend's centre.
        let polar = |i: usize| {
            let (x, y) = pos(i);
            let dy = N as f32 * CELL - y;
            (x.hypot(dy), dy.atan2(x))
        };
        // The main river: down from where it starts on the valley floor.
        let start = (0..n)
            .filter(|&i| r.course[i] && (polar(i).0 - 600.0).abs() < 20.0)
            .max_by(|&a, &b| polar(a).1.total_cmp(&polar(b).1))
            .unwrap();
        let mut main = vec![false; n];
        let mut i = start;
        main[i] = true;
        while r.receiver[i] as usize != i {
            i = r.receiver[i] as usize;
            main[i] = true;
        }
        let others: Vec<(f32, f32)> = (0..n)
            .filter(|&i| r.course[i] && !main[i])
            .map(pos)
            .collect();
        let at = |px: f32, py: f32| r.height.sample(px, py);
        // The last section's floor and shape above its floor, and the one before's shape.
        let mut prev: Option<(f32, Vec<f32>)> = None;
        let mut prev2: Option<Vec<f32>> = None;
        let (mut worst_rise, mut worst_bend, mut sections) = (0.0f32, 0.0f32, 0);
        // From 60 m below where it starts.
        let mut phi = polar(start).1 - 0.1;
        while phi > 0.2 {
            let (s, c) = phi.sin_cos();
            let (mx, my) = (600.0 * c, N as f32 * CELL - 600.0 * s);
            if others.iter().any(|&(x, y)| (x - mx).hypot(y - my) < 60.0) {
                prev = None;
                prev2 = None;
                phi -= 8.0 / 600.0;
                continue;
            }
            let profile: Vec<f32> = (-20..=20)
                .map(|k| {
                    let rad = 600.0 + 2.0 * k as f32;
                    at(rad * c / CELL + 0.5, N as f32 - rad * s / CELL + 0.5)
                })
                .collect();
            let floor = profile.iter().cloned().fold(f32::INFINITY, f32::min);
            let rel: Vec<f32> = profile.iter().map(|p| p - floor).collect();
            if let Some((pf, prel)) = &prev {
                worst_rise = worst_rise.max(floor - pf);
                if let Some(pp) = &prev2 {
                    for k in 0..rel.len() {
                        worst_bend = worst_bend.max((pp[k] - 2.0 * prel[k] + rel[k]).abs());
                    }
                    sections += 1;
                }
                prev2 = Some(prel.clone());
            }
            prev = Some((floor, rel));
            phi -= 8.0 / 600.0;
        }
        assert!(sections > 25, "{sections} sections");
        assert!(
            worst_rise <= 0.05 && worst_bend <= 0.5,
            "the floor rises {worst_rise:.2} m downstream; the channel's shape jumps {worst_bend:.2} m between sections"
        );
    }
}
