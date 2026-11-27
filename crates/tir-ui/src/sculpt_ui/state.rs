//! The editor's state and its pointer input: begin, extend and finish a stroke.

use super::*;

/// What one frame of sculpting asks of the app (the Path editor's outcome: quick cook, full
/// cook, a stroke ended).
pub(crate) type SculptOutcome = crate::path_ui::PathOutcome;

/// A stroke being drawn.
pub(super) struct Session {
    pub(super) node: NodeId,
    /// The node's strokes when this one began.
    pub(super) start: SculptList,
    pub(super) stroke: SculptStroke,
    pub(super) input: StrokeInput,
}

pub(crate) struct SculptState {
    /// The brush a stroke is drawn with: the tool chosen in the toolbar or the palette and its
    /// settings (no points).
    pub brush: SculptStroke,
    pub(super) session: Option<Session>,
    pub(super) live: LiveCooks,
    /// The stroke changed since the last quick cook was sent.
    pub(super) live_dirty: bool,
    /// The brush centre on the surface (viewport frame) under the pointer.
    pub hover: Option<Vec3>,
    /// Esc cancelled a stroke with the button still down: nothing starts until it is let go.
    pub(super) swallow: bool,
    /// The project load this state belongs to (`Core::load_count`).
    pub(super) load: u64,
}

impl Default for SculptState {
    fn default() -> Self {
        SculptState {
            brush: SculptStroke::new(SculptTool::Raise),
            session: None,
            live: LiveCooks::default(),
            live_dirty: false,
            hover: None,
            swallow: false,
            load: 0,
        }
    }
}

/// Esc with no stroke under way.
pub(crate) const STOPPED_SCULPTING: &str =
    "Stopped sculpting. Choose a sculpt tool in the tool strip to carry on.";

/// A Push let go where it was pressed.
pub(crate) const PUSH_NEEDS_A_DRAG: &str =
    "Push carries the ground along as you drag: a press that does not move pushes nothing.";

/// The Ctrl key of "hold Ctrl to swap Raise and Lower": Ctrl, or ⌘ on a Mac.
pub(super) fn ctrl_held(m: egui::Modifiers) -> bool {
    m.ctrl || m.command
}

impl SculptState {
    /// A stroke is being drawn.
    pub fn painting(&self) -> bool {
        self.session.is_some()
    }

    /// The brush a stroke started now would use, with Ctrl and Shift as held.
    pub fn brush_now(&self, ctrl: bool, shift: bool) -> SculptStroke {
        SculptStroke {
            tool: tool_with(self.brush.tool, ctrl, shift),
            points: vec![],
            ..self.brush.clone()
        }
    }

    /// The graph with the stroke so far added, for the low-resolution cook.
    pub fn live_graph(&self, core: &Core) -> Option<Graph> {
        let s = self.session.as_ref()?;
        let mut g = core.project.graph.clone();
        g.node_mut(s.node).ok()?.params.insert(
            SCULPT_PARAM.into(),
            ParamValue::Sculpt(s.start.with(s.stroke.clone())),
        );
        Some(g)
    }

    /// Stop the stroke being drawn, if any, without adding it. True when a quick cook was sent
    /// for it, so the full cook must follow.
    pub fn cancel(&mut self) -> bool {
        self.session = None;
        self.live.stroke_ended()
    }

    /// A quick cook's result came back: the next may be sent.
    pub fn live_cook_returned(&mut self) {
        self.live.returned();
    }

