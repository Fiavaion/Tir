//! The app: its state, start-up, and the order of one frame.

use crate::cook::CookWorker;
use crate::cook_sync::BigPreview;
use crate::notices::{self, Level, StatusClock};
use crate::project_io::{Io, OPEN_NOTICE, Pending, opens_on_graph};
use crate::{
    Core, Mode, ReplayState, assistant, canvas, dev, groups_ui, learn, load_mode, load_preview_res,
    load_settings_on_nodes, masks_ui, materials_ui, paint_ui, palette, panels, path_ui, picker,
    presets, recent, recovery, replay_step, settings, shapes_ui, unreal, viewport,
};
use egui_snarl::Snarl;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tir_core::{Engine, Graph, Value};
use tir_project::Project;

/// The notice key for a setting that could not be saved.
const SETTINGS_NOTICE: &str = "settings";
const LESSONS_NOTICE: &str = "lessons";
/// The notice key for a recovery copy that could not be written.
const AUTOSAVE_NOTICE: &str = "autosave";
/// The notice key for a lost graphics device.
pub(crate) const GPU_NOTICE: &str = "gpu";

pub struct TirApp {
    pub core: Core,
    pub(crate) engine: Arc<Engine>,
    pub(crate) worker: CookWorker,
    pub(crate) snarl: Snarl<groups_ui::Item>,
    /// Group level shown on the canvas, group selection and last frame's layout.
    pub(crate) canvas: groups_ui::CanvasView,
    pub(crate) cooked_rev: u64,
    pub(crate) last_cook_ms: f64,
    pub(crate) last_nodes_cooked: usize,
    pub(crate) result: Option<Vec<Value>>,
    pub(crate) colour_result: Option<Arc<tir_core::ColourField>>,
    pub(crate) water_result: Option<Arc<tir_core::Field>>,
    /// The material's textured look from the last cook, when the project has a material.
    pub(crate) material_look: Option<crate::cook::MaterialLook>,
    /// The mask the Mask view shows (a selected mask node's, a group's, or a brush's), and what
    /// it was cooked for.
    pub(crate) mask_view: masks_ui::MaskView,
    /// The selected mask node's or group's overlay last frame, to notice when one is chosen.
    pub(crate) last_chosen_overlay: Option<masks_ui::MaskOverlay>,
    /// The Material panel, with the material layer it shows in the Mask view.
    pub(crate) materials: materials_ui::MaterialsState,
    /// View ▸ Outliner (Advanced).
    pub(crate) show_outliner: bool,
    /// Help ▸ Keys and mouse is open.
    pub(crate) show_keys: bool,
    /// View ▸ Settings on nodes: key settings drawn on each canvas node.
    pub(crate) settings_on_nodes: bool,
    pub(crate) viewport: viewport::ViewportWidget,
    pub(crate) show_graph: bool,
    pub(crate) learn: learn::LearnState,
    pub(crate) build: panels::BuildDialog,
    /// The right panel: its Node and Project tabs, and "More settings" per node type.
    pub(crate) inspector: crate::details::Details,
    pub(crate) gpu_name: String,
    /// Whether the cook's GPU device still works; `None` once its loss has been handled.
    pub(crate) gpu_health: Option<tir_hal::DeviceHealth>,
    pub(crate) preview_res: u32,
    /// A one-off bigger preview in progress or on show; see [`BigPreview`].
    pub(crate) big_preview: Option<BigPreview>,
    /// When the cook the status bar is waiting for was asked for.
    pub(crate) cook_started: Option<std::time::Instant>,
    /// The cook for this `cook_rev` was stopped from the status bar; none is asked for again
    /// until the project changes or "Cook again" is pressed.
    pub(crate) cook_cancelled: Option<u64>,
    /// The view currently shows the quick low-resolution pass; the full one is still cooking.
    pub(crate) cook_partial: bool,
    pub assistant: assistant::AssistantState,
    pub unreal: unreal::UnrealState,
    pub(crate) picker: picker::PickerState,
    /// Untitled copies ("Start from this") and Save as My Preset.
    pub(crate) presets: presets::PresetState,
    /// Recently opened or saved project folders, newest first.
    pub(crate) recent: Vec<PathBuf>,
    /// The project load (`Core::load_count`) the engine's holds belong to.
    pub(crate) held_load: u64,
    /// The frozen results the project of that load (`Core::load_count`) was opened with, taken
    /// from it when the engine first held them: a new engine (the graphics device lost) is
    /// given them again rather than cooking those nodes afresh.
    pub(crate) opened_frozen: (u64, tir_project::FrozenResults),
    /// Waiting on "unsaved changes?" before replacing the project or closing the window.
    pub(crate) confirm: Option<Pending>,
    /// The save or open in progress.
    pub(crate) io: Option<Io>,
    /// Unsaved work found for the project that just opened, offered until answered.
    pub(crate) recovery_offer: Option<recovery::Offer>,
    /// The copy picked in the offer (0: the newest).
    pub(crate) recovery_pick: usize,
    /// Discard was pressed in the offer: asking whether to delete the copies.
    pub(crate) confirm_discard: bool,
    /// This run of the app: the owner of the recovery copies it writes.
    pub(crate) session: Arc<recovery::Session>,
    /// The copy from elsewhere the open project was recovered from: it goes (with the older
    /// copies of its session) when the project is saved.
    pub(crate) recovered: Option<recovery::Copy>,
    /// File > Recover Unsaved Work looking for copies.
    pub(crate) recovery_scan: Option<crate::jobs::Job<Option<recovery::Offer>>>,
    /// The recovery copy's clock.
    pub(crate) autosave: recovery::Autosave,
    /// Workers tidying recovery copies, waited for before the app exits.
    pub(crate) cleanup: Vec<std::thread::JoinHandle<()>>,
    /// The window may close now (the unsaved changes were saved or discarded).
    pub(crate) close_ok: bool,
    /// Close the window on the next frame (after "Save" in the close question).
    pub(crate) close_now: bool,
    /// The app's time this frame, in seconds.
    pub(crate) now: f64,
    /// Clears the status line once it has said the same thing for a while.
    pub(crate) status_clock: StatusClock,
    /// The newest settings write failure already shown.
    pub(crate) settings_error_seen: u64,
    /// The Replay position the replayed graph was built for.
    pub(crate) replay_shown: Option<usize>,
    /// The Paint Mask brush.
    pub(crate) paint: paint_ui::PaintState,
    /// The Path editor.
    pub(crate) paths: path_ui::PathState,
    /// The Shapes editor.
    pub(crate) shapes: shapes_ui::ShapeState,
    /// The Sculpt editor.
    pub(crate) sculpt: crate::sculpt_ui::SculptState,
    /// The viewport's tool palette.
    pub(crate) palette: palette::PaletteState,
    /// Cook again at full size although nothing changed: a stroke's or a dragged point's quick
    /// low-resolution look is showing and the edit was cancelled.
    pub(crate) force_cook: bool,
    /// Play here: the walk in progress, and a walk asked for (started next frame).
    pub(crate) play: Option<crate::play::PlayState>,
    pub(crate) play_request: Option<crate::play::PlayRequest>,
    /// Foliage Scatter's plants for the viewport, scattered off the UI thread.
    pub(crate) foliage: crate::play::FoliageFeed,
    /// Bake to image in progress.
    pub(crate) bake: Option<crate::bake::BakeJob>,
}

