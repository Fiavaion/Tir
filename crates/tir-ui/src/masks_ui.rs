//! Masks on groups and nodes (Advanced): "Mask this group…", "Mask this node…", "Set
//! result…" and "Cut out another group…" in the context menus, the group's Mask pin, its mask
//! settings in the right panel, the selected group's or mask node's mask in the viewport (in
//! grey, white = 1 and black = 0), and the Outliner with its show, solo and lock toggles.
//!
//! A mask is a real Layer With Mask node that is the group's result (`tir_core::groups`), so
//! every edit here is one undoable action and nothing about cooking changes. Standard and
//! Learning show masks but do not change them.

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

/// Every mask output in the graph outside `exclude`, to choose a mask from.
fn mask_sources(core: &Core, exclude: &BTreeSet<NodeId>) -> Vec<(PinRef, String)> {
    let g = core.graph();
    let mut out = vec![];
    for (id, node) in &g.nodes {
        if exclude.contains(id) {
            continue;
        }
        let Some(schema) = core.registry.schema(&node.type_id) else {
            continue;
        };
        for (i, pin) in schema.outputs.iter().enumerate() {
            if pin.kind == DataKind::Mask {
                out.push((
                    PinRef {
                        node: *id,
                        pin: i as u16,
                    },
                    format!("{} › {} (node {})", schema.label, pin.name, id.0),
                ));
            }
        }
    }
    out
}

/// "Mask this group": one undo step, then the group is selected so its mask settings show.
pub(crate) fn mask_group_cmd(
    core: &mut Core,
    cv: &mut CanvasView,
    id: GroupId,
    source: Option<PinRef>,
) {
    match tir_core::groups::mask_group(&core.project.graph, &core.registry, id, source) {
        Ok(a) => {
            core.pending.push(a);
            cv.selected_group = Some(id);
            core.selected = None;
            core.status = if source.is_some() {
                "Masked. Strength and Edge softness are in the right panel.".into()
            } else {
                "Masked. Wire a mask into the group's Mask pin.".into()
            };
        }
        Err(e) => groups_ui::report(core, &e),
    }
}

/// "Change mask…" on a masked group: wire `source` into its Mask pin in place of what is
/// there, or (with `None`) empty the pin. One undo step.
pub(crate) fn change_mask_cmd(core: &mut Core, id: GroupId, source: Option<PinRef>) {
    let g = &core.project.graph;
    let Some(to) = mask_pin(g, id) else {
        core.status = "This group has no mask.".into();
        return;
    };
    let action = match (source, g.input_wire(to)) {
        (Some(from), _) => crate::canvas::wire_action(g, from, to),
        (None, Some(wire)) => Ok(Action::Disconnect { wire }),
        (None, None) => return,
    };
    match action {
        Ok(a) => core.pending.push(a),
        Err(e) => groups_ui::report(core, &e),
    }
}

/// "Remove mask": the group's result is what it was before it was masked. One undo step.
pub(crate) fn remove_mask_cmd(core: &mut Core, id: GroupId) {
    match tir_core::groups::unmask_group(&core.project.graph, id) {
        Ok(a) => {
            core.pending.push(a);
            core.status = "Mask removed: the whole group applies again.".into();
        }
        Err(e) => groups_ui::report(core, &e),
    }
}

/// "Mask this node": one undo step; the new Layer With Mask is selected.
pub(crate) fn mask_node_cmd(core: &mut Core, n: NodeId, source: Option<PinRef>) {
    let new = NodeId(core.project.graph.next_id);
    match tir_core::groups::mask_node(&core.project.graph, &core.registry, n, source) {
        Ok(a) => {
            core.pending.push(a);
            core.selected = Some(new);
            core.status = if source.is_some() {
                "Masked with a Layer With Mask after this node.".into()
            } else {
                "Added a Layer With Mask after this node. Wire a mask into its mask input.".into()
            };
        }
        Err(e) => groups_ui::report(core, &e),
    }
}

/// "Set result…": one undo step; the groups it sits in whose result was the same follow.
pub(crate) fn set_result_cmd(core: &mut Core, id: GroupId, exit: PinRef) {
    match tir_core::groups::set_group_exit(&core.project.graph, id, exit) {
        Ok(a) => core.pending.push(a),
        Err(e) => groups_ui::report(core, &e),
    }
}

/// "Cut out another group": group `id` leaves alone the land group `other` changed.
pub(crate) fn cut_out_cmd(core: &mut Core, cv: &mut CanvasView, id: GroupId, other: GroupId) {
    let g = &core.project.graph;
    match tir_core::groups::cut_out_group(g, &core.registry, id, other) {
        Ok(a) => {
            core.status = format!(
                "“{}” now leaves alone the land “{}” changed.",
                group_name(g, id),
                group_name(g, other)
            );
            core.pending.push(a);
            cv.selected_group = Some(id);
            core.selected = None;
        }
        Err(e) => groups_ui::report(core, &e),
    }
}

/// One undo step that bypasses every node in group `id`, or turns them all back on when
/// they are all bypassed already.
pub fn bypass_all_action(g: &Graph, id: GroupId) -> Option<Action> {
    let nodes = g.group_nodes(id);
    let on = !all_bypassed(g, id);
    let actions: Vec<Action> = nodes
        .iter()
        .filter_map(|n| {
            let node = g.nodes.get(n)?;
            (node.bypass != on).then_some(Action::SetBypass {
                node: *n,
                old: node.bypass,
                new: on,
            })
        })
        .collect();
    (!actions.is_empty()).then(|| Action::Group {
        label: if on {
            "Bypass group".into()
        } else {
            "Turn group back on".into()
        },
        actions,
    })
}

pub fn all_bypassed(g: &Graph, id: GroupId) -> bool {
    let nodes = g.group_nodes(id);
    !nodes.is_empty()
        && nodes
            .iter()
            .all(|n| g.nodes.get(n).is_some_and(|x| x.bypass))
}

/// A menu entry that is either a submenu or, when `refusal` says why not, a greyed-out item
/// with the reason written under it.
fn menu_or_refusal(
    ui: &mut Ui,
    text: &str,
    help: &str,
    refusal: Option<String>,
    add: impl FnOnce(&mut Ui),
) {
    match refusal {
        Some(why) => refused(ui, text, &why),
        None => {
            ui.menu_button(text, add).response.on_hover_text(help);
        }
    }
}

/// A greyed-out menu item with the reason under it, in weak text, as well as on hover.
fn refused(ui: &mut Ui, text: &str, why: &str) {
    ui.add_enabled(false, egui::Button::new(text))
        .on_disabled_hover_text(why);
    ui.label(egui::RichText::new(why).weak().small());
}

/// The choices of mask: an empty Mask pin to wire later, or any mask already in the graph.
fn source_menu(core: &Core, exclude: &BTreeSet<NodeId>, ui: &mut Ui) -> Option<Option<PinRef>> {
    let mut pick = None;
    if ui
        .button("Empty mask pin")
        .on_hover_text("Add the mask now and wire a mask into it afterwards")
        .clicked()
    {
        pick = Some(None);
    }
    let sources = mask_sources(core, exclude);
    if !sources.is_empty() {
        ui.separator();
        ui.label(egui::RichText::new("Use a mask from the graph").weak());
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                for (p, label) in sources {
                    if ui.button(label).clicked() {
                        pick = Some(Some(p));
                    }
                }
            });
    }
    if pick.is_some() {
        ui.close();
    }
    pick
}

/// The mask entries of a group's right-click menu (Advanced).
pub(crate) fn group_menu_items(core: &mut Core, cv: &mut CanvasView, id: GroupId, ui: &mut Ui) {
    let g = core.graph();
    let Some(grp) = g.groups.get(&id).cloned() else {
        return;
    };
    let inside = g.group_nodes(id);
    let mut pick = None;
    if masking_node(g, id).is_some() {
        // Already masked: change or remove that mask rather than stacking another.
        ui.menu_button("Change mask…", |ui| pick = source_menu(core, &inside, ui))
            .response
            .on_hover_text("Wire a different mask into this group's Mask pin, or empty it");
        if let Some(source) = pick {
            change_mask_cmd(core, id, source);
        }
        if ui
            .button("Remove mask")
            .on_hover_text("Take the mask away: the whole group applies again")
            .clicked()
        {
            remove_mask_cmd(core, id);
            ui.close();
        }
    } else {
        let refusal = cached_refusal(ui, core, Subject::Group(id));
        menu_or_refusal(
            ui,
            "Mask this group…",
            "Choose where this group applies: white keeps its result, black keeps the land \
             underneath.",
            refusal,
            |ui| pick = source_menu(core, &inside, ui),
        );
        if let Some(source) = pick {
            mask_group_cmd(core, cv, id, source);
        }
    }
    ui.menu_button("Set result…", |ui| result_menu(core, &grp, &inside, ui))
        .response
        .on_hover_text("Choose which output inside the group is its result");
    ui.menu_button("Cut out another group…", |ui| {
        cut_out_menu(core, cv, id, ui);
    })
    .response
    .on_hover_text(
        "Mask this group so it leaves alone the land another group changed, such as dunes \
         kept off mesas.",
    );
}

fn result_menu(core: &mut Core, grp: &tir_core::Group, inside: &BTreeSet<NodeId>, ui: &mut Ui) {
    let mut choices = vec![];
    for &n in inside {
        let Some(schema) = core
            .graph()
            .nodes
            .get(&n)
            .and_then(|node| core.registry.schema(&node.type_id))
        else {
            continue;
        };
        for (i, pin) in schema.outputs.iter().enumerate() {
            if pin.kind == DataKind::Height {
                let p = PinRef {
                    node: n,
                    pin: i as u16,
                };
                choices.push((p, format!("{} › {}", schema.label, pin.name)));
            }
        }
    }
    if choices.is_empty() {
        ui.label("No node inside makes land.");
        return;
    }
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            for (p, label) in choices {
                let mark = if grp.exit == Some(p) { "✔ " } else { "" };
                if ui.button(format!("{mark}{label}")).clicked() {
                    set_result_cmd(core, grp.id, p);
                    ui.close();
                }
            }
        });
}

