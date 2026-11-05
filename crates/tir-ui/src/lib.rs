//! Tír desktop shell: Simple view ⇄ node graph, viewport, Learn layer, Replay, Build.
//!
//! The app's own parts: [`app`] (state, start-up and one frame), [`core_state`] (the project being
//! edited and its undo steps), [`project_io`] (save, open, replace, close), [`cook_sync`] (the
//! background cook), [`viewport_panel`], [`shortcuts`], [`settings`], [`notices`], [`jobs`]
//! (background work) and [`recovery`] (autosave).

mod actions;
mod app;
mod assistant;
mod canvas;
mod cook;
mod cook_sync;
mod core_state;
mod details;
mod dev;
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
mod settings;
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

/// An engine with a GPU device of its own, for pictures rendered off the UI thread (preset
/// thumbnails, the assistant's look). In tests it is on the run's one shared device instead:
/// tests making devices in parallel crash the driver (see `test_support`).
pub(crate) fn picture_engine() -> tir_core::Engine {
    #[cfg(test)]
    return test_support::gpu_engine();
    #[cfg(not(test))]
    tir_cli::make_engine(false)
}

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
/// bind up to 11, which left erosion empty in the app while `tir build` was fine.
fn gpu_options() -> egui_wgpu::WgpuConfiguration {
    egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(egui_wgpu::WgpuSetupCreateNew {
            device_descriptor: Arc::new(|adapter| wgpu::DeviceDescriptor {
                label: Some("tir device"),
                required_limits: adapter.limits(),
                ..Default::default()
            }),
            ..egui_wgpu::WgpuSetupCreateNew::without_display_handle()
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod refresh_tests;
