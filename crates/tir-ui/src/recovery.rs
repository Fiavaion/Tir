//! Autosave and recovery: copies of unsaved work, who may delete them, and when they are
//! offered back.
//!
//! **Sessions.** Every run of the app is a session with a random id ([`Session`]). While the
//! open project has unsaved changes, every [`AUTOSAVE_SECONDS`] a worker writes a NEW copy of it
//! into `<project>/.tir-recovery/<UTC>_<session>/` (an untitled project's into
//! `<Tír folder>/Recovery/Untitled/<UTC>_<session>/`). Beside the project files the copy holds
//! `copy.json`: the session id, the project folder (or none), the project revision, the UTC time
//! and a sequence number that only grows within the session. A copy is written into a hidden
//! folder and renamed into place; none is ever overwritten.
//!
//! **A session's own copies.** A session only ever deletes copies it wrote itself:
//! - after each write, its own copies of that project are trimmed to the [`KEEP`] newest plus
//!   the newest of each hour of age for [`KEEP_HOURLY`] hours (by sequence number);
//! - a clean save deletes its own copies of the project saved (of its old folder too, or of the
//!   untitled project it was);
//! - Discard on "unsaved changes?" deletes its own copies of the project left.
//!
//! **Copies from elsewhere.** Every copy written by another session (a crash, an earlier run,
//! an older Tír without `copy.json`) is unsaved work from elsewhere and is ALWAYS offered. No
//! file times are compared. At launch the offer covers the opened project's copies and the
//! untitled ones together; opening a project offers only that project's copies (and those of
//! its folder kept aside, for a shipped Recipe, Scene or lesson); File > Recover Unsaved Work
//! looks in every project folder in Open Recent and the untitled copies at any time. Offers are
//! newest first: the sessions by their newest copy's UTC time, and each session's copies by
//! sequence number; any of them can be picked.
//! Later changes nothing. A copy from elsewhere is deleted only when the student Recovers it and
//! then saves, or confirms Discard for it; either way it goes together with the older copies
//! (lower sequence numbers) of the same session in the same folder, and no others.
//!
//! **Live sessions.** A running session (another window) holds its heartbeat file
//! `<Tír folder>/Recovery/.session-<id>.live` locked and refreshes it every [`BEAT_SECONDS`].
//! Beside it, `.session-<id>.open` names the project folder it has open (none: untitled),
//! rewritten whole whenever that changes (open, new, save as, recover) and removed when it
//! ends; it is a separate file because a locked file cannot be read by others on Windows.
//! Its copies are never offered or deleted by anyone else, and a shipped Recipe, Scene or
//! lesson folder it has open, or holding one of its copies, is opened as it is, never rebuilt
//! or moved aside ([`in_use_elsewhere`]). A session that ended, however it
//! ended, no longer holds the lock: its copies are offered at once. Where the file system
//! cannot lock, a heartbeat refreshed within [`STALE_SECONDS`] counts as live.
//!
//! A failed autosave is not counted as written: it is tried again sooner (a back-off up to
//! [`AUTOSAVE_SECONDS`]) and a notice says so after [`FAILURES_BEFORE_NOTICE`] failures in a
//! row. A `.tir-recovery` folder without copies counts as none, and is removed once the last
//! copy in it is deleted.

use crate::jobs::{Job, Poll};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tir_project::Project;

/// How often unsaved changes are written to a new recovery copy.
pub(crate) const AUTOSAVE_SECONDS: f64 = 60.0;

/// The folder of a project's recovery copies, inside the project folder.
pub(crate) const COPIES_DIR: &str = ".tir-recovery";

/// Where older versions of Tír kept one copy each, inside the project folder; they are taken
/// in as copies once and never written again.
pub(crate) const OLD_DIRS: [&str; 2] = [".tir-autosave", ".tir-autosave-deferred"];

/// How many of a session's newest copies of a project are kept.
pub(crate) const KEEP: usize = 5;

/// Past the newest ones, one copy is kept for each hour of age, for at most this many hours.
pub(crate) const KEEP_HOURLY: usize = 24;

/// How often a running session refreshes its heartbeat.
pub(crate) const BEAT_SECONDS: u64 = 30;

/// A heartbeat not refreshed for this long is stale (only where files cannot be locked).
pub(crate) const STALE_SECONDS: u64 = 120;

/// Failed autosaves in a row before a notice says so.
pub(crate) const FAILURES_BEFORE_NOTICE: u32 = 3;

