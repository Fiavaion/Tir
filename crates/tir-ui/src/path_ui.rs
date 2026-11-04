//! The Path editor in the viewport (ADVANCED-PLAN phase 5).
//!
//! With a Path node selected (Advanced mode, outside Replay) a click on the terrain adds a
//! point to the active path (into the line when the click is on it, else at its end), dragging
//! a point moves it, and Alt + click deletes one. Points are placed on the surface the way the
//! Paint Mask brush places its own ([`crate::tool_ui`]), and the paths are drawn over the
//! terrain with the node's mask showing in the Mask view.
//!
//! Each click, drag or delete is one undo step, and nothing touches the project until it is
//! finished: while a point is dragged the terrain is recooked at low resolution now and then
//! from a copy of the graph, and the full cook follows when it is let go. A drag that ends
//! where it began, or is cancelled with Esc, leaves no step and nothing unsaved.

use crate::Core;
use crate::tool_ui::{
    LiveCooks, colour32, overlay_panel, screen_of_world, surface_point, world_of,
};
use egui::{Pos2, Rect, Response};
use tir_core::paths::{DEFAULT_HEIGHT_M, DEFAULT_WIDTH_M, MAX_HEIGHT_M, MAX_WIDTH_M, MIN_WIDTH_M};
use tir_core::{Action, Extent, Graph, NodeId, PATHS_PARAM, ParamValue, Path, PathList, PathPoint};
use tir_nodes::path::{PATH, path_colour};
use tir_viewport::{Camera, Surface};

/// The Path node whose editor is active: the selected node, when it is one, in Advanced mode
/// and outside Replay, unless the palette's Select tool put it away (the same gating as the
/// Paint Mask brush).
pub(crate) fn path_node(core: &Core) -> Option<NodeId> {
    let id = core.selected?;
    let n = core.project.graph.nodes.get(&id)?;
    (n.type_id == PATH
        && crate::tool_ui::tools_allowed(core.mode)
        && core.replay.is_none()
        && core.tool_put_away != Some(id))
    .then_some(id)
}

/// Shown when a Path is selected in a mode without the editor.
pub(crate) const PATHS_IN_ADVANCED: &str =
    crate::tool_ui::needs_advanced!("draw these paths in the viewport");

/// Node `id`'s paths (none when unset).
pub(crate) fn paths_of(graph: &Graph, id: NodeId) -> PathList {
    graph
        .nodes
        .get(&id)
        .and_then(|n| n.params.get(PATHS_PARAM))
        .and_then(ParamValue::paths)
        .cloned()
        .unwrap_or_default()
}

/// A press within this many points of a path's point picks that point.
const HANDLE_PX: f32 = 10.0;
/// A press that moves less than this many points before it is let go is a click.
const CLICK_PX: f32 = 4.0;
/// A click within this many points of the active path's line puts the new point into it.
const INSERT_PX: f32 = 8.0;

/// Point `point` of path `path`.
pub(crate) type At = (usize, usize);

/// `list` with a point at world `pos` in path `path` (a new path when there is none): at
/// index `insert` when given, else at the end. A new point takes the width and height of
/// `like` (a point of the same path) or of its neighbour, else the defaults. Returns where the
/// point went.
pub(crate) fn with_point_added(
    list: &PathList,
    path: usize,
    like: Option<At>,
    insert: Option<usize>,
    pos: [f32; 2],
) -> (PathList, At) {
    let mut v = (*list.0).clone();
    if v.is_empty() {
        v.push(Path::named(&list.fresh_name()));
    }
    let path = path.min(v.len() - 1);
    let pts = &mut v[path].points;
    let at = insert.unwrap_or(pts.len()).min(pts.len());
    let model = like
        .filter(|l| l.0 == path)
        .and_then(|l| pts.get(l.1))
        .or_else(|| pts.get(at.saturating_sub(1)))
        .or_else(|| pts.get(at))
        .copied();
    let (w, h) = model.map_or((DEFAULT_WIDTH_M, DEFAULT_HEIGHT_M), |p| {
        (p.width_m, p.height_m)
    });
    pts.insert(at, PathPoint::new(pos, w, h));
    (PathList::new(v), (path, at))
}

/// `list` with point `at` moved to `pos`.
pub(crate) fn with_point_moved(list: &PathList, at: At, pos: [f32; 2]) -> PathList {
    let mut v = (*list.0).clone();
    if let Some(p) = v.get_mut(at.0).and_then(|p| p.points.get_mut(at.1)) {
        p.pos = pos;
    }
    PathList::new(v)
}

/// `list` without point `at`.
pub(crate) fn with_point_removed(list: &PathList, at: At) -> PathList {
    let mut v = (*list.0).clone();
    if let Some(p) = v.get_mut(at.0)
        && at.1 < p.points.len()
    {
        p.points.remove(at.1);
    }
    PathList::new(v)
}

/// `list` with point `at` given width `w` and height `h` (metres, kept in range).
pub(crate) fn with_point_set(list: &PathList, at: At, w: f32, h: f32) -> PathList {
    let mut v = (*list.0).clone();
    if let Some(p) = v.get_mut(at.0).and_then(|p| p.points.get_mut(at.1)) {
        p.width_m = w.clamp(MIN_WIDTH_M, MAX_WIDTH_M);
        p.height_m = h.clamp(0.0, MAX_HEIGHT_M);
    }
    PathList::new(v)
}

/// `list` with a new empty path at the end; returns its index.
pub(crate) fn with_path_added(list: &PathList) -> (PathList, usize) {
    let mut v = (*list.0).clone();
    v.push(Path::named(&list.fresh_name()));
    let i = v.len() - 1;
    (PathList::new(v), i)
}

/// `list` with path `i` called `name` (trimmed; a blank name changes nothing).
pub(crate) fn with_path_renamed(list: &PathList, i: usize, name: &str) -> PathList {
    let mut v = (*list.0).clone();
    let name = name.trim();
    if let Some(p) = v.get_mut(i)
        && !name.is_empty()
    {
        p.name = name.chars().take(tir_core::paths::MAX_NAME_CHARS).collect();
    }
    PathList::new(v)
}

/// `list` without path `i`.
pub(crate) fn with_path_removed(list: &PathList, i: usize) -> PathList {
    let mut v = (*list.0).clone();
    if i < v.len() {
        v.remove(i);
    }
    PathList::new(v)
}

/// Replace node `id`'s paths as one undo step called `label`. Nothing happens (no step,
/// nothing unsaved) when they are unchanged; a locked node refuses with the locked message.
/// True when the edit was made.
pub(crate) fn commit(core: &mut Core, id: NodeId, label: &str, new: PathList) -> bool {
    let old = paths_of(&core.project.graph, id);
    if old == new {
        return false;
    }
    let before = core.revision;
    core.apply(Action::Group {
        label: label.into(),
        actions: vec![Action::SetParam {
            node: id,
            name: PATHS_PARAM.into(),
            old: Some(ParamValue::Paths(old)),
            new: ParamValue::Paths(new),
        }],
    });
    core.revision != before
}

