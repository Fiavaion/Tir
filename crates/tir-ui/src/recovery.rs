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
//! **Another computer.** When the Tír folder is synced between computers (OneDrive), a lock
//! taken on one cannot be seen on the other. A computer is known by a random id made once and
//! kept in the system's local application data, outside the (synced) Tír folder, so renaming
//! it or a new network address never changes it ([`machine`]); its name is kept beside, for
//! saying where a copy comes from. The open-project record names the computer and is rewritten
//! with every heartbeat; a session of another computer counts as running while that record is
//! younger than [`OTHER_HOST_SECONDS`]. Copies record their computer too: a copy made on
//! another computer is never deleted here. Discarding it, or saving the work recovered from
//! it, marks it as superseded instead (see below): it stays, offered only as an older copy.
//!
//! **Cut short.** `copy.json` is flushed to the disk before the copy is renamed into place;
//! if it still cannot be read, the copy's session is read from its folder name. A save that
//! supersedes copies first writes a marker (`.saved-<session>.json`) naming the newest
//! sequence number and the newest UTC time it supersedes, then deletes them (each renamed to a
//! hidden `.deleting-*` name first, finished by the next listing if cut short), then the
//! marker. A copy whose sequence number copy.json recorded is compared by it; one whose number
//! is only worked out (an older Tír's, or an unreadable copy.json) by its UTC time, so a
//! marker left behind never covers a newer copy. Copies a marker covers are never offered as
//! unsaved work; File > Recover Unsaved Work lists them after it, as older copies. At
//! start-up, these are removed once older than [`LEFTOVER_SECONDS`]: heartbeats, records and
//! half-written copies of sessions no longer running, markers whose copies are all gone, and
//! temporary files of cut-short writes.
//!
//! **"Start from this".** Such a copy is untitled until its first save, so its copies are the
//! untitled ones, offered at launch like any other. Its lessons and assets wait in a staging
//! folder (`copy-<session>-<n>.tir`); its copies record that folder, and recovering one brings
//! the folder back for the first save to copy them from. At start-up, staging folders of
//! sessions no longer running that no untitled copy records are removed once old.
//!
//! An idle window draws no frames: the app asks for one when the next copy, retry or
//! heartbeat is due. A failed autosave is not counted as written: it is tried again sooner (a
//! back-off up to [`AUTOSAVE_SECONDS`]) and a notice says so after [`FAILURES_BEFORE_NOTICE`]
//! failures in a row. A `.tir-recovery` folder without copies counts as none, and is removed
//! once the last copy in it is deleted.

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

/// A session on another computer (the Tír folder synced, say by OneDrive) counts as running
/// while its open-project record was rewritten this recently.
pub(crate) const OTHER_HOST_SECONDS: u64 = 180;

/// Left-overs of ended sessions (heartbeats, half-written copies) older than this are removed
/// at start-up.
pub(crate) const LEFTOVER_SECONDS: u64 = 300;

/// This computer, as sessions and copies record it.
pub(crate) struct Machine {
    /// A random id made once and kept outside the Tír folder (which may be synced to other
    /// computers), so renaming the computer or a new network address never changes it.
    pub id: String,
    /// Its name, for saying where a copy comes from.
    pub name: String,
}

/// This computer ([`Machine`]).
pub(crate) fn machine() -> &'static Machine {
    static M: std::sync::OnceLock<Machine> = std::sync::OnceLock::new();
    M.get_or_init(|| {
        let name = machine_name();
        let id = machine_id_file()
            .and_then(|f| {
                let kept = std::fs::read_to_string(&f)
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| s.len() >= 16);
                kept.or_else(|| {
                    let id = new_id();
                    std::fs::create_dir_all(f.parent()?).ok()?;
                    write_atomic(&f, &id).ok()?;
                    Some(id)
                })
            })
            // Nowhere to keep an id: the name is the best there is.
            .unwrap_or_else(|| format!("name:{name}"));
        Machine { id, name }
    })
}

/// This computer's id ([`Machine::id`]).
pub(crate) fn host() -> &'static str {
    &machine().id
}

/// Whether a recorded computer `h` is this one: its id, or (copies of an earlier build of
/// this change recorded the name) its name.
fn is_this_machine(h: &str) -> bool {
    let m = machine();
    h == m.id || h == m.name
}

