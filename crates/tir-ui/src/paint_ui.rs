//! The Paint Mask brush in the viewport (ADVANCED-PLAN phase 4).
//!
//! The pointer is turned into points on the terrain by [`surface_point`] (a ray marched
//! against the cooked height) and thinned by [`StrokeInput`]; both live in [`crate::tool_ui`]
//! with the rest of what the brush shares with the Path editor. While the button is down the
//! stroke is applied segment by segment over the mask before it ([`StrokeSession`]), and only
//! that patch is copied to the viewport; the terrain is recooked at low resolution now and
//! then. Letting go adds the stroke to the node as one undo step, and the full cook follows.
//! Nothing touches the project until then, so a cancelled or empty stroke leaves no trace.
//!
//! The brush itself (radius, strength, edge, hardness) is not in the graph: it is kept per
//! node with the project's view settings, so changing it is not an undo step (it is unsaved
//! until the project is saved, like everything written to the project's files). Each stroke
//! records the brush it was drawn with.

use crate::tool_ui::{
    LiveCooks, StrokeInput, colour32, overlay_panel, screen_point, surface_point, world_of,
};
use crate::{Core, Mode};
use egui::{Pos2, Rect, Response};
use std::sync::Arc;
use tir_core::action::STROKES_PARAM;
use tir_core::{
    Action, BrushSettings, Extent, Falloff, Field, Graph, NodeId, ParamValue, Stroke, StrokeList,
    StrokeMode,
};
use tir_nodes::paint::{PAINT_MASK, StrokeSession, layer_colour};
use tir_viewport::{Camera, Surface, glam::Vec3};

/// The Paint Mask node whose brush is active: the selected node, when it is one, in Advanced
/// mode and outside Replay, unless the palette's Select tool put the brush away.
pub(crate) fn brush_node(core: &Core) -> Option<NodeId> {
    let id = core.selected?;
    let n = core.project.graph.nodes.get(&id)?;
    (n.type_id == PAINT_MASK
        && brush_allowed(core.mode)
        && core.replay.is_none()
        && core.tool_put_away != Some(id))
    .then_some(id)
}

/// Painting in the viewport is an Advanced tool; in the other modes the node can still be
/// added and wired.
pub(crate) fn brush_allowed(mode: Mode) -> bool {
    mode.advanced()
}

/// The largest brush the toolbar's Radius slider and the `]` key give, metres.
pub(crate) const SLIDER_MAX_RADIUS_M: f32 = 2000.0;

/// A stroke started before the node's mask has cooked (just after an undo).
pub(crate) const MASK_COOKING: &str = "The mask is still cooking: paint again in a moment.";

/// Shown when a Paint Mask is selected in a mode without the brush.
pub(crate) const PAINT_IN_ADVANCED: &str =
    "To paint this mask in the viewport, switch to Advanced mode (View > Mode).";

/// The colour that tells node `id`'s layer apart: its brush ring and Outliner swatch (0..1).
pub(crate) fn overlay_colour(graph: &Graph, id: NodeId) -> [f32; 3] {
    let c = graph
        .nodes
        .get(&id)
        .map_or(tir_nodes::paint::PAINT_COLOURS[0].1, |n| {
            layer_colour(&n.params)
        });
    c.map(|v| v as f32 / 255.0)
}

/// Node `id`'s strokes (none when unset).
pub(crate) fn strokes_of(graph: &Graph, id: NodeId) -> StrokeList {
    graph
        .nodes
        .get(&id)
        .and_then(|n| n.params.get(STROKES_PARAM))
        .and_then(ParamValue::strokes)
        .cloned()
        .unwrap_or_default()
}

/// Node `id`'s brush, kept with the project's view settings (a new brush when it has none).
pub(crate) fn brush_settings(core: &Core, id: NodeId) -> BrushSettings {
    core.project
        .meta
        .brushes
        .get(&id.0.to_string())
        .copied()
        .unwrap_or_default()
}

/// Change node `id`'s brush. It is saved in project.toml, so a real change is unsaved until
/// the project is saved; it is not an undo step, since the terrain is untouched. Setting the
/// brush it already has changes nothing.
pub(crate) fn set_brush_settings(core: &mut Core, id: NodeId, s: BrushSettings) {
    if brush_settings(core, id) == s {
        return;
    }
    core.project.meta.brushes.insert(id.0.to_string(), s);
    core.mark_changed();
}

/// The brush node `id` paints with now, in `mode` (no points yet).
pub(crate) fn brush_of(core: &Core, id: NodeId, mode: StrokeMode) -> Stroke {
    brush_settings(core, id).stroke(mode)
}

/// What the app does with a frame's brush outcome: a stroke starting or ending reloads the
/// whole mask (returned true), a patch is added to `patch`, and a stroke that ended after a
/// quick cook sets `force_full_cook`. Returns whether to send a quick cook too, as the second
/// value.
pub(crate) fn note_outcome(
    out: &BrushOutcome,
    patch: &mut Option<[u32; 4]>,
    force_full_cook: &mut bool,
) -> (bool, bool) {
    let reload = out.started || out.ended;
    if reload {
        *patch = None;
    } else if let Some(p) = out.patch {
        *patch = Some(match *patch {
            Some(q) => union(p, q),
            None => p,
        });
    }
    if out.full_cook {
        *force_full_cook = true;
    }
    (reload, out.live_cook)
}

