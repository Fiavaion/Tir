//! Autosave and recovery, built so a copy of unsaved work cannot be lost.
//!
//! While a project has unsaved changes, every [`AUTOSAVE_SECONDS`] a worker writes a NEW copy
//! of it: `<project>/.tir-recovery/<UTC time>/` (an untitled project's go under the Tír folder,
//! `Recovery/Untitled/<UTC time>/`). A copy is written into a hidden temporary folder and
//! renamed into place, and never overwrites another. At most [`KEEP`] copies are kept per
//! project, the oldest go first, and a copy newer than the project's last save is never
//! trimmed.
//!
//! When a project opens and has copies newer than its saved files, the app offers the newest
//! (and says how many older ones there are, which can be picked instead). Putting the
//! question off changes nothing. Recover opens the copy as unsaved changes; the copies stay
//! until that work is saved. Discard removes the offered copy and older ones, only after a
//! second, explicit yes. A clean save removes the copies older than it.

use crate::jobs::{Job, Poll};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tir_project::Project;

/// How often unsaved changes are written to a new recovery copy.
pub(crate) const AUTOSAVE_SECONDS: f64 = 60.0;

/// The folder of a project's recovery copies, inside the project folder.
pub(crate) const COPIES_DIR: &str = ".tir-recovery";

/// Where older versions of Tír kept one copy each, inside the project folder; they are taken
/// in as copies once and never written again.
pub(crate) const OLD_DIRS: [&str; 2] = [".tir-autosave", ".tir-autosave-deferred"];

/// How many of the newest copies are kept per project.
pub(crate) const KEEP: usize = 5;

/// Past the newest ones, one copy is kept for each hour of age, for at most this many hours.
pub(crate) const KEEP_HOURLY: usize = 24;

/// Where the copies of the project in `dir` (`None`: untitled) are kept.
pub(crate) fn copies_root(dir: Option<&Path>) -> PathBuf {
    match dir {
        Some(d) => d.join(COPIES_DIR),
        None => crate::tir_home().join("Recovery").join("Untitled"),
    }
}

/// The old single-copy folders of the project in `dir`.
fn old_dirs(dir: Option<&Path>) -> Vec<PathBuf> {
    match dir {
        Some(d) => OLD_DIRS.iter().map(|n| d.join(n)).collect(),
        None => {
            let r = crate::tir_home().join("Recovery");
            vec![r.join("Untitled.tir"), r.join("Untitled-deferred.tir")]
        }
    }
}

/// True when the project folder `dir` holds recovery copies (new or old): unsaved work that
/// must not be thrown away with the folder.
pub(crate) fn has_copies(dir: &Path) -> bool {
    std::iter::once(dir.join(COPIES_DIR))
        .chain(OLD_DIRS.iter().map(|n| dir.join(n)))
        .any(|p| p.exists())
}

/// A recovery copy on disk.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Copy {
    pub path: PathBuf,
    /// When it was written (its project.toml's time).
    pub written: SystemTime,
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// `t` as a UTC time a folder can be named by, sorting as it should: 2026-11-05T09-30-00.123Z.
fn stamp(t: SystemTime) -> String {
    let ms = t
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let (secs, ms) = ((ms / 1000) as i64, ms % 1000);
    let (days, s) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}-{:02}-{:02}.{ms:03}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

/// A name under `root` for a copy written at `t` that no copy has yet.
fn free_name(root: &Path, t: SystemTime) -> PathBuf {
    let base = stamp(t);
    let mut p = root.join(&base);
    let mut n = 2;
    while p.exists() {
        p = root.join(format!("{base}-{n}"));
        n += 1;
    }
    p
}

/// Take the old single-copy folders of the project in `dir` in as copies (named by their
/// time); the old names are not written again.
fn migrate(dir: Option<&Path>) {
    let root = copies_root(dir);
    for old in old_dirs(dir) {
        if let Some(t) = modified(&old.join("project.toml")) {
            let _ = std::fs::create_dir_all(&root);
            let _ = std::fs::rename(&old, free_name(&root, t));
        }
    }
}

