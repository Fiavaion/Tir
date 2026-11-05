//! The editor's state and its pointer input: press, drag, click, hit-testing.

use super::*;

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
    pub(super) fn screen(&self, w: [f32; 2]) -> Option<Pos2> {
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
pub(super) struct Press {
    pub(super) pos: Pos2,
    /// The point under the press.
    pub(super) hit: Option<At>,
    pub(super) alt: bool,
    /// The pointer has moved too far for a click.
    pub(super) moved: bool,
}

/// A point being dragged.
pub(super) struct Drag {
    pub(super) node: NodeId,
    /// The node's paths when the drag began.
    pub(super) start: PathList,
    /// The paths with the point where it is now.
    pub(super) paths: PathList,
    pub(super) at: At,
}

#[derive(Default)]
pub(crate) struct PathState {
    /// The node the selection below belongs to.
    pub(super) node: Option<NodeId>,
    /// The path a click adds points to.
    pub active: usize,
    pub selected: Option<At>,
    pub(super) press: Option<Press>,
    pub(super) drag: Option<Drag>,
    pub(super) live: LiveCooks,
    /// The point moved since the last quick cook was sent.
    pub(super) live_dirty: bool,
    /// The point under the pointer, for its highlight.
    pub(super) hover_handle: Option<At>,
    /// The active path's name as it is typed, before it is committed.
    pub(super) name_edit: Option<String>,
    /// A width or height number is being dragged: its next change belongs to the same step.
    pub(super) number_drag: bool,
    /// Esc cancelled a press with the button still down: nothing happens until it is let go.
    pub(super) swallow: bool,
    /// The project load this state belongs to (`Core::load_count`).
    pub(super) load: u64,
    /// The sampled lines of the paths last drawn, for the list they were sampled from; sampling
    /// a spline is not free, and the lines only change when the paths do.
    pub(super) curves: std::cell::RefCell<Option<Curves>>,
}

/// The paths drawn last and each one's sampled line.
pub(super) struct Curves {
    pub(super) of: std::sync::Arc<Vec<Path>>,
    pub(super) lines: std::sync::Arc<Vec<Vec<tir_core::CurveSample>>>,
}

impl PathState {
    /// The sampled line of every path in `list`, worked out again only when the list is not the
    /// one drawn last.
    pub(super) fn lines(&self, list: &PathList) -> std::sync::Arc<Vec<Vec<tir_core::CurveSample>>> {
        let mut cache = self.curves.borrow_mut();
        if let Some(c) = cache.as_ref()
            && std::sync::Arc::ptr_eq(&c.of, &list.0)
        {
            return c.lines.clone();
        }
        let lines = std::sync::Arc::new(list.iter().map(Path::curve).collect::<Vec<_>>());
        *cache = Some(Curves {
            of: list.0.clone(),
            lines: lines.clone(),
        });
        lines
    }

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
    pub(super) fn clamp_selection(&mut self, list: &PathList) {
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
        let current = self.sync(core, node, &mut out);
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
        if down {
            self.hold(core, node, &current, view, pointer, hover, &mut out);
        } else if let Some(press) = self.press.take() {
            self.release(core, node, &current, view, press, &mut out);
        }
        out
    }

    /// Forget what belonged to another project or node, and drop a drag the paths no longer
    /// fit (an undo mid-drag). Returns the node's paths as they are now.
    pub(super) fn sync(
        &mut self,
        core: &mut Core,
        node: NodeId,
        out: &mut PathOutcome,
    ) -> PathList {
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
        let current = paths_of(&core.project.graph, node);
        if self.drag.as_ref().is_some_and(|d| {
            !(std::sync::Arc::ptr_eq(&d.start.0, &current.0) || d.start == current)
        }) {
            out.full_cook |= self.cancel();
            out.ended = true;
            core.status = "Move cancelled: the paths changed while a point was dragged.".into();
        }
        self.clamp_selection(&current);
        current
    }

    /// The button is down: a press that moved far enough over a point starts dragging it, and
    /// a drag follows the pointer, asking for the paced quick cook.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn hold(
        &mut self,
        core: &mut Core,
        node: NodeId,
        current: &PathList,
        view: &PathView,
        pointer: Option<Pos2>,
        hover: Option<tir_viewport::glam::Vec3>,
        out: &mut PathOutcome,
    ) {
        let Some(press) = &mut self.press else {
            return;
        };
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
    }

    /// The button was let go: finish a drag, or take the press as a click (select a point,
    /// Alt + click deletes it, a click on the terrain adds one).
    pub(super) fn release(
        &mut self,
        core: &mut Core,
        node: NodeId,
        current: &PathList,
        view: &PathView,
        press: Press,
        out: &mut PathOutcome,
    ) {
        if let Some(d) = self.drag.take() {
            out.ended = true;
            out.full_cook |= self.live.stroke_ended();
            // Put back where it began: no step.
            commit(core, node, "Move path point", d.paths);
            return;
        }
        if press.moved {
            // A drag that held no point (Alt + drag orbits the view).
            return;
        }
        match (press.alt, press.hit) {
            (true, Some(at)) => {
                if commit(
                    core,
                    node,
                    "Delete path point",
                    with_point_removed(current, at),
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
                    return;
                };
                let insert = insert_index(current, self.active, view, press.pos);
                let (new, at) = with_point_added(
                    current,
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
    }
}

/// The point of `list` nearest screen position `pos`, if one is within reach.
pub(super) fn handle_at(list: &PathList, view: &PathView, pos: Pos2) -> Option<At> {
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
pub(super) fn insert_index(
    list: &PathList,
    path: usize,
    view: &PathView,
    pos: Pos2,
) -> Option<usize> {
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
