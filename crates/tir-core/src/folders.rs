//! The user's home, Documents and Tír folders, the same way on every platform.
//!
//! The Tír folder (normally `Documents/Tir`) is found in this order:
//! 1. `TIR_HOME`, when set and not empty, is the Tír folder itself, on every platform. Agents and
//!    tests sandbox the app with it; on Windows it is the only override.
//! 2. On macOS and Linux, `HOME/Documents/Tir`. With `HOME` unset or empty there is no folder,
//!    and callers fall back to the temporary folder as they always have, so a sandbox that
//!    clears `HOME` never reaches the owner's real Documents.
//! 3. On Windows, the Documents known folder, which follows a redirection to OneDrive. `HOME` is
//!    ignored there, because Git Bash sets it to the profile folder and that would miss the
//!    redirection.

use std::ffi::OsString;
use std::path::PathBuf;

/// The user's home folder.
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        dirs::home_dir()
    }
    #[cfg(not(windows))]
    {
        explicit(std::env::var_os("HOME"))
    }
}

/// The user's Documents folder.
pub fn documents_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        dirs::document_dir()
    }
    #[cfg(not(windows))]
    {
        documents_in(std::env::var_os("HOME"))
    }
}

/// The app's own folder: `TIR_HOME`, or `Documents/Tir` (see the module docs).
pub fn tir_dir() -> Option<PathBuf> {
    tir_dir_from(std::env::var_os("TIR_HOME"), documents_dir)
}

fn explicit(var: Option<OsString>) -> Option<PathBuf> {
    var.filter(|v| !v.is_empty()).map(PathBuf::from)
}

#[cfg_attr(windows, allow(dead_code))]
fn documents_in(home: Option<OsString>) -> Option<PathBuf> {
    explicit(home).map(|h| h.join("Documents"))
}

fn tir_dir_from(
    tir_home: Option<OsString>,
    documents: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    explicit(tir_home).or_else(|| documents().map(|d| d.join("Tir")))
}

/// Names Windows keeps for devices, whatever the case and with or without an extension.
const RESERVED: [&str; 30] = [
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM1", "COM2", "COM3", "COM4", "COM5",
    "COM6", "COM7", "COM8", "COM9", "COM¹", "COM²", "COM³", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5",
    "LPT6", "LPT7", "LPT8", "LPT9", "LPT¹", "LPT²", "LPT³",
];

/// `name` made usable as a file or folder name on Windows as well as here, so a file made on one
/// computer opens on the other: trailing dots and spaces go, and a device name such as `CON`,
/// `nul.txt`, `Com1` or `CONIN$` gets a `_` after its first part (`CON_`, `nul_.txt`, `Com1_`).
/// Path separators and other forbidden characters are the caller's job, and so is a name left
/// empty (it was blank, or only dots and spaces): the result is then empty, and each caller
/// puts its own name in its place ("terrain" for a build, "My preset" for a preset).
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
            ("com¹", "com¹_"),
            ("LPT³.log", "LPT³_.log"),
            ("conin$", "conin$_"),
            ("CONOUT$.txt", "CONOUT$_.txt"),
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
            ("COM⁴", "COM⁴"),
            ("my con", "my con"),
            ("CONTOUR.tir", "CONTOUR.tir"),
            ("lake. ", "lake"),
            ("", ""),
            ("...", ""),
            (" . ", ""),
        ] {
            assert_eq!(windows_safe_name(from), to, "{from}");
        }
    }

    fn onedrive() -> Option<PathBuf> {
        Some(PathBuf::from(r"C:\Users\m\OneDrive\Documents"))
    }

    #[test]
    fn tir_home_wins_over_the_documents_folder() {
        let d = tir_dir_from(Some("/sandbox/Tir".into()), onedrive);
        assert_eq!(d, Some(PathBuf::from("/sandbox/Tir")));
        let d = tir_dir_from(Some("/sandbox/Tir".into()), || None);
        assert_eq!(d, Some(PathBuf::from("/sandbox/Tir")));
    }

    #[test]
    fn without_tir_home_the_tir_folder_is_inside_documents() {
        for unset in [None, Some(OsString::new())] {
            assert_eq!(
                tir_dir_from(unset.clone(), onedrive),
                onedrive().map(|d| d.join("Tir"))
            );
            assert_eq!(tir_dir_from(unset, || None), None);
        }
    }

    #[test]
    fn home_gives_documents_and_no_home_gives_none() {
        assert_eq!(
            documents_in(Some("/sandbox".into())),
            Some(PathBuf::from("/sandbox").join("Documents"))
        );
        assert_eq!(documents_in(Some("".into())), None);
        assert_eq!(documents_in(None), None);
    }

    /// The real `tir_dir()` reads `TIR_HOME` from the environment: this test runs itself again
    /// in a child process with `TIR_HOME` (and a decoy `HOME`) set, and the child checks.
    #[test]
    fn tir_dir_reads_tir_home_from_the_environment() {
        const PROBE: &str = "TIR_FOLDERS_PROBE";
        if let Some(want) = std::env::var_os(PROBE) {
            assert_eq!(tir_dir(), Some(PathBuf::from(want)));
            return;
        }
        let want = std::env::temp_dir().join(format!("tir-home-probe-{}", std::process::id()));
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "folders::tests::tir_dir_reads_tir_home_from_the_environment",
                "--exact",
                "--test-threads=1",
            ])
            .env("TIR_HOME", &want)
            .env(PROBE, &want)
            .env("HOME", std::env::temp_dir().join("decoy-home"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
