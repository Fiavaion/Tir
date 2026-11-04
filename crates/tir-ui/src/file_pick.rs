//! Work that must not run on the UI thread: a file or folder chooser, and the copy of a chosen
//! file into the project. Each runs on a thread of its own and is polled once a frame, so the
//! window keeps drawing (and the cook preview keeps updating) while a dialog is open.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// What a chooser is asked for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ask {
    /// A file with one of these extensions (lower case, no dot); none means any file.
    File {
        title: String,
        extensions: Vec<String>,
    },
    Folder {
        title: String,
    },
}

/// Shows a chooser and waits for the answer (on a worker thread). The app's is the system
/// dialog; tests give their own.
pub(crate) type Dialog = Arc<dyn Fn(&Ask) -> Option<PathBuf> + Send + Sync>;

/// The system file dialog.
pub(crate) fn system_dialog() -> Dialog {
    Arc::new(|ask: &Ask| {
        let picked = match ask {
            Ask::File { title, extensions } => {
                let mut d = rfd::AsyncFileDialog::new().set_title(title);
                if !extensions.is_empty() {
                    d = d.add_filter("Files", extensions);
                }
                pollster::block_on(d.pick_file())
            }
            Ask::Folder { title } => {
                pollster::block_on(rfd::AsyncFileDialog::new().set_title(title).pick_folder())
            }
        };
        picked.map(|f| f.path().to_path_buf())
    })
}

/// Work running on a thread of its own, with its answer still to come.
pub(crate) struct Job<T> {
    rx: Receiver<T>,
}

/// What a [`Job`] has to say this frame.
#[derive(Debug, PartialEq)]
pub(crate) enum Polled<T> {
    Waiting,
    Done(T),
    /// The thread ended without answering (it panicked): say so instead of waiting forever.
    Stopped,
}

impl<T: Send + 'static> Job<T> {
    /// Run `work` on a new thread. `Err` when no thread could be started.
    pub(crate) fn spawn(work: impl FnOnce() -> T + Send + 'static) -> Result<Self, String> {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("tir-job".into())
            .spawn(move || {
                let _ = tx.send(work());
            })
            .map_err(|e| format!("Could not start the task: {e}"))?;
        Ok(Job { rx })
    }

    pub(crate) fn poll(&self) -> Polled<T> {
        match self.rx.try_recv() {
            Ok(t) => Polled::Done(t),
            Err(TryRecvError::Empty) => Polled::Waiting,
            Err(TryRecvError::Disconnected) => Polled::Stopped,
        }
    }
}

/// Ask for a file for a setting and bring it into the project folder `dir`, all on a worker:
/// the answer is the project-relative path, `Ok(None)` when the chooser was cancelled.
pub(crate) fn pick_into_project(
    dialog: &Dialog,
    ask: Ask,
    dir: PathBuf,
) -> Result<Job<Result<Option<String>, String>>, String> {
    let dialog = dialog.clone();
    Job::spawn(move || match dialog(&ask) {
        None => Ok(None),
        Some(f) => {
            let extensions = match &ask {
                Ask::File { extensions, .. } => extensions.as_slice(),
                Ask::Folder { .. } => &[],
            };
            project_relative(&dir, &f, extensions).map(Some)
        }
    })
}

/// Ask for a folder on a worker; `None` when cancelled.
pub(crate) fn pick_folder(dialog: &Dialog, title: &str) -> Result<Job<Option<PathBuf>>, String> {
    let dialog = dialog.clone();
    let ask = Ask::Folder {
        title: title.into(),
    };
    Job::spawn(move || dialog(&ask))
}

/// The folder chosen files from outside a project are copied into.
pub(crate) const ASSETS: &str = "assets";

/// `picked` as a path relative to the project folder `dir`, with `/` between folders. A file
/// outside the project is copied into its `assets` folder (an existing file with other
/// content there gets a numbered name), since a project reads only files inside it.
pub(crate) fn project_relative(
    dir: &Path,
    picked: &Path,
    extensions: &[String],
) -> Result<String, String> {
    let ext = picked
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !extensions.is_empty() && !extensions.contains(&ext) {
        return Err(format!(
            "Choose a {} file.",
            extensions
                .iter()
                .map(|e| e.to_uppercase())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let inside = picked
        .canonicalize()
        .ok()
        .zip(dir.canonicalize().ok())
        .and_then(|(f, d)| f.strip_prefix(&d).ok().map(Path::to_path_buf));
    if let Some(rel) = inside {
        return Ok(slashed(&rel));
    }
    let bytes = std::fs::read(picked).map_err(|e| format!("Could not read the file: {e}"))?;
    let stem: String = picked
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    let stem = if stem.trim_matches('-').is_empty() {
        "file".to_string()
    } else {
        stem
    };
    let folder = dir.join(ASSETS);
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("Could not make {}: {e}", folder.display()))?;
    let dot = if ext.is_empty() { "" } else { "." };
    let mut n = 1;
    loop {
        let name = match n {
            1 => format!("{stem}{dot}{ext}"),
            _ => format!("{stem}-{n}{dot}{ext}"),
        };
        let to = folder.join(&name);
        match std::fs::read(&to) {
            Ok(existing) if existing == bytes => return Ok(format!("{ASSETS}/{name}")),
            Ok(_) => n += 1,
            Err(_) => {
                std::fs::write(&to, &bytes).map_err(|e| format!("Could not copy the file: {e}"))?;
                return Ok(format!("{ASSETS}/{name}"));
            }
        }
    }
}

fn slashed(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_inside_the_project_is_kept_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("maps")).unwrap();
        let f = dir.path().join("maps").join("h.png");
        std::fs::write(&f, b"x").unwrap();
        let png = vec!["png".to_string()];
        assert_eq!(
            project_relative(dir.path(), &f, &png).unwrap(),
            "maps/h.png"
        );
    }

    #[test]
    fn a_file_outside_is_copied_into_assets_and_never_overwrites_another() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let a = other.path().join("my map.png");
        std::fs::write(&a, b"one").unwrap();
        let png = vec!["png".to_string()];
        assert_eq!(
            project_relative(dir.path(), &a, &png).unwrap(),
            "assets/my-map.png"
        );
        // The same file again is the same copy; a different one with that name gets its own.
        assert_eq!(
            project_relative(dir.path(), &a, &png).unwrap(),
            "assets/my-map.png"
        );
        std::fs::write(&a, b"two").unwrap();
        assert_eq!(
            project_relative(dir.path(), &a, &png).unwrap(),
            "assets/my-map-2.png"
        );
        let jpg = other.path().join("x.jpg");
        std::fs::write(&jpg, b"j").unwrap();
        assert!(project_relative(dir.path(), &jpg, &png).is_err());
    }

    #[test]
    fn a_job_answers_later_and_a_stopped_thread_says_so() {
        let (go, wait) = channel::<()>();
        let job = Job::spawn(move || {
            wait.recv().ok();
            7
        })
        .unwrap();
        assert_eq!(job.poll(), Polled::Waiting, "polling never blocks");
        go.send(()).unwrap();
        let answer = loop {
            match job.poll() {
                Polled::Waiting => std::thread::yield_now(),
                p => break p,
            }
        };
        assert_eq!(answer, Polled::Done(7));
        let stopped: Job<i32> = Job::spawn(|| panic!("worker failed")).unwrap();
        let answer = loop {
            match stopped.poll() {
                Polled::Waiting => std::thread::yield_now(),
                p => break p,
            }
        };
        assert_eq!(answer, Polled::Stopped);
    }
}
