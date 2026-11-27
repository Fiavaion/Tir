//! The editor's state and its pointer input: press, drag, click, hit-testing.

use super::*;

/// What one frame of editing asks of the app (the Path editor's outcome: quick cook, full
/// cook, a drag ended).
pub(crate) type ShapeOutcome = crate::path_ui::PathOutcome;

/// The button went down on the viewport.
pub(super) struct Press {
    pub(super) pos: Pos2,
    /// The shape and the part of it under the press.
    pub(super) hit: Option<Hit>,
    pub(super) alt: bool,
    /// The pointer has moved too far for a click.
    pub(super) moved: bool,
}

/// A shape being dragged by one of its grips.
pub(super) struct Drag {
    pub(super) node: NodeId,
    /// The node's shapes when the drag began.
    pub(super) start: ShapeList,
    /// The shapes with the dragged one where it is now.
    pub(super) list: ShapeList,
    pub(super) at: usize,
    pub(super) grip: Grip,
    /// The world point under the press.
    pub(super) from: [f32; 2],
    /// The screen height of the press, for the height handle.
    pub(super) press_y: f32,
    /// Metres of height per point the height handle is dragged.
    pub(super) metres_per_px: f32,
    /// The terrain as it was when a Raise, Lower or Flatten shape's move began, for its foot
    /// to follow (see [`foot_after_move`]).
    pub(super) ground: Option<Field>,
}

#[derive(Default)]
pub(crate) struct ShapeState {
    /// The node the selection below belongs to.
    pub(super) node: Option<NodeId>,
    /// The kind a click on the terrain adds.
    pub kind: ShapeKind,
    pub selected: Option<usize>,
    pub(super) press: Option<Press>,
    pub(super) drag: Option<Drag>,
    pub(super) live: LiveCooks,
    /// The shape moved since the last quick cook was sent.
    pub(super) live_dirty: bool,
    /// The grip under the pointer, for its highlight.
    pub(super) hover: Option<Hit>,
    /// A slider of the selected shape is being dragged: its next change belongs to the same
    /// step.
    pub(super) number_drag: bool,
    /// Esc cancelled a press with the button still down: nothing happens until it is let go.
    pub(super) swallow: bool,
    /// The project load this state belongs to (`Core::load_count`).
    pub(super) load: u64,
}

impl ShapeState {
    /// A shape is being dragged.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The graph with the dragged shape where it is now, for the low-resolution cook.
    pub fn live_graph(&self, core: &Core) -> Option<Graph> {
        let d = self.drag.as_ref()?;
        let mut g = core.project.graph.clone();
        g.node_mut(d.node)
            .ok()?
            .params
            .insert(SHAPES_PARAM.into(), ParamValue::Shapes(d.list.clone()));
        Some(g)
    }

