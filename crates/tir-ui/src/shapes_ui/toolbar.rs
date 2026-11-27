//! Drawing the shapes over the terrain and the editor's toolbar.

use super::*;

/// The outline's colour: the selected shape brighter, the others dimmed.
const OUTLINE: egui::Color32 = egui::Color32::from_rgb(255, 196, 92);

/// How many points a footprint's outline is drawn with.
const OUTLINE_POINTS: usize = 96;

/// The shapes drawn over the terrain: each footprint's outline draped on the surface (as a
/// path's line is), the selected one brighter with its handles.
pub(crate) fn draw(painter: &egui::Painter, view: &PathView, list: &ShapeList, state: &ShapeState) {
    let shadow = egui::Color32::from_black_alpha(170);
    let dim = OUTLINE.gamma_multiply(0.55);
    for (i, s) in list.iter().enumerate() {
        let selected = state.selected == Some(i);
        let hovered = state.hover.is_some_and(|(h, g)| h == i && g == Grip::Body);
        let (w, colour) = if selected {
            (2.5, egui::Color32::WHITE)
        } else if hovered {
            (2.0, OUTLINE)
        } else {
            (1.5, dim)
        };
        let mut ring = s.outline(OUTLINE_POINTS);
        if let Some(first) = ring.first().copied() {
            ring.push(first);
        }
        let mut line: Vec<Pos2> = vec![];
        let flush = |line: &mut Vec<Pos2>| {
            if line.len() >= 2 {
                let pts = std::mem::take(line);
                painter.add(egui::Shape::line(
                    pts.clone(),
                    egui::Stroke::new(w + 2.0, shadow),
                ));
                painter.add(egui::Shape::line(pts, egui::Stroke::new(w, colour)));
            }
            line.clear();
        };
        for p in ring {
            match view.screen(p) {
                Some(q) => line.push(q),
                None => flush(&mut line),
            }
        }
        flush(&mut line);
        if selected {
            draw_handles(painter, view, s, i, state, shadow);
        }
    }
}

/// The selected shape's handles: a dot at each size handle, the stalk with its knob, and the
/// turn ring.
fn draw_handles(
    painter: &egui::Painter,
    view: &PathView,
    s: &Shape,
    i: usize,
    state: &ShapeState,
    shadow: egui::Color32,
) {
    let Some((c, hs)) = handles(s, view) else {
        return;
    };
    let edge = egui::Stroke::new(1.5, shadow);
    painter.circle(c, 3.0, OUTLINE, edge);
    for (g, p) in hs {
        let hot = state.hover == Some((i, g))
            || state
                .drag
                .as_ref()
                .is_some_and(|d| d.at == i && d.grip == g);
        let r = if hot { 7.0 } else { 5.5 };
        match g {
            Grip::Height => {
                painter.line_segment([c, p], egui::Stroke::new(3.5, shadow));
                painter.line_segment([c, p], egui::Stroke::new(1.5, egui::Color32::WHITE));
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        p + egui::vec2(0.0, -r),
                        p + egui::vec2(r, 0.0),
                        p + egui::vec2(0.0, r),
                        p + egui::vec2(-r, 0.0),
                    ],
                    egui::Color32::WHITE,
                    edge,
                ));
            }
            Grip::Turn => {
                painter.circle_stroke(p, r, egui::Stroke::new(4.0, shadow));
                painter.circle_stroke(p, r, egui::Stroke::new(2.0, egui::Color32::WHITE));
            }
            _ => {
                painter.circle(p, r, egui::Color32::WHITE, edge);
            }
        }
        if hot {
            painter.circle_stroke(p, r + 3.0, egui::Stroke::new(1.5, egui::Color32::WHITE));
        }
    }
}

/// The editor's toolbar over the viewport while a Shapes node is selected.
pub(crate) fn toolbar_overlay(
    ui: &mut egui::Ui,
    state: &mut ShapeState,
    core: &mut Core,
    node: NodeId,
    rect: Rect,
) {
    overlay_panel(ui, rect, |ui| toolbar(ui, state, core, node));
}

/// Over the viewport, when a Shapes node is selected in a mode without the editor: how to get
/// it.
pub(crate) fn standard_hint(ui: &mut egui::Ui, core: &Core, rect: Rect) {
    let selected = core
        .selected
        .and_then(|id| core.project.graph.nodes.get(&id))
        .is_some_and(|n| n.type_id == SHAPES);
    if selected && !crate::tool_ui::tools_allowed(core.mode) && core.replay.is_none() {
        overlay_panel(ui, rect, |ui| {
            ui.label(SHAPES_IN_ADVANCED);
        });
    }
}

/// The kind a click adds, the selected shape's mode, and Delete.
pub(crate) fn toolbar(ui: &mut egui::Ui, state: &mut ShapeState, core: &mut Core, node: NodeId) {
    if !core.project.graph.nodes.contains_key(&node) {
        return;
    }
    let list = shapes_of(&core.project.graph, node);
    let refusal = crate::tool_ui::refusal(core, node);
    let locked = refusal.is_some();
    ui.horizontal(|ui| {
        ui.strong("Shapes");
        ui.separator();
        for k in ShapeKind::ALL {
            if ui
                .selectable_label(state.kind == k, k.label())
                .on_hover_text(format!("A click on the terrain adds a {}.", k.id()))
                .clicked()
            {
                state.kind = k;
            }
        }
    });
    if let Some(i) = state.selected_of(core, node)
        && let Some(s) = list.0.get(i).copied()
    {
        ui.horizontal(|ui| {
            ui.label(format!("{} {}", s.kind.label(), i + 1));
            ui.separator();
            ui.add_enabled_ui(!locked, |ui| {
                for m in ShapeMode::ALL {
                    if ui
                        .selectable_label(s.mode == m, m.label())
                        .on_hover_text(mode_help(m))
                        .clicked()
                        && m != s.mode
                    {
                        let new = with_shape_set(&list, i, Shape { mode: m, ..s });
                        commit(core, node, "Set shape mode", new);
                    }
                }
                ui.separator();
                if ui
                    .button("Delete")
                    .on_hover_text(
                        "Delete this shape. The Delete key, or Alt + click on the shape, does the same.",
                    )
                    .clicked()
                    && commit(core, node, "Delete shape", with_shape_removed(&list, i))
                {
                    state.selected = None;
                }
            });
        });
    }
    ui.label(
        egui::RichText::new(refusal.unwrap_or(
            "Click the terrain to add a shape; click a shape to select it, drag it to move it, drag its handles to size, raise or turn it. Alt + click a shape, or Delete, deletes it. Alt + drag orbits; Esc cancels a drag.",
        ))
        .small()
        .weak(),
    );
}

/// What each way of meeting the ground does, in plain words.
pub(crate) fn mode_help(m: ShapeMode) -> &'static str {
    match m {
        ShapeMode::Add => "Adds the shape's height to the ground under it.",
        ShapeMode::Raise => {
            "Raises the ground to the shape standing on its foot level; never lowers it."
        }
        ShapeMode::Lower => {
            "Lowers the ground to the shape standing on its foot level; never raises it."
        }
        ShapeMode::Flatten => "Sets the ground to the shape standing on its foot level.",
    }
}