/// Where this computer's id is kept: the system's local (never synced) application data, not
/// the Tír folder. In tests, the test run's own temporary folder.
fn machine_id_file() -> Option<PathBuf> {
    #[cfg(test)]
    {
        Some(
            std::env::temp_dir()
                .join(format!("tir-ui-tests-{}", std::process::id()))
                .join("machine-id"),
        )
    }
    #[cfg(all(not(test), windows))]
    {
        std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("Tir").join("machine-id"))
    }
    #[cfg(all(not(test), target_os = "macos"))]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library/Application Support/Tir")
                .join("machine-id")
        })
    }
    #[cfg(all(not(test), not(windows), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|b| b.join("Tir").join("machine-id"))
    }
}

/// This computer's name: COMPUTERNAME on Windows, the local host name on macOS
/// (`scutil --get LocalHostName`), else HOSTNAME or `hostname`.
fn machine_name() -> String {
    let run = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let name = if cfg!(windows) {
        env("COMPUTERNAME")
    } else if cfg!(target_os = "macos") {
        run("scutil", &["--get", "LocalHostName"])
    } else {
        env("HOSTNAME")
    };
    name.or_else(|| run("hostname", &[]))
        .unwrap_or_else(|| "this computer".into())
}

/// Whether `name` is the temporary file of a [`write_atomic`] (left behind if it was cut short).
fn is_write_temp(name: &str) -> bool {
    name.starts_with("..") && name.ends_with(".writing")
}