    /// The shapes to draw for `node`: with the dragged one where it is now.
    pub fn shown(&self, core: &Core, node: NodeId) -> ShapeList {
        match &self.drag {
            Some(d) if d.node == node => d.list.clone(),
            _ => shapes_of(&core.project.graph, node),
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

    /// The selected shape of `node`, when this state belongs to it and to the open project.
    pub fn selected_of(&self, core: &Core, node: NodeId) -> Option<usize> {
        let n = shapes_of(&core.project.graph, node).len();
        self.selected
            .filter(|i| self.node == Some(node) && self.load == core.load_count && *i < n)
    }

    /// Select shape `i` of node `node` (from the details panel).
    pub(crate) fn select(&mut self, core: &Core, node: NodeId, i: usize) {
        if self.load != core.load_count || self.node != Some(node) {
            self.cancel();
            *self = ShapeState {
                kind: self.kind,
                load: core.load_count,
                node: Some(node),
                ..Default::default()
            };
        }
        self.selected = Some(i);
    }

    /// One frame of input on the viewport's response `resp`, for Shapes `node`.
    pub fn input(
        &mut self,
        core: &mut Core,
        node: NodeId,
        resp: &Response,
        view: &PathView,
    ) -> ShapeOutcome {
        let mut out = ShapeOutcome::default();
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
        self.hover = match (in_view, &self.drag) {
            (Some(p), None) => hit_at(&current, self.selected, view, p),
            _ => None,
        };
        if escape && (self.drag.is_some() || self.press.is_some()) {
            if self.drag.is_some() {
                core.status = "Change cancelled.".into();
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
                hit: hit_at(&current, self.selected, view, pos),
                alt,
                moved: false,
            });
        }
        if down {
            self.hold(core, node, &current, view, pointer, &mut out);
        } else if let Some(press) = self.press.take() {
            self.release(core, node, &current, view, press, &mut out);
        }
        out
    }

    /// Forget what belonged to another project or node, and drop a drag the shapes no longer
    /// fit (an undo mid-drag). Returns the node's shapes as they are now.
    pub(super) fn sync(
        &mut self,
        core: &mut Core,
        node: NodeId,
        out: &mut ShapeOutcome,
    ) -> ShapeList {
        if self.load != core.load_count || self.node != Some(node) {
            out.full_cook |= self.cancel();
            out.ended |= out.full_cook;
            *self = ShapeState {
                kind: self.kind,
                load: core.load_count,
                node: Some(node),
                ..Default::default()
            };
        }
        let current = shapes_of(&core.project.graph, node);
        if self.drag.as_ref().is_some_and(|d| {
            !(std::sync::Arc::ptr_eq(&d.start.0, &current.0) || d.start == current)
        }) {
            out.full_cook |= self.cancel();
            out.ended = true;
            core.status = "Change cancelled: the shapes changed while one was dragged.".into();
        }
        self.selected = self.selected.filter(|i| *i < current.len());
        current
    }

    /// The button is down: a press that moved far enough on a shape or one of its handles
    /// starts dragging it, and a drag follows the pointer, asking for the paced quick cook.
    pub(super) fn hold(
        &mut self,
        core: &mut Core,
        node: NodeId,
        current: &ShapeList,
        view: &PathView,
        pointer: Option<Pos2>,
        out: &mut ShapeOutcome,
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
            && let Some((at, grip)) = press.hit
        {
            if let Some(why) = crate::tool_ui::refusal(core, node) {
                core.status = why.into();
                press.hit = None;
            } else if let Some(s) = current.0.get(at)
                && let Some(from) = pick(view, press.pos).or_else(|| anchor(s, grip))
            {
                let ground = (grip == Grip::Body && s.mode.uses_foot())
                    .then(|| view.surface.as_ref().map(|v| v.field.clone()))
                    .flatten();
                self.drag = Some(Drag {
                    node,
                    start: current.clone(),
                    list: current.clone(),
                    at,
                    grip,
                    from,
                    press_y: press.pos.y,
                    metres_per_px: metres_per_px(s, view),
                    ground,
                });
                self.selected = Some(at);
                self.live_dirty = false;
                self.live.stroke_ended();
            } else {
                press.hit = None;
            }
        }
        if let Some(d) = &mut self.drag {
            if let Some(p) = pointer {
                let moved = dragged(d, view, p);
                if moved != d.list {
                    d.list = moved;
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

    /// The button was let go: finish a drag, or take the press as a click (select a shape,
    /// Alt + click deletes it, a click on the terrain adds one).
    pub(super) fn release(
        &mut self,
        core: &mut Core,
        node: NodeId,
        current: &ShapeList,
        view: &PathView,
        press: Press,
        out: &mut ShapeOutcome,
    ) {
        if let Some(d) = self.drag.take() {
            out.ended = true;
            out.full_cook |= self.live.stroke_ended();
            let label = match d.grip {
                Grip::Body => "Move shape",
                Grip::Length | Grip::Width => "Resize shape",
                Grip::Height => "Change shape height",
                Grip::Turn => "Turn shape",
            };
            // Put back where it began: no step.
            commit(core, node, label, d.list);
            return;
        }
        if press.moved {
            // A drag that held no shape (Alt + drag orbits the view).
            return;
        }
        match (press.alt, press.hit) {
            (true, Some((i, _))) => {
                if commit(core, node, "Delete shape", with_shape_removed(current, i)) {
                    self.selected = match self.selected {
                        Some(s) if s == i => None,
                        Some(s) if s > i => Some(s - 1),
                        s => s,
                    };
                }
            }
            (true, None) => {}
            (false, Some((i, _))) => self.selected = Some(i),
            (false, None) => {
                let Some(s) = view.surface.as_ref() else {
                    return;
                };
                let Some(p) = surface_point(s, view.camera, view.rect, press.pos) else {
                    return;
                };
                let w = world_of(p, view.extent.origin_m);
                let (new, i) = with_shape_added(
                    current,
                    self.kind,
                    w,
                    ground_at(s.field, w),
                    new_shape_size(view.extent),
                );
                if commit(core, node, "Add shape", new) {
                    self.selected = Some(i);
                }
            }
        }
    }
}

/// Delete (the key): delete the active editor's selected shape as one undo step. True when
/// the key was the editor's (a shape is selected, even if its node is locked and refuses);
/// false leaves the key to delete the node, as it does elsewhere.
pub(crate) fn delete_selected_shape(core: &mut Core, state: &mut ShapeState) -> bool {
    let Some(node) = shapes_node(core) else {
        return false;
    };
    let Some(i) = state.selected_of(core, node) else {
        return false;
    };
    if let Some(why) = crate::tool_ui::refusal(core, node) {
        core.status = why.into();
        return true;
    }
    let list = shapes_of(&core.project.graph, node);
    if commit(core, node, "Delete shape", with_shape_removed(&list, i)) {
        state.selected = None;
    }
    true
}

/// Where a drag of `grip` on `s` starts when the press is not on the terrain (a handle drawn
/// over the sky): the handle's own world point, which its maths needs, or `None` for the body,
/// whose move needs the point under the press.
fn anchor(s: &Shape, grip: Grip) -> Option<[f32; 2]> {
    let [a, b] = s.half_axes();
    match grip {
        Grip::Body => None,
        // The turn ring is on the length axis, beyond its end: the same bearing.
        Grip::Length | Grip::Turn => Some(s.world([a, 0.0])),
        Grip::Width => Some(s.world([0.0, b])),
        // The height follows the screen alone.
        Grip::Height => Some(s.pos),
    }
}

/// The world point on the terrain under screen position `pos`.
pub(super) fn pick(view: &PathView, pos: Pos2) -> Option<[f32; 2]> {
    let s = view.surface.as_ref()?;
    surface_point(s, view.camera, view.rect, pos).map(|p| world_of(p, view.extent.origin_m))
}

/// The shapes with drag `d`'s shape where the pointer at `p` takes it.
fn dragged(d: &Drag, view: &PathView, p: Pos2) -> ShapeList {
    let Some(s) = d.start.0.get(d.at) else {
        return d.list.clone();
    };
    let moved = match d.grip {
        Grip::Height => raised(s, (d.press_y - p.y) * d.metres_per_px),
        grip => {
            let Some(to) = pick(view, p) else {
                return d.list.clone();
            };
            match grip {
                Grip::Body => {
                    let cm = |v: f32| (v * 100.0).round() / 100.0;
                    let mut m = *s;
                    if to != d.from {
                        m.pos = [
                            cm(s.pos[0] + to[0] - d.from[0]),
                            cm(s.pos[1] + to[1] - d.from[1]),
                        ];
                    }
                    if let Some(g) = &d.ground {
                        m.foot_m = foot_after_move(g, s, &m);
                    }
                    m
                }
                Grip::Turn => turned(s, d.from, to),
                _ => resized(s, grip, d.from, to),
            }
        }
    };
    with_shape_set(&d.start, d.at, moved)
}

/// Metres of height per point the height handle of `s` moves: the shape's own scale on the
/// screen (its half length over the points it spans), so the handle feels the same at any
/// zoom.
fn metres_per_px(s: &Shape, view: &PathView) -> f32 {
    let a = s.half_axes()[0];
    let px = match (view.screen(s.pos), view.screen(s.world([a, 0.0]))) {
        (Some(c), Some(l)) => c.distance(l),
        _ => 0.0,
    };
    if px > 1.0 {
        a / px
    } else {
        view.extent.size_m[0] / view.rect.width().max(1.0)
    }
}

/// Where each handle of `s` is on the screen: the centre (for the stalk's foot), then length,
/// width, height and turn. `None` when its centre is not on the screen.
pub(crate) fn handles(s: &Shape, view: &PathView) -> Option<(Pos2, Vec<(Grip, Pos2)>)> {
    let [a, b] = s.half_axes();
    let c = view.screen(s.pos)?;
    let mut out = vec![];
    let len = view.screen(s.world([a, 0.0]));
    if let Some(l) = len {
        out.push((Grip::Length, l));
    }
    if let Some(w) = view.screen(s.world([0.0, b])) {
        out.push((Grip::Width, w));
    }
    out.push((Grip::Height, c - egui::vec2(0.0, STALK_PX)));
    if let Some(l) = len {
        let d = l - c;
        if d.length() > 1.0 {
            out.push((Grip::Turn, l + d.normalized() * TURN_PX));
        }
    }
    Some((c, out))
}

/// The shape and grip under screen position `pos`: a handle of the selected shape first, else
/// the last shape (the one laid on top) whose footprint is under it.
pub(super) fn hit_at(
    list: &ShapeList,
    selected: Option<usize>,
    view: &PathView,
    pos: Pos2,
) -> Option<Hit> {
    if let Some(i) = selected
        && let Some(s) = list.0.get(i)
        && let Some((_, hs)) = handles(s, view)
    {
        let best = hs
            .into_iter()
            .map(|(g, p)| (p.distance(pos), g))
            .filter(|(d, _)| *d <= HANDLE_PX)
            .min_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((_, g)) = best {
            return Some((i, g));
        }
    }
    let w = pick(view, pos)?;
    list.iter()
        .enumerate()
        .rev()
        .find(|(_, s)| s.contains(w))
        .map(|(i, _)| (i, Grip::Body))
}
