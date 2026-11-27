//! The brush ring drawn on the terrain and the editor's toolbar over the viewport.

use super::*;

/// The brush outline on the terrain around `centre` (radius in metres), its solid core, and
/// the tool's name at the centre, so Ctrl's and Shift's swaps are seen before the press.
pub(crate) fn draw_cursor(
    painter: &egui::Painter,
    view: &PathView,
    centre: Vec3,
    brush: &SculptStroke,
) {
    let Some(surface) = &view.surface else {
        return;
    };
    let on_ground = |x: f32, z: f32| {
        screen_point(
            view.camera,
            view.rect,
            Vec3::new(x, surface.height_at(x, z), z),
        )
    };
    let ring = |r: f32| -> Vec<Pos2> {
        (0..=64)
            .filter_map(|i| {
                let a = i as f32 / 64.0 * std::f32::consts::TAU;
                on_ground(centre.x + r * a.cos(), centre.z + r * a.sin())
            })
            .collect()
    };
    let outer = ring(brush.radius_m);
    painter.add(egui::Shape::line(
        outer.clone(),
        egui::Stroke::new(3.0, egui::Color32::from_black_alpha(160)),
    ));
    painter.add(egui::Shape::line(outer, egui::Stroke::new(1.5, RING)));
    if brush.hardness > 0.05 {
        painter.add(egui::Shape::dashed_line(
            &ring(brush.radius_m * brush.hardness),
            egui::Stroke::new(1.0, RING),
            4.0,
            4.0,
        ));
    }
    if let Some(p) = on_ground(centre.x, centre.z) {
        let font = egui::FontId::proportional(13.0);
        let text = brush.tool.label();
        painter.text(
            p + egui::vec2(1.0, 1.0),
            egui::Align2::CENTER_CENTER,
            text,
            font.clone(),
            egui::Color32::from_black_alpha(200),
        );
        painter.text(p, egui::Align2::CENTER_CENTER, text, font, RING);
    }
}

/// The editor's toolbar over the viewport while a Sculpt node is selected.
pub(crate) fn toolbar_overlay(
    ui: &mut egui::Ui,
    state: &mut SculptState,
    core: &mut Core,
    node: NodeId,
    rect: Rect,
) {
    overlay_panel(ui, rect, |ui| toolbar(ui, state, core, node));
}

/// Over the viewport, when a Sculpt node is selected in a mode without the editor: how to get
/// it.
pub(crate) fn standard_hint(ui: &mut egui::Ui, core: &Core, rect: Rect) {
    let selected = core
        .selected
        .and_then(|id| core.project.graph.nodes.get(&id))
        .is_some_and(|n| n.type_id == SCULPT);
    if selected && !crate::tool_ui::tools_allowed(core.mode) && core.replay.is_none() {
        overlay_panel(ui, rect, |ui| {
            ui.label(SCULPT_IN_ADVANCED);
        });
    }
}

/// What the editor's help line says when nothing refuses it.
pub(crate) const SCULPT_HELP: &str = "Drag on the terrain to sculpt. Hold Ctrl to swap Raise and Lower, Shift to smooth; [ and ] change the size, Alt + drag turns the view, Esc stops.";

/// What a tool's button says when hovered.
pub(crate) fn tool_help(t: SculptTool) -> &'static str {
    match t {
        SculptTool::Raise => "Build the ground up where you drag (hold Ctrl to lower).",
        SculptTool::Lower => "Dig the ground down where you drag (hold Ctrl to raise).",
        SculptTool::Smooth => "Soften the ground where you drag (or hold Shift with any tool).",
        SculptTool::Flatten => "Level the ground to the height where you press.",
        SculptTool::Push => "Carry the ground along as you drag, like liquify.",
    }
}

/// The editor's tools and brush settings, drawn over the viewport while a Sculpt node is
/// selected.
pub(crate) fn toolbar(ui: &mut egui::Ui, state: &mut SculptState, core: &mut Core, node: NodeId) {
    if !core.project.graph.nodes.contains_key(&node) {
        return;
    }
    let name = crate::palette::node_name(core, node);
    let refusal = crate::tool_ui::refusal(core, node);
    let m = ui.input(|i| i.modifiers);
    let now = tool_with(state.brush.tool, ctrl_held(m), m.shift);
    ui.horizontal(|ui| {
        ui.strong(name);
        ui.separator();
        for t in SculptTool::ALL {
            if ui
                .selectable_label(now == t, t.label())
                .on_hover_text(tool_help(t))
                .clicked()
            {
                state.brush.tool = t;
            }
        }
        ui.separator();
        if ui
            .button("Done")
            .on_hover_text(
                "Stop sculpting (Esc). Choose a sculpt tool in the tool strip to carry on.",
            )
            .clicked()
        {
            state.cancel();
            core.tool_put_away = Some(node);
            core.status = STOPPED_SCULPTING.into();
        }
    });
    let b = &mut state.brush;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(refusal.is_none(), |ui| {
            ui.add(
                egui::Slider::new(&mut b.radius_m, MIN_RADIUS_M..=MAX_RADIUS_M)
                    .logarithmic(true)
                    .suffix(" m")
                    .text("Size"),
            )
            .on_hover_text("The brush's radius on the ground. Keys: [ smaller, ] larger.");
            if now.uses_amount() {
                ui.add(
                    egui::Slider::new(&mut b.amount_m, 0.0..=tir_core::sculpt::MAX_AMOUNT_M)
                        .logarithmic(true)
                        .smallest_positive(0.1)
                        .suffix(" m")
                        .text("Amount"),
                )
                .on_hover_text("How far one stroke raises or lowers the ground at its centre.");
            } else {
                ui.add(egui::Slider::new(&mut b.strength, 0.0..=1.0).text("Strength"))
                    .on_hover_text("How strongly one stroke smooths, flattens or pushes.");
            }
            // Softness is the share of the radius that fades out: the brush's hardness turned
            // round, written back only when the slider moves.
            let mut soft = 1.0 - b.hardness;
            if ui
                .add(egui::Slider::new(&mut soft, 0.01..=1.0).text("Softness"))
                .on_hover_text(
                    "How gently the brush's edge fades: 0 is a sharp edge, 1 fades from the centre.",
                )
                .changed()
            {
                b.hardness = (1.0 - soft).clamp(0.0, tir_core::sculpt::MAX_HARDNESS);
            }
            egui::ComboBox::from_id_salt(("sculpt-edge", node))
                .selected_text(format!("Fade: {}", b.falloff.label()))
                .show_ui(ui, |ui| {
                    for f in Falloff::ALL {
                        ui.selectable_value(&mut b.falloff, f, f.label());
                    }
                });
        });
    });
    ui.label(
        egui::RichText::new(refusal.unwrap_or(SCULPT_HELP))
            .small()
            .weak(),
    );
}
