//! GPU dispatch for the ★ nodes. Every function returns `None` when no GPU backend is attached
//! or the dispatch fails, so callers fall back to the CPU reference. The simulation runs
//! (thermal, hydraulic) return `Err(CookError::Cancelled)` when the cook is cancelled, so a
//! cancel never falls back to a CPU run.

use crate::simulate::fluvial::{FluvialParams, FluvialResult, Scatter};
use crate::simulate::hydraulic::{
    DRY_DEPTH_M, G, MAX_CONCENTRATION, MIN_TILT, PIPE_DEPTH_M, PipeParams, PipeRun, SLIP_EVERY,
    SLIP_RATE, SLIP_TAN, V_MAX_M_S,
};
use tir_core::{CookCtx, CookError, Field};
use tir_hal::{ParamBytes::F, ParamBytes::U, Session, pack_params};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoiseMode {
    Fbm = 0,
    Ridged = 1,
    Billow = 2,
    CellsCentres = 3,
    CellsEdges = 4,
    CellsInverted = 5,
}

/// One noise generator's settings, as the noise kernels take them.
#[derive(Clone, Copy)]
pub struct NoiseSpec {
    pub mode: NoiseMode,
    pub scale: f32,
    pub height: f32,
    pub octaves: u32,
    pub lacunarity: f32,
    pub gain: f32,
    pub seed: u32,
    pub jitter: f32,
}

impl NoiseSpec {
    fn params(&self, ctx: &CookCtx, stretch: f32) -> Vec<u8> {
        let e = ctx.extent;
        pack_params(&[
            U(ctx.w),
            U(ctx.h),
            U(self.octaves),
            U(self.seed),
            F(e.origin_m[0]),
            F(e.origin_m[1]),
            F(e.size_m[0]),
            F(e.size_m[1]),
            F(self.scale),
            F(self.height),
            F(self.lacunarity),
            F(self.gain),
            U(self.mode as u32),
            F(self.jitter),
            F(stretch),
            U(0),
        ])
    }
}

pub fn noise_gen(ctx: &CookCtx, n: &NoiseSpec) -> Option<Field> {
    let gpu = tir_hal::gpu(ctx)?;
    if (ctx.w as u64) * (ctx.h as u64) * 4 > max_buffer_bytes(gpu) {
        return None;
    }
    let data = gpu
        .run_2d(
            "noise_gen",
            tir_kernels::NOISE_GEN,
            ctx.w,
            ctx.h,
            &n.params(ctx, 0.0),
            &[],
            1,
        )
        .ok()?;
    Some(Field {
        w: ctx.w,
        h: ctx.h,
        extent: ctx.extent,
        data,
    })
}

/// [`noise_gen`] stretched `stretch` times along `dir`; the CPU reference is
/// `direction::stretched`. `None` when `dir` was not cooked at the cook's size.
pub fn noise_gen_dir(
    ctx: &CookCtx,
    n: &NoiseSpec,
    stretch: f32,
    dir: &tir_core::DirectionField,
) -> Option<Field> {
    let gpu = tir_hal::gpu(ctx)?;
    if (dir.w, dir.h, dir.extent) != (ctx.w, ctx.h, ctx.extent)
        || (ctx.w as u64) * (ctx.h as u64) * 12 > max_buffer_bytes(gpu)
    {
        return None;
    }
    let flat: Vec<f32> = dir.data.iter().flatten().copied().collect();
    let data = gpu
        .run_2d(
            "noise_gen_dir",
            tir_kernels::NOISE_GEN_DIR,
            ctx.w,
            ctx.h,
            &n.params(ctx, stretch),
            &[&flat],
            1,
        )
        .ok()?;
    Some(Field {
        w: ctx.w,
        h: ctx.h,
        extent: ctx.extent,
        data,
    })
}

/// Largest storage buffer the device accepts, in bytes.
fn max_buffer_bytes(gpu: &tir_hal::GpuBackend) -> u64 {
    let l = gpu.device.limits();
    l.max_storage_buffer_binding_size.min(l.max_buffer_size)
}

/// Thermal Erode without hard rock; the CPU reference is `steps` of
/// `simulate::thermal::thermal_step_with` (each cell at its `repose` drop when given, which
/// needs `hardness`).
pub fn thermal(
    ctx: &CookCtx,
    src: &Field,
    talus: f32,
    rate: f32,
    steps: u32,
    hardness: Option<&Field>,
    repose: Option<&[f32]>,
) -> Result<Option<Field>, CookError> {
    let Some(gpu) = tir_hal::gpu(ctx) else {
        return Ok(None);
    };
    let repose = repose.filter(|_| hardness.is_some());
    // The hardness buffer holds the repose drops after the hardness.
    let per_cell = if repose.is_some() { 8 } else { 4 };
    if (src.data.len() as u64) * per_cell > max_buffer_bytes(gpu) {
        return Ok(None); // too large for one storage buffer: use the CPU reference
    }
    let mut s = Session::new(gpu);
    let mut a = s.buffer(&src.data);
    let mut b = s.zeros(src.data.len());
    let hard = s.buffer(&rock_buffer(hardness, repose));
    let params = pack_params(&[
        U(ctx.w),
        U(ctx.h),
        F(talus),
        F(rate),
        U(hardness.is_some() as u32),
        U(repose.is_some() as u32),
        U(0),
        U(0),
    ]);
    for _ in 0..steps {
        ctx.cancel.check()?;
        s.dispatch(
            "thermal",
            tir_kernels::THERMAL,
            ctx.w,
            ctx.h,
            &params,
            &[&a, &hard, &b],
        );
        std::mem::swap(&mut a, &mut b);
    }
    let Ok(data) = s.read(&a) else {
        return Ok(None);
    };
    Ok(Some(Field {
        w: src.w,
        h: src.h,
        extent: src.extent,
        data,
    }))
}

/// The hardness, then (with `repose`) each cell's repose drop: the thermal kernels' rock buffer.
fn rock_buffer(hardness: Option<&Field>, repose: Option<&[f32]>) -> Vec<f32> {
    let mut v = hardness.map(|h| h.data.clone()).unwrap_or_default();
    v.extend_from_slice(repose.unwrap_or(&[]));
    v
}

