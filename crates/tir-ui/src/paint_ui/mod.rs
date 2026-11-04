//! The Paint Mask brush in the viewport (ADVANCED-PLAN phase 4).
//!
//! The pointer is turned into points on the terrain by [`surface_point`] (a ray marched
//! against the cooked height) and thinned by [`StrokeInput`]; both live in [`crate::tool_ui`]
//! with the rest of what the brush shares with the Path editor. While the button is down the
//! stroke is applied segment by segment over the mask before it ([`StrokeSession`]), and only
//! that patch is copied to the viewport; the terrain is recooked at low resolution now and
//! then. Letting go adds the stroke to the node as one undo step, and the full cook follows.
//! Nothing touches the project until then, so a cancelled or empty stroke leaves no trace.
//!
//! The brush itself (radius, strength, edge, hardness) is not in the graph: it is kept per
//! node with the project's view settings, so changing it is not an undo step (it is unsaved
//! until the project is saved, like everything written to the project's files). Each stroke
//! records the brush it was drawn with.

mod state;
#[cfg(test)]
mod tests;
mod toolbar;

use crate::tool_ui::{
    LiveCooks, StrokeInput, colour32, overlay_panel, screen_point, surface_point, world_of,
};
use crate::{Core, Mode};
use egui::{Pos2, Rect, Response};
use std::sync::Arc;
use tir_core::action::STROKES_PARAM;
use tir_core::{
    Action, BrushSettings, Extent, Falloff, Field, Graph, NodeId, ParamValue, Stroke, StrokeList,
    StrokeMode,
};
use tir_nodes::paint::{PAINT_MASK, StrokeSession, layer_colour};
use tir_viewport::{Camera, Surface, glam::Vec3};

/// The Paint Mask node whose brush is active: the selected node, when it is one, in Advanced
/// mode and outside Replay, unless the palette's Select tool put the brush away.
pub(crate) fn brush_node(core: &Core) -> Option<NodeId> {
    let id = core.selected?;
    let n = core.project.graph.nodes.get(&id)?;
    (n.type_id == PAINT_MASK
        && crate::tool_ui::tools_allowed(core.mode)
        && core.replay.is_none()
        && core.tool_put_away != Some(id))
    .then_some(id)
}

/// The largest brush the toolbar's Radius slider and the `]` key give, metres.
pub(crate) const SLIDER_MAX_RADIUS_M: f32 = 2000.0;

/// A stroke started before the node's mask has cooked (just after an undo).
pub(crate) const MASK_COOKING: &str = "The mask is still cooking: paint again in a moment.";

/// Shown when a Paint Mask is selected in a mode without the brush.
pub(crate) const PAINT_IN_ADVANCED: &str =
    crate::tool_ui::needs_advanced!("paint this mask in the viewport");

/// The colour that tells node `id`'s layer apart: its brush ring and Outliner swatch (0..1).
pub(crate) fn overlay_colour(graph: &Graph, id: NodeId) -> [f32; 3] {
    let c = graph
        .nodes
        .get(&id)
        .map_or(tir_nodes::paint::PAINT_COLOURS[0].1, |n| {
            layer_colour(&n.params)
        });
    c.map(|v| v as f32 / 255.0)
}

/// Node `id`'s strokes (none when unset).
pub(crate) fn strokes_of(graph: &Graph, id: NodeId) -> StrokeList {
    graph
        .nodes
        .get(&id)
        .and_then(|n| n.params.get(STROKES_PARAM))
        .and_then(ParamValue::strokes)
        .cloned()
        .unwrap_or_default()
}

/// Node `id`'s brush, kept with the project's view settings (a new brush when it has none).
pub(crate) fn brush_settings(core: &Core, id: NodeId) -> BrushSettings {
    core.project
        .meta
        .brushes
        .get(&id.0.to_string())
        .copied()
        .unwrap_or_default()
}

/// Change node `id`'s brush. It is saved in project.toml, so a real change is unsaved until
/// the project is saved; it is not an undo step, since the terrain is untouched. Setting the
/// brush it already has changes nothing.
pub(crate) fn set_brush_settings(core: &mut Core, id: NodeId, s: BrushSettings) {
    if brush_settings(core, id) == s {
        return;
    }
    core.project.meta.brushes.insert(id.0.to_string(), s);
    // A deleted Paint Mask leaves no brush behind in project.toml.
    let nodes = &core.project.graph.nodes;
    core.project.meta.brushes.retain(|k, _| {
        k.parse::<u64>()
            .is_ok_and(|n| nodes.contains_key(&NodeId(n)))
    });
    core.mark_changed();
}

/// The brush node `id` paints with now, in `mode` (no points yet).
pub(crate) fn brush_of(core: &Core, id: NodeId, mode: StrokeMode) -> Stroke {
    brush_settings(core, id).stroke(mode)
}

/// What the app does with a frame's brush outcome: a stroke starting or ending reloads the
/// whole mask (returned true), a patch is added to `patch`, and a stroke that ended after a
/// quick cook sets `force_full_cook`. Returns whether to send a quick cook too, as the second
/// value.
pub(crate) fn note_outcome(
    out: &BrushOutcome,
    patch: &mut Option<[u32; 4]>,
    force_full_cook: &mut bool,
) -> (bool, bool) {
    let reload = out.started || out.ended;
    if reload {
        *patch = None;
    } else if let Some(p) = out.patch {
        *patch = Some(match *patch {
            Some(q) => union(p, q),
            None => p,
        });
    }
    if out.full_cook {
        *force_full_cook = true;
    }
    (reload, out.live_cook)
}

pub(crate) use state::*;
pub(crate) use toolbar::*;