/// The file inside a copy that says whose it is.
const META: &str = "copy.json";

/// The session of copies without [`META`] (older Tír): never anyone's own, never live.
const LEGACY: &str = "";

/// Where the copies of the project in `dir` (`None`: untitled) are kept.
pub(crate) fn copies_root(dir: Option<&Path>) -> PathBuf {
    match dir {
        Some(d) => d.join(COPIES_DIR),
        None => recovery_home().join("Untitled"),
    }
}

/// The Tír folder's `Recovery` folder: untitled copies and the sessions' heartbeats.
fn recovery_home() -> PathBuf {
    crate::tir_home().join("Recovery")
}

fn heartbeat(home: &Path, id: &str) -> PathBuf {
    home.join(format!(".session-{id}.live"))
}

/// The file naming the project session `id` has open. Beside the heartbeat, not in it: a file
/// held locked cannot be read by anyone else on Windows.
fn open_record(home: &Path, id: &str) -> PathBuf {
    home.join(format!(".session-{id}.open"))
}

/// One run of the app: the owner of the copies it writes.
pub(crate) struct Session {
    id: String,
    /// The `Recovery` folder its heartbeat and open-project record are in.
    home: PathBuf,
    /// The last sequence number given to a copy.
    seq: AtomicU64,
    /// The heartbeat file, held locked while the session runs.
    live: Mutex<Option<std::fs::File>>,
    /// When the heartbeat was last refreshed.
    beat: Mutex<Instant>,
    /// The project folder last recorded as open (`Some(None)`: an untitled one).
    open: Mutex<Option<Option<PathBuf>>>,
}

/// A new random session id: 16 hex digits.
fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    static N: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    h.write_u32(std::process::id());
    h.write_u64(N.fetch_add(1, Ordering::Relaxed));
    format!("{:016x}", h.finish())
}

impl Session {
    /// A new session, its heartbeat held from now on.
    pub(crate) fn start() -> Arc<Session> {
        let id = new_id();
        let home = recovery_home();
        let live = Self::hold(&home, &id);
        Arc::new(Session {
            id,
            home,
            seq: AtomicU64::new(0),
            live: Mutex::new(live),
            beat: Mutex::new(Instant::now()),
            open: Mutex::new(None),
        })
    }

    /// Record that the project in `dir` (`None`: untitled) is the one open now, for other
    /// windows to see (see [`in_use_elsewhere`]). Written only when it changed, and whole (a
    /// new file renamed into place), so it is never read half-written.
    pub(crate) fn note_open(&self, dir: Option<&Path>) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if open.as_ref().is_some_and(|o| o.as_deref() == dir) {
            return;
        }
        let to = open_record(&self.home, &self.id);
        let tmp = to.with_extension("open-writing");
        let text = serde_json::json!({ "project": dir.map(|d| d.to_string_lossy().into_owned()) })
            .to_string();
        let written = std::fs::create_dir_all(&self.home)
            .and_then(|()| std::fs::write(&tmp, text))
            .and_then(|()| std::fs::rename(&tmp, &to));
        if written.is_ok() {
            *open = Some(dir.map(Path::to_path_buf));
        }
    }

    /// Make and lock the heartbeat file of session `id`. The lock lasts while the file is open:
    /// the system lets it go when the process ends, however it ends.
    fn hold(home: &Path, id: &str) -> Option<std::fs::File> {
        let p = heartbeat(home, id);
        std::fs::create_dir_all(p.parent()?).ok()?;
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&p)
            .ok()?;
        let _ = f.try_lock();
        Some(f)
    }

    #[cfg(test)]
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Refresh the heartbeat when [`BEAT_SECONDS`] have passed (made again if it was removed).
    pub(crate) fn beat(&self) {
        let mut last = self.beat.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed() < Duration::from_secs(BEAT_SECONDS) {
            return;
        }
        *last = Instant::now();
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = live.as_ref().is_some_and(|f| {
            heartbeat(&self.home, &self.id).is_file() && f.set_modified(SystemTime::now()).is_ok()
        });
        if !fresh {
            *live = None;
            *live = Self::hold(&self.home, &self.id);
        }
    }

    /// The session ends (the app closes): the heartbeat is let go and removed, with the record
    /// of its open project.
    pub(crate) fn end(&self) {
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if live.take().is_some() {
            let _ = std::fs::remove_file(open_record(&self.home, &self.id));
            let _ = std::fs::remove_file(heartbeat(&self.home, &self.id));
        }
    }

    /// A session that stopped without ending (a crash): the lock is let go, the heartbeat stays.
    #[cfg(test)]
    pub(crate) fn crash(&self) {
        drop(self.live.lock().unwrap().take());
    }

    /// A session that ended by crashing, for tests writing copies "from elsewhere".
    #[cfg(test)]
    pub(crate) fn crashed() -> Arc<Session> {
        let s = Session::start();
        s.crash();
        s
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end();
    }
}

