//! Groups on the canvas: what each node and group shows as at the current level (a node, a
//! collapsed box, an expanded frame, or nothing), the pins a collapsed box derives from the
//! wires crossing its edge, frames, drag-to-change-membership, the breadcrumb, and the group
//! commands (⌘G, ⇧⌘G, rename, colour, set entry, delete, insert a Scene as a group).
//!
//! Groups are membership only: nodes and wires stay in the flat graph and every edit is one
//! undoable action from `tir_core::groups` or `Action::SetGroup`.

mod box_ui;
mod commands;
mod insert;
mod model;
#[cfg(test)]
mod tests;
mod view;

use crate::names::{group_display as display_name, node_label};
use crate::{Core, TirApp};
use egui::{Color32, Pos2, Rect, Ui, Vec2};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use tir_core::{Action, DataKind, Graph, Group, GroupId, NodeId, PinRef};

/// One thing on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Item {
    Node(NodeId),
    /// A collapsed group: one box with derived pins.
    Group(GroupId),
    /// The title bar of an expanded group, drawn over its frame.
    Header(GroupId),
}

/// How a node or group appears at the current level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rep {
    Node(NodeId),
    /// Inside this collapsed group (the outermost collapsed one below the level shown).
    Collapsed(GroupId),
    /// An expanded group: a frame around its members.
    Expanded(GroupId),
    /// Not at this level (outside the group being looked inside, or the group itself).
    Hidden,
}

/// Every mode may look inside a group, collapse and expand it, and edit the nodes in it;
/// changing the groups themselves (make, ungroup, rename, recolour, members, entry, delete,
/// insert as group) is Advanced.
pub(crate) const GROUPS_NEED_ADVANCED: &str = crate::tool_ui::needs_advanced!("change groups");

/// The collapse and expand symbols on a group (canvas header and Outliner alike).
pub(crate) const COLLAPSE: &str = "−";
pub(crate) const EXPAND: &str = "+";

pub(crate) use box_ui::*;
pub(crate) use commands::*;
pub(crate) use insert::*;
pub use model::*;
pub use view::*;
