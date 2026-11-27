//! Ice Cap: an ice sheet that fills the land up to a smooth, domed surface, with only the
//! highest peaks (nunataks) standing out of it and outlet glaciers draining down the main
//! valleys.
//!
//! The ice is perfectly plastic (Nye 1951): it deforms wherever the basal shear stress
//! `ρ g H |∇s|` reaches its yield stress τ₀, so its surface `s` over a bed `b` obeys
//! `(s - b) |∇s| = k` with `k = τ₀ / ρg`. On a flat bed that is the parabolic profile
//! `H = √(2 k x)` at a distance `x` from the margin; the node's Edge thickness is the thickness a
//! kilometre in, so `k = H₁² / 2000 m`. The surface is solved outwards from the margin like a
//! distance transform (Dijkstra over 16 neighbours, the lowest surface that any path to the
//! margin allows): from a cell at surface `s_q` a neighbour `l` metres away over bed `b_p` gets
//! the thickness `H` with `H (H - (s_q - b_p)) = l k`, so ice thins to nothing against rock that
//! rises above it and a peak higher than the ice around it stays bare.
//!
//! The ice surface is solved over the bed with its narrow peaks and ridges taken off (a
//! morphological opening about 800 m across, lightly smoothed): a peak that narrow does not
//! hold the ice up, the ice flows round it. The ice then lies over the real bed up to that
//! surface, so a peak above it stands bare out of the ice with a sharp line where the two meet,
//! instead of carrying a drape of ice.
//!
//! The margin is the low ground joined to the map's edge: land below the Ice edge height, or,
//! along the main valleys, below it by up to Outlet glaciers metres. Hollows below the edge
//! height inside the ice are filled. Along those valleys the ice also streams: its yield stress
//! falls by up to three quarters, so outlet glaciers have lower, flatter surfaces that draw the
//! ice down towards them. The surface is then smoothed over about 60 m, capped at Greatest
//! thickness above the bed, and given a few metres of broad undulation. Rock faces steeper than
//! about 40° (over some 60 m, not cell by cell) shed thin ice.

use crate::shapes::node;
use crate::simulate::flow::{drainage_seed, flow_accumulation};
use crate::util::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use tir_core::{
    CancelToken, CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params,
    PinSchema, Registry, Unit, Value,
};

pub const ICE_CAP: &str = "ice_cap";

pub fn register(r: &mut Registry) {
    r.register(IceCap);
}

/// A valley carries an outlet glacier from this much catchment (m²)...
const OUTLET_FROM_M2: f32 = 0.5e6;
/// ...and fully from this much.
const OUTLET_FULL_M2: f32 = 10.0e6;
/// Streaming ice in a full outlet glacier has this share less yield stress.
const STREAM_SOFTENING: f32 = 0.75;
/// Outlets this deep (m) stream fully; shallower ones stream in proportion.
const STREAM_FULL_M: f32 = 300.0;
/// The bed is smoothed over this many metres before routing, so outlets follow broad valleys.
const ROUTE_SMOOTH_M: f32 = 250.0;
/// Outlet tongues spread over this many metres across their valley.
const TONGUE_SPREAD_M: f32 = 150.0;
/// Peaks and ridges narrower than about twice this (m) do not hold up the ice surface.
const NUNATAK_M: f32 = 400.0;
/// The bed the ice surface is solved over is smoothed by this share of `NUNATAK_M`.
const BASE_SMOOTH: f32 = 0.15;
/// The ice surface is smoothed over this many metres.
const SURFACE_SMOOTH_M: f32 = 60.0;
/// Broad undulations of the surface: wavelength (m), and height as a share of the thickness
/// (at most `UNDULATION_MAX_M` of thickness counts).
const UNDULATION_M: f32 = 1800.0;
const UNDULATION_SHARE: f32 = 0.02;
const UNDULATION_MAX_M: f32 = 300.0;
/// Rock steeper than this (degrees) starts to shed thin ice, and is bare from the second.
const SHED_DEG: (f32, f32) = (35.0, 45.0);
/// Ice under this thickness (m) is shed from steep rock; over the second it holds.
const SHED_THICK_M: (f32, f32) = (10.0, 40.0);
/// How steep the rock is, for shedding, is read off the bed smoothed over this many metres:
/// the face as a whole sheds its ice. Read cell by cell off the rough bed, single cells kept
/// their ice beside bare ones, as teeth all along the ice's edge.
const SHED_SMOOTH_M: f32 = 60.0;
/// The ice mask is 0 at the first thickness (m) and 1 from the second.
const MASK_THICK_M: (f32, f32) = (0.5, 4.0);

