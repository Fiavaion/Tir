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

/// Where the Claude API key is kept.
pub(crate) const KEY_STORE: &str = if cfg!(target_os = "macos") {
    "Keychain"
} else {
    "system key store"
};

/// How the Claude API key is kept, for the assistant's settings.
pub(crate) const KEY_STORE_NOTE: &str = if cfg!(target_os = "macos") {
    "The key is kept in your macOS Keychain (item \"Tir Claude API key\"), not in the settings \
     file."
} else {
    "Tír cannot keep the key on this computer yet: set the ANTHROPIC_API_KEY environment \
     variable instead. The key is never written to the settings file."
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_up_and_key_words_name_this_platform_only() {
        if cfg!(windows) {
            assert!(NO_GPU.contains("DirectX 12") && !NO_GPU.contains("Mac"));
            assert!(KEY_STORE_NOTE.contains("ANTHROPIC_API_KEY"));
        }
        if cfg!(target_os = "macos") {
            assert!(NO_GPU.contains("Metal") && KEY_STORE_NOTE.contains("Keychain"));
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
