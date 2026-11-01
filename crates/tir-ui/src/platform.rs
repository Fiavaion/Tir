//! Words in the interface that differ by platform: the shortcut key, the bin and the file manager.

/// The command key as shortcut labels show it: `⌘` on macOS, `Ctrl+` elsewhere. egui's
/// `Modifiers::COMMAND` is the same key, so `format!("{CMD}S")` matches what the shortcut
/// checks for.
pub(crate) const CMD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};

/// What the system calls the place deleted files go.
pub(crate) const BIN_NAME: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

/// The system's file manager.
pub(crate) const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "File Explorer"
} else {
    "your file manager"
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_match_the_platform() {
        if cfg!(target_os = "macos") {
            assert_eq!((CMD, BIN_NAME, FILE_MANAGER), ("⌘", "Trash", "Finder"));
        }
        if cfg!(windows) {
            assert_eq!(
                (CMD, BIN_NAME, FILE_MANAGER),
                ("Ctrl+", "Recycle Bin", "File Explorer")
            );
        }
    }
}
