//! Shipped Advanced lessons: small projects in `lessons/advanced/<slug>.tir/` at the repository
//! root, each with one lesson on an Advanced mode tool (the Outliner, the tool palette). Like
//! Scenes, the files are compiled in, so the packaged app carries them, and opening one writes
//! a copy to the student's own folder; the shipped files are never written.

use anyhow::{Context, Result};
use std::path::Path;
use tir_project::{Project, ProjectMeta};

#[derive(Clone, Debug)]
pub struct AdvancedLesson {
    pub slug: &'static str,
    pub name: &'static str,
    /// The plain-language summary from project.toml.
    pub description: &'static str,
    pub graph_toml: &'static str,
    pub project_toml: &'static str,
    /// The file name under `lessons/` and its text.
    pub lesson_file: &'static str,
    pub lesson_toml: &'static str,
}

macro_rules! advanced_lessons {
    ($( $slug:literal => $name:literal ),* $(,)?) => {
        fn raw() -> Vec<(&'static str, &'static str, &'static str, &'static str, &'static str, &'static str)> {
            vec![$( (
                $slug,
                $name,
                include_str!(concat!("../../../lessons/advanced/", $slug, ".tir/graph.toml")),
                include_str!(concat!("../../../lessons/advanced/", $slug, ".tir/project.toml")),
                concat!("01-", $slug, ".toml"),
                include_str!(concat!("../../../lessons/advanced/", $slug, ".tir/lessons/01-", $slug, ".toml")),
            ), )*]
        }
    };
}

advanced_lessons! {
    "mask-a-group" => "Mask a Group",
    "draw-a-range" => "Draw a Range",
}

/// Every shipped Advanced lesson. The list is built once (the picker asks every frame).
pub fn all_advanced_lessons() -> Vec<AdvancedLesson> {
    static ALL: std::sync::OnceLock<Vec<AdvancedLesson>> = std::sync::OnceLock::new();
    ALL.get_or_init(build_all).clone()
}

fn build_all() -> Vec<AdvancedLesson> {
    raw()
        .into_iter()
        .map(
            |(slug, name, graph_toml, project_toml, lesson_file, lesson_toml)| {
                let description = toml::from_str::<ProjectMeta>(project_toml)
                    .map(|m| &*Box::leak(m.description.into_boxed_str()))
                    .unwrap_or("");
                AdvancedLesson {
                    slug,
                    name,
                    description,
                    graph_toml,
                    project_toml,
                    lesson_file,
                    lesson_toml,
                }
            },
        )
        .collect()
}

pub fn advanced_lesson(slug: &str) -> Option<AdvancedLesson> {
    all_advanced_lessons().into_iter().find(|l| l.slug == slug)
}

/// Write an Advanced lesson into `dir` (a `*.tir/` folder) and return the loaded project.
pub fn build_advanced_lesson(slug: &str, dir: &Path) -> Result<Project> {
    let l = advanced_lesson(slug).with_context(|| format!("no Advanced lesson named {slug}"))?;
    for sub in ["assets", "cache", "lessons"] {
        std::fs::create_dir_all(dir.join(sub))?;
    }
    std::fs::write(dir.join("graph.toml"), l.graph_toml)?;
    std::fs::write(dir.join("project.toml"), l.project_toml)?;
    std::fs::write(dir.join("lessons").join(l.lesson_file), l.lesson_toml)?;
    Project::load(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_dir(slug: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../lessons/advanced/{slug}.tir"))
    }

    /// Every file in a folder tree, relative to it, sorted.
    fn files(root: &Path) -> Vec<String> {
        let mut out = vec![];
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(p.strip_prefix(root).unwrap().display().to_string());
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn every_shipped_advanced_lesson_is_compiled_in_whole() {
        let slugs: Vec<&str> = all_advanced_lessons().iter().map(|l| l.slug).collect();
        let mut on_disk: Vec<String> =
            std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lessons/advanced"))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".tir"))
                .collect();
        on_disk.sort();
        let mut want: Vec<String> = slugs.iter().map(|s| format!("{s}.tir")).collect();
        want.sort();
        assert_eq!(on_disk, want, "a lesson folder that the app does not ship");
        for l in all_advanced_lessons() {
            let built = tempfile::tempdir().unwrap();
            build_advanced_lesson(l.slug, built.path()).unwrap();
            // The copy is the shipped folder, file for file and byte for byte.
            let shipped = repo_dir(l.slug);
            assert_eq!(files(built.path()), files(&shipped), "{}", l.slug);
            for f in files(&shipped) {
                assert_eq!(
                    std::fs::read(built.path().join(&f)).unwrap(),
                    std::fs::read(shipped.join(&f)).unwrap(),
                    "{}: {f}",
                    l.slug
                );
            }
        }
    }

    #[test]
    fn the_list_is_built_once() {
        // The description is leaked from project.toml when the list is built: the same text
        // at the same address means it was not built (and leaked) again.
        let (a, b) = (all_advanced_lessons(), all_advanced_lessons());
        assert!(std::ptr::eq(a[0].description, b[0].description));
    }

    #[test]
    fn every_advanced_lesson_loads_is_advanced_and_passes_lesson_check() {
        let reg = tir_nodes::shared_registry();
        for l in all_advanced_lessons() {
            assert!(!l.description.is_empty(), "{}", l.slug);
            let dir = tempfile::tempdir().unwrap();
            let p = build_advanced_lesson(l.slug, dir.path()).unwrap();
            assert_eq!(p.meta.name, l.name, "{}", l.slug);
            let lessons = crate::load_lessons(&p).unwrap();
            assert!(!lessons.is_empty(), "{}: no lesson", l.slug);
            // Every lesson of the project, not only the first: each must be advanced and every
            // one of its steps completable.
            for (name, lesson) in &lessons {
                assert!(lesson.advanced, "{}: {name}", l.slug);
                crate::check_lesson(&p, lesson, &reg)
                    .unwrap_or_else(|e| panic!("{}: {name}: {e:#}", l.slug));
            }
        }
    }
}
