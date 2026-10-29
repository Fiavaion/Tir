//! Fluvial erosion: the stream-power law with hillslope diffusion and talus relaxation.
//!
//! dz/dt = −K · A^m · S + D ∇²z, solved implicitly along the drainage tree after
//! Braun & Willett, "A very efficient O(n), implicit and parallel method to solve the stream
//! power equation", Geomorphology 180–181 (2013), with the receiver/stack construction from the
//! same paper. Drainage area A is in m², slope S is dimensionless, K in m^(1−2m)/yr. This is the
//! model that produces branching valley networks and converging ridges; it is deterministic,
//! unconditionally stable in the incision term and O(n) per step.

use crate::shapes::node;
use crate::simulate::thermal::thermal_step;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

const NB: [(i64, i64); 8] = [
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

/// Receiver of every cell for a simulation that routes over a surface refreshed only every
/// few steps: steepest descent over `routed` (the current ground plus the routing offset from
/// the last refresh) among the neighbours that came before the cell on the refreshed surface
/// `key` (lower, ties by index). On the refresh step this is plain steepest descent over the
/// refreshed surface, which has no pits. Between refreshes the ground moves a little: steepest
/// descent alone then finds thousands of new pits (a lake's routing surface falls a couple of
/// centimetres per cell, so any deposit on its floor makes one), every pit ends its drainage
/// tree, and the outlet of a hollow stops seeing the hollow's water. Ordered by `key`, every
/// cell keeps a way out (the neighbour it drained to at the refresh), the receivers can never
/// form a loop, and a receiver may stand higher than the cell, which the incision treats as
/// still water.
pub(crate) fn receivers_ordered(
    routed: &[f32],
    key: &[f32],
    w: usize,
    hh: usize,
    mpp: f32,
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
                let mut best = i;
                let mut best_s = f32::NEG_INFINITY;
                let mut best_d = mpp;
                for (dx, dy) in NB {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= hh as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if key[j] > kc || (key[j] == kc && j > i) {
                        continue;
                    }
                    let d = if dx != 0 && dy != 0 {
                        mpp * std::f32::consts::SQRT_2
                    } else {
                        mpp
                    };
                    let s = (hc - routed[j]) / d;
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
    mut tick: impl FnMut() -> Result<(), CookError>,
) -> Result<FluvialResult, CookError> {
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.extent.metres_per_px(src.w).max(1e-6);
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
    let noise = crate::simulate::flow::DrainageNoise::new(
        src.w,
        src.h,
        src.extent,
        crate::simulate::flow::DRAINAGE_SEED,
    );
    for step in 0..steps {
        tick()?;
        if step % ROUTE_EVERY == 0 {
            let route = crate::simulate::flow::breached_surface_with(
                &Field {
                    w: src.w,
                    h: src.h,
                    extent: src.extent,
                    data: h.clone(),
                },
                &noise,
            );
            lake.iter_mut()
                .zip(route.data.iter().zip(&h))
                .for_each(|(l, (&f, &hh))| *l = f - hh);
            key = route.data;
        }
        let routed: Vec<f32> = h.iter().zip(&lake).map(|(&v, &l)| v + l).collect();
        let (rcv, dist) = receivers_ordered(&routed, &key, w, hh, mpp);
        let (order, segments) = stack_segments(&rcv);
        // Drainage area: donors before receivers.
        area.iter_mut().for_each(|a| *a = cell_area);
        for &i in order.iter().rev() {
            let r = rcv[i as usize] as usize;
            if r != i as usize {
                area[r] += area[i as usize];
            }
        }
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
                    let up = before[i] + p.uplift * dt;
                    let new = if edge && before[i] - key[i] > EDGE_SPILL_M {
                        let f = p.k * hard[i] * area[i].powf(p.m) * dt / mpp;
                        (up + f * key[i]) / (1.0 + f)
                    } else {
                        up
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
                let new = (before[i] + p.uplift * dt + f * target) / (1.0 + f);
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
                        let lap = at(xi + 1, yi) + at(xi - 1, yi) + at(xi, yi + 1) + at(xi, yi - 1)
                            - 4.0 * prev[y * w + x];
                        *v = prev[y * w + x] + c * lap;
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
        // Talus relaxation.
        if p.talus_deg > 0.0 {
            let f = Field {
                w: src.w,
                h: src.h,
                extent: src.extent,
                data: h,
            };
            let out = thermal_step(&f, tan_talus * mpp, 0.5, hardness);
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
    Ok(FluvialResult {
        height: h,
        area,
        wear,
        deposit,
    })
}

fn norm_mask(ctx: &CookCtx, v: Vec<f32>) -> Field {
    let mx = v.iter().cloned().fold(0.0f32, f32::max);
    Field {
        w: ctx.w,
        h: ctx.h,
        extent: ctx.extent,
        data: v
            .iter()
            .map(|x| {
                if mx > 0.0 {
                    (x / mx).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            })
            .collect(),
    }
}

node!(
    Erosion,
    NodeSchema::new(
        "erosion",
        "Erosion",
        "Simulate",
        "Rivers cut valleys and the slopes between them soften: the main way to make terrain look real."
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
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("flow", DataKind::Mask))
    .output(PinSchema::new("wear", DataKind::Mask))
    .output(PinSchema::new("deposit", DataKind::Mask))
    .param(ParamSchema::float(
        "age",
        "Age",
        "How long the rivers have been cutting. Real valleys take tens of thousands of years.",
        Unit::Years,
        0.0,
        2_000_000.0,
        100_000.0
    ))
    .param(ParamSchema::float(
        "strength",
        "River cutting",
        "How easily running water cuts rock (0.5 is average rock).",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(ParamSchema::float(
        "smoothing",
        "Slope softening",
        "How fast soil creeps downhill and rounds the ridges (0 keeps ridges sharp).",
        Unit::Ratio,
        0.0,
        1.0,
        0.3
    ))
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
        "Number of simulation steps: more gives finer channels and takes longer.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .reach(100000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let hardness = opt_field(inputs, 1).map(|m| (**m).clone());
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
        };
        let steps = if age > 0.0 { steps } else { 0 };
        let r = match crate::gpu::erosion(ctx, src, &params, age, steps, hardness.as_ref()) {
            Some(r) => r,
            None => {
                // No GPU, GPU refused (e.g. buffer too large) or cancelled: CPU reference.
                ctx.cancel.check()?;
                fluvial(src, &params, age, steps, hardness.as_ref(), || ctx.cancel.check())?
            }
        };
        let height_out = Field {
            w: ctx.w,
            h: ctx.h,
            extent: ctx.extent,
            data: r.height,
        };
        // Flow: log drainage area, so channels show as lines rather than a single bright pixel.
        let cell = ctx.metres_per_px().powi(2).max(1e-6);
        let flow: Vec<f32> = r.area.iter().map(|a| (a / cell).max(1.0).ln()).collect();
        Ok(vec![
            height(height_out),
            mask(norm_mask(ctx, flow)),
            mask(norm_mask(ctx, r.wear)),
            mask(norm_mask(ctx, r.deposit)),
        ])
    }
);

#[cfg(test)]
mod tests {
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
