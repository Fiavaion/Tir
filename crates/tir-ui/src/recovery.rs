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

/// Remove the recovery copy of the project in `dir`, if there is one.
pub(crate) fn clear(dir: Option<&Path>) -> std::io::Result<()> {
    let to = recovery_dir(dir);
    match std::fs::remove_dir_all(&to) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Remove the recovery copy on a worker; the UI never waits for the disk.
pub(crate) fn clear_later(dir: Option<PathBuf>) {
    let _ = std::thread::Builder::new()
        .name("tir-recovery".into())
        .spawn(move || clear(dir.as_deref()));
}

/// Unsaved work found for a project when it opened.
pub(crate) struct Found {
    /// The recovered project, already pointed at the folder it belongs to.
    pub project: Project,
    /// When the copy was written.
    pub written: SystemTime,
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// The recovery copy of the project in `dir` (`None`: untitled) when there is one newer than
/// the project's own files, loaded and pointed back at `dir`.
pub(crate) fn find(dir: Option<&Path>) -> Option<Found> {
    let from = recovery_dir(dir);
    let written = modified(&from.join("project.toml"))?;
    if let Some(d) = dir
        && modified(&d.join("project.toml")).is_some_and(|saved| saved >= written)
    {
        return None;
    }
    let mut project = Project::load(&from).ok()?;
    project.dir = dir.map(Path::to_path_buf);
    Some(Found { project, written })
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
}
