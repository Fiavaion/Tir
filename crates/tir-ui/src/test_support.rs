//! The whole app on the test binary's one headless wgpu device, for tests of its wiring. The
//! device and the watchdog that names a stuck test are `tir_hal::test_support`'s.

use crate::TirApp;
use std::sync::Arc;
pub(crate) use tir_hal::test_support::{one_at_a_time, watch};

/// The whole app on the test binary's headless wgpu device, for tests of its wiring (the
/// picker, replacing the project). `None` when there is no adapter (CI containers); on the Mac
/// it must be `Some`. It has a Tír folder of its own ([`crate::settings::set_test_home`]), the
/// calling test's from then on: tests running side by side never share a session's heartbeat
/// or open project record, recovery copies, settings, Recent list or Recipe folders.
pub(crate) fn test_app() -> Option<TirApp> {
    let rs = test_render_state()?;
    crate::settings::set_test_home();
    Some(TirApp::with_render_state(&rs))
}

/// One app wiring test at a time: the panel, canvas and details tests and every other test
/// that drives a whole app. Held for the whole test.
pub(crate) fn one_app_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    one_at_a_time(&ONE, "the app wiring lock")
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Two test apps side by side each have a Tír folder of their own, their workers too: one
    /// app's open project and sessions are never another's "other window".
    #[test]
    fn test_apps_side_by_side_never_share_a_tir_folder() {
        let Some(app) = test_app() else {
            return;
        };
        let home = crate::tir_home();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p.tir");
        tir_project::Project::new("P").save(&dir).unwrap();
        app.session.note_open(Some(&dir));
        let job = crate::jobs::Job::spawn("t-home", |_| crate::tir_home());
        match crate::jobs::wait(&job) {
            crate::jobs::Poll::Done(h) => assert_eq!(h, home, "a worker sees its app's folder"),
            _ => panic!("the job did not finish"),
        }
        let (other_home, seen) = std::thread::spawn(move || {
            let other = test_app().unwrap();
            let seen = crate::recovery::in_use_elsewhere(&dir, Some(&other.session));
            (crate::tir_home(), seen)
        })
        .join()
        .unwrap();
        assert_ne!(other_home, home, "a folder of its own");
        assert!(
            !seen,
            "the other test's app is not another window of this one"
        );
    }
}
