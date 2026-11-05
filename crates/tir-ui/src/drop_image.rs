//! Pictures dropped on the window: the first becomes a new Image In node, wired to nothing,
//! with the file copied into the project's `assets` folder on a worker (the same way the
//! details panel's file chooser brings one in).

use crate::TirApp;
use std::path::{Path, PathBuf};
use tir_nodes::image_in::IMAGE_EXTENSIONS;

/// What a drop holds: the picture files Image In reads, and how many other files were left.
pub(crate) fn pictures(paths: &[PathBuf]) -> (Vec<PathBuf>, usize) {
    let is_picture = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
    };
    let (yes, no): (Vec<&PathBuf>, Vec<_>) = paths.iter().partition(|p| is_picture(p));
    (yes.into_iter().cloned().collect(), no.len())
}

/// Where a new node goes on the canvas: to the right of everything, level with the top.
pub(crate) fn beside_graph(g: &tir_core::Graph) -> [f32; 2] {
    let right = g
        .nodes
        .values()
        .map(|n| n.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    let top = g
        .nodes
        .values()
        .map(|n| n.pos[1])
        .fold(f32::INFINITY, f32::min);
    if right.is_finite() {
        [right + 260.0, top]
    } else {
        [0.0, 0.0]
    }
}

/// Shown over the viewport while files are dragged over the window.
pub(crate) const DROP_HINT: &str = "Drop a picture (PNG, JPEG, TIFF or EXR) to add it as Image In";

impl TirApp {
    /// Take the files dropped on the window this frame. Called every frame; cheap when nothing
    /// was dropped. The copy runs on a worker, so the UI never waits for it.
    pub(crate) fn take_dropped_pictures(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        if self.core.replay.is_some() {
            self.core.status = "Replay is showing; exit it to add a picture.".into();
            return;
        }
        let (pics, others) = pictures(&dropped);
        let Some(first) = pics.first().cloned() else {
            self.core.status = format!(
                "Only pictures can be dropped here ({}).",
                IMAGE_EXTENSIONS.join(", ")
            );
            return;
        };
        if crate::details::project_dir(self).is_none() {
            self.core.status =
                "Save the project first: a dropped picture is copied into its folder.".into();
            return;
        }
        let pos = beside_graph(&self.core.project.graph);
        let Some(id) = self.core.add_node("image_in", pos) else {
            return;
        };
        if crate::details::start_copy(self, id, "path", first.clone()) {
            let name = first
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let left = pics.len() - 1 + others;
            self.core.status = if left > 0 {
                format!(
                    "Added Image In for {name} (one file at a time; {left} more left out). Wire its Height or Mask into the graph."
                )
            } else {
                format!("Added Image In for {name}. Wire its Height or Mask into the graph.")
            };
        }
    }

    /// While files are dragged over the window, say what dropping them does.
    pub(crate) fn drop_hint(&self, ui: &egui::Ui, rect: egui::Rect) {
        if ui.ctx().input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, egui::Color32::from_black_alpha(120));
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            DROP_HINT,
            egui::FontId::proportional(20.0),
            egui::Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_are_taken_from_a_drop() {
        let p = PathBuf::from;
        let (pics, others) = pictures(&[
            p("a/Height.PNG"),
            p("notes.txt"),
            p("no-extension"),
            p("b/scan.tiff"),
            p("c/hdr.exr"),
            p("photo.JPG"),
        ]);
        assert_eq!(
            pics,
            ["a/Height.PNG", "b/scan.tiff", "c/hdr.exr", "photo.JPG"].map(PathBuf::from)
        );
        assert_eq!(others, 2);
    }

    #[test]
    fn a_dropped_picture_lands_to_the_right_of_the_graph() {
        let reg = tir_nodes::shared_registry();
        let mut core = crate::Core::new(
            tir_project::Project::new("Drop"),
            reg,
            crate::Mode::Standard,
        );
        assert_eq!(beside_graph(&core.project.graph), [0.0, 0.0]);
        core.add_node("plane", [100.0, 50.0]).unwrap();
        core.add_node("plane", [-40.0, 10.0]).unwrap();
        assert_eq!(beside_graph(&core.project.graph), [360.0, 10.0]);
    }
}
