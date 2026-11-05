//! The whole app on a headless wgpu device of its own, for tests of its wiring.

use crate::TirApp;
use std::sync::Arc;

/// The whole app on a headless wgpu device of its own, for tests of its wiring (the picker,
/// replacing the project). `None` when there is no adapter (CI containers); on the Mac it must
/// be `Some`. It uses this test run's own Tír folder ([`crate::tir_home`]).
pub(crate) fn test_app() -> Option<TirApp> {
    test_render_state().map(|rs| TirApp::with_render_state(&rs))
}

/// A headless wgpu device with the adapter's full limits and an egui renderer on it, as eframe
/// makes for the window. `None` when there is no adapter.
pub(crate) fn test_render_state() -> Option<egui_wgpu::RenderState> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("tir-ui test"),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .ok()?;
    let target_format = wgpu::TextureFormat::Bgra8Unorm;
    let renderer = egui_wgpu::Renderer::new(&device, target_format, Default::default());
    Some(egui_wgpu::RenderState {
        available_adapters: vec![adapter.clone()],
        adapter,
        instance,
        device,
        queue,
        target_format,
        renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
        surface_config: egui_wgpu::SurfaceConfig {
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: None,
        },
    })
}
