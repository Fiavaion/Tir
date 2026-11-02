//! Hydraulic erosion with the virtual-pipes shallow-water model of Mei, Decaudin & Hu
//! (Pacific Graphics 2007, DOI 10.1109/PG.2007.15), implemented from the paper.
//!
//! All passes are gathers over the previous state, so the result is deterministic and the
//! same scheme maps directly onto a GPU kernel. Heights are kept in cell units (metres divided
//! by metres-per-pixel) so slopes are physical and the look is similar across resolutions.

use crate::shapes::node;
use crate::simulate::steps_for_age;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

#[derive(Clone, Copy)]
pub struct PipeParams {
    pub dt: f32,
    pub rain: f32,
    pub capacity: f32,
    pub erosion: f32,
    pub deposition: f32,
    pub evaporation: f32,
    pub min_tilt: f32,
}

impl Default for PipeParams {
    fn default() -> Self {
        PipeParams {
            dt: 0.05,
            rain: 0.01,
            capacity: 1.0,
            erosion: 0.5,
            deposition: 0.5,
            evaporation: 0.02,
            min_tilt: 0.05,
        }
    }
}

/// Simulation state in cell units. Flux order: left, right, top (y-1), bottom (y+1).
pub struct PipeState {
    pub w: u32,
    pub h: u32,
    pub terrain: Vec<f32>,
    pub water: Vec<f32>,
    pub sediment: Vec<f32>,
    pub flux: Vec<[f32; 4]>,
    pub vel: Vec<[f32; 2]>,
    /// Accumulated |velocity| for the flow mask and accumulated deposition for the deposits mask.
    pub flow_acc: Vec<f32>,
    pub deposit_acc: Vec<f32>,
}

/// Bank slippage (after Šťava et al. 2008): every few steps a thermal relaxation at 45° removes
/// the single-cell pillars and pits the pipe model otherwise grows where no water flows.
pub const SLIP_EVERY: u32 = 4;
pub const SLIP_TALUS: f32 = 1.0;
pub const SLIP_RATE: f32 = 0.5;

impl PipeState {
    /// Drop the sediment still in suspension back onto the terrain (end of simulation), so
    /// material carried by water is not lost.
    pub fn settle(&mut self) {
        for (b, s) in self.terrain.iter_mut().zip(self.sediment.iter_mut()) {
            *b += *s;
            *s = 0.0;
        }
    }

    /// One bank-slippage relaxation of the terrain (cell units).
    pub fn slip(&mut self) {
        let f = Field {
            w: self.w,
            h: self.h,
            extent: tir_core::Extent::square(self.w as f32),
            data: std::mem::take(&mut self.terrain),
        };
        self.terrain = crate::simulate::thermal::thermal_step(&f, SLIP_TALUS, SLIP_RATE, None).data;
    }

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
            deposit_acc: vec![0.0; n],
        }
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
        let (w, h) = (self.w as i64, self.h as i64);
        let n = self.terrain.len();
        let g = 9.81;

        // 1. Rain.
        let water1: Vec<f32> = self.water.iter().map(|d| d + p.dt * p.rain).collect();

        // 2. Flux update (gather on previous flux, current heights).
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
                    Some(j) => (old[k] + p.dt * g * (hc - total[j])).max(0.0),
                    None => 0.0,
                };
                sum += f[k];
            }
            if sum > 0.0 {
                let k = (water1[i] / (sum * p.dt)).min(1.0);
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
                *d2 = (water1[i] + dv).max(0.0);
                let davg = (water1[i] + *d2) * 0.5;
                let wx = (in_l - flux[i][0] + flux[i][1] - in_r) * 0.5;
                let wy = (in_t - flux[i][2] + flux[i][3] - in_b) * 0.5;
                if davg > 1e-4 {
                    *v = [wx / davg, wy / davg];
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
                let bl = self
                    .idx(x - 1, y)
                    .map(|j| self.terrain[j])
                    .unwrap_or(self.terrain[i]);
                let br = self
                    .idx(x + 1, y)
                    .map(|j| self.terrain[j])
                    .unwrap_or(self.terrain[i]);
                let bt = self
                    .idx(x, y - 1)
                    .map(|j| self.terrain[j])
                    .unwrap_or(self.terrain[i]);
                let bb = self
                    .idx(x, y + 1)
                    .map(|j| self.terrain[j])
                    .unwrap_or(self.terrain[i]);
                let (dx, dy) = ((br - bl) * 0.5, (bb - bt) * 0.5);
                let sin_tilt = ((dx * dx + dy * dy) / (1.0 + dx * dx + dy * dy))
                    .sqrt()
                    .max(p.min_tilt);
                let speed = (vel[i][0] * vel[i][0] + vel[i][1] * vel[i][1]).sqrt();
                let cap = p.capacity * sin_tilt * speed.min(10.0);
                let s = self.sediment[i];
                let hard = hardness.map(|m| 1.0 - m[i]).unwrap_or(1.0);
                // Stability limits: never dig below the lowest neighbour or pile above the
                // highest; that is what turns numerical noise into single-pixel spikes.
                let b = self.terrain[i];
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

        // 5. Sediment transport (semi-Lagrangian back-trace) and evaporation.
        let mut sediment3 = vec![0.0f32; n];
        sediment3.par_iter_mut().enumerate().for_each(|(i, s3)| {
            let (x, y) = ((i as i64) % w, (i as i64) / w);
            let sx = (x as f32 - vel[i][0] * p.dt).clamp(0.0, (w - 1) as f32);
            let sy = (y as f32 - vel[i][1] * p.dt).clamp(0.0, (h - 1) as f32);
            let (x0, y0) = (sx.floor() as i64, sy.floor() as i64);
            let (tx, ty) = (sx - x0 as f32, sy - y0 as f32);
            let at = |xx: i64, yy: i64| {
                self.idx(xx.min(w - 1), yy.min(h - 1))
                    .map(|j| sediment2[j])
                    .unwrap_or(0.0)
            };
            let a = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
            let b = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
            *s3 = a * (1.0 - ty) + b * ty;
        });
        let evap = 1.0 - p.evaporation * p.dt;
        for i in 0..n {
            self.flow_acc[i] += (vel[i][0] * vel[i][0] + vel[i][1] * vel[i][1]).sqrt() * water2[i];
            self.deposit_acc[i] += (terrain2[i] - self.terrain[i]).max(0.0);
            water2[i] *= evap;
        }
        self.terrain = terrain2;
        self.sediment = sediment3;
        self.water = water2;
        self.flux = flux;
        self.vel = vel;
    }
}

