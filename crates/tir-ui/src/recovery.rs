//! Autosave and recovery: while a project has unsaved changes, a copy is written every
//! [`AUTOSAVE_SECONDS`] on a worker, into the project's own folder (`.tir-autosave/`), or for
//! an untitled project into the Tír folder (`Recovery/Untitled.tir`). Saving or discarding
//! the changes removes it. When a project opens and its copy is newer than its own files
//! (Tír or the computer stopped before a save), the app offers to recover it.

use crate::jobs::{Job, Poll};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tir_project::Project;

/// How often unsaved changes are written to the recovery copy.
pub(crate) const AUTOSAVE_SECONDS: f64 = 60.0;

/// The recovery folder's name inside a project folder.
pub(crate) const AUTOSAVE_DIR: &str = ".tir-autosave";

/// Where a recovery copy goes when its offer was put off ("ask me later"): set aside, so new
/// autosaves never overwrite it and a clean close never removes it, until the student
/// recovers or discards it.
pub(crate) const DEFERRED_DIR: &str = ".tir-autosave-deferred";

/// Where the put-off recovery copy of the project in `dir` (`None`: untitled) is kept.
pub(crate) fn deferred_dir(dir: Option<&Path>) -> PathBuf {
    match dir {
        Some(d) => d.join(DEFERRED_DIR),
        None => crate::tir_home()
            .join("Recovery")
            .join("Untitled-deferred.tir"),
    }
}

/// Where the recovery copy of the project in `dir` (`None`: untitled) is kept.
pub(crate) fn recovery_dir(dir: Option<&Path>) -> PathBuf {
    match dir {
        Some(d) => d.join(AUTOSAVE_DIR),
        None => crate::tir_home().join("Recovery").join("Untitled.tir"),
    }
}

/// Write `project` (a copy of the open one, whose folder is `dir`) as its recovery copy.
pub(crate) fn write(mut project: Project, dir: Option<&Path>) -> anyhow::Result<()> {
    let to = recovery_dir(dir);
    // Only the project's own files: its lessons, assets and textures stay where they are.
    project.materials_error = None;
    project.save(&to)?;
    Ok(())
}

/// Remove the recovery copy of the project in `dir`, if there is one (a put-off copy stays).
pub(crate) fn clear(dir: Option<&Path>) -> std::io::Result<()> {
    remove(&recovery_dir(dir))
}

