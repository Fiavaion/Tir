//! Saving, opening and replacing the project, and closing the window.
//!
//! The file dialogs and every read and write of a project folder run on workers ([`Job`]); the
//! app shows "Saving…" or "Opening…" and takes the answer on a later frame. Unsaved changes
//! are asked about (Save, Discard, Cancel) before the project is replaced or the window
//! closes, and are kept in a recovery copy meanwhile (see [`crate::recovery`]).

use crate::jobs::{self, Job, Poll};
use crate::notices::Level;
use crate::{Core, Mode, TirApp, learn, presets, recent, recovery, tir_home};
use std::path::{Path, PathBuf};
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
}

/// What a finished save reports back.
pub(crate) struct Saved {
    format: u32,
    had_materials: bool,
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
) -> Result<Saved, String> {
    if let Some(a) = autosave {
        let _ = a.join();
    }
    let old = snapshot.dir.clone();
    snapshot.save(&dir).map_err(|e| format!("{e:#}"))?;
    let mut warnings = vec![];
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
        warnings,
    })
}

/// Read what `r` opens, with the unsaved work from elsewhere that session `me` offers for it;
/// runs on a worker.
fn open_job(r: Replace, staging: Option<PathBuf>, me: &recovery::Session) -> Opened {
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
            let to = staging.clone().unwrap_or_default();
            match presets::start_from(source, &to) {
                Ok(p) => (Ok(p), false, None),
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&to);
                    (
                        Err(format!("Could not start a new copy: {e:#}")),
                        false,
                        None,
                    )
                }
            }
        }
        _ => match open_shipped(&r) {
            Some((_, Ok((p, kept)))) => (Ok(p), false, kept),
            Some((kind, Err(e))) => (Err(format!("{kind} failed: {e:#}")), false, None),
            None => (Err("Nothing to open.".into()), false, None),
        },
    };
    // A copy made from a preset is new: it has no unsaved work of its own yet. A shipped
    // Recipe, Scene or lesson whose folder held copies was kept aside with them: they are
    // offered from there.
    let found = match (&r, &result) {
        (Replace::Start(_), _) => None,
        (_, Ok(p)) => recovery::find(&[kept.as_deref(), p.dir.as_deref(), None], me),
        _ => None,
    };
    Opened {
        r,
        result,
        gone,
        staging,
        found,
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
    pub(crate) fn start_save(&mut self, mut dir: PathBuf, then: Then) {
        if dir.extension().is_none_or(|e| e != "tir") {
            dir.set_extension("tir");
        }
        let snapshot = self.core.project.clone();
        let staging = self.presets.staging_dir(self.core.load_count);
        let autosave = self.autosave.take_running();
        let (me, recovered) = (self.session.clone(), self.recovered.clone());
        let d = dir.clone();
        self.io = Some(Io::Saving {
            job: Job::spawn("tir-save", move |_| {
                save_job(snapshot, d, staging, autosave, &me, recovered)
            }),
            dir,
            edits: self.core.begin_save(),
            then,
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
            Replace::Start(_) => {
                self.presets.starts += 1;
                let staging =
                    presets::staging_root().join(format!("copy-{}.tir", self.presets.starts));
                self.start_open(r, Some(staging));
            }
            r => self.start_open(r, None),
        }
    }

    fn start_open(&mut self, r: Replace, staging: Option<PathBuf>) {
        let me = self.session.clone();
        self.io = Some(Io::Opening(Job::spawn("tir-open", move |_| {
            open_job(r, staging, &me)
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
            } => match job.poll() {
                Poll::Pending => {
                    self.io = Some(Io::Saving {
                        job,
                        dir,
                        edits,
                        then,
                    })
                }
                Poll::Done(Ok(saved)) => self.saved(dir, edits, saved, then),
                Poll::Done(Err(e)) | Poll::Stopped(e) => {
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
                Poll::Done(Some(d)) => self.start_open(Replace::Path(d), None),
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
                     File \u{25b8} Save as My Preset.",
                    crate::platform::CMD
                );
            }
            _ => load_shipped(&mut self.core, &mut self.learn, p),
        }
        self.show_graph = opens_on_graph(self.core.mode, &self.core.project);
        self.reveal_started = None;
        self.apply_project_view();
        self.remember_open_project();
        self.offer_recovery(found);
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
            self.confirm = None;
            // A cancelled folder dialog or a failed save asks again.
            self.save_then(false, Then::Go(pending));
        } else if discard {
            self.confirm = None;
            self.leave_project(self.now, true);
            self.go(pending);
        } else if cancel {
            self.confirm = None;
        }
    }

    /// "Recover unsaved changes?" for unsaved work from elsewhere (see [`crate::recovery`]):
    /// the newest offered, an older one can be picked. Recover, Discard (asked again), or put
    /// off (Esc, Later): nothing is removed then.
    pub(crate) fn recovery_modal(&mut self, ctx: &egui::Context) {
        let Some(offer) = &self.recovery_offer else {
            return;
        };
        let name = offer.found.name();
        let picks: Vec<String> = std::iter::once(&offer.found.copy)
            .chain(&offer.older)
            .map(|c| recovery::age(c.written))
            .collect();
        let mut pick = self.recovery_pick.min(picks.len() - 1);
        let confirming = self.confirm_discard;
        let older = offer.older.len();
        // Discard takes the picked copy and the older ones of the same run with it.
        let goes_with = offer.copy(pick).map_or(0, |p| {
            offer
                .older
                .iter()
                .filter(|c| c.belongs == p.belongs && c.session == p.session && c.seq < p.seq)
                .count()
        });
        let (mut recover, mut discard, mut later, mut back) = (false, false, false, false);
        let modal = egui::Modal::new(egui::Id::new("recover-changes")).show(ctx, |ui| {
            ui.set_width(420.0);
            if confirming {
                ui.heading("Delete these copies?");
                ui.label(format!(
                    "The copy from {} and the {} older one(s) kept with it will be deleted, \
                     and the unsaved changes in them are lost. This cannot be undone.",
                    picks[pick], goes_with
                ));
                ui.horizontal(|ui| {
                    discard = ui.button("Delete the copies").clicked();
                    back = ui.button("Back").clicked();
                });
                return;
            }
            ui.heading(format!("Recover unsaved changes to {name}?"));
            ui.label(match older {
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
        load_shipped(&mut self.core, &mut self.learn, p);
        self.recovered = Some(found.copy);
        self.core.mark_changed();
        self.show_graph = opens_on_graph(self.core.mode, &self.core.project);
        self.apply_project_view();
        self.core.status = if untitled {
            "Recovered the untitled project. Save it to keep it.".into()
        } else {
            "Recovered your unsaved changes. Save to keep them.".into()
        };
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

/// Rebuild a shipped Recipe or Scene into `dir`. A copy the student has changed (its graph or
/// project settings differ from a fresh build) is kept beside it as "<slug> (your edits N).tir"
/// instead of being deleted. Returns where the edits were kept, if anywhere.
pub fn refresh_shipped(
    dir: &Path,
    build: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<Option<PathBuf>> {
    use anyhow::Context as _;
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

/// Rebuild the shipped project in `dir` (see [`refresh_shipped`]) and load it; with where the
/// student's changed copy was kept aside, if it was. That copy stays reachable from File >
/// Open Recent and the picker.
fn open_shipped_in(
    dir: PathBuf,
    build: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<(Project, Option<PathBuf>)> {
    let kept = refresh_shipped(&dir, build)?;
    if let Some(k) = &kept {
        recent::remember(k);
    }
    Ok((Project::load(&dir)?, kept))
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

/// Write a Scene into ~/Documents/Tir/Scenes/<slug>.tir and load it.
pub fn open_scene(slug: &str) -> anyhow::Result<Project> {
    open_shipped_in(scene_dir(slug), |d| {
        tir_learn::build_scene(slug, d).map(|_| ())
    })
    .map(|(p, _)| p)
}

/// A shipped project loaded, with where the student's changed copy was kept aside, if it was.
pub(crate) type Shipped = anyhow::Result<(Project, Option<PathBuf>)>;

/// Write out and load what `r` opens when it is a shipped Recipe, Scene or Advanced lesson,
/// with the word for it in a failure message and where the student's changed copy was kept
/// aside; `None` for every other replacement.
pub(crate) fn open_shipped(r: &Replace) -> Option<(&'static str, Shipped)> {
    match r {
        Replace::Recipe(slug) => Some(("Recipe", open_recipe_kept(slug))),
        Replace::Scene(slug) => Some((
            "Scene",
            open_shipped_in(scene_dir(slug), |d| {
                tir_learn::build_scene(slug, d).map(|_| ())
            }),
        )),
        Replace::Lesson(slug) => Some((
            "Lesson",
            open_shipped_in(lesson_dir(slug), |d| {
                tir_learn::build_advanced_lesson(slug, d).map(|_| ())
            }),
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
    open_shipped_in(lesson_dir(slug), |d| {
        tir_learn::build_advanced_lesson(slug, d).map(|_| ())
    })
    .map(|(p, _)| p)
}

/// Write a Recipe into ~/Documents/Tir/Recipes/<slug>.tir and load it.
pub fn open_recipe(slug: &str) -> anyhow::Result<Project> {
    open_recipe_kept(slug).map(|(p, _)| p)
}

/// [`open_recipe`], with where the student's changed copy was kept aside, if it was.
pub(crate) fn open_recipe_kept(slug: &str) -> Shipped {
    open_shipped_in(recipe_dir(slug), |d| {
        tir_learn::build_recipe(slug, d).map(|_| ())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{ViewportCommand, ViewportEvent, ViewportId, ViewportInfo};

    /// The app with a clean untitled project, one test at a time (they share this run's
    /// settings file and Recent list).
    fn app() -> Option<(std::sync::MutexGuard<'static, ()>, TirApp)> {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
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
}
