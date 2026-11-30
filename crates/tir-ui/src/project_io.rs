//! Saving, opening and replacing the project, and closing the window.
//!
//! The file dialogs and every read and write of a project folder run on workers ([`Job`]); the
//! app shows "Saving…" or "Opening…" and takes the answer on a later frame. Unsaved changes
//! are asked about (Save, Discard, Cancel) before the project is replaced or the window
//! closes, and are kept in a recovery copy meanwhile (see [`crate::recovery`]).

use crate::jobs::{self, Job, Poll};
use crate::notices::Level;
use crate::{Core, Mode, TirApp, learn, presets, recent, recovery, tir_home};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tir_core::{CookTarget, NodeId};
use tir_project::Project;

/// The notice keys for saving and opening.
pub(crate) const SAVE_NOTICE: &str = "save";
pub(crate) const OPEN_NOTICE: &str = "open";
/// The notice key for recovery copies that could not be read.
pub(crate) const RECOVERY_NOTICE: &str = "recovery";

/// Something that replaces the open project; asked about first when it has unsaved changes.
#[derive(Clone, Debug)]
pub(crate) enum Replace {
    Empty,
    Recipe(String),
    /// A shipped Scene as it is. The picker makes copies now, so only tests open one this way.
    #[cfg_attr(not(test), allow(dead_code))]
    Scene(String),
    /// A shipped Advanced lesson (`lessons/advanced/`).
    Lesson(String),
    Start(presets::Source),
    Path(PathBuf),
    /// File ▸ Open…: the folder is chosen after the question.
    Browse,
}

/// What waits on "unsaved changes?", and follows a save made from that question.
#[derive(Clone, Debug)]
pub(crate) enum Pending {
    Replace(Replace),
    Close,
}

/// What a finished save goes on to do.
#[derive(Clone, Debug)]
pub(crate) enum Then {
    Nothing,
    Go(Pending),
}

/// A project read off the UI thread, and what to do with it.
pub(crate) struct Opened {
    r: Replace,
    result: Result<Project, String>,
    /// The folder asked for is no longer there (it is dropped from Open Recent).
    gone: bool,
    /// A "Start from this" copy's staging folder.
    staging: Option<PathBuf>,
    /// Unsaved work found for it.
    found: Option<recovery::Offer>,
    /// A shipped Recipe, Scene or lesson another window has open: the word for it.
    elsewhere: Option<&'static str>,
}

/// What a finished save reports back.
pub(crate) struct Saved {
    format: u32,
    had_materials: bool,
    /// What the save settled about files that could not be read at load. The save ran on a
    /// copy of the project, so the open project has to be told: without this a slider file
    /// replaced by one save was left alone by the next, and a history that could not be read
    /// was never written again, even after Save As to a new folder.
    promoted_error: Option<String>,
    keep: tir_project::LoadKeep,
    /// Files that could not be brought along (the project itself was saved).
    warnings: Vec<String>,
}

/// The file operation in progress; one at a time.
pub(crate) enum Io {
    AskSave {
        job: Job<Option<PathBuf>>,
        then: Then,
    },
    Saving {
        job: Job<Result<Saved, String>>,
        dir: PathBuf,
        /// `Core::edit_count` when the save began.
        edits: u64,
        then: Then,
        /// A lesson's change taken back for this save on the way out, put back if it fails.
        held: Option<Box<learn::Held>>,
    },
    AskOpen(Job<Option<PathBuf>>),
    Opening(Job<Opened>),
}

impl Io {
    /// The words for the "busy" note.
    pub(crate) fn doing(&self) -> &'static str {
        match self {
            Io::AskSave { .. } => "Choosing where to save…",
            Io::Saving { .. } => "Saving…",
            Io::AskOpen(_) => "Choosing a project…",
            Io::Opening(_) => "Opening…",
        }
    }
}

/// The view a project opens on: the guided Simple view for a Recipe in Learning mode, the
/// graph for everything else (a Scene, a lesson, an empty project, any mode but Learning).
pub(crate) fn opens_on_graph(mode: Mode, p: &Project) -> bool {
    let recipe = !p.meta.grade.is_empty()
        && tir_learn::all_recipes()
            .iter()
            .any(|r| r.grade == p.meta.grade);
    !(mode == Mode::Learning && recipe)
}

/// The folder a project is saved in, for the name chosen in the save dialog: `.tir` is added
/// to the whole name unless it ends in it already. A dot in the name is part of the name
/// ("island v1.2" is saved as "island v1.2.tir", not "island v1.tir").
pub(crate) fn project_folder(chosen: PathBuf) -> PathBuf {
    if chosen
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tir"))
    {
        return chosen;
    }
    let mut name = chosen.file_name().unwrap_or_default().to_os_string();
    name.push(".tir");
    chosen.with_file_name(name)
}

/// Write `snapshot` into `dir` with the files it reads from its old folder or staging folder,
/// then remove the recovery copies the save supersedes: session `me`'s own copies of the
/// project (in `dir`, its old folder, or the untitled copies when it was untitled), and the
/// copy from elsewhere it was `recovered` from with that session's older copies. No other
/// copy is touched. Any copy still being written (`autosave`) is waited for first, so none
/// lands in the middle.
pub(crate) fn save_job(
    mut snapshot: Project,
    dir: PathBuf,
    staging: Option<PathBuf>,
    autosave: Option<Job<anyhow::Result<PathBuf>>>,
    me: &recovery::Session,
    recovered: Option<recovery::Copy>,
    frozen: Option<FrozenSave>,
) -> Result<Saved, String> {
    if let Some(a) = autosave {
        let _ = a.join();
    }
    let mut warnings = vec![];
    if let Some(f) = frozen {
        snapshot.frozen = f.results(&snapshot, &mut warnings);
    }
    let old = snapshot.dir.clone();
    snapshot.save(&dir).map_err(|e| format!("{e:#}"))?;
    if let Err(e) = presets::carry_files(old.as_deref(), &dir) {
        warnings.push(format!("the textures and assets were not copied ({e:#})"));
    }
    if let Some(s) = &staging
        && let Err(e) = presets::copy_staged(s, &dir)
    {
        warnings.push(format!("the lessons were not copied ({e:#})"));
    }
    // What was unsaved is saved: the copies of it go.
    let mut tidy = vec![recovery::remove_own(Some(&dir), me)];
    match old.as_deref() {
        Some(o) if o != dir => tidy.push(recovery::remove_own(Some(o), me)),
        None => tidy.push(recovery::remove_own(None, me)),
        _ => {}
    }
    if let Some(c) = &recovered {
        tidy.push(recovery::remove_with_older(c));
    }
    for e in tidy.into_iter().filter_map(Result::err) {
        warnings.push(format!("old recovery copies could not be removed ({e})"));
    }
    Ok(Saved {
        format: snapshot.meta.format,
        had_materials: snapshot.materials.is_some(),
        promoted_error: snapshot.promoted_error,
        keep: snapshot.keep,
        warnings,
    })
}

/// What a save needs to keep the frozen nodes' results with the project: the engine holding
/// them, the sizes to keep besides the ones they were last shown at (the preview and build
/// sizes), and the folder their cooks read files from.
pub(crate) struct FrozenSave {
    pub(crate) engine: Arc<tir_core::Engine>,
    pub(crate) preview: CookTarget,
    pub(crate) build: CookTarget,
    pub(crate) project_dir: Option<PathBuf>,
}

impl FrozenSave {
    /// Each frozen node's results (see [`tir_core::Engine::held_results`]): the saved ones it
    /// holds, untouched, and for a node frozen in this session its results cooked from what it
    /// holds where the engine does not have them at hand; runs on the save worker. A size that
    /// could not be made is left out, the node's other results kept, and said in `warnings`.
    fn results(
        &self,
        p: &Project,
        warnings: &mut Vec<String>,
    ) -> BTreeMap<NodeId, Vec<tir_core::FrozenResult>> {
        let mut out = BTreeMap::new();
        let frozen: Vec<&tir_core::Node> = p.graph.nodes.values().filter(|n| n.frozen).collect();
        let mut also = vec![self.preview];
        // Only a node frozen in this session may need its build-size result cooked now.
        if frozen.iter().any(|n| self.engine.held_since_freeze(n.id)) {
            let res = self.build.w;
            match tir_cli::check_build_memory(&p.graph, &self.engine, res, false) {
                Ok(()) => also.push(self.build),
                Err(_) => warnings.push(format!(
                    "the frozen nodes' results were not kept at the build size ({res} × {res}): \
                     this computer has not enough memory to make them now, so a build at that \
                     size cooks them again"
                )),
            }
        }
        let cancel = tir_core::CancelToken::new();
        for n in frozen {
            let dir = self.project_dir.as_deref();
            let (results, failed) = self
                .engine
                .held_results(&p.graph, n.id, &also, &cancel, dir);
            if !failed.is_empty() {
                let label = self
                    .engine
                    .registry
                    .schema(&n.type_id)
                    .map_or(n.type_id.clone(), |s| s.label.clone());
                warnings.push(format!(
                    "the result of frozen node {label} (node {}) was not kept at {}, so a cook \
                     at that size makes it again",
                    n.id.0,
                    failed.join("; ")
                ));
            }
            if !results.is_empty() {
                out.insert(n.id, results);
            }
        }
        out
    }
}

