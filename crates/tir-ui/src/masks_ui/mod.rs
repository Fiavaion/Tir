//! Masks on groups and nodes (Advanced): "Mask this group…", "Mask this node…", "Set
//! result…" and "Cut out another group…" in the context menus, the group's Mask pin, its mask
//! settings in the right panel, the selected group's or mask node's mask in the viewport (in
//! grey, white = 1 and black = 0), and the Outliner with its show, solo and lock toggles.
//!
//! A mask is a real Layer With Mask node that is the group's result (`tir_core::groups`), so
//! every edit here is one undoable action and nothing about cooking changes. Standard and
//! Learning show masks but do not change them.

mod commands;
mod menus;
mod outliner;
#[cfg(test)]
mod tests;

use crate::groups_ui::{self, CanvasView, Item, Rep};
use crate::names::{group_name, node_label};
use crate::{Core, TirApp};
use egui::Ui;
use std::collections::BTreeSet;
use std::sync::Arc;
use tir_core::groups::MASK_INPUT;
pub use tir_core::groups::masking_node;
use tir_core::{
    Action, DataKind, Field, Graph, GroupId, NodeId, ParamValue, PinRef, Registry, Value,
};
use tir_nodes::paint::PAINT_MASK;
use tir_nodes::path::PATH;

const LAYER_WITH_MASK: &str = "layer_with_mask";
pub(crate) const NEEDS_ADVANCED: &str = crate::tool_ui::needs_advanced!("change masks");

/// The input pin a masked group shows as its Mask pin.
pub fn mask_pin(g: &Graph, id: GroupId) -> Option<PinRef> {
    masking_node(g, id).map(|node| PinRef {
        node,
        pin: MASK_INPUT,
    })
}

/// What the viewport's Mask view shows for a masked group: the cooked mask wired into its
/// Layer With Mask, softened, inverted and scaled the way that node does.
#[derive(Clone, Debug, PartialEq)]
pub struct MaskOverlay {
    pub source: PinRef,
    pub invert: bool,
    pub strength: f32,
    pub soften_m: f32,
}

/// The overlay for group `id`, if it is masked and something is wired into its Mask pin.
pub fn overlay_for(g: &Graph, reg: &Registry, id: GroupId) -> Option<MaskOverlay> {
    let pin = mask_pin(g, id)?;
    let source = g.input_wire(pin)?.from;
    let params = reg
        .schema(LAYER_WITH_MASK)?
        .normalise_params(&g.nodes.get(&pin.node)?.params);
    let get = |name: &str| params.get(name);
    Some(MaskOverlay {
        source,
        invert: get("invert").is_some_and(|v| v.as_bool()),
        strength: get("strength").map_or(1.0, |v| v.as_f32()),
        soften_m: get("soften_m").map_or(0.0, |v| v.as_f32()),
    })
}

/// The overlay for a selected node whose first output is a mask (Height Select, Slope Select,
/// a Paint Mask with its brush put away…): that mask as it is, white = 1 and black = 0.
pub fn node_mask_overlay(g: &Graph, reg: &Registry, n: Option<NodeId>) -> Option<MaskOverlay> {
    let n = n?;
    let schema = reg.schema(&g.nodes.get(&n)?.type_id)?;
    (schema.outputs.first()?.kind == DataKind::Mask).then_some(MaskOverlay {
        source: PinRef { node: n, pin: 0 },
        invert: false,
        strength: 1.0,
        soften_m: 0.0,
    })
}

/// The Mask view: the overlay wanted for the selected group and the mask cooked for it. Its
/// revision is separate from `Core::cook_rev`, so showing a mask is never a terrain change
/// (the Unreal auto-push follows `cook_rev`).
#[derive(Default)]
pub struct MaskView {
    pub overlay: Option<MaskOverlay>,
    /// Bumps when the overlay changes to one that needs cooking.
    pub rev: u64,
    /// The revision a cook was last asked for, and the last one whose mask arrived.
    pub requested: u64,
    pub cooked: u64,
    pub mask: Option<Arc<Field>>,
}

impl MaskView {
    /// Show `want` from now on. True when that changed what is shown.
    pub fn follow(&mut self, want: Option<MaskOverlay>) -> bool {
        if want == self.overlay {
            return false;
        }
        self.mask = None;
        if want.is_some() {
            self.rev += 1;
        }
        self.overlay = want;
        true
    }

    /// True while the overlay shown has no complete mask cooked for it yet.
    pub fn needs_cook(&self) -> bool {
        self.overlay.is_some() && self.cooked != self.rev
    }

    /// Take the mask a cook sent, if it was cooked for the overlay shown now (`for_overlay`,
    /// at overlay revision `rev`). A mask cooked for another group or other settings is
    /// dropped.
    pub fn accept(
        &mut self,
        rev: u64,
        for_overlay: &Option<MaskOverlay>,
        mask: Option<Arc<Field>>,
        partial: bool,
    ) {
        if *for_overlay != self.overlay {
            return;
        }
        self.mask = mask;
        if !partial {
            self.cooked = rev;
        }
    }
}

/// The mask `o` describes, from the cooked `value` of its source, at `px_per_metre`: what
/// Layer With Mask blends by (0 keeps the land underneath, 1 the group's result).
pub fn effective_mask(value: Value, o: &MaskOverlay, px_per_metre: f32) -> Option<Field> {
    let m = value.coerce(DataKind::Mask)?;
    let f = m.field()?;
    let soft = if o.soften_m > 0.0 {
        tir_nodes::util::gaussian_blur(f, o.soften_m * px_per_metre / 2.0)
    } else {
        (**f).clone()
    };
    let (invert, strength) = (o.invert, o.strength);
    Some(soft.map(move |v| if invert { 1.0 - v } else { v } * strength))
}

/// Why group `id` cannot be masked, if it cannot (after the water, no entry, no result).
pub fn group_refusal(g: &Graph, reg: &Registry, id: GroupId) -> Option<String> {
    tir_core::groups::mask_group(g, reg, id, None).err()
}

/// Why node `n` cannot be masked, if it cannot.
pub fn node_refusal(g: &Graph, reg: &Registry, n: NodeId) -> Option<String> {
    tir_core::groups::mask_node(g, reg, n, None).err()
}

/// What a context menu asks whether it can mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    Group(GroupId),
    Node(NodeId),
}

/// [`group_refusal`] or [`node_refusal`], worked out once per edit of the project: the check is
/// a dry run on a copy of the graph, and a menu is redrawn every frame it is open.
fn cached_refusal(ui: &Ui, core: &Core, subject: Subject) -> Option<String> {
    type Slot = ((u64, u64, Subject), Option<String>);
    let slot = egui::Id::new("mask-refusal");
    let key = (core.load_count, core.revision, subject);
    if let Some((k, why)) = ui.data(|d| d.get_temp::<Slot>(slot))
        && k == key
    {
        return why;
    }
    let (g, reg) = (core.graph(), &core.registry);
    let why = match subject {
        Subject::Group(id) => group_refusal(g, reg, id),
        Subject::Node(n) => node_refusal(g, reg, n),
    };
    ui.data_mut(|d| d.insert_temp::<Slot>(slot, (key, why.clone())));
    why
}

pub use commands::*;
pub(crate) use menus::*;
pub use outliner::*;
