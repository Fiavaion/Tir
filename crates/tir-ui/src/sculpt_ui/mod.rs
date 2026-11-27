//! The Sculpt editor in the viewport (Phase E): raise, lower, smooth, flatten and push the
//! ground by hand with a brush.
//!
//! With a Sculpt node selected (Advanced mode, outside Replay) pressing on the terrain starts
//! a stroke with the toolbar's brush, dragging draws it, and letting go adds it to the node as
//! one undo step. Holding Ctrl (⌘ on a Mac) swaps Raise and Lower for that stroke, and Shift
//! makes it Smooth. Flatten levels to the ground under the press. Push carries the ground
//! along the drag, so a press that never moves pushes nothing.
//!
//! The brush ring is drawn on the terrain, sized in metres, and `[` and `]` change its size
//! (the palette's keys, as for the Paint Mask brush). Nothing touches the project until the
//! stroke is let go: while it is drawn the terrain is recooked at low resolution now and then
//! from a copy of the graph holding the stroke so far ([`crate::tool_ui::LiveCooks`]), and the
//! full cook follows. Esc cancels a stroke under way and leaves no trace.
//!
//! The brush (tool, size, amount, strength, hardness, fade) is the editor's own, not the
//! graph's: changing it is no undo step. Each stroke records the brush it was drawn with.

mod state;
#[cfg(test)]
mod tests;
mod toolbar;

use crate::Core;
use crate::path_ui::PathView;
use crate::tool_ui::{
    LiveCooks, StrokeInput, overlay_panel, screen_point, surface_point, world_of,
};
use egui::{Pos2, Rect, Response};
use tir_core::sculpt::{MAX_RADIUS_M, MIN_RADIUS_M};
use tir_core::{
    Action, Falloff, Graph, NodeId, ParamValue, SCULPT_PARAM, SculptList, SculptStroke, SculptTool,
};
use tir_nodes::sculpt::SCULPT;
use tir_viewport::glam::Vec3;

/// The Sculpt node whose editor is active: the selected node, when it is one, in Advanced
/// mode and outside Replay, unless the palette's Select tool put it away (any of its sculpt
/// tools brings it back).
pub(crate) fn sculpt_node(core: &Core) -> Option<NodeId> {
    let id = core.selected?;
    let n = core.project.graph.nodes.get(&id)?;
    (n.type_id == SCULPT
        && crate::tool_ui::tools_allowed(core.mode)
        && core.replay.is_none()
        && core.tool_put_away != Some(id))
    .then_some(id)
}

/// Shown when a Sculpt node is selected in a mode without the editor.
pub(crate) const SCULPT_IN_ADVANCED: &str =
    crate::tool_ui::needs_advanced!("sculpt the terrain in the viewport");

/// Node `id`'s strokes (none when unset).
pub(crate) fn sculpts_of(graph: &Graph, id: NodeId) -> SculptList {
    graph
        .nodes
        .get(&id)
        .and_then(|n| n.params.get(SCULPT_PARAM))
        .and_then(ParamValue::sculpt)
        .cloned()
        .unwrap_or_default()
}

/// The tool a stroke started now would use: Shift makes it Smooth, else Ctrl swaps Raise and
/// Lower.
pub(crate) fn tool_with(tool: SculptTool, ctrl: bool, shift: bool) -> SculptTool {
    match tool {
        _ if shift => SculptTool::Smooth,
        SculptTool::Raise if ctrl => SculptTool::Lower,
        SculptTool::Lower if ctrl => SculptTool::Raise,
        t => t,
    }
}

/// The brush ring's colour.
const RING: egui::Color32 = egui::Color32::from_rgb(255, 214, 140);

pub(crate) use state::*;
pub(crate) use toolbar::*;
