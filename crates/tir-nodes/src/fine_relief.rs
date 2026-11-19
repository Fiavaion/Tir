//! Fine Relief: the relief a landscape has below the scale erosion simulations resolve. Real
//! hillsides are dissected by first-order gullies tens to a couple of hundred metres apart, with
//! spurs between them; gentle desert ground is rough with rubble, gravel bars and scrub mounds a
//! metre or few high. A grid of 5-10 m cells cut by a coarse erosion solve has neither, and reads
//! smooth next to a photograph.
//!
//! Gullies, from the geomorphology:
//! - Channels begin where the drainage area A and the slope S together pass a threshold,
//!   A·S² ≥ C (Montgomery & Dietrich, "Where do channels begin?", Nature 336, 1988; "Channel
//!   initiation and the problem of landscape scale", Science 255, 1992). Steep ground channels
//!   close to the divide, gentle ground only far down, and flats not at all. A is routed over
//!   the ground's form at the gullies' scale, spread over every lower neighbour on the hillslope
//!   and gathered into one channel downstream (multiple-flow routing, Quinn et al. 1991, as
//!   Erosion routes it).
//! - The spacing of first-order valleys is set by the balance of hillslope creep and channel
//!   incision (Perron, Kirchner & Dietrich, "Formation of evenly spaced ridges and valleys",
//!   Nature 460, 2009); it is the node's Gully spacing in metres. The hillslope length from a
//!   divide to a channel head is about half of it (Horton 1945: drainage density 1/(2 L)), so
//!   C is a strip one spacing wide and half a spacing long at a reference slope of 25°.
//! - Channel heads lie about one spacing apart (one candidate per spacing square, placed by
//!   world position and seed, highest first). Each gully follows the fall line of the ground's
//!   form down from its head, as water does, so gullies on a convex flank run apart and those in
//!   a hollow run together; a gully that meets another joins it, which makes the network
//!   dendritic. A head too close to a gully already drawn is dropped.
//! - Each gully deepens from nothing at its head over about a spacing, more on steep ground, and
//!   grades to the ground it runs out onto (a valley the erosion made, a flat, another gully):
//!   its bed never rises downstream and never cuts below that base, so it holds no water. It is
//!   cut as a V whose sides open at a fixed angle, so deeper gullies are wider, with rounded spurs
//!   between neighbours.
//!
//! Rubble: scattered mounds of a few metres across, as coppice dunes (nebkhas) form round desert
//! scrub and as blocks and hummocks lie on an ejecta blanket or a gravel plain (Cooke, Warren &
//! Goudie, *Desert Geomorphology*, 1993; Langford, "Nabkha (coppice dune) fields of south-central
//! New Mexico", J. Arid Environments 46, 2000: mounds 1-3 m high and 3-10 m across). Each mound
//! is a world-anchored Worley site with its own size and height, plus broader low hummocks.
//!
//! Everything is a function of world position, the ground and the seed, never of tiles or
//! threads. Gully beds fall all the way down their course, so this belongs before Rivers.

use crate::shapes::node;
use crate::simulate::flow::{breached_surface, drainage_seed};
use crate::simulate::fluvial::{area_from_water, hillslope_water_with, receivers, stack};
use crate::util::*;
use rayon::prelude::*;
use tir_core::hash::hash2;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(FineRelief);
}

/// Reference slope (tan 25°) at which a channel starts half a spacing below the divide.
const S_REF: f32 = 0.466;
/// Drainage area, in spacings squared, at which a channel starts at [`S_REF`]: a strip one
/// spacing wide and half a spacing long.
const HEAD_AREA: f32 = 0.5;
/// Drainage area, in spacings squared, of a valley the erosion solve made itself: a gully that
/// reaches one ends there.
const BIG_AREA: f32 = 40.0;
/// Slope (tan) below which no gully starts (4°) or runs on (1.5°).
const HEAD_SLOPE: f32 = 0.07;
const STOP_SLOPE: f32 = 0.026;
/// Distance from a gully, in spacings, within which no new head starts.
const HEAD_GAP: f32 = 0.5;
/// Distance from another gully, in spacings, at which a gully joins it.
const JOIN: f32 = 0.3;
/// Distance below its head, in spacings, over which a gully reaches its full depth.
const GROW: f32 = 3.0;
/// Longest gully, in spacings.
const MAX_LEN: f32 = 40.0;
/// Width of a full-depth gully at the top, in spacings: its sides open at depth / (half that).
const GULLY_WIDTH: f32 = 0.8;
/// Gully spacing, in cells, below which gullies fade out (too fine for the grid).
const MIN_CELLS: (f32, f32) = (3.0, 6.0);
/// Face layout (the `face_angle` setting): the steepness is judged over this many cells, faces
/// this many degrees under the setting are blended from the plan's layout to the face's, and
/// rubble standing out square to a face is raised at most this many times its height.
const FACE_BLUR_CELLS: f32 = 2.0;
const FACE_BLEND_DEG: f32 = 10.0;
const FACE_MAX_LIFT: f32 = 4.0;