/// The groups "Cut out another group…" offers for group `id`, each with why it cannot be cut
/// out, if it cannot. Worked out once per graph state while the submenu stays open.
pub(crate) fn cut_out_choices(core: &Core, cv: &mut CanvasView, id: GroupId) -> CutOutChoices {
    let key = (core.load_count, core.revision, id);
    if let Some((k, choices)) = &cv.cut_out_cache
        && *k == key
    {
        return choices.clone();
    }
    let g = core.graph();
    let choices: CutOutChoices = g
        .groups
        .keys()
        .filter(|o| **o != id)
        .map(|o| {
            let why = tir_core::groups::cut_out_group(g, &core.registry, id, *o).err();
            (*o, group_name(g, *o), why)
        })
        .collect();
    cv.cut_out_cache = Some((key, choices.clone()));
    choices
}

/// Other groups as (id, name, why it cannot be cut out).
pub(crate) type CutOutChoices = Vec<(GroupId, String, Option<String>)>;

fn cut_out_menu(core: &mut Core, cv: &mut CanvasView, id: GroupId, ui: &mut Ui) {
    let others = cut_out_choices(core, cv, id);
    if others.is_empty() {
        ui.label("There is no other group to cut out.");
        return;
    }
    ui.label(egui::RichText::new("Keep this group off the land changed by").weak());
    for (o, name, why) in others {
        match why {
            Some(why) => refused(ui, &name, &why),
            None => {
                if ui.button(&name).clicked() {
                    cut_out_cmd(core, cv, id, o);
                    ui.close();
                }
            }
        }
    }
}

/// "Mask this node…" in a node's right-click menu (Advanced, nodes that make land).
pub(crate) fn node_menu_item(core: &mut Core, n: NodeId, ui: &mut Ui) {
    let makes_land = core
        .graph()
        .nodes
        .get(&n)
        .and_then(|node| core.registry.schema(&node.type_id))
        .is_some_and(|s| s.outputs.iter().any(|o| o.kind == DataKind::Height));
    if !makes_land {
        return;
    }
    let refusal = cached_refusal(ui, core, Subject::Node(n));
    let mut pick = None;
    menu_or_refusal(
        ui,
        "Mask this node…",
        "Choose where this node applies: white keeps what it makes, black keeps the land \
         coming in.",
        refusal,
        |ui| pick = source_menu(core, &BTreeSet::from([n]), ui),
    );
    if let Some(source) = pick {
        mask_node_cmd(core, n, source);
    }
}

/// The right panel's settings for the selected group's mask: its Layer With Mask's Strength,
/// Edge softness and Invert, edited like any parameter.
pub(crate) fn mask_settings(app: &mut TirApp, ui: &mut Ui) {
    let Some(id) = app.canvas.selected_group else {
        return;
    };
    let g = app.core.graph();
    let Some(m) = masking_node(g, id) else {
        return;
    };
    let Some(node) = g.nodes.get(&m).cloned() else {
        return;
    };
    let Some(schema) = app.core.registry.schema(&node.type_id).cloned() else {
        return;
    };
    let name = group_name(g, id);
    let source = g.input_wire(PinRef {
        node: m,
        pin: MASK_INPUT,
    });
    ui.heading(format!("Mask on “{name}”"));
    match source {
        Some(w) => {
            let (pin, _) = groups_ui::pin_info(&app.core, w.from, false);
            ui.label(format!(
                "From {} › {pin}",
                node_label(&app.core, w.from.node)
            ));
        }
        None => {
            ui.label(
                "Nothing is wired into the Mask pin yet, so the whole group applies. Invert \
                 takes effect once a mask is wired.",
            );
        }
    }
    let advanced = app.core.mode.advanced();
    let read_only = app.core.replay.is_some() || !advanced;
    for (param, label) in [
        ("strength", "Strength"),
        ("soften_m", "Edge softness"),
        ("invert", "Invert"),
    ] {
        if let Some(ps) = schema.param_schema(param) {
            let mut ps = ps.clone();
            ps.label = label.into();
            crate::panels::param_row(app, ui, &node, &schema, &ps, read_only);
        }
    }
    if !advanced {
        ui.label(egui::RichText::new(NEEDS_ADVANCED).weak());
    }
    let showing = app.viewport.settings.overlay == tir_viewport::Overlay::Mask;
    if !showing
        && ui
            .button("Show the mask on the terrain")
            .on_hover_text("Turn on the viewport's Mask view for this group")
            .clicked()
    {
        app.viewport.settings.overlay = tir_viewport::Overlay::Mask;
        app.viewport.dirty = true;
    }
    ui.separator();
}

/// One row of the Outliner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Group(GroupId),
    Node(NodeId),
    /// Path `path` of a Path node, under the node.
    Path {
        node: NodeId,
        path: usize,
    },
    /// A Paint Mask's painted layer, under the node.
    Layer(NodeId),
}

/// The rows under node `n`, one level in: a Path's named paths, a Paint Mask's layer.
fn node_children(g: &Graph, n: NodeId) -> Vec<Row> {
    match g.nodes.get(&n).map(|x| x.type_id.as_str()) {
        Some(PATH) => (0..crate::path_ui::paths_of(g, n).len())
            .map(|path| Row::Path { node: n, path })
            .collect(),
        Some(PAINT_MASK) => vec![Row::Layer(n)],
        _ => vec![],
    }
}

/// A path's row: its name and how many points it has.
pub(crate) fn path_row_label(g: &Graph, n: NodeId, path: usize) -> Option<String> {
    let list = crate::path_ui::paths_of(g, n);
    let p = list.0.get(path)?;
    let k = p.points.len();
    Some(format!(
        "{} ({k} point{})",
        p.name,
        if k == 1 { "" } else { "s" }
    ))
}

/// A painted layer's row: its name, its colour and how many strokes it has.
pub(crate) fn layer_row_label(g: &Graph, n: NodeId) -> Option<String> {
    let node = g.nodes.get(&n)?;
    let name = node
        .params
        .get("name")
        .map_or("", ParamValue::as_str)
        .trim();
    let colour = node
        .params
        .get("colour")
        .map_or(tir_nodes::paint::PAINT_COLOURS[0].0, ParamValue::as_str);
    let k = crate::paint_ui::strokes_of(g, n).len();
    Some(format!(
        "{}, {}, {k} stroke{}",
        if name.is_empty() {
            "Unnamed layer"
        } else {
            name
        },
        colour.to_lowercase(),
        if k == 1 { "" } else { "s" }
    ))
}

/// Click on a path's row: select its Path node (looking inside its group on the canvas when
/// needed) and make that path the one the editor adds points to. Click on a layer's row:
/// select its Paint Mask, ready to paint. Either brings back a tool the palette's Select put
/// away. True when a quick cook was owed for a drag that this stopped.
pub(crate) fn select_row(
    core: &mut Core,
    cv: &mut CanvasView,
    paths: &mut crate::path_ui::PathState,
    row: Row,
) -> bool {
    match row {
        Row::Path { node, path } => {
            select_node_and_frame(core, cv, node);
            core.tool_put_away = None;
            paths.choose(core, node, path)
        }
        Row::Layer(n) => {
            select_node_and_frame(core, cv, n);
            core.tool_put_away = None;
            false
        }
        Row::Node(n) => {
            select_node_and_frame(core, cv, n);
            false
        }
        Row::Group(id) => {
            select_and_frame(core, cv, id);
            false
        }
    }
}

/// The Outliner's rows as (depth, row): each group followed by the groups inside it and then
/// its own nodes; the nodes in no group come last. A Path's paths and a Paint Mask's layer
/// follow their node, one level in.
pub fn outliner_rows(g: &Graph) -> Vec<(usize, Row)> {
    fn visit(
        g: &Graph,
        parent: Option<GroupId>,
        depth: usize,
        seen: &mut BTreeSet<GroupId>,
        out: &mut Vec<(usize, Row)>,
    ) {
        for (id, grp) in &g.groups {
            if grp.parent == parent && seen.insert(*id) {
                out.push((depth, Row::Group(*id)));
                visit(g, Some(*id), depth + 1, seen, out);
            }
        }
        let members: Vec<NodeId> = match parent {
            Some(p) => g.groups[&p].members.iter().copied().collect(),
            None => g
                .nodes
                .keys()
                .copied()
                .filter(|n| g.group_of(*n).is_none())
                .collect(),
        };
        for n in members.into_iter().filter(|n| g.nodes.contains_key(n)) {
            out.push((depth, Row::Node(n)));
            out.extend(node_children(g, n).into_iter().map(|r| (depth + 1, r)));
        }
    }
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    visit(g, None, 0, &mut seen, &mut out);
    out
}

/// The Outliner's eye on a group: hide it (its nodes cook as if bypassed) or show it again.
/// One undo step.
pub fn show_group_action(g: &Graph, id: GroupId, show: bool) -> Option<Action> {
    let old = g.groups.get(&id)?;
    (old.hidden == show).then(|| {
        let mut new = old.clone();
        new.hidden = !show;
        Action::SetGroup {
            old: old.clone(),
            new,
        }
    })
}

/// The Outliner's lock on a group. One undo step.
pub fn lock_group_action(g: &Graph, id: GroupId, lock: bool) -> Option<Action> {
    let old = g.groups.get(&id)?;
    (old.locked != lock).then(|| {
        let mut new = old.clone();
        new.locked = lock;
        Action::SetGroup {
            old: old.clone(),
            new,
        }
    })
}

/// The Outliner's lock on a node. One undo step.
pub fn lock_node_action(g: &Graph, n: NodeId, lock: bool) -> Option<Action> {
    let old = g.nodes.get(&n)?.locked;
    (old != lock).then_some(Action::SetLocked {
        node: n,
        old,
        new: lock,
    })
}

/// The node the viewport shows while group `id` is soloed: its result's node.
pub fn solo_node_of(g: &Graph, id: GroupId) -> Option<NodeId> {
    g.groups.get(&id)?.exit.map(|p| p.node)
}

