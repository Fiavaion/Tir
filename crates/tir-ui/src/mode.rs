//! The three modes and the words for edits a mode, a lock or a freeze refuses.

/// Learning mode shows the Simple view, lessons, Replay and the beginner palette; Standard mode
/// hides the teaching layer and opens straight into the node graph; Advanced mode is Standard
/// plus the tools for editing the project's structure (such as editing promoted sliders).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Learning,
    Standard,
    Advanced,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Learning, Mode::Standard, Mode::Advanced];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Learning => "Learning",
            Mode::Standard => "Standard",
            Mode::Advanced => "Advanced",
        }
    }

    /// The Advanced-only tools are shown. Everything Standard shows, Advanced shows too, so
    /// "at least Standard" is `mode != Mode::Learning`.
    pub fn advanced(self) -> bool {
        self == Mode::Advanced
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Mode::Learning => "learning",
            Mode::Standard => "standard",
            Mode::Advanced => "advanced",
        }
    }

    pub(crate) fn from_key(key: &str) -> Mode {
        Mode::ALL
            .into_iter()
            .find(|m| m.key() == key)
            .unwrap_or(Mode::Learning)
    }
}

/// Why an edit to something locked did nothing (Advanced, where the Outliner is).
pub const LOCKED: &str =
    "That is locked. Unlock it in the Outliner (View > Outliner) to change it.";
/// The same outside Advanced, where the Outliner is not shown.
pub const LOCKED_ELSEWHERE: &str =
    "Locked in Advanced mode: switch to Advanced (View > Mode) and unlock it in the Outliner.";

/// How to unfreeze a node, in every mode (a frozen node always shows its Freeze flag).
macro_rules! unfreeze_how {
    () => {
        "Unfreeze it with the \u{2744} button on the node or right-click it and choose Unfreeze."
    };
}
/// How to unfreeze a node, for messages that name it.
pub const UNFREEZE_HOW: &str = unfreeze_how!();
/// Why an edit to a frozen node's settings, strokes or bypass did nothing.
pub const FROZEN: &str = concat!("That node is frozen. ", unfreeze_how!());

/// Why an edit to something locked did nothing, for `mode`.
pub fn locked_message(mode: Mode) -> &'static str {
    if mode.advanced() {
        LOCKED
    } else {
        LOCKED_ELSEWHERE
    }
}