/// Replace node `id`'s paths from a toolbar number. With `continues_drag` (the pointer is still
/// down on the same number) it merges into the step the drag began, so one drag is one step,
/// and a drag back to where it began leaves none.
pub(crate) fn edit(core: &mut Core, id: NodeId, new: PathList, continues_drag: bool) -> bool {
    let old = paths_of(&core.project.graph, id);
    if old == new {
        return false;
    }
    if !continues_drag {
        core.project.history.seal();
    }
    let before = core.revision;
    core.apply(Action::SetParam {
        node: id,
        name: PATHS_PARAM.into(),
        old: Some(ParamValue::Paths(old)),
        new: ParamValue::Paths(new),
    });
    core.revision != before
}

/// What the editor needs to know about the view this frame.
pub(crate) struct PathView<'a> {
    pub surface: Option<Surface<'a>>,
    pub camera: &'a Camera,
    pub rect: Rect,
    pub extent: Extent,
    /// Seconds (egui's clock).
    pub now: f64,
}

impl PathView<'_> {
    /// Where world point `w` is on the screen, if the surface is there to place it on.
    fn screen(&self, w: [f32; 2]) -> Option<Pos2> {
        let s = self.surface.as_ref()?;
        screen_of_world(s, self.camera, self.rect, self.extent.origin_m, w)
    }
}

/// What one frame of editing asks of the app.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct PathOutcome {
    /// Cook the terrain at low resolution with the point where it is dragged to.
    pub live_cook: bool,
    /// Cook the terrain in full: a drag ended after a quick cook was sent, so that look must
    /// not stay on screen.
    pub full_cook: bool,
    /// A drag ended (moved, cancelled or put back).
    pub ended: bool,
}

/// The button went down on the viewport.
struct Press {
    pos: Pos2,
    /// The point under the press.
    hit: Option<At>,
    alt: bool,
    /// The pointer has moved too far for a click.
    moved: bool,
}

/// A point being dragged.
struct Drag {
    node: NodeId,
    /// The node's paths when the drag began.
    start: PathList,
    /// The paths with the point where it is now.
    paths: PathList,
    at: At,
}

#[derive(Default)]
pub(crate) struct PathState {
    /// The node the selection below belongs to.
    node: Option<NodeId>,
    /// The path a click adds points to.
    pub active: usize,
    pub selected: Option<At>,
    press: Option<Press>,
    drag: Option<Drag>,
    live: LiveCooks,
    /// The point moved since the last quick cook was sent.
    live_dirty: bool,
    /// The point under the pointer, for its highlight.
    hover_handle: Option<At>,
    /// The active path's name as it is typed, before it is committed.
    name_edit: Option<String>,
    /// A width or height number is being dragged: its next change belongs to the same step.
    number_drag: bool,
    /// Esc cancelled a press with the button still down: nothing happens until it is let go.
    swallow: bool,
    /// The project load this state belongs to (`Core::load_count`).
    load: u64,
}

impl PathState {
    /// A point is being dragged.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The graph with the dragged point where it is now, for the low-resolution cook.
    pub fn live_graph(&self, core: &Core) -> Option<Graph> {
        let d = self.drag.as_ref()?;
        let mut g = core.project.graph.clone();
        g.node_mut(d.node)
            .ok()?
            .params
            .insert(PATHS_PARAM.into(), ParamValue::Paths(d.paths.clone()));
        Some(g)
    }

    /// The paths to draw for `node`: with the dragged point where it is now.
    pub fn shown(&self, core: &Core, node: NodeId) -> PathList {
        match &self.drag {
            Some(d) if d.node == node => d.paths.clone(),
            _ => paths_of(&core.project.graph, node),
        }
    }

    /// Stop any drag or press without changing anything. True when a quick cook was sent for
    /// the drag, so the full cook must follow.
    pub fn cancel(&mut self) -> bool {
        self.press = None;
        self.drag = None;
        self.live.stroke_ended()
    }

    /// A quick cook's result came back: the next may be sent.
    pub fn live_cook_returned(&mut self) {
        self.live.returned();
    }

    /// The path a click adds points to, when the editor is on node `node`.
    pub fn active_for(&self, node: NodeId) -> Option<usize> {
        (self.node == Some(node)).then_some(self.active)
    }

    /// Make path `path` of node `node` the one a click adds points to (from the Outliner),
    /// with no point selected. Any drag under way is dropped first; true when a quick cook was
    /// sent for it, so the full cook must follow.
    pub fn choose(&mut self, core: &Core, node: NodeId, path: usize) -> bool {
        let owed = self.cancel();
        if self.load != core.load_count {
            *self = PathState {
                load: core.load_count,
                ..Default::default()
            };
        }
        self.node = Some(node);
        self.active = path;
        self.selected = None;
        self.name_edit = None;
        self.clamp_selection(&paths_of(&core.project.graph, node));
        owed
    }

    /// Keep the active path and the selected point inside `list`.
    fn clamp_selection(&mut self, list: &PathList) {
        self.active = self.active.min(list.len().saturating_sub(1));
        self.selected = self
            .selected
            .filter(|(p, i)| list.0.get(*p).is_some_and(|p| *i < p.points.len()));
    }