/// The copies of the project in `dir`, newest first (old single copies taken in first).
pub(crate) fn copies(dir: Option<&Path>) -> Vec<Copy> {
    migrate(dir);
    let Ok(rd) = std::fs::read_dir(copies_root(dir)) else {
        return vec![];
    };
    let mut v: Vec<Copy> = rd
        .flatten()
        .map(|e| e.path())
        // Hidden names are copies still being written (or left by a crash while writing).
        .filter(|p| {
            p.is_dir()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .filter_map(|path| {
            let written = modified(&path.join("project.toml")).or_else(|| modified(&path))?;
            Some(Copy { path, written })
        })
        .collect();
    v.sort_by(|a, b| b.written.cmp(&a.written).then_with(|| b.path.cmp(&a.path)));
    v
}

/// When the project in `dir` was last saved (`None`: untitled, never saved).
fn saved_at(dir: Option<&Path>) -> Option<SystemTime> {
    modified(&dir?.join("project.toml"))
}

/// Write `project` (a copy of the open one, whose folder is `dir`) as a new recovery copy,
/// then trim the oldest past [`KEEP`]. The new copy's folder.
pub(crate) fn write(mut project: Project, dir: Option<&Path>) -> anyhow::Result<PathBuf> {
    let root = copies_root(dir);
    std::fs::create_dir_all(&root)?;
    let now = SystemTime::now();
    let tmp = root.join(format!(".writing-{}-{}", stamp(now), std::process::id()));
    // Only the project's own files: its lessons, assets and textures stay where they are.
    project.materials_error = None;
    let written = project.save(&tmp).and_then(|()| {
        let to = free_name(&root, now);
        std::fs::rename(&tmp, &to)?;
        Ok(to)
    });
    if written.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let to = written?;
    trim(dir);
    Ok(to)
}

/// Trim the copies of the project in `dir`, saved or not: see [`to_trim`].
pub(crate) fn trim(dir: Option<&Path>) {
    for c in to_trim(&copies(dir), SystemTime::now()) {
        let _ = std::fs::remove_dir_all(&c.path);
    }
}

/// Which of `copies` (newest first) go at `now`: the [`KEEP`] newest stay (so the newest
/// always does), then the newest copy of each hour of age not already kept, for at most
/// [`KEEP_HOURLY`] hours; the rest go.
pub(crate) fn to_trim(copies: &[Copy], now: SystemTime) -> Vec<Copy> {
    let hour = |c: &Copy| {
        now.duration_since(c.written)
            .map(|d| d.as_secs() / 3600)
            .unwrap_or(0)
    };
    let mut hours: std::collections::BTreeSet<u64> = copies.iter().take(KEEP).map(hour).collect();
    let mut hourly = 0;
    let mut out = vec![];
    for c in copies.iter().skip(KEEP) {
        if hourly < KEEP_HOURLY && hours.insert(hour(c)) {
            hourly += 1;
        } else {
            out.push(c.clone());
        }
    }
    out
}

/// Remove the copies of the project in `dir` that `which` picks.
fn remove_where(dir: Option<&Path>, which: impl Fn(&Copy) -> bool) -> std::io::Result<()> {
    for c in copies(dir).into_iter().filter(|c| which(c)) {
        match std::fs::remove_dir_all(&c.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// A clean save at `t`: the copies written before it are superseded.
pub(crate) fn remove_older_than(dir: Option<&Path>, t: SystemTime) -> std::io::Result<()> {
    remove_where(dir, |c| c.written < t)
}

/// Copies written in `[from, to)`: the untitled copies of one untitled project, saved now.
pub(crate) fn remove_between(
    dir: Option<&Path>,
    from: SystemTime,
    to: SystemTime,
) -> std::io::Result<()> {
    remove_where(dir, |c| c.written >= from && c.written < to)
}

/// Discard confirmed: the offered copy and every older one go.
pub(crate) fn remove_up_to(dir: Option<&Path>, t: SystemTime) -> std::io::Result<()> {
    remove_where(dir, |c| c.written <= t)
}

/// The student threw away the changes made since `since` (Discard on "unsaved changes?"):
/// the copies of them go.
pub(crate) fn remove_since(dir: Option<&Path>, since: SystemTime) -> std::io::Result<()> {
    remove_where(dir, |c| c.written >= since)
}

/// Do `work` on a worker after `running` (a copy still being written, if any) is done, so
/// the copy cannot land in the middle; the UI never waits for the disk. The worker's handle,
/// to wait for at exit.
pub(crate) fn later(
    running: Option<Job<anyhow::Result<PathBuf>>>,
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

/// A recovery copy read in, ready to be opened.
pub(crate) struct Found {
    /// The recovered project, already pointed at the folder it belongs to.
    pub project: Project,
    /// When the copy was written.
    pub written: SystemTime,
    /// The folder of the project the copy belongs to (`None`: an untitled project's).
    pub belongs: Option<PathBuf>,
    /// The copy's own folder.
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

/// Unsaved work found for a project: the newest copy that could be read, the other unsaved
/// copies (older), and the copies that could not be read.
pub(crate) struct Offer {
    pub found: Found,
    pub older: Vec<Copy>,
    pub skipped: Vec<String>,
}

/// Read copy `c` of the project in `dir`, pointed back at `dir`.
pub(crate) fn load_copy(dir: Option<&Path>, c: &Copy) -> anyhow::Result<Found> {
    let mut project = Project::load(&c.path)?;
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
    Ok(Found {
        project,
        written: c.written,
        belongs: dir.map(Path::to_path_buf),
        source: c.path.clone(),
    })
}

/// The unsaved work of the project in `dir` (`None`: untitled): its copies newer than its
/// saved files, the newest readable one offered. `None` when there are none.
pub(crate) fn find(dir: Option<&Path>) -> Option<Offer> {
    let saved = saved_at(dir);
    let unsaved: Vec<Copy> = copies(dir)
        .into_iter()
        .filter(|c| saved.is_none_or(|s| c.written > s))
        .collect();
    let mut skipped = vec![];
    for (i, c) in unsaved.iter().enumerate() {
        match load_copy(dir, c) {
            Ok(found) => {
                return Some(Offer {
                    found,
                    older: unsaved[i + 1..].to_vec(),
                    skipped,
                });
            }
            Err(e) => skipped.push(format!("{} ({e:#})", c.path.display())),
        }
    }
    None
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
    job: Option<Job<anyhow::Result<PathBuf>>>,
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
                Poll::Done(Ok(_)) => {}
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

    /// The copy being written, if one is: a save or a removal waits for it on its worker.
    pub(crate) fn take_running(&mut self) -> Option<Job<anyhow::Result<PathBuf>>> {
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
            Poll::Done(Ok(_)) => None,
            Poll::Done(Err(e)) => Some(e.to_string()),
            Poll::Stopped(e) => Some(e),
            Poll::Pending => Some("still writing".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A saved project in a new temp folder.
    fn saved(tmp: &Path, name: &str) -> (PathBuf, Project) {
        let dir = tmp.join(format!("{name}.tir"));
        let mut p = Project::new(name);
        p.save(&dir).unwrap();
        (dir, p)
    }

    fn described(p: &Project, d: &str) -> Project {
        let mut q = p.clone();
        q.meta.description = d.into();
        q
    }

    /// Copies get a whole millisecond of their own (the stamp's resolution) and a clearly later
    /// file time than the save.
    fn tick() {
        std::thread::sleep(Duration::from_millis(30));
    }

    #[test]
    fn stamps_are_utc_times_that_sort() {
        let t = std::time::UNIX_EPOCH + Duration::from_millis(1_793_871_005_123);
        assert_eq!(stamp(t), "2026-11-05T09-30-05.123Z");
        assert_eq!(stamp(std::time::UNIX_EPOCH), "1970-01-01T00-00-00.000Z");
        assert!(stamp(t) < stamp(t + Duration::from_millis(1)));
    }

    #[test]
    fn every_autosave_is_a_new_copy_and_none_is_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, p) = saved(tmp.path(), "p");
        tick();
        let a = write(described(&p, "one"), Some(&dir)).unwrap();
        let b = write(described(&p, "two"), Some(&dir)).unwrap();
        assert_ne!(a, b);
        let c = copies(Some(&dir));
        assert_eq!(c.len(), 2);
        assert_eq!(
            Project::load(&a).unwrap().meta.description,
            "one",
            "the first copy is untouched"
        );
        // Nothing half-written is listed.
        std::fs::create_dir_all(copies_root(Some(&dir)).join(".writing-x")).unwrap();
        assert_eq!(copies(Some(&dir)).len(), 2);
    }

    /// Unsaved or not, the five newest copies stay and the rest of the same hour go.
    #[test]
    fn trimming_keeps_the_five_newest_even_of_unsaved_work() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, p) = saved(tmp.path(), "p");
        tick();
        for i in 0..KEEP + 3 {
            write(described(&p, &i.to_string()), Some(&dir)).unwrap();
            tick();
        }
        let left = copies(Some(&dir));
        assert_eq!(left.len(), KEEP, "unsaved copies are trimmed too");
        assert_eq!(
            Project::load(&left[0].path).unwrap().meta.description,
            (KEEP + 2).to_string(),
            "the newest is never removed"
        );
    }

    /// Past the five newest, one copy per hour of age is kept, for at most 24 hours.
    #[test]
    fn older_copies_thin_out_to_one_an_hour_for_a_day() {
        let now = SystemTime::now();
        let copy = |secs: u64, n: u32| Copy {
            path: PathBuf::from(format!("{secs}-{n}")),
            written: now - Duration::from_secs(secs),
        };
        let mut all: Vec<Copy> = (0..KEEP as u64).map(|i| copy(i * 60, 0)).collect();
        for h in 1..=30u64 {
            all.push(copy(h * 3600 + 60, 0));
            if h == 3 {
                all.push(copy(h * 3600 + 120, 1));
            }
        }
        all.sort_by_key(|c| std::cmp::Reverse(c.written));
        let gone = to_trim(&all, now);
        let kept: Vec<&Copy> = all.iter().filter(|c| !gone.contains(c)).collect();
        assert_eq!(kept.len(), KEEP + KEEP_HOURLY);
        assert_eq!(kept[0], &all[0], "the newest stays");
        assert!(gone.contains(&copy(3 * 3600 + 120, 1)), "one per hour");
        assert!(
            !gone.contains(&copy(3 * 3600 + 60, 0)),
            "the hour's newest stays"
        );
        for h in 25..=30 {
            assert!(
                gone.contains(&copy(h * 3600 + 60, 0)),
                "older than a day: {h} h"
            );
        }
    }
    #[test]
    fn the_newest_readable_copy_is_offered_with_the_older_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, p) = saved(tmp.path(), "p");
        assert!(find(Some(&dir)).is_none(), "nothing unsaved");
        tick();
        write(described(&p, "older"), Some(&dir)).unwrap();
        tick();
        write(described(&p, "newer"), Some(&dir)).unwrap();
        tick();
        let broken = write(described(&p, "broken"), Some(&dir)).unwrap();
        std::fs::write(broken.join("project.toml"), "name = [oops").unwrap();
        let o = find(Some(&dir)).expect("offered");
        assert_eq!(
            o.found.project.meta.description, "newer",
            "the broken one is skipped"
        );
        assert_eq!(o.skipped.len(), 1);
        assert_eq!(o.older.len(), 1);
        assert_eq!(
            load_copy(Some(&dir), &o.older[0])
                .unwrap()
                .project
                .meta
                .description,
            "older"
        );
        assert_eq!(o.found.project.dir.as_deref(), Some(dir.as_path()));
    }

    #[test]
    fn a_clean_save_removes_the_copies_before_it_and_discard_the_offered_and_older() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, p) = saved(tmp.path(), "p");
        tick();
        write(described(&p, "a"), Some(&dir)).unwrap();
        tick();
        let t = SystemTime::now();
        tick();
        write(described(&p, "b"), Some(&dir)).unwrap();
        remove_older_than(Some(&dir), t).unwrap();
        let left = copies(Some(&dir));
        assert_eq!(left.len(), 1);
        tick();
        write(described(&p, "c"), Some(&dir)).unwrap();
        remove_up_to(Some(&dir), left[0].written).unwrap();
        let left = copies(Some(&dir));
        assert_eq!(
            left.len(),
            1,
            "only the copy newer than the offered one stays"
        );
        assert_eq!(Project::load(&left[0].path).unwrap().meta.description, "c");
    }

    /// Copies kept by an older Tír (one each, overwritten) are taken in as copies once.
    #[test]
    fn old_single_copies_become_copies() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, p) = saved(tmp.path(), "p");
        tick();
        for (name, d) in OLD_DIRS.iter().zip(["auto", "deferred"]) {
            described(&p, d).save(&dir.join(name)).unwrap();
            tick();
        }
        assert!(has_copies(&dir));
        let o = find(Some(&dir)).expect("offered");
        assert_eq!(o.found.project.meta.description, "deferred");
        assert_eq!(o.older.len(), 1);
        for name in OLD_DIRS {
            assert!(!dir.join(name).exists(), "{name} is not kept");
        }
    }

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
        tick();
        write(described(&own, "unsaved"), Some(&dir)).unwrap();
        let mut found = find(Some(&dir)).expect("offered").found;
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

    /// An autosave still being written when a save starts lands before the save's tidying,
    /// never after it.
    #[test]
    fn a_save_waits_for_a_running_autosave() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, p) = saved(tmp.path(), "p");
        let copy = p.clone();
        let d = dir.clone();
        let slow = Job::spawn("t-autosave", move |_| {
            std::thread::sleep(Duration::from_millis(300));
            write(copy, Some(&d))
        });
        crate::project_io::save_job(p, dir.clone(), None, Some(slow), None).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        assert!(
            copies(Some(&dir)).is_empty(),
            "the copy before the save is removed"
        );
    }

    #[test]
    fn the_clock_writes_once_per_change_and_only_when_unsaved() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, _) = saved(tmp.path(), "p");
        let mut a = Autosave::default();
        let copy = || (Project::new("P"), Some(dir.clone()));
        a.tick(AUTOSAVE_SECONDS, false, 1, copy);
        assert!(a.job.is_none(), "nothing unsaved");
        a.tick(AUTOSAVE_SECONDS, true, 1, copy);
        assert_eq!(a.wait(), None);
        assert_eq!(copies(Some(&dir)).len(), 1);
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
        let ago = |s: u64| age(SystemTime::now() - Duration::from_secs(s));
        assert_eq!(ago(5), "less than a minute ago");
        assert_eq!(ago(61), "a minute ago");
        assert_eq!(ago(600), "10 minutes ago");
        assert_eq!(ago(3 * 3600), "3 hours ago");
        assert_eq!(ago(3 * 86400), "3 days ago");
    }
}