/// Thermal Erode over hard rock with loose debris and cliff collapse every `collapse_every`
/// steps; the CPU reference is `simulate::thermal::thermal_run`. Binds at most 5 storage
/// buffers per kernel.
#[allow(clippy::too_many_arguments)]
pub fn thermal_loose(
    ctx: &CookCtx,
    src: &Field,
    talus: f32,
    repose: Option<&[f32]>,
    rate: f32,
    steps: u32,
    hardness: &Field,
    cliff: f32,
    collapse_every: u32,
) -> Result<Option<Field>, CookError> {
    use crate::simulate::thermal::envelope_sweeps;
    let Some(gpu) = tir_hal::gpu(ctx) else {
        return Ok(None);
    };
    // With a bedrock repose the share buffer holds three values per cell.
    let per_cell = if repose.is_some() { 12 } else { 4 };
    if (src.data.len() as u64) * per_cell > max_buffer_bytes(gpu) {
        return Ok(None); // too large for one storage buffer: use the CPU reference
    }
    let n = src.data.len();
    let mut s = Session::new(gpu);
    let mut a = s.buffer(&src.data);
    let mut b = s.zeros(n);
    let hard = s.buffer(&rock_buffer(Some(hardness), repose));
    let k = if repose.is_some() { 1 } else { 0 };
    let share = s.zeros((1 + 2 * k) * n);
    let give = s.zeros((1 + k) * n);
    let loose = s.zeros(n);
    let env = [s.zeros(n), s.zeros(n)];
    let params = pack_params(&[
        U(ctx.w),
        U(ctx.h),
        F(talus),
        F(rate),
        F(cliff),
        U(repose.is_some() as u32),
        U(0),
        U(0),
    ]);
    let sweeps = envelope_sweeps(talus, cliff);
    let (w, h) = (ctx.w, ctx.h);
    for step in 0..steps {
        ctx.cancel.check()?;
        if step % collapse_every.max(1) == 0 {
            let k = tir_kernels::THERMAL_ENVELOPE;
            s.dispatch("thermal_envelope", k, w, h, &params, &[&a, &env[0]]);
            for i in 1..sweeps as usize {
                let (from, to) = (&env[(i - 1) % 2], &env[i % 2]);
                s.dispatch("thermal_envelope", k, w, h, &params, &[from, to]);
            }
            let last = &env[(sweeps as usize - 1) % 2];
            let k = tir_kernels::THERMAL_COLLAPSE;
            s.dispatch("thermal_collapse", k, w, h, &params, &[&a, last, &loose]);
        }
        let k = tir_kernels::THERMAL_SHARE;
        s.dispatch("thermal_share", k, w, h, &params, &[&a, &hard, &share]);
        let k = tir_kernels::THERMAL_GIVE;
        s.dispatch(
            "thermal_give",
            k,
            w,
            h,
            &params,
            &[&a, &share, &hard, &loose, &give],
        );
        let k = tir_kernels::THERMAL_MOVE;
        s.dispatch(
            "thermal_move",
            k,
            w,
            h,
            &params,
            &[&a, &share, &give, &loose, &b],
        );
        std::mem::swap(&mut a, &mut b);
    }
    let Ok(data) = s.read(&a) else {
        return Ok(None);
    };
    Ok(Some(Field {
        w: src.w,
        h: src.h,
        extent: src.extent,
        data,
    }))
}

/// Hydraulic Erode's run on the GPU; the CPU reference is `PipeState::run` (the same passes,
/// in metres and seconds).
pub fn hydraulic(
    ctx: &CookCtx,
    terrain: &[f32],
    p: &PipeParams,
    steps: u32,
    hardness: Option<&[f32]>,
) -> Result<Option<PipeRun>, CookError> {
    let Some(gpu) = tir_hal::gpu(ctx) else {
        return Ok(None);
    };
    let n = terrain.len();
    if (n as u64) * 16 > max_buffer_bytes(gpu) {
        return Ok(None); // the flux buffer would exceed the device limit: CPU reference
    }
    let mut s = Session::new(gpu);
    let mut terrain_a = s.buffer(terrain);
    let mut terrain_b = s.zeros(n);
    let mut water_a = s.zeros(n);
    let mut water_b = s.zeros(n);
    let mut sed_a = s.zeros(n);
    let sed_b = s.zeros(n);
    let mut sed_c = s.zeros(n);
    let mut flux_a = s.zeros(n * 4);
    let mut flux_b = s.zeros(n * 4);
    let vel = s.zeros(n * 2);
    let acc = s.zeros(n * 2);
    let hard = s.buffer(hardness.unwrap_or(&[]));
    let params = pack_params(&[
        U(ctx.w),
        U(ctx.h),
        F(p.dt),
        F(p.rain),
        F(p.capacity),
        F(p.erosion),
        F(p.deposition),
        F(p.evaporation),
        F(MIN_TILT),
        U(hardness.is_some() as u32),
        F(p.cell),
        F(p.dt * G * PIPE_DEPTH_M),
        F(V_MAX_M_S),
        F(DRY_DEPTH_M),
        F(MAX_CONCENTRATION),
        U(0),
    ]);
    let k = &tir_kernels::HYDRAULIC;
    let slip_params = pack_params(&[
        U(ctx.w),
        U(ctx.h),
        F(SLIP_TAN * p.cell),
        F(SLIP_RATE),
        U(0),
        U(0),
        U(0),
        U(0),
    ]);
    for step in 0..steps {
        ctx.cancel.check()?;
        // 1. flux: terrain_a, water_a, flux_a → flux_b
        s.dispatch(
            "hydraulic_0",
            k[0],
            ctx.w,
            ctx.h,
            &params,
            &[&terrain_a, &water_a, &flux_a, &flux_b],
        );
        // 2. water + velocity: water_a, flux_b → water_b, vel
        s.dispatch(
            "hydraulic_1",
            k[1],
            ctx.w,
            ctx.h,
            &params,
            &[&water_a, &flux_b, &water_b, &vel],
        );
        // 3. erosion: terrain_a, sed_a, vel, hardness, water_b → terrain_b, sed_b
        s.dispatch(
            "hydraulic_2",
            k[2],
            ctx.w,
            ctx.h,
            &params,
            &[
                &terrain_a, &sed_a, &vel, &hard, &terrain_b, &sed_b, &water_b,
            ],
        );
        // 4. transport: sed_b, flux_b, water_a, vel, water_b (in place) → sed_c, acc
        s.dispatch(
            "hydraulic_3",
            k[3],
            ctx.w,
            ctx.h,
            &params,
            &[&sed_b, &flux_b, &water_a, &vel, &water_b, &sed_c, &acc],
        );
        std::mem::swap(&mut terrain_a, &mut terrain_b);
        std::mem::swap(&mut water_a, &mut water_b);
        std::mem::swap(&mut flux_a, &mut flux_b);
        std::mem::swap(&mut sed_a, &mut sed_c);
        if step % SLIP_EVERY == SLIP_EVERY - 1 {
            s.dispatch(
                "thermal",
                tir_kernels::THERMAL,
                ctx.w,
                ctx.h,
                &slip_params,
                &[&terrain_a, &hard, &terrain_b],
            );
            std::mem::swap(&mut terrain_a, &mut terrain_b);
        }
    }
    let (Ok(t), Ok(sed), Ok(acc)) = (s.read(&terrain_a), s.read(&sed_a), s.read(&acc)) else {
        return Ok(None);
    };
    // The same finish as the CPU reference: suspended sediment settles, sums become means.
    let mut st = crate::simulate::hydraulic::PipeState::new(ctx.w, ctx.h, t);
    st.sediment = sed;
    st.flow_acc = acc.iter().step_by(2).copied().collect();
    st.sediment_acc = acc.iter().skip(1).step_by(2).copied().collect();
    Ok(Some(st.finish(steps)))
}

