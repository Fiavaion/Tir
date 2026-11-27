//! The "Send to Unreal" window: pushes through the file bridge, optionally after every change,
//! and shows what the editor answered.
//!
//! A push runs as a [`Job`] that can be cancelled. A push that fails, or stops, says so on the
//! notice strip with "Try again", wherever the window is; with "Send after every change" on it
//! is tried again by itself after [`RETRY_SECONDS`]. Only a push that worked counts as sent.

use crate::TirApp;
use crate::jobs::{Job, Poll};
use crate::notices::{Action, Level};
use egui::Context;
use std::path::PathBuf;
use tir_project::Project;

/// The notice key for a push that failed.
pub(crate) const PUSH_NOTICE: &str = "unreal";

/// How long "Send after every change" waits before trying a failed push again.
pub(crate) const RETRY_SECONDS: f64 = 30.0;

type PushJob = Job<Result<tir_cli::PushReport, String>>;

pub struct UnrealState {
    pub open: bool,
    pub layer: String,
    pub res: u32,
    pub fit: bool,
    /// Send the paint layers (weightmaps) for the landscape material with the height.
    pub layers: bool,
    /// Push again after every change, once the preview cook has settled.
    pub auto: bool,
    /// The push being made, and the terrain revision it was made from.
    running: Option<(PushJob, u64)>,
    last: String,
    last_seq: Option<u64>,
    /// The terrain revision (`Core::terrain_rev`) the last push that worked was made from.
    pushed_rev: u64,
    /// When the current revision first became pushable (debounce).
    settled_at: Option<f64>,
    /// The last push failed: auto-push waits until this time before trying again.
    retry_at: Option<f64>,
    ack: Option<tir_ue::Ack>,
    ack_checked: f64,
    pull_seq: u64,
    pull_ack: Option<tir_ue::PullAck>,
    pull_seen: u64,
}

impl Default for UnrealState {
    fn default() -> Self {
        UnrealState {
            open: false,
            layer: "Tir".into(),
            res: 1009,
            fit: false,
            layers: true,
            auto: false,
            running: None,
            last: String::new(),
            last_seq: None,
            pushed_rev: 0,
            settled_at: None,
            retry_at: None,
            ack: None,
            ack_checked: 0.0,
            pull_seq: 0,
            pull_ack: None,
            pull_seen: 0,
        }
    }
}

impl UnrealState {
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// The last push failed and no push has worked since (for the toolbar's Unreal button).
    pub fn failed(&self) -> bool {
        self.retry_at.is_some()
    }
}

/// The open project as a worker builds or pushes it: an untitled copy reads its textures and
/// assets from its staging folder until it is saved.
pub(crate) fn build_copy(project: &Project, staging: Option<PathBuf>) -> Project {
    let mut p = project.clone();
    if p.dir.is_none() {
        p.dir = staging;
    }
    p
}

/// "Size in Unreal", the project's own setting (saved with it): real size, a preset width or a
/// free factor. The terrain shrinks evenly, heights included; texture tiling stays in real
/// metres. `salt` keeps the widgets apart when two windows show it.
pub(crate) fn size_control(ui: &mut egui::Ui, core: &mut crate::Core, salt: &str) {
    let width = core.project.meta.extent.size_m[0];
    if let Some(scale) = size_widget(ui, core.project.meta.ue.scale, width, salt) {
        core.project.meta.ue.scale = scale;
        core.mark_changed();
    }
}

/// The "Size in Unreal" widgets for `scale` on a terrain `width` metres wide; the new factor
/// when it was changed to a valid one. It changes nothing itself.
pub(crate) fn size_widget(ui: &mut egui::Ui, scale: f32, width: f32, salt: &str) -> Option<f32> {
    let mut new = scale;
    ui.horizontal(|ui| {
        ui.label("Size in Unreal").on_hover_text(
            "Shrink the landscape evenly, heights included, so it is quicker to walk round \
             while testing. Texture tiling stays in real metres. Saved with the project.",
        );
        egui::ComboBox::from_id_salt(("ue-size", salt))
            .selected_text(tir_cli::ue_scale::describe(new, width))
            .show_ui(ui, |ui| {
                for (label, f) in tir_cli::ue_scale::presets(width) {
                    ui.selectable_value(&mut new, f, label);
                }
            });
        ui.add(
            egui::DragValue::new(&mut new)
                .range(tir_project::MIN_UE_SCALE..=tir_project::MAX_UE_SCALE)
                .speed(0.005)
                .max_decimals(3)
                .prefix("× "),
        )
        .on_hover_text("A free factor: 0.5 is half size, 1 is real size");
    });
    (new != scale && tir_cli::ue_scale::valid(new)).then_some(new)
}

