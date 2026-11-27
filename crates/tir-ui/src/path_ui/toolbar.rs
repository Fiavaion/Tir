//! Drawing the paths over the terrain and the editor's toolbar.

use super::*;

/// The paths drawn over the terrain: each line, and its points as handles. The active path is
/// drawn bolder, the selected point filled.
pub(crate) fn draw(
    painter: &egui::Painter,
    view: &PathView,
    list: &PathList,
    state: &PathState,
    colour: [f32; 3],
) {
    let colour = colour32(colour);
    let dim = colour.gamma_multiply(0.6);
    let shadow = egui::Color32::from_black_alpha(170);
    let lines = state.lines(list);
    for (i, p) in list.iter().enumerate() {
        let active = i == state.active;
        let mut line: Vec<Pos2> = vec![];
        let flush = |line: &mut Vec<Pos2>| {
            if line.len() >= 2 {
                let pts = std::mem::take(line);
                painter.add(egui::Shape::line(
                    pts.clone(),
                    egui::Stroke::new(if active { 4.5 } else { 3.0 }, shadow),
                ));
                painter.add(egui::Shape::line(
                    pts,
                    egui::Stroke::new(
                        if active { 2.5 } else { 1.5 },
                        if active { colour } else { dim },
                    ),
                ));
            }
            line.clear();
        };
        for s in &lines[i] {
            match view.screen(s.pos) {
                Some(q) => line.push(q),
                None => flush(&mut line),
            }
        }
        flush(&mut line);
        for (j, q) in p.points.iter().enumerate() {
            let Some(c) = view.screen(q.pos) else {
                continue;
            };
            let selected = state.selected == Some((i, j));
            let hovered = state.hover_handle == Some((i, j));
            let r = if selected || hovered { 6.5 } else { 5.0 };
            painter.circle(
                c,
                r,
                if selected {
                    egui::Color32::WHITE
                } else if active {
                    colour
                } else {
                    dim
                },
                egui::Stroke::new(1.5, shadow),
            );
            if hovered {
                painter.circle_stroke(c, r + 3.0, egui::Stroke::new(1.5, egui::Color32::WHITE));
            }
        }
    }
}

/// The editor's toolbar over the viewport while a Path is selected.
pub(crate) fn toolbar_overlay(
    ui: &mut egui::Ui,
    state: &mut PathState,
    core: &mut Core,
    node: NodeId,
    rect: Rect,
) {
    overlay_panel(ui, rect, |ui| toolbar(ui, state, core, node));
}

/// Over the viewport, when a Path is selected in a mode without the editor: how to get it.
pub(crate) fn standard_hint(ui: &mut egui::Ui, core: &Core, rect: Rect) {
    let selected = core
        .selected
        .and_then(|id| core.project.graph.nodes.get(&id))
        .is_some_and(|n| n.type_id == PATH);
    if selected && !crate::tool_ui::tools_allowed(core.mode) && core.replay.is_none() {
        overlay_panel(ui, rect, |ui| {
            ui.label(PATHS_IN_ADVANCED);
        });
    }
}

/// Pick, add, rename and delete paths, and set the selected point's width and height.
pub(crate) fn toolbar(ui: &mut egui::Ui, state: &mut PathState, core: &mut Core, node: NodeId) {
    if !core.project.graph.nodes.contains_key(&node) {
        return;
    }
    let list = paths_of(&core.project.graph, node);
    state.clamp_selection(&list);
    let refusal = crate::tool_ui::refusal(core, node);
    let locked = refusal.is_some();
    // A number dragged continues its step while the button stays down after its first change;
    // a new press, or a typed value, starts a new one.
    let down = ui.input(|i| i.pointer.primary_down());
    if !down {
        state.number_drag = false;
    }
    path_picker(ui, state, core, node, &list, locked);
    if let Some(p) = list.0.get(state.active) {
        name_row(ui, state, core, node, &list, p, locked);
    }
    if let Some(at) = state.selected
        && let Some(pt) = list.0.get(at.0).and_then(|p| p.points.get(at.1)).copied()
    {
        point_row(ui, state, core, node, &list, at, pt, locked, down);
    }
    ui.label(
        egui::RichText::new(refusal.unwrap_or(
            "Click the terrain to add a point; drag a point to move it; Alt + click a point to delete it. Alt + drag orbits; Esc cancels a move.",
        ))
        .small()
        .weak(),
    );
}

