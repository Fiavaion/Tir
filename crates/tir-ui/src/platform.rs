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

/// Show `dir` in the system's file manager. Returns once it is started; it does not wait.
pub(crate) fn open_folder(dir: &std::path::Path) -> std::io::Result<()> {
    // Under the film hook the folder is only reported, in the frame's `opened`.
    #[cfg(feature = "film")]
    if crate::film::opened(dir.display().to_string()) {
        return Ok(());
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(dir)
        .spawn()
        .map(|_| ())
}

/// What the start-up error says when no graphics adapter can run Tír.
pub(crate) const NO_GPU: &str = if cfg!(target_os = "macos") {
    "Tír needs a graphics card that supports Metal, but none was found. Update macOS or try \
     another Mac."
} else if cfg!(windows) {
    "Tír needs a graphics card that supports DirectX 12 or Vulkan, but none was found. Update \
     the graphics driver from the card maker's website (NVIDIA, AMD or Intel) and start Tír again."
} else {
    "Tír needs a graphics card that supports Vulkan, but none was found. Update the graphics \
     driver and start Tír again."
};

/// How the Claude API key is kept, for the assistant's settings: the plain words.
pub(crate) const KEY_STORE_NOTE: &str =
    "The key is saved securely on this computer, never in the settings file.";

/// Where exactly the key is kept, for the tooltip on [`KEY_STORE_NOTE`].
pub(crate) const KEY_STORE_DETAIL: &str = if cfg!(target_os = "macos") {
    "In your macOS Keychain, as the item \"Tir Claude API key\"."
} else if cfg!(windows) {
    "In a file only your Windows account can read (protected by Windows DPAPI), in \
     %LOCALAPPDATA%\\Tir. It is not synced by OneDrive."
} else {
    "This system has no key store Tír can use: set the ANTHROPIC_API_KEY environment variable \
     instead."
};
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_up_and_key_words_name_this_platform_only() {
        assert!(!KEY_STORE_NOTE.contains("macOS") && !KEY_STORE_NOTE.contains("Windows"));
        if cfg!(windows) {
            assert!(NO_GPU.contains("DirectX 12") && !NO_GPU.contains("Mac"));
            assert!(KEY_STORE_DETAIL.contains("DPAPI") && !KEY_STORE_DETAIL.contains("Keychain"));
        }
        if cfg!(target_os = "macos") {
            assert!(NO_GPU.contains("Metal") && KEY_STORE_DETAIL.contains("Keychain"));
        }
    }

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
