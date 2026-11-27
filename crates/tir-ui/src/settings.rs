//! Per-user settings, kept outside any project (~/Documents/Tir/settings.toml).
//!
//! Every reader and writer of the file goes through one in-memory copy: a write changes the
//! copy and writes the file whole (to a temporary file, then renamed over it), and a read uses
//! the copy unless the file changed on disk since. A write that fails is remembered with a
//! number, so the app shows it once (see [`error_since`]); nothing about settings ever stops
//! the app.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use crate::Mode;

/// The settings file's top-level keys, in one place.
pub(crate) mod keys {
    pub const MODE: &str = "mode";
    pub const PREVIEW_RES: &str = "preview_res";
    pub const TEXTURED_PREVIEW: &str = "textured_preview";
    pub const SETTINGS_ON_NODES: &str = "settings_on_nodes";
    /// The details panel's sections open or closed per node type.
    pub const DETAILS_SECTIONS: &str = "details_sections";
    /// The old single "More settings" fold per node type, read once to migrate it.
    pub const MORE_SETTINGS: &str = "more_settings";
    pub const SHOW_SCENE_PICKER: &str = "show_scene_picker";
    pub const RECENT: &str = "recent";
    /// The `[assistant]` table (written whole from `tir_ai::AiSettings`).
    pub const ASSISTANT: &str = "assistant";
}

/// The settings-file key of View ▸ Settings on nodes.
pub(crate) const SETTINGS_ON_NODES: &str = keys::SETTINGS_ON_NODES;

/// The app's own folder, ~/Documents/Tir: the settings file, the Recipes, Scenes and Advanced
/// lessons it writes out, My Presets and unsaved untitled work.
#[cfg(not(test))]
pub(crate) fn tir_home() -> PathBuf {
    tir_core::folders::tir_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("Documents").join("Tir"))
}

/// In tests, a folder of this test run's own in the system's temporary folder, so no test
/// ever reads or rewrites the owner's settings, recent list, Recipes, Scenes or presets. A test
/// app has a folder of its own inside it ([`set_test_home`]), so tests running side by side
/// never see each other's sessions, recovery copies, settings or Recipes.
#[cfg(test)]
pub(crate) fn tir_home() -> PathBuf {
    TEST_HOME
        .with(|h| h.borrow().clone())
        .unwrap_or_else(test_run_home)
}

#[cfg(test)]
fn test_run_home() -> PathBuf {
    std::env::temp_dir()
        .join(format!("tir-ui-tests-{}", std::process::id()))
        .join("Tir")
}

#[cfg(test)]
thread_local! {
    /// The Tír folder of the test app on this thread, if one was made here.
    static TEST_HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// A new Tír folder of its own for the calling test thread (and the workers it starts, see
/// [`same_home`]): `app-N/Tir` inside the test run's folder. Tests only.
#[cfg(test)]
pub(crate) fn set_test_home() -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let home = test_run_home()
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!("app-{n}"))
        .join("Tir");
    TEST_HOME.with(|h| *h.borrow_mut() = Some(home.clone()));
    home
}

/// `f`, to run on another thread with the calling thread's Tír folder (in tests, a test app's
/// own; otherwise there is only one, and `f` is run as it is).
pub(crate) fn same_home<T>(f: impl FnOnce() -> T + Send) -> impl FnOnce() -> T + Send {
    #[cfg(test)]
    {
        let home = TEST_HOME.with(|h| h.borrow().clone());
        move || {
            TEST_HOME.with(|h| *h.borrow_mut() = home);
            f()
        }
    }
    #[cfg(not(test))]
    f
}

/// Per-user settings, kept outside any project (~/Documents/Tir/settings.toml).
pub(crate) fn settings_path() -> PathBuf {
    tir_home().join("settings.toml")
}