/// Whether session `id` is running now (it holds its heartbeat locked; where files cannot be
/// locked, its heartbeat is fresh).
pub(crate) fn is_live(id: &str) -> bool {
    if id == LEGACY {
        return false;
    }
    let p = heartbeat(&recovery_home(), id);
    let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&p) else {
        return false;
    };
    match f.try_lock() {
        Ok(()) => {
            let _ = f.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(_)) => modified(&p)
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|d| d.as_secs() < STALE_SECONDS),
    }
}

/// True when a running session other than `me` (any running session when `None`) has the
/// project folder `dir` open: its record of the open project names it, or `dir` holds a copy
/// that session wrote. Another Tír window is working on it.
pub(crate) fn in_use_elsewhere(dir: &Path, me: Option<&Session>) -> bool {
    let other = |id: &str| me.is_none_or(|m| id != m.id);
    let mut asked = std::collections::HashSet::new();
    open_elsewhere(dir, &other)
        || copies(Some(dir))
            .iter()
            .any(|c| other(&c.session) && asked.insert(c.session.clone()) && is_live(&c.session))
}

/// Whether a running session that `other` accepts has recorded `dir` as its open project.
fn open_elsewhere(dir: &Path, other: &dyn Fn(&str) -> bool) -> bool {
    let Ok(entries) = std::fs::read_dir(recovery_home()) else {
        return false;
    };
    let same = |p: &Path| {
        p == dir
            || matches!(
                (std::fs::canonicalize(p), std::fs::canonicalize(dir)),
                (Ok(a), Ok(b)) if a == b
            )
    };
    entries.flatten().any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name
            .strip_prefix(".session-")
            .and_then(|n| n.strip_suffix(".open"))
        else {
            return false;
        };
        other(id)
            && std::fs::read_to_string(e.path())
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v.get("project")?.as_str().map(PathBuf::from))
                .is_some_and(|p| same(&p))
            && is_live(id)
    })
}

/// The old single-copy folders of the project in `dir`.
fn old_dirs(dir: Option<&Path>) -> Vec<PathBuf> {
    match dir {
        Some(d) => OLD_DIRS.iter().map(|n| d.join(n)).collect(),
        None => {
            let r = recovery_home();
            vec![r.join("Untitled.tir"), r.join("Untitled-deferred.tir")]
        }
    }
}

/// True when the project folder `dir` holds a recovery copy (new or old): unsaved work that
/// must not be thrown away with the folder. An empty or missing `.tir-recovery` holds none.
pub(crate) fn has_copies(dir: &Path) -> bool {
    !listed(&copies_root(Some(dir))).is_empty()
        || OLD_DIRS
            .iter()
            .any(|n| dir.join(n).join("project.toml").is_file())
}

/// A recovery copy on disk.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Copy {
    pub path: PathBuf,
    /// The folder of the project it is a copy of (`None`: an untitled project's).
    pub belongs: Option<PathBuf>,
    /// The session that wrote it ([`LEGACY`] for an older Tír's).
    pub session: String,
    /// Its place among its session's copies: higher is newer.
    pub seq: u64,
    /// When it was written, as a UTC time that sorts (2026-11-05T09-30-00.123Z).
    pub stamp: String,
    /// When it was written, for "3 minutes ago" and the hourly trim of a session's own copies.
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

/// `base` under `root`, or `base-2`, `base-3`… if a copy already has it.
fn free_name(root: &Path, base: &str) -> PathBuf {
    let mut p = root.join(base);
    let mut n = 2;
    while p.exists() {
        p = root.join(format!("{base}-{n}"));
        n += 1;
    }
    p
}

/// Take the old single-copy folders of the project in `dir` in as copies (named by their
/// time, of no session); the old names are not written again.
fn migrate(dir: Option<&Path>) {
    let root = copies_root(dir);
    for old in old_dirs(dir) {
        if let Some(t) = modified(&old.join("project.toml")) {
            let _ = std::fs::create_dir_all(&root);
            let _ = std::fs::rename(&old, free_name(&root, &stamp(t)));
        }
    }
}