/// Write `text` to `to` whole: a hidden file beside it, flushed to the disk, renamed into place.
fn write_atomic(to: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let name = to
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = to.with_file_name(format!(".{name}.writing"));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, to)
}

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
    /// The computer it runs on ([`host`]), and its name.
    host: String,
    host_name: String,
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
        Self::start_on(host(), &machine().name)
    }

    /// A session as if run on the computer `host` called `host_name` (tests of a Tír folder
    /// synced between two).
    fn start_on(host: &str, host_name: &str) -> Arc<Session> {
        let id = new_id();
        let home = recovery_home();
        let live = Self::hold(&home, &id);
        let s = Arc::new(Session {
            id,
            host: host.into(),
            host_name: host_name.into(),
            home,
            seq: AtomicU64::new(0),
            live: Mutex::new(live),
            beat: Mutex::new(Instant::now()),
            open: Mutex::new(None),
        });
        s.note_open(None);
        s
    }

    #[cfg(test)]
    pub(crate) fn start_on_host(host: &str) -> Arc<Session> {
        Self::start_on(host, host)
    }

    /// Record that the project in `dir` (`None`: untitled) is the one open now, for other
    /// windows to see (see [`in_use_elsewhere`]). Written only when it changed (and with every
    /// heartbeat, see [`Self::beat`]).
    pub(crate) fn note_open(&self, dir: Option<&Path>) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if open.as_ref().is_some_and(|o| o.as_deref() == dir) {
            return;
        }
        if self.write_open(dir).is_ok() {
            *open = Some(dir.map(Path::to_path_buf));
        }
    }

    /// Write the open-project record whole (never read half-written): the project folder and
    /// this computer's name. Its modification time is the heartbeat other computers see.
    fn write_open(&self, dir: Option<&Path>) -> std::io::Result<()> {
        let text = serde_json::json!({
            "project": dir.map(|d| d.to_string_lossy().into_owned()),
            "host": self.host,
            "host_name": self.host_name,
        })
        .to_string();
        std::fs::create_dir_all(&self.home)?;
        write_atomic(&open_record(&self.home, &self.id), &text)
    }

    /// The last sequence number given to a copy.
    fn last_seq(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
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

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Refresh the heartbeat when [`BEAT_SECONDS`] have passed (made again if it was removed),
    /// and rewrite the open-project record, whose time another computer reads.
    pub(crate) fn beat(&self) {
        let mut last = self.beat.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed() < Duration::from_secs(BEAT_SECONDS) {
            return;
        }
        *last = Instant::now();
        let open = self.open.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let _ = self.write_open(open.flatten().as_deref());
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

/// The computer session `id` runs on and when it last rewrote its open-project record.
fn session_host(home: &Path, id: &str) -> Option<(String, Option<SystemTime>)> {
    let p = open_record(home, id);
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()?;
    Some((v.get("host")?.as_str()?.to_string(), modified(&p)))
}

/// Whether session `id` is running now. On this computer: it holds its heartbeat locked (where
/// files cannot be locked, its heartbeat is fresh). On another computer sharing the Tír folder
/// (its lock cannot be seen from here): its open-project record was rewritten within
/// [`OTHER_HOST_SECONDS`].
pub(crate) fn is_live(id: &str) -> bool {
    if id == LEGACY {
        return false;
    }
    let home = recovery_home();
    if let Some((h, t)) = session_host(&home, id)
        && !is_this_machine(&h)
    {
        // A time in the future (clocks apart) counts as fresh: such a session's copies are
        // only ever kept, never deleted, so erring towards "running" loses nothing.
        return t.is_some_and(|t| {
            SystemTime::now()
                .duration_since(t)
                .map_or(true, |d| d.as_secs() < OTHER_HOST_SECONDS)
        });
    }
    let p = heartbeat(&home, id);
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
    /// The computer it was written on (its [`Machine::id`]) and that computer's name, when
    /// recorded.
    pub host: Option<String>,
    pub host_name: Option<String>,
    /// Whether `seq` is the one its copy.json recorded. Otherwise (an older Tír's copy, or an
    /// unreadable copy.json) it is worked out from the listing, and only its UTC time is sure.
    pub seq_known: bool,
    /// The "Start from this" staging folder its project read its lessons and assets from, for
    /// an untitled copy of one.
    pub staging: Option<PathBuf>,
    /// Its project was saved after it (a save whose clean-up was cut short): not unsaved work,
    /// only an older copy (see [`supersede`]).
    pub superseded: bool,
}

impl Copy {
    /// Its place among its session's copies (sequence number, then UTC time): higher is newer.
    fn order(&self) -> (u64, &str) {
        (self.seq, &self.stamp)
    }

    /// The other computer it was written on, if not this one. Such a copy is never deleted
    /// here.
    pub(crate) fn other_host(&self) -> Option<&str> {
        let h = self.host.as_deref().filter(|h| !is_this_machine(h))?;
        Some(self.host_name.as_deref().unwrap_or(h))
    }
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// `t` as a UTC time a folder can be named by, sorting as it should: 2026-11-05T09-30-00.123Z.
pub(crate) fn stamp(t: SystemTime) -> String {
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

/// What `copy.json` in `path` says.
struct Meta {
    session: String,
    seq: u64,
    utc: String,
    ms: u64,
    host: Option<String>,
    host_name: Option<String>,
    staging: Option<PathBuf>,
}

fn read_meta(path: &Path) -> Option<Meta> {
    let text = std::fs::read_to_string(path.join(META)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(Meta {
        session: v.get("session")?.as_str()?.to_string(),
        seq: v.get("seq")?.as_u64()?,
        utc: v.get("utc")?.as_str()?.to_string(),
        ms: v.get("utc_ms")?.as_u64()?,
        host: v.get("host").and_then(|h| h.as_str()).map(String::from),
        host_name: v
            .get("host_name")
            .and_then(|h| h.as_str())
            .map(String::from),
        staging: v.get("staging").and_then(|h| h.as_str()).map(PathBuf::from),
    })
}

/// The UTC stamp and session id in a copy's folder name, `<UTC>_<session>` (or
/// `<UTC>_<session>-N`), for a copy whose `copy.json` cannot be read.
fn parse_name(name: &str) -> Option<(String, String)> {
    let (utc, rest) = name.rsplit_once('_')?;
    let id = rest.split('-').next()?;
    (id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| (utc.to_string(), id.to_string()))
}

/// The marker a save leaves while it deletes the copies it supersedes (see [`supersede`]).
fn marker(dir: Option<&Path>, session: &str) -> PathBuf {
    let s = if session.is_empty() {
        "legacy"
    } else {
        session
    };
    copies_root(dir).join(format!(".saved-{s}.json"))
}

/// What a save superseded of one session: its copies up to sequence number `seq` (of those
/// whose copy.json recorded one) and, for copies whose number is only worked out, up to the
/// UTC time `newest`.
#[derive(Clone, Debug)]
struct Mark {
    seq: u64,
    newest: String,
}

impl Mark {
    /// The mark covering `which` (copies of one session).
    fn of(which: &[Copy]) -> Mark {
        Mark {
            seq: which
                .iter()
                .filter(|c| c.seq_known)
                .map(|c| c.seq)
                .max()
                .unwrap_or(0),
            newest: which
                .iter()
                .map(|c| c.stamp.clone())
                .max()
                .unwrap_or_default(),
        }
    }

    fn covers(&self, c: &Copy) -> bool {
        if c.seq_known {
            c.seq <= self.seq
        } else {
            c.stamp <= self.newest
        }
    }
}

/// The marks a save left, per session, in `root`.
fn markers(root: &Path) -> std::collections::HashMap<String, Mark> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Default::default();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let s = name.strip_prefix(".saved-")?.strip_suffix(".json")?;
            let session = if s == "legacy" { LEGACY } else { s }.to_string();
            let v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
            let newest = v
                .get("newest")
                .or_else(|| v.get("utc"))?
                .as_str()?
                .to_string();
            Some((
                session,
                Mark {
                    seq: v.get("seq")?.as_u64()?,
                    newest,
                },
            ))
        })
        .collect()
}

/// Finish deletions another clean-up started: folders renamed `.deleting-*` in `root`.
fn sweep(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().starts_with(".deleting-") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// The copies of the project in `dir`, newest first (see [`newest_first`]); old single copies
/// are taken in first, and deletions cut short are finished.
pub(crate) fn copies(dir: Option<&Path>) -> Vec<Copy> {
    migrate(dir);
    let root = copies_root(dir);
    sweep(&root);
    let belongs = dir.map(Path::to_path_buf);
    let mut legacy = vec![];
    let mut named = vec![];
    let mut v = vec![];
    for path in listed(&root) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let fallback = || {
            modified(&path.join("project.toml"))
                .or_else(|| modified(&path))
                .unwrap_or(std::time::UNIX_EPOCH)
        };
        let copy = |session: String, seq, stamp, written| Copy {
            path: path.clone(),
            belongs: belongs.clone(),
            session,
            seq,
            stamp,
            written,
            host: None,
            host_name: None,
            seq_known: false,
            staging: None,
            superseded: false,
        };
        match (read_meta(&path), parse_name(&name)) {
            (Some(m), _) => v.push(Copy {
                host: m.host,
                host_name: m.host_name,
                seq_known: true,
                staging: m.staging,
                ..copy(
                    m.session,
                    m.seq,
                    m.utc,
                    std::time::UNIX_EPOCH + Duration::from_millis(m.ms),
                )
            }),
            // Its copy.json is unreadable: whose it is still shows in its name.
            (None, Some((utc, id))) => named.push(copy(id, 0, utc, fallback())),
            (None, None) => legacy.push(copy(LEGACY.into(), 0, name, fallback())),
        }
    }
    // Placed among its session's copies by its UTC time: after the ones written before it.
    for c in &mut named {
        c.seq = v
            .iter()
            .filter(|o| o.session == c.session && o.stamp <= c.stamp)
            .map(|o| o.seq)
            .max()
            .unwrap_or(0);
    }
    v.extend(named);
    // An older Tír's copies: one session, in the order of their names (their UTC times).
    legacy.sort_by(|a, b| a.stamp.cmp(&b.stamp));
    for (i, c) in legacy.iter_mut().enumerate() {
        c.seq = i as u64 + 1;
    }
    v.extend(legacy);
    let saved = markers(&root);
    for c in &mut v {
        c.superseded = saved.get(&c.session).is_some_and(|m| m.covers(c));
    }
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
            .then_with(|| b.order().cmp(&a.order()))
    });
    v
}

