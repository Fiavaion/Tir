//! The app-wide keys: undo, redo, save and delete (the group keys live in `groups_ui`).

use crate::{TirApp, groups_ui};
use tir_core::NodeId;

impl TirApp {
    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if self.core.replay.is_none() {
            groups_ui::shortcuts(self, ctx);
        }
        let (redo, undo, save, del) = ctx.input_mut(|i| {
            // Redo first: matching ⌘Z ignores an extra Shift, so it would take ⇧⌘Z too.
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::S),
                i.consume_key(Modifiers::NONE, Key::Delete)
                    || i.consume_key(Modifiers::NONE, Key::Backspace),
            )
        });
        if self.core.replay.is_some() {
            return;
        }
        if undo {
            self.core.undo();
        }
        if redo {
            self.core.redo();
        }
        if save {
            self.save(false);
        }
        if del && !ctx.egui_wants_keyboard_input() && !groups_ui::ask_delete_group(self) {
            self.delete_selection();
        }
    }

    /// Delete or Backspace: remove every selected node (the canvas selection and the selected
    /// node) as one undo step.
    pub(crate) fn delete_selection(&mut self) {
        let mut ids: Vec<NodeId> = self.canvas.selection.clone();
        if let Some(n) = self.core.selected
            && !ids.contains(&n)
        {
            ids.push(n);
        }
        ids.retain(|i| self.core.project.graph.nodes.contains_key(i));
        match ids.len() {
            0 => {}
            1 => self.core.remove_node(ids[0]),
            n => {
                if self.core.remove_nodes(&ids) {
                    self.canvas.selection.clear();
                    self.core.status = format!(
                        "Deleted {n} nodes ({}Z brings them back).",
                        crate::platform::CMD
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn delete_removes_the_whole_selection_in_one_step() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the delete wiring test");
            return;
        };
        app.core.load_project(tir_project::Project::new("Untitled"));
        let a = app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let b = app.core.add_node("fractal_noise", [300.0, 0.0]).unwrap();
        let c = app.core.add_node("fractal_noise", [600.0, 0.0]).unwrap();
        app.canvas.selection = vec![a, b];
        app.core.selected = Some(c);
        app.delete_selection();
        assert!(app.core.project.graph.nodes.is_empty());
        assert!(
            app.core.status.starts_with("Deleted 3 nodes"),
            "{}",
            app.core.status
        );
        app.core.undo();
        assert_eq!(app.core.project.graph.nodes.len(), 3, "one undo");
    }
}
