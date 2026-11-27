//! Play here: walk the terrain at eye level in the viewport.
//!
//! Entered from the viewport's right-click menu (at the clicked spot), a node's right-click
//! menu (the map centre, viewing that node's result), the viewport's Play button or F5 (where
//! the editing camera looks). While playing:
//! - the viewport looks through the walker's eyes ([`crate::viewport::WalkView`]) and draws
//!   no controls of its own, only the HUD here;
//! - the cursor is grabbed (Locked, or Confined where locking is not offered) and hidden, and
//!   mouse look reads raw mouse motion, else re-centres the pointer and reads its offset;
//! - keys are read only while no text box wants them, keyboard focus is let go every frame,
//!   and every key is taken out of the input so nothing else (shortcuts, text boxes) acts on
//!   them;
//! - Esc is handled first: it gives the cursor back and restores the editing camera.
//!
//! Physics is `tir_viewport::walk`; the frame time goes in, capped there. Foliage comes from a
//! Foliage Scatter node, scattered on a background job ([`FoliageFeed`]) and drawn by the
//! renderer in the 3D view and in Play.

use crate::TirApp;
use crate::jobs::{Job, Poll};
use crate::viewport::{OVERLAY_FILL, ViewportPick, WalkView};
use egui::{Key, Modifiers};
use std::sync::Arc;
use tir_core::NodeId;
use tir_nodes::foliage::{FOLIAGE_SCATTER, FoliageKind};
use tir_viewport::glam::Vec3;
use tir_viewport::walk::{Medium, WalkCamera, WalkInput, Walker};
use tir_viewport::{Camera, PlantBins, PlantInstance};

/// Turn per unit of raw mouse motion (about a pixel), radians.
pub(crate) const LOOK_RAD_PER_UNIT: f32 = 0.0025;

/// Largest believable raw mouse motion in one event. Remote-control tools and pen tablets
/// send absolute positions (0 to 65535 across the screen) that winit passes on as motion;
/// one such reading would swing the view to the ground and every later one keep it there.
const RAW_MOTION_MAX: f32 = 1000.0;

/// This raw "motion" is really an absolute position (see [`RAW_MOTION_MAX`]).
fn raw_is_absolute(d: egui::Vec2) -> bool {
    d.x.abs() > RAW_MOTION_MAX || d.y.abs() > RAW_MOTION_MAX
}
/// Scroll points per mouse-wheel notch.
const POINTS_PER_NOTCH: f32 = 50.0;
/// The one-line tutorial shown in Learning mode.
pub(crate) const LEARNING_HINT: &str =
    "Walk with W A S D or the arrow keys, look with the mouse, Shift runs, Space jumps.";

/// Where to start walking.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PlayRequest {
    /// A ground point (viewport frame).
    At(Vec3),
    /// Where the editing camera looks (Play button, F5).
    Here,
    /// The map centre, viewing this node's result.
    Node(NodeId),
}

/// A walk in progress.
pub(crate) struct PlayState {
    pub(crate) walker: Walker,
    /// The editing camera and height exaggeration, restored on Esc (Play walks real heights).
    saved_camera: Camera,
    saved_exaggeration: f32,
    last_time: Option<f64>,
    /// Raw mouse motion has arrived (else the pointer is re-centred and its offset read).
    raw_seen: bool,
    /// Raw motion has carried absolute positions: it is ignored and the pointer read instead.
    raw_absolute: bool,
    /// The pointer has been put back in the middle once. Until then its offset from the middle
    /// is where the user clicked to start Play, not motion, and must not turn the view.
    centred: bool,
    /// The ground the walker was put on (its field), to notice a new cook under it.
    ground_key: usize,
    /// The viewport's rect last frame (for re-centring the pointer).
    rect: Option<egui::Rect>,
}

/// The editing camera's heading, as a walker's yaw (looking north from the top-down view).
fn heading_of(cam: &Camera) -> f32 {
    if cam.two_d {
        return -std::f32::consts::FRAC_PI_2;
    }
    let f = cam.target - cam.eye();
    f.z.atan2(f.x)
}

/// The walker starts looking out toward the horizon, a little below level, whatever the
/// editing camera's (often steep, downward) pitch was.
const START_PITCH_DEG: f32 = -5.0;

fn compass_name(deg: f32) -> &'static str {
    const N: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    N[(((deg + 22.5).rem_euclid(360.0)) / 45.0) as usize % 8]
}

impl TirApp {
    pub(crate) fn playing(&self) -> bool {
        self.play.is_some()
    }

