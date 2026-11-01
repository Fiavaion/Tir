//! The user's home, Documents and Tír folders, the same way on every platform.
//!
//! The Tír folder (normally `Documents/Tir`) is found in this order:
//! 1. `TIR_HOME`, when set and not empty, is the Tír folder itself, on every platform. Agents and
//!    tests sandbox the app with it; on Windows it is the only override.
//! 2. On macOS and Linux, `HOME`, when set and not empty, gives `$HOME/Documents/Tir`, so setting
//!    `HOME` sandboxes the app there as it always has.
//! 3. Otherwise the platform's Documents folder. On Windows that is the Documents known folder,
//!    which follows a redirection to OneDrive. `HOME` is ignored on Windows, because Git Bash
//!    sets it to the profile folder and that would miss the redirection.

use std::ffi::OsString;
use std::path::PathBuf;

/// Whether `HOME` overrides the platform folders here (not on Windows; see the module docs).
const HONOUR_HOME: bool = cfg!(not(windows));

/// The user's home folder.
pub fn home_dir() -> Option<PathBuf> {
    explicit(home_var()).or_else(dirs::home_dir)
}

/// The user's Documents folder.
pub fn documents_dir() -> Option<PathBuf> {
    documents_from(home_var(), dirs::document_dir)
}

/// The app's own folder: `TIR_HOME`, or `Documents/Tir` (see the module docs).
pub fn tir_dir() -> Option<PathBuf> {
    tir_dir_from(std::env::var_os("TIR_HOME"), home_var(), dirs::document_dir)
}

/// `HOME`, where it counts.
fn home_var() -> Option<OsString> {
    if HONOUR_HOME {
        std::env::var_os("HOME")
    } else {
        None
    }
}

fn explicit(var: Option<OsString>) -> Option<PathBuf> {
    var.filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn documents_from(
    home: Option<OsString>,
    platform: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    match explicit(home) {
        Some(h) => Some(h.join("Documents")),
        None => platform(),
    }
}

fn tir_dir_from(
    tir_home: Option<OsString>,
    home: Option<OsString>,
    platform: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    explicit(tir_home).or_else(|| documents_from(home, platform).map(|d| d.join("Tir")))
}

/// Names Windows keeps for devices, whatever the case and with or without an extension.
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// `name` made usable as a file or folder name on Windows as well as here, so a file made on one
/// computer opens on the other: trailing dots and spaces go, and a device name such as `CON`,
/// `nul.txt` or `Com1` gets a `_` after its first part (`CON_`, `nul_.txt`, `Com1_`). Path
/// separators and other forbidden characters are the caller's job.
pub fn windows_safe_name(name: &str) -> String {
    let name = name.trim_end_matches(['.', ' ']);
    let (base, rest) = name.split_at(name.find('.').unwrap_or(name.len()));
    let core = base.trim_end_matches(' ');
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(core)) {
        format!("{core}_{}{rest}", &base[core.len()..])
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_names_are_made_safe_in_any_case_and_with_an_extension() {
        for (from, to) in [
            ("CON", "CON_"),
            ("con", "con_"),
            ("Nul.txt", "Nul_.txt"),
            ("aux.tar.gz", "aux_.tar.gz"),
            ("COM1", "COM1_"),
            ("lpt9.tir", "lpt9_.tir"),
            ("PRN.", "PRN_"),
            ("con . txt", "con_ . txt"),
            ("CON  ", "CON_"),
        ] {
            assert_eq!(windows_safe_name(from), to, "{from}");
        }
    }

    #[test]
    fn ordinary_names_only_lose_trailing_dots_and_spaces() {
        for (from, to) in [
            ("River Gorge", "River Gorge"),
            ("console", "console"),
            ("COM10", "COM10"),
            ("my con", "my con"),
            ("CONTOUR.tir", "CONTOUR.tir"),
            ("lake. ", "lake"),
            ("", ""),
        ] {
            assert_eq!(windows_safe_name(from), to, "{from}");
        }
    }

    fn onedrive() -> Option<PathBuf> {
        Some(PathBuf::from(r"C:\Users\m\OneDrive\Documents"))
    }

    #[test]
    fn tir_home_wins_over_everything() {
        let d = tir_dir_from(Some("/sandbox/Tir".into()), Some("/home".into()), onedrive);
        assert_eq!(d, Some(PathBuf::from("/sandbox/Tir")));
        let d = tir_dir_from(Some("/sandbox/Tir".into()), None, onedrive);
        assert_eq!(d, Some(PathBuf::from("/sandbox/Tir")));
    }

    #[test]
    fn an_empty_tir_home_is_ignored() {
        let d = tir_dir_from(Some("".into()), Some("/home".into()), onedrive);
        assert_eq!(
            d,
            Some(PathBuf::from("/home").join("Documents").join("Tir"))
        );
    }

    #[test]
    fn an_explicit_home_wins_over_the_platform_folder() {
        let d = tir_dir_from(None, Some("/sandbox".into()), onedrive);
        assert_eq!(
            d,
            Some(PathBuf::from("/sandbox").join("Documents").join("Tir"))
        );
    }

    #[test]
    fn without_overrides_the_platform_folder_is_used() {
        assert_eq!(documents_from(None, onedrive), onedrive());
        assert_eq!(documents_from(Some("".into()), onedrive), onedrive());
        assert_eq!(
            tir_dir_from(None, None, onedrive),
            onedrive().map(|d| d.join("Tir"))
        );
    }

    #[test]
    fn home_counts_everywhere_but_windows() {
        assert_eq!(HONOUR_HOME, !cfg!(windows));
        if !HONOUR_HOME {
            assert_eq!(home_var(), None);
        }
    }
}
