//! Hydraulic erosion with the virtual-pipes shallow-water model of Mei, Decaudin & Hu
//! (Pacific Graphics 2007, DOI 10.1109/PG.2007.15), implemented from the paper.
//!
//! Everything is in metres and seconds: heights, water depth and suspended sediment in metres,
//! pipe flux in m³/s, velocity in m/s. The pipe between two cells is one cell wide and
//! [`PIPE_DEPTH_M`] deep, so waves travel at √(g·PIPE_DEPTH_M) whatever the cell size, and the
//! time step follows the cell size ([`PipeParams::new`]): a finer grid takes more, shorter
//! steps over the same simulated time and converges on the same result. Sediment moves with
//! the water through the same pipes (flux form, donor cell), so terrain plus sediment is
//! conserved to rounding. All passes are gathers over the previous state, so the result is
//! deterministic and each pass maps directly onto a GPU kernel.

use crate::shapes::node;
use crate::simulate::maps::{MapScale, data_map};
use crate::simulate::sim_steps;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

/// Gravity (m/s²).
pub const G: f32 = 9.81;
/// Depth (m) of the virtual pipe between two cells (its cross-section is one cell wide and
/// this deep; Mei et al. leave the pipe area free). Waves then travel at √(g·8 m) ≈ 8.9 m/s at
/// any cell size; 8 m keeps the look the node was tuned to on 8 m cells.
pub const PIPE_DEPTH_M: f32 = 8.0;
/// Courant number of the explicit step: dt = COURANT · cell / √(g · PIPE_DEPTH_M). The scheme
/// is stable to about 0.7; 0.16 is the step the node was tuned with.
pub const COURANT: f32 = 0.16;
/// Seconds of simulated water flow per year of Age. The pipe model runs storm flow, not
/// centuries, so the years are compressed: the default 800 years is about 14 s of flow.
pub const SIM_SECONDS_PER_YEAR: f32 = 0.0177;
/// Share of a year's rainfall the compressed simulation receives (the storms that move
/// ground): rain falls at rainfall × RUNOFF_SHARE / SIM_SECONDS_PER_YEAR, so 1000 mm/yr
/// rains 1.7 cm/s of simulated time.
pub const RUNOFF_SHARE: f32 = 3.0e-4;
/// Sediment capacity (s) per unit of the Sediment capacity setting: water at 1 m/s down a
/// slope whose sine is 1 can carry this many metres of sediment per unit of the setting.
pub const CAPACITY_S: f32 = 5.66;
/// Rate (1/s) per unit of the Carving and Deposition settings at which the gap between the
/// water's load and its capacity closes.
pub const EXCHANGE_PER_S: f32 = 0.354;
/// Evaporation (1/s) per unit of the Evaporation setting: the share of standing water that
/// dries each second.
pub const EVAPORATION_PER_S: f32 = 0.177;
/// Flow faster than this (m/s) adds no carrying capacity: a flood's fastest water, and the
/// cap that keeps thin films (whose velocity is flux over a tiny depth) from scouring.
pub const V_MAX_M_S: f32 = 28.0;
/// Water shallower than this (m) is a wet film with no velocity.
pub const DRY_DEPTH_M: f32 = 1.0e-3;
/// Most sediment water can carry, in metres per metre of water depth. The simulated water is a
/// compressed stand-in for many storms' runoff ([`RUNOFF_SHARE`]), so it carries several times
/// its own depth (one storm's mudflow carries about half its volume); 5 keeps valleys carving
/// visibly at the default Rainfall. Transport mixes water and sediment in step, so this also
/// bounds what collects where water converges: without it a hollow fed by many cells piles up
/// sediment it cannot set down and drops it as a spike when the run ends.
pub const MAX_CONCENTRATION: f32 = 5.0;
/// Sine of the gentlest slope the capacity sees (about 2.9°): water crossing a flat floor
/// still carries some sediment instead of dropping all of it (Mei et al.).
pub const MIN_TILT: f32 = 0.05;

/// One run's physical settings: cell size (m), step (s), rain (m/s), capacity (s), and the
/// erosion, deposition and evaporation rates (1/s).
#[derive(Clone, Copy, Debug)]
pub struct PipeParams {
    pub cell: f32,
    pub dt: f32,
    pub rain: f32,
    pub capacity: f32,
    pub erosion: f32,
    pub deposition: f32,
    pub evaporation: f32,
}