/// Solo `node` in the viewport, or stop when it is soloed already (view state, not saved).
impl Core {
    pub(crate) fn toggle_solo(&mut self, node: NodeId) {
        self.solo = if self.solo == Some(node) {
            None
        } else {
            Some(node)
        };
        self.cook_rev += 1;
    }
}

/// The Outliner's solo on a group: the viewport shows only the group's result.
pub(crate) fn solo_group(core: &mut Core, id: GroupId) {
    match solo_node_of(core.graph(), id) {
        Some(n) => core.toggle_solo(n),
        None => {
            core.status = "This group has no result to show yet. Right-click it and choose \
                           Set result…"
                .into()
        }
    }
}

/// Select group `id` and bring it into view on the canvas, going up a level when it is not
/// shown at the current one.
pub(crate) fn select_and_frame(core: &mut Core, cv: &mut CanvasView, id: GroupId) {
    let g = core.graph();
    let Some(grp) = g.groups.get(&id) else {
        return;
    };
    if groups_ui::group_rep(g, cv.view, id) == Rep::Hidden {
        cv.enter(g, grp.parent);
    }
    let size = egui::vec2(180.0, 140.0);
    let at = |p: [f32; 2]| egui::Rect::from_min_size(egui::pos2(p[0], p[1]), size);
    let r = match groups_ui::group_rep(g, cv.view, id) {
        Rep::Collapsed(c) => g.groups.get(&c).map(|x| at(x.pos)),
        _ => cv.frames.get(&id).copied().or_else(|| {
            let r = g
                .group_nodes(id)
                .iter()
                .filter_map(|n| g.nodes.get(n))
                .map(|n| at(n.pos))
                .fold(egui::Rect::NOTHING, |a, b| a.union(b));
            r.is_positive().then_some(r)
        }),
    };
    if let Some(r) = r.or_else(|| cv.rects.get(&Item::Group(id)).copied()) {
        cv.look_at = Some(r);
    }
    cv.selected_group = Some(id);
    core.selected = None;
}

/// Select node `n` and bring it into view, looking inside its group when it is not shown as
/// a node at the current level.
pub(crate) fn select_node_and_frame(core: &mut Core, cv: &mut CanvasView, n: NodeId) {
    let g = core.graph();
    let Some(node) = g.nodes.get(&n) else {
        return;
    };
    if groups_ui::node_rep(g, cv.view, n) != Rep::Node(n) {
        cv.enter(g, g.group_of(n));
    }
    cv.look_at = Some(egui::Rect::from_min_size(
        egui::pos2(node.pos[0], node.pos[1]),
        egui::vec2(180.0, 140.0),
    ));
    cv.selected_group = None;
    core.selected = Some(n);
}

/// The Outliner (Advanced, View ▸ Outliner): every group and node as a tree. A group shows
/// its colour, name, collapse toggle, mask and a switch that bypasses all its nodes; every
/// group and node row has show, solo and lock toggles. Under a Path are its named paths, and
/// under a Paint Mask its painted layer; clicking one selects it, ready to edit.
pub(crate) fn outliner(app: &mut TirApp, ui: &mut Ui) {
    if !app.core.mode.advanced() {
        // Left in another mode, it is not waiting open when Advanced comes back.
        app.show_outliner = false;
        return;
    }
    if !app.show_outliner {
        return;
    }
    egui::Panel::left("outliner")
        .resizable(true)
        .default_size(240.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Outliner");
                if crate::panels::small_button(ui, true, "×", "Close the Outliner")
                    .on_hover_text("Close the Outliner (View > Outliner opens it again)")
                    .clicked()
                {
                    app.show_outliner = false;
                }
            });
            let rows = outliner_rows(app.core.graph());
            if app.core.graph().groups.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "No groups yet. Select nodes on the canvas and press {}G to group them.",
                        crate::platform::CMD
                    ))
                    .weak(),
                );
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (depth, row) in rows {
                    match row {
                        Row::Group(id) => outliner_row(app, ui, depth, id),
                        Row::Node(n) => outliner_node_row(app, ui, depth, n),
                        Row::Path { .. } | Row::Layer(_) => outliner_child_row(app, ui, depth, row),
                    }
                }
            });
        });
}

/// The Outliner's toggle labels: short words, since its default fonts have no eye or lock
/// symbol.
const OUTLINER_SHOW: &str = "Show";
const OUTLINER_SOLO: &str = "Solo";
const OUTLINER_LOCK: &str = "Lock";
/// Every label the Outliner draws as a button symbol, to check against the fonts.
#[cfg(test)]
const OUTLINER_SYMBOLS: [&str; 8] = [
    OUTLINER_SHOW,
    OUTLINER_SOLO,
    OUTLINER_LOCK,
    groups_ui::EXPAND,
    groups_ui::COLLAPSE,
    "×",
    "Mask",
    "Bypass",
];

/// A small on/off button in an Outliner row, read out as a checkbox called `name`.
fn toggle(ui: &mut Ui, enabled: bool, on: bool, symbol: &str, name: &str) -> egui::Response {
    let r = ui.add_enabled(enabled, egui::Button::selectable(on, symbol).small());
    let name = name.to_string();
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, &name));
    r
}

/// The show, solo and lock toggles of a row. `shown` and `locked` are the row's state, `soloed`
/// whether the viewport shows only it. Returns which toggle was clicked.
fn row_toggles(
    ui: &mut Ui,
    read_only: bool,
    name: &str,
    shown: bool,
    soloed: bool,
    locked: bool,
) -> Option<RowToggle> {
    let mut hit = None;
    let r = toggle(
        ui,
        !read_only,
        shown,
        OUTLINER_SHOW,
        &format!("Show {name}"),
    )
    .on_hover_text(if shown {
        "Shown. Click to hide it: it is left out of the terrain, as if bypassed."
    } else {
        "Hidden: left out of the terrain, as if bypassed. Click to show it again."
    });
    if r.clicked() {
        hit = Some(RowToggle::Show);
    }
    let r =
        toggle(ui, true, soloed, OUTLINER_SOLO, &format!("Solo {name}")).on_hover_text(if soloed {
            "The viewport shows only this. Click to show the whole terrain again."
        } else {
            "Show only this in the viewport"
        });
    if r.clicked() {
        hit = Some(RowToggle::Solo);
    }
    let r = toggle(
        ui,
        !read_only,
        locked,
        OUTLINER_LOCK,
        &format!("Lock {name}"),
    )
    .on_hover_text(if locked {
        "Locked: its settings, wires and place cannot be changed. Click to unlock."
    } else {
        "Lock it, so its settings, wires and place cannot be changed by accident"
    });
    if r.clicked() {
        hit = Some(RowToggle::Lock);
    }
    hit
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowToggle {
    Show,
    Solo,
    Lock,
}

fn outliner_node_row(app: &mut TirApp, ui: &mut Ui, depth: usize, n: NodeId) {
    let g = app.core.graph();
    let Some(node) = g.nodes.get(&n).cloned() else {
        return;
    };
    let name = format!("{} {}", node_label(&app.core, n), n.0);
    let read_only = app.core.replay.is_some();
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0 + 16.0);
        let r = ui
            .selectable_label(app.core.selected == Some(n), &name)
            .on_hover_text("Click to select this node and show it on the canvas");
        if r.clicked() {
            select_node_and_frame(&mut app.core, &mut app.canvas, n);
        }
        let soloed = app.core.solo == Some(n);
        match row_toggles(ui, read_only, &name, !node.bypass, soloed, node.locked) {
            Some(RowToggle::Show) => app.core.pending.push(Action::SetBypass {
                node: n,
                old: node.bypass,
                new: !node.bypass,
            }),
            Some(RowToggle::Solo) => app.core.toggle_solo(n),
            Some(RowToggle::Lock) => {
                if let Some(a) = lock_node_action(app.core.graph(), n, !node.locked) {
                    app.core.pending.push(a);
                }
            }
            None => {}
        }
    });
}

/// A path's or a painted layer's row, under its node: its colour, its name and what it holds.
/// It has no toggles of its own: its node's Show, Solo and Lock apply to it, and are noted on
/// the row when they leave it hidden or locked. Clicking it selects it, ready to edit (a locked
/// node's tools then say it is locked).
fn outliner_child_row(app: &mut TirApp, ui: &mut Ui, depth: usize, row: Row) {
    let g = app.core.graph();
    let (n, label, colour, chosen, help) = match row {
        Row::Path { node, path } => (
            node,
            path_row_label(g, node, path),
            crate::path_ui::overlay_colour(g, node),
            app.core.selected == Some(node) && app.paths.active_for(node) == Some(path),
            "Click to select this path, ready to add or move its points with the Path tool",
        ),
        Row::Layer(node) => (
            node,
            layer_row_label(g, node),
            crate::paint_ui::overlay_colour(g, node),
            app.core.selected == Some(node),
            "Click to select this painted layer, ready to paint with the brush",
        ),
        Row::Group(_) | Row::Node(_) => return,
    };
    let Some(label) = label else {
        return;
    };
    let hidden = g.is_bypassed(n);
    let locked = g.is_locked(n);
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0 + 16.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 2.0, crate::tool_ui::colour32(colour));
        let text = egui::RichText::new(&label);
        let r = ui.selectable_label(chosen, if hidden { text.weak() } else { text });
        let state = match (hidden, locked) {
            (true, true) => ", hidden and locked",
            (true, false) => ", hidden",
            (false, true) => ", locked",
            (false, false) => "",
        };
        let name = format!("{label}{state}");
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, &name)
        });
        let r = r.on_hover_text(if locked {
            "Its node is locked: click to select it and look, and unlock the node to change it"
        } else {
            help
        });
        if r.clicked() && select_row(&mut app.core, &mut app.canvas, &mut app.paths, row) {
            app.force_cook = true;
        }
        for (on, word) in [(hidden, "hidden"), (locked, "locked")] {
            if on {
                ui.label(egui::RichText::new(word).small().weak());
            }
        }
    });
}