/// What a run of the app offers at launch: the unsaved work from elsewhere of the project it
/// opens (in `dir`) and the untitled copies together, the newest first, whichever folder it
/// is in. Only here are untitled copies offered unasked; File > Recover Unsaved Work finds them
/// at any time.
pub(crate) fn launch_offer(dir: Option<&Path>, me: &recovery::Session) -> Option<recovery::Offer> {
    recovery::find(&[dir, None], me)
}

/// The project to open at start: the last one still on disk, else a Recipe (`TIR_RECIPE` or
/// Alpine Range); with what went wrong on the way, in words, and where a changed copy of the
/// Recipe was kept aside. `me` is the run starting.
fn startup_project(
    recent: &[PathBuf],
    me: &recovery::Session,
) -> (Option<Project>, Vec<String>, Option<PathBuf>) {
    let mut problems = vec![];
    let scripted = dev::overrides().recipe.clone();
    if scripted.is_none()
        && let Some(d) = recent::first_existing(recent)
    {
        match Project::load(d) {
            Ok(p) => return (Some(p), problems, None),
            Err(e) => problems.push(format!(
                "Your last project, {}, could not be opened ({e:#}). It is still in File \
                 \u{203a} Open Recent.",
                d.display()
            )),
        }
    }
    let slug = scripted.unwrap_or_else(|| "alpine-range".into());
    match crate::project_io::open_recipe_kept(&slug, Some(me)) {
        Ok(o) => {
            if o.elsewhere {
                problems.push(crate::project_io::open_elsewhere_notice("Recipe"));
            }
            (Some(o.project), problems, o.kept)
        }
        Err(e) => {
            problems.push(format!(
                "The Recipe {slug} could not be opened ({e:#}), so an empty project is open."
            ));
            (None, problems, None)
        }
    }
}

