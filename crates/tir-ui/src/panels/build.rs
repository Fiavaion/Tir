//! Build / Export: the output node at full resolution, written with its sidecar, cheat-sheet and
//! Unreal script. The build and the folder chooser run on worker threads; the result, good or
//! bad, stays in the window until the next build.

use crate::TirApp;
use crate::file_pick::{self, Dialog, Job, Polled};
use egui::Ui;
use std::path::PathBuf;

/// How the last build ended.
#[derive(Clone, Debug, PartialEq)]
pub enum BuildResult {
    Built(String),
    Failed(String),
}

pub struct BuildDialog {
    pub open: bool,
    pub res: u32,
    pub format: String,
    /// The folder chosen; `None` builds into [`default_folder`].
    pub out: Option<PathBuf>,
    running: Option<(Job<Result<String, String>>, tir_core::CancelToken)>,
    choosing: Option<Job<Option<PathBuf>>>,
    pub last: Option<BuildResult>,
    /// Shows the folder chooser (the system's; tests give their own).
    pub dialog: Dialog,
}

impl Default for BuildDialog {
    fn default() -> Self {
        BuildDialog {
            open: false,
            res: 0,
            format: String::new(),
            out: None,
            running: None,
            choosing: None,
            last: None,
            dialog: file_pick::system_dialog(),
        }
    }
}

/// Where a build goes when no folder is chosen: the saved project's `Unreal` folder, else one
/// named after the project under the Tír folder's `Builds`.
pub(crate) fn default_folder(project: &tir_project::Project) -> PathBuf {
    match &project.dir {
        Some(d) => d.join("Unreal"),
        None => {
            let name: String = project
                .meta
                .name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || c == '-' || c == ' ' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let name = name.trim();
            crate::tir_home()
                .join("Builds")
                .join(if name.is_empty() { "Untitled" } else { name })
        }
    }
}

/// How much memory a build at `res`² needs, and a plain warning with a smaller size when this
/// computer does not have it (the build itself refuses with the same words).
pub fn memory_note(
    ui: &mut Ui,
    graph: &tir_core::Graph,
    engine: &tir_core::Engine,
    res: u32,
    layers: bool,
) {
    let Ok(need) = tir_cli::estimate_build_bytes(graph, engine, res, layers) else {
        return;
    };
    match tir_cli::check_build_memory(graph, engine, res, layers) {
        Ok(()) => {
            ui.label(format!(
                "Needs about {} GB of memory.",
                tir_cli::memory::gb(need)
            ));
        }
        Err(msg) => {
            ui.colored_label(crate::theme::ERROR, msg);
        }
    }
}

/// The build's report in words: where the height image went, how long it took, the notes and
/// any warnings.
fn report_text(rep: &tir_cli::BuildReport) -> String {
    let mut s = format!(
        "Built {} in {:.1} s on {}.\nNotes: {}",
        rep.height_path.display(),
        rep.seconds,
        rep.backend,
        rep.cheat_sheet_path.display()
    );
    for w in &rep.warnings {
        s.push_str("\n⚠ ");
        s.push_str(w);
    }
    s
}

pub fn build_window(app: &mut TirApp, ctx: &egui::Context) {
    if app.build.res == 0 {
        app.build.res = app.core.project.meta.build_res;
        app.build.format = "png16".into();
    }
    poll(app, ctx);
    let mut open = app.build.open;
    egui::Window::new("Build / Export")
        .open(&mut open)
        .collapsible(false)
        .show(ctx, |ui| build_panel(app, ui));
    app.build.open = open;
}

/// Finish a build or a folder choice that answered since the last frame.
fn poll(app: &mut TirApp, ctx: &egui::Context) {
    let b = &mut app.build;
    if let Some((job, _)) = &b.running {
        let done = match job.poll() {
            Polled::Waiting => None,
            Polled::Done(Ok(s)) => Some(BuildResult::Built(s)),
            Polled::Done(Err(e)) => Some(BuildResult::Failed(e)),
            Polled::Stopped => Some(BuildResult::Failed(
                "The build stopped unexpectedly. Try again, or a smaller size.".into(),
            )),
        };
        match done {
            Some(r) => {
                b.last = Some(r);
                b.running = None;
            }
            None => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
        }
    }
    if let Some(job) = &b.choosing {
        match job.poll() {
            Polled::Waiting => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
            Polled::Done(picked) => {
                if picked.is_some() {
                    b.out = picked;
                }
                b.choosing = None;
            }
            Polled::Stopped => b.choosing = None,
        }
    }
}