/// The 16 neighbours: the 8 round a cell and the 8 a knight's move away, for a near-round
/// distance metric.
const NEIGHBOURS: [(i32, i32); 16] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
    (2, 1),
    (2, -1),
    (-2, 1),
    (-2, -1),
    (1, 2),
    (1, -2),
    (-1, 2),
    (-1, -2),
];

/// The Ice Cap settings.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ice {
    /// Height below which the land is free of ice (m).
    pub edge_m: f32,
    /// Ice thickness a kilometre in from a margin on flat ground (m).
    pub edge_thickness_m: f32,
    /// Most ice there can be over any point (m).
    pub max_thickness_m: f32,
    /// How far below the edge height outlet glaciers reach down the main valleys (m).
    pub outlets_m: f32,
    pub seed: u32,
}

/// An f32 as a key that sorts the same way.
fn order_key(v: f32) -> u32 {
    let b = v.to_bits();
    if b >> 31 == 1 { !b } else { b | 0x8000_0000 }
}

/// How strongly each cell lies on an outlet glacier's course (0..1).
fn outlet_courses(bed: &Field, ice: &Ice) -> Vec<f32> {
    let mpp = bed.cell_m();
    let smooth = gaussian_blur(bed, ROUTE_SMOOTH_M / mpp);
    let area = flow_accumulation(&smooth, false, drainage_seed(ice.seed));
    let (lo, hi) = (OUTLET_FROM_M2.ln(), OUTLET_FULL_M2.ln());
    let course = area.map(|a| smoothstep(lo, hi, (a.max(1.0) * mpp * mpp).ln()));
    // A course is one cell wide: widen it to the tongue's width, then soften its sides.
    let spread = TONGUE_SPREAD_M / mpp;
    let wide = morph(&course, spread.round().max(1.0) as i64, true);
    gaussian_blur(&wide, 0.5 * spread).data
}

/// Which cells are ice-free margin: ground below its threshold joined to the map's edge
/// through ground below its threshold (8-connected). With none, the whole edge.
fn margin(bed: &Field, threshold: &[f32]) -> Vec<bool> {
    let (w, h) = (bed.w as usize, bed.h as usize);
    let below = |i: usize| bed.data[i] < threshold[i];
    let mut seen = vec![false; w * h];
    let mut queue = VecDeque::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if (x == 0 || y == 0 || x == w - 1 || y == h - 1) && below(i) {
                seen[i] = true;
                queue.push_back(i);
            }
        }
    }
    if queue.is_empty() {
        for y in 0..h {
            for x in 0..w {
                if x == 0 || y == 0 || x == w - 1 || y == h - 1 {
                    seen[y * w + x] = true;
                }
            }
        }
        return seen;
    }
    while let Some(i) = queue.pop_front() {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        for (dx, dy) in &NEIGHBOURS[..8] {
            let (nx, ny) = (x + *dx as i64, y + *dy as i64);
            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                continue;
            }
            let j = ny as usize * w + nx as usize;
            if !seen[j] && below(j) {
                seen[j] = true;
                queue.push_back(j);
            }
        }
    }
    seen
}

/// The plastic ice surface over `bed` from the `free` margin inwards, with `k` (m) per cell.
fn plastic_surface(
    bed: &Field,
    free: &[bool],
    k: &[f32],
    cancel: &CancelToken,
) -> Result<Vec<f32>, CookError> {
    let (w, h) = (bed.w as usize, bed.h as usize);
    let (mx, my) = (
        bed.extent.size_m[0] / bed.w as f32,
        bed.extent.size_m[1] / bed.h as f32,
    );
    let mut s = vec![f32::INFINITY; w * h];
    let mut done = vec![false; w * h];
    let mut heap = BinaryHeap::new();
    for (i, f) in free.iter().enumerate() {
        if *f {
            s[i] = bed.data[i];
            heap.push(Reverse((order_key(s[i]), i as u32)));
        }
    }
    let mut popped = 0usize;
    while let Some(Reverse((key, i))) = heap.pop() {
        let i = i as usize;
        if done[i] || key != order_key(s[i]) {
            continue;
        }
        done[i] = true;
        popped += 1;
        if popped.is_multiple_of(65536) {
            cancel.check()?;
        }
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        for (dx, dy) in NEIGHBOURS {
            let (nx, ny) = (x + dx as i64, y + dy as i64);
            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                continue;
            }
            let j = ny as usize * w + nx as usize;
            if done[j] || free[j] {
                continue;
            }
            let l = ((dx as f32 * mx).powi(2) + (dy as f32 * my).powi(2)).sqrt();
            let a = s[i] - bed.data[j];
            let thick = 0.5 * (a + (a * a + 4.0 * l * k[j]).sqrt());
            let next = bed.data[j] + thick;
            if next < s[j] {
                s[j] = next;
                heap.push(Reverse((order_key(next), j as u32)));
            }
        }
    }
    // A cell no path reaches (none should be) keeps no ice.
    for (v, b) in s.iter_mut().zip(&bed.data) {
        if !v.is_finite() {
            *v = *b;
        }
    }
    Ok(s)
}

