//! Presets as starting points: "Start from this" (a new untitled copy of a shipped Scene,
//! Recipe or My Preset that records where it came from) and File ▸ Save as My Preset, which
//! keeps a copy of the project in ~/Documents/Tir/Presets/<name>.tir with a rendered
//! `thumb.jpg`. The open project stays where it was (or untitled), so the student still saves
//! their own work with Save.
//!
//! The preset is written, its lessons and assets copied and its picture rendered on a worker
//! thread with its own engine, as the assistant's snapshots are, so the window never waits.
//! It is built in a hidden folder beside the others and renamed into place at the end, so a
//! failure never leaves half a preset in My Presets.

use crate::TirApp;
use crate::jobs::{Job, Poll};
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use tir_project::{BasedOn, Project};

/// Size of the picture saved with a preset (the same as the shipped thumbnails).
pub const THUMB_W: u32 = 480;
pub const THUMB_H: u32 = 300;
/// Cook resolution for the picture (as `scripts/scene-thumbs.sh`).
const THUMB_RES: u32 = 505;
pub const THUMB_FILE: &str = "thumb.jpg";
const MAX_NAME: usize = 60;

/// Why Save as My Preset is refused without a name.
pub const NAME_NEEDED: &str = "Type a name for the preset first.";

pub const START_HELP: &str =
    "Make a new copy to change and save under your own name. The original stays as it is.";

/// What a new project can start from.
#[derive(Clone, Debug)]
pub enum Source {
    Scene(String),
    Recipe(String),
    Preset(PathBuf),
}

/// ~/Documents/Tir/Presets.
pub fn presets_root() -> PathBuf {
    crate::settings_path()
        .parent()
        .map(|p| p.join("Presets"))
        .unwrap_or_else(|| std::env::temp_dir().join("Presets"))
}

/// A preset name made safe as a folder name: no path separators, no characters macOS or
/// Windows refuse, no Windows device name (`CON`, `nul`, `COM1`…), no leading dot, at most 60
/// characters. Empty names become "My preset".
pub fn sanitise_name(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let collapsed = mapped.split_whitespace().collect::<Vec<_>>().join(" ");
    // Device names first, then the cut, so the `_` never pushes a name past MAX_NAME. The cut
    // only shortens the end, so it cannot make a device name again.
    let safe = tir_core::folders::windows_safe_name(collapsed.trim_start_matches(['.', ' ']));
    let cut: String = safe.chars().take(MAX_NAME).collect();
    let trimmed = cut.trim_end_matches(['.', ' ']).to_string();
    if trimmed.is_empty() {
        "My preset".into()
    } else {
        trimmed
    }
}

/// `<root>/<name>.tir`, or `<name> 2.tir`, `<name> 3.tir`… when that is taken.
pub fn free_preset_dir(root: &Path, name: &str) -> PathBuf {
    let first = root.join(format!("{name}.tir"));
    if !first.exists() {
        return first;
    }
    let mut n = 2;
    loop {
        let p = root.join(format!("{name} {n}.tir"));
        if !p.exists() {
            return p;
        }
        n += 1;
    }
}

/// Every `*.tir` folder in `root` that holds a project.toml, sorted by name. Loose files,
/// hidden folders and folders without a project are skipped.
pub fn scan_presets(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return vec![];
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "tir")
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
                && p.join("project.toml").is_file()
        })
        .collect();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    v
}

/// True when `dir` is a preset folder directly inside `root` (the only thing Delete removes):
/// a real folder, not a link to one elsewhere.
pub fn is_preset_dir(root: &Path, dir: &Path) -> bool {
    dir.parent() == Some(root)
        && dir.extension().is_some_and(|e| e == "tir")
        && std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
        && dir.join("project.toml").is_file()
}

/// Move the preset folder `dir` to the Trash (Recycle Bin on Windows), refusing anything that is not a preset directly
/// inside `root`. A failed move leaves the folder where it is; it is never deleted outright.
pub fn delete_preset(root: &Path, dir: &Path) -> Result<()> {
    if !is_preset_dir(root, dir) {
        anyhow::bail!("{} is not a preset in {}", dir.display(), root.display());
    }
    // Under the film hook a take never reaches the real Recycle Bin: the folder (inside the
    // take's own Tír folder, as `is_preset_dir` has checked) is removed outright.
    #[cfg(feature = "film")]
    if crate::film::running() {
        std::fs::remove_dir_all(dir)?;
        return Ok(());
    }
    trash::delete(dir).map_err(|e| {
        anyhow::anyhow!(
            "Could not move the preset to the {}: {e}",
            crate::platform::BIN_NAME
        )
    })?;
    Ok(())
}

/// Content hash of a project folder's graph and sliders (hex FNV-64).
pub fn content_hash(dir: &Path) -> String {
    let mut bytes = std::fs::read(dir.join("graph.toml")).unwrap_or_default();
    bytes.extend(std::fs::read(dir.join("promoted.toml")).unwrap_or_default());
    format!("{:016x}", tir_core::hash::fnv64(&bytes))
}

