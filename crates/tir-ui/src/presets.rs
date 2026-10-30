//! Presets as starting points: "Start from this" (a new untitled copy of a shipped Scene,
//! Recipe or My Preset that records where it came from) and File ▸ Save as My Preset, which
//! keeps the project in ~/Documents/Tir/Presets/<name>.tir with a rendered `thumb.jpg`.
//!
//! The picture is rendered on a worker thread with its own engine, as the assistant's
//! snapshots are, so the window never waits for it.

use crate::TirApp;
use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use tir_project::{BasedOn, Project};

/// Size of the picture saved with a preset (the same as the shipped thumbnails).
pub const THUMB_W: u32 = 480;
pub const THUMB_H: u32 = 300;
/// Cook resolution for the picture (as `scripts/scene-thumbs.sh`).
const THUMB_RES: u32 = 505;
pub const THUMB_FILE: &str = "thumb.jpg";
const MAX_NAME: usize = 60;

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

/// A preset name made safe as a folder name: no path separators, no characters Finder or
/// Windows refuse, no leading dot, at most 60 characters. Empty names become "My preset".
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
    let trimmed: String = collapsed
        .trim_matches(|c: char| c == '.' || c == ' ')
        .chars()
        .take(MAX_NAME)
        .collect();
    let trimmed = trimmed.trim_end_matches([' ', '.']).to_string();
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
    (2..)
        .map(|n| root.join(format!("{name} {n}.tir")))
        .find(|p| !p.exists())
        .expect("a free name")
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

/// True when `dir` is a preset folder directly inside `root` (the only thing Delete removes).
pub fn is_preset_dir(root: &Path, dir: &Path) -> bool {
    dir.parent() == Some(root)
        && dir.extension().is_some_and(|e| e == "tir")
        && dir.join("project.toml").is_file()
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
/// until that first save copies them.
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
            copy_dir(dir, staging, &["cache", THUMB_FILE])?;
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

/// Copy a folder tree, leaving out top-level entries named in `skip`.
fn copy_dir(from: &Path, to: &Path, skip: &[&str]) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from).with_context(|| from.display().to_string())? {
        let e = e?;
        let name = e.file_name();
        if skip.iter().any(|s| name == *s) {
            continue;
        }
        let ty = e.file_type()?;
        if ty.is_dir() {
            copy_dir(&e.path(), &to.join(&name), &[])?;
        } else if ty.is_file() {
            std::fs::copy(e.path(), to.join(&name))?;
        }
    }
    Ok(())
}

/// Copy `lessons/` and `assets/` from a staging folder into a project just saved at `dir`,
/// without overwriting anything already there.
fn copy_staged(staging: &Path, dir: &Path) -> Result<()> {
    for sub in ["lessons", "assets"] {
        let Ok(rd) = std::fs::read_dir(staging.join(sub)) else {
            continue;
        };
        std::fs::create_dir_all(dir.join(sub))?;
        for e in rd.flatten() {
            let to = dir.join(sub).join(e.file_name());
            if e.file_type().is_ok_and(|t| t.is_file()) && !to.exists() {
                std::fs::copy(e.path(), to)?;
            }
        }
    }
    Ok(())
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

/// App-side state: the staging folder of an untitled copy, the name dialog, the picture job
/// and the toast.
#[derive(Default)]
pub struct PresetState {
    /// Staging folder of the open untitled copy, and the `Core::load_count` it belongs to.
    staging: Option<(PathBuf, u64)>,
    /// Name typed in the Save as My Preset dialog while it is open.
    name_dialog: Option<String>,
    job: Option<(String, Receiver<Result<()>>)>,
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
    }
}

fn staging_root() -> PathBuf {
    std::env::temp_dir().join(format!("tir-start-{}", std::process::id()))
}