node!(
    HydraulicErode,
    NodeSchema::new(
        "hydraulic_erode",
        "Hydraulic Erode",
        "Simulate",
        "Lets rain and rivers carve valleys and lay down sediment in the lowlands."
    )
    .synonyms(&[
        "rain", "water", "river", "erosion", "valley", "carve", "gully", "sediment", "wash"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("hardness", DataKind::Mask))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("deposits", DataKind::Mask).change())
    .output(PinSchema::new("flow", DataKind::Mask).change())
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
            "rain",
            "Rain",
            "How much rain falls.",
            Unit::Ratio,
            0.0,
            1.0,
            0.3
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
        let mpp = ctx.metres_per_px().max(1e-6);
        let steps = steps_for_age(p_f32(p, "age"), 8.0, ctx.w);
        let params = PipeParams {
            dt: 0.05,
            rain: p_f32(p, "rain") * 0.02,
            capacity: p_f32(p, "capacity") * 2.0,
            erosion: p_f32(p, "strength"),
            deposition: p_f32(p, "deposition"),
            evaporation: p_f32(p, "evaporation") * 0.5,
            min_tilt: 0.05,
        };
        let cells: Vec<f32> = src.data.iter().map(|v| v / mpp).collect();
        let (terrain, deposit_acc, flow_acc) =
            match crate::gpu::hydraulic(ctx, &cells, &params, steps, hardness.as_deref()) {
                Some(r) => r,
                None => {
                    ctx.cancel.check()?;
                    let mut st = PipeState::new(ctx.w, ctx.h, cells);
                    for i in 0..steps {
                        ctx.cancel.check()?;
                        st.step(&params, hardness.as_deref());
                        if i % SLIP_EVERY == SLIP_EVERY - 1 {
                            st.slip();
                        }
                    }
                    st.settle();
                    (st.terrain, st.deposit_acc, st.flow_acc)
                }
            };
        ctx.cancel.check()?;
        let out = Field {
            w: ctx.w,
            h: ctx.h,
            extent: ctx.extent,
            data: terrain.iter().map(|v| v * mpp).collect(),
        };
        let norm = |v: Vec<f32>| {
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
        };
        Ok(vec![
            height(out),
            mask(norm(deposit_acc)),
            mask(norm(flow_acc)),
        ])
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_flows_downhill_and_erodes_the_slope() {
        let (w, h) = (32u32, 32u32);
        let terrain: Vec<f32> = (0..w * h).map(|i| (w - i % w) as f32 * 0.5).collect();
        let mut st = PipeState::new(w, h, terrain.clone());
        let p = PipeParams {
            rain: 0.05,
            ..Default::default()
        };
        for i in 0..60 {
            st.step(&p, None);
            if i % SLIP_EVERY == SLIP_EVERY - 1 {
                st.slip();
            }
        }
        // Water collects at the low (right) edge more than the high (left) edge.
        let left: f32 = (0..h).map(|y| st.water[(y * w + 1) as usize]).sum();
        let right: f32 = (0..h).map(|y| st.water[(y * w + w - 2) as usize]).sum();
        assert!(right > left, "right {right} left {left}");
        // Terrain + suspended sediment is conserved up to the semi-Lagrangian transport's error
        // (measured ~4 % here; a flux-form transport is the planned fix, see STATUS.md).
        let before: f32 = terrain.iter().sum();
        let after: f32 = st
            .terrain
            .iter()
            .zip(&st.sediment)
            .map(|(b, s)| b + s)
            .sum();
        assert!(
            (before - after).abs() / before.abs().max(1.0) < 0.06,
            "mass {before} → {after}"
        );
        // Terrain changed somewhere and stayed finite.
        assert!(st.terrain.iter().all(|v| v.is_finite()));
        assert!(
            st.terrain
                .iter()
                .zip(&terrain)
                .any(|(a, b)| (a - b).abs() > 1e-4)
        );
    }
}
