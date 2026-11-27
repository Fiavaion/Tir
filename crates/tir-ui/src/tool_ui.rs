//! What the viewport's editing tools share (the Paint Mask brush, the Path, Shapes and Sculpt editors): turning
//! the pointer into points on the terrain and back, pacing the quick low-resolution cooks
//! while something is dragged, and the panel they draw their tools in.

use crate::{Core, Mode};
use egui::{Pos2, Rect};
use tir_core::NodeId;
use tir_viewport::{Camera, Surface, glam::Vec3};

/// The one wording of "this needs Advanced mode": `needs_advanced!("change groups")` is
/// "Switch to Advanced mode (View > Mode) to change groups." (a `&'static str`).
macro_rules! needs_advanced {
    ($what:literal) => {
        concat!("Switch to Advanced mode (View > Mode) to ", $what, ".")
    };
}
pub(crate) use needs_advanced;

/// The viewport tools (brush, Path editor, tool palette, their keys) are Advanced; in the other
/// modes the nodes can still be added and wired.
pub(crate) fn tools_allowed(mode: Mode) -> bool {
    mode.advanced()
}

/// Why a tool cannot change node `node` right now: it is locked or frozen. The brush and the
/// Path editor both ask this before a stroke or a drag starts and when they draw their controls.
pub(crate) fn refusal(core: &Core, node: NodeId) -> Option<&'static str> {
    if core.project.graph.is_locked(node) {
        Some(crate::locked_message(core.mode))
    } else if core
        .project
        .graph
        .nodes
        .get(&node)
        .is_some_and(|n| n.frozen)
    {
        Some(crate::FROZEN)
    } else {
        None
    }
}

/// The point on the surface under screen position `pos` in the viewport `rect`, in the
/// viewport's frame (x, z across the extent from 0; y up).
pub(crate) fn surface_point(
    surface: &Surface,
    camera: &Camera,
    rect: Rect,
    pos: Pos2,
) -> Option<Vec3> {
    let nx = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
    let ny = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
    surface.pick(camera, [nx, ny], rect.width() / rect.height().max(1.0))
}

/// Where a viewport point is on the screen, if it is in front of the camera.
pub(crate) fn screen_point(camera: &Camera, rect: Rect, p: Vec3) -> Option<Pos2> {
    let [nx, ny] = camera.project(p, rect.width() / rect.height().max(1.0))?;
    Some(egui::pos2(
        rect.left() + (nx + 1.0) * 0.5 * rect.width(),
        rect.top() + (1.0 - ny) * 0.5 * rect.height(),
    ))
}

/// World metres of a viewport point on a map whose corner is at `origin`, to the centimetre
/// (so a saved point reads cleanly and loads back to the same numbers).
pub(crate) fn world_of(p: Vec3, origin: [f32; 2]) -> [f32; 2] {
    let cm = |v: f32| (v * 100.0).round() / 100.0;
    [cm(origin[0] + p.x), cm(origin[1] + p.z)]
}

/// Where world point `w` is on the screen, drawn on `surface` (a map whose corner is at
/// `origin`), if it is in front of the camera.
pub(crate) fn screen_of_world(
    surface: &Surface,
    camera: &Camera,
    rect: Rect,
    origin: [f32; 2],
    w: [f32; 2],
) -> Option<Pos2> {
    let (x, z) = (w[0] - origin[0], w[1] - origin[1]);
    screen_point(camera, rect, Vec3::new(x, surface.height_at(x, z), z))
}

/// Thins a dragged pointer into the points of a polyline: a new point only once the pointer
/// has moved `spacing` metres from the last one.
#[derive(Default)]
pub(crate) struct StrokeInput {
    last: Option<[f32; 2]>,
}

impl StrokeInput {
    /// Forget the last point: the next one is taken wherever it is (a new polyline).
    pub fn reset(&mut self) {
        self.last = None;
    }

    pub fn accept(&mut self, p: [f32; 2], spacing: f32) -> bool {
        let far = self
            .last
            .is_none_or(|l| (p[0] - l[0]).hypot(p[1] - l[1]) >= spacing);
        if far {
            self.last = Some(p);
        }
        far
    }
}

/// The low-resolution terrain cook while a tool drags is sent at most this often, seconds.
pub(crate) const LIVE_COOK_EVERY: f64 = 0.12;
/// A quick cook not back after this long was dropped by the worker (a newer request cancels
/// the one running): another may be sent.
pub(crate) const LIVE_COOK_LOST_AFTER: f64 = 2.0;

/// When to send the quick low-resolution cook while a stroke is painted or a point dragged.
/// Never while one is still out: the worker cancels a running cook for a newer one, so on a
/// heavy graph sending on a timer would cancel every cook before it finished and none would
/// ever show. Waiting for each to come back keeps them as frequent as the graph allows.
#[derive(Clone, Debug)]
pub(crate) struct LiveCooks {
    last_sent: f64,
    /// When the quick cook still out was sent.
    in_flight_since: Option<f64>,
    /// A quick cook was sent for the edit under way.
    sent_this_stroke: bool,
}