/// The copy folders in `root`: hidden names are copies still being written (or left by a crash
/// while writing) and are not copies.
fn listed(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return vec![];
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect()
}

/// What `copy.json` in `path` says: session, sequence number, stamp, UTC milliseconds.
fn read_meta(path: &Path) -> Option<(String, u64, String, u64)> {
    let text = std::fs::read_to_string(path.join(META)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((
        v.get("session")?.as_str()?.to_string(),
        v.get("seq")?.as_u64()?,
        v.get("utc")?.as_str()?.to_string(),
        v.get("utc_ms")?.as_u64()?,
    ))
}

/// The copies of the project in `dir`, newest first (see [`newest_first`]); old single copies
/// are taken in first.
pub(crate) fn copies(dir: Option<&Path>) -> Vec<Copy> {
    migrate(dir);
    let belongs = dir.map(Path::to_path_buf);
    let mut legacy = vec![];
    let mut v = vec![];
    for path in listed(&copies_root(dir)) {
        match read_meta(&path) {
            Some((session, seq, stamp, ms)) => v.push(Copy {
                path,
                belongs: belongs.clone(),
                session,
                seq,
                stamp,
                written: std::time::UNIX_EPOCH + Duration::from_millis(ms),
            }),
            None => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let written = modified(&path.join("project.toml"))
                    .or_else(|| modified(&path))
                    .unwrap_or(std::time::UNIX_EPOCH);
                legacy.push(Copy {
                    path,
                    belongs: belongs.clone(),
                    session: LEGACY.into(),
                    seq: 0,
                    stamp: name,
                    written,
                });
            }
        }
    }
    // An older Tír's copies: one session, in the order of their names (their UTC times).
    legacy.sort_by(|a, b| a.stamp.cmp(&b.stamp));
    for (i, c) in legacy.iter_mut().enumerate() {
        c.seq = i as u64 + 1;
    }
    v.extend(legacy);
    newest_first(v)
}

/// `v` newest first: the sessions (per project folder) by their newest copy's UTC time, then
/// each session's copies by sequence number. File times play no part.
fn newest_first(mut v: Vec<Copy>) -> Vec<Copy> {
    let key = |c: &Copy| (c.belongs.clone(), c.session.clone());
    let mut newest: std::collections::HashMap<(Option<PathBuf>, String), String> =
        Default::default();
    for c in &v {
        let e = newest.entry(key(c)).or_default();
        if c.stamp > *e {
            *e = c.stamp.clone();
        }
    }
    v.sort_by(|a, b| {
        newest[&key(b)]
            .cmp(&newest[&key(a)])
            .then_with(|| key(b).cmp(&key(a)))
            .then_with(|| b.seq.cmp(&a.seq))
    });
    v
}

/// Write `project` (a copy of the open one, whose folder is `dir`, at `revision`) as a new
/// recovery copy of session `me`, then trim `me`'s copies of it. The new copy's folder.
pub(crate) fn write(
    mut project: Project,
    dir: Option<&Path>,
    me: &Session,
    revision: u64,
) -> anyhow::Result<PathBuf> {
    let root = copies_root(dir);
    std::fs::create_dir_all(&root)?;
    let now = SystemTime::now();
    let seq = me.next_seq();
    let utc = stamp(now);
    let tmp = root.join(format!(".writing-{}-{}", me.id, seq));
    // Only the project's own files: its lessons, assets and textures stay where they are.
    project.materials_error = None;
    let meta = serde_json::json!({
        "session": me.id,
        "project": dir.map(|d| d.to_string_lossy().into_owned()),
        "revision": revision,
        "seq": seq,
        "utc": utc,
        "utc_ms": now
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    });
    let written = project.save(&tmp).and_then(|()| {
        std::fs::write(tmp.join(META), serde_json::to_string_pretty(&meta)?)?;
        let to = free_name(&root, &format!("{utc}_{}", me.id));
        std::fs::rename(&tmp, &to)?;
        Ok(to)
    });
    if written.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let to = written?;
    trim(dir, me);
    Ok(to)
}

/// Trim session `me`'s own copies of the project in `dir`: see [`to_trim`]. No other
/// session's copy is touched.
pub(crate) fn trim(dir: Option<&Path>, me: &Session) {
    let own: Vec<Copy> = copies(dir)
        .into_iter()
        .filter(|c| c.session == me.id)
        .collect();
    let _ = remove(dir, to_trim(&own, SystemTime::now()));
}

