//! The 3D/2D viewport as an egui widget: renders offscreen with `tir-viewport` and shows the
//! texture through egui, so no custom paint callback is needed.

use egui_wgpu::RenderState;
use std::sync::Arc;
use tir_core::{ColourField, Field};
use tir_viewport::glam::Vec3;
use tir_viewport::walk::{Ground, WalkCamera};
use tir_viewport::{
    Camera, Overlay, PlantBins, TerrainRenderer, ViewBudget, ViewCamera, ViewInputs, ViewLoader,
    ViewSettings,
};

/// How far the orbiting eye stays above the ground, drawn metres.
pub(crate) const CLEARANCE_M: f32 = 2.0;

/// The mask the viewport shows: one shared from the cook (never copied here), or a brush's
/// mask that is being painted in place (copied once when a whole new view is prepared).
#[derive(Clone, Copy)]
pub enum ShownMask<'a> {
    Shared(&'a Arc<Field>),
    Painted(&'a Field),
}

impl<'a> ShownMask<'a> {
    fn field(self) -> &'a Field {
        match self {
            ShownMask::Shared(f) => f,
            ShownMask::Painted(f) => f,
        }
    }

    /// The mask for the view worker: the shared one itself, or a copy of the painted one.
    fn shared(&self) -> Arc<Field> {
        match self {
            ShownMask::Shared(f) => Arc::clone(f),
            ShownMask::Painted(f) => Arc::new((*f).clone()),
        }
    }
}

/// What mask the renderer was given last. A shared mask is held, so its memory cannot be
/// reused for another one while it is compared against.
#[derive(Default)]
enum MaskKey {
    #[default]
    None,
    Shared(Arc<Field>),
    Painted(usize),
}

impl MaskKey {
    fn of(m: Option<ShownMask<'_>>) -> MaskKey {
        match m {
            None => MaskKey::None,
            Some(ShownMask::Shared(f)) => MaskKey::Shared(Arc::clone(f)),
            Some(ShownMask::Painted(f)) => MaskKey::Painted(f as *const Field as usize),
        }
    }

    fn same(&self, m: Option<ShownMask<'_>>) -> bool {
        match (self, m) {
            (MaskKey::None, None) => true,
            (MaskKey::Shared(a), Some(ShownMask::Shared(b))) => Arc::ptr_eq(a, b),
            (MaskKey::Painted(a), Some(ShownMask::Painted(b))) => *a == b as *const Field as usize,
            _ => false,
        }
    }
}

/// The fields the view being shown (or prepared) was made from. They are held, so a field
/// freed by the app cannot have its memory reused by the next cook and look unchanged.
pub(crate) struct ViewKey {
    height: Arc<Field>,
    colour: Option<Arc<ColourField>>,
    water: Option<Arc<Field>>,
}

fn same_arc<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

impl ViewKey {
    pub(crate) fn same(
        &self,
        height: &Arc<Field>,
        colour: Option<&Arc<ColourField>>,
        water: Option<&Arc<Field>>,
    ) -> bool {
        Arc::ptr_eq(&self.height, height)
            && same_arc(self.colour.as_ref(), colour)
            && same_arc(self.water.as_ref(), water)
    }
}

/// First person (Play here): the viewport looks through this camera instead of the orbit
/// one, at ground level, and offers no controls of its own.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WalkView {
    pub camera: WalkCamera,
    pub underwater: bool,
}

/// What the viewport's right-click menu asked the app for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ViewportPick {
    /// Play here: walk from this ground point (viewport frame).
    PlayHere(Vec3),
}

/// Backdrop behind text drawn over the terrain.
pub(crate) const OVERLAY_FILL: egui::Color32 =
    egui::Color32::from_rgba_premultiplied(14, 16, 20, 200);

/// The viewport's mouse controls in plain words, shown when hovering the 3D button.
const VIEW_CONTROLS_HELP: &str = "Drag to orbit. Right-drag, middle-drag or Shift-drag to pan. Scroll to zoom.\nAlt + left / middle / right mouse: orbit, pan, zoom.\nHold Alt+L and move the mouse: move the sun.";

/// What a mouse drag does to the camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nav {
    Orbit,
    Pan,
    Dolly,
}

/// The range the sun's height can take, in degrees (the View menu slider uses it too).
pub(crate) const SUN_HEIGHT_RANGE: std::ops::RangeInclusive<f32> = 5.0..=85.0;

