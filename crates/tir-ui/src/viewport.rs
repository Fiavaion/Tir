//! The 3D/2D viewport as an egui widget: renders offscreen with `tir-viewport` and shows the
//! texture through egui, so no custom paint callback is needed.

use egui_wgpu::RenderState;
use std::sync::Arc;
use tir_core::{ColourField, Field};
use tir_viewport::{
    Camera, Overlay, TerrainRenderer, ViewBudget, ViewInputs, ViewLoader, ViewSettings,
};

/// Backdrop behind text drawn over the terrain.
pub(crate) const OVERLAY_FILL: egui::Color32 =
    egui::Color32::from_rgba_premultiplied(14, 16, 20, 200);

pub struct ViewportWidget {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer_lock: std::sync::Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
    format: wgpu::TextureFormat,
    terrain: TerrainRenderer,
    target: Option<(wgpu::Texture, u32, u32)>,
    tex_id: Option<egui::TextureId>,
    pub camera: Camera,
    pub settings: ViewSettings,
    pub dirty: bool,
    pub requested_rev: u64,
    uploaded_ptr: usize,
    /// The material look and weights last given to the renderer.
    uploaded_look: usize,
    /// Bumped when View ▸ Textured preview changes on a project with a material, and the value
    /// last sent to the cook worker: the material is cooked again (textures decoded or
    /// dropped) without counting as a terrain change.
    pub textured_rev: u64,
    pub textured_requested: u64,
    pub probe: Option<(f32, f32, f32, f32)>,
    /// After a reset, aim the camera at the terrain's mid height on the next upload.
    recentre: bool,
    /// A brush is active: the left button paints instead of orbiting (Alt + drag orbits), and
    /// the Mask view shows whatever overlay is chosen.
    pub painting: bool,
    /// A mask node is selected: the Mask view shows its mask whatever overlay is chosen.
    pub show_mask: bool,
    /// The mask last given to the renderer.
    uploaded_mask: usize,
    /// Pixels of the shown mask that changed in place since the last frame (x, y, w, h).
    pub mask_patch: Option<[u32; 4]>,
    /// Prepares new views off the UI thread (made on first use, to wake the UI when done).
    loader: Option<ViewLoader>,
    /// The mask given with the view being prepared, and whether a brush wrote into the shown
    /// mask meanwhile (the prepared copy then misses those strokes).
    requested_mask: usize,
    patched_while_preparing: bool,
}

impl ViewportWidget {
    pub fn new(rs: &RenderState) -> Self {
        ViewportWidget {
            device: rs.device.clone(),
            queue: rs.queue.clone(),
            renderer_lock: rs.renderer.clone(),
            format: rs.target_format,
            terrain: TerrainRenderer::new(&rs.device, rs.target_format),
            target: None,
            tex_id: None,
            camera: Camera::for_extent(4096.0),
            settings: ViewSettings {
                textured: crate::load_textured_preview(),
                ..ViewSettings::default()
            },
            dirty: true,
            requested_rev: 0,
            uploaded_ptr: 0,
            uploaded_look: 0,
            textured_rev: 0,
            textured_requested: 0,
            probe: None,
            recentre: true,
            painting: false,
            show_mask: false,
            uploaded_mask: 0,
            mask_patch: None,
            loader: None,
            requested_mask: 0,
            patched_while_preparing: false,
        }
    }