/// Which of one session's `copies` (newest first) go at `now`: the [`KEEP`] newest stay (so
/// the newest always does), then the newest copy of each hour of age not already kept, for at
/// most [`KEEP_HOURLY`] hours; the rest go.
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

/// Delete `which` (copies of the project in `dir`), then the copies folder if it is left
/// empty.
fn remove(dir: Option<&Path>, which: Vec<Copy>) -> std::io::Result<()> {
    let mut first_err = None;
    for c in which {
        match std::fs::remove_dir_all(&c.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                first_err.get_or_insert(e);
            }
            _ => {}
        }
    }
    // Only an empty folder goes; one another session is writing into stays.
    let _ = std::fs::remove_dir(copies_root(dir));
    first_err.map_or(Ok(()), Err)
}

/// Session `me`'s own copies of the project in `dir` go (a clean save, or Discard on
/// "unsaved changes?"). No other session's copy is touched.
pub(crate) fn remove_own(dir: Option<&Path>, me: &Session) -> std::io::Result<()> {
    let own = copies(dir)
        .into_iter()
        .filter(|c| c.session == me.id)
        .collect();
    remove(dir, own)
}

/// Copy `c` (from elsewhere: recovered and saved, or Discard confirmed) goes with the older
/// copies of the same session in the same folder. No other copy is touched.
pub(crate) fn remove_with_older(c: &Copy) -> std::io::Result<()> {
    let dir = c.belongs.as_deref();
    let which = copies(dir)
        .into_iter()
        .filter(|o| o.session == c.session && o.seq <= c.seq)
        .collect();
    remove(dir, which)
}

/// Do `work` on a worker after `running` (a copy still being written, if any) is done, so
/// the copy cannot land in the middle; the UI never waits for the disk. The worker's handle,
/// to wait for at exit.
pub(crate) fn later(
    running: Option<Job<anyhow::Result<PathBuf>>>,
    work: impl FnOnce() + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let enter = crate::settings::same_home(|| ());
    std::thread::Builder::new()
        .name("tir-recovery".into())
        .spawn(move || {
            enter();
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
    /// The copy it was read from.
    pub copy: Copy,
}

impl Found {
    /// The project's name as the offer says it.
    pub(crate) fn name(&self) -> String {
        match &self.copy.belongs {
            Some(_) => self.project.meta.name.clone(),
            None => "an untitled project".into(),
        }
    }
}

/// Unsaved work from elsewhere: the newest copy that could be read, the other copies from
/// elsewhere (older), and the copies that could not be read.
pub(crate) struct Offer {
    pub found: Found,
    pub older: Vec<Copy>,
    pub skipped: Vec<String>,
}

impl Offer {
    /// The copy picked (0: the newest), if there is one.
    pub(crate) fn copy(&self, pick: usize) -> Option<&Copy> {
        match pick {
            0 => Some(&self.found.copy),
            i => self.older.get(i - 1),
        }
    }
}

/// Read copy `c`, pointed back at the project folder it belongs to.
pub(crate) fn load_copy(c: &Copy) -> anyhow::Result<Found> {
    let dir = c.belongs.as_deref();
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
        copy: c.clone(),
    })
}