/// Write `source` into `staging` (replacing whatever is there) and load it as a new untitled
/// project: same graph, sliders, history and settings, `dir` unset so the first Save asks
/// where to put it, and `based_on` recording the source. Lessons and assets stay in `staging`
/// until that first save copies them. The caller gives a fresh folder, so a failure leaves the
/// open copy's staging folder alone.
pub fn start_from(source: &Source, staging: &Path) -> Result<Project> {
    if staging.exists() {
        std::fs::remove_dir_all(staging)?;
    }
    let (kind, slug) = match source {
        Source::Scene(slug) => {
            tir_learn::build_scene(slug, staging)?;
            ("scene", slug.clone())
        }
        Source::Recipe(slug) => {
            tir_learn::build_recipe(slug, staging)?;
            ("recipe", slug.clone())
        }
        Source::Preset(dir) => {
            let skip = [
                "cache",
                THUMB_FILE,
                crate::recovery::COPIES_DIR,
                crate::recovery::OLD_DIRS[0],
                crate::recovery::OLD_DIRS[1],
            ];
            copy_dir(dir, staging, &skip, true)?;
            ("preset", crate::recent::display_name(dir))
        }
    };
    let mut p = Project::load(staging)?;
    p.meta.based_on = Some(BasedOn {
        kind: kind.into(),
        slug,
        version: env!("CARGO_PKG_VERSION").into(),
        hash: content_hash(staging),
    });
    p.meta.name = "Untitled".into();
    p.dir = None;
    Ok(p)
}

/// Copy a folder tree, leaving out top-level entries named in `skip`. Links are not followed.
/// With `overwrite` false, files already at the destination are kept.
fn copy_dir(from: &Path, to: &Path, skip: &[&str], overwrite: bool) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from).with_context(|| from.display().to_string())? {
        let e = e?;
        let name = e.file_name();
        if skip.iter().any(|s| name == *s) {
            continue;
        }
        let ty = e.file_type()?;
        let dest = to.join(&name);
        if ty.is_dir() {
            copy_dir(&e.path(), &dest, &[], overwrite)?;
        } else if ty.is_file() && (overwrite || !dest.exists()) {
            std::fs::copy(e.path(), dest)?;
        }
    }
    Ok(())
}

/// Copy `lessons/`, `assets/` and `materials/` (with any folders inside them) from `from` into
/// the project folder `dir`, without overwriting anything already there.
pub(crate) fn copy_staged(from: &Path, dir: &Path) -> Result<()> {
    for sub in ["lessons", "assets", "materials"] {
        if from.join(sub).is_dir() {
            copy_dir(&from.join(sub), &dir.join(sub), &[], false)?;
        }
    }
    Ok(())
}

/// Save As into another folder: bring along the files the project reads from its old one
/// (lessons, assets and the material's textures).
pub(crate) fn carry_files(old: Option<&Path>, new: &Path) -> Result<()> {
    match old {
        Some(o) if o != new && o.is_dir() => copy_staged(o, new),
        _ => Ok(()),
    }
}

/// Write a copy of `project` called `name` into My Presets (`root`), with the lessons and
/// assets from `from` (the open project's folder, or an untitled copy's staging folder) and the
/// picture `thumb` renders. It is built in a hidden folder in `root` and renamed into place
/// last, so a failure leaves nothing behind. A picture that cannot be made does not stop the
/// save; its error comes back with the preset's folder.
pub fn write_preset(
    project: &Project,
    from: Option<&Path>,
    root: &Path,
    name: &str,
    thumb: impl FnOnce(&Project) -> Result<Vec<u8>>,
) -> Result<(PathBuf, Option<String>)> {
    let shown = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let folder = sanitise_name(&shown);
    std::fs::create_dir_all(root)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    // Under the film hook the staging name comes from the film clock, the same each take.
    #[cfg(feature = "film")]
    let (pid, nanos) = crate::film::stamp().map_or((pid, nanos), |t| (0, u128::from(t)));
    let tmp = root.join(format!(".{folder}.partial-{pid}-{nanos}"));
    let built = (|| -> Result<(PathBuf, Option<String>)> {
        let mut copy = project.clone();
        if !shown.is_empty() {
            copy.meta.name = shown.clone();
        }
        copy.save(&tmp)?;
        if let Some(from) = from {
            copy_staged(from, &tmp)?;
        }
        let warning = match thumb(&copy).and_then(|jpg| {
            std::fs::write(tmp.join(THUMB_FILE), jpg)?;
            Ok(())
        }) {
            Ok(()) => None,
            Err(e) => Some(e.to_string()),
        };
        let dest = free_preset_dir(root, &folder);
        std::fs::rename(&tmp, &dest)?;
        Ok((dest, warning))
    })();
    if built.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    built
}