/// Most storage buffers one fluvial kernel binds (fluvial_coef).
const FLUVIAL_STORAGE_BUFFERS: u32 = 12;

/// The routing surface over `ground` (the breached surface: hollows drained along their
/// lowest course out, flats along natural courses, low relief laid over gentle ground) and its
/// offset from the ground, as in the CPU reference.
fn route_surface(
    w: u32,
    h: u32,
    extent: tir_core::Extent,
    ground: Vec<f32>,
    noise: &crate::simulate::flow::DrainageNoise,
) -> (Vec<f32>, Vec<f32>) {
    let f = Field {
        w,
        h,
        extent,
        data: ground,
    };
    let route = crate::simulate::flow::breached_surface_with(&f, noise, None);
    let lake = route
        .data
        .iter()
        .zip(&f.data)
        .map(|(&a, &b)| a - b)
        .collect();
    (route.data, lake)
}

/// Stream-power erosion on the GPU; the CPU reference is `simulate::fluvial::fluvial`.
///
/// Per step: receivers over the breached surface (D-infinity facets with a seeded draw),
/// ordered by the last refresh of it (see `fluvial::receivers_ordered`); drainage area by
/// pointer doubling (fixed-point integer atomics, so the sum is order-independent) of the
/// channel cells' hillslope water, plus each hillslope cell's own area
/// (`fluvial::area_from_water`; the hillslope water itself is spread on the CPU with the
/// breached surface, `fluvial::hillslope_water`); the implicit n = 1 update
/// h_i = (h0_i + F_i·min(h_rcv, h0_i)) / (1 + F_i) written as h_i = a_i + min(c_i·h_rcv, g_i),
/// a form that survives composition, so it is solved by pointer jumping in log2(longest flow
/// path) gather passes (after Jain et al., FastFlow, 2024); the change spread over each
/// cell's footprint (`fluvial::spread`), diffusion and talus as stencils.
/// The breached surface is built on the CPU every `ROUTE_EVERY` steps (Priority-Flood is
/// inherently serial; it is a small share of the time). The one difference from the reference: a donor sees its receiver's solved
/// height before the receiver's own deposit is added. With `repose` (and `hardness`) every
/// cell's talus rests at its own drop, as `FluvialExtra::repose` in the reference.
pub fn erosion(
    ctx: &CookCtx,
    src: &Field,
    p: &FluvialParams,
    years: f32,
    steps: u32,
    hardness: Option<&Field>,
    repose: Option<&[f32]>,
) -> Option<FluvialResult> {
    let gpu = tir_hal::gpu(ctx)?;
    let n = src.data.len();
    let repose = repose.filter(|_| hardness.is_some());
    // The rock buffer holds the repose drops after the hardness.
    let per_cell = if repose.is_some() { 8 } else { 4 };
    if steps == 0 || (n as u64) * per_cell > max_buffer_bytes(gpu) {
        return None;
    }
    // A device made with wgpu's default limits (8 storage buffers per stage) cannot build the
    // fluvial pipelines: the dispatches fail validation and the read-backs return buffers no
    // kernel wrote. Refuse up front so the caller runs the CPU reference.
    if gpu.device.limits().max_storage_buffers_per_shader_stage < FLUVIAL_STORAGE_BUFFERS {
        return None;
    }
    let (w, hh) = (src.w, src.h);
    let mpp = src.cell_m();
    let cell_area = mpp * mpp;
    let dt = years / steps as f32;
    let talus_rad = if p.talus_deg > 0.0 {
        p.talus_deg.to_radians()
    } else {
        1.2
    };
    // The receiver draw of each step; only fluvial_rcv reads it.
    let params_at = |level: u32, c: f32, scatter: Scatter| {
        pack_params(&[
            U(w),
            U(hh),
            U(level),
            U(hardness.is_some() as u32),
            F(mpp),
            F(cell_area),
            F(p.k),
            F(p.m),
            F(dt),
            F(p.uplift),
            F(talus_rad),
            F(p.deposition),
            F(c),
            U(scatter.seed),
            U(scatter.origin[0] as u32),
            U(scatter.origin[1] as u32),
        ])
    };
    let params = |level: u32, c: f32| params_at(level, c, Scatter::new(src.extent, mpp, 0, p.seed));
    let thermal_params = pack_params(&[
        U(w),
        U(hh),
        F(p.talus_deg.to_radians().tan() * mpp),
        F(0.5),
        U(hardness.is_some() as u32),
        U(repose.is_some() as u32),
        U(0),
        U(0),
    ]);
    // Explicit diffusion sub-steps, as in the reference.
    let c_total = p.diffusion * dt / cell_area;
    let sub = (c_total / 0.2).ceil().clamp(1.0, 400.0) as u32;
    let diffuse_params = params(0, c_total / sub as f32);

    let mut s = Session::new(gpu);
    let mut h_a = s.buffer(&src.data);
    let mut h_b = s.zeros(n);
    let mut h_c = s.zeros(n);
    let lake = s.zeros(n);
    let key = s.zeros(n);
    let water = s.zeros(n);
    let rcv = s.zeros(n);
    let dist = s.zeros(n);
    let cnt = s.zeros(n);
    let d = [s.zeros(n), s.zeros(n)];
    // Ancestor pointers; during the solve the `len` pair holds the recurrence coefficients c.
    let up = [s.zeros(n), s.zeros(n)];
    let len = [s.zeros(n), s.zeros(n)];
    let a = [s.zeros(n), s.zeros(n)];
    let counter = s.zeros(64);
    let hard = s.buffer(&rock_buffer(hardness, repose));
    let area = s.zeros(n);
    let wear = s.zeros(n);
    let deposit = s.zeros(n);
    // Doubling levels needed last step: flow paths change slowly, so it is a good first guess.
    let mut guess = 8u32;
    let noise = crate::simulate::flow::DrainageNoise::new(
        w,
        hh,
        src.extent,
        crate::simulate::flow::drainage_seed(p.seed),
    );
    for step in 0..steps {
        if ctx.cancel.is_cancelled() {
            return None;
        }
        // Water leaves closed hollows: routing runs over the breached surface, refreshed
        // every few steps from the current heights exactly as in the reference.
        if step % crate::simulate::fluvial::ROUTE_EVERY == 0 {
            let cur = s.read(&h_a).ok()?;
            let (route, offset) = route_surface(w, hh, src.extent, cur, &noise);
            let spread =
                crate::simulate::fluvial::hillslope_water(&route, w as usize, hh as usize, mpp);
            s.write(&key, &route);
            s.write(&lake, &offset);
            s.write(&water, &spread);
        }
        s.dispatch(
            "fluvial_rcv",
            tir_kernels::FLUVIAL_RCV,
            w,
            hh,
            &params_at(0, 0.0, Scatter::new(src.extent, mpp, step, p.seed)),
            &[
                &h_a, &lake, &rcv, &dist, &cnt, &d[0], &d[1], &up[0], &len[0], &counter, &key,
                &water,
            ],
        );
        // Drainage area: double until no flow path is longer than 2^levels. Extra levels are
        // no-ops, so the result does not depend on the guess.
        let mut level = 0u32;
        let levels = loop {
            while level < guess {
                let (i, o) = ((level % 2) as usize, (1 - level % 2) as usize);
                s.dispatch(
                    "fluvial_area",
                    tir_kernels::FLUVIAL_AREA,
                    w,
                    hh,
                    &params(level, 0.0),
                    &[
                        &cnt, &d[o], &d[i], &up[i], &len[i], &up[o], &len[o], &counter,
                    ],
                );
                level += 1;
            }
            let longer = s.read(&counter).ok()?;
            match longer[..level as usize]
                .iter()
                .position(|v| v.to_bits() == 0)
            {
                Some(first_done) => break first_done as u32 + 1,
                None if level >= 30 => return None,
                None => guess = level + 2,
            }
        };
        guess = levels;
        // The incision solve reuses the area buffers: `len` holds the coefficient c and the
        // two `d` buffers hold the clamp term g (the last one is read by the coef pass).
        let last = ((level - 1) % 2) as usize;
        let g = [&d[1 - last], &d[last]];
        s.dispatch(
            "fluvial_hill",
            tir_kernels::FLUVIAL_HILL,
            w,
            hh,
            &params(0, 0.0),
            &[&water, g[1]],
        );
        s.dispatch(
            "fluvial_coef",
            tir_kernels::FLUVIAL_COEF,
            w,
            hh,
            &params(0, 0.0),
            &[
                &h_a, &rcv, &dist, &hard, &cnt, g[1], &area, &a[0], &len[0], g[0], &up[0], &key,
            ],
        );
        for j in 0..levels {
            let (i, o) = ((j % 2) as usize, (1 - j % 2) as usize);
            s.dispatch(
                "fluvial_jump",
                tir_kernels::FLUVIAL_JUMP,
                w,
                hh,
                &params(0, 0.0),
                &[&a[i], &len[i], g[i], &up[i], &a[o], &len[o], g[o], &up[o]],
            );
        }
        let fin = (levels % 2) as usize;
        s.dispatch(
            "fluvial_apply",
            tir_kernels::FLUVIAL_APPLY,
            w,
            hh,
            &params(0, 0.0),
            &[&h_a, &a[fin], g[fin], &rcv, &dist, &h_b, &deposit],
        );
        s.dispatch(
            "fluvial_spread",
            tir_kernels::FLUVIAL_SPREAD,
            w,
            hh,
            &params(0, 0.0),
            &[&h_a, &h_b, &h_c, &wear],
        );
        std::mem::swap(&mut h_a, &mut h_c);
        if p.diffusion > 0.0 {
            for _ in 0..sub {
                s.dispatch(
                    "fluvial_diffuse",
                    tir_kernels::FLUVIAL_DIFFUSE,
                    w,
                    hh,
                    &diffuse_params,
                    &[&h_a, &h_b, &wear, &deposit],
                );
                std::mem::swap(&mut h_a, &mut h_b);
            }
        }
        if p.talus_deg > 0.0 {
            for _ in 0..crate::simulate::fluvial::TALUS_SUBSTEPS {
                s.dispatch(
                    "thermal",
                    tir_kernels::THERMAL,
                    w,
                    hh,
                    &thermal_params,
                    &[&h_a, &hard, &h_b],
                );
                s.dispatch(
                    "fluvial_account",
                    tir_kernels::FLUVIAL_ACCOUNT,
                    w,
                    hh,
                    &params(0, 0.0),
                    &[&h_a, &h_b, &wear, &deposit],
                );
                std::mem::swap(&mut h_a, &mut h_b);
            }
        }
    }
    Some(FluvialResult {
        height: s.read(&h_a).ok()?,
        area: s.read(&area).ok()?,
        wear: s.read(&wear).ok()?,
        deposit: s.read(&deposit).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulate::hydraulic::PipeState;
    use crate::simulate::thermal::thermal_step;
    use std::sync::Arc;
    use tir_core::{CancelToken, Extent};

    fn backend() -> Option<Arc<dyn tir_core::node::Backend>> {
        tir_hal::test_support::gpu().map(|g| g as Arc<dyn tir_core::node::Backend>)
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    fn spec(mode: NoiseMode) -> NoiseSpec {
        NoiseSpec {
            mode,
            scale: 700.0,
            height: 500.0,
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 11,
            jitter: 1.0,
        }
    }

    /// The pattern each mode draws at noise coordinates, as the noise nodes compute it.
    fn cpu_value(mode: NoiseMode, f: &crate::noise::Fractal, x: f32, y: f32) -> f32 {
        let (f1, f2) = crate::noise::cells(x, y, f.seed, 1.0);
        match mode {
            NoiseMode::Fbm => f.fbm(x, y) * 0.5 + 0.5,
            NoiseMode::Ridged => f.ridged(x, y),
            NoiseMode::Billow => f.billow(x, y),
            NoiseMode::CellsCentres => f1.clamp(0.0, 1.0),
            NoiseMode::CellsEdges => (f2 - f1).clamp(0.0, 1.0),
            NoiseMode::CellsInverted => 1.0 - f1.clamp(0.0, 1.0),
        }
    }

    const MODES: [NoiseMode; 6] = [
        NoiseMode::Fbm,
        NoiseMode::Ridged,
        NoiseMode::Billow,
        NoiseMode::CellsCentres,
        NoiseMode::CellsEdges,
        NoiseMode::CellsInverted,
    ];

    #[test]
    fn noise_matches_cpu() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let extent = Extent::square(3000.0);
        let ctx = CookCtx {
            w: 64,
            h: 48,
            extent,
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let f = crate::noise::Fractal {
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 11,
        };
        for mode in MODES {
            let cpu = crate::util::from_world(&ctx, |x, y| {
                cpu_value(mode, &f, x / 700.0, y / 700.0) * 500.0
            });
            let gpu = noise_gen(&ctx, &spec(mode)).unwrap();
            let d = max_abs_diff(&cpu.data, &gpu.data);
            assert!(d < 0.05, "{mode:?} diff {d}");
        }
    }

    /// A direction that turns through every angle across the map, with a strength that runs
    /// from none at the bottom to full at the top, and a band of each fixed axis exactly.
    fn turning(ctx: &CookCtx) -> tir_core::DirectionField {
        let mut d = tir_core::DirectionField::new(ctx.w, ctx.h, ctx.extent);
        for y in 0..ctx.h {
            for x in 0..ctx.w {
                let a = if x < 12 {
                    (x as f32) * std::f32::consts::PI / 12.0
                } else {
                    x as f32 * 0.11 + y as f32 * 0.05
                };
                let [ax, ay] = tir_core::axis(a.cos(), a.sin());
                let s = (y as f32 / (ctx.h - 1) as f32).clamp(0.0, 1.0);
                d.data[(y * ctx.w + x) as usize] = [ax, ay, s];
            }
        }
        d
    }

    #[test]
    fn stretched_noise_matches_cpu() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 96,
            h: 64,
            extent: Extent {
                origin_m: [-2500.0, 1200.0],
                size_m: [6000.0, 4000.0],
            },
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let f = crate::noise::Fractal {
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 11,
        };
        let dir = turning(&ctx);
        for mode in MODES {
            for stretch in [1.0, 2.5, 6.0] {
                let mean = crate::noise_nodes::pattern_mean(mode);
                let cpu = crate::direction::from_world_dir(&ctx, &dir, |x, y, d| {
                    crate::direction::stretched(
                        x / 700.0,
                        y / 700.0,
                        d,
                        stretch,
                        mean,
                        (0.0, 1.0),
                        |a, b| cpu_value(mode, &f, a, b),
                    ) * 500.0
                });
                let gpu = noise_gen_dir(&ctx, &spec(mode), stretch, &dir).unwrap();
                let d = max_abs_diff(&cpu.data, &gpu.data);
                assert!(d < 0.05, "{mode:?} stretch {stretch}: diff {d}");
                // The bottom row has no strength: exactly the round pattern's arithmetic.
                let round = noise_gen(&ctx, &spec(mode)).unwrap();
                let row = ctx.w as usize;
                assert_eq!(gpu.data[..row], round.data[..row], "{mode:?}");
            }
        }
        // A direction cooked at another size is left to the CPU.
        let other = tir_core::DirectionField::new(10, 10, ctx.extent);
        assert!(noise_gen_dir(&ctx, &spec(NoiseMode::Fbm), 3.0, &other).is_none());
    }

    #[test]
    fn noise_nodes_agree_between_cpu_and_gpu_wired_or_not() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let ctx = |backend| CookCtx {
            w: 80,
            h: 80,
            extent: Extent::square(5000.0),
            cancel: &cancel,
            backend,
            project_dir: None,
        };
        let (cpu, gpu) = (ctx(None), ctx(Some(&be)));
        let dir = tir_core::Value::Direction(Arc::new(turning(&cpu)));
        let reg = crate::registry();
        for t in ["fractal_noise", "ridged_noise", "billow", "cells"] {
            let imp = reg.get(t).unwrap();
            let p = imp.schema().default_params();
            for inputs in [vec![None], vec![Some(dir.clone())]] {
                let a = imp.cook(&cpu, &inputs, &p).unwrap();
                let b = imp.cook(&gpu, &inputs, &p).unwrap();
                let d = max_abs_diff(&a[0].field().unwrap().data, &b[0].field().unwrap().data);
                let hgt = p["height"].as_f32();
                assert!(
                    d < 1e-4 * hgt,
                    "{t} wired {}: diff {d}",
                    inputs[0].is_some()
                );
            }
        }
    }

    /// Bounds on the GPU's departure from the CPU reference. The kernels run the same passes
    /// in the same order; f32 rounding (fused multiply-adds, sqrt) differs by an ulp or so per
    /// pass and is carried along by the following steps, so the bounds are a few hundred ulps of
    /// the relief, not exact.
    const THERMAL_PARITY_M: f32 = 1e-3;
    const HYDRAULIC_PARITY_M: f32 = 5e-4;
    /// Bound on the GPU's departure from the CPU in a 0..1 data map.
    const MAP_PARITY: f32 = 2e-4;

    #[test]
    fn thermal_matches_cpu() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let extent = Extent::square(64.0);
        let ctx = CookCtx {
            w: 64,
            h: 64,
            extent,
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let src = crate::util::from_world(&ctx, |x, y| {
            ((x * 0.3).sin() + (y * 0.2).cos()) * 20.0
                + if x > 30.0 && x < 34.0 { 60.0 } else { 0.0 }
        });
        let mut cpu = src.clone();
        for _ in 0..20 {
            cpu = thermal_step(&cpu, 0.7, 0.5, None);
        }
        let gpu = thermal(&ctx, &src, 0.7, 0.5, 20, None, None)
            .unwrap()
            .unwrap();
        let d = max_abs_diff(&cpu.data, &gpu.data);
        eprintln!("thermal parity {d:e} m");
        assert!(d < THERMAL_PARITY_M, "thermal diff {d}");
    }

    #[test]
    fn thermal_over_hard_rock_matches_cpu() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let extent = Extent::square(64.0);
        let ctx = CookCtx {
            w: 64,
            h: 64,
            extent,
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        // A hard mesa with a soft notch, over rolling soft ground: debris, slides and collapse.
        let src = crate::util::from_world(&ctx, |x, y| {
            ((x * 0.3).sin() + (y * 0.2).cos()) * 5.0
                + if (20.0..44.0).contains(&x) && (16.0..48.0).contains(&y) {
                    50.0
                } else {
                    0.0
                }
        });
        let hard = crate::util::from_world(&ctx, |x, y| {
            if (20.0..44.0).contains(&x) && (16.0..48.0).contains(&y) && !(30.0..34.0).contains(&y)
            {
                1.0
            } else {
                0.2
            }
        });
        let (talus, cliff) = (0.7, 12.0);
        // Hard rock steeper than the debris (35° on 1 m cells, hard rock up to 50° more).
        let repose = crate::simulate::thermal::repose_per_cell(35.0, 50.0, 1.0, Some(&hard));
        for rock in [None, repose.as_deref()] {
            let cpu = crate::simulate::thermal::thermal_run(
                &src, talus, rock, 0.5, 40, &hard, cliff, 8, &cancel,
            )
            .unwrap();
            let gpu = thermal_loose(&ctx, &src, talus, rock, 0.5, 40, &hard, cliff, 8)
                .unwrap()
                .unwrap();
            let d = max_abs_diff(&cpu.data, &gpu.data);
            eprintln!("thermal over hard rock parity {d:e} m");
            assert!(d < THERMAL_PARITY_M, "thermal over hard rock diff {d}");
            assert!(max_abs_diff(&cpu.data, &src.data) > 1.0, "nothing moved");
        }
    }

    #[test]
    fn thermal_with_repose_by_hardness_matches_cpu() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let extent = Extent::square(64.0);
        let ctx = CookCtx {
            w: 64,
            h: 64,
            extent,
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let src = crate::util::from_world(&ctx, |x, y| {
            ((x * 0.3).sin() + (y * 0.2).cos()) * 20.0
                + if x > 30.0 && x < 34.0 { 60.0 } else { 0.0 }
        });
        let hard = crate::util::from_world(&ctx, |_, y| (y / 64.0).clamp(0.0, 1.0));
        let repose = crate::simulate::thermal::repose_per_cell(30.0, 50.0, 1.0, Some(&hard));
        let rock = crate::simulate::thermal::Talus::PerCell(repose.as_deref().unwrap());
        let mut cpu = src.clone();
        for _ in 0..20 {
            cpu = crate::simulate::thermal::thermal_step_with(&cpu, rock, 0.5, Some(&hard));
        }
        let gpu = thermal(&ctx, &src, 0.7, 0.5, 20, Some(&hard), repose.as_deref())
            .unwrap()
            .unwrap();
        let d = max_abs_diff(&cpu.data, &gpu.data);
        eprintln!("thermal by hardness parity {d:e} m");
        assert!(d < THERMAL_PARITY_M, "thermal by hardness diff {d}");
    }

    #[test]
    fn hydraulic_matches_cpu() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let extent = Extent::square(48.0 * 8.0);
        let ctx = CookCtx {
            w: 48,
            h: 40,
            extent,
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let src = crate::util::from_world(&ctx, |x, y| {
            (x * 0.03).sin() * 40.0 + (y * 0.025).cos() * 30.0 + (384.0 - x) * 0.4
        });
        let p = PipeParams::new(ctx.cell_m(), 3000.0, 0.5, 0.5, 0.5, 0.1);
        let cpu = PipeState::new(48, 40, src.data.clone())
            .run(&p, 30, None, &cancel)
            .unwrap();
        let gpu = hydraulic(&ctx, &src.data, &p, 30, None).unwrap().unwrap();
        let dt = max_abs_diff(&cpu.terrain, &gpu.terrain);
        let df = max_abs_diff(&cpu.flow, &gpu.flow);
        let ds = max_abs_diff(&cpu.sediment, &gpu.sediment);
        let fmax = cpu.flow.iter().cloned().fold(0.0, f32::max);
        let smax = cpu.sediment.iter().cloned().fold(0.0, f32::max);
        eprintln!(
            "hydraulic parity: terrain {dt:e} m, flow {df:e} of {fmax}, sediment {ds:e} of {smax}"
        );
        assert!(dt < HYDRAULIC_PARITY_M, "terrain diff {dt}");
        assert!(df < 1e-3 * fmax.max(1e-3), "flow diff {df} of {fmax}");
        assert!(ds < 1e-3 * smax.max(1e-4), "sediment diff {ds} of {smax}");
        assert!(
            gpu.terrain
                .iter()
                .zip(&src.data)
                .any(|(a, b)| (a - b).abs() > 1e-2),
            "nothing eroded"
        );
    }

    /// Every output of a node cooked on the GPU and on the CPU: heights within `height_m`,
    /// data maps within [`MAP_PARITY`].
    fn node_outputs_match(
        node: &dyn tir_core::NodeImpl,
        inputs: impl Fn(&CookCtx) -> Vec<Option<tir_core::Value>>,
        height_m: f32,
    ) {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let ctx = |backend| CookCtx {
            w: 96,
            h: 96,
            extent: Extent::square(768.0),
            cancel: &cancel,
            backend,
            project_dir: None,
        };
        let (g, c) = (ctx(Some(&be)), ctx(None));
        let p = node.schema().default_params();
        let gpu = node.cook(&g, &inputs(&g), &p).unwrap();
        let cpu = node.cook(&c, &inputs(&c), &p).unwrap();
        for (k, (a, b)) in gpu.iter().zip(&cpu).enumerate() {
            let pin = &node.schema().outputs[k];
            let (a, b) = (a.field().unwrap(), b.field().unwrap());
            let d = max_abs_diff(&a.data, &b.data);
            let bound = match pin.kind {
                tir_core::DataKind::Height => height_m,
                _ => MAP_PARITY,
            };
            eprintln!("{} {}: {d:e}", node.schema().type_id, pin.name);
            assert!(
                d < bound,
                "{}.{}: GPU and CPU differ by {d}",
                node.schema().type_id,
                pin.name
            );
            if k > 0 {
                assert!(a.data.iter().any(|&v| v > 0.0), "{}: empty map", pin.name);
            }
        }
    }

    fn rough_hills(ctx: &CookCtx) -> Field {
        crate::util::from_world(ctx, |x, y| {
            (x * 0.02).sin() * 60.0
                + (y * 0.017).cos() * 45.0
                + (768.0 - x) * 0.3
                + if (300.0..420.0).contains(&x) {
                    80.0
                } else {
                    0.0
                }
        })
    }

    #[test]
    fn hydraulic_node_maps_match_between_cpu_and_gpu() {
        node_outputs_match(
            &crate::simulate::hydraulic::HydraulicErode,
            |c| vec![Some(crate::util::height(rough_hills(c))), None],
            HYDRAULIC_PARITY_M,
        );
    }

    #[test]
    fn thermal_node_maps_match_between_cpu_and_gpu() {
        node_outputs_match(
            &crate::simulate::thermal::ThermalErode,
            |c| vec![Some(crate::util::height(rough_hills(c))), None],
            THERMAL_PARITY_M,
        );
        node_outputs_match(
            &crate::simulate::thermal::ThermalErode,
            |c| {
                let hard = crate::util::from_world(c, |x, _| if x < 384.0 { 0.9 } else { 0.1 });
                vec![
                    Some(crate::util::height(rough_hills(c))),
                    Some(crate::util::mask(hard)),
                ]
            },
            THERMAL_PARITY_M,
        );
    }

    #[test]
    fn a_cancelled_gpu_run_reports_cancelled_instead_of_falling_back() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        cancel.cancel();
        let ctx = CookCtx {
            w: 16,
            h: 16,
            extent: Extent::square(128.0),
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let src = crate::util::from_world(&ctx, |x, _| x);
        let hard = Field::new(16, 16, ctx.extent);
        let p = PipeParams::new(8.0, 1000.0, 0.5, 0.5, 0.5, 0.1);
        let cancelled = |r: Result<bool, CookError>| r == Err(CookError::Cancelled);
        assert!(cancelled(
            thermal(&ctx, &src, 1.0, 0.5, 4, None, None).map(|r| r.is_some())
        ));
        assert!(cancelled(
            thermal_loose(&ctx, &src, 1.0, None, 0.5, 4, &hard, 10.0, 8).map(|r| r.is_some())
        ));
        assert!(cancelled(
            hydraulic(&ctx, &src.data, &p, 4, None).map(|r| r.is_some())
        ));
    }

    /// A 256² ridged massif on a tilted plain, the shape of the alpine Scene, and that
    /// Scene's erosion settings.
    fn erosion_case(ctx: &CookCtx) -> (Field, FluvialParams) {
        let f = crate::noise::Fractal {
            octaves: 6,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 25,
        };
        let src = crate::util::from_world(ctx, |x, y| {
            f.ridged(x / 4200.0, y / 4200.0) * 2300.0 + 300.0 + y * 0.08
        });
        let p = FluvialParams {
            k: 0.8 * 4e-5,
            m: 0.5,
            diffusion: 0.15 * 0.05,
            talus_deg: 40.0,
            deposition: 0.3,
            uplift: 0.0,
            seed: 1,
        };
        (src, p)
    }

    fn correlation(a: &[f32], b: &[f32]) -> f64 {
        let n = a.len() as f64;
        let ma = a.iter().map(|&v| v as f64).sum::<f64>() / n;
        let mb = b.iter().map(|&v| v as f64).sum::<f64>() / n;
        let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
        for (&x, &y) in a.iter().zip(b) {
            let (dx, dy) = (x as f64 - ma, y as f64 - mb);
            sab += dx * dy;
            saa += dx * dx;
            sbb += dy * dy;
        }
        sab / (saa * sbb).sqrt()
    }

    #[test]
    fn erosion_resembles_cpu() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 256,
            h: 256,
            extent: Extent::square(12000.0),
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let (src, p) = erosion_case(&ctx);
        let (age, steps) = (200_000.0, 110);
        // The default seed and another one: both backends draw the same random streams.
        let mut first_gpu: Option<Vec<f32>> = None;
        for seed in [1, 4242] {
            let p = FluvialParams { seed, ..p };
            let cpu =
                crate::simulate::fluvial::fluvial(&src, &p, age, steps, None, || Ok(())).unwrap();
            let gpu = erosion(&ctx, &src, &p, age, steps, None, None).unwrap();
            assert!(gpu.height.iter().all(|v| v.is_finite()));
            let (lo, hi) = src.min_max();
            let relief = hi - lo;
            let mean_diff = cpu
                .height
                .iter()
                .zip(&gpu.height)
                .map(|(a, b)| (a - b).abs() as f64)
                .sum::<f64>()
                / src.data.len() as f64;
            let rel = mean_diff / relief as f64;
            // What erosion did, on each backend.
            let cut =
                |h: &[f32]| -> Vec<f32> { h.iter().zip(&src.data).map(|(a, b)| a - b).collect() };
            let cut_corr = correlation(&cut(&cpu.height), &cut(&gpu.height));
            let log_area = |a: &[f32]| -> Vec<f32> { a.iter().map(|v| v.max(1.0).ln()).collect() };
            let area_corr = correlation(&log_area(&cpu.area), &log_area(&gpu.area));
            let wear_corr = correlation(&cpu.wear, &gpu.wear);
            eprintln!(
                "erosion GPU vs CPU, seed {seed}: mean |dh| {mean_diff:.2} m = {:.3}% of relief, \
             cut corr {cut_corr:.3}, log-area corr {area_corr:.3}, wear corr {wear_corr:.3}",
                rel * 100.0
            );
            // Measured on M5 Pro: 0.13 %, 0.999, 0.965, 0.999. Per-cell log area is the loosest
            // because a channel that moves by one cell on a flat decorrelates both cells.
            assert!(
                rel < 0.01,
                "mean height difference {:.2}% of relief",
                rel * 100.0
            );
            assert!(cut_corr > 0.95, "erosion pattern correlation {cut_corr}");
            assert!(area_corr > 0.75, "drainage area correlation {area_corr}");
            assert!(wear_corr > 0.95, "wear correlation {wear_corr}");
            match &first_gpu {
                None => first_gpu = Some(gpu.height),
                Some(h) => assert_ne!(h, &gpu.height, "the seed changes the GPU result"),
            }
        }
    }

    #[test]
    fn erosion_declines_a_device_with_default_limits() {
        // The app once made its device with wgpu's default limits; erosion must hand back None
        // (CPU fallback) rather than buffers no kernel wrote.
        // A device of its own, with other limits, made while no other test makes one.
        let made = tir_hal::test_support::with_device_lock(|| {
            let instance = wgpu::Instance::new(tir_hal::instance_descriptor());
            let adapter = pollster::block_on(
                instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
            )
            .ok()?;
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            }))
            .ok()
        });
        let Some((device, queue)) = made else {
            return;
        };
        assert!(device.limits().max_storage_buffers_per_shader_stage < FLUVIAL_STORAGE_BUFFERS);
        let be: Arc<dyn tir_core::node::Backend> = Arc::new(tir_hal::GpuBackend::from_device(
            device,
            queue,
            "default limits".into(),
        ));
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 64,
            h: 64,
            extent: Extent::square(4000.0),
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let (src, p) = erosion_case(&ctx);
        assert!(erosion(&ctx, &src, &p, 10_000.0, 4, None, None).is_none());
    }

    #[test]
    fn erosion_is_deterministic() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 200,
            h: 150,
            extent: Extent::square(9000.0),
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let (src, p) = erosion_case(&ctx);
        let a = erosion(&ctx, &src, &p, 150_000.0, 40, None, None).unwrap();
        let b = erosion(&ctx, &src, &p, 150_000.0, 40, None, None).unwrap();
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&a.height), bits(&b.height));
        assert_eq!(bits(&a.area), bits(&b.area));
        assert_eq!(bits(&a.wear), bits(&b.wear));
        assert_eq!(bits(&a.deposit), bits(&b.deposit));
    }

    #[test]
    fn erosion_cuts_an_edge_sill_like_the_cpu() {
        // The cone-shaped hollow of fluvial's basin tests: its lowest way out is over the map
        // edge, which only the edge-spill rule lets erosion cut.
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 96,
            h: 96,
            extent: Extent::square(4800.0),
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let src = Field::from_fn(96, 96, ctx.extent, |x, y| {
            let r = ((x as f32 - 48.0).powi(2) + (y as f32 - 40.0).powi(2)).sqrt();
            100.0 + 6.0 * r
        });
        let p = FluvialParams {
            k: 0.5 * 4e-5,
            m: 0.5,
            diffusion: 0.005,
            talus_deg: 38.0,
            deposition: 0.4,
            uplift: 0.0,
            seed: 1,
        };
        let cpu =
            crate::simulate::fluvial::fluvial(&src, &p, 100_000.0, 60, None, || Ok(())).unwrap();
        let gpu = erosion(&ctx, &src, &p, 100_000.0, 60, None, None).unwrap();
        let sill = 48;
        let (c, g) = (cpu.height[sill], gpu.height[sill]);
        assert!(
            src.data[sill] - g > 100.0,
            "GPU edge sill {} -> {g}",
            src.data[sill]
        );
        assert!((c - g).abs() < 1.0, "edge sill: CPU {c}, GPU {g}");
    }

    #[test]
    fn ordered_receivers_match_the_cpu_on_exact_ties() {
        // Terraced heights and a terraced ordering key: whole rows and pairs of columns tie
        // exactly, so the tie rules (neighbour order, index order on equal keys) decide.
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let (w, h) = (48u32, 40u32);
        let ctx = CookCtx {
            w,
            h,
            extent: Extent::square(480.0),
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let gpu = tir_hal::gpu(&ctx).unwrap();
        let n = (w * h) as usize;
        let mpp = ctx.extent.metres_per_px(w);
        let terrace = |x: u32, y: u32| ((x / 2) as f32 * 3.0 + (y / 4) as f32 * 2.0).min(40.0);
        let hgt: Vec<f32> = (0..n as u32).map(|i| terrace(i % w, i / w)).collect();
        let key: Vec<f32> = (0..n as u32)
            .map(|i| terrace(i % w, i / w) + if (i / w) % 3 == 0 { 0.0 } else { 1.0 })
            .collect();
        let scatter = Scatter::new(ctx.extent, mpp, 3, 1);
        let (rcv_cpu, _) = crate::simulate::fluvial::receivers_ordered(
            &hgt, &key, w as usize, h as usize, mpp, scatter,
        );
        let mut s = Session::new(gpu);
        let (hb, lake, kb, water) = (s.buffer(&hgt), s.zeros(n), s.buffer(&key), s.zeros(n));
        let rcv = s.zeros(n);
        let bufs = [
            s.zeros(n),
            s.zeros(n),
            s.zeros(n),
            s.zeros(n),
            s.zeros(n),
            s.zeros(n),
        ];
        let counter = s.zeros(64);
        let params = pack_params(&[
            U(w),
            U(h),
            U(0),
            U(0),
            F(mpp),
            F(mpp * mpp),
            F(0.0),
            F(0.5),
            F(1.0),
            F(0.0),
            F(1.0),
            F(0.0),
            F(0.0),
            U(scatter.seed),
            U(scatter.origin[0] as u32),
            U(scatter.origin[1] as u32),
        ]);
        s.dispatch(
            "fluvial_rcv",
            tir_kernels::FLUVIAL_RCV,
            w,
            h,
            &params,
            &[
                &hb, &lake, &rcv, &bufs[0], &bufs[1], &bufs[2], &bufs[3], &bufs[4], &bufs[5],
                &counter, &kb, &water,
            ],
        );
        let rcv_gpu: Vec<u32> = s.read(&rcv).unwrap().iter().map(|v| v.to_bits()).collect();
        let ties = (0..n).filter(|&i| rcv_cpu[i] as usize != i).count();
        assert!(ties > n / 2, "most cells have a receiver");
        assert_eq!(rcv_cpu, rcv_gpu);
    }
}