/// The window's first line: how Tír's metres map to Unreal's.
fn units_line(scale: f32) -> String {
    let base = "The terrain goes onto its own edit layer; your sculpting stays untouched.";
    if scale == 1.0 {
        format!("1 m in Tír = 1 m in Unreal. {base}")
    } else {
        format!("1 m in Tír = {scale:.3} m in Unreal (Size in Unreal below). {base}")
    }
}

/// What happens to the graph's drawn paths in Unreal: honest about what splines can do there.
fn splines_note(paths: usize) -> String {
    format!(
        "Your {paths} drawn path(s) go too, as Landscape Splines on the ground: guides for placing \
         meshes or for PCG. They do not shape or paint the ground in Unreal; its shape comes from Tír."
    )
}

/// "Road meshes", the project's own setting (saved with it, off by default).
pub(crate) fn road_mesh_control(ui: &mut egui::Ui, core: &mut crate::Core) {
    let mut on = core.project.meta.ue.road_meshes;
    ui.checkbox(&mut on, ROAD_MESHES)
        .on_hover_text(ROAD_MESHES_HELP);
    set_road_meshes(core, on);
}

const ROAD_MESHES: &str = "Road meshes along the drawn paths";
const ROAD_MESHES_HELP: &str = "Lays Unreal's basic flat mesh along each path's spline, as wide \
     as the path, so you can see it in the game. It does not change the ground. Saved with the project.";

fn set_road_meshes(core: &mut crate::Core, on: bool) {
    if on != core.project.meta.ue.road_meshes {
        core.project.meta.ue.road_meshes = on;
        core.mark_changed();
    }
}

/// "Push 3 (1009²) written in 2.1 s", then anything left out of it.
fn push_summary(rep: &tir_cli::PushReport) -> String {
    let mut s = format!(
        "Push {} ({}²) written in {:.1} s",
        rep.seq, rep.res, rep.seconds
    );
    if !rep.splines.is_empty() {
        s.push_str(&format!(
            "\n{} drawn path(s) sent as Landscape Splines",
            rep.splines.len()
        ));
    }
    if !rep.foliage_layers.is_empty() {
        s.push_str(&format!(
            "\n{} foliage instances in {} layer(s)",
            rep.foliage_instances,
            rep.foliage_layers.len()
        ));
    }
    for w in &rep.warnings {
        s.push_str("\n⚠ ");
        s.push_str(w);
    }
    s
}

/// The layer's bridge folder (`~/Documents/Tir/Bridge/<layer>`, or under `$TIR_BRIDGE_DIR`).
#[cfg(not(test))]
fn bridge_dir(layer: &str) -> PathBuf {
    tir_ue::bridge_dir(layer)
}

/// In tests, a bridge folder in this test run's own Tír folder, never the owner's.
#[cfg(test)]
fn bridge_dir(layer: &str) -> PathBuf {
    tir_ue::bridge_dir_in(&crate::tir_home().join("Bridge"), layer)
}

/// The status line for a pull that just arrived, with its warnings so they are seen outside the window too.
fn pulled_status(pa: &tir_ue::PullAck) -> String {
    let mut s = format!(
        "Unreal landscape pulled ({}²); Unreal Landscape In nodes updated",
        pa.res
    );
    for w in &pa.warnings {
        s.push_str(" ⚠ ");
        s.push_str(w);
    }
    s
}

/// The pull answer's lines for the window: the result, then each warning ("⚠ …").
fn pull_lines(pa: &tir_ue::PullAck) -> (String, Vec<String>) {
    let head = format!(
        "Unreal: pull {} {} — {}",
        pa.seq,
        if pa.ok { "done" } else { "FAILED" },
        pa.message
    );
    (head, pa.warnings.iter().map(|w| format!("⚠ {w}")).collect())
}

/// Start a push of the open project on a worker (nothing when one is running).
pub(crate) fn start_push(app: &mut TirApp) {
    if app.unreal.running.is_some() {
        return;
    }
    let project = build_copy(
        &app.core.project,
        app.presets.staging_dir(app.core.load_count),
    );
    let engine = app.engine.clone();
    let (res, layer, fit, layers) = (
        app.unreal.res,
        app.unreal.layer.clone(),
        app.unreal.fit,
        app.unreal.layers,
    );
    let job = Job::spawn("tir-unreal-push", move |token| {
        let foliage = tir_cli::send_foliage(&project);
        tir_cli::push(
            &project, &engine, res, &layer, fit, layers, None, foliage, token,
        )
        .map_err(|e| format!("{e:#}"))
    });
    app.unreal.running = Some((job, app.core.terrain_rev));
    app.unreal.settled_at = None;
}