/// Encode RGBA8 pixels as a JPEG (alpha dropped).
pub fn encode_jpeg(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[r, g, b, _]| [*r, *g, *b])
        .collect();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80).encode(
        &rgb,
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(out)
}

/// Render the preset picture for `project` (using `opts` for light and camera) as JPEG bytes.
pub fn render_thumb(
    engine: &tir_core::Engine,
    project: &Project,
    opts: &tir_cli::snapshot::SnapshotOptions,
) -> Result<Vec<u8>> {
    let rgba = tir_cli::snapshot::render_rgba(
        engine,
        &project.graph,
        &project.meta,
        project.dir.as_deref(),
        opts,
    )?;
    encode_jpeg(&rgba, opts.width, opts.height)
}

/// What the Save as My Preset worker sends back: the preset's folder and, when its picture
/// could not be made, why.
type PresetJob = Job<Result<(PathBuf, Option<String>)>>;

/// App-side state: the staging folder of an untitled copy, the name dialog, the preset job
/// and the toast.
#[derive(Default)]
pub struct PresetState {
    /// Staging folder of the open untitled copy, and the `Core::load_count` it belongs to.
    staging: Option<(PathBuf, u64)>,
    /// Name typed in the Save as My Preset dialog while it is open.
    name_dialog: Option<String>,
    /// The name field takes the keyboard on the dialog's first frame only.
    focus_name: bool,
    job: Option<(String, PresetJob)>,
    toast: Option<(String, f64)>,
}

impl PresetState {
    /// The staging folder, while the copy made from it is still the open project.
    pub fn staging_dir(&self, load_count: u64) -> Option<PathBuf> {
        self.staging
            .as_ref()
            .filter(|(_, n)| *n == load_count)
            .map(|(d, _)| d.clone())
    }

    /// Ask for a preset name (File ▸ Save as My Preset…).
    pub fn ask_name(&mut self, current: &str) {
        let name = if current == "Untitled" { "" } else { current };
        self.name_dialog = Some(name.to_string());
        self.focus_name = true;
    }

    /// The open untitled copy's staging folder is `dir` (for project load `load_count`).
    pub(crate) fn set_staging(&mut self, dir: PathBuf, load_count: u64) {
        self.staging = Some((dir, load_count));
    }

    /// Forget the staging folder, whichever copy it was for, and say where it is.
    pub(crate) fn take_staging(&mut self) -> Option<PathBuf> {
        self.staging.take().map(|(d, _)| d)
    }

    /// Remove a staging folder that is no longer the open copy's, on a worker, unless a
    /// preset is still being copied from it (it is in the temporary folder, so it is cleared
    /// later anyway).
    pub(crate) fn discard_staging(&self, dir: &Path) {
        if self.job.is_none() {
            let dir = dir.to_path_buf();
            let _ = std::thread::Builder::new()
                .name("tir-staging".into())
                .spawn(move || std::fs::remove_dir_all(dir));
        }
    }
}

/// Where "Start from this" copies are built until their first save: one folder for every Tír
/// running (in tests, one per test app, inside its own Tír folder).
pub(crate) fn staging_root() -> PathBuf {
    #[cfg(test)]
    return crate::tir_home().join(".staging");
    #[cfg(not(test))]
    std::env::temp_dir().join("tir-start")
}