    /// Ask to start walking (picked up at the start of the next frame).
    pub(crate) fn request_play(&mut self, r: PlayRequest) {
        if self.play.is_none() {
            self.play_request = Some(r);
        }
    }

    /// Early in each frame, before any panel: start a requested walk (F5, the Play button, a
    /// menu), then the walker's input and physics. Esc first.
    pub(crate) fn play_frame(&mut self, ctx: &egui::Context) {
        if let Some(ViewportPick::PlayHere(p)) = self.viewport.menu_pick.take() {
            self.request_play(PlayRequest::At(p));
        }
        if std::mem::take(&mut self.viewport.play_clicked) {
            self.request_play(PlayRequest::Here);
        }
        if self.play.is_none()
            && !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5))
        {
            self.request_play(PlayRequest::Here);
        }
        if let Some(r) = self.play_request.take() {
            self.start_play(ctx, r);
        }
        if self.play.is_some() {
            self.play_step(ctx);
        }
    }

    fn start_play(&mut self, ctx: &egui::Context, r: PlayRequest) {
        if self.viewport.ground(None).is_none() {
            self.core.status = "There is no terrain to walk on yet.".into();
            return;
        }
        // Walking is at real heights: no exaggeration while playing.
        let saved_exaggeration = self.viewport.settings.exaggeration;
        self.viewport.settings.exaggeration = 1.0;
        let ground = self
            .viewport
            .ground(self.water_result.clone())
            .expect("checked above");
        let size = ground.size();
        let cam = self.viewport.camera.clone();
        let (x, z) = match r {
            PlayRequest::At(p) => (p.x, p.z),
            PlayRequest::Here => (cam.target.x, cam.target.z),
            PlayRequest::Node(n) => {
                let shown = self.core.solo.or(self.core.graph().result_node());
                if shown != Some(n) {
                    self.core.solo = Some(n);
                    self.core.cook_rev += 1;
                }
                (size[0] * 0.5, size[1] * 0.5)
            }
        };
        let mut walker = Walker::spawn(&ground, x, z, heading_of(&cam));
        walker.pitch = START_PITCH_DEG.to_radians();
        grab_cursor(ctx, true);
        let_go_of_focus(ctx);
        self.play = Some(PlayState {
            walker,
            saved_camera: cam,
            saved_exaggeration,
            last_time: None,
            raw_seen: false,
            raw_absolute: false,
            centred: false,
            ground_key: self.viewport.ground_key(),
            rect: None,
        });
        self.core.status = "Playing: Esc comes back to editing.".into();
        self.place_walk_camera(&ground);
        ctx.request_repaint();
    }

    /// Leave Play: give the cursor back and show the editing camera as it was.
    pub(crate) fn stop_play(&mut self, ctx: &egui::Context) {
        let Some(st) = self.play.take() else { return };
        grab_cursor(ctx, false);
        self.viewport.walk = None;
        self.viewport.camera = st.saved_camera;
        self.viewport.settings.exaggeration = st.saved_exaggeration;
        self.viewport.dirty = true;
        self.core.status = "Back to editing.".into();
    }

    fn place_walk_camera(&mut self, ground: &tir_viewport::walk::Ground) {
        let Some(st) = &self.play else { return };
        let camera = WalkCamera::of(&st.walker);
        self.viewport.walk = Some(WalkView {
            camera,
            underwater: ground.under_water(camera.eye),
        });
        self.viewport.dirty = true;
    }

    fn play_step(&mut self, ctx: &egui::Context) {
        let Some(ground) = self.viewport.ground(self.water_result.clone()) else {
            return;
        };
        let key = self.viewport.ground_key();
        let now = ctx.input(|i| i.time);
        let st = self.play.as_mut().expect("playing");
        // A new cook under the walker: stand on the new ground where we were.
        if st.ground_key != key {
            st.ground_key = key;
            let w = &st.walker;
            let mut fresh = Walker::spawn(&ground, w.feet.x, w.feet.z, w.yaw);
            fresh.pitch = w.pitch;
            fresh.fly_speed = w.fly_speed;
            if w.flying {
                fresh.set_flying(&ground, true);
                fresh.feet = w.feet;
            }
            st.walker = fresh;
        }
        let_go_of_focus(ctx);
        let keyboard = !ctx.egui_wants_keyboard_input();
        let read = ctx.input_mut(|i| {
            let held = |k: &[Key]| keyboard && k.iter().any(|&k| i.key_down(k));
            let pressed = |k: Key| keyboard && i.key_pressed(k);
            let axis =
                |plus: &[Key], minus: &[Key]| held(plus) as i32 as f32 - held(minus) as i32 as f32;
            let input = WalkInput {
                forward: axis(&[Key::W, Key::ArrowUp], &[Key::S, Key::ArrowDown]),
                right: axis(&[Key::D, Key::ArrowRight], &[Key::A, Key::ArrowLeft]),
                run: keyboard && i.modifiers.shift,
                up: held(&[Key::Space]),
                down: keyboard && (i.modifiers.ctrl || i.modifiers.command || i.key_down(Key::C)),
            };
            let mut raw = egui::Vec2::ZERO;
            let mut raw_any = false;
            let mut raw_absolute = false;
            let mut pointer_moved = false;
            let mut wheel = 0.0;
            for e in &i.events {
                match e {
                    egui::Event::PointerMoved(_) => pointer_moved = true,
                    egui::Event::MouseMoved(d) if raw_is_absolute(*d) => raw_absolute = true,
                    egui::Event::MouseMoved(d) => {
                        raw += *d;
                        raw_any = true;
                    }
                    egui::Event::MouseWheel { unit, delta, .. } => {
                        wheel += match unit {
                            egui::MouseWheelUnit::Point => delta.y / POINTS_PER_NOTCH,
                            _ => delta.y,
                        };
                    }
                    _ => {}
                }
            }
            let read = (
                pressed(Key::Escape),
                input,
                pressed(Key::Space),
                pressed(Key::G),
                wheel,
                raw,
                raw_any,
                raw_absolute,
                i.pointer.latest_pos().filter(|_| pointer_moved),
                keyboard && i.modifiers.alt && i.key_down(Key::L),
            );
            // Nothing else acts on a key while playing (or types it).
            i.events
                .retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
            read
        });
        let (esc, input, jump, fly, wheel, raw, raw_any, raw_absolute, pointer, sun) = read;
        if esc {
            self.stop_play(ctx);
            return;
        }
        let st = self.play.as_mut().expect("playing");
        st.raw_seen |= raw_any;
        if raw_absolute && !st.raw_absolute {
            // Switching to the pointer: it was never put back in the middle while raw motion
            // was read, so its first offset is where it happens to be, not motion.
            st.centred = false;
        }
        st.raw_absolute |= raw_absolute;
        let use_raw = st.raw_seen && !st.raw_absolute;
        let look = if use_raw {
            raw
        } else {
            // No (believable) raw motion from this platform: the pointer is put back in the middle every
            // frame, so its offset from there is the motion. Only a pointer that moved this
            // frame counts, and only once it has been centred: before that it rests where the
            // user clicked to start Play, which is not motion.
            match (pointer, st.rect) {
                (Some(p), Some(r)) if st.centred => p - r.center(),
                _ => egui::Vec2::ZERO,
            }
        };
        // Alt + L held: the mouse moves the sun instead of the view.
        self.viewport.sun_drag = sun;
        if sun {
            self.viewport.drag_sun(look.x, look.y);
        } else {
            st.walker
                .look(look.x * LOOK_RAD_PER_UNIT, -look.y * LOOK_RAD_PER_UNIT);
        }
        if fly {
            st.walker.toggle_fly(&ground);
        }
        if jump && !st.walker.flying {
            st.walker.press_jump();
        }
        if wheel != 0.0 && st.walker.flying {
            st.walker.wheel(wheel);
        }
        let dt = st.last_time.map_or(0.0, |t| (now - t) as f32);
        st.last_time = Some(now);
        st.walker.update(&ground, input, dt);
        if !use_raw && let Some(r) = st.rect {
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorPosition(r.center()));
            st.centred = true;
        }
        self.place_walk_camera(&ground);
        ctx.request_repaint();
    }

    /// The HUD over the viewport while playing: mode, speed, the keys, a compass, and in
    /// Learning mode a one-line hint. Painted only: nothing can take focus.
    pub(crate) fn play_hud(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let learning = self.core.mode == crate::Mode::Learning;
        let Some(st) = self.play.as_mut() else { return };
        st.rect = Some(rect);
        let w = &st.walker;
        let painter = ui.painter_at(rect);
        let mode = if w.flying {
            format!("Fly · {:.0} m/s (wheel sets speed)", w.fly_speed)
        } else {
            let in_water = match w.medium() {
                Medium::Dry => "",
                Medium::Shallow | Medium::Deep => " · wading",
                Medium::Swimming => " · swimming",
            };
            format!("Walk · {:.1} m/s{in_water}", w.speed())
        };
        let font = egui::FontId::proportional(14.0);
        let lines = [mode, "Esc to exit · G fly".to_string()];
        let mut y = rect.top() + 12.0;
        let galleys: Vec<_> = lines
            .iter()
            .map(|t| painter.layout_no_wrap(t.clone(), font.clone(), egui::Color32::WHITE))
            .collect();
        let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
        let height: f32 = galleys.iter().map(|g| g.size().y + 2.0).sum();
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(rect.left() + 8.0, y - 4.0),
                egui::vec2(width + 16.0, height + 8.0),
            ),
            6.0,
            OVERLAY_FILL,
        );
        for g in galleys {
            let h = g.size().y;
            painter.galley(egui::pos2(rect.left() + 16.0, y), g, egui::Color32::WHITE);
            y += h + 2.0;
        }
        // Compass: the heading in words and degrees, top centre.
        let deg = WalkCamera::of(w).compass_deg();
        let text = format!("{} {:.0}°", compass_name(deg), deg);
        let g = painter.layout_no_wrap(text, font.clone(), egui::Color32::WHITE);
        let at = egui::pos2(rect.center().x - g.size().x * 0.5, rect.top() + 12.0);
        painter.rect_filled(
            egui::Rect::from_min_size(at - egui::vec2(10.0, 4.0), g.size() + egui::vec2(20.0, 8.0)),
            6.0,
            OVERLAY_FILL,
        );
        painter.galley(at, g, egui::Color32::WHITE);
        // A small cross in the middle, so you know where you look.
        let c = rect.center();
        let s = egui::Stroke::new(1.5, egui::Color32::from_white_alpha(180));
        painter.line_segment([c - egui::vec2(6.0, 0.0), c + egui::vec2(6.0, 0.0)], s);
        painter.line_segment([c - egui::vec2(0.0, 6.0), c + egui::vec2(0.0, 6.0)], s);
        if learning {
            let g = painter.layout_no_wrap(LEARNING_HINT.into(), font, egui::Color32::WHITE);
            let at = egui::pos2(rect.center().x - g.size().x * 0.5, rect.bottom() - 40.0);
            painter.rect_filled(
                egui::Rect::from_min_size(
                    at - egui::vec2(10.0, 6.0),
                    g.size() + egui::vec2(20.0, 12.0),
                ),
                6.0,
                OVERLAY_FILL,
            );
            painter.galley(at, g, egui::Color32::WHITE);
        }
    }
}

