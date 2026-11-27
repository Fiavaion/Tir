//! Choosing a tool, adding what it needs, and the brush size keys' effect.

use super::*;

pub(super) fn nodes_of<'a>(core: &'a Core, type_id: &'a str) -> impl Iterator<Item = NodeId> + 'a {
    core.project
        .graph
        .nodes
        .values()
        .filter(move |n| n.type_id == type_id)
        .map(|n| n.id)
}

pub(super) fn is_type(core: &Core, id: Option<NodeId>, type_id: &str) -> bool {
    id.and_then(|id| core.project.graph.nodes.get(&id))
        .is_some_and(|n| n.type_id == type_id)
}

/// How the status line names node `id`: a Paint Mask by its layer name when it has one.
pub(crate) fn node_name(core: &Core, id: NodeId) -> String {
    let Some(n) = core.project.graph.nodes.get(&id) else {
        return String::new();
    };
    let layer = n.params.get("name").map_or("", ParamValue::as_str).trim();
    if n.type_id == PAINT_MASK && !layer.is_empty() {
        return layer.to_string();
    }
    let label = core
        .registry
        .schema(&n.type_id)
        .map_or(n.type_id.as_str(), |s| s.label.as_str());
    format!("{label} {}", id.0)
}

/// Choose `tool` (from its button or its key).
pub(crate) fn choose(
    core: &mut Core,
    paint: &mut PaintState,
    sculpt: &mut SculptState,
    state: &mut PaletteState,
    tool: Tool,
) {
    // The brush tools also work in any mode while a Paint Mask's brush is in use.
    let brush_in_use = tool.stroke_mode().is_some() && paint_ui::brush_node(core).is_some();
    if !shown(core) && !brush_in_use {
        return;
    }
    state.offer = None;
    let (type_id, last) = match tool {
        Tool::Select => {
            if [PAINT_MASK, PATH, SHAPES, SCULPT]
                .into_iter()
                .any(|t| is_type(core, core.selected, t))
            {
                core.tool_put_away = core.selected;
            }
            return;
        }
        // Offered only while a Shapes node is selected: it brings that node's editor back.
        Tool::Shapes => {
            if is_type(core, core.selected, SHAPES) {
                core.tool_put_away = None;
            }
            return;
        }
        // Offered only while a Sculpt node is selected: it sets that node's brush and brings
        // its editor back.
        Tool::Sculpt(t) => {
            if is_type(core, core.selected, SCULPT) {
                sculpt.brush.tool = t;
                core.tool_put_away = None;
            }
            return;
        }
        Tool::Path => (PATH, state.last_path),
        _ => (PAINT_MASK, state.last_paint),
    };
    if let Some(m) = tool.stroke_mode() {
        paint.tool = m;
    }
    if is_type(core, core.selected, type_id) {
        core.tool_put_away = None;
        return;
    }
    let target = last
        .filter(|n| is_type(core, Some(*n), type_id))
        .or_else(|| nodes_of(core, type_id).next());
    match target {
        Some(n) => {
            core.selected = Some(n);
            core.tool_put_away = None;
            let several = nodes_of(core, type_id).nth(1).is_some();
            core.status = format!(
                "Selected {}.{}",
                node_name(core, n),
                if several {
                    " To use another, click it in the Outliner or on the canvas."
                } else {
                    ""
                }
            );
        }
        None => {
            state.offer = Some(match tool.stroke_mode() {
                Some(m) => Offer::PaintMask(m),
                None => Offer::Path,
            });
            core.status = if type_id == PATH {
                NO_PATH
            } else {
                NO_PAINT_MASK
            }
            .into();
        }
    }
}

/// Add the node the palette offers, as one undo step, select it, and use its tool.
pub(crate) fn add_offered(core: &mut Core, paint: &mut PaintState, state: &mut PaletteState) {
    let Some(offer) = state.offer.take() else {
        return;
    };
    let pos = crate::drop_image::beside_graph(&core.project.graph);
    let (type_id, done) = match offer {
        Offer::PaintMask(m) => {
            paint.tool = m;
            (
                PAINT_MASK,
                "Added a Paint Mask. Drag on the terrain to paint it, then wire its Mask output into a Mask pin to use it.",
            )
        }
        Offer::Path => (
            PATH,
            "Added a Path. Click the terrain to place its points, then wire its Height or Mask output into the graph.",
        ),
    };
    let before = core.revision;
    if core.add_node(type_id, pos).is_some() && core.revision != before {
        core.tool_put_away = None;
        core.status = done.into();
    }
}

/// Make the active brush larger or smaller by one step. The brush is not in the graph, so this
/// is no undo step; a real change to the Paint Mask brush is unsaved until the project is
/// saved, and a step past the end changes nothing.
pub(crate) fn step_radius(core: &mut Core, sculpt: &mut SculptState, bigger: bool) {
    if let Some(n) = sculpt_ui::sculpt_node(core) {
        step_sculpt_radius(core, sculpt, n, bigger);
        return;
    }
    let Some(n) = paint_ui::brush_node(core) else {
        core.status = SIZE_NEEDS_BRUSH.into();
        return;
    };
    if core.project.graph.is_locked(n) {
        core.status = locked_message(core.mode).into();
        return;
    }
    let mut b = paint_ui::brush_settings(core, n);
    let max = paint_ui::SLIDER_MAX_RADIUS_M;
    // A brush already past the keys' range (set before the range was narrowed) stays as it
    // is: `]` must never make it smaller.
    if bigger && b.radius_m >= max {
        core.status = format!("The brush is at its largest, {:.0} m.", b.radius_m);
        return;
    }
    // Whole metres, rounded away from where it was so a small brush still changes.
    let r = if bigger {
        (b.radius_m * RADIUS_STEP).ceil()
    } else {
        (b.radius_m / RADIUS_STEP).floor()
    };
    let r = r.clamp(tir_core::strokes::MIN_RADIUS_M, max);
    if r == b.radius_m {
        core.status = if bigger {
            format!("The brush is at its largest, {r:.0} m.")
        } else {
            format!("The brush is at its smallest, {r:.0} m.")
        };
        return;
    }
    b.radius_m = r;
    paint_ui::set_brush_settings(core, n, b);
    core.status = format!("Brush radius {r:.0} m.");
}

/// `[` or `]` on the Sculpt brush: one step, in whole metres, within its limits.
fn step_sculpt_radius(core: &mut Core, sculpt: &mut SculptState, n: NodeId, bigger: bool) {
    use tir_core::sculpt::{MAX_RADIUS_M, MIN_RADIUS_M};
    if let Some(why) = crate::tool_ui::refusal(core, n) {
        core.status = why.into();
        return;
    }
    let old = sculpt.brush.radius_m;
    let r = if bigger {
        (old * RADIUS_STEP).ceil()
    } else {
        (old / RADIUS_STEP).floor()
    }
    .clamp(MIN_RADIUS_M, MAX_RADIUS_M);
    if r == old {
        let end = if bigger { "largest" } else { "smallest" };
        core.status = format!("The brush is at its {end}, {r:.0} m.");
        return;
    }
    sculpt.brush.radius_m = r;
    core.status = format!("Brush radius {r:.0} m.");
}