impl PipeParams {
    /// Settings for cells `cell` metres across from the node's: rainfall (mm/yr) and the 0..1
    /// carving, deposition, capacity and evaporation strengths.
    pub fn new(
        cell: f32,
        rainfall_mm: f32,
        carving: f32,
        deposition: f32,
        capacity: f32,
        evaporation: f32,
    ) -> Self {
        PipeParams {
            cell,
            dt: COURANT * cell / (G * PIPE_DEPTH_M).sqrt(),
            rain: rainfall_mm * 1.0e-3 * RUNOFF_SHARE / SIM_SECONDS_PER_YEAR,
            capacity: capacity * CAPACITY_S,
            erosion: carving * EXCHANGE_PER_S,
            deposition: deposition * EXCHANGE_PER_S,
            evaporation: evaporation * EVAPORATION_PER_S,
        }
    }
}

/// Steps between two bank-slippage passes ([`PipeState::slip`]).
pub const SLIP_EVERY: u32 = 4;
/// Bank slippage moves ground steeper than 45° (tan 1) ...
pub const SLIP_TAN: f32 = 1.0;
/// ... by half its excess per pass.
pub const SLIP_RATE: f32 = 0.5;

/// Simulation state, in metres and seconds. Flux order: left, right, top (y-1), bottom (y+1).
pub struct PipeState {
    pub w: u32,
    pub h: u32,
    pub terrain: Vec<f32>,
    pub water: Vec<f32>,
    pub sediment: Vec<f32>,
    pub flux: Vec<[f32; 4]>,
    pub vel: Vec<[f32; 2]>,
    /// Sums over the steps run of the unit discharge |v|·depth (m²/s) and of the suspended
    /// sediment (m), for the flow and sediment maps ([`PipeState::finish`]).
    pub flow_acc: Vec<f32>,
    pub sediment_acc: Vec<f32>,
}

/// A finished run: final terrain (m) and the time-mean unit discharge (m²/s) and suspended
/// sediment (m) over it.
pub struct PipeRun {
    pub terrain: Vec<f32>,
    pub flow: Vec<f32>,
    pub sediment: Vec<f32>,
}

impl PipeState {
    pub fn new(w: u32, h: u32, terrain: Vec<f32>) -> Self {
        let n = (w * h) as usize;
        PipeState {
            w,
            h,
            terrain,
            water: vec![0.0; n],
            sediment: vec![0.0; n],
            flux: vec![[0.0; 4]; n],
            vel: vec![[0.0; 2]; n],
            flow_acc: vec![0.0; n],
            sediment_acc: vec![0.0; n],
        }
    }

    /// Bank slippage (after Šťava et al. 2008): a thermal relaxation at 45° that removes the
    /// one-cell pillars and pits the pipe model otherwise grows where no water flows. It works
    /// at the scale of a cell, which is the scale those artefacts have at any resolution.
    pub fn slip(&mut self, cell: f32) {
        let f = Field {
            w: self.w,
            h: self.h,
            extent: tir_core::Extent::square(self.w as f32 * cell),
            data: std::mem::take(&mut self.terrain),
        };
        self.terrain =
            crate::simulate::thermal::thermal_step(&f, SLIP_TAN * cell, SLIP_RATE, None).data;
    }

    /// Drop the sediment still in suspension back onto the terrain (end of simulation), so
    /// material carried by water is not lost, and average the accumulated maps over `steps`.
    pub fn finish(mut self, steps: u32) -> PipeRun {
        for (b, s) in self.terrain.iter_mut().zip(self.sediment.iter_mut()) {
            *b += *s;
            *s = 0.0;
        }
        mean_over(&mut self.flow_acc, steps);
        mean_over(&mut self.sediment_acc, steps);
        PipeRun {
            terrain: self.terrain,
            flow: self.flow_acc,
            sediment: self.sediment_acc,
        }
    }

    /// `steps` steps with a bank slippage pass after every [`SLIP_EVERY`]th, checking `cancel`
    /// between steps.
    pub fn run(
        mut self,
        p: &PipeParams,
        steps: u32,
        hardness: Option<&[f32]>,
        cancel: &tir_core::CancelToken,
    ) -> Result<PipeRun, CookError> {
        for i in 0..steps {
            cancel.check()?;
            self.step(p, hardness);
            if i % SLIP_EVERY == SLIP_EVERY - 1 {
                self.slip(p.cell);
            }
        }
        Ok(self.finish(steps))
    }