/// The colour swatch, the path a click adds to, and Add path / Delete path.
pub(super) fn path_picker(
    ui: &mut egui::Ui,
    state: &mut PathState,
    core: &mut Core,
    node: NodeId,
    list: &PathList,
    locked: bool,
) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(r, 2.0, colour32(overlay_colour(&core.project.graph, node)));
        ui.strong("Path");
        ui.separator();
        let current = list
            .0
            .get(state.active)
            .map_or("No paths yet", |p| p.name.as_str());
        egui::ComboBox::from_id_salt(("path-active", node))
            .selected_text(current)
            .show_ui(ui, |ui| {
                for (i, p) in list.iter().enumerate() {
                    if ui.selectable_label(i == state.active, &p.name).clicked() {
                        state.active = i;
                        state.selected = None;
                        state.name_edit = None;
                    }
                }
            })
            .response
            .on_hover_text("The path a click on the terrain adds points to.");
        ui.add_enabled_ui(!locked, |ui| {
            if ui
                .button("Add path")
                .on_hover_text("Start another path; click the terrain to place its points.")
                .clicked()
            {
                let (new, i) = with_path_added(list);
                if commit(core, node, "Add path", new) {
                    state.active = i;
                    state.selected = None;
                    state.name_edit = None;
                }
            }
            if ui
                .add_enabled(!list.is_empty(), egui::Button::new("Delete path"))
                .on_hover_text("Delete the chosen path and all its points.")
                .clicked()
                && commit(
                    core,
                    node,
                    "Delete path",
                    with_path_removed(list, state.active),
                )
            {
                state.active = state.active.saturating_sub(1);
                state.selected = None;
                state.name_edit = None;
            }
        });
    });
}

/// The active path's name, committed when the box is left (Esc puts the old name back), and how
/// many points it has.
pub(super) fn name_row(
    ui: &mut egui::Ui,
    state: &mut PathState,
    core: &mut Core,
    node: NodeId,
    list: &PathList,
    p: &Path,
    locked: bool,
) {
    use tir_core::paths::MAX_NAME_CHARS;
    ui.horizontal(|ui| {
        ui.label("Name");
        let mut name = state.name_edit.clone().unwrap_or_else(|| p.name.clone());
        let r = ui.add_enabled(
            !locked,
            egui::TextEdit::singleline(&mut name).desired_width(160.0),
        );
        if r.changed() {
            state.name_edit = Some(name);
        }
        // egui drops the box's focus on Esc before this frame's widgets run, so the box
        // reports "lost focus" with Esc down: that is a cancel, never a commit.
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let cancelled = esc && (r.has_focus() || r.lost_focus());
        if cancelled {
            state.name_edit = None;
            r.surrender_focus();
        } else if r.lost_focus() {
            if let Some(n) = state.name_edit.take() {
                commit(
                    core,
                    node,
                    "Rename path",
                    with_path_renamed(list, state.active, &n),
                );
            }
        } else if !r.has_focus() {
            state.name_edit = None;
        }
        ui.label(
            egui::RichText::new(format!(
                "{} point{}",
                p.points.len(),
                if p.points.len() == 1 { "" } else { "s" }
            ))
            .weak(),
        );
    });
    match state.name_edit.as_deref().map(|n| n.trim()) {
        Some("") => {
            ui.label(
                egui::RichText::new("A path needs a name; the old one stays.")
                    .weak()
                    .small(),
            );
        }
        Some(n) if n.chars().count() > MAX_NAME_CHARS => {
            ui.label(
                egui::RichText::new(format!("Names are cut to {MAX_NAME_CHARS} characters."))
                    .weak()
                    .small(),
            );
        }
        _ => {}
    }
}

/// The selected point's width and height, and Delete point.
#[allow(clippy::too_many_arguments)]
pub(super) fn point_row(
    ui: &mut egui::Ui,
    state: &mut PathState,
    core: &mut Core,
    node: NodeId,
    list: &PathList,
    at: At,
    pt: PathPoint,
    locked: bool,
    down: bool,
) {
    ui.horizontal(|ui| {
        ui.label(format!("Point {}", at.1 + 1));
        ui.add_enabled_ui(!locked, |ui| {
            let (mut w, mut h) = (pt.width_m, pt.height_m);
            ui.label("Width");
            let wr = ui
                .add(
                    egui::DragValue::new(&mut w)
                        .range(MIN_WIDTH_M..=MAX_WIDTH_M)
                        .speed(5.0)
                        .suffix(" m"),
                )
                .on_hover_text("How wide the path is at this point.");
            ui.label("Height");
            let hr = ui
                .add(
                    egui::DragValue::new(&mut h)
                        .range(0.0..=MAX_HEIGHT_M)
                        .speed(5.0)
                        .suffix(" m"),
                )
                .on_hover_text(
                    "How high the ridge or plateau rises here, or how deep the valley or channel cuts.",
                );
            if wr.changed() || hr.changed() {
                edit(
                    core,
                    node,
                    with_point_set(list, at, w, h),
                    state.number_drag,
                );
                state.number_drag = down;
            }
            if ui
                .button("Delete point")
                .on_hover_text("Alt + click a point on the terrain does the same.")
                .clicked()
                && commit(core, node, "Delete path point", with_point_removed(list, at))
            {
                state.selected = None;
            }
        });
    });
}

/// The colour Path `id` shows its lines and its mask in while it is edited (0..1).
pub(crate) fn overlay_colour(graph: &Graph, id: NodeId) -> [f32; 3] {
    graph.nodes.get(&id).map_or(
        tir_nodes::path::PATH_COLOURS[0].1.map(|v| v as f32 / 255.0),
        |n| path_colour(&n.params),
    )
}

/// The Path's mask output, which the Mask view shows while its paths are edited.
pub(crate) const MASK_PIN: u16 = 1;