    pub fn reset_camera(&mut self, size_m: f32) {
        let two_d = self.camera.two_d;
        self.camera = Camera::for_extent(size_m);
        self.camera.two_d = two_d;
        self.recentre = true;
        self.dirty = true;
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        height: Option<&Field>,
        colour: Option<&ColourField>,
        mask: Option<&Field>,
        water: Option<&Field>,
        material: Option<&crate::cook::MaterialLook>,
    ) -> egui::Response {
        let avail = ui.available_size();
        let (rect, resp) = ui.allocate_exact_size(avail, egui::Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let (w, h) = (
            ((rect.width() * ppp) as u32).max(8),
            ((rect.height() * ppp) as u32).max(8),
        );

        // Input: left-drag orbits, right/middle-drag or shift-drag pans, scroll zooms. While a
        // brush is active the left button paints, and Alt + left-drag orbits.
        let alt = ui.input(|i| i.modifiers.alt);
        let orbit = !self.painting || alt;
        if orbit
            && resp.dragged_by(egui::PointerButton::Primary)
            && !ui.input(|i| i.modifiers.shift)
        {
            let d = resp.drag_delta();
            if self.camera.two_d {
                self.camera.pan(d.x, d.y);
            } else {
                self.camera.orbit(-d.x, d.y);
            }
            self.dirty = true;
        } else if resp.dragged_by(egui::PointerButton::Secondary)
            || resp.dragged_by(egui::PointerButton::Middle)
            || (resp.dragged() && ui.input(|i| i.modifiers.shift))
        {
            let d = resp.drag_delta();
            self.camera.pan(d.x, d.y);
            self.dirty = true;
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            let zoom = ui.input(|i| i.zoom_delta());
            if scroll.abs() > 0.0 {
                self.camera.zoom((1.0 - scroll * 0.002).clamp(0.5, 2.0));
                self.dirty = true;
            }
            if (zoom - 1.0).abs() > 1e-3 {
                self.camera.zoom(1.0 / zoom);
                self.dirty = true;
            }
        }

        // New data is prepared off the UI thread and shown when ready; the old view stays up
        // meanwhile. A new mask alone is swapped in without the rest, and a brush's patch is
        // copied in place.
        let mask_ptr = mask.map(|m| m as *const Field as usize).unwrap_or(0);
        let loader = self.loader.get_or_insert_with(|| {
            let ctx = ui.ctx().clone();
            ViewLoader::new(move || ctx.request_repaint())
        });
        if let Some(f) = height {
            let ptr = f as *const Field as usize
                ^ colour
                    .map(|c| c as *const ColourField as usize)
                    .unwrap_or(0)
                ^ water
                    .map(|m| (m as *const Field as usize) << 1)
                    .unwrap_or(0);
            let patch = self.mask_patch.take();
            if ptr != self.uploaded_ptr {
                // The worker needs its own copies (the cook's fields arrive here borrowed).
                loader.request(
                    ViewInputs {
                        height: Arc::new(f.clone()),
                        colour: colour.map(|c| Arc::new(c.clone())),
                        mask: mask.map(|m| Arc::new(m.clone())),
                        water: water.map(|w| Arc::new(w.clone())),
                    },
                    ViewBudget::for_device(&self.device),
                );
                self.uploaded_ptr = ptr;
                self.requested_mask = mask_ptr;
                self.patched_while_preparing = false;
            } else if mask_ptr != self.uploaded_mask {
                self.terrain.set_mask(&self.device, &self.queue, mask);
                self.uploaded_mask = mask_ptr;
                self.dirty = true;
            } else if let (Some(r), Some(m)) = (patch, mask)
                && self.terrain.write_mask_rect(&self.queue, m, r)
            {
                self.patched_while_preparing |= loader.pending();
                self.dirty = true;
            }
        }
        let preparing = loader.pending();
        if let Some(view) = loader.poll() {
            self.terrain.apply(&self.device, &self.queue, view);
            // Strokes painted while it was prepared are in the live mask only: send it again.
            self.uploaded_mask = if self.patched_while_preparing {
                0
            } else {
                self.requested_mask
            };
            self.dirty = true;
            if self.recentre {
                let (lo, hi) = self.terrain.height_range;
                self.camera.target.y = (lo + hi) * 0.5;
                self.recentre = false;
            }
        }
        let shown = height.is_some() && self.terrain.field.is_some();

        // The material's look: textures already decoded on the cook worker are queued here and
        // copied a few per frame by the renderer; numbers alone just update a uniform.
        let look_ptr = material
            .map(|(l, w)| Arc::as_ptr(l) as usize ^ (Arc::as_ptr(w) as usize) << 1)
            .unwrap_or(0);
        if height.is_some() && look_ptr != self.uploaded_look {
            self.terrain.set_material(
                &self.device,
                &self.queue,
                material.map(|(l, _)| l.as_ref()),
                material.map(|(_, w)| w.as_ref()),
            );
            self.uploaded_look = look_ptr;
            self.dirty = true;
        }

        // (Re)create the offscreen target on resize.
        let needs_target = !matches!(&self.target, Some((_, tw, th)) if *tw == w && *th == h);
        if needs_target {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("viewport"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = tex.create_view(&Default::default());
            let mut r = self.renderer_lock.write();
            match self.tex_id {
                Some(id) => r.update_egui_texture_from_wgpu_texture(
                    &self.device,
                    &view,
                    wgpu::FilterMode::Linear,
                    id,
                ),
                None => {
                    self.tex_id = Some(r.register_native_texture(
                        &self.device,
                        &view,
                        wgpu::FilterMode::Linear,
                    ))
                }
            }
            self.target = Some((tex, w, h));
            self.dirty = true;
        }

        if self.dirty && shown {
            let (tex, w, h) = self.target.as_ref().unwrap();
            let view = tex.create_view(&Default::default());
            let mut enc = self.device.create_command_encoder(&Default::default());
            let mut settings = self.settings.clone();
            if self.painting || self.show_mask {
                settings.overlay = Overlay::Mask;
            }
            self.terrain.render(
                &self.device,
                &self.queue,
                &mut enc,
                &view,
                *w,
                *h,
                &self.camera,
                &settings,
            );
            self.queue.submit([enc.finish()]);
            // Draw again next frame while material textures are still being copied.
            self.dirty = self.terrain.textures_pending() > 0;
            if self.dirty {
                ui.ctx().request_repaint();
            }
        }

        if let Some(id) = self.tex_id
            && shown
        {
            ui.painter().image(
                id,
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            if preparing {
                ui.painter().text(
                    rect.right_top() + egui::vec2(-12.0, 12.0),
                    egui::Align2::RIGHT_TOP,
                    "Preparing view…",
                    egui::FontId::proportional(12.0),
                    egui::Color32::WHITE,
                );
            }
        } else {
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_rgb(28, 30, 36));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if height.is_some() {
                    "Preparing view…"
                } else {
                    "Add a node to see terrain"
                },
                egui::FontId::proportional(16.0),
                egui::Color32::GRAY,
            );
        }

        // Value probe (FR-G4).
        self.probe = None;
        let mut probe_text = None;
        if let Some(pos) = resp.hover_pos() {
            let nx = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
            let ny = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
            if let Some((wx, wz)) = self
                .camera
                .ground_point(nx, ny, rect.width() / rect.height())
                && let Some((hm, slope)) = self.terrain.probe(wx, wz)
            {
                self.probe = Some((wx, wz, hm, slope));
                probe_text = Some(format!(
                    "x {wx:.0} m  y {wz:.0} m\nheight {hm:.1} m\nslope {slope:.1}°"
                ));
            }
        }
        if let Some(t) = probe_text.filter(|_| !self.painting) {
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.monospace(t);
            });
        }