/// Read what `r` opens, with the unsaved work from elsewhere that session `me` offers for it;
/// runs on a worker.
fn open_job(r: Replace, me: &recovery::Session) -> Opened {
    let mut elsewhere = None;
    let mut staging = None;
    let (result, gone, kept) = match &r {
        Replace::Path(d) => match Project::load(d) {
            Ok(p) => (Ok(p), false, None),
            Err(e) => (
                Err(format!("Open failed: {e:#}")),
                !d.join("project.toml").is_file(),
                None,
            ),
        },
        Replace::Start(source) => {
            let started = presets::new_staging(me)
                .map_err(anyhow::Error::from)
                .and_then(|to| {
                    staging = Some(to.clone());
                    presets::start_from(source, &to)
                });
            match started {
                Ok(p) => (Ok(p), false, None),
                Err(e) => {
                    if let Some(to) = staging.take() {
                        let _ = std::fs::remove_dir_all(&to);
                    }
                    (
                        Err(format!("Could not start a new copy: {e:#}")),
                        false,
                        None,
                    )
                }
            }
        }
        _ => match open_shipped(&r, Some(me)) {
            Some((kind, Ok(o))) => {
                elsewhere = o.elsewhere.then_some(kind);
                (Ok(o.project), false, o.kept)
            }
            Some((kind, Err(e))) => (Err(format!("{kind} failed: {e:#}")), false, None),
            None => (Err("Nothing to open.".into()), false, None),
        },
    };
    // A copy made from a preset is new: it has no unsaved work of its own yet. Opening a
    // project offers only its own copies from elsewhere (untitled ones are offered at launch
    // and from File > Recover Unsaved Work); a shipped Recipe, Scene or lesson whose folder
    // held copies was kept aside with them, and they are offered from there.
    let found = match (&r, &result) {
        (Replace::Start(_), _) => None,
        (_, Ok(p)) => {
            let dirs: Vec<Option<&Path>> = [kept.as_deref(), p.dir.as_deref()]
                .into_iter()
                .flatten()
                .map(Some)
                .collect();
            recovery::find(&dirs, me)
        }
        _ => None,
    };
    Opened {
        r,
        result,
        gone,
        staging,
        found,
        elsewhere,
    }
}

impl TirApp {
    fn busy_refusal(&mut self) -> bool {
        match &self.io {
            Some(io) => {
                self.core.status = format!("{} Try again when it is done.", io.doing());
                true
            }
            None => false,
        }
    }

    /// Save (asking for a folder when untitled or `save_as`). The save itself runs on a worker.
    pub(crate) fn save(&mut self, save_as: bool) {
        self.save_then(save_as, Then::Nothing);
    }

    fn save_then(&mut self, save_as: bool, then: Then) {
        if self.busy_refusal() {
            return;
        }
        match self.core.project.dir.clone().filter(|_| !save_as) {
            Some(d) => self.start_save(d, then),
            None => {
                self.io = Some(Io::AskSave {
                    job: jobs::save_file("Save project folder (name it something.tir)"),
                    then,
                })
            }
        }
    }

    /// Write the project into `dir` on a worker.
    pub(crate) fn start_save(&mut self, dir: PathBuf, then: Then) {
        let dir = project_folder(dir);
        // Saved on the way out: the lesson's own change is not saved with it.
        let held = match then {
            Then::Go(_) => self
                .learn
                .take_back_for_leaving(&mut self.core)
                .map(Box::new),
            Then::Nothing => None,
        };
        // The engine's holds match the project being saved: its frozen nodes' results go too.
        self.sync_holds();
        let snapshot = self.core.project.clone();
        let staging = self.presets.staging_dir(self.core.load_count);
        let extent = snapshot.meta.extent;
        let frozen = FrozenSave {
            engine: self.engine.clone(),
            preview: CookTarget::square(self.preview_res, extent),
            build: CookTarget::square(snapshot.meta.build_res, extent),
            project_dir: snapshot.dir.clone().or_else(|| staging.clone()),
        };
        let autosave = self.autosave.take_running();
        let (me, recovered) = (self.session.clone(), self.recovered.clone());
        let d = dir.clone();
        self.io = Some(Io::Saving {
            job: Job::spawn("tir-save", move |_| {
                save_job(snapshot, d, staging, autosave, &me, recovered, Some(frozen))
            }),
            dir,
            edits: self.core.begin_save(),
            then,
            held,
        });
    }

    /// Replace the open project with `r`, first asking "Discard unsaved changes?" when the
    /// open one has any.
    pub(crate) fn replace_project(&mut self, r: Replace) {
        if self.busy_refusal() {
            return;
        }
        if self.core.is_dirty() {
            self.confirm = Some(Pending::Replace(r));
        } else {
            self.do_replace(r);
        }
    }

    fn do_replace(&mut self, r: Replace) {
        match r {
            Replace::Empty => self.new_project(),
            Replace::Browse => {
                self.io = Some(Io::AskOpen(jobs::pick_folder("Open a .tir project folder")))
            }
            r => self.start_open(r),
        }
    }

    fn start_open(&mut self, r: Replace) {
        let me = self.session.clone();
        self.io = Some(Io::Opening(Job::spawn("tir-open", move |_| {
            open_job(r, &me)
        })));
    }

    /// The project is left behind for another. With `discarded` (the student chose Discard
    /// on "unsaved changes?") this session's own copies of it go too; otherwise every copy
    /// stays. Copies from elsewhere always stay.
    fn leave_project(&mut self, now: f64, discarded: bool) {
        let running = self.autosave.take_running();
        self.recovered = None;
        if discarded {
            let (dir, me) = (self.core.project.dir.clone(), self.session.clone());
            let h = recovery::later(running, move || {
                let _ = recovery::remove_own(dir.as_deref(), &me);
            });
            self.keep_cleanup(h);
        } else if let Some(j) = running {
            // Let it land; nothing is removed.
            self.keep_cleanup(recovery::later(Some(j), || {}));
        }
        self.autosave.reset(now);
    }

    /// Replace the open project with an empty one.
    fn new_project(&mut self) {
        self.leave_project(self.now, false);
        self.core.load_project(Project::new("Untitled"));
        self.note_open();
        self.learn.reload(&self.core.project);
        self.show_graph = opens_on_graph(self.core.mode, &self.core.project);
    }

    /// Take the answer of the file operation in progress, if it has one.
    pub(crate) fn poll_io(&mut self) {
        let Some(io) = self.io.take() else {
            return;
        };
        match io {
            Io::AskSave { job, then } => match job.poll() {
                Poll::Pending => self.io = Some(Io::AskSave { job, then }),
                Poll::Done(Some(d)) => self.start_save(d, then),
                // A cancelled dialog keeps the question it came from open.
                Poll::Done(None) => self.back_to_question(then),
                Poll::Stopped(e) => {
                    self.core.notices.set(
                        SAVE_NOTICE,
                        Level::Error,
                        format!("The save dialog could not open: {e}."),
                    );
                    self.back_to_question(then);
                }
            },
            Io::Saving {
                job,
                dir,
                edits,
                then,
                held,
            } => match job.poll() {
                Poll::Pending => {
                    self.io = Some(Io::Saving {
                        job,
                        dir,
                        edits,
                        then,
                        held,
                    })
                }
                Poll::Done(Ok(saved)) => self.saved(dir, edits, saved, then),
                Poll::Done(Err(e)) | Poll::Stopped(e) => {
                    // The student stays: the lesson's change is put back.
                    if let Some(h) = held {
                        self.learn.put_back(&mut self.core, *h);
                    }
                    self.core.notices.set(
                        SAVE_NOTICE,
                        Level::Error,
                        format!(
                            "Save failed: {e}. Your changes are still open; try another folder."
                        ),
                    );
                    self.back_to_question(then);
                }
            },
            Io::AskOpen(job) => match job.poll() {
                Poll::Pending => self.io = Some(Io::AskOpen(job)),
                Poll::Done(Some(d)) => self.start_open(Replace::Path(d)),
                Poll::Done(None) => {}
                Poll::Stopped(e) => self.core.notices.set(
                    OPEN_NOTICE,
                    Level::Error,
                    format!("The open dialog could not open: {e}."),
                ),
            },
            Io::Opening(job) => match job.poll() {
                Poll::Pending => self.io = Some(Io::Opening(job)),
                Poll::Done(o) => self.opened(o),
                Poll::Stopped(e) => self.core.notices.set(
                    OPEN_NOTICE,
                    Level::Error,
                    format!("Opening failed: {e}."),
                ),
            },
        }
    }

    /// A save or its dialog did not happen: ask again about what was waiting on it.
    fn back_to_question(&mut self, then: Then) {
        if let Then::Go(p) = then {
            self.confirm = Some(p);
        }
    }

