//! The app-wide keys: undo, redo, save and delete (the group keys live in `groups_ui`).

use crate::{Replace, TirApp, groups_ui};
use tir_core::NodeId;

/// The app-wide keys, each written once: the handler, the menus and Help all read them here.
pub(crate) mod keys {
    use egui::{Key, Modifiers};

    /// One key with ⌘ (Ctrl elsewhere), and Shift when `shift`.
    #[derive(Clone, Copy)]
    pub(crate) struct AppKey {
        pub(crate) shift: bool,
        pub(crate) key: Key,
    }

    const fn plain(key: Key) -> AppKey {
        AppKey { shift: false, key }
    }

    const fn shifted(key: Key) -> AppKey {
        AppKey { shift: true, key }
    }

    pub(crate) const NEW: AppKey = plain(Key::N);
    pub(crate) const OPEN: AppKey = plain(Key::O);
    pub(crate) const SAVE: AppKey = plain(Key::S);
    pub(crate) const SAVE_AS: AppKey = shifted(Key::S);
    pub(crate) const UNDO: AppKey = plain(Key::Z);
    pub(crate) const REDO: AppKey = shifted(Key::Z);
    /// Redo as Windows programs have it.
    pub(crate) const REDO_Y: AppKey = plain(Key::Y);
    pub(crate) const GROUP: AppKey = plain(Key::G);
    pub(crate) const UNGROUP: AppKey = shifted(Key::G);
    pub(crate) const FIND: AppKey = plain(Key::F);

    impl AppKey {
        pub(crate) fn modifiers(self) -> Modifiers {
            if self.shift {
                Modifiers::COMMAND | Modifiers::SHIFT
            } else {
                Modifiers::COMMAND
            }
        }

        /// As menus write it: "Shift+⌘S" on macOS, "Ctrl+Shift+S" elsewhere. (The fonts have
        /// no ⇧.)
        pub(crate) fn text(self) -> String {
            let name = self.key.name();
            match (cfg!(target_os = "macos"), self.shift) {
                (true, true) => format!("Shift+⌘{name}"),
                (true, false) => format!("⌘{name}"),
                (false, true) => format!("Ctrl+Shift+{name}"),
                (false, false) => format!("Ctrl+{name}"),
            }
        }

        /// Take this key out of the frame; true when it was pressed.
        pub(crate) fn pressed(self, i: &mut egui::InputState) -> bool {
            i.consume_key(self.modifiers(), self.key)
        }
    }
}

impl TirApp {
    pub(crate) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if self.core.replay.is_none() {
            groups_ui::shortcuts(self, ctx);
        }
        // A key typed into a text box belongs to the box: Backspace and Delete edit its text and
        // undo is its own. Taking them here would leave every box in the app unable to rub out
        // a letter. Only save is the app's whatever has the keyboard.
        let typing = ctx.text_edit_focused();
        let focused = ctx.egui_wants_keyboard_input();
        let (redo, undo, save_as, save, new, open, del) = ctx.input_mut(|i| {
            // The shifted key of a pair first: matching ⌘Z ignores an extra Shift, so it would
            // take ⇧⌘Z too.
            let redo = !typing && (keys::REDO.pressed(i) || keys::REDO_Y.pressed(i));
            (
                redo,
                !typing && keys::UNDO.pressed(i),
                keys::SAVE_AS.pressed(i),
                keys::SAVE.pressed(i),
                keys::NEW.pressed(i),
                keys::OPEN.pressed(i),
                !focused
                    && (i.consume_key(Modifiers::NONE, Key::Delete)
                        || i.consume_key(Modifiers::NONE, Key::Backspace)),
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
        if save_as {
            self.save(true);
        } else if save {
            self.save(false);
        }
        if new {
            self.replace_project(Replace::Empty);
        } else if open {
            self.replace_project(Replace::Browse);
        }
        // With the Shapes editor's shape selected, the key deletes that shape, not the node.
        if del
            && !crate::shapes_ui::delete_selected_shape(&mut self.core, &mut self.shapes)
            && !groups_ui::ask_delete_group(self)
        {
            self.delete_selection();
        }
    }

    /// Delete or Backspace (when no shape of the Shapes editor is selected): remove every
    /// selected node (the canvas selection and the selected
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