        // Scale bar and view controls, drawn over the viewport. Both sit on a dark translucent
        // backdrop so they stay readable over snow, sand or grass.
        let painter = ui.painter();
        let origin = rect.left_bottom() + egui::vec2(16.0, -16.0);
        let km_px = 1000.0 / self.camera.distance * rect.height() * 0.9;
        if km_px > 20.0 && km_px < rect.width() * 0.8 {
            let label = painter.layout_no_wrap(
                "1 km (approx.)".into(),
                egui::FontId::proportional(11.0),
                egui::Color32::WHITE,
            );
            let label_pos = origin + egui::vec2(0.0, -6.0 - label.size().y);
            let backdrop = egui::Rect::from_min_max(
                label_pos - egui::vec2(8.0, 5.0),
                origin + egui::vec2(km_px.max(label.size().x) + 8.0, 6.0),
            );
            painter.rect_filled(backdrop, 6.0, OVERLAY_FILL);
            painter.line_segment(
                [origin, origin + egui::vec2(km_px, 0.0)],
                egui::Stroke::new(2.0, egui::Color32::WHITE),
            );
            painter.galley(label_pos, label, egui::Color32::WHITE);
        }
        let overlay_rect = egui::Rect::from_min_max(
            rect.left_top() + egui::vec2(8.0, 8.0),
            rect.right_bottom() - egui::vec2(8.0, 8.0),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(overlay_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        // Dark-theme widgets whatever the system theme, so the text contrasts with the backdrop
        // and the selected toggle keeps its highlighted fill.
        child.style_mut().visuals = egui::Visuals::dark();
        egui::Frame::new()
            .fill(OVERLAY_FILL)
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(6, 4))
            .show(&mut child, |ui| {
                ui.horizontal(|ui| self.toolbar(ui));
            });
        resp
    }

    /// Copy the whole mask again next frame, even if it looks like the same one: a brush
    /// stroke's mask is new memory that may sit where an old one was.
    pub fn reload_mask(&mut self) {
        self.uploaded_mask = 0;
        self.mask_patch = None;
    }

    /// The cooked surface as the viewport draws it (for picking), if there is one.
    pub fn surface(&self) -> Option<tir_viewport::Surface<'_>> {
        let f = self.terrain.field.as_ref()?;
        Some(tir_viewport::Surface {
            field: f,
            range: self.terrain.height_range,
            exaggeration: self.settings.exaggeration,
        })
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        if ui.selectable_label(!self.camera.two_d, "3D").clicked() {
            self.camera.two_d = false;
            self.dirty = true;
        }
        if ui.selectable_label(self.camera.two_d, "2D").clicked() {
            self.camera.two_d = true;
            self.dirty = true;
        }
        ui.separator();
        for (o, label) in [
            (Overlay::None, "Colour"),
            (Overlay::Hillshade, "Shade"),
            (Overlay::Slope, "Slope"),
            (Overlay::Mask, "Mask"),
        ] {
            if ui
                .selectable_label(self.settings.overlay == o, label)
                .clicked()
            {
                self.settings.overlay = o;
                self.dirty = true;
            }
        }
        ui.separator();
        let mut water = self.settings.water_level_m.is_finite();
        let toggled = ui
            .checkbox(&mut water, "Sea level")
            .on_hover_text("A flat sea-level plane across the terrain. Rivers and lakes from the graph are separate and always shown.")
            .changed();
        if toggled {
            self.settings.water_level_m = if water { 0.0 } else { f32::NEG_INFINITY };
            self.dirty = true;
        }
        if water
            && ui
                .add(
                    egui::DragValue::new(&mut self.settings.water_level_m)
                        .range(-500.0..=3000.0)
                        .speed(1.0)
                        .suffix(" m"),
                )
                .changed()
        {
            self.dirty = true;
        }
    }
}