    fn saved(&mut self, dir: PathBuf, edits: u64, saved: Saved, then: Then) {
        let p = &mut self.core.project;
        p.dir = Some(dir.clone());
        p.meta.format = saved.format;
        let nodes = &p.graph.nodes;
        p.meta.brushes.retain(|k, _| {
            k.parse()
                .is_ok_and(|id| nodes.contains_key(&tir_core::NodeId(id)))
        });
        if saved.had_materials {
            p.materials_error = None;
        }
        p.promoted_error = saved.promoted_error;
        p.keep = saved.keep;
        self.core.mark_saved_as_of(edits);
        self.core.notices.clear(SAVE_NOTICE);
        self.core.status = format!("Saved {}", dir.display());
        if !saved.warnings.is_empty() {
            self.core.notices.set(
                SAVE_NOTICE,
                Level::Warning,
                format!("Saved, but {}.", saved.warnings.join("; ")),
            );
        }
        if let Some(staging) = self.presets.take_staging() {
            self.presets.discard_staging(&staging);
        }
        self.autosave.reset(self.now);
        // The copy from elsewhere it was recovered from went with the save.
        self.recovered = None;
        self.recent = recent::remember(&dir);
        self.note_open();
        if let Then::Go(p) = then {
            self.go(p);
        }
    }

    /// Carry out what waited on the unsaved-changes question.
    fn go(&mut self, p: Pending) {
        match p {
            Pending::Replace(r) => self.do_replace(r),
            Pending::Close => self.close_now = true,
        }
    }

    fn opened(&mut self, o: Opened) {
        let Opened {
            r,
            result,
            gone,
            staging,
            found,
            elsewhere,
        } = o;
        let p = match result {
            Ok(p) => p,
            Err(e) => {
                if let Replace::Path(d) = &r
                    && gone
                {
                    self.core.notices.set(
                        OPEN_NOTICE,
                        Level::Error,
                        format!("{} is no longer there.", d.display()),
                    );
                    self.recent = recent::forget(d);
                } else {
                    self.core.notices.set(OPEN_NOTICE, Level::Error, e);
                }
                return;
            }
        };
        self.leave_project(self.now, false);
        self.core.notices.clear(OPEN_NOTICE);
        self.core.notices.clear(SAVE_NOTICE);
        if let Some(kind) = elsewhere {
            self.core
                .notices
                .set(OPEN_NOTICE, Level::Warning, open_elsewhere_notice(kind));
        }
        match &r {
            Replace::Start(_) => {
                let staging = staging.unwrap_or_default();
                if let Some(old) = self.presets.take_staging() {
                    self.presets.discard_staging(&old);
                }
                self.core.load_project(p);
                // Lessons are read from the staging folder until the first save copies them.
                self.core.project.dir = Some(staging.clone());
                self.learn.reload(&self.core.project);
                self.core.project.dir = None;
                self.presets.set_staging(staging, self.core.load_count);
                self.core.status = format!(
                    "A new copy to make your own. Save it ({}S) to give it a name, or use \
                     File \u{203a} Save as My Preset.",
                    crate::platform::CMD
                );
            }
            _ => load_shipped(&mut self.core, &mut self.learn, p),
        }
        self.show_graph = opens_on_graph(self.core.mode, &self.core.project);
        self.apply_project_view();
        self.remember_open_project();
        self.note_open();
        self.offer_recovery(found);
    }

    /// Record the open project's folder for other windows to see (see
    /// [`recovery::Session::note_open`]): after every open, save and recover.
    pub(crate) fn note_open(&self) {
        self.session.note_open(self.core.project.dir.as_deref());
    }

    /// Offer `found` (put any earlier offer away), and say which copies could not be read.
    pub(crate) fn offer_recovery(&mut self, found: Option<recovery::Offer>) {
        self.put_off_recovery();
        if let Some(o) = &found
            && !o.skipped.is_empty()
        {
            self.core.notices.set(
                RECOVERY_NOTICE,
                Level::Warning,
                format!(
                    "{} recovery cop{} could not be read and {} left as {}: {}",
                    o.skipped.len(),
                    if o.skipped.len() == 1 { "y" } else { "ies" },
                    if o.skipped.len() == 1 { "is" } else { "are" },
                    if o.skipped.len() == 1 {
                        "it is"
                    } else {
                        "they are"
                    },
                    o.skipped.join("; ")
                ),
            );
        }
        self.recovery_offer = found;
    }

    /// Remember the project that was just opened from the picker or a menu.
    fn remember_open_project(&mut self) {
        if let Some(d) = self.core.project.dir.clone() {
            self.recent = recent::remember(&d);
        }
    }

