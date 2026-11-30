//! The one clock the app's own timers read (the cook and bake seconds in the status line, the
//! My Presets rescan). Everything else the app times runs on egui's frame time
//! (`RawInput::time`), which the window or the film hook supplies.

use std::time::Instant;

/// Now. Without the `film` feature this is exactly `Instant::now()`, the wall clock. Under
/// the film hook (`tir-app --film`) it is the film clock: the take's start plus frame n / fps,
/// whatever the wall clock does (docs/build/ADR-film-hook.md).
pub(crate) fn now() -> Instant {
    #[cfg(feature = "film")]
    if let Some(t) = crate::film::clock_now() {
        return t;
    }
    Instant::now()
}

/// The time since `t` on [`now`]'s clock.
pub(crate) fn since(t: Instant) -> std::time::Duration {
    now().saturating_duration_since(t)
}