/// A stroke being painted.
struct Session {
    node: NodeId,
    /// The node's strokes when this one began.
    start: StrokeList,
    paint: StrokeSession,
    input: StrokeInput,
    spacing: f32,
}

/// The mask a node's strokes make at the preview size, kept so each stroke starts from it
/// without cooking again.
struct Committed {
    node: NodeId,
    strokes: StrokeList,
    field: Arc<Field>,
}

impl Committed {
    fn matches(&self, node: NodeId, strokes: &StrokeList, w: u32, extent: Extent) -> bool {
        self.node == node
            && self.field.w == w
            && self.field.extent == extent
            && (Arc::ptr_eq(&self.strokes.0, &strokes.0) || self.strokes == *strokes)
    }
}

/// What one frame of brush input asks of the app.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct BrushOutcome {
    /// Pixels of the shown mask that changed (x, y, w, h).
    pub patch: Option<[u32; 4]>,
    /// Cook the terrain at low resolution with the stroke so far.
    pub live_cook: bool,
    /// A stroke began this frame.
    pub started: bool,
    /// The stroke ended (added, empty or cancelled).
    pub ended: bool,
    /// Cook the terrain in full: a stroke ended after a quick low-resolution cook was sent,
    /// so that look must not stay on screen.
    pub full_cook: bool,
}

/// What the brush needs to know about the view this frame.
pub(crate) struct BrushView<'a> {
    pub surface: Option<Surface<'a>>,
    pub camera: &'a Camera,
    pub rect: Rect,
    /// The preview size and the project's extent the mask is painted at.
    pub res: u32,
    pub extent: Extent,
    /// The node's mask as last cooked at the preview size, when that is current.
    pub cooked: Option<Arc<Field>>,
    /// Seconds (egui's clock).
    pub now: f64,
}

pub(crate) struct PaintState {
    pub tool: StrokeMode,
    session: Option<Session>,
    committed: Option<Committed>,
    /// The mask changed since the last quick cook was sent.
    live_dirty: bool,
    live: LiveCooks,
    /// The brush centre on the surface (viewport frame) under the pointer.
    pub hover: Option<Vec3>,
    /// Esc cancelled a stroke with the button still down: nothing starts until it is let go.
    swallow: bool,
    /// The project load this state belongs to (`Core::load_count`).
    load: u64,
}

impl Default for PaintState {
    fn default() -> Self {
        PaintState {
            tool: StrokeMode::Paint,
            session: None,
            committed: None,
            live_dirty: false,
            live: LiveCooks::default(),
            hover: None,
            swallow: false,
            load: 0,
        }
    }
}

impl PaintState {
    pub fn painting(&self) -> bool {
        self.session.is_some()
    }

    /// The graph with the stroke so far added, for the low-resolution cook.
    pub fn live_graph(&self, core: &Core) -> Option<Graph> {
        let s = self.session.as_ref()?;
        let mut g = core.project.graph.clone();
        let list = strokes_of(&g, s.node).with(s.paint.stroke().clone());
        g.node_mut(s.node)
            .ok()?
            .params
            .insert(STROKES_PARAM.into(), ParamValue::Strokes(list));
        Some(g)
    }

    /// Keep the node's committed mask: adopt a current cooked one when the kept one no longer
    /// matches its strokes (after an undo, or a node chosen for the first time).
    pub fn sync(
        &mut self,
        core: &Core,
        node: NodeId,
        res: u32,
        extent: Extent,
        cooked: Option<Arc<Field>>,
    ) {
        let strokes = strokes_of(&core.project.graph, node);
        if self
            .committed
            .as_ref()
            .is_some_and(|c| c.matches(node, &strokes, res, extent))
        {
            if let Some(c) = &mut self.committed {
                c.strokes = strokes;
            }
            return;
        }
        self.committed = cooked
            .filter(|f| f.w == res && f.h == res && f.extent == extent)
            .map(|field| Committed {
                node,
                strokes,
                field,
            });
    }

    /// The mask to show for `node`: the stroke being painted, else the committed mask.
    pub fn shown(&self, node: NodeId) -> Option<&Field> {
        match &self.session {
            Some(s) if s.node == node => Some(s.paint.field()),
            _ => self
                .committed
                .as_ref()
                .filter(|c| c.node == node)
                .map(|c| &*c.field),
        }
    }

    /// The mask before the next stroke: the one kept from the last stroke or cooked since, or
    /// black for a node with no strokes. `None` while it is still cooking (after an undo, say):
    /// rasterising every stroke here would hold up the UI thread.
    fn base(&mut self, core: &Core, node: NodeId, view: &BrushView) -> Option<Arc<Field>> {
        self.sync(core, node, view.res, view.extent, view.cooked.clone());
        if let Some(c) = &self.committed {
            return Some(c.field.clone());
        }
        let strokes = strokes_of(&core.project.graph, node);
        if !strokes.is_empty() {
            return None;
        }
        let field = Arc::new(Field::new(view.res, view.res, view.extent));
        self.committed = Some(Committed {
            node,
            strokes,
            field: field.clone(),
        });
        Some(field)
    }

    /// Stop the stroke being painted, if any, without adding it. True when a quick cook was
    /// sent for it, so the full cook must follow.
    pub fn cancel(&mut self) -> bool {
        self.session = None;
        self.live.stroke_ended()
    }

    /// A quick cook's result came back: the next may be sent.
    pub fn live_cook_returned(&mut self) {
        self.live.returned();
    }