/// The file as last read or written, and how it looked on disk then.
struct Store {
    path: PathBuf,
    table: toml::Table,
    /// Modification time and length when read or written; anything else means another
    /// program changed the file, and it is read again.
    stamp: Option<(SystemTime, u64)>,
    /// The file could not be parsed when it was read: the next write keeps it as `.bak`.
    malformed: bool,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

/// The newest write failure, numbered so each app shows each failure once.
static LAST_ERROR: Mutex<(u64, String)> = Mutex::new((0, String::new()));

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The store for `path`, read again when it holds another file or the file changed.
fn store_for<'a>(slot: &'a mut Option<Store>, path: &Path) -> &'a mut Store {
    let fresh = slot
        .as_ref()
        .is_some_and(|s| s.path == path && s.stamp == stamp(path));
    if !fresh {
        *slot = None;
    }
    slot.get_or_insert_with(|| {
        let (table, malformed) = match std::fs::read_to_string(path) {
            Ok(s) => match s.parse::<toml::Table>() {
                Ok(t) => (t, false),
                Err(_) => (toml::Table::new(), true),
            },
            Err(_) => (toml::Table::new(), false),
        };
        Store {
            path: path.to_path_buf(),
            table,
            stamp: stamp(path),
            malformed,
        }
    })
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Read the settings file as a TOML table; a missing or malformed file reads as empty.
pub(crate) fn read_settings(path: &Path) -> toml::Table {
    let mut slot = lock(&STORE);
    store_for(&mut slot, path).table.clone()
}

/// Set one top-level key (`value` is a TOML literal such as `"standard"` in quotes, `true` or
/// `1024`), keeping every other key and table. A failure is shown once by the app.
pub(crate) fn save_setting(key: &str, value: &str) {
    save_setting_at(&settings_path(), key, value);
}

pub(crate) fn save_setting_at(p: &Path, key: &str, value: &str) {
    match format!("v = {value}")
        .parse::<toml::Table>()
        .ok()
        .and_then(|t| t.get("v").cloned())
    {
        Some(v) => {
            let _ = set_value_at(p, key, v);
        }
        None => record_error(format!("the setting {key} = {value} is not valid TOML")),
    }
}

/// Set one top-level key to `value` in the settings file. A failure is shown once by the app.
pub(crate) fn set_value(key: &str, value: toml::Value) {
    let _ = set_value_at(&settings_path(), key, value);
}

/// Set `key` in the settings file at `p`, keeping every other key and table. Rewriting drops
/// comments, so the first original is kept as `settings.toml.bak`; a file that could not be
/// parsed is always kept there before it is replaced, so nothing is lost.
pub(crate) fn set_value_at(p: &Path, key: &str, value: toml::Value) -> Result<(), String> {
    let r = write_value(p, key, value);
    if let Err(e) = &r {
        record_error(e.clone());
    }
    r
}

fn write_value(p: &Path, key: &str, value: toml::Value) -> Result<(), String> {
    let mut slot = lock(&STORE);
    let store = store_for(&mut slot, p);
    let what = |e: &dyn std::fmt::Display| format!("{}: {e}", p.display());
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| what(&e))?;
    }
    if p.exists() {
        backup(p, store.malformed).map_err(|e| what(&e))?;
    }
    let mut table = store.table.clone();
    table.insert(key.to_string(), value);
    let text = toml::to_string(&table).map_err(|e| what(&e))?;
    let tmp = p.with_extension("toml.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, p))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            what(&e)
        })?;
    store.table = table;
    store.malformed = false;
    store.stamp = stamp(p);
    Ok(())
}

/// Keep a copy of the file as `<name>.bak`: always with `overwrite`, else only the first time.
fn backup(p: &Path, overwrite: bool) -> std::io::Result<()> {
    let mut name = p.as_os_str().to_owned();
    name.push(".bak");
    let bak = PathBuf::from(name);
    if overwrite || !bak.exists() {
        std::fs::copy(p, bak)?;
    }
    Ok(())
}

pub(crate) fn record_error(e: String) {
    let mut last = lock(&LAST_ERROR);
    last.0 += 1;
    last.1 = e;
}

/// The newest settings write failure after the one numbered `seen`, with its number.
pub(crate) fn error_since(seen: u64) -> Option<(u64, String)> {
    let last = lock(&LAST_ERROR);
    (last.0 > seen).then(|| last.clone())
}

pub(crate) fn mode_from(table: &toml::Table) -> Mode {
    Mode::from_key(table.get(keys::MODE).and_then(|v| v.as_str()).unwrap_or(""))
}

/// The saved mode (`TIR_MODE` overrides it, see [`crate::dev`]).
pub fn load_mode() -> Mode {
    if let Some(v) = &crate::dev::overrides().mode {
        return Mode::from_key(v);
    }
    mode_from(&read_settings(&settings_path()))
}