/// The unsaved work from elsewhere for the project folders `dirs` (`None`: the untitled
/// copies), as session `me` sees it: every copy of a session that is neither `me` nor running,
/// newest first across all of `dirs`, the newest readable one offered. `None` when there are
/// none.
pub(crate) fn find(dirs: &[Option<&Path>], me: &Session) -> Option<Offer> {
    let mut seen: Vec<Option<&Path>> = vec![];
    let mut all = vec![];
    for d in dirs {
        if !seen.contains(d) {
            seen.push(*d);
            all.extend(copies(*d));
        }
    }
    let mut live: std::collections::HashMap<String, bool> = Default::default();
    all.retain(|c| {
        c.session != me.id
            && !*live
                .entry(c.session.clone())
                .or_insert_with(|| is_live(&c.session))
    });
    let elsewhere = newest_first(all);
    let mut skipped = vec![];
    for (i, c) in elsewhere.iter().enumerate() {
        match load_copy(c) {
            Ok(found) => {
                return Some(Offer {
                    found,
                    older: elsewhere[i + 1..].to_vec(),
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

/// What a finished autosave has to say.
#[derive(Debug, PartialEq)]
pub(crate) enum Said {
    /// [`FAILURES_BEFORE_NOTICE`] or more writes in a row failed; the last error.
    Failing { tries: u32, error: String },
    /// A write worked again after the failures were said.
    Working,
}

/// The app's autosave clock and the copy being written.
pub(crate) struct Autosave {
    session: Arc<Session>,
    job: Option<Job<anyhow::Result<PathBuf>>>,
    /// The revision the copy being written is of.
    writing_rev: Option<u64>,
    /// When the last copy was started (app time, seconds).
    last: f64,
    /// `Core::revision` of the last copy written, so an unchanged project is not written again.
    /// Set only once a write has worked.
    written_rev: Option<u64>,
    /// Writes failed in a row.
    failures: u32,
}

impl Autosave {
    pub(crate) fn new(session: Arc<Session>) -> Self {
        Autosave {
            session,
            job: None,
            writing_rev: None,
            last: 0.0,
            written_rev: None,
            failures: 0,
        }
    }

    /// Seconds to wait after the last start: the interval, or after failures a shorter
    /// back-off (5 s, 10 s, 20 s… up to the interval).
    fn wait_for(&self) -> f64 {
        match self.failures {
            0 => AUTOSAVE_SECONDS,
            f => (5.0 * 2f64.powi(f.min(8) as i32 - 1)).min(AUTOSAVE_SECONDS),
        }
    }

    /// Take a finished write's result.
    fn finished(&mut self, r: Result<(), String>) -> Option<Said> {
        let rev = self.writing_rev.take();
        match r {
            Ok(()) => {
                self.written_rev = rev;
                let said = (self.failures >= FAILURES_BEFORE_NOTICE).then_some(Said::Working);
                self.failures = 0;
                said
            }
            Err(error) => {
                self.failures += 1;
                (self.failures >= FAILURES_BEFORE_NOTICE).then_some(Said::Failing {
                    tries: self.failures,
                    error,
                })
            }
        }
    }

    /// Start a copy when the project has changes not in the last copy written and the
    /// interval (or after a failure, the back-off) has passed; `copy` makes the project to
    /// write and its folder. Returns what a finished copy had to say, once.
    pub(crate) fn tick(
        &mut self,
        now: f64,
        dirty: bool,
        revision: u64,
        copy: impl FnOnce() -> (Project, Option<PathBuf>),
    ) -> Option<Said> {
        let mut said = None;
        if let Some(job) = &self.job {
            let r = match job.poll() {
                Poll::Pending => return None,
                Poll::Done(Ok(_)) => Ok(()),
                Poll::Done(Err(e)) => Err(format!("{e:#}")),
                Poll::Stopped(e) => Err(e),
            };
            self.job = None;
            said = self.finished(r);
        }
        if dirty && self.written_rev != Some(revision) && now - self.last >= self.wait_for() {
            self.last = now;
            self.writing_rev = Some(revision);
            let (project, dir) = copy();
            let me = self.session.clone();
            self.job = Some(Job::spawn("tir-autosave", move |_| {
                write(project, dir.as_deref(), &me, revision)
            }));
        }
        said
    }

    /// The copy being written, if one is: a save or a removal waits for it on its worker.
    pub(crate) fn take_running(&mut self) -> Option<Job<anyhow::Result<PathBuf>>> {
        self.writing_rev = None;
        self.job.take()
    }

    /// The project was saved, replaced or discarded: start the clock again for the next one.
    pub(crate) fn reset(&mut self, now: f64) {
        self.last = now;
        self.written_rev = None;
        self.failures = 0;
    }

    /// Wait for the copy being written and take its result; the write's error, if any.
    #[cfg(test)]
    pub(crate) fn wait(&mut self) -> Option<String> {
        self.wait_said().1
    }

    /// [`Self::wait`], with what the result had to say.
    #[cfg(test)]
    pub(crate) fn wait_said(&mut self) -> (Option<Said>, Option<String>) {
        let Some(job) = self.job.take() else {
            return (None, None);
        };
        let r = match crate::jobs::wait(&job) {
            Poll::Done(Ok(_)) => Ok(()),
            Poll::Done(Err(e)) => Err(e.to_string()),
            Poll::Stopped(e) => Err(e),
            Poll::Pending => Err("still writing".into()),
        };
        let err = r.clone().err();
        (self.finished(r), err)
    }
}

#[cfg(test)]
mod tests;