impl Default for LiveCooks {
    fn default() -> Self {
        LiveCooks {
            last_sent: f64::NEG_INFINITY,
            in_flight_since: None,
            sent_this_stroke: false,
        }
    }
}

impl LiveCooks {
    /// Send one now (at `now`, seconds), given whether anything changed since the last one.
    pub fn ready(&self, now: f64, changed: bool) -> bool {
        changed
            && now - self.last_sent >= LIVE_COOK_EVERY
            && self
                .in_flight_since
                .is_none_or(|t| now - t >= LIVE_COOK_LOST_AFTER)
    }

    pub fn sent(&mut self, now: f64) {
        self.last_sent = now;
        self.in_flight_since = Some(now);
        self.sent_this_stroke = true;
    }

    /// A quick cook's result came back.
    pub fn returned(&mut self) {
        self.in_flight_since = None;
    }

    #[cfg(test)]
    pub fn in_flight(&self) -> bool {
        self.in_flight_since.is_some()
    }

    /// The edit ended: true when a quick cook was sent for it, so the full cook must follow.
    pub fn stroke_ended(&mut self) -> bool {
        self.in_flight_since = None;
        std::mem::take(&mut self.sent_this_stroke)
    }
}

/// Whether to show a cook result for revision `rev` (a quick cook when `live`) when the app
/// has shown revision `cooked_rev`. A quick low-resolution look is shown only while the edit
/// it was sent for is under way (`editing`); one arriving after the edit ended would otherwise
/// stay on screen as if it were the finished cook.
pub(crate) fn show_cook_result(rev: u64, cooked_rev: u64, live: bool, editing: bool) -> bool {
    rev >= cooked_rev && (!live || editing)
}

/// The panels drawn over the viewport, whose presses never reach the terrain: the selected
/// tool's settings (at the left) and the tool palette (at the right).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Panel {
    Tool,
    Palette,
}

impl Panel {
    const ALL: [Panel; 2] = [Panel::Tool, Panel::Palette];

    /// Where the panel was drawn, and in which pass, kept in egui's memory.
    fn id(self) -> egui::Id {
        egui::Id::new(("tir-tool-panel", self as u8))
    }
}

/// True when screen position `pos` is on a panel over the viewport drawn this pass or the
/// last: a press there (on a label, the swatch or the panel's background) is not a press on
/// the terrain.
pub(crate) fn on_panel(ctx: &egui::Context, pos: Pos2) -> bool {
    let now = ctx.cumulative_pass_nr();
    Panel::ALL.iter().any(|p| {
        ctx.data(|d| d.get_temp::<(u64, Rect)>(p.id()))
            .is_some_and(|(pass, r)| pass + 1 >= now && r.contains(pos))
    })
}

/// Where `panel` was last drawn (for tests that press on it).
#[cfg(test)]
pub(crate) fn drawn_rect(ctx: &egui::Context, panel: Panel) -> Option<Rect> {
    ctx.data(|d| d.get_temp::<(u64, Rect)>(panel.id()))
        .map(|(_, r)| r)
}

/// Where the tool panel was last drawn (for tests that press on it).
#[cfg(test)]
pub(crate) fn panel_rect(ctx: &egui::Context) -> Option<Rect> {
    drawn_rect(ctx, Panel::Tool)
}

/// The selected tool's panel over the viewport (see [`overlay`]).
pub(crate) fn overlay_panel(ui: &mut egui::Ui, rect: Rect, add: impl FnOnce(&mut egui::Ui)) {
    overlay(ui, rect, Panel::Tool, add);
}

/// A panel over the viewport, below its own toolbar, with dark widgets whatever the theme: the
/// tool panel at the left, the palette at the right. Where it is drawn is remembered (see
/// [`on_panel`]), so pressing on it never reaches the terrain under it.
pub(crate) fn overlay(
    ui: &mut egui::Ui,
    rect: Rect,
    panel: Panel,
    add: impl FnOnce(&mut egui::Ui),
) {
    let area = Rect::from_min_max(
        rect.left_top() + egui::vec2(8.0, 48.0),
        rect.right_bottom() - egui::vec2(8.0, 40.0),
    );
    let align = match panel {
        Panel::Tool => egui::Align::Min,
        Panel::Palette => egui::Align::Max,
    };
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(egui::Layout::top_down(align)),
    );
    child.style_mut().visuals = egui::Visuals::dark();
    let shown = egui::Frame::new()
        .fill(crate::viewport::OVERLAY_FILL)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(&mut child, add)
        .response
        .rect;
    let ctx = ui.ctx();
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(panel.id(), (pass, shown)));
}

