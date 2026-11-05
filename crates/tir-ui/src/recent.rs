//! Recent projects: the last few project folders opened or saved, kept in the settings file
//! (`recent = ["/path/a.tir", ...]`, newest first). The first one is what the app reopens at
//! start-up, so a student carries on where they left off.
//!
//! Recipes and Scenes are remembered by their folder under ~/Documents/Tir, not by slug.
//! Opening one from this list loads that folder as it is, so edits the student saved are kept;
//! only picking the Recipe or Scene card again rebuilds it fresh.

use std::path::{Path, PathBuf};

pub const MAX_RECENT: usize = 5;

/// Read the list out of the settings file's text. Anything unreadable gives an empty list.
#[cfg(test)]
fn parse_recent(settings: &str) -> Vec<PathBuf> {
    settings
        .parse::<toml::Table>()
        .map(|t| recent_from(&t))
        .unwrap_or_default()
}

/// The list in the settings table.
fn recent_from(table: &toml::Table) -> Vec<PathBuf> {
    table
        .get(crate::settings::keys::RECENT)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(PathBuf::from)
                .take(MAX_RECENT)
                .collect()
        })
        .unwrap_or_default()
}

/// The TOML value to store under `recent`.
fn recent_value(list: &[PathBuf]) -> toml::Value {
    toml::Value::Array(
        list.iter()
            .map(|p| toml::Value::String(p.to_string_lossy().into_owned()))
            .collect(),
    )
}

/// The TOML text of the value stored under `recent`.
#[cfg(test)]
fn render_recent(list: &[PathBuf]) -> String {
    recent_value(list).to_string()
}

/// `dir` moved (or added) to the front, duplicates dropped, capped at [`MAX_RECENT`].
pub fn with_front(list: &[PathBuf], dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![dir.to_path_buf()];
    out.extend(list.iter().filter(|p| p.as_path() != dir).cloned());
    out.truncate(MAX_RECENT);
    out
}

/// The first remembered folder that is still on disk (the one to reopen at start-up).
pub fn first_existing(list: &[PathBuf]) -> Option<&PathBuf> {
    list.iter().find(|p| p.join("project.toml").is_file())
}

/// The list as the settings file holds it (read through the app's one settings reader).
pub fn load_recent() -> Vec<PathBuf> {
    recent_from(&crate::settings::read_settings(&crate::settings_path()))
}

/// Remember `dir` as the most recent project.
pub fn remember(dir: &Path) -> Vec<PathBuf> {
    let list = with_front(&load_recent(), dir);
    crate::settings::set_value(crate::settings::keys::RECENT, recent_value(&list));
    list
}

/// Forget a folder that no longer exists.
pub fn forget(dir: &Path) -> Vec<PathBuf> {
    let list: Vec<PathBuf> = load_recent().into_iter().filter(|p| p != dir).collect();
    crate::settings::set_value(crate::settings::keys::RECENT, recent_value(&list));
    list
}

/// Name shown for a remembered folder.
pub fn display_name(dir: &Path) -> String {
    dir.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string())
}

/// The folder holding a project, with the home folder shown as `~`.
pub fn display_folder(dir: &Path) -> String {
    let parent = dir.parent().unwrap_or(dir);
    let home = tir_core::folders::home_dir();
    match home.and_then(|h| parent.strip_prefix(h).ok().map(|p| p.to_path_buf())) {
        Some(rel) => Path::new("~").join(rel).display().to_string(),
        None => parent.display().to_string(),
    }
}

/// Picker thumbnail key for a folder under Recipes/, Scenes/, Lessons/ or Presets/, if it is one
/// of those.
pub fn thumb_key(dir: &Path) -> Option<String> {
    let stem = dir.file_stem()?.to_string_lossy().into_owned();
    match dir.parent()?.file_name()?.to_str()? {
        "Recipes" => Some(format!("recipe-{stem}")),
        "Scenes" => Some(stem),
        "Lessons" => Some(format!("lesson-{stem}")),
        "Presets" => Some(crate::picker::preset_thumb_key(dir)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn settings_round_trip_keeps_order_and_odd_characters() {
        let list = vec![p("/a/one.tir"), p("/b \"q\"/two.tir"), p("/c\\d/three.tir")];
        let text = format!("mode = \"standard\"\nrecent = {}\n", render_recent(&list));
        assert_eq!(parse_recent(&text), list);
    }

    #[test]
    fn newest_first_deduplicated_and_capped() {
        let mut list = vec![];
        for i in 0..7 {
            list = with_front(&list, &p(&format!("/p{i}.tir")));
        }
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0], p("/p6.tir"));
        let list = with_front(&list, &p("/p4.tir"));
        assert_eq!(list[0], p("/p4.tir"));
        assert_eq!(list.iter().filter(|x| **x == p("/p4.tir")).count(), 1);
    }

    #[test]
    fn missing_or_garbled_settings_give_nothing() {
        assert!(parse_recent("").is_empty());
        assert!(parse_recent("not toml [[[").is_empty());
        assert!(parse_recent("recent = 3").is_empty());
    }

    #[test]
    fn missing_folder_falls_back_to_the_next_that_exists() {
        let tmp = std::env::temp_dir().join(format!("tir-recent-{}", std::process::id()));
        let good = tmp.join("good.tir");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(good.join("project.toml"), "").unwrap();
        let list = vec![tmp.join("gone.tir"), good.clone()];
        assert_eq!(first_existing(&list), Some(&good));
        assert_eq!(first_existing(&[tmp.join("gone.tir")]), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn shipped_folders_map_to_picker_thumbnails() {
        assert_eq!(
            thumb_key(&p("/h/Documents/Tir/Recipes/alpine-range.tir")).as_deref(),
            Some("recipe-alpine-range")
        );
        assert_eq!(
            thumb_key(&p("/h/Documents/Tir/Scenes/caldera.tir")).as_deref(),
            Some("caldera")
        );
        assert_eq!(
            thumb_key(&p("/h/Documents/Tir/Lessons/draw-a-range.tir")).as_deref(),
            Some("lesson-draw-a-range")
        );
        assert_eq!(
            thumb_key(&p("/h/Documents/Tir/Presets/My gorge.tir")).as_deref(),
            Some("preset:/h/Documents/Tir/Presets/My gorge.tir")
        );
        assert_eq!(thumb_key(&p("/h/mine.tir")), None);
    }
}