/// A new, empty staging folder of session `me`: `copy-<session>-<n>.tir` under
/// [`staging_root`], the first `n` no folder has. Made with one atomic `create_dir`, so two
/// windows (or two starts) never get the same one even at the same moment.
pub(crate) fn new_staging(me: &crate::recovery::Session) -> std::io::Result<PathBuf> {
    let root = staging_root();
    std::fs::create_dir_all(&root)?;
    for n in 1u64.. {
        let p = root.join(format!("copy-{}-{n}.tir", me.id()));
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("a staging folder name is always found")
}

impl TirApp {
    /// Save a copy of the open project as a My Preset called `name`, on a worker thread. The
    /// open project keeps its folder (an untitled copy stays untitled): nothing about it is
    /// saved by this, so its unsaved changes still count as unsaved.
    fn save_preset(&mut self, name: &str) {
        // Every way here passes through the name dialog, which only offers Save once a name
        // is typed; a blank name is refused here as well, never saved as "My preset".
        if name.trim().is_empty() {
            self.core.status = NAME_NEEDED.into();
            return;
        }
        // The folder name write_preset gives it (before any " 2" for a clash).
        let label = sanitise_name(&name.split_whitespace().collect::<Vec<_>>().join(" "));
        let from = self
            .core
            .project
            .dir
            .clone()
            .or_else(|| self.presets.staging_dir(self.core.load_count));
        let size = self.core.project.meta.extent.size_m[0].max(1.0);
        let s = &self.viewport.settings;
        let cam = &self.viewport.camera;
        let opts = tir_cli::snapshot::SnapshotOptions {
            res: THUMB_RES,
            width: THUMB_W,
            height: THUMB_H,
            biome: Some(s.biome.label().to_string()),
            yaw: Some(cam.yaw.to_degrees()),
            pitch: Some(cam.pitch.to_degrees()),
            distance: Some(cam.distance / size),
            sun_alt: Some(s.sun_altitude_deg),
            sun_bearing: Some(s.sun_bearing_deg),
            haze: Some(s.haze()),
            water: Some(s.water_level_m),
            no_colour: false,
            ..Default::default()
        };
        let project = self.core.project.clone();
        let root = presets_root();
        let name = name.to_string();
        let engine = crate::picture_engine(self);
        let job = Job::spawn("tir-preset", move |_| {
            write_preset(&project, from.as_deref(), &root, &name, |p| match &engine {
                Some(engine) => render_thumb(engine, p, &opts),
                None => Err(anyhow::anyhow!(crate::NO_PICTURE_WITHOUT_GPU)),
            })
        });
        self.presets.job = Some((label, job));
    }
}

/// The Save as My Preset name dialog and the progress toast.
pub fn show(app: &mut TirApp, ctx: &egui::Context) {
    name_dialog(app, ctx);
    toast(app, ctx);
}

fn name_dialog(app: &mut TirApp, ctx: &egui::Context) {
    let Some(mut name) = app.presets.name_dialog.take() else {
        return;
    };
    let mut save = false;
    let mut cancel = false;
    let modal = egui::Modal::new(egui::Id::new("save-preset")).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.heading("Save as My Preset");
        ui.label("Give it a name. It will appear under My Presets when Tír starts.");
        ui.add_space(4.0);
        let edit = ui.add(
            egui::TextEdit::singleline(&mut name)
                .hint_text("My river gorge")
                .desired_width(f32::INFINITY),
        );
        edit.widget_info(|| {
            egui::WidgetInfo::text_edit(true, String::new(), name.clone(), "Preset name")
        });
        if std::mem::take(&mut app.presets.focus_name) {
            edit.request_focus();
        }
        // A preset needs a name of its own: an empty one would silently become "My preset".
        let named = !name.trim().is_empty();
        if named && edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            save = true;
        }
        ui.label(
            egui::RichText::new("Kept in Documents/Tir/Presets")
                .small()
                .weak(),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(named, egui::Button::new("Save"))
                .on_disabled_hover_text(NAME_NEEDED)
                .clicked()
            {
                save = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
    });
    if modal.should_close() {
        cancel = true;
    }
    if save {
        app.save_preset(&name);
    } else if !cancel {
        app.presets.name_dialog = Some(name);
    }
}

/// What a finished Save as My Preset job says, and the preset's folder when it was saved, to
/// put in File ▸ Open Recent as an opened project is.
fn job_outcome(label: &str, r: Result<(PathBuf, Option<String>)>) -> (String, Option<PathBuf>) {
    match r {
        Ok((dir, None)) => (format!("Saved a copy as {label} in My Presets"), Some(dir)),
        Ok((dir, Some(e))) => (
            format!("Saved a copy as {label}; its picture could not be made ({e})"),
            Some(dir),
        ),
        Err(e) => (format!("Could not save the preset {label}: {e}"), None),
    }
}