/// Write `project` (a copy of the open one, whose folder is `dir`, at `revision`) as a new
/// recovery copy of session `me`, then trim `me`'s copies of it. The new copy's folder.
#[cfg(test)]
pub(crate) fn write(
    project: Project,
    dir: Option<&Path>,
    me: &Session,
    revision: u64,
) -> anyhow::Result<PathBuf> {
    write_staged(project, dir, me, revision, None)
}

/// [`write`] of an untitled "Start from this" copy, whose lessons and assets are still in the
/// staging folder `staging`: the copy records it, so recovering it brings the folder back.
pub(crate) fn write_staged(
    mut project: Project,
    dir: Option<&Path>,
    me: &Session,
    revision: u64,
    staging: Option<&Path>,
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
        "host": me.host,
        "host_name": me.host_name,
        "staging": staging.map(|s| s.to_string_lossy().into_owned()),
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
        // On the disk before the copy is renamed into place.
        write_atomic(&tmp.join(META), &serde_json::to_string_pretty(&meta)?)?;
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
/// empty. Each copy is first renamed to a hidden `.deleting-*` name, in one step, so a
/// deletion cut short never leaves part of a copy that looks whole; the next listing finishes
/// it. A copy written on another computer is never deleted here.
fn remove(dir: Option<&Path>, which: Vec<Copy>) -> std::io::Result<()> {
    let root = copies_root(dir);
    let mut first_err = None;
    for c in which.into_iter().filter(|c| c.other_host().is_none()) {
        let name = c
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let hidden = root.join(format!(".deleting-{name}"));
        // Once renamed, the copy is gone from every listing: the deletion is done as far as
        // anyone can see. Removing its files may clash with another session's listing finishing
        // the same deletion ([`sweep`]); whatever is left, the next listing removes.
        let gone = std::fs::rename(&c.path, &hidden).map(|()| {
            let _ = std::fs::remove_dir_all(&hidden);
        });
        match gone {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                first_err.get_or_insert(e);
            }
            _ => {}
        }
    }
    // Only an empty folder goes; one another session is writing into stays.
    let _ = std::fs::remove_dir(&root);
    first_err.map_or(Ok(()), Err)
}

