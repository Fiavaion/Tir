//! Work the UI thread hands off: one helper for every background task (saving, opening,
//! pushing to Unreal, asking the assistant, writing a preset) and for the system file dialogs.
//!
//! A [`Job`] runs a closure on its own named thread with a cancel token. The UI polls it each
//! frame and never waits. A task that panics, or whose thread could not start, comes back as
//! [`Poll::Stopped`] with the reason, so nothing ever stays "busy" for ever.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use tir_core::CancelToken;

/// A task running on its own thread.
pub(crate) struct Job<T> {
    rx: Receiver<Result<T, String>>,
    cancel: CancelToken,
}

/// What a [`Job`] has to say this frame.
#[derive(Debug)]
pub(crate) enum Poll<T> {
    /// Still running.
    Pending,
    Done(T),
    /// The task ended without an answer: it panicked, or its thread could not start.
    Stopped(String),
}

impl<T: Send + 'static> Job<T> {
    /// Run `f` on a thread called `name`. `f` gets the job's cancel token.
    pub(crate) fn spawn(name: &str, f: impl FnOnce(&CancelToken) -> T + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let cancel = CancelToken::new();
        let token = cancel.clone();
        let enter = crate::settings::same_home(|| ());
        let started = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                enter();
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&token)))
                    .map_err(|p| panic_text(p.as_ref()));
                let _ = tx.send(r);
            });
        if let Err(e) = started {
            let (tx, rx) = channel();
            let _ = tx.send(Err(format!("it could not start ({e})")));
            return Job { rx, cancel };
        }
        Job { rx, cancel }
    }
}

impl<T> Job<T> {
    pub(crate) fn poll(&self) -> Poll<T> {
        match self.rx.try_recv() {
            Ok(Ok(v)) => Poll::Done(v),
            Ok(Err(e)) => Poll::Stopped(e),
            Err(TryRecvError::Empty) => Poll::Pending,
            Err(TryRecvError::Disconnected) => Poll::Stopped("it ended without an answer".into()),
        }
    }

    /// Wait for the task to end. For a worker waiting on another task, never the UI thread.
    pub(crate) fn join(self) -> Poll<T> {
        match self.rx.recv() {
            Ok(Ok(v)) => Poll::Done(v),
            Ok(Err(e)) => Poll::Stopped(e),
            Err(_) => Poll::Stopped("it ended without an answer".into()),
        }
    }

    /// Ask the task to stop; it answers (usually with a "cancelled" error) when it does.
    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

impl<T> Drop for Job<T> {
    /// Nobody will read the answer: a task that watches its token stops (a build, a push, a
    /// foliage scatter) instead of working on for nothing. One that ignores it runs to the end.
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The words of a panic's payload.
pub(crate) fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    let what = p
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "an unknown error".into());
    format!("it stopped unexpectedly: {what}")
}

/// Ask for a folder to open, off the UI thread. `None` when the dialog was cancelled.
pub(crate) fn pick_folder(title: &str) -> Job<Option<PathBuf>> {
    #[cfg(feature = "film")]
    if let Some(a) = crate::film::dialog(crate::film::Kind::Folder, title, vec![]) {
        return Job::spawn("tir-dialog", move |_| a.one());
    }
    let title = title.to_string();
    Job::spawn("tir-dialog", move |_| {
        pollster::block_on(rfd::AsyncFileDialog::new().set_title(title).pick_folder())
            .map(|h| h.path().to_path_buf())
    })
}

/// Ask for a file with one of `extensions` (lower case, no dot; none means any file), off the
/// UI thread. `None` when the dialog was cancelled.
pub(crate) fn pick_file(title: &str, extensions: &[String]) -> Job<Option<PathBuf>> {
    #[cfg(feature = "film")]
    {
        let filters = match extensions {
            [] => vec![],
            e => vec![("Files".to_string(), e.to_vec())],
        };
        if let Some(a) = crate::film::dialog(crate::film::Kind::OpenFile, title, filters) {
            return Job::spawn("tir-dialog", move |_| a.one());
        }
    }
    let title = title.to_string();
    let extensions = extensions.to_vec();
    Job::spawn("tir-dialog", move |_| {
        let mut d = rfd::AsyncFileDialog::new().set_title(title);
        if !extensions.is_empty() {
            d = d.add_filter("Files", &extensions);
        }
        pollster::block_on(d.pick_file()).map(|h| h.path().to_path_buf())
    })
}

/// Ask where to save, off the UI thread. `None` when the dialog was cancelled.
pub(crate) fn save_file(title: &str) -> Job<Option<PathBuf>> {
    #[cfg(feature = "film")]
    if let Some(a) = crate::film::dialog(crate::film::Kind::Save, title, vec![]) {
        return Job::spawn("tir-dialog", move |_| a.one());
    }
    let title = title.to_string();
    Job::spawn("tir-dialog", move |_| {
        pollster::block_on(rfd::AsyncFileDialog::new().set_title(title).save_file())
            .map(|h| h.path().to_path_buf())
    })
}

#[cfg(test)]
pub(crate) fn wait<T>(job: &Job<T>) -> Poll<T> {
    let t0 = std::time::Instant::now();
    loop {
        match job.poll() {
            Poll::Pending if t0.elapsed() < std::time::Duration::from_secs(120) => {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            p => return p,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_answers_once_and_a_panic_is_reported_not_lost() {
        let j = Job::spawn("t", |_| 7);
        assert!(matches!(wait(&j), Poll::Done(7)));
        let j: Job<()> = Job::spawn("t", |_| panic!("boom"));
        match wait(&j) {
            Poll::Stopped(e) => assert!(e.contains("boom"), "{e}"),
            p => panic!("{p:?}"),
        }
        // After the answer, the channel is closed: the job says it stopped, never hangs.
        assert!(matches!(j.poll(), Poll::Stopped(_)));
    }

    #[test]
    fn cancel_reaches_the_task() {
        let j = Job::spawn("t", |t: &CancelToken| {
            while !t.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            "stopped"
        });
        assert!(matches!(j.poll(), Poll::Pending));
        j.cancel();
        assert!(j.cancelled());
        assert!(matches!(wait(&j), Poll::Done("stopped")));
    }

    #[test]
    fn a_dropped_job_is_cancelled() {
        let (tx, rx) = channel();
        let j = Job::spawn("t", move |t: &CancelToken| {
            let t0 = std::time::Instant::now();
            while !t.is_cancelled() && t0.elapsed() < std::time::Duration::from_secs(60) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let _ = tx.send(t.is_cancelled());
        });
        drop(j);
        let cancelled = rx.recv_timeout(std::time::Duration::from_secs(30));
        assert_eq!(cancelled, Ok(true), "the task saw the cancel");
    }
}
