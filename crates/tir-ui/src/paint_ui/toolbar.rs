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

/// Over the viewport, when a Paint Mask is selected in a mode without the brush: how to get it.
pub(crate) fn standard_hint(ui: &mut egui::Ui, core: &Core, rect: Rect) {
    let selected = core
        .selected
        .and_then(|id| core.project.graph.nodes.get(&id))
        .is_some_and(|n| n.type_id == PAINT_MASK);
    if selected && !crate::tool_ui::tools_allowed(core.mode) && core.replay.is_none() {
        overlay_panel(ui, rect, |ui| {
            ui.label(PAINT_IN_ADVANCED);
        });
    }
}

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
    let mut brush = brush_settings(core, node);
    let before = brush;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 2.0, colour32(colour));
        ui.strong(if name.is_empty() { "Paint Mask" } else { &name });
        ui.separator();
        for m in StrokeMode::ALL {
            if ui
                .selectable_label(state.tool == m, m.label())
                .on_hover_text(match m {
                    StrokeMode::Paint => "Paint the mask white where you drag.",
                    StrokeMode::Erase => "Take paint away where you drag.",
                    StrokeMode::Smooth => "Soften the mask's edges where you drag.",
                })
                .clicked()
            {
                state.tool = m;
            }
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
                .text("Radius"),
            )
            .on_hover_text("How wide the brush is.");
            ui.add(egui::Slider::new(&mut brush.strength, 0.0..=1.0).text("Strength"))
                .on_hover_text("How much one stroke paints, erases or smooths.");
            ui.add(egui::Slider::new(&mut brush.hardness, 0.0..=0.99).text("Hardness"))
                .on_hover_text("How much of the brush is solid before its edge starts to fade.");
            egui::ComboBox::from_id_salt(("brush-edge", node))
                .selected_text(format!("Edge: {}", brush.falloff.label()))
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
    ui.label(
        egui::RichText::new(
            refusal.unwrap_or(
                "Drag on the terrain to paint. Alt + drag orbits; Esc cancels a stroke.",
            ),
        )
        .small()
        .weak(),
    );
}