    /// The window's close button: with unsaved changes, ask first; while a save is being
    /// written, close when it is done.
    pub(crate) fn handle_close(&mut self, ctx: &egui::Context) {
        if self.close_now {
            self.close_now = false;
            self.close_ok = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.close_ok || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        match &mut self.io {
            Some(Io::Saving { then, .. }) => {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                *then = Then::Go(Pending::Close);
                self.core.status = "Saving… Tír closes when the save is done.".into();
            }
            _ if self.core.is_dirty() => {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm = Some(Pending::Close);
            }
            // Nothing unsaved: every recovery copy stays (one put off is offered again).
            _ => {
                let running = self.autosave.take_running();
                if let Some(j) = running {
                    self.keep_cleanup(recovery::later(Some(j), || {}));
                }
            }
        }
    }

    /// "Discard unsaved changes to <name>?" (or "Save changes before closing?") with Save,
    /// Discard and Cancel.
    pub(crate) fn confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.confirm.clone() else {
            return;
        };
        let name = self.core.project.meta.name.clone();
        let (mut save, mut discard, mut cancel) = (false, false, false);
        let modal = egui::Modal::new(egui::Id::new("discard-changes")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(match pending {
                Pending::Replace(_) => format!("Discard unsaved changes to {name}?"),
                Pending::Close => format!("Save changes to {name} before closing?"),
            });
            ui.label(if self.core.project.dir.is_none() {
                "This copy has not been saved yet. Save it first to keep your changes."
            } else {
                "Your changes since the last save will be lost unless you save them first."
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                save = ui.button("Save").clicked();
                discard = ui.button("Discard").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if save {
            self.save_and_go(pending);
        } else if discard {
            self.discard_and_go(pending);
        } else if cancel {
            self.confirm = None;
        }
    }

    /// Save on "unsaved changes?": the project is saved and `pending` goes ahead. The lesson's
    /// own change is taken back only once the folder is known and the save starts (see
    /// [`Self::start_save`]), and put back if the save fails; a cancelled folder dialog or a
    /// failed save asks again, everything as it was.
    pub(crate) fn save_and_go(&mut self, pending: Pending) {
        self.confirm = None;
        self.save_then(false, Then::Go(pending));
    }

    /// Discard on "unsaved changes?": this session's copies of the project go, and `pending`
    /// goes ahead. Nothing is saved, so the lesson's change needs no taking back.
    pub(crate) fn discard_and_go(&mut self, pending: Pending) {
        self.confirm = None;
        self.leave_project(self.now, true);
        self.go(pending);
    }

    /// "Recover unsaved changes?" for unsaved work from elsewhere (see [`crate::recovery`]):
    /// the newest offered, an older one can be picked. Recover, Discard (asked again), or put
    /// off (Esc, Later): nothing is removed then.
    pub(crate) fn recovery_modal(&mut self, ctx: &egui::Context) {
        let Some(offer) = &self.recovery_offer else {
            return;
        };
        let heading = offer_heading(offer);
        let superseded = offer.found.copy.superseded;
        // Copies of more than one project (File > Recover Unsaved Work) say whose they are.
        let mixed = offer
            .older
            .iter()
            .any(|c| c.belongs != offer.found.copy.belongs);
        let picks: Vec<String> = std::iter::once(&offer.found.copy)
            .chain(&offer.older)
            .map(|c| {
                let mut s = match (&c.belongs, mixed) {
                    (_, false) => recovery::age(c.written),
                    (Some(d), true) => {
                        format!("{}, {}", recent::display_name(d), recovery::age(c.written))
                    }
                    (None, true) => format!("untitled, {}", recovery::age(c.written)),
                };
                if let Some(h) = c.other_host() {
                    s.push_str(&format!(", from {h}"));
                }
                if c.superseded {
                    s.push_str(" (older copy, from before a save)");
                }
                s
            })
            .collect();
        let mut pick = self.recovery_pick.min(picks.len() - 1);
        let confirming = self.confirm_discard;
        let older = offer.older.len();
        // Discard takes the picked copy and the older ones of the same run with it.
        let goes_with = offer.copy(pick).map_or(0, |p| {
            offer
                .older
                .iter()
                .filter(|c| {
                    c.belongs == p.belongs
                        && c.session == p.session
                        && (c.seq, &c.stamp) < (p.seq, &p.stamp)
                })
                .count()
        });
        let other_host = offer
            .copy(pick)
            .and_then(|c| c.other_host())
            .map(String::from);
        let (mut recover, mut discard, mut later, mut back) = (false, false, false, false);
        let modal = egui::Modal::new(egui::Id::new("recover-changes")).show(ctx, |ui| {
            ui.set_width(420.0);
            if confirming {
                ui.heading("Delete these copies?");
                ui.label(match other_host {
                    Some(h) => format!(
                        "The copy from {} was made on {h}. Copies made on another computer are \
                         only deleted there; this one is kept.",
                        picks[pick]
                    ),
                    None => format!(
                        "The copy from {} and the {} older one(s) kept with it will be \
                         deleted, and the unsaved changes in them are lost. This cannot be \
                         undone.",
                        picks[pick], goes_with
                    ),
                });
                ui.horizontal(|ui| {
                    discard = ui.button("Delete the copies").clicked();
                    back = ui.button("Back").clicked();
                });
                return;
            }
            ui.heading(&heading);
            ui.label(match older {
                0 if superseded => format!(
                    "Tír kept a copy made before this project was last saved ({}). The save \
                     may hold everything in it.",
                    picks[0]
                ),
                0 => format!(
                    "Tír kept a copy of changes that were not saved ({}).",
                    picks[0]
                ),
                n => format!(
                    "Tír kept copies of changes that were not saved: the newest is from {}, \
                     and {n} older cop{} can be chosen instead.",
                    picks[0],
                    if n == 1 { "y" } else { "ies" }
                ),
            });
            if older > 0 {
                egui::ComboBox::from_label("Copy to recover")
                    .selected_text(&picks[pick])
                    .show_ui(ui, |ui| {
                        for (i, p) in picks.iter().enumerate() {
                            ui.selectable_value(&mut pick, i, p);
                        }
                    });
            }
            ui.label(
                "Recover opens it as unsaved changes; the copies are kept until you save. \
                 Later asks again next time.",
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                recover = ui.button("Recover").clicked();
                later = ui.button("Later").clicked();
                discard = ui.button("Discard…").clicked();
            });
        });
        self.recovery_pick = pick;
        if back {
            self.confirm_discard = false;
        } else if confirming && discard {
            self.discard_recovery();
        } else if discard {
            self.confirm_discard = true;
        } else if recover {
            self.recover();
        } else if later || modal.should_close() {
            if confirming {
                self.confirm_discard = false;
            } else {
                self.put_off_recovery();
            }
        }
    }

    /// Later (or Esc): the question goes away and every copy stays, to be offered next time.
    pub(crate) fn put_off_recovery(&mut self) {
        self.recovery_offer = None;
        self.recovery_pick = 0;
        self.confirm_discard = false;
    }

    /// The copy picked in the offer (0: the newest), read in.
    fn picked(&self) -> Option<Result<recovery::Found, String>> {
        let offer = self.recovery_offer.as_ref()?;
        Some(match self.recovery_pick {
            0 => Ok(recovery::Found {
                project: offer.found.project.clone(),
                copy: offer.found.copy.clone(),
            }),
            i => match offer.copy(i) {
                Some(c) => recovery::load_copy(c).map_err(|e| format!("{e:#}")),
                None => Err("that copy is gone".into()),
            },
        })
    }

    /// Discard, confirmed: the picked copy and the older copies of the same session in the same
    /// folder are deleted (on a worker); no other copy.
    pub(crate) fn discard_recovery(&mut self) {
        let Some(offer) = self.recovery_offer.take() else {
            return;
        };
        let picked = offer.copy(self.recovery_pick).cloned();
        self.recovery_pick = 0;
        self.confirm_discard = false;
        if let Some(c) = picked {
            // A copy of the open project may still be being written: wait for it first.
            let running = self.autosave.take_running();
            let h = recovery::later(running, move || {
                let _ = recovery::remove_with_older(&c);
            });
            self.keep_cleanup(h);
        }
    }

    /// A worker that tidies recovery copies: waited for (a little) before the app exits.
    pub(crate) fn keep_cleanup(&mut self, h: Option<std::thread::JoinHandle<()>>) {
        self.cleanup.retain(|h| !h.is_finished());
        self.cleanup.extend(h);
    }

    /// Wait up to `limit` for the recovery tidying workers, so none is cut off by the exit
    /// and no stale copy survives it.
    pub(crate) fn finish_cleanup(&mut self, limit: std::time::Duration) {
        let t0 = std::time::Instant::now();
        while self.cleanup.iter().any(|h| !h.is_finished()) && t0.elapsed() < limit {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for h in self.cleanup.drain(..).filter(|h| h.is_finished()) {
            let _ = h.join();
        }
    }

    /// Open the recovered copy in place of the saved project, as unsaved changes.
    /// The copies stay until the recovered work is saved: the save removes the copy and the
    /// older ones of the same session.
    pub(crate) fn recover(&mut self) {
        // It replaces the open project: never over unsaved changes.
        if self.core.is_dirty() {
            self.core.status = "Save or discard your changes first, then recover.".into();
            return;
        }
        let found = match self.picked() {
            None => return,
            Some(Ok(f)) => f,
            Some(Err(e)) => {
                self.core.status = format!("That copy could not be read ({e}). Pick another.");
                return;
            }
        };
        self.put_off_recovery();
        let p = found.project;
        let untitled = p.dir.is_none();
        // A "Start from this" copy's lessons and assets are in its staging folder until its
        // first save: the folder comes back with it.
        let staging = found
            .copy
            .staging
            .clone()
            .filter(|s| untitled && s.is_dir());
        self.core.load_project(p);
        match staging {
            Some(s) => {
                self.core.project.dir = Some(s.clone());
                self.learn.reload(&self.core.project);
                self.core.project.dir = None;
                if let Some(old) = self.presets.take_staging()
                    && old != s
                {
                    self.presets.discard_staging(&old);
                }
                self.presets.set_staging(s, self.core.load_count);
            }
            None => self.learn.reload(&self.core.project),
        }
        self.recovered = Some(found.copy);
        self.note_open();
        self.core.mark_changed();
        self.show_graph = opens_on_graph(self.core.mode, &self.core.project);
        self.apply_project_view();
        self.core.status = if untitled {
            "Recovered the untitled project. Save it to keep it.".into()
        } else {
            "Recovered your unsaved changes. Save to keep them.".into()
        };
    }

    /// File > Recover Unsaved Work: look for unsaved work from elsewhere in every project
    /// folder in Open Recent (and the open one) and the untitled copies, on a worker; the
    /// answer is offered as at launch (see [`Self::poll_recovery_scan`]).
    pub(crate) fn scan_for_recovery(&mut self) {
        if self.recovery_scan.is_some() {
            return;
        }
        let mut dirs = self.recent.clone();
        dirs.extend(self.core.project.dir.clone());
        let me = self.session.clone();
        self.recovery_scan = Some(Job::spawn("tir-recovery-scan", move |_| {
            let mut roots: Vec<Option<&Path>> = dirs.iter().map(|d| Some(d.as_path())).collect();
            roots.push(None);
            recovery::find_all(&roots, &me)
        }));
    }

    /// Take the answer of File > Recover Unsaved Work, if it has one.
    pub(crate) fn poll_recovery_scan(&mut self) {
        let Some(job) = &self.recovery_scan else {
            return;
        };
        match job.poll() {
            Poll::Pending => {}
            Poll::Done(Some(o)) => {
                self.recovery_scan = None;
                self.offer_recovery(Some(o));
            }
            Poll::Done(None) => {
                self.recovery_scan = None;
                self.core.status = "No unsaved work from elsewhere was found.".into();
            }
            Poll::Stopped(e) => {
                self.recovery_scan = None;
                self.core.status = format!("Looking for unsaved work failed: {e}.");
            }
        }
    }

    /// A small note in the corner while a file operation runs.
    pub(crate) fn io_note(&self, ctx: &egui::Context) {
        let Some(io) = &self.io else {
            return;
        };
        egui::Area::new(egui::Id::new("io-note"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -88.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(io.doing());
                    });
                });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    /// Wait for the file operation in progress and take its answer (tests only: the app
    /// never waits).
    #[cfg(test)]
    pub(crate) fn finish_io(&mut self) {
        let t0 = std::time::Instant::now();
        while self.io.is_some() {
            assert!(
                t0.elapsed().as_secs() < 120,
                "the file operation never ended"
            );
            self.poll_io();
            if self.io.is_some() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
}

/// The Recover dialog's heading for `o`, saying what its newest copy is: unsaved changes, or
/// an older copy from before a save (File > Recover Unsaved Work).
pub(crate) fn offer_heading(o: &recovery::Offer) -> String {
    let name = o.found.name();
    if o.found.copy.superseded {
        format!("Recover an older copy of {name}, from before a save?")
    } else {
        format!("Recover unsaved changes to {name}?")
    }
}

/// Rebuild a shipped Recipe or Scene into `dir`. A copy the student has changed (its graph or
/// project settings differ from a fresh build) is kept beside it as "<slug> (your edits N).tir"
/// instead of being deleted. Returns where the edits were kept, if anywhere. A folder holding a
/// folder another Tír window has open (see [`recovery::in_use_elsewhere`]) is never rebuilt or
/// moved: it is left as it is.
pub fn refresh_shipped(
    dir: &Path,
    build: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<Option<PathBuf>> {
    refresh_shipped_as(dir, None, build)
}

/// [`refresh_shipped`] as session `me`: its own open project and copies are not another
/// window's.
fn refresh_shipped_as(
    dir: &Path,
    me: Option<&recovery::Session>,
    build: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<Option<PathBuf>> {
    use anyhow::Context as _;
    if recovery::in_use_elsewhere(dir, me) {
        return Ok(None);
    }
    let parent = dir.parent().context("project folder has no parent")?;
    std::fs::create_dir_all(parent)?;
    let name = dir
        .file_name()
        .context("project folder has no name")?
        .to_string_lossy();
    let stem = name.trim_end_matches(".tir").to_string();
    let fresh = parent.join(format!(".{stem}.fresh"));
    if fresh.exists() {
        std::fs::remove_dir_all(&fresh)?;
    }
    build(&fresh)?;
    let mut kept = None;
    if dir.exists() {
        let same = |f: &str| std::fs::read(dir.join(f)).ok() == std::fs::read(fresh.join(f)).ok();
        // A copy holding recovery copies has unsaved work in it: it is never thrown away.
        if same("graph.toml") && same("project.toml") && !recovery::has_copies(dir) {
            std::fs::remove_dir_all(dir)?;
        } else {
            let mut n = 1;
            let to = loop {
                let p = parent.join(format!("{stem} (your edits {n}).tir"));
                if !p.exists() {
                    break p;
                }
                n += 1;
            };
            std::fs::rename(dir, &to)?;
            kept = Some(to);
        }
    }
    std::fs::rename(&fresh, dir)?;
    Ok(kept)
}

/// A shipped Recipe, Scene or lesson opened.
pub(crate) struct ShippedOpen {
    pub project: Project,
    /// Where the student's changed copy was kept aside, if it was.
    pub kept: Option<PathBuf>,
    /// Another Tír window has it open: it was opened as it is, not rebuilt.
    pub elsewhere: bool,
}

/// A shipped project opened, or why not.
pub(crate) type Shipped = anyhow::Result<ShippedOpen>;

/// Rebuild the shipped project in `dir` (see [`refresh_shipped`]) and load it, as session
/// `me` (whose own copies do not count as another window's). A changed copy kept aside stays
/// reachable from File > Open Recent and the picker. A folder another window has open is
/// loaded as it is.
fn open_shipped_in(
    dir: PathBuf,
    me: Option<&recovery::Session>,
    build: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> Shipped {
    if recovery::in_use_elsewhere(&dir, me) {
        return Ok(ShippedOpen {
            project: Project::load(&dir)?,
            kept: None,
            elsewhere: true,
        });
    }
    let kept = refresh_shipped_as(&dir, me, build)?;
    if let Some(k) = &kept {
        recent::remember(k);
    }
    Ok(ShippedOpen {
        project: Project::load(&dir)?,
        kept,
        elsewhere: false,
    })
}

fn scene_dir(slug: &str) -> PathBuf {
    tir_home().join("Scenes").join(format!("{slug}.tir"))
}

fn lesson_dir(slug: &str) -> PathBuf {
    tir_home().join("Lessons").join(format!("{slug}.tir"))
}

fn recipe_dir(slug: &str) -> PathBuf {
    tir_home().join("Recipes").join(format!("{slug}.tir"))
}

fn build_scene(slug: &str) -> impl FnOnce(&Path) -> anyhow::Result<()> + '_ {
    move |d| tir_learn::build_scene(slug, d).map(|_| ())
}

fn build_lesson(slug: &str) -> impl FnOnce(&Path) -> anyhow::Result<()> + '_ {
    move |d| tir_learn::build_advanced_lesson(slug, d).map(|_| ())
}

/// Write a Scene into ~/Documents/Tir/Scenes/<slug>.tir and load it.
pub fn open_scene(slug: &str) -> anyhow::Result<Project> {
    open_shipped_in(scene_dir(slug), None, build_scene(slug)).map(|o| o.project)
}

/// Write out and load what `r` opens when it is a shipped Recipe, Scene or Advanced lesson, as
/// session `me`, with the word for it in a failure message; `None` for every other
/// replacement.
pub(crate) fn open_shipped(
    r: &Replace,
    me: Option<&recovery::Session>,
) -> Option<(&'static str, Shipped)> {
    match r {
        Replace::Recipe(slug) => Some(("Recipe", open_recipe_kept(slug, me))),
        Replace::Scene(slug) => Some((
            "Scene",
            open_shipped_in(scene_dir(slug), me, build_scene(slug)),
        )),
        Replace::Lesson(slug) => Some((
            "Lesson",
            open_shipped_in(lesson_dir(slug), me, build_lesson(slug)),
        )),
        _ => None,
    }
}

/// Make `p` the open project and load its lessons for the lessons panel.
pub(crate) fn load_shipped(core: &mut Core, learn: &mut learn::LearnState, p: Project) {
    core.load_project(p);
    learn.reload(&core.project);
}

/// Write an Advanced lesson into ~/Documents/Tir/Lessons/<slug>.tir and load it. The shipped
/// files are compiled in and never written; the student's changed copy is kept as for Scenes.
pub fn open_advanced_lesson(slug: &str) -> anyhow::Result<Project> {
    open_shipped_in(lesson_dir(slug), None, build_lesson(slug)).map(|o| o.project)
}

/// Write a Recipe into ~/Documents/Tir/Recipes/<slug>.tir and load it.
pub fn open_recipe(slug: &str) -> anyhow::Result<Project> {
    open_recipe_kept(slug, None).map(|o| o.project)
}

/// [`open_recipe`] as session `me`, with what happened to the folder.
pub(crate) fn open_recipe_kept(slug: &str, me: Option<&recovery::Session>) -> Shipped {
    open_shipped_in(recipe_dir(slug), me, move |d| {
        tir_learn::build_recipe(slug, d).map(|_| ())
    })
}

/// The notice for a shipped `kind` opened as it is because another window has it open.
pub(crate) fn open_elsewhere_notice(kind: &str) -> String {
    format!(
        "This {kind} is open in another Tír window, so it was opened as it is. Changes saved in \
         one window replace the other's."
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use egui::{ViewportCommand, ViewportEvent, ViewportId, ViewportInfo};

    #[test]
    fn a_dot_in_the_chosen_name_is_kept_when_tir_is_added() {
        let f = |s: &str| super::project_folder(s.into());
        let p = std::path::PathBuf::from;
        assert_eq!(f("work/island"), p("work/island.tir"));
        assert_eq!(f("work/island v1.2"), p("work/island v1.2.tir"));
        assert_eq!(f("work/island.tir"), p("work/island.tir"));
        assert_eq!(f("work/island.TIR"), p("work/island.TIR"));
        assert_eq!(f("work/my.terrain"), p("work/my.terrain.tir"));
    }

    /// The app with a clean untitled project, one test at a time (they share this run's
    /// settings file and Recent list).
    fn app() -> Option<(std::sync::MutexGuard<'static, ()>, TirApp)> {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = crate::test_support::one_at_a_time(&ONE_AT_A_TIME, "project_io::tests::app");
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the save and open wiring test");
            return None;
        };
        app.core.load_project(Project::new("Untitled"));
        app.recovery_offer = None;
        Some((guard, app))
    }

    /// One frame of `handle_close` with the window's close button pressed (or not); the
    /// commands the app sent to the window.
    fn close_frame(app: &mut TirApp, ctx: &egui::Context, pressed: bool) -> Vec<ViewportCommand> {
        let mut input = egui::RawInput::default();
        if pressed {
            input.viewports.insert(
                ViewportId::ROOT,
                ViewportInfo {
                    events: vec![ViewportEvent::Close],
                    ..Default::default()
                },
            );
        }
        let mut out = ctx.run_ui(input, |ui| app.handle_close(&ui.ctx().clone()));
        out.textures_delta.clear();
        out.viewport_output
            .remove(&ViewportId::ROOT)
            .map(|v| v.commands)
            .unwrap_or_default()
    }

    #[test]
    fn closing_with_unsaved_changes_asks_and_save_then_closes() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        // Nothing unsaved: the window closes.
        assert!(!close_frame(&mut app, &ctx, true).contains(&ViewportCommand::CancelClose));
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let cmds = close_frame(&mut app, &ctx, true);
        assert!(cmds.contains(&ViewportCommand::CancelClose), "{cmds:?}");
        assert!(matches!(app.confirm, Some(Pending::Close)));
        // "Save" in the question: saved on a worker, then the window closes.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("mine.tir");
        app.confirm = None;
        app.start_save(dir.clone(), Then::Go(Pending::Close));
        assert!(app.io.is_some(), "the save runs off the UI thread");
        app.finish_io();
        assert!(!app.core.is_dirty());
        assert_eq!(app.core.project.dir.as_deref(), Some(dir.as_path()));
        assert!(dir.join("project.toml").is_file());
        let cmds = close_frame(&mut app, &ctx, false);
        assert!(cmds.contains(&ViewportCommand::Close), "{cmds:?}");
    }

    #[test]
    fn a_failed_save_says_so_and_asks_again() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        // A file where the folder should go: the save cannot write.
        let dir = tmp.path().join("taken.tir");
        std::fs::write(&dir, "not a folder").unwrap();
        app.start_save(dir, Then::Go(Pending::Replace(Replace::Empty)));
        app.finish_io();
        assert!(app.core.is_dirty());
        let n = app.core.notices.get(SAVE_NOTICE).expect("a notice");
        assert!(n.text.starts_with("Save failed"), "{}", n.text);
        assert!(matches!(
            app.confirm,
            Some(Pending::Replace(Replace::Empty))
        ));
    }

    #[test]
    fn a_slider_file_replaced_by_one_save_is_written_by_the_next_too() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let node = app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("mine.tir");
        app.start_save(dir.clone(), Then::Nothing);
        app.finish_io();
        // The slider file is damaged by hand: the project opens without sliders and says why.
        std::fs::write(dir.join("promoted.toml"), "sliders = [[[").unwrap();
        app.core.load_project(Project::load(&dir).unwrap());
        assert!(app.core.project.promoted_error.is_some());
        // A slider is added and saved (the damaged file is replaced), then removed and saved.
        app.core.project.promoted.push(tir_core::Promoted {
            node,
            param: "height".into(),
            label: "Height".into(),
            min: 0.0,
            max: 100.0,
            unit: Default::default(),
            help: String::new(),
            section: None,
        });
        app.start_save(dir.clone(), Then::Nothing);
        app.finish_io();
        assert_eq!(Project::load(&dir).unwrap().promoted.len(), 1);
        assert!(app.core.project.promoted_error.is_none());
        app.core.project.promoted.clear();
        app.start_save(dir.clone(), Then::Nothing);
        app.finish_io();
        assert!(
            Project::load(&dir).unwrap().promoted.is_empty(),
            "the removed slider came back: the second save left the file alone"
        );
    }

    #[test]
    fn save_as_from_a_project_with_an_unreadable_history_keeps_a_history_from_then_on() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first.tir");
        app.start_save(first.clone(), Then::Nothing);
        app.finish_io();
        // A history that cannot be read at all: a folder where the file should be.
        std::fs::remove_file(first.join("history.jsonl")).unwrap();
        std::fs::create_dir(first.join("history.jsonl")).unwrap();
        app.core.load_project(Project::load(&first).unwrap());
        let second = tmp.path().join("second.tir");
        app.start_save(second.clone(), Then::Nothing);
        app.finish_io();
        let before = std::fs::read(second.join("history.jsonl")).unwrap().len();
        app.core.add_node("fractal_noise", [300.0, 0.0]).unwrap();
        app.start_save(second.clone(), Then::Nothing);
        app.finish_io();
        let after = std::fs::read(second.join("history.jsonl")).unwrap().len();
        assert!(after > before, "the new edit is not in the saved history");
    }

    /// A copy of `p` with `description`, written in `dir` by the crashed session `s`.
    fn crash_copy(s: &recovery::Session, p: &Project, dir: Option<&Path>, description: &str) {
        let mut c = p.clone();
        c.meta.description = description.into();
        recovery::write(c, dir, s, 1).unwrap();
    }

    #[test]
    fn unsaved_work_is_offered_back_when_the_project_opens() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("kept.tir");
        let mut p = Project::new("Kept");
        p.save(&dir).unwrap();
        crash_copy(
            &recovery::Session::crashed(),
            &p,
            Some(&dir),
            "the unsaved change",
        );
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        assert_eq!(app.core.project.meta.name, "Kept");
        assert!(app.recovery_offer.is_some(), "offered");
        app.recover();
        assert_eq!(app.core.project.meta.description, "the unsaved change");
        assert_eq!(app.core.project.dir.as_deref(), Some(dir.as_path()));
        assert!(app.core.is_dirty(), "recovered work is unsaved until saved");
        // Saving removes the recovery copy.
        app.save(false);
        app.finish_io();
        assert!(recovery::copies(Some(&dir)).is_empty());
    }