/// The ice cap over `bed`: (surface, thickness, ice mask).
pub(crate) fn ice_cap(
    bed: &Field,
    ice: &Ice,
    cancel: &CancelToken,
) -> Result<(Field, Field, Field), CookError> {
    let (w, h, e) = (bed.w, bed.h, bed.extent);
    let n = bed.data.len();
    let mpp = bed.cell_m();
    let courses = if ice.outlets_m > 0.0 {
        outlet_courses(bed, ice)
    } else {
        vec![0.0; n]
    };
    cancel.check()?;
    let threshold: Vec<f32> = courses
        .iter()
        .map(|c| ice.edge_m - ice.outlets_m * c)
        .collect();
    let free = margin(bed, &threshold);
    let h1 = ice.edge_thickness_m.max(0.1);
    let k0 = h1 * h1 / 2000.0;
    let stream = STREAM_SOFTENING * (ice.outlets_m / STREAM_FULL_M).clamp(0.0, 1.0);
    let k: Vec<f32> = courses.iter().map(|c| k0 * (1.0 - stream * c)).collect();
    let r = (NUNATAK_M / mpp).round().max(1.0) as i64;
    let opened = morph(&morph(bed, r, false), r, true);
    let base = gaussian_blur(&opened, BASE_SMOOTH * NUNATAK_M / mpp);
    cancel.check()?;
    let s = plastic_surface(&base, &free, &k, cancel)?;
    let hmax = ice.max_thickness_m.max(0.0);
    let capped = Field {
        w,
        h,
        extent: e,
        data: s
            .iter()
            .zip(&base.data)
            .map(|(s, b)| s.min(b + hmax))
            .collect(),
    };
    let smooth = gaussian_blur(&capped, SURFACE_SMOOTH_M / mpp);
    let face = gaussian_blur(bed, SHED_SMOOTH_M / mpp);
    cancel.check()?;
    let seed = ice.seed ^ 0x1ce_ca9;
    let thickness = Field::from_fn(w, h, e, |x, y| {
        let i = (y * w + x) as usize;
        if free[i] {
            return 0.0;
        }
        let b = bed.data[i];
        let t = (smooth.data[i] - b).max(0.0);
        let p = e.world_at(x, y, w, h);
        let wave = crate::noise::gradient(p[0] / UNDULATION_M, p[1] / UNDULATION_M, seed)
            * UNDULATION_SHARE
            * t.min(UNDULATION_MAX_M);
        let t = (t + wave).max(0.0);
        let shed = smoothstep(SHED_DEG.0, SHED_DEG.1, face.slope_deg(x, y))
            * (1.0 - smoothstep(SHED_THICK_M.0, SHED_THICK_M.1, t));
        t * (1.0 - shed)
    });
    let surface = Field::from_fn(w, h, e, |x, y| bed.get(x, y) + thickness.get(x, y));
    let mask = thickness.map(|t| smoothstep(MASK_THICK_M.0, MASK_THICK_M.1, t));
    Ok((surface, thickness, mask))
}

const EDGE_DEFAULT_M: f32 = 0.0;
const EDGE_THICKNESS_DEFAULT_M: f32 = 150.0;
const MAX_THICKNESS_DEFAULT_M: f32 = 1500.0;
const OUTLETS_DEFAULT_M: f32 = 300.0;

