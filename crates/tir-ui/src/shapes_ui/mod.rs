//! The Shapes editor in the viewport (Phase D, "start from shapes").
//!
//! With a Shapes node selected (Advanced mode, outside Replay) a click on the terrain drops a
//! shape of the kind chosen in the toolbar, a click on a shape selects it, dragging its body
//! moves it, its handles change its length, width, height and turn, and Alt + click or the
//! Delete key deletes one. The shapes are drawn as their footprints draped on the terrain, the way the Path
//! editor ([`crate::path_ui`]) draws its lines, and it shares that editor's picking, view and
//! paced quick cooks ([`crate::tool_ui`]).
//!
//! Each add, move, resize, height change, turn or delete is one undo step, and nothing
//! touches the project until it is finished: while a shape is dragged the terrain is recooked
//! at low resolution now and then from a copy of the graph, and the full cook follows when it
//! is let go. A drag that ends where it began, or is cancelled with Esc, leaves no step.

mod edits;
mod fields;
mod state;
#[cfg(test)]
mod tests;
mod toolbar;

use crate::Core;
use crate::path_ui::PathView;
use crate::tool_ui::{LiveCooks, overlay_panel, surface_point, world_of};
use egui::{Pos2, Rect, Response};
use tir_core::shapes::{
    MAX_FOOT_M, MAX_HEIGHT_M, MAX_SIZE_M, MIN_FOOT_M, MIN_HEIGHT_M, MIN_SIZE_M,
};
use tir_core::{
    Action, Field, Graph, NodeId, ParamValue, SHAPES_PARAM, Shape, ShapeKind, ShapeList, ShapeMode,
};
use tir_nodes::shapes_node::SHAPES;

/// The Shapes node whose editor is active: the selected node, when it is one, in Advanced
/// mode and outside Replay, unless the palette's Select tool put it away (its Shapes tool
/// brings it back, as the Path tool does for a Path).
pub(crate) fn shapes_node(core: &Core) -> Option<NodeId> {
    let id = core.selected?;
    let n = core.project.graph.nodes.get(&id)?;
    (n.type_id == SHAPES
        && crate::tool_ui::tools_allowed(core.mode)
        && core.replay.is_none()
        && core.tool_put_away != Some(id))
    .then_some(id)
}

/// Shown when a Shapes node is selected in a mode without the editor.
pub(crate) const SHAPES_IN_ADVANCED: &str =
    crate::tool_ui::needs_advanced!("place these shapes in the viewport");

/// Node `id`'s shapes (none when unset).
pub(crate) fn shapes_of(graph: &Graph, id: NodeId) -> ShapeList {
    graph
        .nodes
        .get(&id)
        .and_then(|n| n.params.get(SHAPES_PARAM))
        .and_then(ParamValue::shapes)
        .cloned()
        .unwrap_or_default()
}

/// A press within this many points of a handle picks it.
const HANDLE_PX: f32 = 10.0;
/// A press that moves less than this many points before it is let go is a click.
const CLICK_PX: f32 = 4.0;
/// The height handle's stalk rises this many points above the shape's centre on the screen.
const STALK_PX: f32 = 48.0;
/// The turn handle sits this many points beyond the length handle.
const TURN_PX: f32 = 26.0;
/// A new shape is at most this share of the map across.
const NEW_SHARE_OF_MAP: f32 = 0.25;

/// What part of a shape a press is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grip {
    /// Inside the footprint: move it.
    Body,
    /// The end of the length axis.
    Length,
    /// The side of the width axis.
    Width,
    /// The top of the stalk above the centre.
    Height,
    /// The ring beyond the length end.
    Turn,
}

/// Grip `.1` of shape `.0`.
pub(crate) type Hit = (usize, Grip);

pub(crate) use edits::*;
pub(crate) use fields::*;
pub(crate) use state::*;
pub(crate) use toolbar::*;
