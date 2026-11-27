//! The viewport's tool palette and its keys (ADVANCED-PLAN phase 6): Select, Paint, Erase,
//! Smooth and Path, Shapes while a Shapes node is selected, and in place of the Paint Mask's
//! and Path's tools the five sculpt tools (Raise, Lower, Smooth, Flatten, Push) while a Sculpt
//! node is selected, in Advanced mode outside Replay, the same gating as the tools themselves.
//!
//! The tools still belong to the selected node: Paint, Erase and Smooth are the brush of the
//! selected Paint Mask, Path is the editor of the selected Path, Shapes the editor of the
//! selected Shapes node, the sculpt tools the brush of the selected Sculpt node. Choosing Paint, Erase, Smooth or Path with no such node selected
//! selects the one used last (else the first in the graph), or offers to add one.
//! Select puts the selected node's tool away, so the left button turns the view again, until
//! another tool is chosen or another node is selected.
//!
//! `[` and `]` make the brush smaller and larger. The Paint Mask brush is kept with the
//! project's view settings, so that is no undo step, but it is unsaved until the project is
//! saved; the Sculpt brush is the editor's own.

mod actions;
mod input;
#[cfg(test)]
mod tests;
mod view;

use crate::paint_ui::{self, PaintState};
use crate::path_ui;
use crate::sculpt_ui::{self, SculptState};
use crate::tool_ui::{Panel, overlay};
use crate::{Core, locked_message};
use egui::{Key, Modifiers, Rect};
use tir_core::{NodeId, ParamValue, SculptTool, StrokeMode};
use tir_nodes::paint::PAINT_MASK;
use tir_nodes::path::PATH;
use tir_nodes::sculpt::SCULPT;
use tir_nodes::shapes_node::SHAPES;

/// A tool in the palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Select,
    Paint,
    Erase,
    Smooth,
    Path,
    Shapes,
    /// A tool of the selected Sculpt node's brush.
    Sculpt(SculptTool),
}

impl Tool {
    pub const ALL: [Tool; 11] = [
        Tool::Select,
        Tool::Paint,
        Tool::Erase,
        Tool::Smooth,
        Tool::Path,
        Tool::Shapes,
        Tool::Sculpt(SculptTool::Raise),
        Tool::Sculpt(SculptTool::Lower),
        Tool::Sculpt(SculptTool::Smooth),
        Tool::Sculpt(SculptTool::Flatten),
        Tool::Sculpt(SculptTool::Push),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Paint => "Paint",
            Tool::Erase => "Erase",
            Tool::Smooth => "Smooth",
            Tool::Path => "Path",
            Tool::Shapes => "Shapes",
            Tool::Sculpt(t) => t.label(),
        }
    }

    /// The key that chooses it, with no modifier. None of these is taken: the app's other keys
    /// are ⌘Z, ⇧⌘Z, ⌘S, ⌘G, ⇧⌘G, Delete, Backspace, Esc, Enter and Tab.
    pub fn key(self) -> Key {
        match self {
            Tool::Select => Key::V,
            Tool::Paint => Key::B,
            Tool::Erase => Key::E,
            Tool::Smooth => Key::S,
            Tool::Path => Key::P,
            Tool::Shapes => Key::H,
            Tool::Sculpt(SculptTool::Raise) => Key::R,
            Tool::Sculpt(SculptTool::Lower) => Key::L,
            Tool::Sculpt(SculptTool::Smooth) => Key::M,
            Tool::Sculpt(SculptTool::Flatten) => Key::F,
            Tool::Sculpt(SculptTool::Push) => Key::U,
        }
    }

    /// Its key as written on the button and in the tooltip ("V"), read from [`Self::key`].
    fn key_name(self) -> &'static str {
        self.key().name()
    }

    fn help(self) -> &'static str {
        match self {
            Tool::Select => {
                "Select: the left button turns the view, and nothing is painted or drawn."
            }
            Tool::Paint => "Paint: drag on the terrain to paint the selected Paint Mask white.",
            Tool::Erase => "Erase: drag on the terrain to take paint away.",
            Tool::Smooth => "Smooth: drag on the terrain to soften the mask's edges.",
            Tool::Path => {
                "Path: click the terrain to add points to the selected Path; drag a point to move it."
            }
            Tool::Shapes => {
                "Shapes: click the terrain to add a shape to the selected Shapes node; drag a shape or its handles to change it."
            }
            Tool::Sculpt(SculptTool::Raise) => {
                "Raise: drag on the terrain to build the ground up (hold Ctrl to lower)."
            }
            Tool::Sculpt(SculptTool::Lower) => {
                "Lower: drag on the terrain to dig the ground down (hold Ctrl to raise)."
            }
            Tool::Sculpt(SculptTool::Smooth) => {
                "Smooth: drag on the terrain to soften the ground (or hold Shift with any sculpt tool)."
            }
            Tool::Sculpt(SculptTool::Flatten) => {
                "Flatten: drag on the terrain to level it to the height where you press."
            }
            Tool::Sculpt(SculptTool::Push) => {
                "Push: drag on the terrain to carry the ground along, like liquify."
            }
        }
    }

    /// Its tooltip, with its key.
    pub fn tooltip(self) -> String {
        let brush = self.stroke_mode().is_some() || matches!(self, Tool::Sculpt(_));
        let size = if brush {
            " [ and ] make the brush smaller and larger."
        } else {
            ""
        };
        format!("{}{size} Key: {}", self.help(), self.key_name())
    }

    /// What screen readers call its button.
    pub fn access_name(self) -> String {
        format!("{} tool, key {}", self.label(), self.key_name())
    }

    fn stroke_mode(self) -> Option<StrokeMode> {
        match self {
            Tool::Paint => Some(StrokeMode::Paint),
            Tool::Erase => Some(StrokeMode::Erase),
            Tool::Smooth => Some(StrokeMode::Smooth),
            Tool::Select | Tool::Path | Tool::Shapes | Tool::Sculpt(_) => None,
        }
    }

    /// It is in the palette now: Shapes only while a Shapes node is selected, the sculpt tools
    /// only while a Sculpt node is selected, in place of Paint, Erase, Smooth and Path (two
    /// Smooths side by side would be one too many); Select always.
    pub fn offered(self, core: &Core) -> bool {
        let sculpt = is_type(core, core.selected, SCULPT);
        match self {
            Tool::Select => true,
            Tool::Shapes => is_type(core, core.selected, SHAPES),
            Tool::Sculpt(_) => sculpt,
            Tool::Paint | Tool::Erase | Tool::Smooth | Tool::Path => !sculpt,
        }
    }
}

