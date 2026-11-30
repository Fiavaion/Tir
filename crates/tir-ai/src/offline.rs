//! Tír's film hook (feature `film`): with [`set`] on, the assistant makes no network call and
//! reads no key. Every request fails at once as a refused connection does, with its usual
//! words; the key store answers as on a system that has none. See docs/build/ADR-film-hook.md.

use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Turn the guard on (the film hook, for the whole take) or off (its tests, when done).
pub fn set(on: bool) {
    ON.store(on, Ordering::SeqCst);
}

pub fn on() -> bool {
    ON.load(Ordering::SeqCst)
}

/// What a request meets while the guard is on: the error of a connection that failed.
pub(crate) fn refuse() -> Result<(), ureq::Error> {
    if on() {
        Err(ureq::Error::ConnectionFailed)
    } else {
        Ok(())
    }
}
