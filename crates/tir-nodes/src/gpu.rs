//! GPU dispatch for the ★ nodes. Every function returns `None` when no GPU backend is attached
//! or the dispatch fails, so callers fall back to the CPU reference.

use crate::simulate::hydraulic::{PipeParams, SLIP_EVERY, SLIP_RATE, SLIP_TALUS};
use tir_core::{CookCtx, Field};
use tir_hal::{ParamBytes::F, ParamBytes::U, Session, pack_params};

pub enum NoiseMode {
    Fbm = 0,
    Ridged = 1,
    Billow = 2,
    CellsCentres = 3,
    CellsEdges = 4,
    CellsInverted = 5,
}

#[allow(clippy::too_many_arguments)]
pub fn noise_gen(
    ctx: &CookCtx,
    mode: NoiseMode,
    scale: f32,
    height: f32,
    octaves: u32,
    lacunarity: f32,
    gain: f32,
    seed: u32,
    jitter: f32,
) -> Option<Field> {
    let gpu = tir_hal::gpu(ctx)?;
    if (ctx.w as u64) * (ctx.h as u64) * 4 > max_buffer_bytes(gpu) {
        return None;
    }
    let e = ctx.extent;
    let params = pack_params(&[
        U(ctx.w),
        U(ctx.h),
        U(octaves),
        U(seed),
        F(e.origin_m[0]),
        F(e.origin_m[1]),
        F(e.size_m[0]),
        F(e.size_m[1]),
        F(scale),
        F(height),
        F(lacunarity),
        F(gain),
        U(mode as u32),
        F(jitter),
        U(0),
        U(0),
    ]);
    let data = gpu
        .run_2d(
            "noise_gen",
            tir_kernels::NOISE_GEN,
            ctx.w,
            ctx.h,
            &params,
            &[],
            1,
        )
        .ok()?;
    Some(Field {
        w: ctx.w,
        h: ctx.h,
        extent: e,
        data,
    })
}

/// Largest storage buffer the device accepts, in bytes.
fn max_buffer_bytes(gpu: &tir_hal::GpuBackend) -> u64 {
    let l = gpu.device.limits();
    l.max_storage_buffer_binding_size.min(l.max_buffer_size)
}