impl TirApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .ok_or(crate::platform::NO_GPU)?;
        Ok(Self::with_render_state(rs))
    }

    /// The app on `rs`'s device (eframe's, or a test's own).
    pub(crate) fn with_render_state(rs: &egui_wgpu::RenderState) -> Self {
        let registry = tir_nodes::shared_registry();
        let gpu = tir_hal::GpuBackend::from_device(
            rs.device.clone(),
            rs.queue.clone(),
            rs.adapter.get_info().name,
        );
        let gpu_name = gpu.adapter_name.clone();
        let gpu_health = Some(gpu.health().clone());
        let engine = Arc::new(Engine::new(registry.clone()).with_backend(Some(Arc::new(gpu))));
        let worker = CookWorker::spawn_for(
            engine.clone(),
            tir_viewport::ViewBudget::for_device(&rs.device),
        );
        let viewport = viewport::ViewportWidget::new(rs);
        let mut core = Core::new(Project::new("Untitled"), registry, Mode::Learning);
        core.set_mode(load_mode());
        // Reopen the last project that is still on disk. TIR_RECIPE=<slug> overrides (scripted
        // runs), and the Alpine Range Recipe is the fallback so the app never starts empty.
        let mut recent = recent::load_recent();
        recent.retain(|d| d.join("project.toml").is_file());
        let session = recovery::Session::start();
        let (project, problems, kept) = startup_project(&recent, &session);
        if let Some(p) = project {
            core.load_project(p);
        }
        if !problems.is_empty() {
            core.notices
                .set(OPEN_NOTICE, Level::Warning, problems.join(" "));
        }
        let show_graph = opens_on_graph(core.mode, &core.project);
        // Unsaved work left by a run that stopped before saving (or by another window since
        // closed), kept aside with a Recipe too.
        let offer = match &kept {
            Some(k) => recovery::find(&[Some(k), core.project.dir.as_deref(), None], &session),
            None => launch_offer(core.project.dir.as_deref(), &session),
        };
        let mut app = TirApp {
            core,
            engine,
            worker,
            snarl: Snarl::new(),
            canvas: groups_ui::CanvasView::default(),
            cooked_rev: 0,
            last_cook_ms: 0.0,
            last_nodes_cooked: 0,
            result: None,
            colour_result: None,
            water_result: None,
            material_look: None,
            mask_view: masks_ui::MaskView::default(),
            last_chosen_overlay: None,
            materials: materials_ui::MaterialsState::default(),
            show_outliner: false,
            show_keys: false,
            settings_on_nodes: load_settings_on_nodes(),
            viewport,
            show_graph,
            learn: learn::LearnState::default(),
            build: panels::BuildDialog::default(),
            inspector: crate::details::Details::load(),
            gpu_name,
            gpu_health,
            preview_res: load_preview_res(),
            big_preview: None,
            cook_started: None,
            cook_cancelled: None,
            cook_partial: false,
            assistant: assistant::AssistantState::new(),
            unreal: unreal::UnrealState::default(),
            picker: picker::PickerState::new(),
            presets: presets::PresetState::default(),
            recent,
            held_load: 0,
            opened_frozen: (u64::MAX, Default::default()),
            confirm: None,
            io: None,
            recovery_offer: None,
            recovery_pick: 0,
            confirm_discard: false,
            autosave: recovery::Autosave::new(session.clone()),
            session,
            recovered: None,
            recovery_scan: None,
            cleanup: vec![],
            close_ok: false,
            close_now: false,
            now: 0.0,
            status_clock: StatusClock::default(),
            settings_error_seen: 0,
            replay_shown: None,
            paint: paint_ui::PaintState::default(),
            paths: path_ui::PathState::default(),
            shapes: shapes_ui::ShapeState::default(),
            sculpt: crate::sculpt_ui::SculptState::default(),
            palette: palette::PaletteState::default(),
            force_cook: false,
            play: None,
            play_request: None,
            foliage: Default::default(),
            bake: None,
        };
        app.learn.reload(&app.core.project);
        app.note_open();
        // What ended sessions left behind, on a worker.
        let roots = [app.core.project.dir.clone(), None];
        let h = recovery::later(None, move || {
            let roots: Vec<Option<&Path>> = roots.iter().map(|d| d.as_deref()).collect();
            recovery::tidy_leftovers(&roots);
        });
        app.keep_cleanup(h);
        app.offer_recovery(offer);
        app.apply_project_view();
        // Unattended smoke tests: TIR_START=graph|replay|lessons opens that view at launch.
        match dev::overrides().start {
            Some(dev::Start::Graph) => app.show_graph = true,
            Some(dev::Start::Replay) => {
                app.show_graph = true;
                app.core.replay = Some(ReplayState {
                    pos: 4,
                    playing: false,
                    speed: 1.0,
                    last_tick: 0.0,
                    graph: Graph::new(),
                });
            }
            Some(dev::Start::Lessons) => {
                app.show_graph = true;
                app.learn.visible = true;
            }
            None => {}
        }
        app
    }

    pub(crate) fn sync_snarl(&mut self) {
        canvas::sync_snarl(self);
    }

    /// Min and max of the last cooked output, for the assistant's prompt.
    pub(crate) fn height_range(&self) -> Option<(f32, f32)> {
        self.result
            .as_ref()
            .and_then(|v| v.first())
            .and_then(|v| v.field())
            .map(|f| f.min_max())
    }

    /// Reset the camera for the project's extent, then apply its saved light and camera
    /// (`[view]` in project.toml) where given.
    pub(crate) fn apply_project_view(&mut self) {
        let meta = self.core.project.meta.clone();
        self.viewport.reset_camera(meta.extent.size_m[0]);
        let v = &meta.view;
        let s = &mut self.viewport.settings;
        if let Some(a) = v.sun_altitude {
            s.sun_altitude_deg = a;
        }
        if let Some(b) = v.sun_bearing {
            s.sun_bearing_deg = b;
        }
        tir_cli::snapshot::apply_air_and_water(v, s);
        let cam = &mut self.viewport.camera;
        if let Some(y) = v.yaw {
            cam.yaw = y.to_radians();
        }
        if let Some(p) = v.pitch {
            cam.pitch = p.to_radians();
        }
        if let Some(d) = v.distance {
            cam.distance = meta.extent.size_m[0] * d;
        }
        self.viewport.dirty = true;
    }

    /// Store the current light and camera in the project so it opens the same way next time.
    pub(crate) fn remember_view(&mut self) {
        let s = &self.viewport.settings;
        let cam = &self.viewport.camera;
        let size = self.core.project.meta.extent.size_m[0].max(1.0);
        self.core.project.meta.view = tir_project::ViewMeta {
            sun_altitude: Some(s.sun_altitude_deg),
            sun_bearing: Some(s.sun_bearing_deg),
            haze: Some(s.haze()),
            yaw: Some(cam.yaw.to_degrees()),
            pitch: Some(cam.pitch.to_degrees()),
            distance: Some(cam.distance / size),
            valley_fog: (s.valley_fog_m > 0.0).then_some(s.valley_fog_m),
            visibility: s.visibility_m,
            airless: s.airless.then_some(true),
            dry: s.dry.then_some(true),
            water_colour: Some(s.water.colour),
            water_clarity: Some(s.water.clarity_m),
            surf: Some(s.water.surf),
            sun_azimuth: None,
        };
        self.core.mark_changed();
        self.core.status = "Light and camera saved with the project (save to keep them)".into();
    }

    /// Move Replay on while it plays, and rebuild the replayed graph only when its position
    /// changed. Nothing is done (or copied) while Replay is off.
    fn step_replay(&mut self, ctx: &egui::Context) {
        let core = &mut self.core;
        let Some(r) = &mut core.replay else {
            self.replay_shown = None;
            return;
        };
        let now = ctx.input(|i| i.time);
        let log = &core.project.history.log;
        if r.playing && now - r.last_tick > 0.9 / r.speed as f64 {
            r.last_tick = now;
            if r.pos < log.len() {
                r.pos = replay_step(log, &core.project.graph, &core.registry, r.pos, true);
            } else {
                r.playing = false;
            }
        }
        if self.replay_shown != Some(r.pos) {
            self.replay_shown = Some(r.pos);
            let g = match tir_core::History::replay(log, Some(r.pos)) {
                Ok(g) => g,
                // The graph on show stays; an empty one would look like lost work.
                Err(e) => {
                    r.playing = false;
                    core.status = format!("Replay cannot show step {}: {e}", r.pos);
                    r.graph.clone()
                }
            };
            if g != r.graph {
                r.graph = g;
                core.structure_rev += 1;
                core.cook_rev += 1;
            }
        }
        if r.playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// Write the recovery copy now and then while there are unsaved changes (Replay included:
    /// it shows the history without touching the project). The seconds until the autosave
    /// needs a frame again (a copy due, a retry, a copy being written), if it does.
    pub(crate) fn tick_autosave(&mut self) -> Option<f64> {
        if self.io.is_some() {
            return None;
        }
        self.autosave.staging = self.presets.staging_dir(self.core.load_count);
        let core = &self.core;
        let unsaved = core.is_dirty();
        let said = self.autosave.tick(self.now, unsaved, core.revision, || {
            (core.project.clone(), core.project.dir.clone())
        });
        let due = self.autosave.due_in(self.now, unsaved, self.core.revision);
        match said {
            Some(recovery::Said::Failing { tries, error }) => self.core.notices.set(
                AUTOSAVE_NOTICE,
                Level::Warning,
                format!(
                    "The recovery copy of your unsaved changes could not be written ({tries} \
                     tries): {error}. Tír keeps trying; save your work to keep it safe."
                ),
            ),
            Some(recovery::Said::Working) => self.core.notices.clear(AUTOSAVE_NOTICE),
            None => {}
        }
        due
    }

    /// When the next frame must come, at the latest, for the background work that needs
    /// frames: the autosave ([`Self::tick_autosave`]'s answer) and the heartbeat.
    pub(crate) fn idle_wake(autosave_due: Option<f64>) -> f64 {
        autosave_due.map_or(recovery::BEAT_SECONDS as f64, |d| {
            d.min(recovery::BEAT_SECONDS as f64)
        })
    }

    /// Why the project's lessons could not be read (or that they now could).
    fn show_lesson_errors(&mut self) {
        match self.learn.load_news.take() {
            Some(Some(e)) => self.core.notices.set(
                LESSONS_NOTICE,
                Level::Warning,
                format!("This project's lessons could not be read: {e}"),
            ),
            Some(None) => self.core.notices.clear(LESSONS_NOTICE),
            None => {}
        }
    }

    /// A setting that could not be written, once.
    fn show_settings_errors(&mut self) {
        if let Some((n, e)) = settings::error_since(self.settings_error_seen) {
            self.settings_error_seen = n;
            self.core.notices.set(
                SETTINGS_NOTICE,
                Level::Warning,
                format!(
                    "A setting could not be saved ({e}). It lasts until Tír closes; check that \
                     the Tír folder can be written to."
                ),
            );
        }
    }

    /// Notice a lost GPU device (driver reset, card removed) once, and carry on without it.
    fn check_device(&mut self) {
        if let Some(h) = &self.gpu_health
            && h.is_lost()
        {
            let why = h.reason().unwrap_or_else(|| "no reason given".into());
            self.gpu_health = None;
            self.device_lost(&why);
        }
    }

    /// The graphics device is gone: cooking moves to a new engine on the processor (its nodes
    /// already fall back there), the viewport stops drawing with the dead device, and the
    /// notice says what to do. The window itself needs the device too, so the 3D view comes
    /// back only with a restart.
    pub(crate) fn device_lost(&mut self, why: &str) {
        let engine = Arc::new(Engine::new(self.core.registry.clone()));
        self.worker = CookWorker::spawn_for(engine.clone(), self.worker.budget());
        self.engine = engine;
        // The new engine holds nothing yet: frozen results are made again on it.
        self.held_load = u64::MAX;
        self.viewport.device_lost = true;
        self.gpu_name = format!("{} (stopped; cooking on the processor)", self.gpu_name);
        self.force_cook = true;
        self.core.notices.set(
            GPU_NOTICE,
            Level::Error,
            format!(
                "The graphics device stopped ({why}). Cooking carries on on the processor, more \
                 slowly. Save your work, then restart Tír to see the terrain again."
            ),
        );
    }

    fn notice_action(&mut self, a: notices::Action) {
        match a {
            notices::Action::RetryPush => unreal::retry(self),
        }
    }
}