    /// One frame of brush input on the viewport's response `resp`, for Paint Mask `node`.
    pub fn input(
        &mut self,
        core: &mut Core,
        node: NodeId,
        resp: &Response,
        view: &BrushView,
    ) -> BrushOutcome {
        let mut out = BrushOutcome::default();
        // Another project opened: nothing from the last one carries over (the tool stays).
        if self.load != core.load_count {
            out.full_cook = self.cancel();
            out.ended = out.full_cook;
            *self = PaintState {
                tool: self.tool,
                load: core.load_count,
                ..Default::default()
            };
        }
        // Another node chosen, or the strokes changed under the brush (an undo mid-stroke):
        // the stroke no longer fits what it was painted over.
        let current = strokes_of(&core.project.graph, node);
        if self.session.as_ref().is_some_and(|s| {
            s.node != node || !(Arc::ptr_eq(&s.start.0, &current.0) || s.start == current)
        }) {
            out.full_cook |= self.cancel();
            core.status = "Stroke cancelled: the mask changed while it was painted.".into();
            out.ended = true;
        }
        let (pointer, primary_down, alt, escape) = resp.ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
                i.modifiers.alt,
                i.key_pressed(egui::Key::Escape),
            )
        });
        self.hover = match (&view.surface, pointer) {
            (Some(s), Some(p)) if view.rect.contains(p) => {
                surface_point(s, view.camera, view.rect, p)
            }
            _ => None,
        };
        if escape && self.session.is_some() {
            out.full_cook |= self.cancel();
            core.status = "Stroke cancelled.".into();
            out.ended = true;
            self.swallow = primary_down;
            return out;
        }
        // After Esc, the press that was cancelled paints nothing more.
        if self.swallow {
            self.swallow = primary_down;
            return out;
        }
        let press = resp.ctx.input(|i| i.pointer.press_origin());
        // Start on a press on the terrain (Alt + drag orbits instead), not on the tool panel.
        if self.session.is_none()
            && resp.is_pointer_button_down_on()
            && primary_down
            && !alt
            && !press.is_some_and(|p| crate::tool_ui::on_panel(&resp.ctx, p))
        {
            let start = match (&view.surface, press) {
                (Some(s), Some(p)) => surface_point(s, view.camera, view.rect, p),
                _ => None,
            };
            if start.is_some() {
                if core.project.graph.is_locked(node) {
                    core.status = crate::locked_message(core.mode).into();
                    return out;
                }
                if core
                    .project
                    .graph
                    .nodes
                    .get(&node)
                    .is_some_and(|n| n.frozen)
                {
                    core.status = crate::FROZEN.into();
                    return out;
                }
                let brush = brush_of(core, node, self.tool);
                let Some(base) = self.base(core, node, view) else {
                    core.status = MASK_COOKING.into();
                    return out;
                };
                let mpp = view.extent.size_m[0] / view.res as f32;
                self.session = Some(Session {
                    node,
                    start: strokes_of(&core.project.graph, node),
                    spacing: (brush.radius_m * 0.2).max(mpp * 0.5),
                    paint: StrokeSession::new(base, brush),
                    input: StrokeInput::default(),
                });
                self.live_dirty = false;
                self.live.stroke_ended();
                out.started = true;
                out.patch = self.add_point(start, view);
            }
        }
        if self.session.is_none() {
            return out;
        }
        if primary_down {
            if self.hover.is_none() {
                // Off the terrain: when the brush comes back, nothing joins across the gap.
                if let Some(s) = &mut self.session {
                    s.paint.break_line();
                    s.input.reset();
                }
            } else if let Some(r) = self.add_point(self.hover, view) {
                out.patch = Some(match out.patch {
                    Some(p) => union(p, r),
                    None => r,
                });
            }
            if self.live.ready(view.now, self.live_dirty) {
                self.live_dirty = false;
                self.live.sent(view.now);
                out.live_cook = true;
            }
            return out;
        }
        // Let go: the stroke becomes one undo step, unless it changed nothing.
        out.ended = true;
        out.full_cook = self.live.stroke_ended();
        let s = self.session.take().expect("a stroke");
        let changed = s.paint.changed();
        let (stroke, field) = s.paint.finish();
        if !changed {
            core.status = match stroke.mode {
                StrokeMode::Paint if stroke.strength == 0.0 => {
                    "Brush strength is 0, so nothing was painted."
                }
                StrokeMode::Paint => "That is already painted.",
                StrokeMode::Erase => "Nothing to erase there.",
                StrokeMode::Smooth => "Nothing to smooth there.",
            }
            .into();
            return out;
        }
        let before = core.revision;
        core.apply(Action::AddStroke {
            node: s.node,
            stroke,
        });
        if core.revision != before {
            self.committed = Some(Committed {
                node: s.node,
                strokes: strokes_of(&core.project.graph, s.node),
                field,
            });
        }
        out
    }

    /// Add the pointer's surface point to the stroke when it has moved far enough. Returns the
    /// pixels that changed; only a change asks for a quick cook.
    fn add_point(&mut self, p: Option<Vec3>, view: &BrushView) -> Option<[u32; 4]> {
        let s = self.session.as_mut()?;
        let w = world_of(p?, view.extent.origin_m);
        if !s.input.accept(w, s.spacing) {
            return None;
        }
        let r = s.paint.push(w)?;
        self.live_dirty = true;
        Some([r.x0, r.y0, r.width(), r.height()])
    }
}