    /// Node `n`'s first output at 32², as bits, after the app's own sync of the holds.
    fn bits_at_32(app: &mut TirApp, n: tir_core::NodeId) -> Vec<u32> {
        app.request_cook();
        let t = tir_core::CookTarget::square(32, app.core.project.meta.extent);
        let tok = tir_core::CancelToken::new();
        let (v, _) = app
            .engine
            .cook(app.core.graph(), n, &t, &tok, None)
            .unwrap();
        v[0].field()
            .unwrap()
            .data
            .iter()
            .map(|x| x.to_bits())
            .collect()
    }

    #[test]
    fn a_recovered_project_keeps_its_saved_frozen_result() {
        use tir_core::{Action, ParamValue, PinRef, Wire};
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("frozen.tir");
        app.preview_res = 64;
        app.core.project.meta.build_res = 48;
        let m = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let t = app.core.add_node("terrace", [400.0, 0.0]).unwrap();
        app.core.apply(Action::Connect {
            wire: Wire {
                from: PinRef { node: m, pin: 0 },
                to: PinRef { node: t, pin: 0 },
            },
        });
        app.core.apply(Action::SetFrozen {
            node: t,
            old: false,
            new: true,
        });
        let held = bits_at_32(&mut app, t);
        app.core.set_param(m, "height", ParamValue::Float(3000.0));
        app.start_save(dir.clone(), Then::Nothing);
        app.finish_io();
        let file = dir.join("frozen").join(format!("{}.bin", t.0));
        let stored = std::fs::read(&file).unwrap();

        // Reopened, edited upstream, then a crash: the copy has the edit but no results.
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        let mut edited = app.core.project.clone();
        edited
            .graph
            .node_mut(m)
            .unwrap()
            .params
            .insert("height".into(), ParamValue::Float(800.0));
        crash_copy(
            &recovery::Session::crashed(),
            &edited,
            Some(&dir),
            "crashed",
        );
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        assert!(app.recovery_offer.is_some(), "offered");
        app.recover();
        assert_eq!(app.core.project.meta.description, "crashed");
        assert_eq!(bits_at_32(&mut app, t), held, "the saved frozen result");
        // Saved, a different preview size too: the stored result is kept as it was, and no
        // size cooked from the project as opened is added to it.
        app.preview_res = 80;
        app.save(false);
        app.finish_io();
        assert!(std::fs::read(&file).unwrap() == stored);
    }