pub fn thermal(
    ctx: &CookCtx,
    src: &Field,
    talus: f32,
    rate: f32,
    steps: u32,
    hardness: Option<&Field>,
) -> Option<Field> {
    let gpu = tir_hal::gpu(ctx)?;
    if (src.data.len() as u64) * 4 > max_buffer_bytes(gpu) {
        return None; // too large for one storage buffer: use the CPU reference
    }
    let mut s = Session::new(gpu);
    let mut a = s.buffer(&src.data);
    let mut b = s.zeros(src.data.len());
    let hard = s.buffer(hardness.map(|h| h.data.as_slice()).unwrap_or(&[]));
    let params = pack_params(&[
        U(ctx.w),
        U(ctx.h),
        F(talus),
        F(rate),
        U(hardness.is_some() as u32),
        U(0),
        U(0),
        U(0),
    ]);
    for _ in 0..steps {
        if ctx.cancel.is_cancelled() {
            return None;
        }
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
    let data = s.read(&a).ok()?;
    Some(Field {
        w: src.w,
        h: src.h,
        extent: src.extent,
        data,
    })
}

/// Returns (terrain, deposit_acc, flow_acc) in cell units.
pub fn hydraulic(
    ctx: &CookCtx,
    terrain: &[f32],
    p: &PipeParams,
    steps: u32,
    hardness: Option<&[f32]>,
) -> Option<(Vec<f32>, Vec<f32>, Vec<f32>)> {
    let gpu = tir_hal::gpu(ctx)?;
    let n = terrain.len();
    if (n as u64) * 16 > max_buffer_bytes(gpu) {
        return None; // the flux buffer would exceed the device limit: CPU reference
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
    let flow_acc = s.zeros(n);
    let deposit_acc = s.zeros(n);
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
        F(p.min_tilt),
        U(hardness.is_some() as u32),
        U(0),
        U(0),
    ]);
    let k = &tir_kernels::HYDRAULIC;
    let slip_params = pack_params(&[
        U(ctx.w),
        U(ctx.h),
        F(SLIP_TALUS),
        F(SLIP_RATE),
        U(0),
        U(0),
        U(0),
        U(0),
    ]);
    for step in 0..steps {
        if ctx.cancel.is_cancelled() {
            return None;
        }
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
        // 3. erosion: terrain_a, sed_a, vel, hardness → terrain_b, sed_b, deposit_acc
        s.dispatch(
            "hydraulic_2",
            k[2],
            ctx.w,
            ctx.h,
            &params,
            &[
                &terrain_a,
                &sed_a,
                &vel,
                &hard,
                &terrain_b,
                &sed_b,
                &deposit_acc,
            ],
        );
        // 4. transport: sed_b, vel, water_b (in place) → sed_c, flow_acc
        s.dispatch(
            "hydraulic_3",
            k[3],
            ctx.w,
            ctx.h,
            &params,
            &[&sed_b, &vel, &water_b, &sed_c, &flow_acc],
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
    let mut t = s.read(&terrain_a).ok()?;
    let sed = s.read(&sed_a).ok()?;
    for (b, sv) in t.iter_mut().zip(&sed) {
        *b += *sv;
    }
    let d = s.read(&deposit_acc).ok()?;
    let f = s.read(&flow_acc).ok()?;
    Some((t, d, f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulate::hydraulic::PipeState;
    use crate::simulate::thermal::thermal_step;
    use std::sync::Arc;
    use tir_core::{CancelToken, Extent};

    fn backend() -> Option<Arc<dyn tir_core::node::Backend>> {
        tir_hal::GpuBackend::new()
            .ok()
            .map(|g| Arc::new(g) as Arc<dyn tir_core::node::Backend>)
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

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
        let cpu = crate::util::from_world(&ctx, |x, y| {
            (f.fbm(x / 700.0, y / 700.0) * 0.5 + 0.5) * 500.0
        });
        let gpu = noise_gen(&ctx, NoiseMode::Fbm, 700.0, 500.0, 6, 2.0, 0.5, 11, 1.0).unwrap();
        assert!(
            max_abs_diff(&cpu.data, &gpu.data) < 0.05,
            "fbm diff {}",
            max_abs_diff(&cpu.data, &gpu.data)
        );
        let cpu = crate::util::from_world(&ctx, |x, y| f.ridged(x / 700.0, y / 700.0) * 500.0);
        let gpu = noise_gen(&ctx, NoiseMode::Ridged, 700.0, 500.0, 6, 2.0, 0.5, 11, 1.0).unwrap();
        assert!(
            max_abs_diff(&cpu.data, &gpu.data) < 0.05,
            "ridged diff {}",
            max_abs_diff(&cpu.data, &gpu.data)
        );
        let cpu = crate::util::from_world(&ctx, |x, y| {
            crate::noise::cells(x / 700.0, y / 700.0, 11, 1.0)
                .0
                .clamp(0.0, 1.0)
                * 500.0
        });
        let gpu = noise_gen(
            &ctx,
            NoiseMode::CellsCentres,
            700.0,
            500.0,
            6,
            2.0,
            0.5,
            11,
            1.0,
        )
        .unwrap();
        assert!(
            max_abs_diff(&cpu.data, &gpu.data) < 0.05,
            "cells diff {}",
            max_abs_diff(&cpu.data, &gpu.data)
        );
    }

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
        let gpu = thermal(&ctx, &src, 0.7, 0.5, 20, None).unwrap();
        let d = max_abs_diff(&cpu.data, &gpu.data);
        assert!(d < 1e-2, "thermal diff {d}");
    }

    #[test]
    fn hydraulic_matches_cpu() {
        let Some(be) = backend() else { return };
        let cancel = CancelToken::new();
        let extent = Extent::square(48.0);
        let ctx = CookCtx {
            w: 48,
            h: 40,
            extent,
            cancel: &cancel,
            backend: Some(&be),
            project_dir: None,
        };
        let src = crate::util::from_world(&ctx, |x, y| {
            (x * 0.25).sin() * 6.0 + (y * 0.2).cos() * 4.0 + (48.0 - x) * 0.4
        });
        let p = PipeParams {
            rain: 0.05,
            ..Default::default()
        };
        let mut st = PipeState::new(48, 40, src.data.clone());
        for i in 0..30 {
            st.step(&p, None);
            if i % SLIP_EVERY == SLIP_EVERY - 1 {
                st.slip();
            }
        }
        st.settle();
        let (t, d, f) = hydraulic(&ctx, &src.data, &p, 30, None).unwrap();
        let dt = max_abs_diff(&st.terrain, &t);
        assert!(dt < 2e-2, "terrain diff {dt}");
        assert!(max_abs_diff(&st.deposit_acc, &d) < 2e-2);
        assert!(
            max_abs_diff(&st.flow_acc, &f) < 5e-2,
            "flow diff {}",
            max_abs_diff(&st.flow_acc, &f)
        );
        assert!(
            t.iter().zip(&src.data).any(|(a, b)| (a - b).abs() > 1e-3),
            "nothing eroded"
        );
    }
}