/// What dragging with `button` does. Without Alt: left orbits (unless a brush is active, then it
/// paints, and with Shift erases), right and middle pan, and Shift makes any other drag pan.
/// With Alt (the Maya and Unreal controls): left orbits, middle pans, right zooms, even with a
/// brush active.
pub(crate) fn nav_for(
    button: egui::PointerButton,
    alt: bool,
    shift: bool,
    painting: bool,
) -> Option<Nav> {
    use egui::PointerButton::*;
    match (button, alt) {
        (Primary, true) if !shift => Some(Nav::Orbit),
        (Middle, true) => Some(Nav::Pan),
        (Secondary, true) => Some(Nav::Dolly),
        (Primary, false) if painting => None,
        (Primary, false) if !shift => Some(Nav::Orbit),
        (Secondary | Middle, false) => Some(Nav::Pan),
        _ if shift => Some(Nav::Pan),
        _ => None,
    }
}

/// How much one drag step scales the camera distance: dragging right or up moves in, left or
/// down moves out, in proportion to the distance dragged.
pub(crate) fn dolly_factor(dx: f32, dy: f32) -> f32 {
    (-(dx - dy) * 0.005).exp().clamp(0.5, 2.0)
}

/// The sun's compass bearing and height (degrees) after the mouse moves by (`dx`, `dy`) points
/// while Alt + L is held: right turns it on, up raises it. The bearing wraps round; the height
/// stays within [`SUN_HEIGHT_RANGE`].
pub(crate) fn sun_after_drag(bearing: f32, height: f32, dx: f32, dy: f32) -> (f32, f32) {
    (
        (bearing + dx * 0.4).rem_euclid(360.0),
        (height - dy * 0.25).clamp(*SUN_HEIGHT_RANGE.start(), *SUN_HEIGHT_RANGE.end()),
    )
}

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
    /// The fields of the view last asked for.
    uploaded: Option<ViewKey>,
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
    /// A tool is active: the left button paints or edits instead of orbiting (Alt + drag
    /// orbits).
    pub painting: bool,
    /// The active tool shows its node's mask: the Mask view shows whatever overlay is chosen.
    pub tool_mask: bool,
    /// A mask node is selected: the Mask view shows its mask whatever overlay is chosen.
    pub show_mask: bool,
    /// The mask last given to the renderer.
    uploaded_mask: MaskKey,
    /// Pixels of the shown mask that changed in place since the last frame (x, y, w, h).
    pub mask_patch: Option<[u32; 4]>,
    /// Prepares new views off the UI thread (made on first use, to wake the UI when done).
    loader: Option<ViewLoader>,
    /// The mask given with the view being prepared, and whether a brush wrote into the shown
    /// mask meanwhile (the prepared copy then misses those strokes).
    requested_mask: MaskKey,
    patched_while_preparing: bool,
    /// The graphics device was lost: nothing more is drawn with it.
    pub(crate) device_lost: bool,
    /// Why the newest view could not be prepared; the last one stays on show.
    prepare_failure: Option<String>,
    /// Play here is on: look through this camera, take no orbit input.
    pub(crate) walk: Option<WalkView>,
    /// Where the right-click menu was opened (screen point) and what it asked for.
    menu_at: Option<egui::Pos2>,
    pub(crate) menu_pick: Option<ViewportPick>,
    /// The Play button was pressed this frame.
    pub(crate) play_clicked: bool,
    /// Alt + L is held: the mouse moves the sun (set by the play code while walking).
    pub(crate) sun_drag: bool,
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
            uploaded: None,
            uploaded_look: 0,
            textured_rev: 0,
            textured_requested: 0,
            probe: None,
            recentre: true,
            painting: false,
            tool_mask: false,
            show_mask: false,
            uploaded_mask: MaskKey::None,
            mask_patch: None,
            loader: None,
            requested_mask: MaskKey::None,
            patched_while_preparing: false,
            device_lost: false,
            prepare_failure: None,
            walk: None,
            menu_at: None,
            menu_pick: None,
            play_clicked: false,
            sun_drag: false,
        }
    }

    /// Move the sun as the mouse moves by (`dx`, `dy`) with Alt + L held. Lighting only: the
    /// view is drawn again, nothing is cooked.
    pub(crate) fn drag_sun(&mut self, dx: f32, dy: f32) {
        let s = &mut self.settings;
        let (bearing, height) = sun_after_drag(s.sun_bearing_deg, s.sun_altitude_deg, dx, dy);
        if bearing != s.sun_bearing_deg || height != s.sun_altitude_deg {
            s.sun_bearing_deg = bearing;
            s.sun_altitude_deg = height;
            self.dirty = true;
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
        height: Option<&Arc<Field>>,
        colour: Option<&Arc<ColourField>>,
        mask: Option<ShownMask<'_>>,
        water: Option<&Arc<Field>>,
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
        // brush is active the left button paints (Shift + left-drag erases, so it does not
        // pan). Alt + left / middle / right drag also orbits, pans and zooms, as in Maya and
        // Unreal, brush or not. In first person the play code moves the camera instead.
        let (alt, shift) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift));
        let free = self.walk.is_none();
        let nav = [
            egui::PointerButton::Primary,
            egui::PointerButton::Secondary,
            egui::PointerButton::Middle,
            egui::PointerButton::Extra1,
            egui::PointerButton::Extra2,
        ]
        .into_iter()
        .filter(|b| free && resp.dragged_by(*b))
        .find_map(|b| nav_for(b, alt, shift, self.painting));
        if let Some(nav) = nav {
            let d = resp.drag_delta();
            match nav {
                Nav::Orbit if self.camera.two_d => self.camera.pan(d.x, d.y),
                Nav::Orbit => self.camera.orbit(-d.x, d.y),
                Nav::Pan => self.camera.pan(d.x, d.y),
                Nav::Dolly => self.camera.zoom(dolly_factor(d.x, d.y)),
            }
            self.dirty = true;
        }

        // Alt + L held over the view: the mouse moves the sun (lighting only, no cook). While
        // walking the play code owns the mouse and does this itself.
        if free {
            let (l_held, delta) = ui.input(|i| {
                (
                    i.modifiers.alt && i.key_down(egui::Key::L),
                    i.pointer.delta(),
                )
            });
            let typing = ui.ctx().text_edit_focused();
            self.sun_drag = l_held && !typing && (self.sun_drag || resp.hovered());
            if self.sun_drag {
                self.drag_sun(delta.x, delta.y);
                ui.ctx().request_repaint();
            }
        }
        if resp.hovered() && free {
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
        if self.dirty {
            self.keep_camera_above_ground();
        }

        // New data is prepared off the UI thread and shown when ready; the old view stays up
        // meanwhile. A new mask alone is swapped in without the rest, and a brush's patch is
        // copied in place.
        let loader = self.loader.get_or_insert_with(|| {
            let ctx = ui.ctx().clone();
            ViewLoader::new(move || ctx.request_repaint())
        });
        if let Some(f) = height.filter(|_| !self.device_lost) {
            let patch = self.mask_patch.take();
            let same = self
                .uploaded
                .as_ref()
                .is_some_and(|k| k.same(f, colour, water));
            if !same {
                // The worker shares the cook's fields; nothing is copied on this thread.
                loader.request(
                    ViewInputs {
                        height: Arc::clone(f),
                        colour: colour.cloned(),
                        mask: mask.map(|m| m.shared()),
                        water: water.cloned(),
                    },
                    ViewBudget::for_device(&self.device),
                );
                self.uploaded = Some(ViewKey {
                    height: Arc::clone(f),
                    colour: colour.cloned(),
                    water: water.cloned(),
                });
                self.requested_mask = MaskKey::of(mask);
                self.patched_while_preparing = false;
            } else if !self.uploaded_mask.same(mask) {
                self.terrain
                    .set_mask(&self.device, &self.queue, mask.map(|m| m.field()));
                self.uploaded_mask = MaskKey::of(mask);
                self.dirty = true;
            } else if let (Some(r), Some(m)) = (patch, mask)
                && self.terrain.write_mask_rect(&self.queue, m.field(), r)
            {
                self.patched_while_preparing |= loader.pending();
                self.dirty = true;
            }
        }
        let view = loader.poll();
        // After the poll, so the frame that brings a failure says so instead of "Preparing".
        let preparing = loader.pending();
        self.prepare_failure = loader.failure().map(str::to_string);
        if let Some(view) = view {
            self.terrain.apply(&self.device, &self.queue, view);
            // Strokes painted while it was prepared are in the live mask only: send it again.
            let requested = std::mem::take(&mut self.requested_mask);
            self.uploaded_mask = if self.patched_while_preparing {
                MaskKey::None
            } else {
                requested
            };
            self.dirty = true;
            if self.recentre {
                let (lo, hi) = self.terrain.height_range;
                self.camera.target.y = (lo + hi) * 0.5;
                self.recentre = false;
            }
            self.keep_camera_above_ground();
        }
        let shown = height.is_some() && self.terrain.field.is_some() && !self.device_lost;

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

        if self.dirty
            && shown
            && let Some((tex, w, h)) = self.target.as_ref()
        {
            let view = tex.create_view(&Default::default());
            let mut enc = self.device.create_command_encoder(&Default::default());
            let mut settings = self.settings.clone();
            if self.tool_mask || self.show_mask {
                settings.overlay = Overlay::Mask;
            }
            let camera: &dyn ViewCamera = match &self.walk {
                Some(walk) => {
                    settings.ground_level = true;
                    settings.underwater = walk.underwater;
                    settings.overlay = Overlay::None;
                    &walk.camera
                }
                None => &self.camera,
            };
            self.terrain.render(
                &self.device,
                &self.queue,
                &mut enc,
                &view,
                *w,
                *h,
                camera,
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
            if let Some(why) = self.prepare_failure.as_ref().filter(|_| !preparing) {
                ui.painter().text(
                    rect.right_top() + egui::vec2(-12.0, 12.0),
                    egui::Align2::RIGHT_TOP,
                    format!("The view could not be updated ({why}); the last one is shown."),
                    egui::FontId::proportional(12.0),
                    crate::theme::WARNING,
                );
            }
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
                if self.device_lost {
                    "The graphics device stopped. Save your work and restart Tír to see the terrain."
                } else if self.prepare_failure.is_some() && !preparing {
                    "This terrain could not be shown. Try another node or a smaller size."
                } else if height.is_some() {
                    "Preparing view…"
                } else {
                    "Add a node to see terrain"
                },
                egui::FontId::proportional(16.0),
                egui::Color32::GRAY,
            );
        }

        // First person: just the picture; the play code draws its own HUD.
        if self.walk.is_some() {
            self.probe = None;
            return resp;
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
        if self.sun_drag {
            let label = painter.layout_no_wrap(
                format!(
                    "Sun: bearing {:.0}°, height {:.0}°",
                    self.settings.sun_bearing_deg, self.settings.sun_altitude_deg
                ),
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
            let pos = egui::pos2(rect.center().x - label.size().x * 0.5, rect.bottom() - 48.0);
            painter.rect_filled(
                egui::Rect::from_min_size(pos, label.size()).expand2(egui::vec2(8.0, 5.0)),
                6.0,
                OVERLAY_FILL,
            );
            painter.galley(pos, label, egui::Color32::WHITE);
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
        self.context_menu(&resp, shown);
        resp
    }

    /// The right-click menu: opens on a secondary click without a drag (a drag pans). Not
    /// while a brush or the path editor has the viewport.
    fn context_menu(&mut self, resp: &egui::Response, shown: bool) {
        if self.painting || !shown {
            return;
        }
        // Alt + right mouse is the zoom: a click with Alt held opens no menu.
        if resp.secondary_clicked() && resp.ctx.input(|i| i.modifiers.alt) {
            return;
        }
        if resp.secondary_clicked() {
            self.menu_at = resp.interact_pointer_pos();
        }
        let rect = resp.rect;
        resp.context_menu(|ui| {
            let point = self.menu_at.and_then(|p| self.pick(p, rect));
            let why = "Point at the terrain";
            let on = |ui: &mut egui::Ui, text: &str, hint: &str| {
                ui.add_enabled(point.is_some(), egui::Button::new(text))
                    .on_hover_text(hint)
                    .on_disabled_hover_text(why)
                    .clicked()
            };
            if on(
                ui,
                "Play here",
                "Walk the terrain at eye level from this spot (F5)",
            ) {
                self.menu_pick = point.map(ViewportPick::PlayHere);
                ui.ctx().request_repaint();
                ui.close();
            }
            if on(ui, "Frame here", "Turn the view around this spot") {
                if let Some(p) = point {
                    self.camera.target = p;
                    self.dirty = true;
                }
                ui.close();
            }
            if on(ui, "Look from here", "A low view from just above this spot") {
                if let Some(p) = point {
                    self.look_from(p);
                }
                ui.close();
            }
            if on(ui, "Copy world position", "Copy x, y and height in metres") {
                if let (Some(p), Some(s)) = (point, self.surface()) {
                    let [x, y] = s.world_xz(p);
                    let h = p.y / self.settings.exaggeration.max(1e-6);
                    ui.ctx().copy_text(format!("{x:.1}, {y:.1}, {h:.1}"));
                }
                ui.close();
            }
            ui.separator();
            if ui.button("Reset camera").clicked() {
                self.reset_camera(self.terrain.extent_m[0]);
                ui.close();
            }
        });
    }

    /// The ground point under screen point `pos` of the viewport `rect`, viewport frame.
    pub(crate) fn pick(&self, pos: egui::Pos2, rect: egui::Rect) -> Option<Vec3> {
        let s = self.surface()?;
        let nx = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let ny = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
        s.pick(
            &self.camera,
            [nx, ny],
            rect.width() / rect.height().max(1.0),
        )
    }

    /// Look from just above `p` along the current view direction (orbit camera, 3D).
    fn look_from(&mut self, p: Vec3) {
        let c = &mut self.camera;
        c.two_d = false;
        let dir = Vec3::new(-c.yaw.cos(), 0.0, -c.yaw.sin());
        c.distance = 200.0;
        c.pitch = 0.12;
        c.target = p + dir * (c.distance * c.pitch.cos());
        c.target.y = p.y + 25.0 - c.distance * c.pitch.sin();
        self.dirty = true;
        self.keep_camera_above_ground();
    }

    /// The drawn ground for the first-person walker (the mesh exactly), with `water` and the
    /// sea level setting.
    pub(crate) fn ground(&self, water: Option<Arc<Field>>) -> Option<Ground> {
        let s = &self.settings;
        self.terrain.ground(s.exaggeration, water, s.water_level_m)
    }

    /// Foliage instances to draw (or none).
    pub(crate) fn set_foliage(&mut self, bins: Option<Arc<PlantBins>>) {
        let same = match (self.terrain.foliage(), &bins) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same && !self.device_lost {
            self.terrain.set_foliage(&self.device, &self.queue, bins);
            self.dirty = true;
        }
    }

    /// Tells shown terrains apart (a new cook is a new field).
    pub(crate) fn ground_key(&self) -> usize {
        self.terrain
            .field
            .as_ref()
            .map_or(0, |f| Arc::as_ptr(f) as usize)
    }

    pub(crate) fn has_foliage(&self) -> bool {
        self.terrain.foliage().is_some()
    }

    /// Copy the whole mask again next frame, even if it looks like the same one: a brush
    /// stroke's mask is new memory that may sit where an old one was.
    pub fn reload_mask(&mut self) {
        self.uploaded_mask = MaskKey::None;
        self.mask_patch = None;
    }

    /// Keep the orbiting eye above the drawn ground, so it never looks from underneath.
    fn keep_camera_above_ground(&mut self) {
        if let Some(f) = self.terrain.field.as_ref() {
            let s = tir_viewport::Surface {
                field: f,
                range: self.terrain.height_range,
                exaggeration: self.settings.exaggeration,
            };
            self.camera
                .keep_above(|x, z| s.height_at(x, z), CLEARANCE_M);
        }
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
        if ui
            .button("▶ Play")
            .on_hover_text("Walk the terrain at eye level (F5). Esc comes back.")
            .clicked()
        {
            self.play_clicked = true;
            ui.ctx().request_repaint();
        }
        ui.separator();
        if ui
            .selectable_label(!self.camera.two_d, "3D")
            .on_hover_text(VIEW_CONTROLS_HELP)
            .clicked()
        {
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
        if self.has_foliage() {
            ui.separator();
            if ui
                .checkbox(&mut self.settings.show_foliage, "Show foliage")
                .on_hover_text("Draw the Foliage Scatter's plants and rocks on the terrain.")
                .changed()
            {
                self.dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    fn field(v: f32) -> Arc<Field> {
        Arc::new(Field::from_fn(16, 16, Extent::default(), |_, _| v))
    }

    /// The fields a view was made from are held and compared by identity: the same Arcs are
    /// the same view, a new cook's are not, whatever their addresses.
    #[test]
    fn views_are_told_apart_by_the_fields_they_share() {
        let (h, w) = (field(1.0), field(0.0));
        let key = ViewKey {
            height: Arc::clone(&h),
            colour: None,
            water: Some(Arc::clone(&w)),
        };
        assert!(key.same(&h, None, Some(&w)));
        assert!(!key.same(&field(1.0), None, Some(&w)), "a new height");
        assert!(!key.same(&h, None, None), "water gone");
        // The key keeps the field alive: dropping the app's copy cannot free it.
        drop(h);
        assert_eq!(Arc::strong_count(&key.height), 1);
        let m = field(0.5);
        let shared = MaskKey::of(Some(ShownMask::Shared(&m)));
        assert!(shared.same(Some(ShownMask::Shared(&m))));
        assert!(!shared.same(Some(ShownMask::Shared(&field(0.5)))));
        assert!(!shared.same(None));
        assert!(MaskKey::None.same(None));
        // A shared mask goes to the view worker as itself, not a copy.
        assert!(Arc::ptr_eq(&ShownMask::Shared(&m).shared(), &m));
    }

    /// Orbiting below the ground lifts the eye back above it.
    #[test]
    fn the_orbit_camera_never_goes_underground() {
        let Some(rs) = crate::test_render_state() else {
            eprintln!("no wgpu adapter: skipping the camera test");
            return;
        };
        let mut w = ViewportWidget::new(&rs);
        let ground = 800.0;
        let h = Arc::new(Field::from_fn(64, 64, Extent::default(), |_, _| ground));
        w.terrain.upload_shared(
            &w.device,
            &w.queue,
            ViewInputs {
                height: h,
                colour: None,
                mask: None,
                water: None,
            },
        );
        w.camera.target.y = 0.0;
        w.camera.pitch = 0.05;
        w.camera.orbit(0.0, -400.0);
        assert!(w.camera.eye().y < ground, "the test starts underground");
        w.keep_camera_above_ground();
        let floor = ground * w.settings.exaggeration + CLEARANCE_M;
        assert!(
            w.camera.eye().y >= floor - 0.01,
            "{} < {floor}",
            w.camera.eye().y
        );
    }

    use egui::PointerButton::*;

    #[test]
    fn alt_buttons_orbit_pan_and_dolly_even_with_a_brush() {
        for painting in [false, true] {
            assert_eq!(nav_for(Primary, true, false, painting), Some(Nav::Orbit));
            assert_eq!(nav_for(Middle, true, false, painting), Some(Nav::Pan));
            assert_eq!(nav_for(Secondary, true, false, painting), Some(Nav::Dolly));
        }
    }

    #[test]
    fn without_alt_the_old_mapping_holds() {
        assert_eq!(nav_for(Primary, false, false, false), Some(Nav::Orbit));
        assert_eq!(nav_for(Primary, false, false, true), None);
        assert_eq!(nav_for(Primary, false, true, false), Some(Nav::Pan));
        // With a brush, Shift + left-drag erases: it must not pan.
        assert_eq!(nav_for(Primary, false, true, true), None);
        assert_eq!(nav_for(Secondary, false, false, false), Some(Nav::Pan));
        assert_eq!(nav_for(Middle, false, false, true), Some(Nav::Pan));
    }

    #[test]
    fn dolly_right_or_up_moves_in_left_or_down_out() {
        assert!(dolly_factor(10.0, 0.0) < 1.0);
        assert!(dolly_factor(0.0, -10.0) < 1.0);
        assert!(dolly_factor(-10.0, 0.0) > 1.0);
        assert!(dolly_factor(0.0, 10.0) > 1.0);
        assert!(dolly_factor(40.0, 0.0) < dolly_factor(10.0, 0.0));
        assert_eq!(dolly_factor(0.0, 0.0), 1.0);
    }

    #[test]
    fn sun_drag_turns_and_raises_within_limits() {
        let (az, h) = sun_after_drag(300.0, 30.0, 10.0, -20.0);
        assert!(az > 300.0 && h > 30.0);
        assert!(sun_after_drag(350.0, 30.0, 100.0, 0.0).0 < 360.0);
        assert!(sun_after_drag(5.0, 30.0, -100.0, 0.0).0 >= 0.0);
        assert_eq!(sun_after_drag(0.0, 80.0, 0.0, -1000.0).1, 85.0);
        assert_eq!(sun_after_drag(0.0, 10.0, 0.0, 1000.0).1, 5.0);
        assert_eq!(sun_after_drag(300.0, 30.0, 0.0, 0.0), (300.0, 30.0));
    }
}