fn build_panel(app: &mut TirApp, ui: &mut Ui) {
    ui.label(
        "Builds the output node at full resolution and writes a height image, a JSON sidecar \
         with the Unreal scale, an import cheat-sheet and the zero-install Unreal Python script.",
    );
    size_row(app, ui);
    ui.horizontal(|ui| {
        ui.label("Format");
        for f in ["png16", "r16", "exr"] {
            ui.radio_value(&mut app.build.format, f.to_string(), f);
        }
    });
    let folder = app
        .build
        .out
        .clone()
        .unwrap_or_else(|| default_folder(&app.core.project));
    ui.horizontal(|ui| {
        ui.label("Folder");
        ui.label(folder.display().to_string())
            .on_hover_text("Where the build is written; Choose… picks another folder");
        let choosing = app.build.choosing.is_some();
        if ui
            .add_enabled(!choosing, egui::Button::new("Choose…"))
            .on_disabled_hover_text("The folder chooser is open")
            .clicked()
        {
            match file_pick::pick_folder(&app.build.dialog, "Build into this folder") {
                Ok(job) => app.build.choosing = Some(job),
                Err(e) => app.build.last = Some(BuildResult::Failed(e)),
            }
        }
    });
    crate::unreal::size_control(ui, &mut app.core, "build");
    memory_note(
        ui,
        &app.core.project.graph,
        &app.engine,
        app.build.res,
        true,
    );
    let busy = app.build.running.is_some();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!busy, egui::Button::new("Build"))
            .on_disabled_hover_text("A build is running")
            .clicked()
        {
            start(app, folder);
        }
        if let Some((_, cancel)) = &app.build.running {
            ui.spinner();
            ui.label("building…");
            if ui.button("Cancel").clicked() {
                cancel.cancel();
            }
        }
    });
    match &app.build.last {
        Some(BuildResult::Built(s)) => {
            ui.colored_label(crate::theme::SUCCESS, "✔ Built");
            ui.label(s);
        }
        Some(BuildResult::Failed(e)) => {
            ui.colored_label(crate::theme::ERROR, format!("Build failed: {e}"));
        }
        None => {}
    }
}

fn size_row(app: &mut TirApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label("Landscape size");
        egui::ComboBox::from_id_salt("build-res")
            .selected_text(format!("{}²", app.build.res))
            .show_ui(ui, |ui| {
                for s in tir_ue::common_sizes() {
                    ui.selectable_value(&mut app.build.res, s, format!("{s}² (Unreal-valid)"));
                }
                for s in [256u32, 512, 1024, 2048] {
                    ui.selectable_value(&mut app.build.res, s, format!("{s}²"));
                }
            });
        if tir_ue::is_valid_size(app.build.res) {
            ui.label("✔ Unreal-valid size");
        } else {
            ui.colored_label(
                crate::theme::WARNING,
                format!(
                    "Not an Unreal size; the sidecar suggests {}",
                    tir_ue::nearest_valid_size(app.build.res).vertices
                ),
            );
        }
    });
}

/// Start a build into `out` on a worker thread, clearing the last result.
fn start(app: &mut TirApp, out: PathBuf) {
    let project = crate::unreal::build_copy(
        &app.core.project,
        app.presets.staging_dir(app.core.load_count),
    );
    let engine = app.engine.clone();
    let opts = tir_cli::BuildOptions {
        res: app.build.res,
        out,
        format: app.build.format.clone(),
        overrides: vec![],
        cpu: false,
        name: None,
        layers: true,
        memory_check: true,
    };
    let cancel = tir_core::CancelToken::new();
    let token = cancel.clone();
    app.build.last = None;
    match Job::spawn(move || {
        tir_cli::build(&project, &engine, &opts, &token)
            .map(|rep| report_text(&rep))
            .map_err(|e| e.to_string())
    }) {
        Ok(job) => app.build.running = Some((job, cancel)),
        Err(e) => app.build.last = Some(BuildResult::Failed(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsaved_project_builds_under_the_tir_folder_and_a_saved_one_beside_itself() {
        let mut p = tir_project::Project::new("Alpine / Range");
        let d = default_folder(&p);
        assert!(d.starts_with(crate::tir_home().join("Builds")), "{d:?}");
        assert_eq!(d.file_name().unwrap(), "Alpine _ Range");
        p.dir = Some(PathBuf::from("x").join("Alpine.tir"));
        assert_eq!(
            default_folder(&p),
            PathBuf::from("x").join("Alpine.tir").join("Unreal")
        );
    }
}