/// The copies of `session` in the project in `dir` up to `upto` (sequence number, UTC time)
/// are superseded by a save: a marker saying so is written first, then they are deleted, then
/// the marker. A clean-up cut short leaves the marker, and the copies it names are never again
/// offered as unsaved work, only as older copies.
///
/// The marker records the newest sequence number superseded and the newest UTC time, so it
/// holds for copies whose number is only worked out ([`Copy::seq_known`]). Copies written on
/// another computer are never deleted here: they stay, and the marker with them, so they are
/// offered only as older copies, on every computer.
pub(crate) fn supersede(
    dir: Option<&Path>,
    session: &str,
    upto: (u64, &str),
) -> std::io::Result<()> {
    let all = copies(dir);
    let which: Vec<Copy> = all
        .iter()
        .filter(|c| c.session == session && c.order() <= upto)
        .cloned()
        .collect();
    if which.is_empty() {
        return Ok(());
    }
    let mark = marker(dir, session);
    let mut m = Mark::of(&which);
    if let Some(had) = markers(&copies_root(dir)).remove(session) {
        m.seq = m.seq.max(had.seq);
        m.newest = m.newest.max(had.newest);
    }
    write_atomic(
        &mark,
        &serde_json::json!({ "seq": m.seq, "newest": m.newest }).to_string(),
    )?;
    let kept_elsewhere = which.iter().any(|c| c.other_host().is_some());
    remove(dir, which)?;
    if kept_elsewhere {
        return Ok(());
    }
    match std::fs::remove_file(&mark) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let _ = std::fs::remove_dir(copies_root(dir));
    Ok(())
}

/// Session `me`'s own copies of the project in `dir` go (a clean save, or Discard on
/// "unsaved changes?"). No other session's copy is touched.
pub(crate) fn remove_own(dir: Option<&Path>, me: &Session) -> std::io::Result<()> {
    // "~" sorts after every UTC time: all its copies so far.
    supersede(dir, &me.id, (me.last_seq(), "~"))
}

/// Copy `c` (from elsewhere: recovered and saved, or Discard confirmed) goes with the older
/// copies of the same session in the same folder. No other copy is touched. A copy written on
/// another computer is kept, marked as superseded (see [`supersede`]).
pub(crate) fn remove_with_older(c: &Copy) -> std::io::Result<()> {
    supersede(c.belongs.as_deref(), &c.session, c.order())
}

