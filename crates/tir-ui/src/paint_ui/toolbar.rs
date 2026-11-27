//! The brush cursor and the toolbar drawn over the viewport.

use super::*;

/// The brush outline on the terrain around `centre` (radius in metres), and its solid core.
pub(crate) fn draw_cursor(
    painter: &egui::Painter,
    view: &BrushView,
    centre: Vec3,
    brush: &Stroke,
    colour: [f32; 3],
) {
    let Some(surface) = &view.surface else {
        return;
    };
    let ring = |r: f32| -> Vec<Pos2> {
        (0..=64)
            .filter_map(|i| {
                let a = i as f32 / 64.0 * std::f32::consts::TAU;
                let (x, z) = (centre.x + r * a.cos(), centre.z + r * a.sin());
                screen_point(
                    view.camera,
                    view.rect,
                    Vec3::new(x, surface.height_at(x, z), z),
                )
            })
            .collect()
    };
    let c = colour32(colour);
    let outer = ring(brush.radius_m);
    painter.add(egui::Shape::line(
        outer.clone(),
        egui::Stroke::new(3.0, egui::Color32::from_black_alpha(160)),
    ));
    painter.add(egui::Shape::line(outer, egui::Stroke::new(1.5, c)));
    // Erase and Smooth say so at the centre, so Shift's erasing is seen before the press.
    if brush.mode != StrokeMode::Paint
        && let Some(p) = screen_point(
            view.camera,
            view.rect,
            Vec3::new(centre.x, surface.height_at(centre.x, centre.z), centre.z),
        )
    {
        let font = egui::FontId::proportional(13.0);
        let text = brush.mode.label();
        painter.text(
            p + egui::vec2(1.0, 1.0),
            egui::Align2::CENTER_CENTER,
            text,
            font.clone(),
            egui::Color32::from_black_alpha(200),
        );
        painter.text(p, egui::Align2::CENTER_CENTER, text, font, c);
    }
    if brush.hardness > 0.05 {
        painter.add(egui::Shape::dashed_line(
            &ring(brush.radius_m * brush.hardness),
            egui::Stroke::new(1.0, c),
            4.0,
            4.0,
        ));
    }
}

/// The brush's tools over the viewport while a Paint Mask's brush is active.
pub(crate) fn toolbar_overlay(
    ui: &mut egui::Ui,
    state: &mut PaintState,
    core: &mut Core,
    node: NodeId,
    rect: Rect,
) {
    overlay_panel(ui, rect, |ui| toolbar(ui, state, core, node));
}

/// Over the viewport, when a Paint Mask is selected outside Advanced mode without its brush:
/// how to take it up.
pub(crate) fn standard_hint(ui: &mut egui::Ui, core: &Core, rect: Rect) {
    let selected = core
        .selected
        .and_then(|id| core.project.graph.nodes.get(&id))
        .is_some_and(|n| n.type_id == PAINT_MASK);
    if selected && !crate::tool_ui::tools_allowed(core.mode) && core.replay.is_none() {
        overlay_panel(ui, rect, |ui| {
            ui.label(PAINT_HOW);
        });
    }
}

/// What the brush's help line says when nothing refuses it.
pub(crate) const BRUSH_HELP: &str = "Drag on the terrain to paint. Hold Shift to erase, [ and ] change the size, Alt + drag turns the view, Esc stops painting.";

/// The brush's tools and settings, drawn over the viewport while a Paint Mask is selected.
pub(crate) fn toolbar(ui: &mut egui::Ui, state: &mut PaintState, core: &mut Core, node: NodeId) {
    let Some(n) = core.project.graph.nodes.get(&node) else {
        return;
    };
    let name = n
        .params
        .get("name")
        .map_or("", ParamValue::as_str)
        .to_string();
    let colour = overlay_colour(&core.project.graph, node);
    let refusal = crate::tool_ui::refusal(core, node);
    let locked = refusal.is_some();
    let painted = !strokes_of(&core.project.graph, node).is_empty();
    // A question asked of another layer is not this one's.
    if state.confirm_clear.is_some_and(|c| c != node) {
        state.confirm_clear = None;
    }
    let shift = ui.input(|i| i.modifiers.shift);
    let now = state.tool_now(shift);
    let mut brush = brush_settings(core, node);
    let before = brush;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 2.0, colour32(colour));
        ui.strong(if name.is_empty() { "Paint Mask" } else { &name });
        ui.separator();
        for m in StrokeMode::ALL {
            if ui
                .selectable_label(now == m, m.label())
                .on_hover_text(match m {
                    StrokeMode::Paint => "Paint the mask white where you drag. Key: B",
                    StrokeMode::Erase => {
                        "Take paint away where you drag (or hold Shift while painting). Key: E"
                    }
                    StrokeMode::Smooth => "Soften the mask's edges where you drag. Key: S",
                })
                .clicked()
            {
                state.tool = m;
            }
        }
        ui.separator();
        if ui
            .button("Done")
            .on_hover_text(
                "Stop painting (Esc). Right-click the node and choose Paint to carry on.",
            )
            .clicked()
        {
            core.tool_put_away = Some(node);
            state.confirm_clear = None;
            core.status = STOPPED_PAINTING.into();
        }
    });
    ui.horizontal(|ui| {
        ui.add_enabled_ui(!locked, |ui| {
            ui.add(
                egui::Slider::new(
                    &mut brush.radius_m,
                    tir_core::strokes::MIN_RADIUS_M..=SLIDER_MAX_RADIUS_M,
                )
                .logarithmic(true)
                .suffix(" m")
                .text("Size"),
            )
            .on_hover_text("The brush's radius on the ground. Keys: [ smaller, ] larger.");
            ui.add(egui::Slider::new(&mut brush.strength, 0.0..=1.0).text("Strength"))
                .on_hover_text("How much one stroke paints, erases or smooths.");
            // Softness is the share of the radius that fades out: the brush's hardness turned
            // round, written back only when the slider moves.
            let mut soft = 1.0 - brush.hardness;
            if ui
                .add(egui::Slider::new(&mut soft, 0.01..=1.0).text("Softness"))
                .on_hover_text("How gently the brush's edge fades: 0 is a sharp edge, 1 fades from the centre.")
                .changed()
            {
                brush.hardness = (1.0 - soft).clamp(0.0, 0.99);
            }
            egui::ComboBox::from_id_salt(("brush-edge", node))
                .selected_text(format!("Fade: {}", brush.falloff.label()))
                .show_ui(ui, |ui| {
                    for f in Falloff::ALL {
                        ui.selectable_value(&mut brush.falloff, f, f.label());
                    }
                });
        });
    });
    if brush != before {
        set_brush_settings(core, node, brush);
    }
    ui.horizontal(|ui| {
        if state.confirm_clear == Some(node) {
            ui.label("Wipe everything painted on this layer?");
            if ui.button("Clear").clicked() {
                state.confirm_clear = None;
                clear_strokes(core, node);
            }
            if ui.button("Keep").clicked() {
                state.confirm_clear = None;
            }
        } else if ui
            .add_enabled(!locked && painted, egui::Button::new("Clear…"))
            .on_hover_text(
                "Wipe everything painted on this layer (asks first; Undo brings it back).",
            )
            .on_disabled_hover_text(refusal.unwrap_or("Nothing is painted yet."))
            .clicked()
        {
            state.confirm_clear = Some(node);
        }
    });
    ui.label(
        egui::RichText::new(refusal.unwrap_or(BRUSH_HELP))
            .small()
            .weak(),
    );
}
