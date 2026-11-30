//! Tír desktop shell: Simple view ⇄ node graph, viewport, Learn layer, Replay, Build.
//!
//! The app's own parts: [`app`] (state, start-up and one frame), [`core_state`] (the project being
//! edited and its undo steps), [`project_io`] (save, open, replace, close), [`cook_sync`] (the
//! background cook), [`viewport_panel`], [`shortcuts`], [`settings`], [`notices`], [`jobs`]
//! (background work) and [`recovery`] (autosave).

mod actions;
mod app;
mod assistant;
mod bake;
mod canvas;
mod clock;
mod cook;
mod cook_sync;
mod core_state;
mod crash;
mod details;
mod dev;
mod drop_image;
#[cfg(feature = "film")]
mod film;
#[cfg(test)]
pub(crate) mod glyph_tests;
mod groups_ui;
mod jobs;
mod learn;
mod masks_ui;
mod materials_ui;
mod menus;
mod mode;
mod names;
mod notices;
mod paint_ui;
mod palette;
mod panels;
mod param_row;
mod path_ui;
mod picker;
mod platform;
mod play;
mod presets;
mod project_io;
mod recent;
mod recovery;
mod sculpt_ui;
mod settings;
mod shapes_ui;
mod shortcuts;
mod sliders;
#[cfg(test)]
mod soak;
#[cfg(test)]
mod test_support;
mod theme;
mod tool_ui;
pub mod unreal;
mod viewport;
mod viewport_panel;

pub use app::TirApp;
#[cfg(test)]
pub(crate) use core_state::cosmetic;
pub(crate) use core_state::replay_step;
pub use core_state::{Core, NEW_SEEDS, ReplayState, new_seeds_action};
pub use crash::launch;
pub use mode::{FROZEN, LOCKED, LOCKED_ELSEWHERE, Mode, UNFREEZE_HOW, locked_message};
pub(crate) use project_io::Replace;
#[cfg(test)]
pub(crate) use project_io::{load_shipped, open_shipped};
pub use project_io::{open_advanced_lesson, open_recipe, open_scene, refresh_shipped};
pub use settings::{
    BIG_PREVIEW_RES, PREVIEW_RESOLUTIONS, load_mode, load_preview_res, load_settings_on_nodes,
    load_textured_preview, save_mode,
};
pub(crate) use settings::{
    SETTINGS_ON_NODES, read_settings, save_setting, settings_path, textured_preview_changed,
    tir_home,
};
#[cfg(test)]
pub(crate) use test_support::{test_app, test_render_state};

use std::sync::Arc;

/// An engine for pictures rendered on a worker (preset thumbnails, the assistant's look), on
/// the app's own GPU device: a second device made and used beside the window's is not safe on
/// every driver (on NVIDIA with Vulkan, devices made at the same time hung and crashed). Its
/// own cache, so the picture never evicts the cook's results. `None` once the device has
/// stopped (cooking has moved to the processor and the app's engine has no GPU): a picture
/// needs one to be drawn, so the caller goes on without it, and a notice says why.
pub(crate) fn picture_engine(app: &mut TirApp) -> Option<tir_core::Engine> {
    let Some(gpu) = app.engine.backend.clone() else {
        app.core.notices.set(
            PICTURE_NOTICE,
            notices::Level::Warning,
            "Pictures are not drawn while the graphics device is stopped: presets are saved \
             without one and the assistant answers without looking. Save your work, then \
             restart Tír to draw them again.",
        );
        return None;
    };
    Some(tir_core::Engine::new(app.core.registry.clone()).with_backend(Some(gpu)))
}

/// The notice [`picture_engine`] sets when a picture cannot be drawn.
pub(crate) const PICTURE_NOTICE: &str = "pictures";

/// Why a picture was left out, for the preset's message.
pub(crate) const NO_PICTURE_WITHOUT_GPU: &str = "the graphics device has stopped";

pub fn run() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_title("Tír"),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: gpu_options(),
        ..Default::default()
    };
    eframe::run_native(
        "Tír",
        options,
        Box::new(|cc| TirApp::new(cc).map(|a| Box::new(a) as Box<dyn eframe::App>)),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

/// The cook engine shares the window's GPU device, so it needs the adapter's full limits, as
/// the CLI asks for: wgpu's defaults allow 8 storage buffers per stage and the erosion kernels
/// bind up to 11, which left erosion empty in the app while `tir build` was fine. The instance
/// flags are `tir_hal::instance_flags`: no graphics API validation layer in a debug build.
fn gpu_options() -> egui_wgpu::WgpuConfiguration {
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.flags = tir_hal::instance_flags();
    egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(egui_wgpu::WgpuSetupCreateNew {
            device_descriptor: Arc::new(|adapter| wgpu::DeviceDescriptor {
                label: Some("tir device"),
                required_limits: adapter.limits(),
                ..Default::default()
            }),
            ..setup
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod refresh_tests;
#[cfg(test)]
mod tuts_screens;
#[cfg(any(test, feature = "film"))]
mod ui_shots;
#[cfg(test)]
mod window_tests;