/// Remove what ended sessions left, older than [`LEFTOVER_SECONDS`]: heartbeats and
/// open-project records of sessions not running; in the copies of the project folders `dirs`
/// (`None`: untitled), half-written copies (`.writing-*`) of sessions not running and save
/// markers whose copies are all gone; temporary files of cut-short writes; and "Start from
/// this" staging folders of sessions not running that no untitled copy needs. Deletions cut
/// short are finished. Run at start-up, on a worker.
pub(crate) fn tidy_leftovers(dirs: &[Option<&Path>]) {
    let old = |p: &Path| {
        modified(p)
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|d| d.as_secs() > LEFTOVER_SECONDS)
    };
    if let Ok(entries) = std::fs::read_dir(recovery_home()) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if is_write_temp(&name) {
                if old(&e.path()) {
                    let _ = std::fs::remove_file(e.path());
                }
                continue;
            }
            let Some(id) = name
                .strip_prefix(".session-")
                .and_then(|n| n.split('.').next())
            else {
                continue;
            };
            if old(&e.path()) && !is_live(id) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    for d in dirs {
        let root = copies_root(*d);
        sweep(&root);
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if is_write_temp(&name) {
                if old(&e.path()) {
                    let _ = std::fs::remove_file(e.path());
                }
                continue;
            }
            if let Some(s) = name
                .strip_prefix(".saved-")
                .and_then(|n| n.strip_suffix(".json"))
            {
                let session = if s == "legacy" { LEGACY } else { s };
                if old(&e.path()) && !copies(*d).iter().any(|c| c.session == session) {
                    let _ = std::fs::remove_file(e.path());
                }
                continue;
            }
            let Some((id, _)) = name
                .strip_prefix(".writing-")
                .and_then(|n| n.rsplit_once('-'))
            else {
                continue;
            };
            if old(&e.path()) && !is_live(id) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    tidy_staging();
}

/// Remove "Start from this" staging folders (`copy-<session>-<n>.tir`) of sessions not
/// running, older than [`LEFTOVER_SECONDS`], that no untitled copy was made from (such a copy
/// brings its staging folder back when it is recovered).
fn tidy_staging() {
    let Ok(entries) = std::fs::read_dir(crate::presets::staging_root()) else {
        return;
    };
    let needed: Vec<PathBuf> = copies(None).into_iter().filter_map(|c| c.staging).collect();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name
            .strip_prefix("copy-")
            .and_then(|n| n.split('-').next())
            .filter(|id| id.len() == 16)
        else {
            continue;
        };
        let p = e.path();
        let old = modified(&p)
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|d| d.as_secs() > LEFTOVER_SECONDS);
        if old && !is_live(id) && !needed.contains(&p) {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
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
                // A copy carries no frozen results (they are large and do not change while
                // frozen): the project's own saved ones serve the nodes still frozen in it
                // as the same kind of node. The next save keeps them.
                let nodes = &project.graph.nodes;
                project.frozen = own
                    .frozen
                    .into_iter()
                    .filter(|(id, _)| {
                        nodes.get(id).is_some_and(|n| {
                            n.frozen
                                && own.graph.nodes.get(id).map(|o| &o.type_id) == Some(&n.type_id)
                        })
                    })
                    .collect();
                project.frozen_warnings = own.frozen_warnings;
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
/// newest first across all of `dirs`, the newest readable one offered. Copies a save
/// superseded (its clean-up cut short) are not unsaved work and are left out. `None` when there
/// are none.
pub(crate) fn find(dirs: &[Option<&Path>], me: &Session) -> Option<Offer> {
    find_with(dirs, me, false)
}

/// [`find`] for File > Recover Unsaved Work: with the copies a save superseded too, after the
/// unsaved ones, as older copies.
pub(crate) fn find_all(dirs: &[Option<&Path>], me: &Session) -> Option<Offer> {
    find_with(dirs, me, true)
}

fn find_with(dirs: &[Option<&Path>], me: &Session, superseded_too: bool) -> Option<Offer> {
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
            && (superseded_too || !c.superseded)
            && !*live
                .entry(c.session.clone())
                .or_insert_with(|| is_live(&c.session))
    });
    let mut elsewhere = newest_first(all);
    // Unsaved work first; copies a save superseded after it.
    elsewhere.sort_by_key(|c| c.superseded);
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
    /// The open project's "Start from this" staging folder, if it has one (see
    /// [`write_staged`]).
    pub(crate) staging: Option<PathBuf>,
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
            staging: None,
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
            let (me, staging) = (self.session.clone(), self.staging.clone());
            self.job = Some(Job::spawn("tir-autosave", move |_| {
                write_staged(project, dir.as_deref(), &me, revision, staging.as_deref())
            }));
        }
        said
    }

    /// Seconds until [`Self::tick`] has work, at app time `now`, for a project `dirty` at
    /// `revision`: a copy being written (polled soon), a copy due (the interval or the
    /// back-off after a failure), or nothing (`None`: clean, or this revision is written).
    pub(crate) fn due_in(&self, now: f64, dirty: bool, revision: u64) -> Option<f64> {
        if self.job.is_some() {
            return Some(0.25);
        }
        (dirty && self.written_rev != Some(revision))
            .then(|| (self.last + self.wait_for() - now).max(0.0))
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