/// "Try again" on the notice of a failed push: push now, without waiting for the retry time.
pub(crate) fn retry(app: &mut TirApp) {
    app.unreal.retry_at = None;
    start_push(app);
}

/// A push ended: what it says in the window, on the notice strip, and what counts as sent.
fn finish_push(app: &mut TirApp, r: Result<tir_cli::PushReport, String>, rev: u64, now: f64) {
    match r {
        Ok(rep) => {
            app.unreal.last = push_summary(&rep);
            app.unreal.last_seq = Some(rep.seq);
            app.unreal.pushed_rev = rev;
            app.unreal.retry_at = None;
            app.core.notices.clear(PUSH_NOTICE);
        }
        Err(e) => {
            app.unreal.last = format!("Push failed: {e}");
            app.unreal.retry_at = Some(now + RETRY_SECONDS);
            let again = if app.unreal.auto {
                format!(" Tír tries again in {RETRY_SECONDS:.0} s.")
            } else {
                String::new()
            };
            app.core.notices.set_with(
                PUSH_NOTICE,
                Level::Error,
                format!("Sending to Unreal failed: {e}.{again}"),
                "Try again",
                Action::RetryPush,
            );
        }
    }
}

/// Called every frame: finishes pushes, runs auto-push, polls the editor's answer.
pub fn tick(app: &mut TirApp, ctx: &Context) {
    let now = ctx.input(|i| i.time);
    if let Some((job, rev)) = &app.unreal.running {
        let rev = *rev;
        let ended = match job.poll() {
            Poll::Pending => None,
            Poll::Done(r) => Some(r),
            Poll::Stopped(e) => Some(Err(e)),
        };
        match ended {
            Some(r) => {
                app.unreal.running = None;
                finish_push(app, r, rev, now);
                ctx.request_repaint();
            }
            None => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
        }
    }
    if app.unreal.auto && app.unreal.running.is_none() {
        let settled = app.cooked_rev == app.core.cook_rev && !app.cook_partial;
        let waiting = app.unreal.retry_at.is_some_and(|t| now < t);
        if app.core.terrain_rev != app.unreal.pushed_rev && settled && !waiting {
            match app.unreal.settled_at {
                None => app.unreal.settled_at = Some(now),
                Some(t) if now - t > 1.0 => start_push(app),
                _ => {}
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
    }
    if (app.unreal.open || app.unreal.auto) && now - app.unreal.ack_checked > 1.0 {
        app.unreal.ack_checked = now;
        let dir = bridge_dir(&app.unreal.layer);
        app.unreal.ack = tir_ue::read_ack(&dir);
        app.unreal.pull_ack = tir_ue::read_pull_ack(&dir);
        // A new pull answer: the Unreal Landscape In node must read the new file.
        if let Some(pa) = &app.unreal.pull_ack
            && pa.ok
            && pa.seq > app.unreal.pull_seen
            && pa.seq == app.unreal.pull_seq
        {
            app.unreal.pull_seen = pa.seq;
            app.engine.clear_cache();
            // Shown again, but not a change made in Tír: auto-push never sends Unreal's own
            // landscape back to it (that could loop, or overwrite work done there).
            app.core.cook_rev += 1;
            app.core.status = pulled_status(pa);
        }
        if app.unreal.open {
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
        }
    }
}

pub fn window(app: &mut TirApp, ctx: &Context) {
    if !app.unreal.open {
        return;
    }
    // Take the node's settings the first time the window opens with a graph that has one.
    if let Some((layer, res)) = tir_cli::unreal_node_settings(&app.core.project)
        && app.unreal.last_seq.is_none()
        && app.unreal.running.is_none()
    {
        app.unreal.layer = layer;
        app.unreal.res = res;
    }
    let mut open = app.unreal.open;
    let dir = bridge_dir(&app.unreal.layer);
    egui::Window::new("Send to Unreal")
        .open(&mut open)
        .collapsible(false)
        .default_width(520.0)
        .show(ctx, |ui| {
            fields(app, ui);
            actions(app, ui);
            ui.separator();
            watcher(ui, &dir);
            ui.separator();
            pull_row(app, ui);
            ui.separator();
            answer(app, ui);
        });
    app.unreal.open = open;
}

/// What to send: layer, size, fit, material layers, paths.
fn fields(app: &mut TirApp, ui: &mut egui::Ui) {
    ui.label(units_line(app.core.project.meta.ue.scale));
    ui.horizontal(|ui| {
        ui.label("Edit layer");
        ui.text_edit_singleline(&mut app.unreal.layer);
        ui.label("Landscape size");
        egui::ComboBox::from_id_salt("ue-res")
            .selected_text(format!("{}²", app.unreal.res))
            .show_ui(ui, |ui| {
                for s in tir_ue::common_sizes() {
                    ui.selectable_value(&mut app.unreal.res, s, format!("{s}²"));
                }
            });
    });
    size_control(ui, &mut app.core, "send");
    crate::panels::memory_note(
        ui,
        &app.core.project.graph,
        &app.engine,
        app.unreal.res,
        app.unreal.layers,
    );
    ui.checkbox(
        &mut app.unreal.fit,
        "Fit the landscape to the terrain (moves and scales the Landscape actor)",
    );
    let layers_help = match &app.core.project.materials {
        Some(m) => format!(
            "The material's {} layers, their textures and the paint layers that place them",
            m.layers.len()
        ),
        None if app.core.project.materials_error.is_none() => {
            "Tír's default grass, rock and snow materials, their textures and the paint layers \
             that place them (choose your own in Unreal's Tír tab)"
                .into()
        }
        None => {
            "Grass, rock, snow, sand… as landscape paint layers, from this graph's surface colours \
             (the project's materials.toml could not be read)"
                .into()
        }
    };
    ui.horizontal(|ui| {
        ui.checkbox(&mut app.unreal.layers, "Send material layers")
            .on_hover_text(layers_help);
        if ui
            .button("Material…")
            .on_hover_text("Choose the landscape material's layers and textures")
            .clicked()
        {
            app.materials.open = true;
        }
    });
    let paths =
        tir_cli::ue_splines::wired_path_count(&app.core.project.graph, &app.engine.registry);
    if paths > 0 {
        ui.label(splines_note(paths));
        road_mesh_control(ui, &mut app.core);
    }
}

/// Send now / Cancel, after every change, and what the last push said.
fn actions(app: &mut TirApp, ui: &mut egui::Ui) {
    ui.checkbox(&mut app.unreal.auto, "Send after every change");
    ui.horizontal(|ui| {
        let busy = app.unreal.busy();
        if ui
            .add_enabled(!busy, egui::Button::new("Send now"))
            .clicked()
        {
            start_push(app);
        }
        if let Some((job, _)) = &app.unreal.running {
            ui.spinner();
            if job.cancelled() {
                ui.label("stopping…");
            } else {
                ui.label("building and writing…");
                if ui.button("Cancel").clicked() {
                    job.cancel();
                }
            }
        }
    });
    if !app.unreal.last.is_empty() {
        ui.label(&app.unreal.last);
    }
}

/// The one line to paste into Unreal's Python console.
fn watcher(ui: &mut egui::Ui, dir: &std::path::Path) {
    ui.label("In Unreal, once per session: open Window > Output Log, switch the box at the bottom from Cmd to Python, paste this line and press Enter:");
    let cmd = tir_ue::console_command(dir);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut cmd.clone())
                .desired_width(420.0)
                .interactive(false),
        );
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(cmd.clone());
        }
    });
    ui.small(format!("Bridge folder: {}", dir.display()));
}

