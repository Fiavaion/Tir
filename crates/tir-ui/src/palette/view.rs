//! The palette drawn over the viewport.

use super::*;

/// Where the palette's buttons were drawn, for tests that press on them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Drawn {
    pub tools: Vec<(Tool, Rect)>,
    /// The offer's Add and Not now buttons, when it is shown.
    pub add: Option<Rect>,
    pub dismiss: Option<Rect>,
}

/// The palette over the right of the viewport `rect`, and the offer under it when there is one.
pub(crate) fn show(
    ui: &mut egui::Ui,
    rect: Rect,
    core: &mut Core,
    paint: &mut PaintState,
    sculpt: &mut SculptState,
    state: &mut PaletteState,
) -> Drawn {
    let mut drawn = Drawn::default();
    if !shown(core) {
        return drawn;
    }
    overlay(ui, rect, Panel::Palette, |ui| {
        let active = active_tool(core, paint, sculpt);
        let mut chosen = None;
        for t in Tool::ALL.into_iter().filter(|t| t.offered(core)) {
            let on = active == t;
            let r = ui.add(egui::Button::selectable(on, t.label()).min_size(egui::vec2(64.0, 0.0)));
            let name = t.access_name();
            r.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, &name)
            });
            let r = r.on_hover_text(t.tooltip());
            drawn.tools.push((t, r.rect));
            if r.clicked() {
                chosen = Some(t);
            }
        }
        if let Some(t) = chosen {
            choose(core, paint, sculpt, state, t);
        }
        let Some(offer) = state.offer else {
            return;
        };
        ui.separator();
        ui.set_max_width(200.0);
        let (text, add) = match offer {
            Offer::PaintMask(_) => ("No Paint Mask to paint on yet.", "Add a Paint Mask"),
            Offer::Path => ("No Path to draw yet.", "Add a Path"),
        };
        ui.label(text);
        let r = ui
            .button(add)
            .on_hover_text("Add the node, select it and start with this tool. Undo removes it.");
        drawn.add = Some(r.rect);
        if r.clicked() {
            add_offered(core, paint, state);
        }
        let r = ui
            .button("Not now")
            .on_hover_text("Close this offer without adding anything.");
        drawn.dismiss = Some(r.rect);
        if r.clicked() {
            state.offer = None;
        }
    });
    drawn
}