    #[inline]
    fn idx(&self, x: i64, y: i64) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            None
        } else {
            Some((y as u32 * self.w + x as u32) as usize)
        }
    }

    pub fn step(&mut self, p: &PipeParams, hardness: Option<&[f32]>) {
        let w = self.w as i64;
        let n = self.terrain.len();
        let (l, area) = (p.cell, p.cell * p.cell);
        let pipe = p.dt * G * PIPE_DEPTH_M;

        // 1. Rain.
        let water1: Vec<f32> = self.water.iter().map(|d| d + p.dt * p.rain).collect();

        // 2. Flux update (gather on previous flux, current heights), scaled so no cell sends
        // more water than it holds.
        let total: Vec<f32> = self
            .terrain
            .iter()
            .zip(&water1)
            .map(|(b, d)| b + d)
            .collect();
        let mut flux = vec![[0.0f32; 4]; n];
        flux.par_iter_mut().enumerate().for_each(|(i, f)| {
            let (x, y) = ((i as i64) % w, (i as i64) / w);
            let hc = total[i];
            let old = self.flux[i];
            let dirs = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)];
            let mut sum = 0.0;
            for (k, (nx, ny)) in dirs.iter().enumerate() {
                f[k] = match self.idx(*nx, *ny) {
                    Some(j) => (old[k] + pipe * (hc - total[j])).max(0.0),
                    None => 0.0,
                };
                sum += f[k];
            }
            if sum > 0.0 {
                let k = (water1[i] * area / (sum * p.dt)).min(1.0);
                for v in f.iter_mut() {
                    *v *= k;
                }
            }
        });

        // 3. Water volume change and velocity.
        let mut water2 = vec![0.0f32; n];
        let mut vel = vec![[0.0f32; 2]; n];
        water2
            .par_iter_mut()
            .zip(vel.par_iter_mut())
            .enumerate()
            .for_each(|(i, (d2, v))| {
                let (x, y) = ((i as i64) % w, (i as i64) / w);
                let out: f32 = flux[i].iter().sum();
                let in_l = self.idx(x - 1, y).map(|j| flux[j][1]).unwrap_or(0.0);
                let in_r = self.idx(x + 1, y).map(|j| flux[j][0]).unwrap_or(0.0);
                let in_t = self.idx(x, y - 1).map(|j| flux[j][3]).unwrap_or(0.0);
                let in_b = self.idx(x, y + 1).map(|j| flux[j][2]).unwrap_or(0.0);
                let dv = p.dt * (in_l + in_r + in_t + in_b - out);
                *d2 = (water1[i] + dv / area).max(0.0);
                let davg = (water1[i] + *d2) * 0.5;
                let wx = (in_l - flux[i][0] + flux[i][1] - in_r) * 0.5;
                let wy = (in_t - flux[i][2] + flux[i][3] - in_b) * 0.5;
                if davg > DRY_DEPTH_M {
                    *v = [wx / (l * davg), wy / (l * davg)];
                }
            });

        // 4. Erosion / deposition.
        let mut terrain2 = vec![0.0f32; n];
        let mut sediment2 = vec![0.0f32; n];
        terrain2
            .par_iter_mut()
            .zip(sediment2.par_iter_mut())
            .enumerate()
            .for_each(|(i, (b2, s2))| {
                let (x, y) = ((i as i64) % w, (i as i64) / w);
                let b = self.terrain[i];
                let at = |xx: i64, yy: i64| self.idx(xx, yy).map(|j| self.terrain[j]).unwrap_or(b);
                let (bl, br, bt, bb) = (at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1));
                let (dx, dy) = ((br - bl) / (2.0 * l), (bb - bt) / (2.0 * l));
                let sin_tilt = ((dx * dx + dy * dy) / (1.0 + dx * dx + dy * dy))
                    .sqrt()
                    .max(MIN_TILT);
                let speed = (vel[i][0] * vel[i][0] + vel[i][1] * vel[i][1]).sqrt();
                let cap = (p.capacity * sin_tilt * speed.min(V_MAX_M_S))
                    .min(MAX_CONCENTRATION * water2[i]);
                let s = self.sediment[i];
                let hard = hardness.map(|m| 1.0 - m[i]).unwrap_or(1.0);
                // Stability limits: never dig below the lowest neighbour or pile above the
                // highest; that is what turns numerical noise into single-pixel spikes.
                let lo = bl.min(br).min(bt).min(bb);
                let hi = bl.max(br).max(bt).max(bb);
                if cap > s {
                    let e = (p.dt * p.erosion * (cap - s) * hard).min((b - lo).max(0.0) * 0.5);
                    *b2 = b - e;
                    *s2 = s + e;
                } else {
                    let d = (p.dt * p.deposition * (s - cap))
                        .min((hi - b).max(0.0) * 0.5)
                        .max(0.0);
                    *b2 = b + d;
                    *s2 = s - d;
                }
            });

        // 5. Sediment transport in flux form: each pipe carries the share of its cell's
        // sediment that it carries of the cell's water, so what leaves one cell arrives in the
        // next. Then evaporation.
        let shares: Vec<[f32; 4]> = (0..n)
            .into_par_iter()
            .map(|i| out_shares(&flux[i], water1[i] * area, p.dt))
            .collect();
        let mut sediment3 = vec![0.0f32; n];
        sediment3.par_iter_mut().enumerate().for_each(|(i, s3)| {
            let (x, y) = ((i as i64) % w, (i as i64) / w);
            let sh = shares[i];
            let mut s = sediment2[i] * (1.0 - (sh[0] + sh[1] + sh[2] + sh[3]));
            // From the left neighbour's right pipe, the right's left, the top's bottom and the
            // bottom's top.
            for (nx, ny, k) in [(x - 1, y, 1), (x + 1, y, 0), (x, y - 1, 3), (x, y + 1, 2)] {
                if let Some(j) = self.idx(nx, ny) {
                    s += sediment2[j] * shares[j][k];
                }
            }
            *s3 = s;
        });
        let evap = 1.0 - p.evaporation * p.dt;
        for i in 0..n {
            self.flow_acc[i] += (vel[i][0] * vel[i][0] + vel[i][1] * vel[i][1]).sqrt() * water2[i];
            self.sediment_acc[i] += sediment3[i];
            water2[i] *= evap;
        }
        self.terrain = terrain2;
        self.sediment = sediment3;
        self.water = water2;
        self.flux = flux;
        self.vel = vel;
    }
}

