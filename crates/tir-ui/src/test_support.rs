//! The whole app on the test binary's one headless wgpu device, for tests of its wiring. The
//! device and the watchdog that names a stuck test are `tir_hal::test_support`'s.

use crate::TirApp;
use std::sync::Arc;
pub(crate) use tir_hal::test_support::{one_at_a_time, watch};

/// The whole app on the test binary's headless wgpu device, for tests of its wiring (the
/// picker, replacing the project). `None` when there is no adapter (CI containers); on the Mac
/// it must be `Some`. It uses this test run's own Tír folder ([`crate::tir_home`]).
pub(crate) fn test_app() -> Option<TirApp> {
    test_render_state().map(|rs| TirApp::with_render_state(&rs))
}

/// What `tir_cli::make_engine(false)` makes, on the binary's one device: no test makes a
/// device of its own. Without a hardware adapter, an engine without a backend, as there.
pub(crate) fn gpu_engine() -> tir_core::Engine {
    let backend = tir_hal::test_support::gpu().map(|g| g as Arc<dyn tir_core::node::Backend>);
    tir_core::Engine::new(tir_nodes::shared_registry()).with_backend(backend)
}

/// The binary's one headless wgpu device (`tir_hal::test_support::shared_wgpu`) with an egui
/// renderer of its own, as eframe makes for the window. `None` when there is no adapter.
pub(crate) fn test_render_state() -> Option<egui_wgpu::RenderState> {
    watch("getting the GPU device");
    let (instance, adapter, device, queue) = tir_hal::test_support::shared_wgpu()?;
    let target_format = wgpu::TextureFormat::Bgra8Unorm;
    let renderer = egui_wgpu::Renderer::new(device, target_format, Default::default());
    watch("running");
    Some(egui_wgpu::RenderState {
        available_adapters: vec![adapter.clone()],
        adapter: adapter.clone(),
        instance: instance.clone(),
        device: device.clone(),
        queue: queue.clone(),
        target_format,
        renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
        surface_config: egui_wgpu::SurfaceConfig {
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: None,
        },
    })
}