fn remove(folder: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Do `work` on a worker after `running` (a copy still being written, if any) is done, so
/// the copy cannot land afterwards; the UI never waits for the disk. The worker's handle, to
/// wait for at exit.
fn after_autosave(
    running: Option<Job<anyhow::Result<()>>>,
    work: impl FnOnce() + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("tir-recovery".into())
        .spawn(move || {
            if let Some(j) = running {
                let _ = j.join();
            }
            work();
        })
        .ok()
}

/// Remove the recovery copy of the project in `dir` on a worker (see [`after_autosave`]).
pub(crate) fn clear_later(
    dir: Option<PathBuf>,
    running: Option<Job<anyhow::Result<()>>>,
) -> Option<std::thread::JoinHandle<()>> {
    after_autosave(running, move || {
        let _ = clear(dir.as_deref());
    })
}

/// Remove the copy `found` was read from on a worker: it was recovered or discarded.
pub(crate) fn settle_later(
    found: &Found,
    running: Option<Job<anyhow::Result<()>>>,
) -> Option<std::thread::JoinHandle<()>> {
    let source = found.source.clone();
    after_autosave(running, move || {
        let _ = remove(&source);
    })
}

/// "Ask me later" on `found`: set its copy aside on a worker (see [`DEFERRED_DIR`]), so it is
/// offered again on the next open and nothing overwrites or removes it meanwhile.
pub(crate) fn defer_later(
    found: &Found,
    running: Option<Job<anyhow::Result<()>>>,
) -> Option<std::thread::JoinHandle<()>> {
    let (source, aside) = (found.source.clone(), deferred_dir(found.belongs.as_deref()));
    after_autosave(running, move || {
        if source != aside {
            if let Some(parent) = aside.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = remove(&aside);
            let _ = std::fs::rename(&source, &aside);
        }
    })
}

/// Unsaved work found for a project when it opened.
pub(crate) struct Found {
    /// The recovered project, already pointed at the folder it belongs to.
    pub project: Project,
    /// When the copy was written.
    pub written: SystemTime,
    /// The folder of the project the copy belongs to (`None`: the untitled copy).
    pub belongs: Option<PathBuf>,
    /// The folder the copy was read from (the recovery copy, or one put off before), which
    /// Recover and "Discard them" remove and "ask me later" sets aside.
    pub source: PathBuf,
}

impl Found {
    /// The project's name as the offer says it.
    pub(crate) fn name(&self) -> String {
        match &self.belongs {
            Some(_) => self.project.meta.name.clone(),
            None => "an untitled project".into(),
        }
    }
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// The recovery copy of the project in `dir` (`None`: untitled), loaded and pointed back at
/// `dir`: one put off before (always offered again), else one newer than the project's own
/// files.
pub(crate) fn find(dir: Option<&Path>) -> Option<Found> {
    let aside = deferred_dir(dir);
    if let Some(written) = modified(&aside.join("project.toml")) {
        return load_found(dir, aside, written);
    }
    let from = recovery_dir(dir);
    let written = modified(&from.join("project.toml"))?;
    if let Some(d) = dir
        && modified(&d.join("project.toml")).is_some_and(|saved| saved >= written)
    {
        return None;
    }
    load_found(dir, from, written)
}

fn load_found(dir: Option<&Path>, from: PathBuf, written: SystemTime) -> Option<Found> {
    let mut project = Project::load(&from).ok()?;
    project.dir = dir.map(Path::to_path_buf);
    match dir {
        // What the project's own files could not give stays as it was: a broken
        // materials.toml or promoted.toml is kept by the next save, and the damaged
        // originals it keeps are still written beside them.
        Some(d) => {
            if let Ok(own) = Project::load(d) {
                project.materials_error = own.materials_error;
                project.promoted_error = own.promoted_error;
                project.keep = own.keep;
                project.load_warnings = own.load_warnings;
            }
        }
        None => project.meta.name = "Untitled".into(),
    }
    Some(Found {
        project,
        written,
        belongs: dir.map(Path::to_path_buf),
        source: from,
    })
}

/// "3 minutes ago" for a recovery copy written at `t`.
pub(crate) fn age(t: SystemTime) -> String {
    let s = SystemTime::now()
        .duration_since(t)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    match s {
        0..60 => "less than a minute ago".into(),
        60..120 => "a minute ago".into(),
        120..7200 => format!("{} minutes ago", s / 60),
        7200..172800 => format!("{} hours ago", s / 3600),
        _ => format!("{} days ago", s / 86400),
    }
}

/// The app's autosave clock and the copy being written.
#[derive(Default)]
pub(crate) struct Autosave {
    job: Option<Job<anyhow::Result<()>>>,
    /// When the last copy was started (app time, seconds).
    last: f64,
    /// `Core::revision` of the last copy written, so an unchanged project is not written again.
    written_rev: Option<u64>,
}

impl Autosave {
    /// Start a copy when the project has changes not in the last one and the interval has
    /// passed; `copy` makes the project to write and its folder. Returns what a finished copy
    /// had to say (an error), once.
    pub(crate) fn tick(
        &mut self,
        now: f64,
        dirty: bool,
        revision: u64,
        copy: impl FnOnce() -> (Project, Option<PathBuf>),
    ) -> Option<String> {
        let mut said = None;
        if let Some(job) = &self.job {
            match job.poll() {
                Poll::Pending => return None,
                Poll::Done(Ok(())) => {}
                Poll::Done(Err(e)) => said = Some(format!("{e:#}")),
                Poll::Stopped(e) => said = Some(e),
            }
            self.job = None;
        }
        if dirty && self.written_rev != Some(revision) && now - self.last >= AUTOSAVE_SECONDS {
            self.last = now;
            self.written_rev = Some(revision);
            let (project, dir) = copy();
            self.job = Some(Job::spawn("tir-autosave", move |_| {
                write(project, dir.as_deref())
            }));
        }
        said
    }

    /// The recovery copy being written, if one is: a save waits for it on its worker before
    /// removing the copy, so the copy cannot land after the save.
    pub(crate) fn take_running(&mut self) -> Option<Job<anyhow::Result<()>>> {
        self.job.take()
    }

    /// The project was saved, replaced or discarded: start the clock again for the next one.
    pub(crate) fn reset(&mut self, now: f64) {
        self.last = now;
        self.written_rev = None;
    }

    #[cfg(test)]
    pub(crate) fn wait(&mut self) -> Option<String> {
        let job = self.job.take()?;
        match crate::jobs::wait(&job) {
            Poll::Done(Ok(())) => None,
            Poll::Done(Err(e)) => Some(e.to_string()),
            Poll::Stopped(e) => Some(e),
            Poll::Pending => Some("still writing".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_copy_is_found_and_points_at_its_project() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("mine.tir");
        let mut p = Project::new("Mine");
        p.save(&dir).unwrap();
        assert!(find(Some(&dir)).is_none(), "no copy yet");
        let mut changed = p.clone();
        changed.meta.description = "changed".into();
        // A copy written after the save is newer.
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(changed, Some(&dir)).unwrap();
        let f = find(Some(&dir)).expect("found");
        assert_eq!(f.project.meta.description, "changed");
        assert_eq!(f.project.dir.as_deref(), Some(dir.as_path()));
        // Saving the project again makes the copy stale.
        std::thread::sleep(std::time::Duration::from_millis(20));
        p.save(&dir).unwrap();
        assert!(find(Some(&dir)).is_none());
        clear(Some(&dir)).unwrap();
        assert!(!recovery_dir(Some(&dir)).exists());
        clear(Some(&dir)).unwrap();
    }

    #[test]
    fn the_clock_writes_once_per_change_and_only_when_unsaved() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p.tir");
        Project::new("P").save(&dir).unwrap();
        let mut a = Autosave::default();
        let copy = || (Project::new("P"), Some(dir.clone()));
        a.tick(AUTOSAVE_SECONDS, false, 1, copy);
        assert!(a.job.is_none(), "nothing unsaved");
        a.tick(AUTOSAVE_SECONDS, true, 1, copy);
        assert_eq!(a.wait(), None);
        assert!(recovery_dir(Some(&dir)).join("project.toml").is_file());
        a.tick(3.0 * AUTOSAVE_SECONDS, true, 1, copy);
        assert!(a.job.is_none(), "unchanged since the last copy");
        a.tick(AUTOSAVE_SECONDS + 1.0, true, 2, copy);
        assert!(a.job.is_none(), "too soon");
        a.tick(2.0 * AUTOSAVE_SECONDS, true, 2, copy);
        assert!(a.job.is_some());
        assert_eq!(a.wait(), None);
    }

    #[test]
    fn ages_read_as_words() {
        let ago = |s: u64| age(SystemTime::now() - std::time::Duration::from_secs(s));
        assert_eq!(ago(5), "less than a minute ago");
        assert_eq!(ago(61), "a minute ago");
        assert_eq!(ago(600), "10 minutes ago");
        assert_eq!(ago(3 * 3600), "3 hours ago");
        assert_eq!(ago(3 * 86400), "3 days ago");
    }

    /// Reviewer's probe: a project whose materials.toml and promoted.toml cannot be read is
    /// recovered and saved. The broken files must stay for the student to fix, not be deleted
    /// or emptied.
    #[test]
    fn recover_then_save_keeps_files_that_could_not_be_read() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("broken.tir");
        let mut p = Project::new("Broken");
        p.materials = Some(tir_core::Materials::starter());
        p.save(&dir).unwrap();
        std::fs::write(dir.join("materials.toml"), "layers = [oops").unwrap();
        std::fs::write(dir.join("promoted.toml"), "sliders = [oops").unwrap();
        let own = Project::load(&dir).unwrap();
        assert!(own.materials_error.is_some() && own.promoted_error.is_some());
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut changed = own.clone();
        changed.meta.description = "unsaved".into();
        write(changed, Some(&dir)).unwrap();
        let mut found = find(Some(&dir)).expect("offered");
        assert!(found.project.materials_error.is_some(), "carried over");
        assert!(found.project.promoted_error.is_some(), "carried over");
        found.project.save(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("materials.toml")).unwrap(),
            "layers = [oops"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("promoted.toml")).unwrap(),
            "sliders = [oops"
        );
    }

    /// The untitled copy is offered as an untitled project, never under an open project's name.
    #[test]
    fn the_untitled_copy_is_offered_as_untitled() {
        let found = Found {
            project: Project::new("River Gorge"),
            written: SystemTime::now(),
            belongs: None,
            source: PathBuf::new(),
        };
        assert_eq!(found.name(), "an untitled project");
        let saved = Found {
            belongs: Some(PathBuf::from("/x/River Gorge.tir")),
            ..found
        };
        assert_eq!(saved.name(), "River Gorge");
    }

    /// Reviewer's probe: an autosave still being written when a save starts must not land after
    /// the save removed the recovery copy (it would be offered again next time).
    #[test]
    fn a_save_waits_for_a_running_autosave_before_removing_the_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p.tir");
        let mut p = Project::new("P");
        p.save(&dir).unwrap();
        let copy = p.clone();
        let d = dir.clone();
        let slow = Job::spawn("t-autosave", move |_| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            write(copy, Some(&d))
        });
        crate::project_io::save_job(p, dir.clone(), None, Some(slow)).unwrap();
        // Past the moment the slow copy would have landed had the save not waited for it.
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert!(!recovery_dir(Some(&dir)).exists(), "no copy after the save");
    }

    /// Leaving a project (replaced or discarded) removes its copy only after a copy still
    /// being written has landed, so none is left behind to be offered again.
    #[test]
    fn leaving_waits_for_a_running_autosave_before_removing_the_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p.tir");
        let p = Project::new("P");
        let d = dir.clone();
        let slow = Job::spawn("t-autosave", move |_| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            write(p, Some(&d))
        });
        clear_later(Some(dir.clone()), Some(slow))
            .expect("a worker")
            .join()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert!(!recovery_dir(Some(&dir)).exists(), "no copy left behind");
    }
}