    #[test]
    fn opening_a_folder_that_is_gone_says_so() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let gone = std::env::temp_dir().join("tir-no-such-project.tir");
        app.replace_project(Replace::Path(gone.clone()));
        app.finish_io();
        let n = app.core.notices.get(OPEN_NOTICE).expect("a notice");
        assert!(n.text.contains("no longer there"), "{}", n.text);
        assert_eq!(
            app.core.project.meta.name, "Untitled",
            "the open project stays"
        );
    }

    #[test]
    fn a_recipe_opens_on_the_simple_view_in_learning_only() {
        let tmp = tempfile::tempdir().unwrap();
        let recipe = tir_learn::build_recipe(tir_learn::all_recipes()[0].slug, tmp.path()).unwrap();
        let scene = tir_learn::build_scene("river-gorge", &tmp.path().join("s")).unwrap();
        assert!(!opens_on_graph(Mode::Learning, &recipe));
        assert!(opens_on_graph(Mode::Standard, &recipe));
        assert!(opens_on_graph(Mode::Learning, &scene));
        assert!(opens_on_graph(Mode::Learning, &Project::new("Untitled")));
    }

    /// A saved project with `n` copies from a crashed run after it (descriptions "copy 0",
    /// "copy 1"…, oldest first), open in `app` with the offer showing.
    fn opened_with_copies(app: &mut TirApp, tmp: &Path, n: usize) -> PathBuf {
        let dir = tmp.join("kept.tir");
        let mut p = Project::new("Kept");
        p.save(&dir).unwrap();
        let crashed = recovery::Session::crashed();
        for i in 0..n {
            crash_copy(&crashed, &p, Some(&dir), &format!("copy {i}"));
        }
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        assert!(app.recovery_offer.is_some(), "offered on open");
        dir
    }

    /// One frame of the recovery question with `events`.
    fn recovery_frame(app: &mut TirApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| app.recovery_modal(&ui.ctx().clone()),
        );
        out.textures_delta.clear();
    }

    fn esc() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    fn descriptions(dir: &Path) -> Vec<String> {
        recovery::copies(Some(dir))
            .iter()
            .map(|c| Project::load(&c.path).unwrap().meta.description)
            .collect()
    }

    /// Everything offered, newest first.
    fn offered(o: &recovery::Offer) -> Vec<String> {
        std::iter::once(o.found.project.meta.description.clone())
            .chain(
                o.older
                    .iter()
                    .map(|c| Project::load(&c.path).unwrap().meta.description),
            )
            .collect()
    }

    /// Reviewer's probe: put the offer off (Esc), edit, let an autosave run, close with
    /// nothing unsaved, open again. The original copy is still offered: putting off removes or
    /// overwrites nothing, and this run's own copy is not offered back to it.
    #[test]
    fn putting_the_offer_off_keeps_every_copy_through_autosave_and_a_clean_close() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = opened_with_copies(&mut app, tmp.path(), 1);
        let ctx = egui::Context::default();
        for events in [vec![], vec![esc()], vec![]] {
            recovery_frame(&mut app, &ctx, events);
        }
        assert!(app.recovery_offer.is_none(), "the question is put away");
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        app.now = 1.0e6;
        app.tick_autosave();
        assert_eq!(app.autosave.wait(), None);
        app.core.mark_saved();
        let mut input = egui::RawInput::default();
        input.viewports.insert(
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                events: vec![egui::ViewportEvent::Close],
                ..Default::default()
            },
        );
        let mut out = ctx.run_ui(input, |ui| app.handle_close(&ui.ctx().clone()));
        out.textures_delta.clear();
        app.finish_cleanup(crate::app::EXIT_CLEANUP);
        let again = recovery::find(&[Some(&dir)], &app.session).expect("offered again");
        assert_eq!(
            offered(&again),
            ["copy 0"],
            "this run's own copy is its own"
        );
        assert_eq!(
            descriptions(&dir).len(),
            2,
            "the original and the new autosave"
        );
        // The next run sees both.
        app.session.end();
        let next = recovery::Session::start();
        let all = offered(&recovery::find(&[Some(&dir)], &next).unwrap());
        assert_eq!(all.len(), 2, "{all:?}");
    }

    /// Reviewer's probe: Later, then edit and save: the save deleted the crash copy that was
    /// put off. It deletes only this run's own copies; the crash copy is offered again.
    #[test]
    fn later_then_save_keeps_the_put_off_crash_copy() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = opened_with_copies(&mut app, tmp.path(), 1);
        app.put_off_recovery();
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        app.now = 1.0e6;
        app.tick_autosave();
        assert_eq!(app.autosave.wait(), None);
        assert_eq!(descriptions(&dir).len(), 2, "the crash copy and this run's");
        app.save(false);
        app.finish_io();
        assert!(!app.core.is_dirty());
        assert_eq!(
            descriptions(&dir),
            ["copy 0"],
            "only this run's own copy went"
        );
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        let o = app.recovery_offer.as_ref().expect("offered again");
        assert_eq!(o.found.project.meta.description, "copy 0");
    }

    /// Discard on "unsaved changes?" deletes this run's own copies of the project, never a
    /// copy from elsewhere.
    #[test]
    fn discarding_unsaved_changes_deletes_only_this_runs_copies() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = opened_with_copies(&mut app, tmp.path(), 1);
        app.put_off_recovery();
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        app.now = 1.0e6;
        app.tick_autosave();
        assert_eq!(app.autosave.wait(), None);
        app.leave_project(app.now, true);
        app.finish_cleanup(crate::app::EXIT_CLEANUP);
        assert_eq!(descriptions(&dir), ["copy 0"]);
    }

    /// Recover opens the picked copy (here an older one) as unsaved changes; the copies stay
    /// until that work is saved, and the save removes it and the older ones of its run (a
    /// newer one stays, still offered).
    #[test]
    fn recovered_copies_go_only_once_the_work_is_saved() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = opened_with_copies(&mut app, tmp.path(), 3);
        assert_eq!(app.recovery_offer.as_ref().unwrap().older.len(), 2);
        app.recovery_pick = 1;
        app.recover();
        assert_eq!(
            app.core.project.meta.description, "copy 1",
            "the picked copy"
        );
        assert!(app.core.is_dirty());
        app.finish_cleanup(crate::app::EXIT_CLEANUP);
        assert_eq!(
            descriptions(&dir).len(),
            3,
            "nothing removed before the save"
        );
        app.save(false);
        app.finish_io();
        assert_eq!(
            descriptions(&dir),
            ["copy 2"],
            "saved: the recovered copy and older go"
        );
    }

    /// Discard asks again; only "Delete the copies" deletes, and only the picked copy and
    /// older ones.
    #[test]
    fn discard_deletes_only_after_a_second_yes() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = opened_with_copies(&mut app, tmp.path(), 3);
        app.recovery_pick = 1;
        let ctx = egui::Context::default();
        // Discard… asks; Back (here: Esc) keeps everything.
        recovery_frame(&mut app, &ctx, vec![]);
        app.confirm_discard = true;
        recovery_frame(&mut app, &ctx, vec![esc()]);
        app.finish_cleanup(crate::app::EXIT_CLEANUP);
        assert!(!app.confirm_discard && app.recovery_offer.is_some());
        assert_eq!(
            descriptions(&dir).len(),
            3,
            "nothing deleted without the second yes"
        );
        app.confirm_discard = true;
        app.discard_recovery();
        app.finish_cleanup(crate::app::EXIT_CLEANUP);
        assert_eq!(
            descriptions(&dir),
            ["copy 2"],
            "the picked copy and older are gone"
        );
    }

    /// A copy that cannot be read is skipped with a notice, and the next newest offered.
    #[test]
    fn an_unreadable_copy_is_skipped_with_a_notice() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("kept.tir");
        let mut p = Project::new("Kept");
        p.save(&dir).unwrap();
        let crashed = recovery::Session::crashed();
        crash_copy(&crashed, &p, Some(&dir), "readable");
        let bad = recovery::write(p.clone(), Some(&dir), &crashed, 2).unwrap();
        std::fs::write(bad.join("graph.toml"), "nodes = [oops").unwrap();
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        let offer = app.recovery_offer.as_ref().expect("offered");
        assert_eq!(offer.found.project.meta.description, "readable");
        assert!(app.core.notices.get(RECOVERY_NOTICE).is_some());
    }

    /// At exit the app waits (a little) for a worker tidying copies, so it is done when the
    /// process ends even while an autosave was still being written.
    #[test]
    fn closing_waits_for_the_recovery_tidying() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p.tir");
        let p = Project::new("P");
        p.clone().save(&dir).unwrap();
        let me = app.session.clone();
        recovery::write(p.clone(), Some(&dir), &me, 1).unwrap();
        let (d, m) = (dir.clone(), me.clone());
        let slow = Job::spawn("t-autosave", move |_| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            recovery::write(p, Some(&d), &m, 2)
        });
        let d = dir.clone();
        let h = recovery::later(Some(slow), move || {
            let _ = recovery::remove_own(Some(&d), &me);
        });
        app.keep_cleanup(h);
        app.finish_cleanup(crate::app::EXIT_CLEANUP);
        assert!(
            recovery::copies(Some(&dir)).is_empty(),
            "done before the app exits"
        );
    }

    /// A shipped Recipe folder holding recovery copies is never deleted when it is built again;
    /// one with an empty recovery folder is (reviewer's probe: it was moved aside).
    #[test]
    fn a_shipped_folder_with_recovery_copies_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("rolling-hills.tir");
        let build = |d: &Path| tir_learn::build_recipe("rolling-hills", d).map(|_| ());
        refresh_shipped(&dir, build).unwrap();
        std::fs::create_dir_all(dir.join(recovery::COPIES_DIR)).unwrap();
        assert_eq!(
            refresh_shipped(&dir, build).unwrap(),
            None,
            "an empty recovery folder is no unsaved work"
        );
        let p = Project::load(&dir).unwrap();
        recovery::write(p, Some(&dir), &recovery::Session::crashed(), 1).unwrap();
        let kept = refresh_shipped(&dir, build).unwrap().expect("kept aside");
        assert_eq!(
            recovery::copies(Some(&kept)).len(),
            1,
            "the copy is kept with it"
        );
    }

    /// Reviewer's probe: after a crash in a shipped Recipe, choosing it again in the picker
    /// moved its folder aside and offered nothing. The copy is offered from where it was kept.
    #[test]
    fn a_crash_in_a_shipped_recipe_is_offered_after_choosing_it_again() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let slug = tir_learn::all_recipes().last().unwrap().slug;
        app.replace_project(Replace::Recipe(slug.into()));
        app.finish_io();
        let dir = app.core.project.dir.clone().expect("written out");
        app.recovery_offer = None;
        let p = app.core.project.clone();
        crash_copy(
            &recovery::Session::crashed(),
            &p,
            Some(&dir),
            "crashed here",
        );
        app.replace_project(Replace::Recipe(slug.into()));
        app.finish_io();
        assert_eq!(
            app.core.project.dir.as_deref(),
            Some(dir.as_path()),
            "fresh"
        );
        let o = app.recovery_offer.as_ref().expect("offered");
        assert_eq!(o.found.project.meta.description, "crashed here");
        let kept = o.found.copy.belongs.clone().expect("the kept folder");
        assert_ne!(kept, dir, "from the folder kept aside");
        assert_eq!(o.found.project.dir.as_deref(), Some(kept.as_path()));
        app.confirm_discard = true;
        app.discard_recovery();
        app.finish_cleanup(crate::app::EXIT_CLEANUP);
        assert!(recovery::copies(Some(&kept)).is_empty());
        let _ = std::fs::remove_dir_all(&kept);
        app.recent = recent::forget(&kept);
    }

    /// Every copy offered, as (folder it belongs to, description), newest first.
    fn offered_from(o: &recovery::Offer) -> Vec<(Option<PathBuf>, String)> {
        std::iter::once(&o.found.copy)
            .chain(&o.older)
            .map(|c| {
                (
                    c.belongs.clone(),
                    Project::load(&c.path).unwrap().meta.description,
                )
            })
            .collect()
    }

    /// Opening a project offers only its own copies from elsewhere; untitled ones wait for the
    /// next launch or File > Recover Unsaved Work.
    #[test]
    fn opening_a_project_offers_only_its_own_copies() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("kept.tir");
        let mut p = Project::new("Kept");
        p.save(&dir).unwrap();
        let crashed = recovery::Session::crashed();
        crash_copy(&crashed, &p, None, "untitled crash");
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        assert!(app.recovery_offer.is_none(), "nothing of this project's");
        crash_copy(&crashed, &p, Some(&dir), "project crash");
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        let o = app.recovery_offer.as_ref().expect("offered");
        assert_eq!(
            offered_from(o),
            [(Some(dir.clone()), "project crash".to_string())]
        );
        let c = recovery::copies(None)
            .into_iter()
            .find(|c| c.session == crashed.id())
            .unwrap();
        recovery::remove_with_older(&c).unwrap();
    }

    /// File > Recover Unsaved Work finds copies from elsewhere in the recent projects and the
    /// untitled ones, whatever is open, and offers them; Recover never replaces unsaved changes.
    #[test]
    fn recover_unsaved_work_finds_copies_in_recent_projects_and_untitled() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("elsewhere.tir");
        let mut p = Project::new("Elsewhere");
        p.save(&dir).unwrap();
        let crashed = recovery::Session::crashed();
        crash_copy(&crashed, &p, Some(&dir), "in a recent project");
        crash_copy(&crashed, &p, None, "untitled");
        app.recent = vec![dir.clone()];
        app.scan_for_recovery();
        let t0 = std::time::Instant::now();
        while app.recovery_scan.is_some() {
            assert!(t0.elapsed().as_secs() < 60, "the scan never ended");
            app.poll_recovery_scan();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let o = app.recovery_offer.as_ref().expect("offered");
        let all = offered_from(o);
        for want in [
            (Some(dir.clone()), "in a recent project".to_string()),
            (None, "untitled".to_string()),
        ] {
            assert!(all.contains(&want), "{want:?} in {all:?}");
        }
        // With unsaved changes open, Recover refuses rather than replace them.
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let before = app.core.project.graph.clone();
        app.recover();
        assert_eq!(app.core.project.graph, before, "the unsaved changes stay");
        assert!(app.recovery_offer.is_some(), "still offered");
        app.core.mark_saved();
        for d in [Some(dir.as_path()), None] {
            let c = recovery::copies(d)
                .into_iter()
                .find(|c| c.session == crashed.id())
                .unwrap();
            recovery::remove_with_older(&c).unwrap();
        }
    }

    /// A shipped folder holding a copy of a running session (another window has it open with
    /// unsaved changes) is never rebuilt or moved aside.
    #[test]
    fn a_shipped_folder_open_in_another_window_is_left_as_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("rolling-hills.tir");
        let build = |d: &Path| tir_learn::build_recipe("rolling-hills", d).map(|_| ());
        refresh_shipped(&dir, build).unwrap();
        let mut p = Project::load(&dir).unwrap();
        p.meta.description = "saved in the other window".into();
        p.clone().save(&dir).unwrap();
        let other = recovery::Session::start();
        let copy = recovery::write(p, Some(&dir), &other, 1).unwrap();
        assert_eq!(
            refresh_shipped(&dir, build).unwrap(),
            None,
            "not moved aside"
        );
        assert!(copy.is_dir(), "the other window's copy is where it was");
        assert_eq!(
            Project::load(&dir).unwrap().meta.description,
            "saved in the other window",
            "not rebuilt"
        );
    }

    /// Choosing a Recipe another window has open opens its folder as it is, and says so.
    #[test]
    fn choosing_a_recipe_open_in_another_window_opens_it_as_it_is() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let slug = tir_learn::all_recipes().last().unwrap().slug;
        app.replace_project(Replace::Recipe(slug.into()));
        app.finish_io();
        let dir = app.core.project.dir.clone().expect("written out");
        let mut p = app.core.project.clone();
        p.meta.description = "changed in the other window".into();
        p.clone().save(&dir).unwrap();
        let other = recovery::Session::start();
        recovery::write(p, Some(&dir), &other, 1).unwrap();
        app.replace_project(Replace::Recipe(slug.into()));
        app.finish_io();
        assert_eq!(app.core.project.dir.as_deref(), Some(dir.as_path()));
        assert_eq!(
            app.core.project.meta.description, "changed in the other window",
            "opened as it is"
        );
        let n = app.core.notices.get(OPEN_NOTICE).expect("a notice");
        assert!(
            n.text
                .starts_with("This Recipe is open in another Tír window"),
            "{}",
            n.text
        );
        assert!(
            app.recovery_offer.is_none(),
            "a live window's copy is not offered"
        );
        other.end();
        let c = recovery::copies(Some(&dir)).remove(0);
        recovery::remove_with_older(&c).unwrap();
        // Rebuilt fresh next time (the changed copy kept aside).
        app.replace_project(Replace::Recipe(slug.into()));
        app.finish_io();
        let kept = std::fs::read_dir(dir.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|k| k.to_string_lossy().contains("your edits"))
            .collect::<Vec<_>>();
        for k in kept {
            let _ = std::fs::remove_dir_all(&k);
            app.recent = recent::forget(&k);
        }
    }

    /// A shipped folder another window has open (no unsaved changes, so no copies) is never
    /// rebuilt or moved aside, and choosing it opens it as it is, with the notice.
    #[test]
    fn a_recipe_another_window_has_open_without_copies_is_opened_as_it_is() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let slug = tir_learn::all_recipes().last().unwrap().slug;
        app.replace_project(Replace::Recipe(slug.into()));
        app.finish_io();
        let dir = app.core.project.dir.clone().expect("written out");
        let mut p = app.core.project.clone();
        p.meta.description = "saved in the other window".into();
        p.save(&dir).unwrap();
        let other = recovery::Session::start();
        other.note_open(Some(&dir));
        let build = |d: &Path| tir_learn::build_recipe(slug, d).map(|_| ());
        assert_eq!(
            refresh_shipped(&dir, build).unwrap(),
            None,
            "not moved aside"
        );
        app.replace_project(Replace::Recipe(slug.into()));
        app.finish_io();
        assert_eq!(
            app.core.project.meta.description, "saved in the other window",
            "opened as it is"
        );
        let n = app.core.notices.get(OPEN_NOTICE).expect("a notice");
        assert!(
            n.text
                .starts_with("This Recipe is open in another Tír window"),
            "{}",
            n.text
        );
        other.end();
        // This window having it open is not another window: chosen again, it is rebuilt and
        // the changed copy kept aside.
        app.replace_project(Replace::Recipe(slug.into()));
        app.finish_io();
        assert_ne!(
            app.core.project.meta.description, "saved in the other window",
            "rebuilt"
        );
        let kept: Vec<PathBuf> = std::fs::read_dir(dir.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|k| k.to_string_lossy().contains("your edits"))
            .collect();
        assert!(!kept.is_empty(), "kept aside");
        for k in kept {
            let _ = std::fs::remove_dir_all(&k);
            app.recent = recent::forget(&k);
        }
    }

    /// The open project is recorded for other windows on open and on save as.
    #[test]
    fn the_open_project_is_recorded_on_open_and_save_as() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("first.tir");
        Project::new("First").save(&dir).unwrap();
        let other = recovery::Session::start();
        app.replace_project(Replace::Path(dir.clone()));
        app.finish_io();
        assert!(
            recovery::in_use_elsewhere(&dir, Some(&other)),
            "recorded on open"
        );
        let moved = tmp.path().join("second.tir");
        app.start_save(moved.clone(), Then::Nothing);
        app.finish_io();
        assert!(
            recovery::in_use_elsewhere(&moved, Some(&other)),
            "recorded on save as"
        );
        assert!(
            !recovery::in_use_elsewhere(&dir, Some(&other)),
            "no longer open"
        );
        app.replace_project(Replace::Empty);
        assert!(
            !recovery::in_use_elsewhere(&moved, Some(&other)),
            "a new project"
        );
    }

    /// Review: Replay stopped autosave, though it never touches the project: unsaved changes
    /// were not copied while it was on. And an idle window is told when to wake for the copy.
    #[test]
    fn unsaved_changes_are_copied_during_replay_too() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        app.core.replay = Some(crate::ReplayState {
            pos: 0,
            playing: false,
            speed: 1.0,
            last_tick: 0.0,
            graph: tir_core::Graph::new(),
        });
        app.now = 1.0e6;
        assert!(
            app.tick_autosave().is_some(),
            "a copy being written needs frames"
        );
        assert_eq!(app.autosave.wait(), None);
        assert!(
            recovery::copies(None)
                .iter()
                .any(|c| c.session == app.session.id()),
            "copied during Replay"
        );
        assert_eq!(app.tick_autosave(), None, "written: nothing due");
        app.core.replay = None;
        recovery::remove_own(None, &app.session).unwrap();
    }

    /// A recovered "Start from this" copy gets its staging folder back (its lessons and
    /// assets, copied in by the first save).
    #[test]
    fn a_recovered_start_from_this_copy_gets_its_staging_folder_back() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let crashed = recovery::Session::crashed();
        let staging = presets::new_staging(&crashed).unwrap();
        let mut p = Project::new("Untitled");
        p.meta.description = "started from a Recipe".into();
        recovery::write_staged(p, None, &crashed, 1, Some(&staging)).unwrap();
        app.offer_recovery(recovery::find(&[None], &app.session));
        let o = app.recovery_offer.as_ref().expect("offered");
        assert_eq!(o.found.copy.staging.as_deref(), Some(staging.as_path()));
        app.recover();
        assert_eq!(app.core.project.meta.description, "started from a Recipe");
        assert_eq!(
            app.presets.staging_dir(app.core.load_count).as_deref(),
            Some(staging.as_path()),
            "its first save copies the lessons from there"
        );
    }
}