    /// One frame of input on the viewport's response `resp`, for Path `node`.
    pub fn input(
        &mut self,
        core: &mut Core,
        node: NodeId,
        resp: &Response,
        view: &PathView,
    ) -> PathOutcome {
        let mut out = PathOutcome::default();
        // Another project opened: nothing from the last one carries over.
        if self.load != core.load_count {
            out.full_cook = self.cancel();
            out.ended = out.full_cook;
            *self = PathState {
                load: core.load_count,
                ..Default::default()
            };
        }
        if self.node != Some(node) {
            out.full_cook |= self.cancel();
            out.ended |= out.full_cook;
            self.node = Some(node);
            self.active = 0;
            self.selected = None;
            self.name_edit = None;
        }
        // The paths changed under a drag (an undo mid-drag): it no longer fits them.
        let current = paths_of(&core.project.graph, node);
        if self.drag.as_ref().is_some_and(|d| {
            !(std::sync::Arc::ptr_eq(&d.start.0, &current.0) || d.start == current)
        }) {
            out.full_cook |= self.cancel();
            out.ended = true;
            core.status = "Move cancelled: the paths changed while a point was dragged.".into();
        }
        self.clamp_selection(&current);
        let (pointer, down, alt, escape, origin) = resp.ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
                i.modifiers.alt,
                i.key_pressed(egui::Key::Escape),
                i.pointer.press_origin(),
            )
        });
        let in_view = pointer.filter(|p| view.rect.contains(*p));
        let hover = match (&view.surface, in_view) {
            (Some(s), Some(p)) => surface_point(s, view.camera, view.rect, p),
            _ => None,
        };
        self.hover_handle = match (in_view, &self.drag) {
            (Some(p), None) => handle_at(&current, view, p),
            _ => None,
        };
        if escape && (self.drag.is_some() || self.press.is_some()) {
            if self.drag.is_some() {
                core.status = "Move cancelled.".into();
                out.ended = true;
            }
            out.full_cook |= self.cancel();
            self.swallow = down;
            return out;
        }
        // After Esc, the press that was cancelled does nothing more, let go or not.
        if self.swallow {
            self.swallow = down;
            return out;
        }
        // The button went down on the terrain view (not on the tool panel over it).
        let pos = origin.or(pointer).unwrap_or(view.rect.center());
        if self.press.is_none()
            && resp.is_pointer_button_down_on()
            && down
            && !crate::tool_ui::on_panel(&resp.ctx, pos)
        {
            self.press = Some(Press {
                pos,
                hit: handle_at(&current, view, pos),
                alt,
                moved: false,
            });
        }
        let Some(press) = &mut self.press else {
            return out;
        };
        if down {
            if pointer.is_some_and(|p| p.distance(press.pos) > CLICK_PX) {
                press.moved = true;
            }
            if press.moved
                && !press.alt
                && self.drag.is_none()
                && let Some(at) = press.hit
            {
                if let Some(why) = crate::tool_ui::refusal(core, node) {
                    core.status = why.into();
                    press.hit = None;
                } else {
                    self.drag = Some(Drag {
                        node,
                        start: current.clone(),
                        paths: current.clone(),
                        at,
                    });
                    self.active = at.0;
                    self.selected = Some(at);
                    self.live_dirty = false;
                    self.live.stroke_ended();
                }
            }
            if let Some(d) = &mut self.drag {
                if let Some(h) = hover {
                    let moved = with_point_moved(&d.paths, d.at, world_of(h, view.extent.origin_m));
                    if moved != d.paths {
                        d.paths = moved;
                        self.live_dirty = true;
                    }
                }
                if self.live.ready(view.now, self.live_dirty) {
                    self.live_dirty = false;
                    self.live.sent(view.now);
                    out.live_cook = true;
                }
            }
            return out;
        }
        // Let go.
        let press = self.press.take().expect("a press");
        if let Some(d) = self.drag.take() {
            out.ended = true;
            out.full_cook |= self.live.stroke_ended();
            // Put back where it began: no step.
            commit(core, node, "Move path point", d.paths);
            return out;
        }
        if press.moved {
            // A drag that held no point (Alt + drag orbits the view).
            return out;
        }
        match (press.alt, press.hit) {
            (true, Some(at)) => {
                if commit(
                    core,
                    node,
                    "Delete path point",
                    with_point_removed(&current, at),
                ) {
                    self.active = at.0;
                    self.selected = None;
                }
            }
            (true, None) => {}
            (false, Some(at)) => {
                self.active = at.0;
                self.selected = Some(at);
            }
            (false, None) => {
                let Some(p) = view
                    .surface
                    .as_ref()
                    .and_then(|s| surface_point(s, view.camera, view.rect, press.pos))
                else {
                    return out;
                };
                let insert = insert_index(&current, self.active, view, press.pos);
                let (new, at) = with_point_added(
                    &current,
                    self.active,
                    self.selected,
                    insert,
                    world_of(p, view.extent.origin_m),
                );
                if commit(core, node, "Add path point", new) {
                    self.active = at.0;
                    self.selected = Some(at);
                }
            }
        }
        out
    }
}

/// The point of `list` nearest screen position `pos`, if one is within reach.
fn handle_at(list: &PathList, view: &PathView, pos: Pos2) -> Option<At> {
    let mut best: Option<(f32, At)> = None;
    for (i, p) in list.iter().enumerate() {
        for (j, q) in p.points.iter().enumerate() {
            let Some(s) = view.screen(q.pos) else {
                continue;
            };
            let d = s.distance(pos);
            if d <= HANDLE_PX && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, (i, j)));
            }
        }
    }
    best.map(|(_, at)| at)
}

/// Where a point clicked at `pos` goes in path `path`: between the two points whose span of
/// the line passes under the click, or `None` (at the end) when it is not on the line.
fn insert_index(list: &PathList, path: usize, view: &PathView, pos: Pos2) -> Option<usize> {
    let p = list.0.get(path).filter(|p| p.points.len() >= 2)?;
    let mut best: Option<(f32, f32)> = None;
    let curve = p.curve();
    for w in curve.windows(2) {
        let (Some(a), Some(b)) = (view.screen(w[0].pos), view.screen(w[1].pos)) else {
            continue;
        };
        let ab = b - a;
        let t = if ab.length_sq() > 0.0 {
            ((pos - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d = (a + ab * t).distance(pos);
        if d <= INSERT_PX && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, w[0].knot + (w[1].knot - w[0].knot) * t));
        }
    }
    best.map(|(_, knot)| (knot.floor() as usize + 1).min(p.points.len()))
}

/// The paths drawn over the terrain: each line, and its points as handles. The active path is
/// drawn bolder, the selected point filled.
pub(crate) fn draw(
    painter: &egui::Painter,
    view: &PathView,
    list: &PathList,
    state: &PathState,
    colour: [f32; 3],
) {
    let colour = colour32(colour);
    let dim = colour.gamma_multiply(0.6);
    let shadow = egui::Color32::from_black_alpha(170);
    for (i, p) in list.iter().enumerate() {
        let active = i == state.active;
        let mut line: Vec<Pos2> = vec![];
        let flush = |line: &mut Vec<Pos2>| {
            if line.len() >= 2 {
                let pts = std::mem::take(line);
                painter.add(egui::Shape::line(
                    pts.clone(),
                    egui::Stroke::new(if active { 4.5 } else { 3.0 }, shadow),
                ));
                painter.add(egui::Shape::line(
                    pts,
                    egui::Stroke::new(
                        if active { 2.5 } else { 1.5 },
                        if active { colour } else { dim },
                    ),
                ));
            }
            line.clear();
        };
        for s in p.curve() {
            match view.screen(s.pos) {
                Some(q) => line.push(q),
                None => flush(&mut line),
            }
        }
        flush(&mut line);
        for (j, q) in p.points.iter().enumerate() {
            let Some(c) = view.screen(q.pos) else {
                continue;
            };
            let selected = state.selected == Some((i, j));
            let hovered = state.hover_handle == Some((i, j));
            let r = if selected || hovered { 6.5 } else { 5.0 };
            painter.circle(
                c,
                r,
                if selected {
                    egui::Color32::WHITE
                } else if active {
                    colour
                } else {
                    dim
                },
                egui::Stroke::new(1.5, shadow),
            );
            if hovered {
                painter.circle_stroke(c, r + 3.0, egui::Stroke::new(1.5, egui::Color32::WHITE));
            }
        }
    }
}

/// The editor's toolbar over the viewport while a Path is selected.
pub(crate) fn toolbar_overlay(
    ui: &mut egui::Ui,
    state: &mut PathState,
    core: &mut Core,
    node: NodeId,
    rect: Rect,
) {
    overlay_panel(ui, rect, |ui| toolbar(ui, state, core, node));
}

