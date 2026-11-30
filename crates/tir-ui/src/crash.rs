//! What the user is told when Tír cannot start or stops on an error. A release build on Windows
//! has no console (and a Mac app bundle shows none), so an error printed to stderr is never
//! seen: the window would just vanish. Every panic is appended to `crash.log` in the Tír folder,
//! and an error that ends the app is shown in a message box.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

/// Past this size `crash.log` starts again, so a node that panics on every edit cannot fill the
/// disk.
const LOG_LIMIT: u64 = 1 << 20;

/// Run the app ([`crate::run`]), reporting a start-up error or a panic that ends it.
pub fn launch() -> ExitCode {
    // `tir-app --film` (feature `film`): the film hook instead of the window. Its start-up
    // values are checked before anything is drawn (exit 2), and an error that ends it goes to
    // stderr (exit 3), never to a message box.
    #[cfg(feature = "film")]
    let film = crate::film::asked();
    #[cfg(feature = "film")]
    if film && let Err(code) = crate::film::start() {
        return code;
    }
    let log = tir_core::folders::tir_dir().map(|d| d.join("crash.log"));
    let previous = std::panic::take_hook();
    let hook_log = log.clone();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(path) = &hook_log {
            append(path, info);
        }
        previous(info);
    }));
    #[cfg(feature = "film")]
    let run: fn() -> anyhow::Result<()> = if film { crate::film::run } else { crate::run };
    #[cfg(not(feature = "film"))]
    let run = crate::run;
    let text = match std::panic::catch_unwind(run) {
        Ok(Ok(())) => return ExitCode::SUCCESS,
        Ok(Err(e)) => start_failure(&format!("{e:#}")),
        Err(_) => format!(
            "Tír hit an error and has to close.\n\nUnsaved work is autosaved every minute: open \
             Tír again and it offers the work back.{}",
            details(log.as_deref())
        ),
    };
    #[cfg(feature = "film")]
    if film {
        eprintln!("{text}");
        return ExitCode::from(3);
    }
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Tír")
        .set_description(text)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
    ExitCode::FAILURE
}

/// The message for an error from start-up: eframe finds no adapter before the app's own
/// no-GPU check can run, so its error is turned into the same plain advice.
fn start_failure(err: &str) -> String {
    if err.contains(crate::platform::NO_GPU) {
        return crate::platform::NO_GPU.to_string();
    }
    if err.to_lowercase().contains("adapter") {
        return format!("{}\n\n({err})", crate::platform::NO_GPU);
    }
    format!("Tír could not start.\n\n{err}")
}

fn details(log: Option<&Path>) -> String {
    log.map(|p| format!("\n\nDetails are in {}.", p.display()))
        .unwrap_or_default()
}

/// Best effort: a crash note that cannot be written must not stop the panic being reported.
fn append(path: &Path, info: &std::panic::PanicHookInfo<'_>) {
    let fresh = std::fs::metadata(path).is_ok_and(|m| m.len() > LOG_LIMIT);
    let _ = path.parent().map(std::fs::create_dir_all);
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(!fresh)
        .write(true)
        .truncate(fresh)
        .open(path)
    else {
        return;
    };
    let thread = std::thread::current();
    let _ = writeln!(
        f,
        "{} Tír {} panicked on thread {}: {info}\n{}\n",
        crate::recovery::stamp(std::time::SystemTime::now()),
        env!("CARGO_PKG_VERSION"),
        thread.name().unwrap_or("unnamed"),
        std::backtrace::Backtrace::force_capture(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_adapter_reads_as_the_no_gpu_advice() {
        let s = start_failure("wgpu error: Failed to find any suitable adapter");
        assert!(s.starts_with(crate::platform::NO_GPU), "{s}");
        let s = start_failure(&format!("app creation error: {}", crate::platform::NO_GPU));
        assert_eq!(s, crate::platform::NO_GPU);
        let s = start_failure("window: no display");
        assert_eq!(s, "Tír could not start.\n\nwindow: no display");
    }
}