/// `]` makes the brush larger, `[` smaller, by this factor, in whole metres.
pub(crate) const RADIUS_STEP: f32 = 1.25;
pub(crate) const BIGGER: Key = Key::CloseBracket;
pub(crate) const SMALLER: Key = Key::OpenBracket;

pub(crate) const NO_PAINT_MASK: &str = "There is no Paint Mask to paint on yet. Add one from the tool palette, or from the node palette.";
pub(crate) const NO_PATH: &str =
    "There is no Path to draw yet. Add one from the tool palette, or from the node palette.";
pub(crate) const SIZE_NEEDS_BRUSH: &str =
    "[ and ] size the brush: choose Paint, Erase or Smooth first (B, E or S).";

/// Something the palette offers to add, because the chosen tool has nothing to work on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    PaintMask(StrokeMode),
    Path,
}

#[derive(Default)]
pub(crate) struct PaletteState {
    /// The Paint Mask and the Path whose tools were active last.
    last_paint: Option<NodeId>,
    last_path: Option<NodeId>,
    pub offer: Option<Offer>,
    /// The project load this state belongs to (`Core::load_count`).
    load: u64,
}

/// The palette and its keys are there: Advanced mode, outside Replay.
pub(crate) fn shown(core: &Core) -> bool {
    crate::tool_ui::tools_allowed(core.mode) && core.replay.is_none()
}

/// The tool in use now.
pub(crate) fn active_tool(core: &Core, paint: &PaintState, sculpt: &SculptState) -> Tool {
    if sculpt_ui::sculpt_node(core).is_some() {
        Tool::Sculpt(sculpt.brush.tool)
    } else if paint_ui::brush_node(core).is_some() {
        match paint.tool {
            StrokeMode::Paint => Tool::Paint,
            StrokeMode::Erase => Tool::Erase,
            StrokeMode::Smooth => Tool::Smooth,
        }
    } else if path_ui::path_node(core).is_some() {
        Tool::Path
    } else if crate::shapes_ui::shapes_node(core).is_some() {
        Tool::Shapes
    } else {
        Tool::Select
    }
}

/// Once a frame: remember the Paint Mask and Path whose tools are active, let Select's
/// putting away last only while that node stays selected, and forget an offer that no longer
/// applies.
pub(crate) fn follow(core: &mut Core, state: &mut PaletteState) {
    if state.load != core.load_count {
        *state = PaletteState {
            load: core.load_count,
            ..Default::default()
        };
    }
    if core.tool_put_away.is_some() && core.tool_put_away != core.selected {
        core.tool_put_away = None;
    }
    // An explicit Paint entry lasts only while its Paint Mask stays selected.
    if core.brush_entered.is_some() && core.brush_entered != core.selected {
        core.brush_entered = None;
    }
    if let Some(n) = paint_ui::brush_node(core) {
        state.last_paint = Some(n);
    }
    if let Some(n) = path_ui::path_node(core) {
        state.last_path = Some(n);
    }
    let wanted = match state.offer {
        Some(Offer::PaintMask(_)) => PAINT_MASK,
        Some(Offer::Path) => PATH,
        None => return,
    };
    if !shown(core) || nodes_of(core, wanted).next().is_some() {
        state.offer = None;
    }
}

pub(crate) use actions::*;
pub(crate) use input::*;
pub(crate) use view::*;