/// Share of a cell's water (and so of its sediment) each of its pipes carries out in one step:
/// flux × dt over the cell's water volume (or over the outflow, should rounding leave it
/// larger), so the shares never sum past 1.
#[inline]
pub fn out_shares(flux: &[f32; 4], volume: f32, dt: f32) -> [f32; 4] {
    let out = (flux[0] + flux[1] + flux[2] + flux[3]) * dt;
    let denom = volume.max(out);
    if denom > 0.0 {
        flux.map(|f| f * dt / denom)
    } else {
        [0.0; 4]
    }
}

fn mean_over(acc: &mut [f32], steps: u32) {
    let k = 1.0 / steps.max(1) as f32;
    for v in acc.iter_mut() {
        *v *= k;
    }
}

/// Deposits: 1 at this many metres of ground laid down.
pub const DEPOSIT_FULL_M: f32 = 20.0;
/// Wear: 1 at this many metres of ground worn away.
pub const WEAR_FULL_M: f32 = 10.0;
/// Sediment: 1 where the water carried this many metres of sediment on average.
pub const SEDIMENT_FULL_M: f32 = 5.0;
/// Flow: the time-mean unit discharge (m²/s, water depth × speed) on a log scale, 0 at a
/// trickle of this much ...
pub const FLOW_ZERO_M2_S: f32 = 0.1;
/// ... and 1 at this much.
pub const FLOW_FULL_M2_S: f32 = 100.0;