/// Over the viewport, when a Path is selected in a mode without the editor: how to get it.
pub(crate) fn standard_hint(ui: &mut egui::Ui, core: &Core, rect: Rect) {
    let selected = core
        .selected
        .and_then(|id| core.project.graph.nodes.get(&id))
        .is_some_and(|n| n.type_id == PATH);
    if selected && !crate::tool_ui::tools_allowed(core.mode) && core.replay.is_none() {
        overlay_panel(ui, rect, |ui| {
            ui.label(PATHS_IN_ADVANCED);
        });
    }
}

/// Pick, add, rename and delete paths, and set the selected point's width and height.
pub(crate) fn toolbar(ui: &mut egui::Ui, state: &mut PathState, core: &mut Core, node: NodeId) {
    if !core.project.graph.nodes.contains_key(&node) {
        return;
    }
    let list = paths_of(&core.project.graph, node);
    state.clamp_selection(&list);
    let refusal = crate::tool_ui::refusal(core, node);
    let locked = refusal.is_some();
    // A number dragged continues its step while the button stays down after its first change;
    // a new press, or a typed value, starts a new one.
    let down = ui.input(|i| i.pointer.primary_down());
    if !down {
        state.number_drag = false;
    }
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(r, 2.0, colour32(overlay_colour(&core.project.graph, node)));
        ui.strong("Path");
        ui.separator();
        let current = list
            .0
            .get(state.active)
            .map_or("No paths yet", |p| p.name.as_str());
        egui::ComboBox::from_id_salt(("path-active", node))
            .selected_text(current)
            .show_ui(ui, |ui| {
                for (i, p) in list.iter().enumerate() {
                    if ui.selectable_label(i == state.active, &p.name).clicked() {
                        state.active = i;
                        state.selected = None;
                        state.name_edit = None;
                    }
                }
            })
            .response
            .on_hover_text("The path a click on the terrain adds points to.");
        ui.add_enabled_ui(!locked, |ui| {
            if ui
                .button("Add path")
                .on_hover_text("Start another path; click the terrain to place its points.")
                .clicked()
            {
                let (new, i) = with_path_added(&list);
                if commit(core, node, "Add path", new) {
                    state.active = i;
                    state.selected = None;
                    state.name_edit = None;
                }
            }
            if ui
                .add_enabled(!list.is_empty(), egui::Button::new("Delete path"))
                .on_hover_text("Delete the chosen path and all its points.")
                .clicked()
                && commit(
                    core,
                    node,
                    "Delete path",
                    with_path_removed(&list, state.active),
                )
            {
                state.active = state.active.saturating_sub(1);
                state.selected = None;
                state.name_edit = None;
            }
        });
    });
    if let Some(p) = list.0.get(state.active) {
        ui.horizontal(|ui| {
            ui.label("Name");
            let mut name = state.name_edit.clone().unwrap_or_else(|| p.name.clone());
            let r = ui.add_enabled(
                !locked,
                egui::TextEdit::singleline(&mut name).desired_width(160.0),
            );
            if r.changed() {
                state.name_edit = Some(name);
            }
            if r.lost_focus() {
                if let Some(n) = state.name_edit.take() {
                    commit(
                        core,
                        node,
                        "Rename path",
                        with_path_renamed(&list, state.active, &n),
                    );
                }
            } else if !r.has_focus() {
                state.name_edit = None;
            }
            ui.label(
                egui::RichText::new(format!(
                    "{} point{}",
                    p.points.len(),
                    if p.points.len() == 1 { "" } else { "s" }
                ))
                .weak(),
            );
        });
    }
    if let Some(at) = state.selected
        && let Some(pt) = list.0.get(at.0).and_then(|p| p.points.get(at.1)).copied()
    {
        ui.horizontal(|ui| {
            ui.label(format!("Point {}", at.1 + 1));
            ui.add_enabled_ui(!locked, |ui| {
                let (mut w, mut h) = (pt.width_m, pt.height_m);
                ui.label("Width");
                let wr = ui
                    .add(
                        egui::DragValue::new(&mut w)
                            .range(MIN_WIDTH_M..=MAX_WIDTH_M)
                            .speed(5.0)
                            .suffix(" m"),
                    )
                    .on_hover_text("How wide the path is at this point.");
                ui.label("Height");
                let hr = ui
                    .add(
                        egui::DragValue::new(&mut h)
                            .range(0.0..=MAX_HEIGHT_M)
                            .speed(5.0)
                            .suffix(" m"),
                    )
                    .on_hover_text(
                        "How high the ridge or plateau rises here, or how deep the valley or channel cuts.",
                    );
                if wr.changed() || hr.changed() {
                    edit(
                        core,
                        node,
                        with_point_set(&list, at, w, h),
                        state.number_drag,
                    );
                    state.number_drag = down;
                }
                if ui
                    .button("Delete point")
                    .on_hover_text("Alt + click a point on the terrain does the same.")
                    .clicked()
                    && commit(core, node, "Delete path point", with_point_removed(&list, at))
                {
                    state.selected = None;
                }
            });
        });
    }
    ui.label(
        egui::RichText::new(if let Some(why) = refusal {
            why
        } else {
            "Click the terrain to add a point; drag a point to move it; Alt + click a point to delete it. Alt + drag orbits; Esc cancels a move."
        })
        .small()
        .weak(),
    );
}

/// The colour Path `id` shows its lines and its mask in while it is edited (0..1).
pub(crate) fn overlay_colour(graph: &Graph, id: NodeId) -> [f32; 3] {
    graph.nodes.get(&id).map_or(
        tir_nodes::path::PATH_COLOURS[0].1.map(|v| v as f32 / 255.0),
        |n| path_colour(&n.params),
    )
}