/// Rubble at world (x, y): mounds `size` metres across on average, up to about `height`.
fn rubble(x: f32, y: f32, size: f32, height: f32, seed: u32) -> f32 {
    // Small mounds: the largest one covering the point (they do not pile on each other).
    let mound = |scale: f32, salt: u32| {
        let (u, v) = (x / scale, y / scale);
        let (ix, iy) = (u.floor() as i32, v.floor() as i32);
        let s = seed ^ salt;
        let mut top = 0.0f32;
        for oy in -1..=1 {
            for ox in -1..=1 {
                let (cx, cy) = (ix + ox, iy + oy);
                let px = cx as f32 + hash2(cx, cy, s);
                let py = cy as f32 + hash2(cx, cy, s ^ 0x5bd1_e995);
                // Radius 0.3..0.7 of a cell and height 0.25..1, larger mounds taller.
                let k = hash2(cx, cy, s ^ 0x2545_f491);
                let r = 0.3 + 0.4 * k;
                let hgt = 0.25 + 0.75 * k * hash2(cx, cy, s ^ 0x68e3_1da4).sqrt();
                let d2 = ((px - u) * (px - u) + (py - v) * (py - v)) / (r * r);
                if d2 < 1.0 {
                    let t = 1.0 - d2;
                    top = top.max(hgt * t * t);
                }
            }
        }
        top
    };
    height * (mound(size, 0x9e37_79b9) + 0.5 * mound(3.7 * size, 0x7f4a_7c15))
}

/// Rubble laid out on a face (see the `face_angle` setting): [`rubble`]'s mounds as lumps of a
/// solid pattern of (x, y, height `z`), so they are as big up a wall as along it; how far the
/// rock stands out from the face, square to it (m).
fn rubble_on_face(x: f32, y: f32, z: f32, size: f32, height: f32, seed: u32) -> f32 {
    let lump = |scale: f32, salt: u32| {
        let (u, v, t) = (x / scale, y / scale, z / scale);
        let (ix, iy, iz) = (u.floor() as i32, v.floor() as i32, t.floor() as i32);
        let mut top = 0.0f32;
        for oz in -1..=1 {
            for oy in -1..=1 {
                for ox in -1..=1 {
                    let (cx, cy, cz) = (ix + ox, iy + oy, iz + oz);
                    let s = seed ^ salt ^ (cz as u32).wrapping_mul(0x68e3_1da4);
                    let px = cx as f32 + hash2(cx, cy, s);
                    let py = cy as f32 + hash2(cx, cy, s ^ 0x5bd1_e995);
                    let pz = cz as f32 + hash2(cx, cy, s ^ 0x1b87_3593);
                    let k = hash2(cx, cy, s ^ 0x2545_f491);
                    let r = 0.3 + 0.4 * k;
                    let hgt = 0.25 + 0.75 * k * hash2(cx, cy, s ^ 0x68e3_1da4).sqrt();
                    let d2 =
                        ((px - u) * (px - u) + (py - v) * (py - v) + (pz - t) * (pz - t)) / (r * r);
                    if d2 < 1.0 {
                        let t = 1.0 - d2;
                        top = top.max(hgt * t * t);
                    }
                }
            }
        }
        top
    };
    height * (lump(size, 0x9e37_79b9) + 0.5 * lump(3.7 * size, 0x7f4a_7c15))
}

/// The points of the gullies drawn so far, bucketed for "is a gully near here".
struct Courses {
    cell: f32,
    cols: usize,
    rows: usize,
    buckets: Vec<Vec<(f32, f32, u32)>>,
}

impl Courses {
    fn new(w: u32, h: u32, cell: f32) -> Self {
        let cell = cell.max(1.0);
        let cols = (w as f32 / cell).ceil() as usize + 1;
        let rows = (h as f32 / cell).ceil() as usize + 1;
        Courses {
            cell,
            cols,
            rows,
            buckets: vec![Vec::new(); cols * rows],
        }
    }

    fn bucket(&self, x: f32, y: f32) -> (i64, i64) {
        (
            (x / self.cell).floor() as i64,
            (y / self.cell).floor() as i64,
        )
    }