impl TirApp {
    /// Open a new untitled copy of `source`.
    pub(crate) fn start_from_ui(&mut self, source: Source) {
        let staging = staging_root().join("copy.tir");
        match start_from(&source, &staging) {
            Ok(p) => {
                let recipe = matches!(source, Source::Recipe(_));
                self.core.load_project(p);
                // Lessons are read from the staging folder until the first save copies them.
                self.core.project.dir = Some(staging.clone());
                self.learn.reload(&self.core.project);
                self.core.project.dir = None;
                self.presets.staging = Some((staging, self.core.load_count));
                self.show_graph = !recipe || self.core.mode != crate::Mode::Learning;
                self.reveal_started = None;
                self.apply_project_view();
                self.core.status = "A new copy to make your own. Save it (⌘S) to give it a \
                                    name, or use File ▸ Save as My Preset."
                    .into();
            }
            Err(e) => self.core.status = format!("Could not start a new copy: {e}"),
        }
    }

    /// After a successful save to `dir`: bring along an untitled copy's lessons and assets.
    pub(crate) fn finish_staged_save(&mut self, dir: &Path) {
        if let Some(staging) = self.presets.staging_dir(self.core.load_count) {
            if let Err(e) = copy_staged(&staging, dir) {
                self.core.status = format!("Saved, but the lessons were not copied: {e}");
            }
            let _ = std::fs::remove_dir_all(&staging);
        }
        self.presets.staging = None;
    }

    /// Save the open project as a My Preset called `name` and start rendering its picture.
    fn save_preset(&mut self, name: &str, ctx: &egui::Context) {
        let root = presets_root();
        let shown = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let dir = free_preset_dir(&root, &sanitise_name(&shown));
        let previous = self.core.project.meta.name.clone();
        if !shown.is_empty() {
            self.core.project.meta.name = shown;
        }
        if let Err(e) = std::fs::create_dir_all(&root)
            .map_err(anyhow::Error::from)
            .and_then(|_| self.core.project.save(&dir))
        {
            self.core.project.meta.name = previous;
            self.core.status = format!("Could not save the preset: {e}");
            return;
        }
        self.finish_staged_save(&dir);
        self.recent = crate::recent::remember(&dir);
        let label = crate::recent::display_name(&dir);
        self.core.status = format!("Saved {label} to My Presets");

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
            sun_az: Some(s.sun_azimuth_deg),
            haze: Some(s.fog / tir_viewport::ViewSettings::default().fog),
            water: Some(s.water_level_m),
            no_colour: false,
        };
        let project = self.core.project.clone();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let engine = tir_cli::make_engine(false);
            let r = render_thumb(&engine, &project, &opts).and_then(|jpg| {
                let dir = project.dir.as_deref().context("preset has no folder")?;
                std::fs::write(dir.join(THUMB_FILE), jpg)?;
                Ok(())
            });
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.presets.job = Some((label, rx));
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
        if !edit.has_focus() && !edit.lost_focus() {
            edit.request_focus();
        }
        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            save = true;
        }
        ui.label(
            egui::RichText::new("Kept in Documents/Tir/Presets")
                .small()
                .weak(),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Save").clicked() {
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
        app.save_preset(&name, ctx);
    } else if !cancel {
        app.presets.name_dialog = Some(name);
    }
}

fn toast(app: &mut TirApp, ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    if let Some((label, rx)) = &app.presets.job {
        match rx.try_recv() {
            Ok(r) => {
                let msg = match r {
                    Ok(()) => format!("Saved {label} to My Presets"),
                    Err(e) => format!("Saved {label}; its picture could not be made ({e})"),
                };
                app.presets.toast = Some((msg, now + 4.0));
                app.presets.job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => app.presets.job = None,
        }
    }
    let text = match (&app.presets.job, &app.presets.toast) {
        (Some((label, _)), _) => Some((format!("Saving {label}: making its picture…"), true)),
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
        assert_eq!(sanitise_name("Fjörd ⛰"), "Fjörd ⛰");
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
    fn jpeg_has_the_thumbnail_size() {
        let rgba: Vec<u8> = (0..THUMB_W * THUMB_H)
            .flat_map(|i| [(i % 251) as u8, 90, 160, 255])
            .collect();
        let jpg = encode_jpeg(&rgba, THUMB_W, THUMB_H).unwrap();
        let img = image::load_from_memory_with_format(&jpg, image::ImageFormat::Jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (THUMB_W, THUMB_H));
    }

    /// The real render on this Mac's GPU; skipped where there is no adapter.
    #[test]
    fn preset_picture_renders_at_thumbnail_size() {
        let engine = tir_cli::make_engine(false);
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
}