pub fn save_mode(mode: Mode) {
    set_value(keys::MODE, toml::Value::String(mode.key().into()));
}

/// The preview resolution saved in the settings file (default 1024, the size this computer
/// cooks a Recipe at in a couple of seconds; a 256² pass shows first).
pub fn load_preview_res() -> u32 {
    preview_res_from(&read_settings(&settings_path()))
}

/// The sizes the Preview resolution menu offers.
pub const PREVIEW_RESOLUTIONS: [u32; 5] = [256, 512, 1024, 2048, 4096];

/// The one-off size of the "Preview at 8K" button.
pub const BIG_PREVIEW_RES: u32 = 8192;

pub(crate) fn preview_res_from(table: &toml::Table) -> u32 {
    table
        .get(keys::PREVIEW_RES)
        .and_then(|v| v.as_integer())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|r| PREVIEW_RESOLUTIONS.contains(r))
        .unwrap_or(1024)
}

pub(crate) fn textured_preview_from(table: &toml::Table) -> bool {
    table
        .get(keys::TEXTURED_PREVIEW)
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// View ▸ Textured preview, saved in the settings file (default on).
pub fn load_textured_preview() -> bool {
    textured_preview_from(&read_settings(&settings_path()))
}

pub(crate) fn settings_on_nodes_from(table: &toml::Table) -> bool {
    table
        .get(SETTINGS_ON_NODES)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// View ▸ Settings on nodes: each canvas node shows its key settings (default off: the
/// details panel is the one place to edit; a saved choice is kept).
pub fn load_settings_on_nodes() -> bool {
    settings_on_nodes_from(&read_settings(&settings_path()))
}

/// View ▸ Textured preview was switched. With a material, the cook worker is asked again so it
/// decodes the textures (on) or stops (off). That has its own revision, not `cook_rev`: the
/// terrain did not change, so nothing is pushed to Unreal.
pub(crate) fn textured_preview_changed(core: &crate::Core, textured_rev: &mut u64) {
    if core.project.materials.is_some() {
        *textured_rev += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Core;
    use tir_project::Project;

    const SAMPLE: &str = "recent = [\"/a/one.tir\", \"/b/two.tir\"]\nmode = \"learning\"\n\n[assistant]\nmode = \"local\"\nmodel = \"llama\"\n";

    #[test]
    fn the_saved_preview_size_allows_4k_and_nothing_bigger() {
        let size = |v: &str| preview_res_from(&format!("preview_res = {v}").parse().unwrap());
        assert_eq!(size("4096"), 4096);
        assert_eq!(size("2048"), 2048);
        assert_eq!(size("8192"), 1024);
        assert_eq!(size("300"), 1024);
        assert_eq!(preview_res_from(&toml::Table::new()), 1024);
    }

    #[test]
    fn save_keeps_other_keys_tables_and_recent() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, SAMPLE).unwrap();
        save_setting_at(&p, "mode", "\"standard\"");
        save_setting_at(&p, "preview_res", "512");
        let t = read_settings(&p);
        assert_eq!(mode_from(&t), Mode::Standard);
        assert_eq!(t["preview_res"].as_integer(), Some(512));
        assert_eq!(t["recent"].as_array().unwrap().len(), 2);
        assert_eq!(t["assistant"]["mode"].as_str(), Some("local"));
        assert_eq!(t["assistant"]["model"].as_str(), Some("llama"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings.toml.bak")).unwrap(),
            SAMPLE
        );
    }

    #[test]
    fn every_mode_round_trips_through_the_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, SAMPLE).unwrap();
        for m in Mode::ALL {
            save_setting_at(&p, "mode", &format!("\"{}\"", m.key()));
            assert_eq!(mode_from(&read_settings(&p)), m);
        }
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains("mode = \"advanced\"")
        );
        assert_eq!(
            Mode::from_key("expert"),
            Mode::Learning,
            "unknown falls back"
        );
        assert!(Mode::Advanced.advanced());
        assert!(!Mode::Standard.advanced() && !Mode::Learning.advanced());
    }

    #[test]
    fn malformed_file_falls_back_and_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, "mode = [oops\n").unwrap();
        assert_eq!(mode_from(&read_settings(&p)), Mode::Learning);
        save_setting_at(&p, "mode", "\"standard\"");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings.toml.bak")).unwrap(),
            "mode = [oops\n"
        );
        assert_eq!(mode_from(&read_settings(&p)), Mode::Standard);
    }

    /// Another program (or an older Tír) changing the file between two writes: its change is
    /// read again, not overwritten by the copy in memory.
    #[test]
    fn a_change_made_on_disk_is_kept_by_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        save_setting_at(&p, "mode", "\"standard\"");
        std::fs::write(&p, "mode = \"standard\"\nother = 7\n").unwrap();
        save_setting_at(&p, "preview_res", "512");
        let t = read_settings(&p);
        assert_eq!(t["other"].as_integer(), Some(7), "{t:?}");
        assert_eq!(t["preview_res"].as_integer(), Some(512));
    }

    /// A settings file that cannot be written is reported once, with the reason; nothing
    /// panics and the copy in memory keeps the old value.
    #[test]
    fn a_failed_write_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        // A folder where the file should be: every write fails.
        let p = dir.path().join("settings.toml");
        std::fs::create_dir_all(p.join("in-the-way")).unwrap();
        let (seen, _) = error_since(0).unwrap_or_default();
        let e = set_value_at(&p, "mode", toml::Value::String("advanced".into())).unwrap_err();
        assert!(e.contains("settings.toml"), "{e}");
        let (n, msg) = error_since(seen).expect("reported");
        assert!(n > seen && msg.contains("settings.toml"), "{msg}");
        assert_eq!(mode_from(&read_settings(&p)), Mode::Learning);
    }

    #[test]
    fn toggling_the_textured_preview_recooks_only_a_material_and_never_the_terrain() {
        let mut core = Core::new(
            Project::new("T"),
            tir_nodes::shared_registry(),
            Mode::Standard,
        );
        let cook_rev = core.cook_rev;
        let mut rev = 0;
        textured_preview_changed(&core, &mut rev);
        assert_eq!(rev, 0, "no material, nothing to cook");
        core.project.materials = Some(tir_core::Materials::starter());
        textured_preview_changed(&core, &mut rev);
        textured_preview_changed(&core, &mut rev);
        assert_eq!(rev, 2);
        // The Unreal auto-push follows cook_rev, which a view setting must not move.
        assert_eq!(core.cook_rev, cook_rev);
    }

    #[test]
    fn settings_on_nodes_defaults_off_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, SAMPLE).unwrap();
        assert!(!settings_on_nodes_from(&read_settings(&p)), "missing key");
        for on in [false, true, false] {
            save_setting_at(&p, SETTINGS_ON_NODES, &on.to_string());
            assert_eq!(settings_on_nodes_from(&read_settings(&p)), on);
        }
        assert_eq!(
            mode_from(&read_settings(&p)),
            mode_from(&SAMPLE.parse().unwrap())
        );
    }

    #[test]
    fn textured_preview_defaults_on_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, SAMPLE).unwrap();
        assert!(textured_preview_from(&read_settings(&p)), "missing key");
        for on in [false, true, false] {
            save_setting_at(&p, "textured_preview", &on.to_string());
            assert_eq!(textured_preview_from(&read_settings(&p)), on);
        }
        assert_eq!(
            mode_from(&read_settings(&p)),
            mode_from(&SAMPLE.parse().unwrap())
        );
    }

    #[test]
    fn tests_never_touch_the_owners_documents_folder() {
        let real = tir_core::folders::tir_dir().unwrap();
        for p in [tir_home(), settings_path(), crate::presets::presets_root()] {
            assert!(!p.starts_with(&real), "{} is the owner's", p.display());
            assert!(p.starts_with(std::env::temp_dir()), "{}", p.display());
        }
        // Changing the mode writes the test run's own settings, never the owner's.
        let before = std::fs::read(real.join("settings.toml")).ok();
        let mut core = Core::new(
            Project::new("t"),
            tir_nodes::shared_registry(),
            Mode::Learning,
        );
        core.set_mode(Mode::Advanced);
        assert_eq!(std::fs::read(real.join("settings.toml")).ok(), before);
        assert!(settings_path().is_file());
    }

    #[test]
    fn missing_file_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/settings.toml");
        save_setting_at(&p, "show_scene_picker", "false");
        assert_eq!(
            read_settings(&p)["show_scene_picker"].as_bool(),
            Some(false)
        );
    }
}
