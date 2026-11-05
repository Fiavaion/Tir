//! A file chosen for a file setting, brought into the project folder (run on a worker).

use std::path::Path;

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
        let list: Vec<String> = extensions.iter().map(|e| e.to_uppercase()).collect();
        return Err(format!("Choose a {} file.", list.join(", ")));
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
}