fn outliner_row(app: &mut TirApp, ui: &mut Ui, depth: usize, id: GroupId) {
    let g = app.core.graph();
    let Some(grp) = g.groups.get(&id).cloned() else {
        return;
    };
    let name = group_name(g, id);
    let masked = masking_node(g, id).is_some();
    let bypassed = all_bypassed(g, id);
    let read_only = app.core.replay.is_some();
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0);
        let (rect, swatch) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 2.0, groups_ui::group_colour(&grp));
        swatch.on_hover_text("This group's frame colour");
        let (sym, verb) = if grp.collapsed {
            (groups_ui::EXPAND, "Expand")
        } else {
            (groups_ui::COLLAPSE, "Collapse")
        };
        if crate::panels::small_button(ui, !read_only, sym, &format!("{verb} {name}"))
            .on_hover_text(format!("{verb} this group on the canvas"))
            .clicked()
        {
            groups_ui::set_collapsed(&mut app.core, &app.canvas, id, !grp.collapsed);
        }
        let r = ui
            .selectable_label(app.canvas.selected_group == Some(id), &name)
            .on_hover_text(
                "Click to select it and show it on the canvas; double-click to look inside",
            );
        if r.double_clicked() {
            app.canvas.enter(app.core.graph(), Some(id));
        } else if r.clicked() {
            select_and_frame(&mut app.core, &mut app.canvas, id);
        }
        if masked
            && crate::panels::small_button(ui, true, "Mask", &format!("Show the mask of {name}"))
                .on_hover_text(
                    "This group is masked. Click to select it and see its mask on the terrain.",
                )
                .clicked()
        {
            select_and_frame(&mut app.core, &mut app.canvas, id);
            app.viewport.settings.overlay = tir_viewport::Overlay::Mask;
            app.viewport.dirty = true;
        }
        let r = ui.add_enabled(
            !read_only,
            egui::Button::selectable(bypassed, "Bypass").small(),
        );
        let label = format!("Bypass every node in {name}");
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, !read_only, bypassed, &label)
        });
        let r = r.on_hover_text(if bypassed {
            "Every node in this group is bypassed. Click to turn them back on."
        } else {
            "Bypass every node in this group, to compare the land with and without it"
        });
        if r.clicked()
            && let Some(a) = bypass_all_action(&app.core.project.graph, id)
        {
            app.core.pending.push(a);
        }
        let g = app.core.graph();
        let soloed = app.core.solo.is_some() && app.core.solo == solo_node_of(g, id);
        match row_toggles(ui, read_only, &name, !grp.hidden, soloed, grp.locked) {
            Some(RowToggle::Show) => {
                if let Some(a) = show_group_action(g, id, grp.hidden) {
                    app.core.pending.push(a);
                }
            }
            Some(RowToggle::Solo) => solo_group(&mut app.core, id),
            Some(RowToggle::Lock) => {
                if let Some(a) = lock_group_action(g, id, !grp.locked) {
                    app.core.pending.push(a);
                }
            }
            None => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Params;
    use tir_project::Project;

    fn pin(node: NodeId, pin: u16) -> PinRef {
        PinRef { node, pin }
    }

    /// plane → warp → terrace → remap (the result), a height select on the plane; Steps =
    /// {warp, terrace}.
    fn setup() -> (Core, [NodeId; 5], GroupId) {
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let mut add = |t: &str, x: f32, y: f32| {
            g.add_node(t, reg.schema(t).unwrap().default_params(), [x, y])
        };
        let ids = [
            add("fractal_noise", 0.0, 0.0),
            add("warp", 200.0, 0.0),
            add("terrace", 400.0, 0.0),
            add("remap", 600.0, 0.0),
            add("height_select", 200.0, 300.0),
        ];
        for (a, b) in [(0, 1), (1, 2), (2, 3), (0, 4)] {
            g.connect(pin(ids[a], 0), pin(ids[b], 0)).unwrap();
        }
        g.output = Some(ids[3]);
        let gid = g.next_group_id();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Steps", &ids[1..3])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let mut p = Project::new("t");
        p.graph = g;
        (core_of(p), ids, gid)
    }

    fn core_of(p: Project) -> Core {
        Core::new(p, tir_nodes::shared_registry(), crate::Mode::Advanced)
    }

    fn drain(core: &mut Core) {
        for a in std::mem::take(&mut core.pending) {
            core.apply(a);
        }
    }

    #[test]
    fn masking_a_group_from_the_menu_is_one_undo_step_and_feeds_the_overlay() {
        let (mut core, ids, gid) = setup();
        let mut cv = CanvasView::default();
        let before = core.project.graph.clone();
        let steps = core.project.history.log.len();
        mask_group_cmd(&mut core, &mut cv, gid, Some(pin(ids[4], 0)));
        drain(&mut core);
        assert_eq!(core.project.history.log.len(), steps + 1);
        assert_eq!(cv.selected_group, Some(gid));
        let g = &core.project.graph;
        let m = masking_node(g, gid).expect("masked");
        assert_eq!(mask_pin(g, gid), Some(pin(m, 2)));
        let o = overlay_for(g, &core.registry, gid).unwrap();
        assert_eq!(
            o,
            MaskOverlay {
                source: pin(ids[4], 0),
                invert: false,
                strength: 1.0,
                soften_m: 0.0,
            }
        );
        // The Mask pin sits last on the collapsed box, labelled Mask.
        let dp = groups_ui::derived_pins(g, gid);
        assert_eq!(dp.inputs.last(), Some(&pin(m, 2)));
        assert_eq!(
            groups_ui::derived_pin_label(&core, &g.groups[&gid], pin(m, 2), true).0,
            "Mask"
        );
        // Settings edits follow into the overlay.
        core.set_param(m, "invert", tir_core::ParamValue::Bool(true));
        core.set_param(m, "strength", tir_core::ParamValue::Float(0.5));
        let o = overlay_for(core.graph(), &core.registry, gid).unwrap();
        assert!(o.invert && o.strength == 0.5);
        core.undo();
        core.undo();
        core.undo();
        let mut now = core.project.graph.clone();
        now.next_id = before.next_id;
        assert_eq!(now, before);
        assert_eq!(masking_node(core.graph(), gid), None);
    }

    #[test]
    fn an_empty_mask_pin_still_shows_and_takes_a_height() {
        let (mut core, ids, gid) = setup();
        let mut cv = CanvasView::default();
        mask_group_cmd(&mut core, &mut cv, gid, None);
        drain(&mut core);
        let g = &core.project.graph;
        let m = masking_node(g, gid).unwrap();
        assert!(groups_ui::derived_pins(g, gid).inputs.contains(&pin(m, 2)));
        assert_eq!(overlay_for(g, &core.registry, gid), None);
        // A height wired into the Mask pin through the canvas's wiring step.
        let a = crate::canvas::wire_action(g, pin(ids[0], 0), pin(m, 2)).unwrap();
        core.apply(a);
        assert!(overlay_for(core.graph(), &core.registry, gid).is_some());
    }

    #[test]
    fn refusals_show_the_plain_message() {
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let add = |g: &mut Graph, t: &str| {
            g.add_node(t, reg.schema(t).unwrap().default_params(), [0.0; 2])
        };
        let m = add(&mut g, "mountain");
        let r = add(&mut g, "rivers");
        let after = add(&mut g, "remap");
        g.connect(pin(m, 0), pin(r, 0)).unwrap();
        g.connect(pin(r, 0), pin(after, 0)).unwrap();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Wet", &[r, after])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Peak", &[m])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let (wet, peak) = (GroupId(1), GroupId(2));
        assert_eq!(
            group_refusal(&g, &reg, wet).as_deref(),
            Some(tir_core::groups::MASK_AFTER_WATER)
        );
        assert_eq!(
            group_refusal(&g, &reg, peak).as_deref(),
            Some(tir_core::groups::MASK_NEEDS_ENTRY)
        );
        assert!(node_refusal(&g, &reg, m).is_some(), "a generator");
        let mut p = Project::new("t");
        p.graph = g;
        let mut core = core_of(p);
        let mut cv = CanvasView::default();
        mask_group_cmd(&mut core, &mut cv, wet, None);
        assert_eq!(core.status, tir_core::groups::MASK_AFTER_WATER);
        assert!(core.pending.is_empty());
        cut_out_cmd(&mut core, &mut cv, wet, peak);
        assert_eq!(core.status, tir_core::groups::CUT_OUT_NEEDS_ENTRY);
    }

    #[test]
    fn set_result_changes_the_exit_and_undoes() {
        let (mut core, ids, gid) = setup();
        let before = core.project.graph.clone();
        assert_eq!(before.groups[&gid].exit, Some(pin(ids[2], 0)));
        set_result_cmd(&mut core, gid, pin(ids[1], 0));
        drain(&mut core);
        assert_eq!(core.graph().groups[&gid].exit, Some(pin(ids[1], 0)));
        core.undo();
        assert_eq!(core.project.graph, before);
        // Outside the group, or the result already: refused plainly.
        set_result_cmd(&mut core, gid, pin(ids[3], 0));
        assert_eq!(core.status, "Choose an output on a node inside the group.");
        set_result_cmd(&mut core, gid, pin(ids[2], 0));
        assert_eq!(core.status, "That is already this group's result.");
        assert!(core.pending.is_empty());
    }

    #[test]
    fn set_result_on_a_nested_group_moves_the_outer_result_in_one_step() {
        let (mut core, ids, outer, inner) = nested_core();
        // Inner = {terrace}; make Outer's result Inner's too, then move Inner's result.
        let g = core.project.graph.clone();
        let mut og = g.groups[&outer].clone();
        og.exit = Some(pin(ids[2], 0));
        core.apply(Action::SetGroup {
            old: g.groups[&outer].clone(),
            new: og,
        });
        let m = NodeId(core.project.graph.next_id);
        mask_node_cmd(&mut core, ids[2], None);
        drain(&mut core);
        // Masking the terrace already moved both results onto its Layer With Mask; set Inner's
        // back to the terrace and Outer's follows.
        assert_eq!(core.graph().groups[&outer].exit, Some(pin(m, 0)));
        let steps = core.project.history.log.len();
        set_result_cmd(&mut core, inner, pin(ids[2], 0));
        drain(&mut core);
        assert_eq!(core.project.history.log.len(), steps + 1, "one step");
        assert_eq!(core.graph().groups[&inner].exit, Some(pin(ids[2], 0)));
        assert_eq!(core.graph().groups[&outer].exit, Some(pin(ids[2], 0)));
        core.undo();
        assert_eq!(core.graph().groups[&outer].exit, Some(pin(m, 0)));
    }

    #[test]
    fn cutting_out_another_group_is_one_step() {
        let (mut core, ids, steps) = setup();
        let mut g = core.project.graph.clone();
        // A second group after Steps: Tidy = {remap}.
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Tidy", &[ids[3]])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let tidy = GroupId(steps.0 + 1);
        core.project.graph = g;
        let before = core.project.graph.clone();
        let mut cv = CanvasView::default();
        cut_out_cmd(&mut core, &mut cv, tidy, steps);
        drain(&mut core);
        let g = core.graph();
        let m = masking_node(g, tidy).unwrap();
        let o = overlay_for(g, &core.registry, tidy).unwrap();
        assert!(o.invert);
        assert_eq!(g.nodes[&o.source.node].type_id, "change_mask");
        assert_eq!(
            g.input_wire(pin(o.source.node, 1)).map(|w| w.from),
            Some(pin(ids[2], 0)),
            "after = Steps' result"
        );
        assert_eq!(g.input_wire(pin(m, 2)).map(|w| w.from), Some(o.source));
        assert_eq!(
            core.status,
            "“Tidy” now leaves alone the land “Steps” changed."
        );
        core.undo();
        let mut now = core.project.graph.clone();
        now.next_id = before.next_id;
        assert_eq!(now, before);
    }

    #[test]
    fn the_effective_mask_is_what_layer_with_mask_blends_by() {
        let f = Field::from_fn(8, 8, tir_core::Extent::square(8.0), |x, _| x as f32 / 7.0);
        let o = MaskOverlay {
            source: pin(NodeId(1), 0),
            invert: true,
            strength: 0.5,
            soften_m: 0.0,
        };
        let m = effective_mask(Value::Mask(std::sync::Arc::new(f.clone())), &o, 1.0).unwrap();
        for (a, b) in m.data.iter().zip(&f.data) {
            assert!((a - (1.0 - b) * 0.5).abs() < 1e-6);
        }
        // A height is scaled to 0–1 first, as the wire does.
        let h = Field::from_fn(8, 8, tir_core::Extent::square(8.0), |x, _| 100.0 + x as f32);
        let o = MaskOverlay {
            invert: false,
            strength: 1.0,
            ..o
        };
        let m = effective_mask(Value::Height(std::sync::Arc::new(h)), &o, 1.0).unwrap();
        let (lo, hi) = m.min_max();
        assert!(lo.abs() < 1e-6 && (hi - 1.0).abs() < 1e-6);
        // Colour is not a mask.
        let c = tir_core::ColourField::new(2, 2, tir_core::Extent::square(2.0));
        assert!(effective_mask(Value::Colour(std::sync::Arc::new(c)), &o, 1.0).is_none());
    }

    #[test]
    fn outliner_lists_nested_groups_as_a_tree() {
        let mut g = Graph::new();
        let ids: Vec<NodeId> = (0..4)
            .map(|i| g.add_node("t", Params::new(), [i as f32 * 100.0, 0.0]))
            .collect();
        let group = |g: &mut Graph, name: &str, n: &[NodeId]| {
            tir_core::groups::group_nodes(g, &tir_nodes::registry(), name, n)
                .unwrap()
                .apply(g)
                .unwrap();
        };
        group(&mut g, "Outer", &ids[0..2]); // 1
        group(&mut g, "Other", &ids[2..3]); // 2
        group(&mut g, "Inner", &ids[1..2]); // 3, inside Outer
        let rows = outliner_rows(&g);
        use Row::{Group as G, Node as N};
        assert_eq!(
            rows,
            vec![
                (0, G(GroupId(1))),
                (1, G(GroupId(3))),
                (2, N(ids[1])),
                (1, N(ids[0])),
                (0, G(GroupId(2))),
                (1, N(ids[2])),
                (0, N(ids[3])),
            ]
        );
    }

    /// A Plane, a Path with two named paths and a Paint Mask with one stroke, the Path and the
    /// Paint Mask in a group "Tools".
    fn tools_core() -> (Core, NodeId, NodeId, GroupId) {
        use tir_core::{BrushSettings, Path as P, PathList, PathPoint, StrokeMode};
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let plane = g.add_node(
            "plane",
            reg.schema("plane").unwrap().default_params(),
            [0.0; 2],
        );
        let mut params = reg.schema(PATH).unwrap().default_params();
        let mut ridge = P::named("Ridge");
        ridge.points = vec![
            PathPoint::new([100.0, 100.0], 300.0, 200.0),
            PathPoint::new([900.0, 500.0], 300.0, 200.0),
        ];
        let mut spur = P::named("Spur");
        spur.points = vec![PathPoint::new([400.0, 800.0], 300.0, 200.0)];
        params.insert(
            tir_core::PATHS_PARAM.into(),
            ParamValue::Paths(PathList::new(vec![ridge, spur])),
        );
        let path = g.add_node(PATH, params, [200.0, 0.0]);
        let mut params = reg.schema(PAINT_MASK).unwrap().default_params();
        params.insert("name".into(), ParamValue::Text("Lake shore".into()));
        params.insert("colour".into(), ParamValue::Enum("Blue".into()));
        let mut stroke = BrushSettings::default().stroke(StrokeMode::Paint);
        stroke.points = vec![[500.0, 500.0], [600.0, 500.0]];
        params.insert(
            tir_core::action::STROKES_PARAM.into(),
            ParamValue::Strokes(tir_core::StrokeList::default().with(stroke)),
        );
        let mask = g.add_node(PAINT_MASK, params, [200.0, 300.0]);
        let gid = g.next_group_id();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Tools", &[path, mask])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let _ = plane;
        let mut p = Project::new("t");
        p.graph = g;
        (core_of(p), path, mask, gid)
    }

    #[test]
    fn the_outliner_lists_paths_and_painted_layers_under_their_nodes() {
        let (core, path, mask, gid) = tools_core();
        let g = core.graph();
        let plane = *g.nodes.keys().next().unwrap();
        use Row::{Group as G, Layer, Node as N};
        assert_eq!(
            outliner_rows(g),
            vec![
                (0, G(gid)),
                (1, N(path)),
                (
                    2,
                    Row::Path {
                        node: path,
                        path: 0
                    }
                ),
                (
                    2,
                    Row::Path {
                        node: path,
                        path: 1
                    }
                ),
                (1, N(mask)),
                (2, Layer(mask)),
                (0, N(plane)),
            ]
        );
        assert_eq!(path_row_label(g, path, 0).unwrap(), "Ridge (2 points)");
        assert_eq!(path_row_label(g, path, 1).unwrap(), "Spur (1 point)");
        assert_eq!(path_row_label(g, path, 2), None);
        assert_eq!(
            layer_row_label(g, mask).unwrap(),
            "Lake shore, blue, 1 stroke"
        );
        // A Path with no paths yet has no rows under it; an unnamed layer says so.
        let mut g = g.clone();
        g.node_mut(path).unwrap().params.insert(
            tir_core::PATHS_PARAM.into(),
            ParamValue::Paths(Default::default()),
        );
        g.node_mut(mask)
            .unwrap()
            .params
            .insert("name".into(), ParamValue::Text(" ".into()));
        assert!(
            !outliner_rows(&g)
                .iter()
                .any(|r| matches!(r.1, Row::Path { .. }))
        );
        assert!(
            layer_row_label(&g, mask)
                .unwrap()
                .starts_with("Unnamed layer, blue")
        );
    }

    #[test]
    fn clicking_a_path_or_layer_row_selects_it_ready_to_edit() {
        let (mut core, path, mask, gid) = tools_core();
        core.mark_saved();
        let mut cv = CanvasView::default();
        let mut paths = crate::path_ui::PathState::default();
        let depth = core.project.history.undo_depth();
        select_row(
            &mut core,
            &mut cv,
            &mut paths,
            Row::Path {
                node: path,
                path: 1,
            },
        );
        assert_eq!(core.selected, Some(path));
        assert!(cv.look_at.is_some(), "brought into view on the canvas");
        assert_eq!(
            crate::path_ui::path_node(&core),
            Some(path),
            "the editor is on"
        );
        assert_eq!(paths.active_for(path), Some(1));
        // A tool the palette's Select put away comes back for a layer row.
        core.selected = Some(mask);
        core.tool_put_away = Some(mask);
        assert_eq!(crate::paint_ui::brush_node(&core), None);
        select_row(&mut core, &mut cv, &mut paths, Row::Layer(mask));
        assert_eq!(crate::paint_ui::brush_node(&core), Some(mask));
        // Selecting is never an edit.
        assert_eq!(core.project.history.undo_depth(), depth);
        assert!(!core.is_dirty());
        // A locked group's rows still select (to look), and its node still refuses edits.
        let a = lock_group_action(core.graph(), gid, true).unwrap();
        core.apply(a);
        select_row(
            &mut core,
            &mut cv,
            &mut paths,
            Row::Path {
                node: path,
                path: 0,
            },
        );
        assert_eq!(core.selected, Some(path));
        assert_eq!(paths.active_for(path), Some(0));
        let before = core.project.graph.clone();
        crate::path_ui::commit(&mut core, path, "Delete path", Default::default());
        assert_eq!(core.project.graph, before);
        assert_eq!(core.status, crate::LOCKED);
        // Hidden: the rows stay, and still select.
        let a = show_group_action(core.graph(), gid, false).unwrap();
        core.apply(a);
        assert!(core.graph().is_bypassed(path));
        assert!(outliner_rows(core.graph()).contains(&(2, Row::Layer(mask))));
        select_row(&mut core, &mut cv, &mut paths, Row::Layer(mask));
        assert_eq!(core.selected, Some(mask));
    }

    #[test]
    fn hiding_a_group_bypasses_it_in_the_cook_and_undoes() {
        let (mut core, ids, gid) = setup();
        let shown = cooks(&core, ids[3]).unwrap();
        let steps = core.project.history.log.len();
        let rev = core.cook_rev;
        core.apply(show_group_action(core.graph(), gid, false).unwrap());
        assert!(core.cook_rev > rev, "hiding recooks");
        assert_eq!(core.project.history.log.len(), steps + 1);
        assert!(
            show_group_action(core.graph(), gid, false).is_none(),
            "already hidden"
        );
        let hidden = cooks(&core, ids[3]).unwrap();
        // The same as bypassing every node in it, without touching their own Bypass.
        let mut g = core.project.graph.clone();
        g.groups.get_mut(&gid).unwrap().hidden = false;
        for n in [ids[1], ids[2]] {
            g.node_mut(n).unwrap().bypass = true;
        }
        let mut p = Project::new("t");
        p.graph = g;
        assert_eq!(hidden.data, cooks(&core_of(p), ids[3]).unwrap().data);
        assert_ne!(hidden.data, shown.data);
        assert!(!core.graph().nodes[&ids[1]].bypass);
        core.undo();
        assert!(!core.graph().groups[&gid].hidden);
        assert_eq!(cooks(&core, ids[3]).unwrap().data, shown.data);
    }

    #[test]
    fn locking_from_the_outliner_is_undoable_and_blocks_edits() {
        let (mut core, ids, gid) = setup();
        let rev = core.cook_rev;
        core.apply(lock_group_action(core.graph(), gid, true).unwrap());
        assert_eq!(core.cook_rev, rev, "a lock does not recook");
        let before = core.graph().clone();
        core.set_param(ids[1], "seed", tir_core::ParamValue::Int(4321));
        assert_eq!(core.status, crate::LOCKED);
        assert_eq!(*core.graph(), before, "nothing changed");
        // Hiding and soloing a locked group still work.
        core.apply(show_group_action(core.graph(), gid, false).unwrap());
        assert!(core.graph().groups[&gid].hidden);
        solo_group(&mut core, gid);
        assert_eq!(core.solo, Some(ids[2]));
        // A node outside the group can be locked on its own.
        core.apply(lock_node_action(core.graph(), ids[0], true).unwrap());
        assert!(core.graph().is_locked(ids[0]));
        core.status.clear();
        core.apply(Action::Disconnect {
            wire: core.graph().input_wire(pin(ids[4], 0)).unwrap(),
        });
        assert!(
            core.status.is_empty(),
            "wires out of a locked node may change"
        );
        core.undo();
        core.undo();
        core.undo();
        assert!(!core.graph().is_locked(ids[0]));
        core.undo();
        assert!(!core.graph().groups[&gid].locked);
    }

    #[test]
    fn soloing_a_group_shows_its_result_and_is_not_saved() {
        let (mut core, ids, gid) = setup();
        let edits = core.project.history.log.len();
        let rev = core.cook_rev;
        solo_group(&mut core, gid);
        assert_eq!(core.solo, Some(ids[2]), "the group's result");
        assert!(core.cook_rev > rev);
        assert!(!core.is_dirty() && core.project.history.log.len() == edits);
        solo_group(&mut core, gid);
        assert_eq!(core.solo, None, "a second click shows everything again");
        // A group with no result says so.
        let mut g = core.project.graph.clone();
        g.groups.get_mut(&gid).unwrap().exit = None;
        core.project.graph = g;
        solo_group(&mut core, gid);
        assert_eq!(core.solo, None);
        assert!(core.status.contains("Set result"));
    }

    #[test]
    fn bypass_all_is_one_step_and_toggles_back() {
        let (mut core, ids, gid) = setup();
        let steps = core.project.history.log.len();
        // One member already bypassed: the first click bypasses the rest.
        core.apply(Action::SetBypass {
            node: ids[1],
            old: false,
            new: true,
        });
        let a = bypass_all_action(core.graph(), gid).unwrap();
        core.apply(a);
        assert_eq!(core.project.history.log.len(), steps + 2);
        assert!(all_bypassed(core.graph(), gid));
        let a = bypass_all_action(core.graph(), gid).unwrap();
        core.apply(a);
        assert!(!core.graph().nodes[&ids[1]].bypass && !core.graph().nodes[&ids[2]].bypass);
        core.undo();
        assert!(all_bypassed(core.graph(), gid));
    }

    #[test]
    fn selecting_from_the_outliner_goes_up_to_where_the_group_shows() {
        let (mut core, _, gid) = setup();
        let mut cv = CanvasView::default();
        cv.enter(core.graph(), Some(gid));
        select_and_frame(&mut core, &mut cv, gid);
        assert_eq!(cv.view, None, "looking inside it hid its frame");
        assert_eq!(cv.selected_group, Some(gid));
        assert!(cv.look_at.is_some());
    }

    #[test]
    fn a_collapsed_masked_group_shows_its_mask_wired_into_the_mask_pin() {
        let (mut core, ids, gid) = setup();
        let mut cv = CanvasView::default();
        mask_group_cmd(&mut core, &mut cv, gid, Some(pin(ids[4], 0)));
        drain(&mut core);
        let mut g = core.project.graph.clone();
        g.groups.get_mut(&gid).unwrap().collapsed = true;
        let mut snarl = egui_snarl::Snarl::new();
        let (sids, pins) = crate::canvas::update_snarl(&mut snarl, &g, None);
        let last = pins[&gid].inputs.len() - 1;
        let to = egui_snarl::InPinId {
            node: sids[&Item::Group(gid)],
            input: last,
        };
        let from = egui_snarl::OutPinId {
            node: sids[&Item::Node(ids[4])],
            output: 0,
        };
        assert!(snarl.wires().any(|w| w == (from, to)));
    }

    /// What the overlay shows is what the Layer With Mask blended by, with every setting on.
    #[test]
    fn the_overlay_matches_the_blend_the_node_made() {
        use tir_core::ParamValue::{Bool, Float};
        let (mut core, ids, gid) = setup();
        let mut cv = CanvasView::default();
        mask_group_cmd(&mut core, &mut cv, gid, Some(pin(ids[4], 0)));
        drain(&mut core);
        let m = masking_node(core.graph(), gid).unwrap();
        core.set_param(m, "invert", Bool(true));
        core.set_param(m, "strength", Float(0.7));
        core.set_param(m, "soften_m", Float(300.0));
        let g = core.project.graph.clone();
        let o = overlay_for(&g, &core.registry, gid).unwrap();
        let engine = tir_core::Engine::new(tir_nodes::shared_registry());
        let target = tir_core::CookTarget::square(65, core.project.meta.extent);
        let cook = |n: NodeId| {
            let (v, _) = engine
                .cook(&g, n, &target, &tir_core::CancelToken::new(), None)
                .unwrap();
            v
        };
        let (a, b, out) = (cook(ids[0]), cook(ids[2]), cook(m));
        let shown =
            effective_mask(cook(ids[4])[0].clone(), &o, 65.0 / target.extent.size_m[0]).unwrap();
        let (a, b, out) = (
            a[0].field().unwrap(),
            b[0].field().unwrap(),
            out[0].field().unwrap(),
        );
        let mut checked = 0;
        for i in 0..a.data.len() {
            let d = b.data[i] - a.data[i];
            if d.abs() > 5.0 {
                let t = (out.data[i] - a.data[i]) / d;
                assert!(
                    (t - shown.data[i]).abs() < 1e-3,
                    "cell {i}: {t} vs {}",
                    shown.data[i]
                );
                checked += 1;
            }
        }
        assert!(checked > 100);
    }

    #[test]
    fn the_cook_worker_sends_the_selected_groups_mask() {
        let (mut core, ids, gid) = setup();
        let mut cv = CanvasView::default();
        mask_group_cmd(&mut core, &mut cv, gid, Some(pin(ids[4], 0)));
        drain(&mut core);
        let g = core.project.graph.clone();
        let o = overlay_for(&g, &core.registry, gid).unwrap();
        let engine = std::sync::Arc::new(tir_core::Engine::new(tir_nodes::shared_registry()));
        let worker = crate::cook::CookWorker::spawn(engine.clone());
        let target = tir_core::CookTarget::square(33, core.project.meta.extent);
        worker.request(crate::cook::CookRequest {
            rev: 1,
            graph: g.clone(),
            node: ids[3],
            target,
            project_dir: None,
            thumbs: vec![],
            thumb_res: 16,
            colour_node: None,
            water_node: None,
            coarse_res: None,
            mask_overlay: Some(o.clone()),
            overlay_rev: 7,
            material: None,
            live: false,
        });
        let t0 = std::time::Instant::now();
        let resp = loop {
            if let Some(r) = worker.poll() {
                break r;
            }
            assert!(t0.elapsed().as_secs() < 60, "no cook");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let got = resp.mask.expect("a mask");
        assert!(got.data.iter().any(|v| *v > 0.5) && got.data.iter().any(|v| *v < 0.5));
        let (v, _) = engine
            .cook(&g, ids[4], &target, &tir_core::CancelToken::new(), None)
            .unwrap();
        let want = effective_mask(v[0].clone(), &o, 33.0 / target.extent.size_m[0]).unwrap();
        assert_eq!(got.data, want.data);
        assert_eq!((resp.overlay, resp.overlay_rev), (Some(o), 7), "tagged");
    }

    /// Cook `node` of the core's graph at a small size.
    fn cooks(core: &Core, node: NodeId) -> Result<Field, String> {
        let engine = tir_core::Engine::new(tir_nodes::shared_registry());
        let t = tir_core::CookTarget::square(33, core.project.meta.extent);
        let (v, _) = engine
            .cook(core.graph(), node, &t, &tir_core::CancelToken::new(), None)
            .map_err(|e| e.to_string())?;
        Ok((**v[0].field().unwrap()).clone())
    }

    /// Apply what a command queued as one step, check it cooks, then that undo restores
    /// `before` exactly, redo gives the same graph, and the log replays to it.
    fn one_step_that_cooks(core: &mut Core, before: &Graph) {
        let steps = core.project.history.log.len();
        assert!(!core.pending.is_empty(), "refused: {}", core.status);
        drain(core);
        assert_eq!(core.project.history.log.len(), steps + 1, "{}", core.status);
        let after = core.project.graph.clone();
        let result = after.result_node().unwrap();
        cooks(core, result).expect("cooks");
        core.undo();
        let mut now = core.project.graph.clone();
        now.next_id = before.next_id;
        assert_eq!(now, *before, "undo");
        core.redo();
        assert_eq!(core.project.graph, after, "redo");
        let mut replayed = before.clone();
        for e in &core.project.history.log {
            e.action.apply(&mut replayed).unwrap();
        }
        replayed.next_id = after.next_id;
        assert_eq!(replayed, after, "log replay");
    }

    /// noise → warp → terrace → remap (the result) and a height select on the noise; Outer =
    /// {warp, terrace, remap}, Inner = {terrace} inside it.
    fn nested_core() -> (Core, [NodeId; 5], GroupId, GroupId) {
        let (core, ids, steps) = setup();
        let mut g = core.project.graph.clone();
        tir_core::groups::ungroup(&g, steps)
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let group = |g: &mut Graph, name: &str, n: &[NodeId]| {
            let id = g.next_group_id();
            tir_core::groups::group_nodes(g, &tir_nodes::registry(), name, n)
                .unwrap()
                .apply(g)
                .unwrap();
            id
        };
        let outer = group(&mut g, "Outer", &ids[1..4]);
        let inner = group(&mut g, "Inner", &ids[2..3]);
        assert_eq!(g.groups[&inner].parent, Some(outer));
        let mut p = Project::new("t");
        p.graph = g;
        (core_of(p), ids, outer, inner)
    }

    #[test]
    fn masking_inside_a_nested_group_works_from_every_command() {
        // Mask the inner group.
        let (mut core, ids, outer, inner) = nested_core();
        let before = core.project.graph.clone();
        mask_group_cmd(
            &mut core,
            &mut CanvasView::default(),
            inner,
            Some(pin(ids[4], 0)),
        );
        one_step_that_cooks(&mut core, &before);
        let m = masking_node(core.graph(), inner).unwrap();
        assert!(core.graph().group_nodes(outer).contains(&m));
        // Mask the node inside it.
        let (mut core, ids, _, inner) = nested_core();
        let before = core.project.graph.clone();
        mask_node_cmd(&mut core, ids[2], None);
        one_step_that_cooks(&mut core, &before);
        assert_eq!(core.graph().group_of(NodeId(before.next_id)), Some(inner));
        // Cut a group at the top level out of a group inside another: Mesas = {warp} at the
        // top, Outer = {terrace, remap}, Dunes = {terrace} inside Outer.
        let (core, ids, _) = setup();
        let mut g = core.project.graph.clone();
        tir_core::groups::ungroup(&g, GroupId(1))
            .unwrap()
            .apply(&mut g)
            .unwrap();
        for (name, n) in [
            ("Mesas", &ids[1..2]),
            ("Outer", &ids[2..4]),
            ("Dunes", &ids[2..3]),
        ] {
            tir_core::groups::group_nodes(&g, &tir_nodes::registry(), name, n)
                .unwrap()
                .apply(&mut g)
                .unwrap();
        }
        let (mesas, outer, dunes) = (GroupId(1), GroupId(2), GroupId(3));
        assert_eq!(g.groups[&dunes].parent, Some(outer));
        let mut p = Project::new("t");
        p.graph = g;
        let mut core = core_of(p);
        let before = core.project.graph.clone();
        cut_out_cmd(&mut core, &mut CanvasView::default(), dunes, mesas);
        one_step_that_cooks(&mut core, &before);
        let change = NodeId(before.next_id);
        assert_eq!(core.graph().group_of(change), Some(outer), "beside Dunes");
        assert!(masking_node(core.graph(), dunes).is_some());
    }

    #[test]
    fn an_empty_mask_pin_cooks_as_the_whole_group_even_inverted() {
        let (mut core, ids, gid) = setup();
        let unmasked = cooks(&core, ids[3]).unwrap();
        mask_group_cmd(&mut core, &mut CanvasView::default(), gid, None);
        drain(&mut core);
        let m = masking_node(core.graph(), gid).unwrap();
        assert!(core.graph().input_wire(pin(m, MASK_INPUT)).is_none());
        let masked = cooks(&core, core.graph().result_node().unwrap()).expect("cooks");
        for (a, b) in masked.data.iter().zip(&unmasked.data) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
        // Invert with nothing wired is ignored: still the whole group, not none of it.
        core.set_param(m, "invert", tir_core::ParamValue::Bool(true));
        let inverted = cooks(&core, core.graph().result_node().unwrap()).unwrap();
        assert_eq!(inverted.data, masked.data);
        // Once a mask is wired, Invert works again.
        let a = crate::canvas::wire_action(core.graph(), pin(ids[4], 0), pin(m, MASK_INPUT));
        core.apply(a.unwrap());
        let wired = cooks(&core, core.graph().result_node().unwrap()).unwrap();
        assert_ne!(wired.data, masked.data);
    }

    #[test]
    fn a_masked_group_changes_or_removes_its_mask_instead_of_stacking() {
        let (mut core, ids, gid) = setup();
        let before = core.project.graph.clone();
        mask_group_cmd(
            &mut core,
            &mut CanvasView::default(),
            gid,
            Some(pin(ids[4], 0)),
        );
        drain(&mut core);
        let m = masking_node(core.graph(), gid).unwrap();
        let into_mask = |c: &Core| c.graph().input_wire(pin(m, MASK_INPUT)).map(|w| w.from);
        let steps = core.project.history.log.len();
        // Change mask: one step each, the same Layer With Mask.
        change_mask_cmd(&mut core, gid, Some(pin(ids[0], 0)));
        drain(&mut core);
        assert_eq!(into_mask(&core), Some(pin(ids[0], 0)));
        change_mask_cmd(&mut core, gid, None);
        drain(&mut core);
        assert_eq!(into_mask(&core), None);
        assert_eq!(core.project.history.log.len(), steps + 2);
        let lwm = |c: &Core| {
            c.graph()
                .nodes
                .values()
                .filter(|n| n.type_id == LAYER_WITH_MASK)
                .count()
        };
        assert_eq!(lwm(&core), 1, "no stacking");
        // Remove mask: one step back to the unmasked wiring.
        remove_mask_cmd(&mut core, gid);
        drain(&mut core);
        assert_eq!(core.project.history.log.len(), steps + 3);
        let mut now = core.project.graph.clone();
        now.next_id = before.next_id;
        assert_eq!(now, before);
        core.undo();
        assert_eq!(masking_node(core.graph(), gid), Some(m));
    }

    /// Steps and Tidy = {remap}, Tidy cut out of Steps: (core, Tidy, its Layer With Mask, the
    /// Change Mask, the graph before the cut).
    fn cut_out_core() -> (Core, GroupId, NodeId, NodeId, Graph) {
        let (mut core, ids, steps) = setup();
        let mut g = core.project.graph.clone();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Tidy", &[ids[3]])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let tidy = GroupId(steps.0 + 1);
        core.project.graph = g;
        let before = core.project.graph.clone();
        cut_out_cmd(&mut core, &mut CanvasView::default(), tidy, steps);
        drain(&mut core);
        let lwm = masking_node(core.graph(), tidy).unwrap();
        let change = core
            .graph()
            .input_wire(pin(lwm, MASK_INPUT))
            .unwrap()
            .from
            .node;
        (core, tidy, lwm, change, before)
    }

    #[test]
    fn deleting_a_cut_out_mask_or_its_group_takes_the_change_mask_too() {
        // Delete the group and its nodes.
        let (mut core, tidy, _, change, _) = cut_out_core();
        let masked = core.project.graph.clone();
        let a = groups_ui::delete_group_and_nodes(core.graph(), tidy).unwrap();
        core.apply(a);
        assert!(!core.graph().nodes.contains_key(&change));
        core.undo();
        assert_eq!(core.project.graph, masked, "one undo step");
        // Delete just its Layer With Mask.
        let (mut core, _, lwm, change, _) = cut_out_core();
        let masked = core.project.graph.clone();
        core.remove_node(lwm);
        assert!(!core.graph().nodes.contains_key(&change));
        core.undo();
        assert_eq!(core.project.graph, masked, "one undo step");
        // A Change Mask that also feeds something else stays.
        let (mut core, _, lwm, change, _) = cut_out_core();
        let other = core.add_node("blend", [0.0, 600.0]).unwrap();
        core.apply(Action::Connect {
            wire: tir_core::Wire {
                from: pin(change, 0),
                to: pin(other, 2),
            },
        });
        core.remove_node(lwm);
        assert!(core.graph().nodes.contains_key(&change));
    }

    #[test]
    fn cut_out_choices_are_worked_out_once_per_edit() {
        let (mut core, tidy, _, _, _) = cut_out_core();
        let mut cv = CanvasView::default();
        let first = cut_out_choices(&core, &mut cv, tidy);
        assert_eq!(first.len(), 1);
        // A change behind the edit counter's back is not seen: the answer is the cached one.
        core.project.graph.groups.get_mut(&GroupId(1)).unwrap().name = "Renamed".into();
        assert_eq!(cut_out_choices(&core, &mut cv, tidy), first);
        // An edit makes it work them out again.
        let g = core.graph();
        let mut new = g.groups[&GroupId(1)].clone();
        new.name = "Steps again".into();
        let old = g.groups[&GroupId(1)].clone();
        core.apply(Action::SetGroup { old, new });
        assert_eq!(cut_out_choices(&core, &mut cv, tidy)[0].1, "Steps again");
    }

    /// Every piece of text drawn by `add` in one headless frame.
    fn drawn_text(add: impl FnMut(&mut Ui)) -> String {
        let ctx = egui::Context::default();
        let mut add = add;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| add(ui));
        out.textures_delta.clear();
        let mut text = String::new();
        for s in out.shapes {
            if let egui::Shape::Text(t) = s.shape {
                text.push_str(t.galley.text());
                text.push('\n');
            }
        }
        text
    }

    #[test]
    fn refusals_are_written_under_the_greyed_out_item() {
        let why = "Mask the land before the water: put Rivers after this group.";
        let text = drawn_text(|ui| {
            menu_or_refusal(ui, "Mask this group…", "help", Some(why.into()), |_| {});
        });
        assert!(
            text.contains("Mask this group…") && text.contains(why),
            "{text}"
        );
    }

    #[test]
    fn showing_a_mask_is_not_a_terrain_change_and_stale_masks_are_dropped() {
        let (mut core, ids, gid) = setup();
        mask_group_cmd(
            &mut core,
            &mut CanvasView::default(),
            gid,
            Some(pin(ids[4], 0)),
        );
        drain(&mut core);
        let o = overlay_for(core.graph(), &core.registry, gid).unwrap();
        let cook_rev = core.cook_rev;
        let mut mv = MaskView::default();
        assert!(mv.follow(Some(o.clone())));
        assert!(!mv.follow(Some(o.clone())), "no change");
        assert_eq!(
            core.cook_rev, cook_rev,
            "no recook of the terrain, no Unreal push"
        );
        assert!(mv.needs_cook());
        // A mask cooked for other settings (or none) is dropped.
        let other = MaskOverlay {
            invert: true,
            ..o.clone()
        };
        let f = Arc::new(Field::new(2, 2, tir_core::Extent::square(2.0)));
        mv.accept(mv.rev, &Some(other), Some(f.clone()), false);
        mv.accept(mv.rev, &None, Some(f.clone()), false);
        assert!(mv.mask.is_none() && mv.needs_cook());
        // A quick pass shows at once; only the full one counts as cooked.
        mv.accept(mv.rev, &Some(o.clone()), Some(f.clone()), true);
        assert!(mv.mask.is_some() && mv.needs_cook());
        mv.accept(mv.rev, &Some(o), Some(f), false);
        assert!(!mv.needs_cook());
        // Turning the view off needs no cook.
        assert!(mv.follow(None));
        assert!(mv.mask.is_none() && !mv.needs_cook());
    }

    /// Selecting a node whose first output is a mask shows that mask on the terrain (the
    /// viewport's Mask view, whatever overlay was chosen), cooked by the worker while the UI
    /// goes on, and never as a terrain change. Selecting another node puts it away.
    #[test]
    fn selecting_a_mask_node_shows_its_mask_without_a_terrain_change() {
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the app wiring test");
            return;
        };
        let reg = tir_nodes::shared_registry();
        let mut p = Project::new("Mask view");
        let mut add = |t: &str| {
            p.graph
                .add_node(t, reg.schema(t).unwrap().default_params(), [0.0; 2])
        };
        let hills = add("fractal_noise");
        let slope = add("slope_select");
        p.graph.connect(pin(hills, 0), pin(slope, 0)).unwrap();
        p.graph.output = Some(hills);
        app.core.load_project(p);
        app.viewport.settings.overlay = tir_viewport::Overlay::None;
        let cook_rev = app.core.cook_rev;
        app.core.selected = Some(slope);
        app.follow_mask_overlay();
        let source = |app: &TirApp| app.mask_view.overlay.as_ref().map(|o| o.source);
        assert_eq!(source(&app), Some(pin(slope, 0)));
        assert!(app.viewport.show_mask, "shown whatever overlay is chosen");
        assert!(app.mask_view.needs_cook());
        assert_eq!(
            app.core.cook_rev, cook_rev,
            "no terrain change, no Unreal push"
        );
        // The worker cooks the mask; the UI only polls for it.
        app.request_cook();
        let ctx = egui::Context::default();
        let t0 = std::time::Instant::now();
        while app.mask_view.needs_cook() || app.mask_view.mask.is_none() {
            assert!(t0.elapsed().as_secs() < 120, "the mask never arrived");
            std::thread::sleep(std::time::Duration::from_millis(20));
            app.poll_cook(&ctx);
        }
        let t = tir_core::CookTarget::square(app.cook_res(), app.core.project.meta.extent);
        // The same engine and backend as the worker's: the same bytes.
        let (v, _) = app
            .engine
            .cook(
                app.core.graph(),
                slope,
                &t,
                &tir_core::CancelToken::new(),
                None,
            )
            .unwrap();
        assert_eq!(
            app.mask_view.mask.as_ref().unwrap().data,
            v[0].field().unwrap().data,
            "the mask as it is"
        );
        assert_eq!(app.core.cook_rev, cook_rev);
        // Selecting the hills (a Height node) puts the mask away.
        app.core.selected = Some(hills);
        app.follow_mask_overlay();
        assert_eq!(source(&app), None);
        assert!(!app.viewport.show_mask);
    }

    #[test]
    fn every_outliner_symbol_is_in_the_default_fonts() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        for s in OUTLINER_SYMBOLS {
            for c in s.chars() {
                assert!(
                    crate::glyph_tests::drawable(&ctx, c),
                    "{c:?} in {s:?} would draw as a box"
                );
            }
        }
    }

    #[test]
    fn hiding_then_showing_leaves_no_step_and_nothing_unsaved() {
        let (mut core, _, gid) = setup();
        assert!(!core.is_dirty());
        let depth = core.project.history.undo_depth();
        let log = core.project.history.log.len();
        core.apply(show_group_action(core.graph(), gid, false).unwrap());
        assert!(core.is_dirty());
        core.apply(show_group_action(core.graph(), gid, true).unwrap());
        assert!(!core.is_dirty(), "back as it was");
        assert_eq!(core.project.history.undo_depth(), depth, "no undo entry");
        assert_eq!(core.project.history.log.len(), log);
        assert!(!core.project.history.can_undo());
        // The same for lock then unlock.
        core.apply(lock_group_action(core.graph(), gid, true).unwrap());
        core.apply(lock_group_action(core.graph(), gid, false).unwrap());
        assert!(!core.is_dirty());
        assert_eq!(core.project.history.undo_depth(), depth);
        // A toggle after another edit is its own step: undo takes off just the hide.
        let old = core.graph().groups[&gid].clone();
        let mut renamed = old.clone();
        renamed.name = "Renamed".into();
        core.apply(Action::SetGroup { old, new: renamed });
        core.apply(show_group_action(core.graph(), gid, false).unwrap());
        assert_eq!(core.project.history.undo_depth(), depth + 2);
        core.undo();
        let g = core.graph();
        assert!(!g.groups[&gid].hidden && g.groups[&gid].name == "Renamed");
    }

    #[test]
    fn removing_a_node_that_feeds_a_locked_node_is_refused() {
        let (mut core, ids, _) = setup();
        // The noise feeds the warp (in Steps) and the height select; lock the select.
        core.apply(lock_node_action(core.graph(), ids[4], true).unwrap());
        let before = core.project.graph.clone();
        core.remove_node(ids[0]);
        assert_eq!(
            core.project.graph, before,
            "its wire into the locked node stays"
        );
        assert_eq!(core.status, crate::LOCKED);
        // Unlocked, it goes.
        core.apply(lock_node_action(core.graph(), ids[4], false).unwrap());
        core.remove_node(ids[0]);
        assert!(!core.graph().nodes.contains_key(&ids[0]));
    }

    #[test]
    fn locked_messages_point_to_where_the_lock_can_be_undone() {
        let (mut core, ids, _) = setup();
        core.apply(lock_node_action(core.graph(), ids[1], true).unwrap());
        core.mode = crate::Mode::Learning;
        core.set_param(ids[1], "seed", tir_core::ParamValue::Int(4321));
        assert_eq!(core.status, crate::LOCKED_ELSEWHERE);
        assert!(core.status.contains("Advanced"));
        core.mode = crate::Mode::Advanced;
        core.set_param(ids[1], "seed", tir_core::ParamValue::Int(4321));
        assert_eq!(core.status, crate::LOCKED);
    }

    #[test]
    fn new_seeds_skip_locked_nodes_and_say_how_many() {
        let (mut core, ids, gid) = setup();
        let seed = |c: &Core, n: NodeId| c.graph().nodes[&n].params.get("seed").cloned();
        core.apply(lock_group_action(core.graph(), gid, true).unwrap());
        let (warp, noise) = (seed(&core, ids[1]), seed(&core, ids[0]));
        core.new_seeds_for_everything();
        assert_eq!(seed(&core, ids[1]), warp, "the locked warp keeps its seed");
        assert_ne!(
            seed(&core, ids[0]),
            noise,
            "the noise outside gets a new one"
        );
        assert!(
            core.status.contains("except 1 locked node"),
            "{}",
            core.status
        );
    }

    #[test]
    fn a_change_made_while_a_step_is_open_keeps_the_project_unsaved() {
        let (mut core, _, gid) = setup();
        let rev = core.revision;
        core.apply(show_group_action(core.graph(), gid, false).unwrap());
        // Something outside the history, such as Save light and camera.
        core.mark_changed();
        core.apply(show_group_action(core.graph(), gid, true).unwrap());
        assert!(
            core.is_dirty(),
            "the light and camera change is still unsaved"
        );
        // The revision only ever goes up, even though the cancelled step wound `edits` back.
        assert_eq!(core.revision, rev + 3);
    }

    #[test]
    fn cut_out_choices_follow_a_cancelled_step() {
        let (mut core, tidy, _, _, _) = cut_out_core();
        let mut cv = CanvasView::default();
        let first = cut_out_choices(&core, &mut cv, tidy);
        // Hide and show again: the graph is as it was, but the cache key has moved on.
        core.apply(show_group_action(core.graph(), GroupId(1), false).unwrap());
        core.apply(show_group_action(core.graph(), GroupId(1), true).unwrap());
        let key = cv.cut_out_cache.as_ref().unwrap().0;
        assert_eq!(cut_out_choices(&core, &mut cv, tidy), first);
        assert_ne!(
            cv.cut_out_cache.as_ref().unwrap().0,
            key,
            "worked out again"
        );
    }
}