/// Grab and hide the cursor for mouse look, or give it back. Windows offers only Confined.
fn grab_cursor(ctx: &egui::Context, on: bool) {
    let grab = if !on {
        egui::CursorGrab::None
    } else if cfg!(target_os = "windows") {
        egui::CursorGrab::Confined
    } else {
        egui::CursorGrab::Locked
    };
    ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(grab));
    ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(!on));
}

/// No text box keeps the keyboard while playing.
fn let_go_of_focus(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

/// Foliage for the viewport and Play: the instances of the Foliage Scatter that goes with the
/// shown terrain, scattered and binned on a background job. It scatters again only when the
/// scatter's own cook key changes (its settings, or anything upstream of it): editing an
/// unrelated node leaves the plants as they are. The old plants stay shown while new ones are
/// worked out.
#[derive(Default)]
pub(crate) struct FoliageFeed {
    /// What the bins (or the job running) were made for: scatter node, its cook key, res.
    key: Option<(NodeId, u64, u32)>,
    /// The cook key last worked out, and for which scatter, project revision and res (keys
    /// are worked out again only when the project changes).
    checked: Option<((NodeId, u64, u32), u64)>,
    job: Option<Job<Result<Arc<PlantBins>, String>>>,
    pub(crate) bins: Option<Arc<PlantBins>>,
    /// Scatters started (tests count them).
    pub(crate) runs: u32,
}

/// The placeholder shape (`tir_viewport::PLANT_SHAPES` row) for a slot holding `kind`: the
/// kind's own shape, or the slot's default kind's for a custom or unknown layer.
pub(crate) fn plant_shape(kind: Option<FoliageKind>, slot: u32) -> u32 {
    match kind {
        Some(FoliageKind::Conifer) => 0,
        Some(FoliageKind::Broadleaf) => 1,
        Some(FoliageKind::Shrubs) => 2,
        Some(FoliageKind::Grass) => 3,
        Some(FoliageKind::Flowers) => 4,
        Some(FoliageKind::Rocks) => 5,
        Some(FoliageKind::Custom) | None => slot.min(tir_viewport::PLANT_LAYERS as u32 - 1),
    }
}

impl TirApp {
    /// The Foliage Scatter whose plants go on the shown terrain: the viewed node itself, else
    /// (while playing) the project's only one. Viewing the terrain a scatter stands on shows
    /// the ground alone, so a wooded Scene looks as its colour paints it until its scatter is
    /// viewed or walked in.
    pub(crate) fn foliage_source(&self) -> Option<NodeId> {
        let g = self.core.graph();
        let viewed = self.core.solo.or(g.result_node())?;
        let is_scatter = |id: &NodeId| {
            g.nodes
                .get(id)
                .is_some_and(|n| n.type_id == FOLIAGE_SCATTER)
        };
        if is_scatter(&viewed) {
            return Some(viewed);
        }
        let scatters: Vec<NodeId> = g.nodes.keys().copied().filter(is_scatter).collect();
        (self.playing() && scatters.len() == 1).then(|| scatters[0])
    }

    /// The cook key of scatter `node` at `res`: it changes exactly when the scatter would
    /// place different plants (its settings or anything upstream changed).
    fn scatter_key(&mut self, node: NodeId, res: u32) -> u64 {
        let rev = (node, self.core.cook_rev, res);
        if let Some((r, key)) = self.foliage.checked
            && r == rev
        {
            return key;
        }
        let target = tir_core::CookTarget::square(res, self.core.project.meta.extent);
        let key = self
            .engine
            .keys(
                self.core.graph(),
                node,
                &target,
                self.core.project.dir.as_deref(),
            )
            .get(&node)
            .copied()
            .unwrap_or(0);
        self.foliage.checked = Some((rev, key));
        key
    }

    /// A scatter is being worked out.
    #[cfg(test)]
    pub(crate) fn foliage_busy(&self) -> bool {
        self.foliage.job.is_some()
    }

    /// Keep the viewport's foliage in step with the project, off the UI thread.
    pub(crate) fn foliage_frame(&mut self, ctx: &egui::Context) {
        let source = (self.viewport.settings.show_foliage || self.playing())
            .then(|| self.foliage_source())
            .flatten();
        let res = self.cook_res();
        let wanted = source.map(|s| (s, self.scatter_key(s, res), res));
        let feed = &mut self.foliage;
        if wanted != feed.key
            && let Some(j) = feed.job.take()
        {
            j.cancel();
        }
        if wanted.is_none() {
            feed.key = None;
            feed.bins = None;
        } else if let Some((node, _, res)) = wanted.filter(|_| wanted != feed.key) {
            feed.key = wanted;
            feed.runs += 1;
            let graph = self.core.graph().clone();
            let engine = self.engine.clone();
            let extent = self.core.project.meta.extent;
            let dir = self.core.project.dir.clone();
            let ctx = ctx.clone();
            feed.job = Some(Job::spawn("tir-foliage", move |cancel| {
                let kinds = tir_cli::foliage::slot_kinds(&graph, node);
                let r = tir_cli::foliage::scatter_instances(
                    &graph,
                    &engine,
                    node,
                    extent,
                    res,
                    dir.as_deref(),
                    cancel,
                )
                .map(|list| {
                    let plants: Vec<PlantInstance> = list
                        .iter()
                        .map(|i| PlantInstance {
                            x_m: i.x_m,
                            y_m: i.y_m,
                            yaw_deg: i.yaw_deg,
                            scale: i.scale,
                            layer: plant_shape(
                                kinds.get(i.layer as usize).copied().flatten(),
                                i.layer,
                            ),
                        })
                        .collect();
                    Arc::new(PlantBins::new(&plants, extent.origin_m, extent.size_m))
                })
                .map_err(|e| format!("{e:#}"));
                ctx.request_repaint();
                r
            }));
        }
        if let Some(j) = &feed.job {
            match j.poll() {
                Poll::Pending => {}
                Poll::Done(Ok(b)) => {
                    feed.bins = Some(b);
                    feed.job = None;
                }
                Poll::Done(Err(e)) | Poll::Stopped(e) => {
                    feed.job = None;
                    if !e.contains("cancel") {
                        self.core.status = format!("Foliage could not be placed: {e}");
                    }
                }
            }
        }
        let bins = self.foliage.bins.clone();
        self.viewport.set_foliage(bins);
    }
}

#[cfg(test)]
mod tests;