/// A cook result has arrived (revision `rev`, a quick cook when `live`; the app has shown
/// revision `cooked_rev`): note a quick cook's return to every tool, and say whether to show
/// it. A quick look is shown only while a stroke is painted or sculpted, a point or a shape
/// dragged.
pub(crate) fn take_cook_result(
    paint: &mut crate::paint_ui::PaintState,
    paths: &mut crate::path_ui::PathState,
    shapes: &mut crate::shapes_ui::ShapeState,
    sculpt: &mut crate::sculpt_ui::SculptState,
    rev: u64,
    cooked_rev: u64,
    live: bool,
) -> bool {
    if live {
        paint.live_cook_returned();
        paths.live_cook_returned();
        shapes.live_cook_returned();
        sculpt.live_cook_returned();
    }
    let editing = paint.painting() || paths.dragging() || shapes.dragging() || sculpt.painting();
    show_cook_result(rev, cooked_rev, live, editing)
}

/// Stop the tools whose node is no longer the selected one (`brush`, `path`, `shape` and
/// `sculpt` say which are active). True when a quick cook was sent for what was stopped, so
/// the full cook must follow.
pub(crate) fn stop_unselected(
    paint: &mut crate::paint_ui::PaintState,
    paths: &mut crate::path_ui::PathState,
    shapes: &mut crate::shapes_ui::ShapeState,
    sculpts: &mut crate::sculpt_ui::SculptState,
    [brush, path, shape, sculpt]: [bool; 4],
) -> bool {
    let a = !brush && paint.cancel();
    let b = !path && paths.cancel();
    let c = !shape && shapes.cancel();
    let d = !sculpt && sculpts.cancel();
    a || b || c || d
}

/// An sRGB colour from 0..1 channels.
pub(crate) fn colour32(c: [f32; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(
        (c[0] * 255.0) as u8,
        (c[1] * 255.0) as u8,
        (c[2] * 255.0) as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_cooks_wait_for_the_one_out_so_a_slow_graph_still_shows_them() {
        // A continuous 3 s drag at 60 frames a second, changing every frame, against a worker
        // whose quick cook takes 250 ms and is lost if another request arrives first.
        let mut live = LiveCooks::default();
        let (mut sent, mut landed, mut lost) = (0, 0, 0);
        let mut running: Option<f64> = None;
        for frame in 0..180 {
            let now = frame as f64 / 60.0;
            if running.is_some_and(|t| now - t >= 0.25) {
                running = None;
                live.returned();
                landed += 1;
            }
            if live.ready(now, true) {
                if running.is_some() {
                    lost += 1;
                }
                running = Some(now);
                live.sent(now);
                sent += 1;
            }
        }
        assert_eq!(lost, 0, "never cancels its own quick cook");
        assert!(landed >= 10, "{landed} of {sent} quick looks shown");
        // A fast graph is held to the floor; nothing is sent without a change.
        let mut fast = LiveCooks::default();
        assert!(!fast.ready(0.0, false));
        fast.sent(0.0);
        fast.returned();
        assert!(!fast.ready(LIVE_COOK_EVERY * 0.5, true));
        assert!(fast.ready(LIVE_COOK_EVERY, true));
        // A quick cook that never comes back (cancelled by another request) does not stop
        // the next for long.
        let mut stuck = LiveCooks::default();
        stuck.sent(0.0);
        assert!(stuck.in_flight());
        assert!(!stuck.ready(1.0, true));
        assert!(stuck.ready(LIVE_COOK_LOST_AFTER, true));
        // The edit's end forgets it, and says the full cook is owed.
        assert!(stuck.stroke_ended());
        assert!(!stuck.in_flight() && !stuck.stroke_ended());
    }

    #[test]
    fn a_quick_cook_is_shown_only_while_its_edit_is_under_way() {
        for (rev, cooked, live, editing, show) in [
            (5, 5, true, true, true),
            (5, 5, true, false, false),
            (5, 5, false, false, true),
            (5, 5, false, true, true),
            (4, 5, true, true, false),
            (4, 5, false, false, false),
            (6, 5, false, false, true),
        ] {
            assert_eq!(
                show_cook_result(rev, cooked, live, editing),
                show,
                "rev {rev} over {cooked}, live {live}, editing {editing}"
            );
        }
    }

    #[test]
    fn the_input_thins_points_by_distance() {
        let mut i = StrokeInput::default();
        assert!(i.accept([0.0, 0.0], 10.0));
        assert!(!i.accept([5.0, 5.0], 10.0));
        assert!(i.accept([8.0, 8.0], 10.0));
        assert!(!i.accept([8.0, 17.0], 10.0));
        assert_eq!(
            world_of(Vec3::new(1.234_567, 0.0, 2.0), [100.0, 0.0]),
            [101.23, 2.0]
        );
    }
}
