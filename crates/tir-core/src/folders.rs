//! The user's home and Documents folders, the same way on every platform.
//!
//! An explicit `HOME` always wins, so tests and agents can point the app at a sandbox by
//! setting it. Without one (Windows has no `HOME`), the platform's own folders are used; on
//! Windows that is the Documents known folder, which follows a redirection to OneDrive.

use std::ffi::OsString;
use std::path::PathBuf;

/// The user's home folder: `$HOME` when set, otherwise the platform's.
pub fn home_dir() -> Option<PathBuf> {
    explicit_home(std::env::var_os("HOME")).or_else(dirs::home_dir)
}

/// The user's Documents folder: `$HOME/Documents` when `HOME` is set, otherwise the platform's.
pub fn documents_dir() -> Option<PathBuf> {
    documents_from(std::env::var_os("HOME"), dirs::document_dir)
}

/// The app's own folder, `Documents/Tir`.
pub fn tir_dir() -> Option<PathBuf> {
    documents_dir().map(|d| d.join("Tir"))
}

fn explicit_home(home: Option<OsString>) -> Option<PathBuf> {
    home.filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn documents_from(
    home: Option<OsString>,
    platform: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    match explicit_home(home) {
        Some(h) => Some(h.join("Documents")),
        None => platform(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_home_wins_over_the_platform_folder() {
        let d = documents_from(Some("/sandbox".into()), || Some("/elsewhere".into()));
        assert_eq!(d, Some(PathBuf::from("/sandbox").join("Documents")));
    }

    #[test]
    fn without_home_the_platform_folder_is_used() {
        let platform = || Some(PathBuf::from(r"C:\Users\m\OneDrive\Documents"));
        assert_eq!(documents_from(None, platform), platform());
        assert_eq!(documents_from(Some("".into()), platform), platform());
    }

    #[test]
    fn tir_dir_is_inside_documents() {
        assert_eq!(tir_dir(), documents_dir().map(|d| d.join("Tir")));
    }
}