    fn add(&mut self, x: f32, y: f32, id: u32) {
        let (bx, by) = self.bucket(x, y);
        let (bx, by) = (
            bx.clamp(0, self.cols as i64 - 1) as usize,
            by.clamp(0, self.rows as i64 - 1) as usize,
        );
        self.buckets[by * self.cols + bx].push((x, y, id));
    }

    /// Whether a point of a gully other than `id` lies within `r` (≤ the bucket size) of (x, y).
    fn near(&self, x: f32, y: f32, r: f32, id: u32) -> bool {
        let (bx, by) = self.bucket(x, y);
        for oy in -1..=1 {
            for ox in -1..=1 {
                let (cx, cy) = (bx + ox, by + oy);
                if cx < 0 || cy < 0 || cx >= self.cols as i64 || cy >= self.rows as i64 {
                    continue;
                }
                for &(px, py, pid) in &self.buckets[cy as usize * self.cols + cx as usize] {
                    if pid != id && (px - x) * (px - x) + (py - y) * (py - y) < r * r {
                        return true;
                    }
                }
            }
        }
        false
    }
}

node!(
    FineRelief,
    NodeSchema::new(
        "fine_relief",
        "Fine Relief",
        "Modify",
        "Cuts the small gullies that drain every hillside, starting below the ridge and deepening downhill, and roughens gentle ground with rubble and scrub mounds."
    )
    .synonyms(&[
        "gullies",
        "dissection",
        "hollows",
        "first-order streams",
        "drainage density",
        "rubble",
        "gravel",
        "rough ground",
        "scrub mounds",
        "coppice dunes",
        "hummocks",
        "small detail",
        "micro relief"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("gullies", DataKind::Mask))
    .param(
        ParamSchema::float(
            "spacing",
            "Gully spacing",
            "Distance between neighbouring gullies on a hillside; they start about half of it below the ridge on steep ground, further down on gentle ground.",
            Unit::Metres,
            20.0,
            1000.0,
            120.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "depth",
            "Gully depth",
            "How deep the gullies cut where they are deepest (0: no gullies).",
            Unit::Metres,
            0.0,
            100.0,
            10.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "roughness",
            "Rubble height",
            "Height of the rubble, gravel and scrub mounds strewn over the ground (0: none).",
            Unit::Metres,
            0.0,
            20.0,
            0.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "rubble_size",
            "Rubble size",
            "Typical width of a mound of rubble or scrub; broader low hummocks come with them.",
            Unit::Metres,
            2.0,
            100.0,
            8.0
        )
        .log()
    )
    .param(ParamSchema::seed_with(
        "seed",
        "Where the gullies start and where the mounds lie.",
        1
    ))
    .param(ParamSchema::float(
        "face_angle",
        "Face layout",
        "Faces steeper than this have their rubble laid out up the face and along it, lumps as big on a wall as on gentle ground and standing out square to the face. 90 = laid out over the ground plan everywhere, which draws every lump out into a streak down a steep wall.",
        Unit::Degrees,
        30.0,
        90.0,
        90.0
    ))
    .reach(100000.0)
    .approximate(),
    |ctx, inputs, p| {
        let land = fit(ctx, input_field(inputs, 0, "height")?);
        let area_mask = opt_field(inputs, 1).map(|m| fit(ctx, m));
        let mpp = ctx.metres_per_px().max(1e-3);
        let spacing = p_f32(p, "spacing").max(1.0);
        let depth = p_f32(p, "depth").max(0.0);
        let rough = p_f32(p, "roughness").max(0.0);
        let rsize = p_f32(p, "rubble_size").max(0.5);
        let seed = p_seed(p, "seed");
        let (w, h, e) = (ctx.w, ctx.h, ctx.extent);
        let n = (w * h) as usize;
        let ws = w as usize;
        let mask_at = |px: f32, py: f32| {
            area_mask
                .as_ref()
                .map_or(1.0, |m| m.sample(px, py).clamp(0.0, 1.0))
        };

        let mut out = land.data.clone();
        let mut gullies = vec![0.0f32; n];
        // Gullies need a few cells across a spacing.
        let aa = smoothstep(MIN_CELLS.0, MIN_CELLS.1, spacing / mpp);
        if depth > 0.0 && aa > 0.0 {
            let carve = gully_cut(ctx, &land, spacing, depth * aa, seed, &mask_at)?;
            for i in 0..n {
                out[i] -= carve[i];
                gullies[i] = (carve[i] / depth).clamp(0.0, 1.0);
            }
        }

        // Rubble, fading out where the mounds are too small for the grid.
        let raa = smoothstep(1.0, 2.5, rsize / mpp);
        let face_deg = p_f32(p, "face_angle");
        if rough > 0.0 && raa > 0.0 && face_deg < 90.0 {
            // Face layout: by the steepness over a couple of cells, the plan's mounds on gentle
            // ground and the face's lumps on steep faces, standing out square to the face.
            let rs = seed.wrapping_mul(0x85eb_ca77) ^ 0x27d4_eb2f;
            let near = gaussian_blur(&land, FACE_BLUR_CELLS);
            out.par_iter_mut().enumerate().for_each(|(i, o)| {
                let (x, y) = ((i % ws) as u32, (i / ws) as u32);
                let m = mask_at(x as f32 + 0.5, y as f32 + 0.5);
                if m <= 0.0 {
                    return;
                }
                let (xi, yi) = (x as i64, y as i64);
                let gx = (near.get_clamped(xi + 1, yi) - near.get_clamped(xi - 1, yi)) / (2.0 * mpp);
                let gy = (near.get_clamped(xi, yi + 1) - near.get_clamped(xi, yi - 1)) / (2.0 * mpp);
                let g = gx.hypot(gy);
                let wf = smoothstep(face_deg - FACE_BLEND_DEG, face_deg, g.atan().to_degrees());
                let wp = e.world_at(x, y, w, h);
                let mut r = 0.0;
                if wf < 1.0 {
                    r += (1.0 - wf) * rubble(wp[0], wp[1], rsize, rough, rs);
                }
                if wf > 0.0 {
                    // Standing out square to the face lifts the ground by the secant.
                    let lift = (1.0 + g * g).sqrt().min(FACE_MAX_LIFT);
                    let z = land.data[i];
                    r += wf * lift * rubble_on_face(wp[0], wp[1], z, rsize, rough, rs);
                }
                *o += m * raa * r;
            });
        } else if rough > 0.0 && raa > 0.0 {
            let rs = seed.wrapping_mul(0x85eb_ca77) ^ 0x27d4_eb2f;
            out.par_iter_mut().enumerate().for_each(|(i, o)| {
                let (x, y) = ((i % ws) as u32, (i / ws) as u32);
                let m = mask_at(x as f32 + 0.5, y as f32 + 0.5);
                if m > 0.0 {
                    let wp = e.world_at(x, y, w, h);
                    *o += m * raa * rubble(wp[0], wp[1], rsize, rough, rs);
                }
            });
        }
        Ok(vec![
            height(Field::from_data(w, h, e, out).expect("same size")),
            mask(Field::from_data(w, h, e, gullies).expect("same size")),
        ])
    }
);

/// How deep the gullies cut each cell of `land` (metres, ≥ 0).
fn gully_cut(
    ctx: &CookCtx,
    land: &Field,
    spacing: f32,
    depth: f32,
    seed: u32,
    mask_at: &(dyn Fn(f32, f32) -> f32 + Sync),
) -> Result<Vec<f32>, CookError> {
    let (w, h, e) = (ctx.w, ctx.h, ctx.extent);
    let (ws, hs) = (w as usize, h as usize);
    let n = ws * hs;
    let mpp = ctx.metres_per_px().max(1e-3);
    let lam = spacing / mpp;

    // The ground's form at the scale of the gullies: its fall line and drainage.
    let smooth = gaussian_blur(land, 0.25 * lam);
    let gx = Field::from_fn(w, h, e, |x, y| {
        let (x, y) = (x as i64, y as i64);
        (smooth.get_clamped(x + 1, y) - smooth.get_clamped(x - 1, y)) / (2.0 * mpp)
    });
    let gy = Field::from_fn(w, h, e, |x, y| {
        let (x, y) = (x as i64, y as i64);
        (smooth.get_clamped(x, y + 1) - smooth.get_clamped(x, y - 1)) / (2.0 * mpp)
    });
    let head_area = HEAD_AREA * spacing * spacing;
    let big = BIG_AREA * spacing * spacing;
    let route = breached_surface(&smooth, drainage_seed(seed));
    ctx.cancel.check()?;
    let water = hillslope_water_with(&route.data, ws, hs, mpp, head_area, None);
    let (rcv, _) = receivers(&route.data, ws, hs, mpp);
    let mut area = vec![0.0f32; n];
    area_from_water(&water, &rcv, &stack(&rcv), &mut area);
    let area = Field::from_data(w, h, e, area).expect("same size");
    ctx.cancel.check()?;

    // Channel heads: one candidate per spacing square, kept where A·S² passes the threshold.
    let (x0, y0) = (e.origin_m[0], e.origin_m[1]);
    let to_px = |wx: f32, wy: f32| {
        (
            (wx - x0) / e.size_m[0] * w as f32,
            (wy - y0) / e.size_m[1] * h as f32,
        )
    };
    let hs_seed = seed.wrapping_mul(0x9e37_79b1) ^ 0x6a09_e667;
    let (c0, c1) = (
        (x0 / spacing).floor() as i32,
        ((x0 + e.size_m[0]) / spacing).ceil() as i32,
    );
    let (r0, r1) = (
        (y0 / spacing).floor() as i32,
        ((y0 + e.size_m[1]) / spacing).ceil() as i32,
    );
    let mut heads: Vec<(f32, f32, f32)> = (r0..r1)
        .flat_map(|cy| (c0..c1).map(move |cx| (cx, cy)))
        .filter_map(|(cx, cy)| {
            let wx = (cx as f32 + hash2(cx, cy, hs_seed)) * spacing;
            let wy = (cy as f32 + hash2(cx, cy, hs_seed ^ 0x5bd1_e995)) * spacing;
            let (px, py) = to_px(wx, wy);
            if px < 1.0 || py < 1.0 || px > w as f32 - 1.0 || py > h as f32 - 1.0 {
                return None;
            }
            let (sx, sy) = (gx.sample(px, py), gy.sample(px, py));
            let s = (sx * sx + sy * sy).sqrt();
            let a = area.sample(px, py);
            let r = s / S_REF;
            (s >= HEAD_SLOPE
                && a / mpp * r * r >= HEAD_AREA * spacing
                && a < big
                && mask_at(px, py) >= 0.5)
                .then(|| (smooth.sample(px, py), px, py))
        })
        .collect();
    // Highest first; ties by position.
    heads.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(a.2.total_cmp(&b.2))
            .then(a.1.total_cmp(&b.1))
    });

    // Follow each head down its fall line and cut its bed.
    let mut courses = Courses::new(w, h, HEAD_GAP * lam);
    let mut cut = vec![0.0f32; n];
    // The bed each cut cell was cut to.
    let mut bed_of = vec![f32::INFINITY; n];
    // The cells along each gully, head first.
    let mut paths: Vec<Vec<u32>> = Vec::new();
    let step = 0.5f32;
    let max_steps = (MAX_LEN * lam / step) as usize;
    for (id, &(_, hx, hy)) in heads.iter().enumerate() {
        let id = id as u32;
        if courses.near(hx, hy, HEAD_GAP * lam, u32::MAX) {
            continue;
        }
        let (mut px, mut py) = (hx, hy);
        // (x, y, metres from the head, slope)
        let mut pts: Vec<(f32, f32, f32, f32)> = Vec::new();
        // Where it ends: Some(ground height to grade to), or None off the map's edge.
        let mut base = None;
        for k in 0..max_steps {
            if px < 0.5 || py < 0.5 || px > w as f32 - 0.5 || py > h as f32 - 0.5 {
                break;
            }
            let (sx, sy) = (gx.sample(px, py), gy.sample(px, py));
            let s = (sx * sx + sy * sy).sqrt();
            let travelled = k as f32 * step * mpp;
            if s < STOP_SLOPE
                || area.sample(px, py) > big
                || (travelled > JOIN * spacing && courses.near(px, py, JOIN * lam, id))
                || k + 1 == max_steps
            {
                base = Some(land.sample(px, py));
                break;
            }
            pts.push((px, py, travelled, s));
            px -= sx / s * step;
            py -= sy / s * step;
        }
        if (pts.len() as f32) * step < 0.5 * lam {
            continue;
        }
        // The bed: deepening from the head, never rising downstream, graded to the base.
        let mut prev = f32::INFINITY;
        let floor = base.unwrap_or(f32::NEG_INFINITY);
        let mut path: Vec<u32> = Vec::new();
        for &(x, y, dist, s) in &pts {
            let i = (y as usize).min(hs - 1) * ws + (x as usize).min(ws - 1);
            if path.last() != Some(&(i as u32)) {
                path.push(i as u32);
            }
            let ground = land.data[i];
            let grow = (dist / (GROW * spacing)).min(1.0).sqrt();
            let d = depth * grow * (s / S_REF).min(1.0).sqrt() * mask_at(x, y);
            let bed = (ground - d).min(prev).max(floor).min(ground);
            prev = bed;
            if ground - bed > cut[i] {
                cut[i] = ground - bed;
                bed_of[i] = bed;
            }
            courses.add(x, y, id);
        }
        paths.push(path);
    }
    ctx.cancel.check()?;

    // The V of each gully: its sides open at a fixed angle from the bed, so a deeper gully is
    // wider. Forward and backward sweeps with the knight's moves, as Crags' talus, keep the
    // spread round.
    let side = depth / (0.5 * GULLY_WIDTH * lam);
    let sq5 = 5f32.sqrt();
    let back = [
        (-1i64, 0i64, 1.0f32),
        (-1, -1, std::f32::consts::SQRT_2),
        (0, -1, 1.0),
        (1, -1, std::f32::consts::SQRT_2),
        (-2, -1, sq5),
        (-1, -2, sq5),
        (1, -2, sq5),
        (2, -1, sq5),
    ];
    for pass in 0..2 {
        for k in 0..n {
            let i = if pass == 0 { k } else { n - 1 - k };
            let (x, y) = ((i % ws) as i64, (i / ws) as i64);
            for &(dx, dy, len) in &back {
                let (dx, dy) = if pass == 0 { (dx, dy) } else { (-dx, -dy) };
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && nx < ws as i64 && ny < hs as i64 {
                    let j = ny as usize * ws + nx as usize;
                    let c = cut[j] - len * side;
                    if c > cut[i] {
                        cut[i] = c;
                        bed_of[i] = bed_of[j];
                    }
                }
            }
        }
    }
    // Rounded a little, as fill and creep round a real gully, but never below the bed the cut
    // came from (beyond a gully's mouth, that is the ground it grades to).
    let v = gaussian_blur(
        &Field::from_data(w, h, e, cut).expect("same size"),
        (0.05 * lam).max(0.8),
    );
    let mut cut: Vec<f32> = (0..n)
        .map(|i| v.data[i].min(land.data[i] - bed_of[i]).max(0.0))
        .collect();
    // The rounding lifts a bed here and there: lower it again where it would stand above the
    // bed upstream, so every gully still drains. Twice, as one gully's fix can touch another.
    for _ in 0..2 {
        for path in &paths {
            let mut prev = f32::INFINITY;
            for &i in path {
                let i = i as usize;
                let bed = land.data[i] - cut[i];
                if bed > prev {
                    cut[i] = land.data[i] - prev;
                }
                prev = land.data[i] - cut[i];
            }
        }
    }
    Ok(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tir_core::{CancelToken, Extent, ParamValue};

    fn cook(land: &Field, set: &[(&str, f32)]) -> (Field, Field) {
        let mut params = FineRelief.schema().default_params();
        for (k, v) in set {
            let v = if *k == "seed" {
                ParamValue::Int(*v as i32)
            } else {
                ParamValue::Float(*v)
            };
            params.insert((*k).into(), v);
        }
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: land.w,
            h: land.h,
            extent: land.extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let v = FineRelief
            .cook(
                &ctx,
                &[Some(Value::Height(Arc::new(land.clone()))), None],
                &params,
            )
            .unwrap();
        let f = |i: usize| v[i].field().unwrap().as_ref().clone();
        (f(0), f(1))
    }

    /// A hillside rising south (+y) at 25° from a flat floor (north of 400 m) to a flat top
    /// (south of 1600 m): 4 m cells over 2 km.
    fn hillside() -> Field {
        let e = Extent::square(2000.0);
        let rise = 25f32.to_radians().tan();
        Field::from_fn(500, 500, e, |_, y| {
            let wy = (y as f32 + 0.5) * 4.0;
            (100.0 + (wy - 400.0) * rise).clamp(100.0, 100.0 + 1200.0 * rise)
        })
    }

    /// A round hill: its flanks fall away from the summit, so its gullies run apart.
    fn hill() -> Field {
        let e = Extent::square(2000.0);
        Field::from_fn(500, 500, e, |x, y| {
            let (dx, dy) = ((x as f32 - 250.0) * 4.0, (y as f32 - 250.0) * 4.0);
            let r = (dx * dx + dy * dy).sqrt();
            100.0 + 500.0 * (1.0 - smoothstep(0.0, 900.0, r))
        })
    }

    /// Interior cells lower than all eight neighbours.
    fn pits(f: &Field) -> usize {
        let mut k = 0;
        for y in 1..f.h - 1 {
            for x in 1..f.w - 1 {
                let c = f.get(x, y);
                let lowest = (-1..=1i64).all(|dy| {
                    (-1..=1i64).all(|dx| {
                        (dx == 0 && dy == 0) || f.get_clamped(x as i64 + dx, y as i64 + dy) > c
                    })
                });
                if lowest {
                    k += 1;
                }
            }
        }
        k
    }

    #[test]
    fn gentle_ground_is_left_exactly_as_it_was() {
        let flat = Field::from_fn(120, 120, Extent::square(1200.0), |x, y| {
            300.0 + 0.02 * (x as f32 + y as f32)
        });
        let (out, g) = cook(&flat, &[]);
        assert_eq!(out.data, flat.data);
        assert!(g.data.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn a_hillside_is_cut_by_gullies_down_the_fall_line_at_their_spacing() {
        let land = hillside();
        let (out, g) = cook(&land, &[("spacing", 100.0), ("depth", 12.0)]);
        let d = |x: u32, y: u32| land.get(x, y) - out.get(x, y);
        // Low on the slope (1200..1360 m, 240..400 m below the top edge).
        let rows = 300..340u32;
        let deepest = rows
            .clone()
            .flat_map(|y| (0..500u32).map(move |x| d(x, y)))
            .fold(0.0f32, f32::max);
        assert!(deepest > 8.0, "gullies {deepest} m deep");
        assert!(deepest <= 12.0 + 1e-3, "gullies {deepest} m deep");
        // Count the gullies crossing row 320: runs of cells cut more than 3 m.
        let mut count = 0;
        let mut inside = false;
        for x in 0..500u32 {
            let c = d(x, 320) > 3.0;
            if c && !inside {
                count += 1;
            }
            inside = c;
        }
        // 2 km across at 100 m apart (heads at least half that apart): 14 to 34.
        assert!((14..=34).contains(&count), "{count} gullies across 2 km");
        // They run down the slope: the cut changes far less along y than along x.
        let mean_step = |dx: i64, dy: i64| {
            let mut s = 0.0;
            for y in rows.clone() {
                for x in 10..490u32 {
                    let (x2, y2) = ((x as i64 + dx) as u32, (y as i64 + dy) as u32);
                    s += (d(x, y) - d(x2, y2)).abs();
                }
            }
            s
        };
        let (along, across) = (mean_step(0, 3), mean_step(3, 0));
        assert!(along < 0.3 * across, "along {along}, across {across}");
        // The floor beyond the foot and the top are untouched.
        for x in 0..500 {
            assert_eq!(out.get(x, 70), land.get(x, 70));
            assert_eq!(out.get(x, 490), land.get(x, 490));
        }
        assert!(g.data.iter().any(|&v| v > 0.5));
        // Never raised.
        assert!(out.data.iter().zip(&land.data).all(|(o, l)| o <= l));
    }

    #[test]
    fn gullies_start_below_the_divide_and_deepen_downhill() {
        let land = hillside();
        let (out, _) = cook(&land, &[("spacing", 100.0), ("depth", 12.0)]);
        let cut_in = |rows: std::ops::Range<u32>| {
            let mut s = 0.0;
            let mut k = 0.0;
            for y in rows {
                for x in 0..500u32 {
                    s += land.get(x, y) - out.get(x, y);
                    k += 1.0;
                }
            }
            s / k
        };
        // The top edge of the slope is at 1600 m (row 400): just below it the hillside is
        // hardly cut; well below it, gullies.
        let crest = cut_in(390..398);
        let low = cut_in(200..300);
        assert!(crest < 0.2 * low, "near the divide {crest}, low down {low}");
    }

    #[test]
    fn every_gully_drains() {
        for land in [hillside(), hill()] {
            let before = pits(&land);
            let (out, _) = cook(&land, &[("spacing", 100.0), ("depth", 12.0)]);
            let k = pits(&out);
            assert!(k <= before, "{k} pits, {before} before");
        }
    }

    #[test]
    fn gullies_on_a_round_hill_run_out_from_the_summit() {
        let land = hill();
        let (out, _) = cook(&land, &[("spacing", 100.0), ("depth", 12.0)]);
        // Round a circle at 600 m from the summit, the cut rises and falls as gullies and spurs
        // alternate: about 2π·600 / 100 of them, and many more than near the summit.
        let ring = |r: f32| {
            let mut runs = 0;
            let mut inside = false;
            for k in 0..2000 {
                let a = k as f32 / 2000.0 * std::f32::consts::TAU;
                let (x, y) = (
                    (250.0 + r / 4.0 * a.cos()) as u32,
                    (250.0 + r / 4.0 * a.sin()) as u32,
                );
                let c = land.get(x, y) - out.get(x, y) > 3.0;
                if c && !inside {
                    runs += 1;
                }
                inside = c;
            }
            runs
        };
        let (near, far) = (ring(100.0), ring(600.0));
        assert!((15..=60).contains(&far), "{far} gullies at 600 m");
        assert!(near < far / 3, "{near} near the summit, {far} at 600 m");
    }

    #[test]
    fn rubble_roughens_flat_ground_by_its_height() {
        let e = Extent::square(400.0);
        let flat = Field::from_fn(200, 200, e, |_, _| 50.0);
        let (out, _) = cook(&flat, &[("roughness", 2.0), ("rubble_size", 8.0)]);
        let (lo, hi) = out.min_max();
        assert!(lo >= 50.0 && hi <= 50.0 + 2.0 * 1.5 + 1e-3, "{lo}..{hi}");
        // Mounds, not a uniform lift: a good share of the ground is bare between them, and
        // the relief changes from one cell (2 m) to the next.
        let bare = out.data.iter().filter(|&&v| v - 50.0 < 0.05).count();
        assert!(bare > 2000 && bare < 30000, "{bare} bare cells");
        let mut step = 0.0;
        for y in 0..200 {
            for x in 0..199 {
                step += (out.get(x + 1, y) - out.get(x, y)).abs();
            }
        }
        let mean = step / (200.0 * 199.0);
        assert!(mean > 0.1, "mean step {mean} m a cell");
    }

    /// A 70° wall rising south from a flat floor to a flat top: 1 m cells over 400 m.
    fn rubble_wall() -> Field {
        let e = Extent::square(400.0);
        let rise = 70f32.to_radians().tan();
        Field::from_fn(400, 400, e, |_, y| {
            let wy = y as f32 + 0.5;
            (100.0 + (wy - 120.0) * rise).clamp(100.0, 500.0)
        })
    }

    /// Face layout at its default (90°) cooks exactly as Fine Relief did before it.
    #[test]
    fn face_layout_at_its_default_changes_nothing() {
        let land = rubble_wall();
        let set = [("depth", 0.0), ("roughness", 2.0), ("rubble_size", 16.0)];
        let (a, ga) = cook(&land, &set);
        let mut with = set.to_vec();
        with.push(("face_angle", 90.0));
        let (b, gb) = cook(&land, &with);
        assert_eq!((a.data, ga.data), (b.data, gb.data));
    }

    /// Rubble on a 70° wall: over the plan a mound a few metres across spans three times as
    /// much face up the wall, so the lumps change far more slowly up the face than along it;
    /// laid out on the face they are about as big either way. Gentle ground keeps the plan's
    /// mounds exactly.
    #[test]
    fn face_layout_makes_rubble_as_big_up_a_wall_as_along_it() {
        let land = rubble_wall();
        let rise = 70f32.to_radians().tan();
        let set = [("depth", 0.0), ("roughness", 2.0), ("rubble_size", 16.0)];
        let (plan, _) = cook(&land, &set);
        let mut with = set.to_vec();
        with.push(("face_angle", 50.0));
        let (face, _) = cook(&land, &with);
        // Mid-face: the wall spans rows 120..265.
        let ratio = |f: &Field| {
            let d = |x: u32, y: u32| f.get(x, y) - land.get(x, y);
            let (mut up, mut along) = (0.0, 0.0);
            for y in 150..235u32 {
                for x in 5..395u32 {
                    up += (d(x, y + 1) - d(x, y)).abs();
                    along += (d(x + 1, y) - d(x, y)).abs();
                }
            }
            (up / (1.0 + rise * rise).sqrt()) / along
        };
        let (r_plan, r_face) = (ratio(&plan), ratio(&face));
        assert!(r_plan < 0.5, "plan layout: {r_plan}");
        assert!(r_face > 0.6 && r_face < 1.6, "face layout: {r_face}");
        for x in 0..400 {
            for y in [30u32, 380] {
                assert_eq!(face.get(x, y), plan.get(x, y), "({x},{y})");
            }
        }
    }

    #[test]
    fn the_seed_moves_the_gullies_and_the_rubble() {
        let land = hillside();
        let set = |s: f32| [("spacing", 100.0), ("roughness", 1.0), ("seed", s)];
        let (a, _) = cook(&land, &set(1.0));
        let (b, _) = cook(&land, &set(2.0));
        let changed = a
            .data
            .iter()
            .zip(&b.data)
            .filter(|(p, q)| (*p - *q).abs() > 1.0);
        assert!(changed.count() > 5000);
    }
}