fn toast(app: &mut TirApp, ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    if let Some((label, job)) = &app.presets.job {
        let r = match job.poll() {
            Poll::Pending => None,
            Poll::Done(r) => Some(r),
            Poll::Stopped(e) => Some(Err(anyhow::anyhow!(e))),
        };
        if let Some(r) = r {
            let (msg, saved) = job_outcome(label, r);
            if let Some(dir) = saved {
                app.recent = crate::recent::remember(&dir);
            }
            app.core.status = msg.clone();
            app.presets.toast = Some((msg, now + 4.0));
            app.presets.job = None;
        }
    }
    let text = match (&app.presets.job, &app.presets.toast) {
        (Some((label, _)), _) => Some((format!("Saving a copy as {label}…"), true)),
        (None, Some((msg, until))) if now < *until => Some((msg.clone(), false)),
        _ => None,
    };
    let Some((text, busy)) = text else {
        app.presets.toast = None;
        return;
    };
    egui::Area::new(egui::Id::new("preset-toast"))
        .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -40.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if busy {
                        ui.spinner();
                    }
                    ui.label(text);
                });
            });
        });
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two windows (sessions) starting copies at the same moment, several at once each, never
    /// get the same staging folder: each is new, empty and named for its session.
    #[test]
    fn two_sessions_staging_at_once_never_collide() {
        use crate::recovery::Session;
        let sessions = [Session::start(), Session::start()];
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let me = sessions[i % 2].clone();
                let barrier = barrier.clone();
                let enter = crate::settings::same_home(|| ());
                std::thread::spawn(move || {
                    enter();
                    barrier.wait();
                    (0..10)
                        .map(|_| (me.id().to_string(), new_staging(&me).unwrap()))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let all: Vec<(String, PathBuf)> = threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect();
        let unique: std::collections::HashSet<&PathBuf> = all.iter().map(|(_, p)| p).collect();
        assert_eq!(unique.len(), all.len(), "no two starts share a folder");
        for (id, p) in &all {
            assert!(
                p.is_dir() && std::fs::read_dir(p).unwrap().next().is_none(),
                "{p:?}"
            );
            let name = p.file_name().unwrap().to_string_lossy();
            assert!(name.contains(id.as_str()), "named for its session: {name}");
            let _ = std::fs::remove_dir(p);
        }
    }
    #[test]
    fn names_are_made_safe() {
        assert_eq!(sanitise_name("River Gorge"), "River Gorge");
        assert_eq!(
            sanitise_name("  a/b\\c:d*e?f\"g<h>i|j  "),
            "a-b-c-d-e-f-g-h-i-j"
        );
        assert_eq!(sanitise_name("../../etc"), "-..-etc");
        assert_eq!(sanitise_name(".hidden"), "hidden");
        assert_eq!(sanitise_name("tab\there\nnew   line"), "tab here new line");
        assert_eq!(sanitise_name(""), "My preset");
        assert_eq!(sanitise_name(" ... "), "My preset");
        assert_eq!(sanitise_name("Fjörd 🗻"), "Fjörd 🗻");
        // Windows device names, so a preset made here opens there.
        assert_eq!(sanitise_name("con"), "con_");
        assert_eq!(sanitise_name("NUL.old "), "NUL_.old");
        assert_eq!(sanitise_name("Com1"), "Com1_");
        assert_eq!(sanitise_name("Console"), "Console");
        // The `_` never pushes a long name past the limit.
        let long_device = format!("CON.{}", "x".repeat(80));
        let s = sanitise_name(&long_device);
        assert!(s.starts_with("CON_.x"), "{s}");
        assert_eq!(s.chars().count(), MAX_NAME);
        let s = sanitise_name(&format!("{}. .x", "y".repeat(MAX_NAME - 1)));
        assert_eq!(s, "y".repeat(MAX_NAME - 1), "no trailing dot after the cut");
        let long = "x".repeat(200);
        assert_eq!(sanitise_name(&long).chars().count(), MAX_NAME);
        for n in ["a/b", "..", "x:y", ".", "/"] {
            let s = sanitise_name(n);
            assert!(!s.contains('/') && !s.starts_with('.'), "{n} -> {s}");
        }
    }

    #[test]
    fn name_clashes_get_a_number() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        assert_eq!(free_preset_dir(r, "Gorge"), r.join("Gorge.tir"));
        std::fs::create_dir(r.join("Gorge.tir")).unwrap();
        assert_eq!(free_preset_dir(r, "Gorge"), r.join("Gorge 2.tir"));
        std::fs::create_dir(r.join("Gorge 2.tir")).unwrap();
        assert_eq!(free_preset_dir(r, "Gorge"), r.join("Gorge 3.tir"));
    }

    #[test]
    fn scan_finds_presets_and_skips_junk() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        for name in ["b-hills.tir", "A gorge.tir", ".hidden.tir"] {
            Project::new(name).save(&r.join(name)).unwrap();
        }
        std::fs::create_dir(r.join("empty.tir")).unwrap();
        std::fs::create_dir(r.join("notes")).unwrap();
        std::fs::write(r.join("notes").join("project.toml"), "").unwrap();
        std::fs::write(r.join("loose.tir"), "not a folder").unwrap();
        std::fs::write(r.join(".DS_Store"), "").unwrap();
        assert_eq!(
            scan_presets(r),
            vec![r.join("A gorge.tir"), r.join("b-hills.tir")]
        );
        assert!(scan_presets(&r.join("missing")).is_empty());
        assert!(is_preset_dir(r, &r.join("b-hills.tir")));
        assert!(!is_preset_dir(r, &r.join("empty.tir")));
        assert!(!is_preset_dir(r, r));
    }

    #[test]
    fn new_from_scene_copies_graph_sliders_and_lessons_and_records_the_source() {
        let reg = tir_nodes::shared_registry();
        let tmp = tempfile::tempdir().unwrap();
        let shipped = tir_learn::build_scene("river-gorge", &tmp.path().join("ship.tir")).unwrap();
        let staging = tmp.path().join("staging.tir");
        let p = start_from(&Source::Scene("river-gorge".into()), &staging).unwrap();
        assert_eq!(p.graph, shipped.graph);
        assert_eq!(p.promoted, shipped.promoted);
        assert_eq!(p.dir, None, "untitled: the first save asks where");
        let b = p.meta.based_on.clone().expect("based_on");
        assert_eq!((b.kind.as_str(), b.slug.as_str()), ("scene", "river-gorge"));
        assert_eq!(b.hash, content_hash(&tmp.path().join("ship.tir")));
        assert_eq!(b.hash.len(), 16);
        // Saving brings the lesson along and keeps the record.
        let mut p = p;
        let out = tmp.path().join("mine.tir");
        p.save(&out).unwrap();
        copy_staged(&staging, &out).unwrap();
        let q = Project::load(&out).unwrap();
        assert_eq!(q.meta.based_on, Some(b));
        assert_eq!(q.lesson_files().len(), 1);
        assert_eq!(
            tir_learn::normalised_graph(&q.graph, &reg),
            tir_learn::normalised_graph(&shipped.graph, &reg)
        );
    }

    #[test]
    fn new_from_recipe_and_preset_record_their_kind() {
        let tmp = tempfile::tempdir().unwrap();
        let p = start_from(
            &Source::Recipe("rolling-hills".into()),
            &tmp.path().join("s1"),
        )
        .unwrap();
        assert_eq!(p.meta.based_on.as_ref().unwrap().kind, "recipe");
        assert!(!p.history.log.is_empty(), "Replay still works on the copy");
        let preset = tmp.path().join("My hills.tir");
        let mut saved = p.clone();
        saved.save(&preset).unwrap();
        std::fs::write(preset.join(THUMB_FILE), b"jpeg").unwrap();
        let staging = tmp.path().join("s2");
        let q = start_from(&Source::Preset(preset.clone()), &staging).unwrap();
        let b = q.meta.based_on.unwrap();
        assert_eq!((b.kind.as_str(), b.slug.as_str()), ("preset", "My hills"));
        assert_eq!(q.graph, saved.graph);
        assert!(!staging.join(THUMB_FILE).exists(), "picture not copied");
    }

    #[test]
    fn shipped_project_toml_is_unchanged_by_the_based_on_field() {
        for s in tir_learn::all_scenes() {
            let meta: tir_project::ProjectMeta = toml::from_str(s.project_toml).unwrap();
            assert_eq!(meta.based_on, None, "{}", s.slug);
            let text = toml::to_string_pretty(&meta).unwrap();
            assert!(!text.contains("based_on"), "{}", s.slug);
            // The shipped files are formatted by mkscene.py, so the first save re-formats them
            // (as it always has); from then on load and save leave the bytes alone.
            let tmp = tempfile::tempdir().unwrap();
            let mut p = tir_learn::build_scene(s.slug, tmp.path()).unwrap();
            p.save(tmp.path()).unwrap();
            let once = std::fs::read(tmp.path().join("project.toml")).unwrap();
            let mut q = Project::load(tmp.path()).unwrap();
            q.save(tmp.path()).unwrap();
            let twice = std::fs::read(tmp.path().join("project.toml")).unwrap();
            assert_eq!(once, twice, "{}", s.slug);
        }
        // Recipes are written by Project::save, so a load and save is byte-identical.
        for r in tir_learn::all_recipes() {
            let tmp = tempfile::tempdir().unwrap();
            tir_learn::build_recipe(r.slug, tmp.path()).unwrap();
            let built = std::fs::read(tmp.path().join("project.toml")).unwrap();
            let mut q = Project::load(tmp.path()).unwrap();
            assert_eq!(q.meta.based_on, None, "{}", r.slug);
            q.save(tmp.path()).unwrap();
            let again = std::fs::read(tmp.path().join("project.toml")).unwrap();
            assert_eq!(built, again, "{}", r.slug);
        }
    }

    #[test]
    fn a_saved_preset_goes_into_open_recent() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Presets");
        let project = Project::new("Hills");
        let saved = write_preset(&project, None, &root, "My hills", fake_thumb);
        let (msg, dir) = job_outcome("My hills", saved);
        let dir = dir.expect("remembered");
        assert_eq!(msg, "Saved a copy as My hills in My Presets");
        // Open Recent lists it first, with its preset picture, as an opened project.
        let list = crate::recent::with_front(&[tmp.path().join("other.tir")], &dir);
        assert_eq!(list[0], dir);
        assert_eq!(crate::recent::first_existing(&list), Some(&dir));
        assert_eq!(crate::recent::display_name(&dir), "My hills");
        assert!(crate::recent::thumb_key(&dir).is_some());
        // A preset that failed is not remembered.
        let (msg, dir) = job_outcome("X", Err(anyhow::anyhow!("disk full")));
        assert!(dir.is_none() && msg.contains("disk full"));
    }

    fn fake_thumb(_: &Project) -> Result<Vec<u8>> {
        Ok(b"jpeg".to_vec())
    }

    /// The glue behind File ▸ Save as My Preset, with the app's Core: open River Gorge, change
    /// it, save a copy as a preset; the open project stays where it was, still unsaved, and the
    /// preset has the change, the lesson, the assets and a picture. Then Start from it, and
    /// Delete only ever removes a preset folder.
    #[test]
    fn save_as_my_preset_writes_a_copy_and_leaves_the_open_project_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let open = tmp.path().join("Scenes").join("river-gorge.tir");
        let project = tir_learn::build_scene("river-gorge", &open).unwrap();
        std::fs::create_dir_all(open.join("assets/masks")).unwrap();
        std::fs::write(open.join("assets/masks/m.png"), b"png").unwrap();
        let mut core =
            crate::Core::new(project, tir_nodes::shared_registry(), crate::Mode::Standard);
        let p = core.project.promoted[1].clone();
        core.set_param(p.node, &p.param, tir_core::ParamValue::Float(p.min));
        assert!(core.is_dirty());

        let root = tmp.path().join("Presets");
        let (dir, warning) = write_preset(
            &core.project,
            core.project.dir.as_deref(),
            &root,
            "  My   gorge ",
            fake_thumb,
        )
        .unwrap();
        assert_eq!(warning, None);
        assert_eq!(dir, root.join("My gorge.tir"));
        assert_eq!(
            core.project.dir.as_deref(),
            Some(open.as_path()),
            "not moved"
        );
        assert_eq!(core.project.meta.name, "River Gorge", "not renamed");
        assert!(core.is_dirty(), "the open project is still unsaved");
        assert_eq!(
            scan_presets(&root),
            vec![dir.clone()],
            "no half-made folder"
        );

        let q = Project::load(&dir).unwrap();
        assert_eq!(q.meta.name, "My gorge");
        assert_eq!(q.graph, core.project.graph, "the change is in the preset");
        assert_eq!(q.lesson_files().len(), 1);
        assert_eq!(
            std::fs::read(dir.join("assets/masks/m.png")).unwrap(),
            b"png"
        );
        assert_eq!(std::fs::read(dir.join(THUMB_FILE)).unwrap(), b"jpeg");

        // The same name again gets a number; a picture that fails still saves the preset.
        let (again, warning) = write_preset(&core.project, None, &root, "My gorge", |_| {
            anyhow::bail!("no GPU")
        })
        .unwrap();
        assert_eq!(again, root.join("My gorge 2.tir"));
        assert_eq!(warning.as_deref(), Some("no GPU"));
        assert!(!again.join(THUMB_FILE).exists());

        // Start from the preset: an untitled copy with its lesson in the staging folder.
        let staging = tmp.path().join("staging.tir");
        let s = start_from(&Source::Preset(dir.clone()), &staging).unwrap();
        assert_eq!(s.dir, None);
        assert_eq!(s.graph, q.graph);
        assert_eq!(s.meta.based_on.unwrap().slug, "My gorge");
        assert!(staging.join("lessons/01-lesson.toml").is_file());
        assert!(staging.join("assets/masks/m.png").is_file());

        // Delete is confined to preset folders directly inside the presets folder.
        for outside in [
            open.clone(),
            root.join("..").join("Scenes").join("river-gorge.tir"),
            root.clone(),
            root.join("My gorge.tir").join("lessons"),
        ] {
            assert!(
                delete_preset(&root, &outside).is_err(),
                "{}",
                outside.display()
            );
        }
        assert!(open.join("project.toml").is_file());
        #[cfg(unix)]
        {
            let link = root.join("Link.tir");
            std::os::unix::fs::symlink(&open, &link).unwrap();
            assert!(
                delete_preset(&root, &link).is_err(),
                "a link is not followed"
            );
            assert!(open.join("project.toml").is_file());
        }
        assert!(dir.exists());
    }

    /// Moves a real folder to the user's Trash, so it runs only when asked:
    /// `cargo test -p tir-ui -- --ignored delete_moves`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "puts a folder in the real Trash"]
    fn delete_moves_a_real_preset_out_of_the_presets_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Presets");
        // A unique name so the copy in the Trash is easy to spot.
        let dir = root.join(format!("tir-test-delete-{}.tir", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.toml"), "name = \"x\"\n").unwrap();
        delete_preset(&root, &dir).unwrap();
        assert!(!dir.exists(), "the preset is gone from the Presets folder");
        assert!(root.is_dir());
    }

    #[test]
    fn a_failed_preset_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Presets");
        let p = Project::new("Hills");
        // Lessons that cannot be copied: a missing source folder is fine, an unreadable one
        // is not.
        let from = tmp.path().join("from.tir");
        std::fs::create_dir_all(from.join("lessons")).unwrap();
        std::fs::write(from.join("lessons/01.toml"), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(from.join("lessons"), std::fs::Permissions::from_mode(0o000))
                .unwrap();
            assert!(write_preset(&p, Some(&from), &root, "Hills", fake_thumb).is_err());
            std::fs::set_permissions(from.join("lessons"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
            let left: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().collect();
            assert!(left.is_empty(), "{left:?}");
        }
        let (dir, _) = write_preset(&p, Some(&from), &root, "Hills", fake_thumb).unwrap();
        assert!(dir.join("lessons/01.toml").is_file());
    }

    #[test]
    fn staged_lessons_and_assets_are_copied_with_their_folders_without_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(from.join("assets/deep/er")).unwrap();
        std::fs::create_dir_all(from.join("lessons")).unwrap();
        std::fs::write(from.join("assets/deep/er/x.png"), "new").unwrap();
        std::fs::write(from.join("lessons/01.toml"), "new").unwrap();
        std::fs::create_dir_all(to.join("lessons")).unwrap();
        std::fs::write(to.join("lessons/01.toml"), "mine").unwrap();
        copy_staged(&from, &to).unwrap();
        assert_eq!(
            std::fs::read_to_string(to.join("assets/deep/er/x.png")).unwrap(),
            "new"
        );
        assert_eq!(
            std::fs::read_to_string(to.join("lessons/01.toml")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn save_as_brings_the_material_textures_along() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("a.tir"), tmp.path().join("b.tir"));
        let mut p = Project::new("A");
        let mut m = tir_core::Materials::starter();
        m.layers[0].albedo = Some("materials/mud.png".into());
        p.materials = Some(m);
        p.save(&old).unwrap();
        std::fs::write(old.join("materials/mud.png"), "mud").unwrap();
        p.save(&new).unwrap();
        carry_files(Some(&old), &new).unwrap();
        assert_eq!(
            std::fs::read_to_string(new.join("materials/mud.png")).unwrap(),
            "mud"
        );
        // Saving where it already lives copies nothing; an untitled project has nothing to copy.
        carry_files(Some(&new), &new).unwrap();
        carry_files(None, &new).unwrap();
    }

    #[test]
    fn jpeg_has_the_thumbnail_size() {
        let rgba: Vec<u8> = (0..THUMB_W * THUMB_H)
            .flat_map(|i| [(i % 251) as u8, 90, 160, 255])
            .collect();
        let jpg = encode_jpeg(&rgba, THUMB_W, THUMB_H).unwrap();
        let img = image::load_from_memory_with_format(&jpg, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (THUMB_W, THUMB_H));
    }

    /// The real render on this computer's GPU; skipped where there is no adapter.
    #[test]
    fn preset_picture_renders_at_thumbnail_size() {
        let engine = crate::test_support::gpu_engine();
        if engine.backend.is_none() {
            eprintln!("no GPU adapter; skipping the render");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let p = tir_learn::build_scene("river-gorge", tmp.path()).unwrap();
        let opts = tir_cli::snapshot::SnapshotOptions {
            res: 129,
            width: THUMB_W,
            height: THUMB_H,
            ..Default::default()
        };
        let jpg = render_thumb(&engine, &p, &opts).unwrap();
        let img = image::load_from_memory_with_format(&jpg, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (THUMB_W, THUMB_H));
    }

    /// File ▸ Save as My Preset with no name: Save is offered disabled with the reason, Enter
    /// does nothing, and nothing is written.
    #[test]
    fn a_preset_needs_a_name() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the preset name test");
            return;
        };
        app.presets.ask_name("Untitled");
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut save_disabled = None;
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                name_dialog(&mut app, &ui.ctx().clone())
            });
            out.textures_delta.clear();
            if let Some(u) = out.platform_output.accesskit_update {
                for (_, n) in &u.nodes {
                    if n.label() == Some("Save") {
                        save_disabled = Some(n.is_disabled());
                    }
                }
            }
        }
        assert_eq!(save_disabled, Some(true), "Save is offered, disabled");
        assert!(app.presets.name_dialog.is_some(), "the dialog stays open");
        app.save_preset("   ");
        assert!(app.presets.job.is_none(), "nothing is written");
        assert_eq!(app.core.status, NAME_NEEDED);
    }

    /// With the graphics device stopped, a preset is still saved, without its picture, and a
    /// notice (a warning, not an error) says why.
    #[test]
    fn a_preset_saves_without_its_picture_once_the_device_has_stopped() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the lost device preset test");
            return;
        };
        app.device_lost("a test");
        app.save_preset("After the reset");
        let (label, job) = app.presets.job.take().expect("the preset is being written");
        let r = match crate::jobs::wait(&job) {
            Poll::Done(r) => r,
            p => panic!("{p:?}"),
        };
        let (msg, saved) = job_outcome(&label, r);
        let dir = saved.expect("the preset is saved");
        assert!(dir.join("project.toml").is_file(), "{}", dir.display());
        assert!(
            !dir.join(THUMB_FILE).exists(),
            "no picture without a device"
        );
        assert!(msg.contains(crate::NO_PICTURE_WITHOUT_GPU), "{msg}");
        let n = app
            .core
            .notices
            .get(crate::PICTURE_NOTICE)
            .expect("a notice");
        assert_eq!(n.level, crate::notices::Level::Warning);
        assert!(n.text.contains("restart"), "{}", n.text);
    }
}