node!(
    IceCap,
    NodeSchema::new(
        ICE_CAP,
        "Ice Cap",
        "Modify",
        "Buries the land under an ice cap: a smooth dome of ice that fills the valleys, with only the highest peaks standing out of it and outlet glaciers flowing down the main valleys."
    )
    .synonyms(&[
        "ice",
        "ice sheet",
        "icefield",
        "glacier",
        "nunatak",
        "outlet glacier",
        "frozen",
        "polar",
        "greenland",
        "antarctica"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("thickness", DataKind::Height))
    .output(PinSchema::new("ice", DataKind::Mask))
    .param(
        ParamSchema::float(
            "edge",
            "Ice edge height",
            "The ice ends where the land drops below this height (lower still down the valleys its outlet glaciers follow). Above it the ice fills the land.",
            Unit::Metres,
            -1000.0,
            8000.0,
            EDGE_DEFAULT_M
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "edge_thickness",
            "Edge thickness",
            "How thick the ice is one kilometre in from its edge. Thicker ice makes a steeper edge and a higher dome; it grows as the square root of the distance from the edge.",
            Unit::Metres,
            10.0,
            1000.0,
            EDGE_THICKNESS_DEFAULT_M
        )
        .key()
    )
    .param(ParamSchema::float(
        "max_thickness",
        "Greatest thickness",
        "The most ice there can be over any point; the dome flattens off at this.",
        Unit::Metres,
        10.0,
        4000.0,
        MAX_THICKNESS_DEFAULT_M
    ))
    .param(
        ParamSchema::float(
            "outlets",
            "Outlet glaciers",
            "How far below the ice edge height the outlet glaciers reach down the main valleys. Their ice also flows faster, so its surface is lower and flatter. 0 = none.",
            Unit::Metres,
            0.0,
            3000.0,
            OUTLETS_DEFAULT_M
        )
        .key()
    )
    .param(ParamSchema::seed_with(
        "seed",
        "Which valleys the outlet glaciers take across flats, and the gentle swells of the ice surface.",
        1
    )),
    |ctx, inputs, p| {
        let bed = input_field(inputs, 0, "height")?;
        let ice = Ice {
            edge_m: p_f32(p, "edge"),
            edge_thickness_m: p_f32(p, "edge_thickness"),
            max_thickness_m: p_f32(p, "max_thickness"),
            outlets_m: p_f32(p, "outlets").max(0.0),
            seed: p_seed_or(p, "seed", 1),
        };
        let (surface, thickness, ice) = ice_cap(bed, &ice, ctx.cancel)?;
        Ok(vec![height(surface), height(thickness), mask(ice)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    fn ice(edge: f32) -> Ice {
        Ice {
            edge_m: edge,
            edge_thickness_m: 150.0,
            max_thickness_m: 1500.0,
            outlets_m: 0.0,
            seed: 1,
        }
    }

    /// A plateau 500 m up with a strip of low ground round the map's edge: the ice is a dome
    /// whose thickness grows as the square root of the distance from the edge, convex
    /// throughout, never below the bed.
    #[test]
    fn ice_on_a_plateau_is_a_parabolic_dome() {
        let n = 161;
        let e = Extent::square(8000.0); // 50 m cells
        let bed = Field::from_fn(n, n, e, |x, y| {
            let edge = x.min(y).min(n - 1 - x).min(n - 1 - y);
            if edge < 2 { 0.0 } else { 500.0 }
        });
        let c = CancelToken::new();
        let (s, t, m) = ice_cap(&bed, &ice(100.0), &c).unwrap();
        let (a, b) = (s.clone(), ice_cap(&bed, &ice(100.0), &c).unwrap().0);
        assert!(
            a.data
                .iter()
                .zip(&b.data)
                .all(|(p, q)| p.to_bits() == q.to_bits())
        );
        assert!(s.data.iter().zip(&bed.data).all(|(s, b)| *s >= *b));
        // Along the middle row: thickness at distance x from the plateau's edge (2 cells in).
        let row = n / 2;
        let at = |metres: f32| t.get(2 + (metres / 50.0) as u32, row);
        for x in [500.0f32, 1000.0, 2000.0, 3000.0] {
            let want = 150.0 * (x / 1000.0).sqrt();
            assert!(
                (at(x) - want).abs() < 0.15 * want + 8.0,
                "{x} m in: {} m of ice, plastic profile says {want}",
                at(x)
            );
        }
        // Convex: the surface between two points stands above the straight line joining them
        // (by more than its few metres of undulation).
        for (a, b, c) in [(500.0, 2000.0, 3500.0), (200.0, 1000.0, 1800.0)] {
            let (p, q, r) = (at(a), at(b), at(c));
            assert!(q > 0.5 * (p + r) + 5.0, "not convex: {p} {q} {r}");
        }
        assert!(m.get(n / 2, n / 2) > 0.99 && m.get(0, row) == 0.0);
    }

    /// A tall narrow peak in the ice stays bare at its summit, and the ice wraps its foot.
    #[test]
    fn a_peak_above_the_ice_is_a_bare_nunatak() {
        let n = 161;
        let e = Extent::square(8000.0);
        let bed = Field::from_fn(n, n, e, |x, y| {
            let edge = x.min(y).min(n - 1 - x).min(n - 1 - y);
            if edge < 2 {
                return 0.0;
            }
            let p = e.world_at(x, y, n, n);
            let d = ((p[0] - 4000.0).powi(2) + (p[1] - 4000.0).powi(2)).sqrt();
            500.0 + 1500.0 * (1.0 - d / 600.0).max(0.0)
        });
        let c = CancelToken::new();
        let (s, t, m) = ice_cap(&bed, &ice(100.0), &c).unwrap();
        let top = n / 2;
        assert_eq!(s.get(top, top), bed.get(top, top), "summit buried");
        assert_eq!(m.get(top, top), 0.0);
        // A kilometre from the peak's foot the ice is thick and the surface well below the summit.
        let foot = top + 32;
        assert!(t.get(foot, top) > 100.0, "{}", t.get(foot, top));
        assert!(s.get(foot, top) < bed.get(top, top) - 800.0);
    }

    /// Below the edge height the land is bare; with outlet glaciers, ice reaches lower down
    /// the main valley than without, and the seed changes nothing where there is no ice.
    #[test]
    fn outlet_glaciers_reach_down_the_main_valley() {
        let n = 129;
        let e = Extent::square(8000.0);
        // A high plateau drained by one broad valley falling to the south edge.
        let bed = Field::from_fn(n, n, e, |x, y| {
            let p = e.world_at(x, y, n, n);
            let across = (p[0] - 4000.0).abs();
            let valley = 600.0 * (1.0 - (across / 1200.0).powi(2)).max(0.0);
            let fall = (p[1] / 8000.0).clamp(0.0, 1.0);
            200.0 + 1200.0 * fall - valley * (1.0 - fall)
        });
        let c = CancelToken::new();
        let without = ice_cap(&bed, &ice(600.0), &c).unwrap().2;
        let with = ice_cap(
            &bed,
            &Ice {
                outlets_m: 500.0,
                ..ice(600.0)
            },
            &c,
        )
        .unwrap()
        .2;
        let iced = |m: &Field| m.data.iter().filter(|v| **v > 0.5).count();
        assert!(
            iced(&with) > iced(&without),
            "{} vs {}",
            iced(&with),
            iced(&without)
        );
        // Lowest iced bed down the valley's centre line.
        let lowest = |m: &Field| {
            (0..n)
                .filter(|&y| m.get(n / 2, y) > 0.5)
                .map(|y| bed.get(n / 2, y))
                .fold(f32::INFINITY, f32::min)
        };
        assert!(
            lowest(&with) < lowest(&without) - 100.0,
            "{} {}",
            lowest(&with),
            lowest(&without)
        );
        // Bare where the bed is below the edge away from the valley.
        assert_eq!(without.get(5, 2), 0.0);
    }

    /// Ice against a steep, rough rock face thins out up the face as one edge: no single cell
    /// keeps a column of ice beside bare neighbours.
    #[test]
    fn thin_ice_on_a_rough_steep_face_leaves_no_teeth() {
        let n = 161;
        let e = Extent::square(1600.0); // 10 m cells
        // A plateau, then a 40° face whose cells are 0..3 m out of true: cell by cell its
        // slope runs from about 35° to 45°, right across the shedding band.
        let bed = Field::from_fn(n, n, e, |x, y| {
            let edge = x.min(y).min(n - 1 - x).min(n - 1 - y);
            if edge < 2 {
                return 0.0;
            }
            let rough = ((x * 7 + y * 13) % 5) as f32 * 0.75;
            500.0 + (x as f32 - 60.0).max(0.0) * 8.4 + rough
        });
        let c = CancelToken::new();
        let (s, t, _) = ice_cap(&bed, &ice(100.0), &c).unwrap();
        // The ice does thin out on the face.
        let row = n / 2;
        assert!(t.get(40, row) > 40.0 && t.get(120, row) == 0.0);
        // The most any cell stands above both neighbours along a row, column or diagonal.
        let mut tooth = 0.0f32;
        for y in 4..n - 4 {
            for x in 4..n - 4 {
                for (dx, dy) in [(1i32, 0i32), (0, 1), (1, 1), (1, -1)] {
                    let a = s.get((x as i32 + dx) as u32, (y as i32 + dy) as u32);
                    let b = s.get((x as i32 - dx) as u32, (y as i32 - dy) as u32);
                    tooth = tooth.max(s.get(x, y) - a.max(b));
                }
            }
        }
        assert!(tooth < 4.0, "a cell stands {tooth} m above both neighbours");
    }
}