/// Pull the landscape back from Unreal, and its answer.
fn pull_row(app: &mut TirApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        if ui
            .button("Pull landscape from Unreal")
            .on_hover_text(
                "Asks the editor for its current heights; an Unreal Landscape In node reads them",
            )
            .clicked()
        {
            let dir = bridge_dir(&app.unreal.layer);
            app.unreal.pull_seq = tir_ue::read_pull_request(&dir)
                .map(|r| r.seq + 1)
                .unwrap_or(1);
            match tir_ue::write_pull_request(&dir, app.unreal.pull_seq, app.unreal.res) {
                Ok(()) => app.unreal.last = format!("Pull {} requested", app.unreal.pull_seq),
                Err(e) => app.unreal.last = format!("Pull failed: {e}"),
            }
        }
        if let Some(pa) = &app.unreal.pull_ack {
            ui.label(pull_lines(pa).0);
        }
    });
    if let Some(pa) = &app.unreal.pull_ack {
        for w in pull_lines(pa).1 {
            ui.colored_label(egui::Color32::from_rgb(220, 160, 60), w);
        }
    }
}

/// What the editor said about the newest push.
fn answer(app: &mut TirApp, ui: &mut egui::Ui) {
    match &app.unreal.ack {
        Some(a) => {
            let fresh = app.unreal.last_seq.is_none_or(|s| a.seq >= s);
            ui.label(format!(
                "Unreal: push {} {} — {}",
                a.seq,
                if a.ok { "imported" } else { "FAILED" },
                a.message
            ));
            if !fresh {
                ui.small("(waiting for the editor to pick up the latest push)");
            }
            for w in &a.warnings {
                ui.colored_label(egui::Color32::from_rgb(220, 160, 60), format!("⚠ {w}"));
            }
            if !a.paint_layers.is_empty() {
                ui.label(format!("Material layers: {}", a.paint_layers.join(", ")));
            }
            if !a.layers.is_empty() {
                ui.small(format!("Edit layers in the level: {}", a.layers.join(", ")));
            }
        }
        None => {
            ui.small("No answer from Unreal yet. Start the watcher there, then send.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An untitled copy's own texture lives in its staging folder: the push must send it,
    /// not leave it out.
    #[test]
    fn an_untitled_copy_pushes_the_textures_in_its_staging_folder() {
        let staging = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(staging.path().join("materials")).unwrap();
        let mut b = std::io::Cursor::new(vec![]);
        image::RgbImage::from_pixel(4, 4, image::Rgb([10, 200, 30]))
            .write_to(&mut b, image::ImageFormat::Png)
            .unwrap();
        let bytes = b.into_inner();
        std::fs::write(staging.path().join("materials/moss.png"), &bytes).unwrap();
        let mut p = Project::new("Untitled");
        let mut m = tir_core::Materials::starter();
        m.layers[0].albedo = Some("materials/moss.png".into());
        p.materials = Some(m);
        let copy = build_copy(&p, Some(staging.path().to_path_buf()));
        let (spec, warnings) = tir_cli::materials::export(
            copy.materials.as_ref().unwrap(),
            copy.dir.as_deref(),
            out.path(),
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            spec.layers[0].albedo.as_deref(),
            Some(tir_cli::materials::texture_file_name(&bytes, "moss.png").as_str())
        );
        // A saved project keeps its own folder.
        let mut saved = p.clone();
        saved.dir = Some(out.path().to_path_buf());
        assert_eq!(
            build_copy(&saved, Some(staging.path().into())).dir,
            saved.dir
        );
    }

    #[test]
    fn the_units_line_follows_the_size_in_unreal() {
        assert!(units_line(1.0).starts_with("1 m in Tír = 1 m in Unreal."));
        assert!(units_line(0.25).starts_with("1 m in Tír = 0.250 m in Unreal"));
    }

    #[test]
    fn road_meshes_are_off_by_default_and_saved_with_the_project() {
        let reg = tir_nodes::shared_registry();
        let mut core = crate::Core::new(Project::new("Untitled"), reg, crate::Mode::Advanced);
        core.mark_saved();
        assert!(!core.project.meta.ue.road_meshes);
        // Drawing the control leaves it as it is.
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            road_mesh_control(ui, &mut core)
        });
        out.textures_delta.clear();
        assert!(!core.project.meta.ue.road_meshes && !core.is_dirty());
        set_road_meshes(&mut core, true);
        assert!(core.project.meta.ue.road_meshes && core.is_dirty());
        assert!(ROAD_MESHES_HELP.contains("does not change the ground"));
    }

    #[test]
    fn a_push_lists_what_it_left_out() {
        let rep = tir_cli::PushReport {
            seq: 3,
            bridge_dir: PathBuf::new(),
            height_path: PathBuf::new(),
            seconds: 1.0,
            res: 505,
            layers: vec![],
            splines: vec!["Ridge Road".into()],
            warnings: vec!["Layer Rock: the colour texture was left out.".into()],
            foliage_layers: vec![],
            foliage_instances: 0,
        };
        let s = push_summary(&rep);
        assert!(
            s.starts_with("Push 3 (505²)") && s.contains("Layer Rock"),
            "{s}"
        );
        assert!(
            s.contains("1 drawn path(s) sent as Landscape Splines"),
            "{s}"
        );
        assert!(splines_note(2).contains("do not shape or paint the ground"));
    }

    #[test]
    fn a_pull_shows_its_warnings() {
        let warning = "The landscape was rescaled in Unreal after sending, so Tír's height patch no longer \
                       lines up with it; send again from Tír to fix it.";
        let pa = tir_ue::PullAck {
            seq: 4,
            ok: true,
            message: "exported Landscape_0 at 505 x 505".into(),
            res: 505,
            time: 0,
            warnings: vec![warning.into()],
        };
        let (head, lines) = pull_lines(&pa);
        assert_eq!(
            head,
            "Unreal: pull 4 done — exported Landscape_0 at 505 x 505"
        );
        assert_eq!(lines, vec![format!("⚠ {warning}")]);
        let s = pulled_status(&pa);
        assert!(
            s.starts_with("Unreal landscape pulled (505²)") && s.contains(warning),
            "{s}"
        );
        // Without warnings: no warning lines, and the status is as before.
        let quiet = tir_ue::PullAck {
            warnings: vec![],
            ..pa
        };
        assert!(pull_lines(&quiet).1.is_empty());
        assert!(!pulled_status(&quiet).contains('⚠'));
    }

    /// The editor answers a pull with a warning: the app's own tick puts it on the status line,
    /// and the Send to Unreal window shows it as a line a screen reader reads.
    #[test]
    fn a_pull_answer_with_a_warning_reaches_the_status_line_and_the_window() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the pull wiring test");
            return;
        };
        let warning = "The landscape was rescaled in Unreal after sending; send again.";
        // A layer of this test's own, in this test run's bridge folder (never the owner's).
        app.unreal.layer = "PullWiring".into();
        let dir = bridge_dir(&app.unreal.layer);
        assert!(dir.starts_with(std::env::temp_dir()), "{}", dir.display());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("pull-ack.json"),
            serde_json::json!({"seq": 1, "ok": true, "message": "exported Landscape_0 at 505 x 505",
                "res": 505, "warnings": [warning]})
            .to_string(),
        )
        .unwrap();
        app.unreal.open = true;
        app.unreal.pull_seq = 1;
        app.unreal.ack_checked = -10.0;
        let terrain_rev = app.core.terrain_rev;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut labels = Vec::new();
        // The window sizes itself over its first frames; tick reads the answer on the first.
        for _ in 0..5 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let ctx = ui.ctx().clone();
                tick(&mut app, &ctx);
                window(&mut app, &ctx);
            });
            out.textures_delta.clear();
            labels = out
                .platform_output
                .accesskit_update
                .map(|u| {
                    u.nodes
                        .iter()
                        // Plain text lines carry their words as the node's value.
                        .filter_map(|(_, n)| Some(n.label().or(n.value())?.to_string()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
        }
        let _ = std::fs::remove_dir_all(&dir);
        // A pull is shown again but never counts as a change to push back to Unreal.
        assert_eq!(
            app.core.terrain_rev, terrain_rev,
            "a pull must not trigger auto-push"
        );
        assert!(
            app.core.status.contains(warning),
            "status: {}",
            app.core.status
        );
        let line = format!("⚠ {warning}");
        assert!(labels.contains(&line), "window: {labels:?}");
    }

    /// A failed push (with the window closed) is said on the notice strip with "Try again", is
    /// not counted as sent, and auto-push waits before trying again; a push that works clears it.
    #[test]
    fn a_failed_push_is_visible_and_tried_again() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the push failure test");
            return;
        };
        app.unreal.auto = true;
        app.unreal.pushed_rev = 3;
        finish_push(&mut app, Err("disk full".into()), 4, 10.0);
        let n = app.core.notices.get(PUSH_NOTICE).expect("a notice");
        assert!(
            n.text.contains("disk full") && n.text.contains("tries again"),
            "{}",
            n.text
        );
        assert_eq!(n.action, Some(("Try again", Action::RetryPush)));
        assert_eq!(app.unreal.pushed_rev, 3, "a failed push is not sent");
        assert!(app.unreal.failed());
        assert_eq!(app.unreal.retry_at, Some(10.0 + RETRY_SECONDS));
        let rep = tir_cli::PushReport {
            seq: 1,
            bridge_dir: PathBuf::new(),
            height_path: PathBuf::new(),
            seconds: 1.0,
            res: 505,
            layers: vec![],
            splines: vec![],
            warnings: vec![],
            foliage_layers: vec![],
            foliage_instances: 0,
        };
        finish_push(&mut app, Ok(rep), 4, 20.0);
        assert!(app.core.notices.get(PUSH_NOTICE).is_none());
        assert_eq!(app.unreal.pushed_rev, 4);
        assert!(!app.unreal.failed());
    }
}
