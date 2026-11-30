//! The viewport in the middle of the window: the terrain, the Paint Mask brush and the Path,
//! Shapes and Sculpt editors on it, the tool palette, and which mask the Mask view shows.

use crate::viewport::ShownMask;
use crate::{TirApp, masks_ui, paint_ui, palette, path_ui, sculpt_ui, shapes_ui, tool_ui};
use std::sync::Arc;
use tir_core::{NodeId, Value};

/// Test and film hook: where the viewport was drawn this frame (the layout tests and the film
/// hook's `state.viewport` read it).
#[cfg(any(test, feature = "film"))]
pub(crate) const VIEWPORT_RECT: &str = "tir-viewport-rect";

impl TirApp {
    /// The central panel: the viewport with whichever tool the selection brings.
    pub(crate) fn viewport_panel(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport_contents(ui));
    }

    fn viewport_contents(&mut self, ui: &mut egui::Ui) {
        let height = self
            .result
            .as_ref()
            .and_then(|v| v.first())
            .and_then(|v| v.field().cloned());
        // The selected Paint Mask's brush: its ring is drawn in the layer colour. The selected
        // Path's editor: its paths are drawn in the path colour. The selected Shapes node's
        // editor: its footprints are drawn on the terrain. The selected Sculpt node's brush: its
        // ring is drawn on the terrain.
        let brush = paint_ui::brush_node(&self.core);
        let path = path_ui::path_node(&self.core);
        let shape = shapes_ui::shapes_node(&self.core);
        let sculpt = sculpt_ui::sculpt_node(&self.core);
        if tool_ui::stop_unselected(
            &mut self.paint,
            &mut self.paths,
            &mut self.shapes,
            &mut self.sculpt,
            [
                brush.is_some(),
                path.is_some(),
                shape.is_some(),
                sculpt.is_some(),
            ],
        ) {
            self.force_cook = true;
        }
        let tool_mask = brush.is_some() || path.is_some();
        let painting = tool_mask || shape.is_some() || sculpt.is_some();
        if self.viewport.painting != painting || self.viewport.tool_mask != tool_mask {
            self.viewport.painting = painting;
            self.viewport.tool_mask = tool_mask;
            self.viewport.dirty = true;
        }
        let extent = self.core.project.meta.extent;
        let cooked = brush.and_then(|n| self.cooked_paint_mask(n));
        if let Some(n) = brush {
            self.paint
                .sync(&self.core, n, self.cook_res(), extent, cooked.clone());
        }
        // A material layer shown on the terrain, else the selected group's mask when it
        // has one, else the result's own.
        let mask = match &self.mask_view.overlay {
            _ if brush.is_some() || path.is_some() => self.mask_view.mask.clone(),
            _ if self.materials.shown_layer().is_some() => self.materials.mask.clone(),
            Some(_) => self.mask_view.mask.clone(),
            None => self
                .result
                .as_ref()
                .and_then(|v| v.iter().find(|x| matches!(x, Value::Mask(_))))
                .and_then(|v| v.field().cloned()),
        };
        let colour = self.colour_result.clone();
        let water = self.water_result.clone();
        let look = self.material_look.clone();
        // The stroke being painted (or the committed mask) is shown by reference, so
        // the brush can keep writing into it in place.
        let painted = brush.and_then(|n| self.paint.shown(n));
        let playing = self.playing();
        let resp = self.viewport.show(
            ui,
            height.as_ref(),
            colour.as_ref(),
            painted
                .map(ShownMask::Painted)
                .or(mask.as_ref().map(ShownMask::Shared)),
            water.as_ref(),
            look.as_ref(),
        );
        #[cfg(any(test, feature = "film"))]
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(VIEWPORT_RECT), resp.rect));
        // Playing: the picture and the HUD only; no tools, nothing that takes focus.
        if playing {
            self.play_hud(ui, resp.rect);
            return;
        }
        // A picture dropped anywhere on the window becomes an Image In node.
        self.take_dropped_pictures(ui.ctx());
        self.drop_hint(ui, resp.rect);
        match (brush, path, shape, sculpt) {
            (Some(n), _, _, _) => self.brush_frame(ui, n, &resp, cooked),
            (None, Some(n), _, _) => self.path_frame(ui, n, &resp),
            (None, None, Some(n), _) => self.shapes_frame(ui, n, &resp),
            (None, None, None, Some(n)) => self.sculpt_frame(ui, n, &resp),
            (None, None, None, None) => {
                paint_ui::standard_hint(ui, &self.core, resp.rect);
                path_ui::standard_hint(ui, &self.core, resp.rect);
                shapes_ui::standard_hint(ui, &self.core, resp.rect);
                sculpt_ui::standard_hint(ui, &self.core, resp.rect);
            }
        }
        palette::show(
            ui,
            resp.rect,
            &mut self.core,
            &mut self.paint,
            &mut self.sculpt,
            &mut self.palette,
        );
    }

    /// One frame of the Paint Mask brush on the viewport's response: paint, draw the cursor
    /// and the brush's toolbar, and ask for the quick cook while a stroke is drawn.
    pub(crate) fn brush_frame(
        &mut self,
        ui: &mut egui::Ui,
        node: NodeId,
        resp: &egui::Response,
        cooked: Option<Arc<tir_core::Field>>,
    ) {
        let view = paint_ui::BrushView {
            surface: self.viewport.surface(),
            camera: &self.viewport.camera,
            rect: resp.rect,
            res: self.cook_res(),
            extent: self.core.project.meta.extent,
            cooked,
            now: ui.input(|i| i.time),
        };
        let out = self.paint.input(&mut self.core, node, resp, &view);
        let (alt, shift) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift));
        if let Some(centre) = self.paint.hover.filter(|_| !alt) {
            let brush = paint_ui::brush_of(&self.core, node, self.paint.tool_now(shift));
            let colour = paint_ui::overlay_colour(&self.core.project.graph, node);
            paint_ui::draw_cursor(&ui.painter_at(resp.rect), &view, centre, &brush, colour);
        }
        drop(view);
        let (reload, live) =
            paint_ui::note_outcome(&out, &mut self.viewport.mask_patch, &mut self.force_cook);
        if reload {
            self.viewport.reload_mask();
        }
        if live {
            self.request_live_cook();
        }
        if self.paint.painting() || out.ended {
            ui.ctx().request_repaint();
        }
        paint_ui::toolbar_overlay(ui, &mut self.paint, &mut self.core, node, resp.rect);
    }

    /// One frame of the Path editor on the viewport's response: edit, draw the paths and the
    /// editor's toolbar, and ask for the quick cook while a point is dragged.
    pub(crate) fn path_frame(&mut self, ui: &mut egui::Ui, node: NodeId, resp: &egui::Response) {
        let out = {
            let view = path_ui::PathView {
                surface: self.viewport.surface(),
                camera: &self.viewport.camera,
                rect: resp.rect,
                extent: self.core.project.meta.extent,
                now: ui.input(|i| i.time),
            };
            let out = self.paths.input(&mut self.core, node, resp, &view);
            let shown = self.paths.shown(&self.core, node);
            let colour = path_ui::overlay_colour(&self.core.project.graph, node);
            path_ui::draw(
                &ui.painter_at(resp.rect),
                &view,
                &shown,
                &self.paths,
                colour,
            );
            out
        };
        if out.full_cook {
            self.force_cook = true;
        }
        if out.live_cook {
            self.request_live_cook();
        }
        if self.paths.dragging() || out.ended {
            ui.ctx().request_repaint();
        }
        path_ui::toolbar_overlay(ui, &mut self.paths, &mut self.core, node, resp.rect);
    }

    /// One frame of the Shapes editor on the viewport's response: edit, draw the footprints
    /// and the editor's toolbar, and ask for the quick cook while a shape is dragged.
    pub(crate) fn shapes_frame(&mut self, ui: &mut egui::Ui, node: NodeId, resp: &egui::Response) {
        let out = {
            let view = path_ui::PathView {
                surface: self.viewport.surface(),
                camera: &self.viewport.camera,
                rect: resp.rect,
                extent: self.core.project.meta.extent,
                now: ui.input(|i| i.time),
            };
            let out = self.shapes.input(&mut self.core, node, resp, &view);
            let shown = self.shapes.shown(&self.core, node);
            shapes_ui::draw(&ui.painter_at(resp.rect), &view, &shown, &self.shapes);
            out
        };
        if out.full_cook {
            self.force_cook = true;
        }
        if out.live_cook {
            self.request_live_cook();
        }
        if self.shapes.dragging() || out.ended {
            ui.ctx().request_repaint();
        }
        shapes_ui::toolbar_overlay(ui, &mut self.shapes, &mut self.core, node, resp.rect);
    }

    /// One frame of the Sculpt editor on the viewport's response: sculpt, draw the brush ring
    /// and the editor's toolbar, and ask for the quick cook while a stroke is drawn.
    pub(crate) fn sculpt_frame(&mut self, ui: &mut egui::Ui, node: NodeId, resp: &egui::Response) {
        let out = {
            let view = path_ui::PathView {
                surface: self.viewport.surface(),
                camera: &self.viewport.camera,
                rect: resp.rect,
                extent: self.core.project.meta.extent,
                now: ui.input(|i| i.time),
            };
            let out = self.sculpt.input(&mut self.core, node, resp, &view);
            let m = ui.input(|i| i.modifiers);
            if let Some(centre) = self.sculpt.hover.filter(|_| !m.alt) {
                let brush = self.sculpt.brush_now(m.ctrl || m.command, m.shift);
                sculpt_ui::draw_cursor(&ui.painter_at(resp.rect), &view, centre, &brush);
            }
            out
        };
        if out.full_cook {
            self.force_cook = true;
        }
        if out.live_cook {
            self.request_live_cook();
        }
        if self.sculpt.painting() || out.ended {
            ui.ctx().request_repaint();
        }
        sculpt_ui::toolbar_overlay(ui, &mut self.sculpt, &mut self.core, node, resp.rect);
    }

    /// Show the selected mask node's mask, whatever overlay is chosen, or in the Mask view the
    /// selected group's mask: when that changes (another node or group, or its mask settings),
    /// ask the cook worker for it with the next cook. This is not a terrain change, so
    /// `cook_rev` stays as it is, and the UI never waits for the mask.
    ///
    /// The Mask view shows one thing: whichever was chosen last of a material layer ("Show on
    /// terrain" in the Material panel) and a mask node's or group's mask (selecting it, or
    /// changing its mask). Choosing a mask unticks the material layer; ticking a material layer
    /// hides the mask until another node, group or mask is chosen.
    pub(crate) fn follow_mask_overlay(&mut self) {
        // The selected Paint Mask while its brush is active, or Path while it is edited.
        let tool = paint_ui::brush_node(&self.core)
            .map(|n| (n, 0))
            .or_else(|| path_ui::path_node(&self.core).map(|n| (n, path_ui::MASK_PIN)));
        if let Some((n, pin)) = tool {
            let want = masks_ui::MaskOverlay {
                source: tir_core::PinRef { node: n, pin },
                invert: false,
                strength: 1.0,
                soften_m: 0.0,
            };
            self.viewport.show_mask = false;
            if self.mask_view.follow(Some(want)) {
                self.viewport.dirty = true;
            }
            return;
        }
        let (g, reg) = (self.core.graph(), &self.core.registry);
        let node = masks_ui::node_mask_overlay(g, reg, self.core.selected);
        let group = self
            .canvas
            .selected_group
            .filter(|_| node.is_none())
            .and_then(|id| masks_ui::overlay_for(g, reg, id));
        let chosen = node.clone().or(group.clone());
        let newly_chosen = chosen.is_some() && chosen != self.last_chosen_overlay;
        self.last_chosen_overlay = chosen;
        if newly_chosen && self.materials.shown_layer().is_some() {
            self.materials.show(None);
        }
        let material = self.materials.shown_layer().is_some();
        let mask_view = self.viewport.settings.overlay == tir_viewport::Overlay::Mask;
        let show_node = node.is_some() && !material;
        let want = if show_node {
            node
        } else {
            group.filter(|_| mask_view && !material)
        };
        if self.viewport.show_mask != show_node {
            self.viewport.show_mask = show_node;
            self.viewport.dirty = true;
        }
        if self.mask_view.follow(want) {
            self.viewport.dirty = true;
        }
    }
}
