//! The brush's state and its pointer input: begin, extend and finish a stroke.

use super::*;

/// A stroke being painted.
pub(super) struct Session {
    pub(super) node: NodeId,
    /// The node's strokes when this one began.
    pub(super) start: StrokeList,
    pub(super) paint: StrokeSession,
    pub(super) input: StrokeInput,
    pub(super) spacing: f32,
}

/// The mask a node's strokes make at the preview size, kept so each stroke starts from it
/// without cooking again.
pub(super) struct Committed {
    pub(super) node: NodeId,
    pub(super) strokes: StrokeList,
    pub(super) field: Arc<Field>,
}

impl Committed {
    pub(super) fn matches(
        &self,
        node: NodeId,
        strokes: &StrokeList,
        w: u32,
        extent: Extent,
    ) -> bool {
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
    pub(super) session: Option<Session>,
    pub(super) committed: Option<Committed>,
    /// The mask changed since the last quick cook was sent.
    pub(super) live_dirty: bool,
    pub(super) live: LiveCooks,
    /// The brush centre on the surface (viewport frame) under the pointer.
    pub hover: Option<Vec3>,
    /// Esc cancelled a stroke with the button still down: nothing starts until it is let go.
    pub(super) swallow: bool,
    /// The project load this state belongs to (`Core::load_count`).
    pub(super) load: u64,
    /// The layer whose toolbar Clear was pressed once: it asks before wiping that layer, and
    /// only on that layer's toolbar.
    pub confirm_clear: Option<NodeId>,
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
            confirm_clear: None,
        }
    }
}

impl PaintState {
    pub fn painting(&self) -> bool {
        self.session.is_some()
    }

    /// The tool a stroke started now would use: holding Shift turns Paint into Erase.
    pub fn tool_now(&self, shift: bool) -> StrokeMode {
        if shift && self.tool == StrokeMode::Paint {
            StrokeMode::Erase
        } else {
            self.tool
        }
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
        // Over a wired Base the mask also changes with what comes in, so a current cook that
        // is not the kept mask replaces it (between strokes).
        let base_changed = |c: &Committed| {
            self.session.is_none()
                && has_base(&core.project.graph, node)
                && cooked.as_ref().is_some_and(|f| {
                    f.w == res && f.h == res && f.extent == extent && !Arc::ptr_eq(f, &c.field)
                })
        };
        if self
            .committed
            .as_ref()
            .is_some_and(|c| c.matches(node, &strokes, res, extent) && !base_changed(c))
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
    /// black for a node with no strokes and nothing wired into Base. `None` while it is still
    /// cooking (after an undo, say): rasterising every stroke here would hold up the UI thread.
    pub(super) fn base(
        &mut self,
        core: &Core,
        node: NodeId,
        view: &BrushView,
    ) -> Option<Arc<Field>> {
        self.sync(core, node, view.res, view.extent, view.cooked.clone());
        if let Some(c) = &self.committed {
            return Some(c.field.clone());
        }
        let strokes = strokes_of(&core.project.graph, node);
        if !strokes.is_empty() || has_base(&core.project.graph, node) {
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
        self.sync_with(core, node, &mut out);
        let (pointer, primary_down, alt, shift, escape) = resp.ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.primary_down(),
                i.modifiers.alt,
                i.modifiers.shift,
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
        // Esc with no stroke under way puts the brush away (choose Paint again to carry on).
        if escape && !self.swallow && !resp.ctx.text_edit_focused() {
            core.tool_put_away = Some(node);
            self.confirm_clear = None;
            core.status = STOPPED_PAINTING.into();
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
            self.begin(core, node, view, press, shift, &mut out);
        }
        if self.session.is_none() {
            return out;
        }
        if primary_down {
            self.extend(view, &mut out);
        } else {
            self.finish(core, &mut out);
        }
        out
    }

    /// Forget what belonged to another project, and drop a stroke that no longer fits what it
    /// was painted over (another node chosen, or an undo mid-stroke).
    pub(super) fn sync_with(&mut self, core: &mut Core, node: NodeId, out: &mut BrushOutcome) {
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
        let current = strokes_of(&core.project.graph, node);
        if self.session.as_ref().is_some_and(|s| {
            s.node != node || !(Arc::ptr_eq(&s.start.0, &current.0) || s.start == current)
        }) {
            out.full_cook |= self.cancel();
            core.status = "Stroke cancelled: the mask changed while it was painted.".into();
            out.ended = true;
        }
    }

    /// A press on the terrain: start a stroke there, unless the node refuses or its mask is
    /// still cooking.
    pub(super) fn begin(
        &mut self,
        core: &mut Core,
        node: NodeId,
        view: &BrushView,
        press: Option<Pos2>,
        shift: bool,
        out: &mut BrushOutcome,
    ) {
        let start = match (&view.surface, press) {
            (Some(s), Some(p)) => surface_point(s, view.camera, view.rect, p),
            _ => None,
        };
        if start.is_none() {
            return;
        }
        if let Some(why) = crate::tool_ui::refusal(core, node) {
            core.status = why.into();
            return;
        }
        let brush = brush_of(core, node, self.tool_now(shift));
        let Some(base) = self.base(core, node, view) else {
            core.status = MASK_COOKING.into();
            return;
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

    /// The button is still down: add the pointer's point, and ask for the paced quick cook.
    pub(super) fn extend(&mut self, view: &BrushView, out: &mut BrushOutcome) {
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
    }

    /// Let go: the stroke becomes one undo step, unless it changed nothing.
    pub(super) fn finish(&mut self, core: &mut Core, out: &mut BrushOutcome) {
        out.ended = true;
        out.full_cook = self.live.stroke_ended();
        let Some(s) = self.session.take() else {
            return;
        };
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
            return;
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
    }

    /// Add the pointer's surface point to the stroke when it has moved far enough. Returns the
    /// pixels that changed; only a change asks for a quick cook.
    pub(super) fn add_point(&mut self, p: Option<Vec3>, view: &BrushView) -> Option<[u32; 4]> {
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
