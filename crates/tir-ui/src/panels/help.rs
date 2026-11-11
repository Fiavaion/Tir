//! Help ▸ Keys and mouse: every key and mouse move the app answers to, in one list.

use crate::TirApp;
use crate::shortcuts::keys;

/// One section of the list: its title and its rows (the keys, then what they do).
type Section = (&'static str, Vec<(String, &'static str)>);

/// The list. The app-wide keys come from [`crate::shortcuts::keys`], which the key handler and
/// the menus read too, so the list cannot name a key the app does not answer to.
pub(crate) fn sections() -> Vec<Section> {
    let s = |t: &str| t.to_string();
    vec![
        (
            "Project",
            vec![
                (keys::NEW.text(), "New project"),
                (keys::OPEN.text(), "Open a project folder"),
                (keys::SAVE.text(), "Save"),
                (keys::SAVE_AS.text(), "Save as"),
                (keys::UNDO.text(), "Undo"),
                (
                    format!("{} or {}", keys::REDO.text(), keys::REDO_Y.text()),
                    "Redo",
                ),
            ],
        ),
        (
            "3D view",
            vec![
                (s("Drag"), "Turn the view"),
                (s("Right-drag or Shift + drag"), "Slide the view"),
                (s("Scroll"), "Move closer or further away"),
                (s("Right-click"), "Menu: play from here, look from above"),
                (s("F5"), "Play: walk on the terrain (Esc comes back)"),
            ],
        ),
        (
            "Graph",
            vec![
                (s("Right-click the background"), "Add a node"),
                (s("Right-click a node"), "The menu for that node"),
                (s("Drag from a pin"), "Wire two nodes"),
                (s("Click a thumbnail"), "Show that node in the 3D view"),
                (s("Shift + click or Shift + drag"), "Select several nodes"),
                (s("Delete or Backspace"), "Remove the selected nodes"),
                (s("Scroll"), "Zoom the graph"),
                (
                    s("Double-click the background"),
                    "Bring every node into view",
                ),
                (keys::GROUP.text(), "Group the selected nodes (Advanced)"),
                (keys::UNGROUP.text(), "Ungroup (Advanced)"),
                (
                    format!("{} or /", keys::FIND.text()),
                    "Search the settings of the selected node",
                ),
            ],
        ),
        (
            "Brush and paths",
            vec![
                (s("V  B  E  S  P"), "Select, Paint, Erase, Smooth, Path"),
                (s("[  ]"), "Smaller or bigger brush"),
                (s("Shift + drag"), "Erase while painting"),
                (s("Alt + drag"), "Turn the view while a brush is in use"),
                (s("Esc"), "Stop the stroke or the path being drawn"),
            ],
        ),
        (
            "Play",
            vec![
                (s("W A S D or the arrow keys"), "Walk"),
                (s("Shift"), "Run"),
                (s("Space"), "Jump, or rise while flying"),
                (s("G"), "Fly on or off (the wheel sets the speed)"),
                (s("Esc"), "Back to editing"),
            ],
        ),
    ]
}

/// Width of the keys column: wider than the longest entry, so every section lines up.
const KEY_COLUMN: f32 = 270.0;

/// The Keys and mouse window.
pub fn keys_window(app: &mut TirApp, ctx: &egui::Context) {
    if !app.show_keys {
        return;
    }
    let mut open = true;
    let tall = (ctx.content_rect().height() - 120.0).max(200.0);
    egui::Window::new("Keys and mouse")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        // As tall as the list when the app window has the room; it scrolls only when it has not.
        .default_height(tall)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(tall)
                .show(ui, |ui| {
                    for (title, rows) in sections() {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(title).strong());
                        egui::Grid::new(title)
                            .num_columns(2)
                            .spacing([24.0, 4.0])
                            .min_col_width(KEY_COLUMN)
                            .show(ui, |ui| {
                                for (k, what) in rows {
                                    ui.label(egui::RichText::new(k).monospace());
                                    ui.label(what);
                                    ui.end_row();
                                }
                            });
                    }
                    ui.add_space(8.0);
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!(
                            "Tír {} · graphics: {}",
                            env!("CARGO_PKG_VERSION"),
                            app.gpu_name
                        ))
                        .weak(),
                    );
                });
        });
    if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.show_keys = false;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_row_names_a_key_and_what_it_does() {
        let all = super::sections();
        assert!(all.len() >= 5);
        for (title, rows) in all {
            assert!(!rows.is_empty(), "{title}");
            for (k, what) in rows {
                assert!(!k.trim().is_empty() && !what.trim().is_empty(), "{title}");
            }
        }
    }
}