/// How long the app waits at exit for recovery copies to be tidied.
pub(crate) const EXIT_CLEANUP: std::time::Duration = std::time::Duration::from_secs(2);

impl eframe::App for TirApp {
    fn on_exit(&mut self) {
        self.finish_cleanup(EXIT_CLEANUP);
        self.session.end();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.now = ctx.input(|i| i.time);
        self.check_device();
        self.session.beat();
        self.handle_close(&ctx);
        // Play first: while walking, every key is its own (no shortcuts, no typing).
        self.play_frame(&ctx);
        if !self.playing() {
            self.handle_shortcuts(&ctx);
        }
        palette::begin_frame(
            &ctx,
            &mut self.core,
            &mut self.paint,
            &mut self.sculpt,
            &mut self.palette,
        );
        self.step_replay(&ctx);
        self.poll_cook(&ctx);
        self.poll_io();
        self.poll_recovery_scan();
        // An idle window draws no frames: ask for one when the autosave or the heartbeat
        // is due, so the last edits are copied and the session stays seen as running.
        let due = self.tick_autosave();
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(Self::idle_wake(due)));
        unreal::tick(self, &ctx);
        crate::bake::tick(self, &ctx);
        assistant::poll(self, &ctx);
        self.show_settings_errors();
        self.show_lesson_errors();
        self.sync_snarl();