/// The Path's mask output, which the Mask view shows while its paths are edited.
pub(crate) const MASK_PIN: u16 = 1;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mode;
    use tir_core::{CookTarget, Engine, Field};

    /// A project with a Plane and a Path (selected), seen top-down over a 2000 m map, with
    /// the plane's cooked height to pick against.
    fn setup(mode: Mode) -> (Core, NodeId, Field, Camera) {
        let reg = tir_nodes::shared_registry();
        let mut p = tir_project::Project::new("Paths");
        p.meta.extent = Extent::square(2000.0);
        let mut core = Core::new(p, reg.clone(), mode);
        core.add_node("plane", [0.0, 0.0]).unwrap();
        let node = core.add_node(PATH, [0.0, 200.0]).unwrap();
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

    /// A pointer gesture over the viewport through world points (metres): press at the first,
    /// move through the rest one frame each, let go at the last.
    struct Gesture<'a> {
        path: &'a [[f32; 2]],
        modifiers: egui::Modifiers,
        /// Press Esc on reaching this point of the path.
        escape_at: Option<usize>,
    }

    fn click(at: [f32; 2]) -> Vec<[f32; 2]> {
        vec![at]
    }

    /// Run `g` and the editor every frame, as the app does. Returns every outcome.
    fn run(
        core: &mut Core,
        state: &mut PathState,
        node: NodeId,
        height: &Field,
        cam: &Camera,
        g: &Gesture,
    ) -> Vec<PathOutcome> {
        let ctx = egui::Context::default();
        let mut outcomes = vec![];
        let mut rect = Rect::NOTHING;
        let n = g.path.len();
        let m = g.modifiers;
        let extent = core.project.meta.extent;
        let surface = Surface::new(height, 1.0);
        for i in 0..n + 4 {
            let at = |k: usize| {
                screen_of_world(&surface, cam, rect, extent.origin_m, g.path[k.min(n - 1)])
                    .expect("on screen")
            };
            let mut events = match i {
                0 => vec![egui::Event::ModifiersChanged(m)],
                1 => vec![egui::Event::PointerMoved(at(0))],
                2 => vec![egui::Event::PointerButton {
                    pos: at(0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: m,
                }],
                i if i < n + 2 => vec![egui::Event::PointerMoved(at(i - 2))],
                i if i == n + 2 => vec![egui::Event::PointerButton {
                    pos: at(n - 1),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: m,
                }],
                _ => vec![],
            };
            if g.escape_at.is_some_and(|k| i == k + 2) {
                events.push(egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: m,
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
                let view = PathView {
                    surface: Some(Surface::new(height, 1.0)),
                    camera: cam,
                    rect: r,
                    extent,
                    now: i as f64 * 0.05,
                };
                outcomes.push(state.input(core, node, &resp, &view));
            });
            out.textures_delta.clear();
        }
        outcomes
    }

    fn gesture(path: &[[f32; 2]]) -> Gesture<'_> {
        Gesture {
            path,
            modifiers: egui::Modifiers::NONE,
            escape_at: None,
        }
    }

    fn alt(path: &[[f32; 2]]) -> Gesture<'_> {
        Gesture {
            path,
            modifiers: egui::Modifiers {
                alt: true,
                ..Default::default()
            },
            escape_at: None,
        }
    }

    fn near(a: [f32; 2], b: [f32; 2], tol: f32) -> bool {
        (a[0] - b[0]).hypot(a[1] - b[1]) < tol
    }

    /// A drag from `from` to `to` in a dozen steps.
    fn line(from: [f32; 2], to: [f32; 2]) -> Vec<[f32; 2]> {
        (0..12)
            .map(|i| {
                let t = i as f32 / 11.0;
                [
                    from[0] + (to[0] - from[0]) * t,
                    from[1] + (to[1] - from[1]) * t,
                ]
            })
            .collect()
    }

    #[test]
    fn a_path_chosen_from_the_outliner_takes_the_next_click() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let (two, _) = with_path_added(&PathList::new(vec![
            Path::named("Ridge"),
            Path::named("Spur"),
        ]));
        assert!(commit(&mut core, node, "Add path", two));
        let mut st = PathState::default();
        // Chosen before the editor ever ran on this node (the Outliner is drawn first).
        assert!(!st.choose(&core, node, 1));
        assert_eq!(st.active_for(node), Some(1));
        assert_eq!(st.active_for(NodeId(99)), None);
        run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(&click([700.0, 900.0])),
        );
        let l = paths_of(&core.project.graph, node);
        assert_eq!(
            l.iter().map(|p| p.points.len()).collect::<Vec<_>>(),
            vec![0, 1, 0],
            "the point went into the chosen path"
        );
        assert_eq!(st.active_for(node), Some(1));
        // A path past the end is kept inside the list.
        st.choose(&core, node, 9);
        assert_eq!(st.active_for(node), Some(2));
    }

    #[test]
    fn clicks_add_points_each_one_undo_step() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        assert_eq!(path_node(&core), Some(node));
        let mut st = PathState::default();
        let depth = core.project.history.undo_depth();
        let cook = core.cook_rev;
        for (k, p) in [[500.0, 600.0], [1000.0, 1200.0], [1500.0, 700.0]]
            .into_iter()
            .enumerate()
        {
            let o = run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
            assert!(
                o.iter().all(|o| !o.live_cook),
                "a click sends no quick cook"
            );
            let l = paths_of(&core.project.graph, node);
            assert_eq!(l.len(), 1);
            assert_eq!(l.0[0].name, "Path 1");
            assert_eq!(l.0[0].points.len(), k + 1);
            assert!(
                near(l.0[0].points[k].pos, p, 25.0),
                "{:?} vs {p:?}",
                l.0[0].points[k]
            );
            assert_eq!(st.selected, Some((0, k)));
            assert_eq!(
                core.project.history.undo_depth(),
                depth + k + 1,
                "one step each"
            );
            assert_eq!(core.cook_rev, cook + k as u64 + 1, "one full cook each");
        }
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Add path point")
        );
        assert!(core.is_dirty());
        // A click on the line between the first two points goes into it, not at the end.
        let l = paths_of(&core.project.graph, node);
        let c = l.0[0].curve();
        let mid = c.iter().find(|s| s.knot >= 0.5).unwrap().pos;
        run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(&click(mid)),
        );
        let l = paths_of(&core.project.graph, node);
        assert_eq!(l.0[0].points.len(), 4);
        assert!(near(l.0[0].points[1].pos, mid, 25.0), "{:?}", l.0[0].points);
        assert_eq!(st.selected, Some((0, 1)));
        // Each undo takes one point away.
        core.undo();
        assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
        core.undo();
        assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 2);
        core.redo();
        assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
    }

    #[test]
    fn a_click_on_a_point_selects_it_without_a_step_and_off_the_map_adds_nothing() {
        let (mut core, node, height, mut cam) = setup(Mode::Advanced);
        let mut st = PathState::default();
        for p in [[500.0, 1000.0], [1500.0, 1000.0]] {
            run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
        }
        core.mark_saved();
        let depth = core.project.history.undo_depth();
        run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(&click([502.0, 998.0])),
        );
        assert_eq!(st.selected, Some((0, 0)));
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty(), "choosing a point is no change");
        // The map moved half out of view: a click off it adds nothing.
        cam.target.x = 2000.0;
        let o = run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(&click([2600.0, 1000.0])),
        );
        assert!(o.iter().all(|o| *o == PathOutcome::default()));
        assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 2);
        assert!(!core.is_dirty());
    }

    #[test]
    fn dragging_a_point_moves_it_as_one_step_with_quick_cooks_then_a_full_one() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut st = PathState::default();
        for p in [[500.0, 1000.0], [1000.0, 1000.0], [1500.0, 1000.0]] {
            run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
        }
        let depth = core.project.history.undo_depth();
        let cook = core.cook_rev;
        let before = paths_of(&core.project.graph, node);
        let d = line([1000.0, 1000.0], [1100.0, 1500.0]);
        let o = run(&mut core, &mut st, node, &height, &cam, &gesture(&d));
        assert!(o.iter().any(|o| o.live_cook), "quick cooks while dragging");
        assert_eq!(o.iter().filter(|o| o.ended).count(), 1);
        assert!(
            o.iter().any(|o| o.ended && o.full_cook),
            "the full cook follows"
        );
        let after = paths_of(&core.project.graph, node);
        assert!(
            near(after.0[0].points[1].pos, [1100.0, 1500.0], 25.0),
            "{after:?}"
        );
        assert_eq!(after.0[0].points[0], before.0[0].points[0]);
        assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Move path point")
        );
        assert_eq!(core.cook_rev, cook + 1, "one full cook, after letting go");
        assert!(!st.dragging());
        core.undo();
        assert_eq!(paths_of(&core.project.graph, node), before);
    }

    #[test]
    fn the_live_graph_carries_the_dragged_point_and_nothing_touches_the_project_until_let_go() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut st = PathState::default();
        for p in [[500.0, 1000.0], [1500.0, 1000.0]] {
            run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
        }
        let saved = core.project.graph.clone();
        core.mark_saved();
        // Esc part-way through a drag: nothing changes and the quick look is replaced.
        let d = line([500.0, 1000.0], [700.0, 1600.0]);
        let esc = Gesture {
            escape_at: Some(8),
            ..gesture(&d)
        };
        let o = run(&mut core, &mut st, node, &height, &cam, &esc);
        let first_live = o.iter().position(|o| o.live_cook).expect("a quick cook");
        let end = o.iter().position(|o| o.ended).expect("cancelled");
        assert!(first_live < end && o[end].full_cook);
        assert_eq!(core.status, "Move cancelled.");
        assert_eq!(core.project.graph, saved);
        assert!(!core.is_dirty());
        assert!(st.live_graph(&core).is_none());
        // A drag that comes back to where it began leaves no step and nothing unsaved.
        let depth = core.project.history.undo_depth();
        let mut there_and_back = line([500.0, 1000.0], [800.0, 1300.0]);
        there_and_back.extend(line([800.0, 1300.0], [500.0, 1000.0]));
        let o = run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(&there_and_back),
        );
        assert!(o.iter().any(|o| o.ended));
        // Let go on the very pixel it was placed from, it lands back on the same metres.
        assert_eq!(paths_of(&core.project.graph, node), paths_of(&saved, node));
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty());
        // The quick cook's graph has the point where it is dragged to.
        let st2 = PathState {
            drag: Some(Drag {
                node,
                start: paths_of(&saved, node),
                paths: with_point_moved(&paths_of(&saved, node), (0, 0), [111.0, 222.0]),
                at: (0, 0),
            }),
            ..Default::default()
        };
        let g = st2.live_graph(&core).unwrap();
        assert_eq!(paths_of(&g, node).0[0].points[0].pos, [111.0, 222.0]);
        assert_eq!(st2.shown(&core, node).0[0].points[0].pos, [111.0, 222.0]);
    }

    #[test]
    fn a_drag_that_moves_nothing_and_an_exact_put_back_leave_no_step() {
        let (mut core, node, _, _) = setup(Mode::Advanced);
        let list = PathList::new(vec![Path {
            name: "A".into(),
            points: vec![PathPoint::new([1.0, 2.0], 300.0, 200.0)],
        }]);
        assert!(commit(&mut core, node, "Add path point", list.clone()));
        core.mark_saved();
        let depth = core.project.history.undo_depth();
        assert!(!commit(&mut core, node, "Move path point", list.clone()));
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty());
        // A width dragged and dragged back is no step either, and nothing unsaved.
        let wider = with_point_set(&list, (0, 0), 500.0, 200.0);
        assert!(edit(&mut core, node, wider, false));
        assert!(edit(&mut core, node, list.clone(), true));
        assert_eq!(core.project.history.undo_depth(), depth, "cancelled out");
        assert!(!core.is_dirty());
        // A width drag is one step however many frames it takes; the next drag is another.
        for w in [310.0, 320.0, 330.0] {
            edit(
                &mut core,
                node,
                with_point_set(&list, (0, 0), w, 200.0),
                w > 310.0,
            );
        }
        assert_eq!(core.project.history.undo_depth(), depth + 1);
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Edit path")
        );
        let l = paths_of(&core.project.graph, node);
        edit(
            &mut core,
            node,
            with_point_set(&l, (0, 0), 330.0, 250.0),
            false,
        );
        assert_eq!(core.project.history.undo_depth(), depth + 2);
        // And it never merges into a click's step.
        let (added, _) = with_point_added(
            &paths_of(&core.project.graph, node),
            0,
            None,
            None,
            [9.0, 9.0],
        );
        commit(&mut core, node, "Add path point", added);
        let l = paths_of(&core.project.graph, node);
        edit(
            &mut core,
            node,
            with_point_set(&l, (0, 1), 100.0, 100.0),
            true,
        );
        assert_eq!(core.project.history.undo_depth(), depth + 4);
    }

    #[test]
    fn alt_click_deletes_a_point_as_one_step_and_alt_drag_does_not() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut st = PathState::default();
        for p in [[500.0, 1000.0], [1000.0, 1000.0], [1500.0, 1000.0]] {
            run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
        }
        let depth = core.project.history.undo_depth();
        // Alt + drag (orbiting) from a point deletes nothing and moves nothing.
        let d = line([1000.0, 1000.0], [1200.0, 1400.0]);
        let o = run(&mut core, &mut st, node, &height, &cam, &alt(&d));
        assert!(o.iter().all(|o| !o.live_cook));
        assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
        // Alt + click on empty terrain does nothing.
        run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &alt(&click([300.0, 300.0])),
        );
        assert_eq!(core.project.history.undo_depth(), depth);
        run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &alt(&click([1000.0, 1000.0])),
        );
        let l = paths_of(&core.project.graph, node);
        assert_eq!(l.0[0].points.len(), 2);
        assert!(near(l.0[0].points[1].pos, [1500.0, 1000.0], 25.0));
        assert_eq!(core.project.history.undo_depth(), depth + 1);
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Delete path point")
        );
        core.undo();
        assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
    }

    #[test]
    fn a_locked_path_refuses_every_edit_with_the_locked_message() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut st = PathState::default();
        run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(&click([500.0, 1000.0])),
        );
        core.apply(Action::SetLocked {
            node,
            old: false,
            new: true,
        });
        core.mark_saved();
        let depth = core.project.history.undo_depth();
        let before = paths_of(&core.project.graph, node);
        let tries: [Vec<[f32; 2]>; 2] = [
            click([1500.0, 1000.0]),
            line([500.0, 1000.0], [800.0, 1400.0]),
        ];
        for g in &tries {
            core.status.clear();
            let o = run(&mut core, &mut st, node, &height, &cam, &gesture(g));
            assert!(
                o.iter().all(|o| !o.live_cook),
                "no quick cook for a locked node"
            );
            assert_eq!(core.status, crate::LOCKED);
        }
        core.status.clear();
        run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &alt(&click([500.0, 1000.0])),
        );
        assert_eq!(core.status, crate::LOCKED);
        assert_eq!(paths_of(&core.project.graph, node), before);
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty());
        // The toolbar's edits are refused too.
        let (added, _) = with_path_added(&before);
        assert!(!commit(&mut core, node, "Add path", added.clone()));
        assert!(!edit(&mut core, node, added, false));
        assert_eq!(paths_of(&core.project.graph, node), before);
        assert!(!core.is_dirty());
    }

    #[test]
    fn the_toolbar_edits_paths_each_as_one_step() {
        let (mut core, node, _, _) = setup(Mode::Advanced);
        let depth = core.project.history.undo_depth();
        let l = paths_of(&core.project.graph, node);
        let (l2, i) = with_path_added(&l);
        assert_eq!((i, l2.0[0].name.as_str()), (0, "Path 1"));
        assert!(commit(&mut core, node, "Add path", l2));
        let (l3, i) = with_path_added(&paths_of(&core.project.graph, node));
        assert_eq!((i, l3.0[1].name.as_str()), (1, "Path 2"));
        assert!(commit(&mut core, node, "Add path", l3));
        let l4 = with_path_renamed(&paths_of(&core.project.graph, node), 1, "  Pass  ");
        assert!(commit(&mut core, node, "Rename path", l4.clone()));
        assert_eq!(paths_of(&core.project.graph, node).0[1].name, "Pass");
        // Renaming to blank or to the same name changes nothing.
        assert!(!commit(
            &mut core,
            node,
            "Rename path",
            with_path_renamed(&l4, 1, "   ")
        ));
        assert!(!commit(
            &mut core,
            node,
            "Rename path",
            with_path_renamed(&l4, 1, "Pass")
        ));
        let l5 = with_path_removed(&l4, 0);
        assert!(commit(&mut core, node, "Delete path", l5));
        let now = paths_of(&core.project.graph, node);
        assert_eq!(now.len(), 1);
        assert_eq!(now.0[0].name, "Pass");
        assert_eq!(core.project.history.undo_depth(), depth + 4);
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Delete path")
        );
        // A new point copies the width and height of the one chosen, else of its neighbour.
        let mut l = now.clone();
        l = with_point_added(&l, 0, None, None, [0.0, 0.0]).0;
        assert_eq!(l.0[0].points[0].width_m, DEFAULT_WIDTH_M);
        l = with_point_set(&l, (0, 0), 123.0, 45.0);
        let (l, at) = with_point_added(&l, 0, Some((0, 0)), None, [10.0, 0.0]);
        assert_eq!(at, (0, 1));
        assert_eq!(
            (l.0[0].points[1].width_m, l.0[0].points[1].height_m),
            (123.0, 45.0)
        );
        // Width and height stay in range.
        let l = with_point_set(&l, (0, 0), 1e9, -5.0);
        assert_eq!(
            (l.0[0].points[0].width_m, l.0[0].points[0].height_m),
            (MAX_WIDTH_M, 0.0)
        );
    }

    #[test]
    fn an_undo_mid_drag_cancels_the_drag() {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut st = PathState::default();
        for p in [[500.0, 1000.0], [1500.0, 1000.0]] {
            run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
        }
        let current = paths_of(&core.project.graph, node);
        st.drag = Some(Drag {
            node,
            start: current.clone(),
            paths: with_point_moved(&current, (0, 1), [1.0, 1.0]),
            at: (0, 1),
        });
        st.press = Some(Press {
            pos: Pos2::ZERO,
            hit: Some((0, 1)),
            alt: false,
            moved: true,
        });
        core.undo();
        let o = run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(&click([300.0, 300.0])),
        );
        assert!(o[0].ended);
        assert!(core.status.starts_with("Move cancelled"), "{}", core.status);
        assert!(!st.dragging());
    }

    /// Frames of raw screen events on a 300-point viewport, running the editor and, with
    /// `toolbar`, drawing its toolbar over the viewport as the app does.
    #[allow(clippy::too_many_arguments)]
    fn run_screen(
        ctx: &egui::Context,
        core: &mut Core,
        st: &mut PathState,
        node: NodeId,
        height: &Field,
        cam: &Camera,
        frames: Vec<Vec<egui::Event>>,
        toolbar: bool,
    ) -> Vec<PathOutcome> {
        let extent = core.project.meta.extent;
        let mut outs = vec![];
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
                let view = PathView {
                    surface: Some(Surface::new(height, 1.0)),
                    camera: cam,
                    rect: r,
                    extent,
                    now: ui.input(|i| i.time),
                };
                outs.push(st.input(core, node, &resp, &view));
                if toolbar {
                    toolbar_overlay(ui, st, core, node, r);
                }
            });
            o.textures_delta.clear();
        }
        outs
    }

    fn button(p: Pos2, down: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed: down,
            modifiers: egui::Modifiers::NONE,
        }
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

    /// A press and release at `p`.
    fn tap(p: Pos2) -> Vec<Vec<egui::Event>> {
        vec![
            vec![egui::Event::PointerMoved(p)],
            vec![button(p, true)],
            vec![button(p, false)],
            vec![],
        ]
    }

    /// Two points, the first selected so the toolbar shows its widest rows.
    fn two_points() -> (Core, NodeId, Field, Camera, PathState) {
        let (mut core, node, height, cam) = setup(Mode::Advanced);
        let mut st = PathState::default();
        for p in [[500.0, 1000.0], [1500.0, 1000.0]] {
            run(&mut core, &mut st, node, &height, &cam, &gesture(&click(p)));
        }
        st.selected = Some((0, 0));
        core.mark_saved();
        (core, node, height, cam, st)
    }

    #[test]
    fn a_press_on_the_toolbar_never_reaches_the_terrain() {
        let (mut core, node, height, cam, mut st) = two_points();
        let ctx = egui::Context::default();
        run_screen(
            &ctx,
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            vec![vec![]],
            true,
        );
        let panel = crate::tool_ui::panel_rect(&ctx).expect("the toolbar was drawn");
        let depth = core.project.history.undo_depth();
        // The swatch, the panel's inner margin at both bottom corners, and the hint text.
        for spot in [
            panel.left_top() + egui::vec2(10.0, 10.0),
            panel.left_bottom() + egui::vec2(3.0, -2.0),
            Pos2::new(panel.right().min(300.0) - 3.0, panel.bottom() - 2.0),
            panel.left_bottom() + egui::vec2(30.0, -8.0),
        ] {
            assert!(Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 300.0)).contains(spot));
            run_screen(
                &ctx,
                &mut core,
                &mut st,
                node,
                &height,
                &cam,
                tap(spot),
                true,
            );
            assert_eq!(
                paths_of(&core.project.graph, node).0[0].points.len(),
                2,
                "a press at {spot:?} on the panel added a point"
            );
        }
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty());
        // Below the panel, the same press adds a point.
        let below = Pos2::new(150.0, panel.bottom() + 20.0);
        run_screen(
            &ctx,
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            tap(below),
            true,
        );
        assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
    }

    #[test]
    fn after_esc_the_cancelled_press_does_nothing_more() {
        let (mut core, node, height, cam, mut st) = two_points();
        let ctx = egui::Context::default();
        let surface = Surface::new(&height, 1.0);
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 300.0));
        let ext = core.project.meta.extent;
        let sp = |w: [f32; 2]| screen_of_world(&surface, &cam, rect, ext.origin_m, w).unwrap();
        let saved = core.project.graph.clone();
        // Esc before the pointer moves, then let go in place: no point is added.
        let b = sp([1000.0, 300.0]);
        let frames = vec![
            vec![egui::Event::PointerMoved(b)],
            vec![button(b, true)],
            vec![esc()],
            vec![],
            vec![button(b, false)],
            vec![],
        ];
        run_screen(&ctx, &mut core, &mut st, node, &height, &cam, frames, false);
        assert_eq!(core.project.graph, saved);
        // Esc part-way through dragging a point, then carrying on and letting go: nothing moves.
        let a = sp([500.0, 1000.0]);
        let mut frames = vec![vec![egui::Event::PointerMoved(a)], vec![button(a, true)]];
        for k in 1..6 {
            frames.push(vec![egui::Event::PointerMoved(
                a + egui::vec2(5.0, 5.0) * k as f32,
            )]);
        }
        frames.push(vec![esc()]);
        for k in 6..12 {
            frames.push(vec![egui::Event::PointerMoved(
                a + egui::vec2(5.0, 5.0) * k as f32,
            )]);
        }
        frames.push(vec![button(a + egui::vec2(60.0, 60.0), false)]);
        frames.push(vec![]);
        let o = run_screen(&ctx, &mut core, &mut st, node, &height, &cam, frames, false);
        assert!(o.iter().any(|o| o.ended && o.full_cook));
        assert_eq!(core.project.graph, saved);
        assert!(!core.is_dirty());
        assert!(!st.dragging());
        // The next click works as usual.
        let c = sp([1000.0, 1600.0]);
        run_screen(&ctx, &mut core, &mut st, node, &height, &cam, tap(c), false);
        assert_eq!(paths_of(&core.project.graph, node).0[0].points.len(), 3);
    }

    #[test]
    fn clear_is_its_own_step_after_a_width_edit() {
        let (mut core, node, _, _) = setup(Mode::Advanced);
        let list = PathList::new(vec![Path {
            name: "A".into(),
            points: vec![PathPoint::new([1.0, 2.0], 300.0, 200.0)],
        }]);
        assert!(commit(&mut core, node, "Add path point", list.clone()));
        let wider = with_point_set(&list, (0, 0), 500.0, 200.0);
        assert!(edit(&mut core, node, wider.clone(), false));
        // The node panel's Clear, with the pointer let go.
        let ps = core
            .registry
            .schema(tir_nodes::path::PATH)
            .unwrap()
            .param_schema(PATHS_PARAM)
            .unwrap()
            .clone();
        crate::panels::commit_param(&mut core, node, &ps, ParamValue::Paths(PathList::default()));
        assert!(paths_of(&core.project.graph, node).is_empty());
        core.undo();
        assert_eq!(
            paths_of(&core.project.graph, node),
            wider,
            "the width-500 point is back"
        );
        core.undo();
        assert_eq!(paths_of(&core.project.graph, node), list);
    }

    #[test]
    fn the_app_shows_a_quick_cook_only_while_a_tool_edits_and_stops_unselected_tools() {
        use crate::tool_ui::{stop_unselected, take_cook_result};
        let (core, node, _, _, mut st) = two_points();
        let mut paint = crate::paint_ui::PaintState::default();
        // Nothing under way: a quick result is dropped, a full one shown, an older one dropped.
        assert!(!take_cook_result(&mut paint, &mut st, 5, 5, true));
        assert!(take_cook_result(&mut paint, &mut st, 5, 5, false));
        assert!(!take_cook_result(&mut paint, &mut st, 4, 5, false));
        // While a point is dragged, its quick result is shown and frees the next one.
        let current = paths_of(&core.project.graph, node);
        st.drag = Some(Drag {
            node,
            start: current.clone(),
            paths: with_point_moved(&current, (0, 0), [700.0, 700.0]),
            at: (0, 0),
        });
        st.live.sent(0.0);
        assert!(st.live.in_flight());
        assert!(take_cook_result(&mut paint, &mut st, 5, 5, true));
        assert!(!st.live.in_flight(), "the quick cook came back");
        // Deselecting the Path stops the drag; a quick cook was sent, so a full one is owed.
        st.live.sent(1.0);
        assert!(!stop_unselected(&mut paint, &mut st, false, true));
        assert!(st.dragging(), "the Path is still selected");
        assert!(stop_unselected(&mut paint, &mut st, false, false));
        assert!(!st.dragging());
        assert!(!stop_unselected(&mut paint, &mut st, false, false));
        assert!(!take_cook_result(&mut paint, &mut st, 6, 5, true));
        assert!(!core.is_dirty());
    }

    #[test]
    fn opening_another_project_forgets_the_editor_state() {
        let (mut core, node, height, cam, mut st) = two_points();
        st.selected = Some((0, 1));
        let current = paths_of(&core.project.graph, node);
        st.drag = Some(Drag {
            node,
            start: current.clone(),
            paths: current,
            at: (0, 1),
        });
        st.live.sent(0.0);
        // Another project whose Path has the same id.
        let mut other = tir_project::Project::new("Other");
        other.meta.extent = Extent::square(2000.0);
        other.graph = core.project.graph.clone();
        core.load_project(other);
        core.selected = Some(node);
        let o = run(
            &mut core,
            &mut st,
            node,
            &height,
            &cam,
            &gesture(&[[300.0, 300.0]]),
        );
        assert!(o[0].ended && o[0].full_cook);
        assert_eq!(
            st.selected,
            Some((0, 2)),
            "only the new click is remembered"
        );
    }

    #[test]
    fn renaming_a_path_or_recolouring_it_recooks_nothing() {
        let (mut core, node, _, _, _) = two_points();
        let cook = core.cook_rev;
        let list = paths_of(&core.project.graph, node);
        assert!(commit(
            &mut core,
            node,
            "Rename path",
            with_path_renamed(&list, 0, "Main ridge")
        ));
        assert_eq!(core.cook_rev, cook, "a rename recooks nothing");
        assert!(core.is_dirty(), "but it is an edit");
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Rename path")
        );
        let a = core.project.history.log.last().unwrap().action.clone();
        assert!(crate::cosmetic(&a, &core.project.graph, &core.registry));
        core.undo();
        assert_eq!(core.cook_rev, cook, "nor does undoing it");
        core.redo();
        assert_eq!(core.cook_rev, cook);
        // Moving a point does recook.
        let list = paths_of(&core.project.graph, node);
        commit(
            &mut core,
            node,
            "Move path point",
            with_point_moved(&list, (0, 0), [1.0, 1.0]),
        );
        assert_eq!(core.cook_rev, cook + 1);
        // The colour labels the editor and recooks nothing either.
        core.set_param(node, "colour", ParamValue::Enum("Red".into()));
        assert_eq!(core.cook_rev, cook + 1);
        assert_eq!(
            overlay_colour(&core.project.graph, node),
            tir_nodes::paint::PAINT_COLOURS[1]
                .1
                .map(|v| v as f32 / 255.0)
        );
    }

    #[test]
    fn the_editor_is_an_advanced_tool() {
        for (mode, on) in [
            (Mode::Learning, false),
            (Mode::Standard, false),
            (Mode::Advanced, true),
        ] {
            let (mut core, node, _, _) = setup(mode);
            assert_eq!(path_node(&core).is_some(), on, "{mode:?}");
            core.selected = None;
            assert_eq!(path_node(&core), None, "only while it is selected");
            core.selected = Some(node);
        }
    }
}