node!(
    HydraulicErode,
    NodeSchema::new(
        "hydraulic_erode",
        "Hydraulic Erode",
        "Simulate",
        "Lets rain and rivers carve valleys and lay down sediment in the lowlands. Its maps are in fixed units: Deposits is 1 at 20 m of ground laid down, Wear 1 at 10 m worn away, Sediment 1 where the water carried 5 m of sediment on average, and Flow runs from a trickle (0.1 m² of water a second per metre across) to a torrent (100)."
    )
    .migrate(tir_core::migrate::hydraulic_rain)
    .migrate_slider(tir_core::migrate::hydraulic_rain_slider)
    .synonyms(&[
        "rain", "water", "river", "erosion", "valley", "carve", "gully", "sediment", "wash",
        "wear", "silt"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("hardness", DataKind::Mask))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("deposits", DataKind::Mask).change())
    .output(PinSchema::new("flow", DataKind::Mask).change())
    .output(PinSchema::new("wear", DataKind::Mask).change())
    .output(PinSchema::new("sediment", DataKind::Mask).change())
    .param(
        ParamSchema::float(
            "age",
            "Age",
            "How long the rain has been falling.",
            Unit::Years,
            0.0,
            20000.0,
            800.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "rainfall",
            "Rainfall",
            "How much rain falls in a year: a desert gets under 250 mm, a temperate land about 1000, a rainforest 2000 or more.",
            Unit::MillimetresPerYear,
            0.0,
            4000.0,
            1000.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "strength",
            "Carving",
            "How easily water cuts into the ground.",
            Unit::Ratio,
            0.0,
            1.0,
            0.5
        )
        .key()
    )
    .param(ParamSchema::float(
        "deposition",
        "Deposition",
        "How readily carried sediment settles.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(ParamSchema::float(
        "capacity",
        "Sediment capacity",
        "How much sediment fast water can carry.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(ParamSchema::float(
        "evaporation",
        "Evaporation",
        "How fast standing water dries up.",
        Unit::Ratio,
        0.0,
        1.0,
        0.1
    ))
    .reach(5000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let hardness = opt_field(inputs, 1).map(|m| m.data.clone());
        let params = PipeParams::new(
            ctx.cell_m(),
            p_f32(p, "rainfall"),
            p_f32(p, "strength"),
            p_f32(p, "deposition"),
            p_f32(p, "capacity"),
            p_f32(p, "evaporation"),
        );
        let steps = sim_steps(
            ctx,
            "Hydraulic Erode",
            (p_f32(p, "age") * SIM_SECONDS_PER_YEAR) as f64,
            params.dt as f64,
        );
        let run = match crate::gpu::hydraulic(ctx, &src.data, &params, steps, hardness.as_deref())?
        {
            Some(r) => r,
            None => PipeState::new(ctx.w, ctx.h, src.data.clone()).run(
                &params,
                steps,
                hardness.as_deref(),
                ctx.cancel,
            )?,
        };
        ctx.cancel.check()?;
        let map = |v: &[f32], s: MapScale| mask(data_map(ctx.w, ctx.h, ctx.extent, v, s));
        let change: Vec<f32> = run.terrain.iter().zip(&src.data).map(|(a, b)| a - b).collect();
        let laid: Vec<f32> = change.iter().map(|d| d.max(0.0)).collect();
        let worn: Vec<f32> = change.iter().map(|d| (-d).max(0.0)).collect();
        let out = Field {
            w: ctx.w,
            h: ctx.h,
            extent: ctx.extent,
            data: run.terrain,
        };
        Ok(vec![
            height(out),
            map(&laid, MapScale::Linear { full: DEPOSIT_FULL_M }),
            map(
                &run.flow,
                MapScale::Log {
                    zero: FLOW_ZERO_M2_S,
                    full: FLOW_FULL_M2_S,
                },
            ),
            map(&worn, MapScale::Linear { full: WEAR_FULL_M }),
            map(&run.sediment, MapScale::Linear { full: SEDIMENT_FULL_M }),
        ])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent, ParamValue};

    fn tilted(w: u32, h: u32, cell: f32) -> Vec<f32> {
        (0..w * h)
            .map(|i| (w - i % w) as f32 * 0.5 * cell)
            .collect()
    }

    #[test]
    fn water_flows_downhill_and_erodes_the_slope_conserving_mass() {
        let (w, h, cell) = (32u32, 32u32, 8.0f32);
        let terrain = tilted(w, h, cell);
        let mut st = PipeState::new(w, h, terrain.clone());
        let p = PipeParams::new(cell, 3000.0, 0.5, 0.5, 0.5, 0.1);
        for i in 0..60 {
            st.step(&p, None);
            if i % SLIP_EVERY == SLIP_EVERY - 1 {
                st.slip(cell);
            }
        }
        // Water collects at the low (right) edge more than the high (left) edge.
        let left: f32 = (0..h).map(|y| st.water[(y * w + 1) as usize]).sum();
        let right: f32 = (0..h).map(|y| st.water[(y * w + w - 2) as usize]).sum();
        assert!(right > left, "right {right} left {left}");
        // Terrain + suspended sediment is conserved: flux-form transport moves sediment
        // between cells without creating or losing any.
        let before: f64 = terrain.iter().map(|&v| v as f64).sum();
        let after: f64 = st
            .terrain
            .iter()
            .zip(&st.sediment)
            .map(|(b, s)| (b + s) as f64)
            .sum();
        assert!(
            (before - after).abs() / before.abs().max(1.0) < 0.005,
            "mass {before} → {after}"
        );
        assert!(
            st.sediment.iter().any(|&s| s > 1e-4),
            "nothing in suspension"
        );
        // Terrain changed somewhere and stayed finite.
        assert!(st.terrain.iter().all(|v| v.is_finite()));
        assert!(
            st.terrain
                .iter()
                .zip(&terrain)
                .any(|(a, b)| (a - b).abs() > 1e-3)
        );
    }

    #[test]
    fn transport_shares_never_send_more_than_the_cell_holds() {
        let s = out_shares(&[1.0, 2.0, 0.0, 1.0], 1.0, 1.0);
        assert!((s.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        let s = out_shares(&[0.1, 0.0, 0.0, 0.1], 1.0, 1.0);
        assert!((s[0] - 0.1).abs() < 1e-6 && (s[3] - 0.1).abs() < 1e-6);
        assert_eq!(out_shares(&[0.0; 4], 0.0, 1.0), [0.0; 4]);
    }

    /// Smooth hills with a tilt, in metres, over `size` metres.
    fn hills(x: f32, y: f32) -> f32 {
        (x / 300.0).sin() * 40.0 + (y / 230.0).cos() * 30.0 + (x * 0.6 + y * 0.8) / 50.0 * 8.0
    }

    fn cook(n: u32, size: f32, params: &[(&str, f32)]) -> Vec<Field> {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent: Extent::square(size),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let src = from_world(&ctx, hills);
        let mut p = HydraulicErode.schema().default_params();
        for (k, v) in params {
            p.insert((*k).into(), ParamValue::Float(*v));
        }
        HydraulicErode
            .cook(&ctx, &[Some(height(src)), None], &p)
            .unwrap()
            .into_iter()
            .map(|v| (**v.field().unwrap()).clone())
            .collect()
    }

    /// `f` averaged over 2×2 blocks.
    fn halve(f: &Field) -> Vec<f32> {
        let w = f.w / 2;
        (0..w * w)
            .map(|i| {
                let (x, y) = (2 * (i % w), 2 * (i / w));
                (f.get(x, y) + f.get(x + 1, y) + f.get(x, y + 1) + f.get(x + 1, y + 1)) / 4.0
            })
            .collect()
    }

    fn mean(v: &[f32]) -> f64 {
        v.iter().map(|&x| x as f64).sum::<f64>() / v.len() as f64
    }

    fn correlation(a: &[f32], b: &[f32]) -> f64 {
        let (ma, mb) = (mean(a), mean(b));
        let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
        for (&x, &y) in a.iter().zip(b) {
            let (x, y) = (x as f64 - ma, y as f64 - mb);
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        ab / (aa * bb).sqrt().max(1e-30)
    }

    #[test]
    fn the_same_land_erodes_alike_at_256_and_512() {
        // The same 4 km of hills at 16 m and 8 m cells: the finer cook runs twice the steps of
        // half the length over the same simulated time, so the worn and laid-down ground and
        // the maps agree, block for block.
        let coarse = cook(256, 4096.0, &[]);
        let fine = cook(512, 4096.0, &[]);
        let src = |n: u32| {
            let e = Extent::square(4096.0);
            Field::from_fn(n, n, e, |x, y| {
                let [wx, wy] = e.world_at(x, y, n, n);
                hills(wx, wy)
            })
        };
        let change = |out: &Field, n: u32| -> Field {
            let s = src(n);
            Field {
                data: out.data.iter().zip(&s.data).map(|(a, b)| a - b).collect(),
                ..s
            }
        };
        let (c, f) = (change(&coarse[0], 256), change(&fine[0], 512));
        let fh = halve(&f);
        let worn = |v: &[f32]| mean(&v.iter().map(|d| (-d).max(0.0)).collect::<Vec<_>>());
        let (wc, wf) = (worn(&c.data), worn(&fh));
        assert!(wc > 0.01, "too little wear to compare ({wc} m)");
        assert!(
            (wc - wf).abs() / wc < 0.25,
            "mean wear {wc:.4} m at 16 m cells, {wf:.4} m at 8 m"
        );
        let r = correlation(&c.data, &fh);
        assert!(r > 0.6, "height change correlates only {r:.3}");
        // Each map's mean agrees too: they are absolute, not scaled to each cook's maximum.
        for (k, name) in [(1, "deposits"), (2, "flow"), (3, "wear"), (4, "sediment")] {
            let (a, b) = (mean(&coarse[k].data), mean(&halve(&fine[k])));
            assert!(
                (a - b).abs() <= 0.25 * a.max(b) + 1e-3,
                "{name}: mean {a:.4} at 256, {b:.4} at 512"
            );
        }
    }
}