        panels::menu_bar(self, ui);
        panels::status_bar(self, ui);
        if let Some(a) = notices::strip(&mut self.core.notices, ui) {
            self.notice_action(a);
        }
        assistant::panel(self, ui);

        if self.core.mode != Mode::Learning {
            self.show_graph = true;
        }
        if self.show_graph {
            masks_ui::outliner(self, ui);
            panels::right_panel(self, ui);
            // At most this share of the window's height: the viewport above keeps the rest.
            let (min, max) = panels::limits(ui.ctx().content_rect().height(), 160.0, 0.5);
            egui::Panel::bottom("canvas")
                .resizable(true)
                .default_size(400.0)
                .min_size(min)
                .max_size(max)
                .show(ui, |ui| {
                    canvas::show(self, ui);
                });
        } else {
            panels::simple_panel(self, ui);
        }
        self.viewport_panel(ui);
        panels::build_window(self, &ctx);
        unreal::window(self, &ctx);
        materials_ui::window(self, &ctx);
        panels::keys_window(self, &ctx);
        picker::show(self, &ctx);
        presets::show(self, &ctx);
        self.confirm_modal(&ctx);
        self.recovery_modal(&ctx);
        self.io_note(&ctx);

        // Apply actions queued by the canvas viewer, then sync.
        let pending = std::mem::take(&mut self.core.pending);
        for a in pending {
            self.core.apply(a);
        }
        self.sync_snarl();
        self.follow_mask_overlay();
        self.foliage_frame(&ctx);
        self.keep_cook_current(&ctx);
        if let Some(left) = self.status_clock.tick(&mut self.core.status, self.now) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_lost_device_moves_cooking_to_the_processor_and_says_so() {
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the device loss test");
            return;
        };
        assert!(app.engine.backend.is_some());
        app.device_lost("the driver was reset");
        assert!(app.engine.backend.is_none(), "a new engine without the GPU");
        assert!(app.viewport.device_lost);
        let n = &app.core.notices.get(super::GPU_NOTICE).unwrap().text;
        assert!(
            n.contains("the driver was reset") && n.contains("restart"),
            "{n}"
        );
        // The new worker cooks.
        app.core.load_project(tir_project::Project::new("Untitled"));
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        app.request_cook();
        let t0 = std::time::Instant::now();
        let r = loop {
            if let Some(r) = app.worker.poll() {
                break r;
            }
            assert!(t0.elapsed().as_secs() < 120, "no answer from the CPU cook");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(r.result.is_ok(), "{:?}", r.result.err());
    }
}
