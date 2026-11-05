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

mod edits;
mod state;
#[cfg(test)]
mod tests;
mod toolbar;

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

pub(crate) use edits::*;
pub(crate) use state::*;
pub(crate) use toolbar::*;