    /// One frame of input on the viewport's response `resp`, for Sculpt `node`.
    pub fn input(
        &mut self,
        core: &mut Core,
        node: NodeId,
        resp: &Response,
        view: &PathView,
    ) -> SculptOutcome {
        let mut out = SculptOutcome::default();
        self.sync_with(core, node, &mut out);
        let (pointer, down, m, escape, press) = resp.ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
                i.modifiers,
                i.key_pressed(egui::Key::Escape),
                i.pointer.press_origin(),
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
            self.swallow = down;
            return out;
        }
        // Esc with no stroke under way puts the editor away (a sculpt tool brings it back).
        if escape && !self.swallow && !resp.ctx.text_edit_focused() {
            core.tool_put_away = Some(node);
            core.status = STOPPED_SCULPTING.into();
            return out;
        }
        // After Esc, the press that was cancelled sculpts nothing more.
        if self.swallow {
            self.swallow = down;
            return out;
        }
        // Start on a press on the terrain (Alt + drag orbits instead), not on the tool panel.
        if self.session.is_none()
            && resp.is_pointer_button_down_on()
            && down
            && !m.alt
            && !press.is_some_and(|p| crate::tool_ui::on_panel(&resp.ctx, p))
        {
            self.begin(core, node, view, press, ctrl_held(m), m.shift);
        }
        if self.session.is_none() {
            return out;
        }
        if down {
            self.extend(view, &mut out);
        } else {
            self.finish(core, &mut out);
        }
        out
    }

    /// Forget what belonged to another project (the brush stays), and drop a stroke that no
    /// longer fits what it was drawn over (another node chosen, or an undo mid-stroke).
    fn sync_with(&mut self, core: &mut Core, node: NodeId, out: &mut SculptOutcome) {
        if self.load != core.load_count {
            out.full_cook = self.cancel();
            out.ended = out.full_cook;
            *self = SculptState {
                brush: self.brush.clone(),
                load: core.load_count,
                ..Default::default()
            };
        }
        let current = sculpts_of(&core.project.graph, node);
        if self.session.as_ref().is_some_and(|s| {
            s.node != node
                || !(std::sync::Arc::ptr_eq(&s.start.0, &current.0) || s.start == current)
        }) {
            out.full_cook |= self.cancel();
            core.status = "Stroke cancelled: the strokes changed while it was drawn.".into();
            out.ended = true;
        }
    }

    /// A press on the terrain: start a stroke there with the brush, unless the node refuses.
    fn begin(
        &mut self,
        core: &mut Core,
        node: NodeId,
        view: &PathView,
        press: Option<Pos2>,
        ctrl: bool,
        shift: bool,
    ) {
        let (Some(surface), Some(p)) = (&view.surface, press) else {
            return;
        };
        let Some(at) = surface_point(surface, view.camera, view.rect, p) else {
            return;
        };
        if let Some(why) = crate::tool_ui::refusal(core, node) {
            core.status = why.into();
            return;
        }
        let mut stroke = self.brush_now(ctrl, shift);
        if stroke.tool == SculptTool::Flatten {
            // The cooked ground under the press, in metres (not as drawn, exaggerated).
            let f = surface.field;
            let ground = f.sample(
                at.x / f.extent.size_m[0] * f.w as f32,
                at.z / f.extent.size_m[1] * f.h as f32,
            );
            stroke.level_m =
                ground.clamp(tir_core::sculpt::MIN_LEVEL_M, tir_core::sculpt::MAX_LEVEL_M);
        }
        let w = world_of(at, view.extent.origin_m);
        stroke.points.push(w);
        let mut input = StrokeInput::default();
        input.accept(w, 0.0);
        // A dab shows at once; a Push shows only once it has moved.
        self.live_dirty = stroke.tool != SculptTool::Push;
        self.live.stroke_ended();
        self.session = Some(Session {
            node,
            start: sculpts_of(&core.project.graph, node),
            stroke,
            input,
        });
    }

    /// The button is still down: add the pointer's point, and ask for the paced quick cook.
    fn extend(&mut self, view: &PathView, out: &mut SculptOutcome) {
        if let (Some(p), Some(s)) = (self.hover, &mut self.session) {
            let w = world_of(p, view.extent.origin_m);
            // Push takes every point the pointer passes (the node resamples them); the others
            // take one every tenth of the radius, which their coverage needs no more than.
            let spacing = match s.stroke.tool {
                SculptTool::Push => f32::MIN_POSITIVE,
                _ => (s.stroke.radius_m * 0.1).max(1.0),
            };
            if s.input.accept(w, spacing) {
                s.stroke.points.push(w);
                self.live_dirty = true;
            }
        }
        if self.live.ready(view.now, self.live_dirty) {
            self.live_dirty = false;
            self.live.sent(view.now);
            out.live_cook = true;
        }
    }

    /// Let go: the stroke becomes one undo step, unless it changes nothing.
    fn finish(&mut self, core: &mut Core, out: &mut SculptOutcome) {
        out.ended = true;
        out.full_cook = self.live.stroke_ended();
        let Some(s) = self.session.take() else {
            return;
        };
        let t = s.stroke.tool;
        let idle = if t.uses_amount() {
            s.stroke.amount_m <= 0.0
        } else {
            s.stroke.strength <= 0.0
        };
        if idle {
            core.status = if t.uses_amount() {
                "The brush's amount is 0, so nothing was sculpted."
            } else {
                "The brush's strength is 0, so nothing was sculpted."
            }
            .into();
            return;
        }
        if t == SculptTool::Push && s.stroke.points.len() < 2 {
            core.status = PUSH_NEEDS_A_DRAG.into();
            return;
        }
        let new = s.start.with(s.stroke);
        core.apply(Action::SetParam {
            node: s.node,
            name: SCULPT_PARAM.into(),
            old: Some(ParamValue::Sculpt(s.start)),
            new: ParamValue::Sculpt(new),
        });
    }
}