/// The smallest rectangle (x, y, w, h) holding both.
pub(crate) fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let x0 = a[0].min(b[0]);
    let y0 = a[1].min(b[1]);
    let x1 = (a[0] + a[2]).max(b[0] + b[2]);
    let y1 = (a[1] + a[3]).max(b[1] + b[3]);
    [x0, y0, x1 - x0, y1 - y0]
}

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
    if selected && !brush_allowed(core.mode) && core.replay.is_none() {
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
    let locked = core.project.graph.is_locked(node);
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
        egui::RichText::new(if locked {
            crate::locked_message(core.mode)
        } else {
            "Drag on the terrain to paint. Alt + drag orbits; Esc cancels a stroke."
        })
        .small()
        .weak(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool_ui::show_cook_result;
    use tir_core::{CookTarget, Engine};
    use tir_nodes::paint::rasterise;

    /// A project with a Plane and a Paint Mask (selected), seen top-down over a 2000 m map,
    /// with the plane's cooked height to pick against.
    fn setup(mode: Mode) -> (Core, NodeId, Field, Camera) {
        let reg = tir_nodes::shared_registry();
        let mut p = tir_project::Project::new("Paint");
        p.meta.extent = Extent::square(2000.0);
        let mut core = Core::new(p, reg.clone(), mode);
        core.add_node("plane", [0.0, 0.0]).unwrap();
        let node = core.add_node(PAINT_MASK, [0.0, 200.0]).unwrap();
        core.mark_saved();
        let engine = Engine::new(reg);
        let plane = *core.project.graph.nodes.keys().next().unwrap();
        let (v, _) = engine
            .cook(
                &core.project.graph,
                plane,
                &CookTarget::square(128, core.project.meta.extent),
                &tir_core::CancelToken::new(),
                None,
            )
            .unwrap();
        let height = (**v[0].field().unwrap()).clone();
        let mut cam = Camera::for_extent(2000.0);
        cam.two_d = true;
        (core, node, height, cam)
    }

    /// Drive one pointer drag across a square viewport from `from` to `to` (fractions of the
    /// viewport) and run the brush each frame, as the app does. Returns every outcome.
    #[allow(clippy::too_many_arguments)]
    fn drag(
        core: &mut Core,
        state: &mut PaintState,
        node: NodeId,
        height: &Field,
        cam: &Camera,
        from: [f32; 2],
        to: [f32; 2],
        modifiers: egui::Modifiers,
        cooked: Option<Arc<Field>>,
    ) -> Vec<BrushOutcome> {
        let path: Vec<[f32; 2]> = (0..12)
            .map(|i| {
                let t = i as f32 / 11.0;
                [
                    from[0] + (to[0] - from[0]) * t,
                    from[1] + (to[1] - from[1]) * t,
                ]
            })
            .collect();
        let gesture = Gesture {
            path: &path,
            modifiers,
            escape_at: None,
        };
        drag_through(core, state, node, height, cam, &gesture, cooked)
    }

    /// A pointer gesture over the viewport, in fractions of it.
    struct Gesture<'a> {
        path: &'a [[f32; 2]],
        modifiers: egui::Modifiers,
        /// Press Esc on reaching this point of the path.
        escape_at: Option<usize>,
    }

    /// Press at the first point of the gesture, move through the rest one frame each, let go
    /// at the last, and run the brush every frame as the app does. Returns every outcome.
    fn drag_through(
        core: &mut Core,
        state: &mut PaintState,
        node: NodeId,
        height: &Field,
        cam: &Camera,
        g: &Gesture,
        cooked: Option<Arc<Field>>,
    ) -> Vec<BrushOutcome> {
        let ctx = egui::Context::default();
        let mut outcomes = vec![];
        let mut rect = Rect::NOTHING;
        let n = g.path.len();
        let modifiers = g.modifiers;
        for i in 0..n + 4 {
            let at = |k: usize| {
                let p = g.path[k.min(n - 1)];
                egui::pos2(
                    rect.left() + rect.width() * p[0],
                    rect.top() + rect.height() * p[1],
                )
            };
            let mut events = match i {
                0 => vec![egui::Event::ModifiersChanged(modifiers)],
                1 => vec![egui::Event::PointerMoved(at(0))],
                2 => vec![egui::Event::PointerButton {
                    pos: at(0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                }],
                i if i < n + 2 => vec![egui::Event::PointerMoved(at(i - 2))],
                i if i == n + 2 => vec![egui::Event::PointerButton {
                    pos: at(n - 1),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                }],
                _ => vec![],
            };
            if g.escape_at.is_some_and(|k| i == k + 2) {
                events.push(egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                });
            }
            let input = egui::RawInput {
                time: Some(i as f64 * 0.05),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let (r, resp) =
                    ui.allocate_exact_size(egui::vec2(300.0, 300.0), egui::Sense::click_and_drag());
                rect = r;
                let view = BrushView {
                    surface: Some(Surface::new(height, 1.0)),
                    camera: cam,
                    rect: r,
                    res: 101,
                    extent: core.project.meta.extent,
                    cooked: cooked.clone(),
                    now: i as f64 * 0.05,
                };
                outcomes.push(state.input(core, node, &resp, &view));
            });
            out.textures_delta.clear();
        }
        outcomes
    }

    #[test]
    fn a_stroke_ended_without_adding_it_after_a_quick_cook_asks_for_the_full_cook() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut state = PaintState::default();
        let path: Vec<[f32; 2]> = (0..12).map(|i| [0.2 + i as f32 * 0.05, 0.5]).collect();
        // Esc part-way, after a quick cook went out.
        let esc = Gesture {
            path: &path,
            modifiers: egui::Modifiers::NONE,
            escape_at: Some(8),
        };
        let o = drag_through(&mut core, &mut state, node, &height, &cam, &esc, None);
        let first_live = o.iter().position(|o| o.live_cook).expect("a quick cook");
        let end = o.iter().position(|o| o.ended).expect("cancelled");
        assert!(first_live < end);
        assert!(o[end].full_cook, "the quick look must not stay");
        assert_eq!(core.status, "Stroke cancelled.");
        assert!(strokes_of(&core.project.graph, node).is_empty());
        assert!(!core.is_dirty());
        // A result from that quick cook arriving now is not shown; a full one is.
        assert!(!state.painting());
        assert!(!show_cook_result(1, 1, true, state.painting()));
        assert!(show_cook_result(1, 1, false, state.painting()));
        // A stroke that is added asks for the full cook too (its undo step also does). Each
        // gesture here restarts egui's clock, so it gets a fresh brush.
        let mut state = PaintState::default();
        let short = Gesture {
            path: &path[..6],
            modifiers: egui::Modifiers::NONE,
            escape_at: None,
        };
        let o = drag_through(&mut core, &mut state, node, &height, &cam, &short, None);
        assert!(o.iter().any(|o| o.live_cook));
        assert!(o.iter().any(|o| o.ended && o.full_cook));
        assert_eq!(strokes_of(&core.project.graph, node).len(), 1);
        assert!(!state.cancel(), "nothing left to cancel, no cook owed");
        // A stroke that changes nothing sends no quick cooks at all.
        let mut eraser = PaintState {
            tool: StrokeMode::Erase,
            ..Default::default()
        };
        let far: Vec<[f32; 2]> = path.iter().map(|p| [p[0], 0.9]).collect();
        let nothing = Gesture {
            path: &far,
            modifiers: egui::Modifiers::NONE,
            escape_at: None,
        };
        let o = drag_through(&mut core, &mut eraser, node, &height, &cam, &nothing, None);
        assert!(o.iter().all(|o| !o.live_cook && !o.full_cook), "{o:?}");
    }

    #[test]
    fn the_app_shows_a_quick_cook_only_while_its_stroke_is_painted() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut state = PaintState::default();
        // While a stroke is painted, its quick result is shown and frees the next one.
        let path: Vec<[f32; 2]> = (0..12).map(|i| [0.2 + i as f32 * 0.05, 0.5]).collect();
        let g = Gesture {
            path: &path[..4],
            modifiers: egui::Modifiers::NONE,
            escape_at: None,
        };
        let o = drag_through(&mut core, &mut state, node, &height, &cam, &g, None);
        assert!(o.iter().any(|o| o.live_cook));
        assert!(!state.painting(), "the gesture let go");
        assert!(
            !state.live.in_flight(),
            "the stroke's end forgets the quick cook out"
        );
        // The app's handling of the outcomes: patches gather, a start or end reloads the mask,
        // an end after a quick cook forces the full cook.
        let mut patch = None;
        let mut force = false;
        let mut reloads = 0;
        let mut lives = 0;
        for out in &o {
            let (reload, live) = note_outcome(out, &mut patch, &mut force);
            reloads += reload as u32;
            lives += live as u32;
        }
        assert_eq!(reloads, 2, "the start and the end");
        assert!(lives >= 1);
        assert!(force, "the stroke ended after a quick cook");
        let mut patch = Some([0, 0, 2, 2]);
        let grow = BrushOutcome {
            patch: Some([4, 4, 2, 2]),
            ..Default::default()
        };
        note_outcome(&grow, &mut patch, &mut force);
        assert_eq!(patch, Some([0, 0, 6, 6]));
    }

    #[test]
    fn leaving_the_terrain_mid_stroke_paints_nothing_across_the_gap() {
        let (mut core, node, height, mut cam) = setup(Mode::Advanced);
        // The map fills the left half of the view; the right half is off it.
        cam.target.x = 2000.0;
        let mut state = PaintState::default();
        let path = [
            [0.1, 0.3],
            [0.2, 0.3],
            [0.3, 0.3],
            [0.8, 0.35],
            [0.8, 0.65],
            [0.3, 0.7],
            [0.2, 0.7],
            [0.1, 0.7],
        ];
        let g = Gesture {
            path: &path,
            modifiers: egui::Modifiers::NONE,
            escape_at: None,
        };
        drag_through(&mut core, &mut state, node, &height, &cam, &g, None);
        let strokes = strokes_of(&core.project.graph, node);
        assert_eq!(strokes.len(), 1, "still one stroke, one undo step");
        let s = &strokes.0[0];
        assert_eq!(s.breaks.len(), 1, "{s:?}");
        let mask = rasterise(&strokes.0, 101, 101, core.project.meta.extent);
        let x = s.points[s.breaks[0] as usize - 1][0];
        assert_eq!(
            mask.sample_world(x, 1000.0),
            0.0,
            "no straight line between where it left and came back"
        );
        assert!(mask.sample_world(x, s.points[0][1]) > 0.5);
    }

    #[test]
    fn dragging_on_the_terrain_paints_one_stroke_as_one_undo_step() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        assert_eq!(brush_node(&core), Some(node));
        let mut state = PaintState::default();
        let depth = core.project.history.undo_depth();
        let cook_rev = core.cook_rev;
        let outcomes = drag(
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            [0.2, 0.5],
            [0.8, 0.5],
            egui::Modifiers::NONE,
            None,
        );
        assert!(
            outcomes.iter().any(|o| o.patch.is_some()),
            "patches while dragging"
        );
        assert!(
            outcomes.iter().any(|o| o.live_cook),
            "a low-resolution cook on the way"
        );
        assert_eq!(outcomes.iter().filter(|o| o.ended).count(), 1);
        let strokes = strokes_of(&core.project.graph, node);
        assert_eq!(strokes.len(), 1);
        let s = &strokes.0[0];
        assert!(s.points.len() >= 4, "{} points", s.points.len());
        // Left to right across the middle of a 2000 m map seen whole.
        let (first, last) = (s.points[0], *s.points.last().unwrap());
        assert!(first[0] < 800.0 && last[0] > 1200.0, "{first:?} {last:?}");
        assert!(s.points.iter().all(|p| (p[1] - 1000.0).abs() < 60.0));
        assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Paint stroke")
        );
        assert!(core.is_dirty());
        assert_eq!(
            core.cook_rev,
            cook_rev + 1,
            "one full cook, after letting go"
        );
        // The mask kept for the next stroke is the node's own.
        let shown = state.shown(node).unwrap();
        assert_eq!(
            shown.data,
            rasterise(&strokes.0, 101, 101, core.project.meta.extent).data
        );
        core.undo();
        assert!(strokes_of(&core.project.graph, node).is_empty());
        core.redo();
        assert_eq!(strokes_of(&core.project.graph, node), strokes);
        // Redo brings back the same strokes, so the kept mask still serves; after an undo it
        // does not, and nothing is shown from it.
        let extent = core.project.meta.extent;
        state.sync(&core, node, 101, extent, None);
        assert!(state.shown(node).is_some());
        core.undo();
        state.sync(&core, node, 101, extent, None);
        assert!(state.shown(node).is_none());
        core.redo();
        // A brush with nothing kept (the node just chosen, say) waits for the cooked mask
        // rather than rasterising every stroke on the UI thread.
        let mut state = PaintState::default();
        let depth = core.project.history.undo_depth();
        let down = [[0.5, 0.2], [0.5, 0.8]];
        let none = egui::Modifiers::NONE;
        drag(
            &mut core, &mut state, node, &height, &cam, down[0], down[1], none, None,
        );
        assert_eq!(core.status, MASK_COOKING);
        assert_eq!(core.project.history.undo_depth(), depth);
        let cooked = Arc::new(rasterise(&strokes.0, 101, 101, extent));
        drag(
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            down[0],
            down[1],
            none,
            Some(cooked),
        );
        let both = strokes_of(&core.project.graph, node);
        assert_eq!(both.len(), 2);
        assert_eq!(
            state.shown(node).unwrap().data,
            rasterise(&both.0, 101, 101, extent).data
        );
    }

    #[test]
    fn a_stroke_that_changes_nothing_leaves_no_step_and_nothing_unsaved() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut state = PaintState {
            tool: StrokeMode::Erase,
            ..Default::default()
        };
        let depth = core.project.history.undo_depth();
        let log = core.project.history.log.len();
        drag(
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            [0.3, 0.3],
            [0.6, 0.4],
            egui::Modifiers::NONE,
            None,
        );
        assert_eq!(core.project.history.undo_depth(), depth);
        assert_eq!(core.project.history.log.len(), log);
        assert!(!core.is_dirty(), "erasing nothing is no change");
        assert_eq!(core.status, "Nothing to erase there.");
        // Alt + drag orbits: no stroke at all.
        state.tool = StrokeMode::Paint;
        core.status.clear();
        let alt = egui::Modifiers {
            alt: true,
            ..Default::default()
        };
        let o = drag(
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            [0.3, 0.3],
            [0.6, 0.4],
            alt,
            None,
        );
        assert!(o.iter().all(|o| *o == BrushOutcome::default()));
        assert!(!core.is_dirty());
        // A drag that starts off the terrain (outside the map) paints nothing.
        let mut far = cam.clone();
        far.target.x += 5000.0;
        drag(
            &mut core,
            &mut state,
            node,
            &height,
            &far,
            [0.3, 0.3],
            [0.6, 0.4],
            egui::Modifiers::NONE,
            None,
        );
        assert!(!core.is_dirty());
        assert!(strokes_of(&core.project.graph, node).is_empty());
    }

    /// Frames of raw screen events on a 300-point viewport, running the brush and drawing its
    /// toolbar over the viewport as the app does.
    fn run_screen(
        ctx: &egui::Context,
        core: &mut Core,
        state: &mut PaintState,
        node: NodeId,
        height: &Field,
        cam: &Camera,
        frames: Vec<Vec<egui::Event>>,
    ) {
        for events in frames {
            let input = egui::RawInput {
                time: Some(ctx.cumulative_pass_nr() as f64 * 0.05),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| {
                let (r, resp) =
                    ui.allocate_exact_size(egui::vec2(300.0, 300.0), egui::Sense::click_and_drag());
                let view = BrushView {
                    surface: Some(Surface::new(height, 1.0)),
                    camera: cam,
                    rect: r,
                    res: 101,
                    extent: core.project.meta.extent,
                    cooked: None,
                    now: ui.input(|i| i.time),
                };
                state.input(core, node, &resp, &view);
                toolbar_overlay(ui, state, core, node, r);
            });
            o.textures_delta.clear();
        }
    }

    fn button(p: Pos2, down: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed: down,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_press_on_the_toolbar_paints_nothing_and_esc_ends_the_press() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut state = PaintState::default();
        let ctx = egui::Context::default();
        run_screen(
            &ctx,
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            vec![vec![]],
        );
        let panel = crate::tool_ui::panel_rect(&ctx).expect("the toolbar was drawn");
        for spot in [
            panel.left_top() + egui::vec2(8.0, 8.0),
            panel.left_bottom() + egui::vec2(3.0, -2.0),
            Pos2::new(panel.right().min(300.0) - 3.0, panel.bottom() - 2.0),
        ] {
            let frames = vec![
                vec![egui::Event::PointerMoved(spot)],
                vec![button(spot, true)],
                vec![egui::Event::PointerMoved(spot + egui::vec2(2.0, 0.0))],
                vec![button(spot + egui::vec2(2.0, 0.0), false)],
                vec![],
            ];
            run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
            assert!(
                strokes_of(&core.project.graph, node).is_empty(),
                "a press at {spot:?} on the panel painted"
            );
        }
        assert!(!core.is_dirty());
        // Esc mid-stroke with the button still down, then dragging on and letting go: the
        // cancelled press paints nothing more.
        let a = Pos2::new(60.0, 250.0);
        let mut frames = vec![vec![egui::Event::PointerMoved(a)], vec![button(a, true)]];
        for k in 1..4 {
            frames.push(vec![egui::Event::PointerMoved(
                a + egui::vec2(10.0 * k as f32, 0.0),
            )]);
        }
        frames.push(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        for k in 4..10 {
            frames.push(vec![egui::Event::PointerMoved(
                a + egui::vec2(10.0 * k as f32, 0.0),
            )]);
        }
        frames.push(vec![button(a + egui::vec2(100.0, 0.0), false)]);
        frames.push(vec![]);
        run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
        assert!(strokes_of(&core.project.graph, node).is_empty());
        assert_eq!(core.status, "Stroke cancelled.");
        assert!(!core.is_dirty());
        // Below the panel a stroke paints as usual.
        let frames = vec![
            vec![egui::Event::PointerMoved(a)],
            vec![button(a, true)],
            vec![egui::Event::PointerMoved(a + egui::vec2(40.0, 0.0))],
            vec![button(a + egui::vec2(40.0, 0.0), false)],
            vec![],
        ];
        run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
        assert_eq!(strokes_of(&core.project.graph, node).len(), 1);
    }

    fn esc() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn esc_right_after_the_press_and_dragging_on_paints_nothing() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut state = PaintState::default();
        let ctx = egui::Context::default();
        run_screen(
            &ctx,
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            vec![vec![]],
        );
        // Press, Esc before the pointer moves, then drag on with the button still down and let
        // go: the cancelled press paints nothing, and does not start a new stroke either.
        let a = Pos2::new(60.0, 250.0);
        let mut frames = vec![
            vec![egui::Event::PointerMoved(a)],
            vec![button(a, true)],
            vec![esc()],
            vec![],
        ];
        for k in 1..8 {
            frames.push(vec![egui::Event::PointerMoved(
                a + egui::vec2(12.0 * k as f32, 0.0),
            )]);
        }
        frames.push(vec![button(a + egui::vec2(84.0, 0.0), false)]);
        frames.push(vec![]);
        run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
        assert!(strokes_of(&core.project.graph, node).is_empty());
        assert!(!state.painting());
        assert!(!core.is_dirty());
        // The next stroke paints as usual.
        let frames = vec![
            vec![egui::Event::PointerMoved(a)],
            vec![button(a, true)],
            vec![egui::Event::PointerMoved(a + egui::vec2(40.0, 0.0))],
            vec![button(a + egui::vec2(40.0, 0.0), false)],
            vec![],
        ];
        run_screen(&ctx, &mut core, &mut state, node, &height, &cam, frames);
        assert_eq!(strokes_of(&core.project.graph, node).len(), 1);
    }

    #[test]
    fn choosing_another_node_mid_stroke_stops_the_brush() {
        use crate::tool_ui::stop_unselected;
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut state = PaintState::default();
        let mut paths = crate::path_ui::PathState::default();
        let ctx = egui::Context::default();
        run_screen(
            &ctx,
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            vec![vec![]],
        );
        let a = Pos2::new(60.0, 250.0);
        let press = vec![
            vec![egui::Event::PointerMoved(a)],
            vec![button(a, true)],
            vec![egui::Event::PointerMoved(a + egui::vec2(30.0, 0.0))],
        ];
        run_screen(&ctx, &mut core, &mut state, node, &height, &cam, press);
        assert!(state.painting());
        // The Paint Mask is still selected: the stroke carries on.
        stop_unselected(&mut state, &mut paths, true, false);
        assert!(state.painting());
        // Another node is chosen: the stroke stops without being added.
        stop_unselected(&mut state, &mut paths, false, false);
        assert!(!state.painting());
        run_screen(
            &ctx,
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            vec![vec![button(a + egui::vec2(30.0, 0.0), false)], vec![]],
        );
        assert!(strokes_of(&core.project.graph, node).is_empty());
        assert!(!core.is_dirty());
    }

    #[test]
    fn opening_another_project_drops_the_stroke_under_way() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut state = PaintState {
            tool: StrokeMode::Erase,
            ..Default::default()
        };
        // Start a stroke and keep the button down.
        let path: Vec<[f32; 2]> = (0..6).map(|i| [0.2 + i as f32 * 0.05, 0.5]).collect();
        let g = Gesture {
            path: &path,
            modifiers: egui::Modifiers::NONE,
            escape_at: None,
        };
        drag_through(&mut core, &mut state, node, &height, &cam, &g, None);
        state.live.sent(0.0);
        let mut other = tir_project::Project::new("Other");
        other.meta.extent = Extent::square(2000.0);
        other.graph = core.project.graph.clone();
        core.load_project(other);
        core.selected = Some(node);
        let o = drag_through(&mut core, &mut state, node, &height, &cam, &g, None);
        assert!(o[0].ended && o[0].full_cook, "{:?}", o[0]);
        assert_eq!(state.tool, StrokeMode::Erase, "the tool is kept");
        assert_eq!(state.load, core.load_count);
    }

    #[test]
    fn a_locked_paint_mask_refuses_strokes() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        core.apply(Action::SetLocked {
            node,
            old: false,
            new: true,
        });
        core.mark_saved();
        let depth = core.project.history.undo_depth();
        let mut state = PaintState::default();
        drag(
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            [0.2, 0.5],
            [0.8, 0.5],
            egui::Modifiers::NONE,
            None,
        );
        assert!(strokes_of(&core.project.graph, node).is_empty());
        assert_eq!(core.status, crate::LOCKED);
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty());
        // The edit itself is refused too, whoever sends it.
        core.apply(Action::AddStroke {
            node,
            stroke: brush_of(&core, node, StrokeMode::Paint),
        });
        assert!(strokes_of(&core.project.graph, node).is_empty());
        assert!(!core.is_dirty());
    }

    #[test]
    fn a_frozen_paint_mask_refuses_a_stroke_as_it_starts() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        core.apply(Action::SetFrozen {
            node,
            old: false,
            new: true,
        });
        core.mark_saved();
        let depth = core.project.history.undo_depth();
        let mut state = PaintState::default();
        let outcomes = drag(
            &mut core,
            &mut state,
            node,
            &height,
            &cam,
            [0.2, 0.5],
            [0.8, 0.5],
            egui::Modifiers::NONE,
            None,
        );
        assert!(outcomes.iter().all(|o| !o.started), "no stroke starts");
        assert!(strokes_of(&core.project.graph, node).is_empty());
        assert_eq!(core.status, crate::FROZEN);
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty());
    }

    #[test]
    fn the_brush_is_an_advanced_tool() {
        for (mode, on) in [
            (Mode::Learning, false),
            (Mode::Standard, false),
            (Mode::Advanced, true),
        ] {
            let (mut core, node, _, _) = setup(mode);
            assert_eq!(brush_node(&core).is_some(), on, "{mode:?}");
            core.selected = None;
            assert_eq!(brush_node(&core), None, "only while it is selected");
            core.selected = Some(node);
        }
    }

    #[test]
    fn the_brush_is_saved_with_the_view_but_is_no_undo_step() {
        let (mut core, node, _, _) = setup(Mode::Advanced);
        let cook_rev = core.cook_rev;
        let depth = core.project.history.undo_depth();
        let brush = BrushSettings {
            radius_m: 300.0,
            strength: 0.5,
            hardness: 0.1,
            falloff: Falloff::Sharp,
        };
        // The brush it already has: nothing to save.
        set_brush_settings(&mut core, node, BrushSettings::default());
        assert!(!core.is_dirty());
        assert!(core.project.meta.brushes.is_empty());
        set_brush_settings(&mut core, node, brush);
        assert_eq!(core.project.history.undo_depth(), depth, "not an undo step");
        assert!(
            core.is_dirty(),
            "it is written to project.toml, so it is unsaved"
        );
        assert_eq!(core.cook_rev, cook_rev);
        core.mark_saved();
        set_brush_settings(&mut core, node, brush);
        assert!(!core.is_dirty(), "the same brush again is no change");
        let s = brush_of(&core, node, StrokeMode::Erase);
        assert_eq!(
            (s.radius_m, s.strength, s.falloff),
            (300.0, 0.5, Falloff::Sharp)
        );
        // Saved with the project's view settings, by node.
        let dir = tempfile::tempdir().unwrap();
        core.project.save(dir.path()).unwrap();
        let toml = std::fs::read_to_string(dir.path().join("project.toml")).unwrap();
        assert!(toml.contains(&format!("[brushes.{}]", node.0)), "{toml}");
        let back = tir_project::Project::load(dir.path()).unwrap();
        assert_eq!(back.meta.brushes, core.project.meta.brushes);
        assert!(
            !std::fs::read_to_string(dir.path().join("graph.toml"))
                .unwrap()
                .contains("radius_m"),
            "no brush in the graph"
        );
        // The layer colour labels the mask: an undo step, but it recooks nothing.
        core.set_param(node, "colour", ParamValue::Enum("Blue".into()));
        assert_eq!(
            core.cook_rev, cook_rev,
            "display-only settings recook nothing"
        );
        assert!(core.is_dirty());
        assert_eq!(
            overlay_colour(&core.project.graph, node),
            [60.0 / 255.0, 140.0 / 255.0, 240.0 / 255.0]
        );
        core.undo();
        assert_eq!(core.cook_rev, cook_rev, "nor does undoing one");
    }
}
