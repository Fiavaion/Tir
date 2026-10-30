//! Masks on groups and nodes (Advanced): "Mask this group…", "Mask this node…", "Set
//! result…" and "Cut out another group…" in the context menus, the group's Mask pin, its mask
//! settings in the right panel, the selected group's mask in the viewport, and the Outliner.
//!
//! A mask is a real Layer With Mask node that is the group's result (`tir_core::groups`), so
//! every edit here is one undoable action and nothing about cooking changes. Standard and
//! Learning show masks but do not change them.

use crate::groups_ui::{self, CanvasView, GroupOp, Item, Rep};
use crate::{Core, Mode, TirApp};
use egui::Ui;
use std::collections::BTreeSet;
use std::sync::Arc;
use tir_core::groups::MASK_INPUT;
pub use tir_core::groups::masking_node;
use tir_core::{Action, DataKind, Field, Graph, GroupId, NodeId, PinRef, Registry, Value};

const LAYER_WITH_MASK: &str = "layer_with_mask";
pub(crate) const NEEDS_ADVANCED: &str = "Switch to Advanced mode (View menu) to change masks.";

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

fn label_of(core: &Core, n: NodeId) -> String {
    core.graph()
        .nodes
        .get(&n)
        .and_then(|node| core.registry.schema(&node.type_id))
        .map_or_else(|| "?".into(), |s| s.label.clone())
}

fn group_name(g: &Graph, id: GroupId) -> String {
    g.groups
        .get(&id)
        .map(|x| {
            if x.name.trim().is_empty() {
                "Group".to_string()
            } else {
                x.name.clone()
            }
        })
        .unwrap_or_default()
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
        Err(e) => core.status = e,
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
        Err(e) => core.status = e,
    }
}

/// "Remove mask": the group's result is what it was before it was masked. One undo step.
pub(crate) fn remove_mask_cmd(core: &mut Core, id: GroupId) {
    match tir_core::groups::unmask_group(&core.project.graph, id) {
        Ok(a) => {
            core.pending.push(a);
            core.status = "Mask removed: the whole group applies again.".into();
        }
        Err(e) => core.status = e,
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
        Err(e) => core.status = e,
    }
}

/// The step that makes `exit` (an output inside group `id`) the group's result.
pub fn set_result_action(g: &Graph, id: GroupId, exit: PinRef) -> Result<Action, String> {
    let old = g.groups.get(&id).ok_or("That group no longer exists.")?;
    if !g.group_nodes(id).contains(&exit.node) {
        return Err("Choose an output on a node inside the group.".into());
    }
    if old.exit == Some(exit) {
        return Err("That is already this group's result.".into());
    }
    let mut new = old.clone();
    new.exit = Some(exit);
    Ok(Action::Group {
        label: "Set group result".into(),
        actions: vec![Action::SetGroup {
            old: old.clone(),
            new,
        }],
    })
}

pub(crate) fn set_result_cmd(core: &mut Core, id: GroupId, exit: PinRef) {
    match set_result_action(&core.project.graph, id, exit) {
        Ok(a) => core.pending.push(a),
        Err(e) => core.status = e,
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
        Err(e) => core.status = e,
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
        let refusal = group_refusal(g, &core.registry, id);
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
                let mark = if grp.exit == Some(p) { "✓ " } else { "" };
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
    let key = (core.load_count, core.edits, id);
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
    let refusal = node_refusal(core.graph(), &core.registry, n);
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
            ui.label(format!("From {} › {pin}", label_of(&app.core, w.from.node)));
        }
        None if node.params.get("invert").is_some_and(|v| v.as_bool()) => {
            ui.label(
                "Nothing is wired into the Mask pin yet and Invert is on, so the group does not \
                 apply anywhere.",
            );
        }
        None => {
            ui.label("Nothing is wired into the Mask pin yet, so the whole group applies.");
        }
    }
    let advanced = groups_ui::allowed(app.core.mode, GroupOp::Edit);
    let read_only = app.core.replay.is_some() || !advanced;
    for (param, label) in [
        ("strength", "Strength"),
        ("soften_m", "Edge softness"),
        ("invert", "Invert"),
    ] {
        if let Some(ps) = schema.param_schema(param) {
            let mut ps = ps.clone();
            ps.label = label.into();
            crate::panels::param_row(app, ui, &node, &schema, &ps, read_only, true);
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

/// The Outliner's rows: every group as (depth, id), each followed by the groups inside it.
pub fn outliner_rows(g: &Graph) -> Vec<(usize, GroupId)> {
    fn visit(
        g: &Graph,
        parent: Option<GroupId>,
        depth: usize,
        seen: &mut BTreeSet<GroupId>,
        out: &mut Vec<(usize, GroupId)>,
    ) {
        for (id, grp) in &g.groups {
            if grp.parent == parent && seen.insert(*id) {
                out.push((depth, *id));
                visit(g, Some(*id), depth + 1, seen, out);
            }
        }
    }
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    visit(g, None, 0, &mut seen, &mut out);
    out
}

/// Select group `id` and bring it into view on the canvas, going up a level when it is not
/// shown at the current one.
pub(crate) fn select_and_frame(core: &mut Core, cv: &mut CanvasView, id: GroupId) {
    let g = core.graph();
    let Some(grp) = g.groups.get(&id) else {
        return;
    };
    let force = core.mode == Mode::Learning;
    if groups_ui::group_rep(g, cv.view, force, id) == Rep::Hidden {
        cv.enter(g, grp.parent);
    }
    let size = egui::vec2(180.0, 140.0);
    let at = |p: [f32; 2]| egui::Rect::from_min_size(egui::pos2(p[0], p[1]), size);
    let r = match groups_ui::group_rep(g, cv.view, force, id) {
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

/// The Outliner (Advanced, View ▸ Outliner): every group as a tree, with its colour, name,
/// collapse toggle, mask and a switch that bypasses all its nodes.
pub(crate) fn outliner(app: &mut TirApp, ui: &mut Ui) {
    if !app.show_outliner || !groups_ui::allowed(app.core.mode, GroupOp::Edit) {
        return;
    }
    egui::Panel::left("outliner")
        .resizable(true)
        .default_size(240.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Outliner");
                if crate::panels::small_button(ui, true, "×", "Close the Outliner")
                    .on_hover_text("Close the Outliner (View ▸ Outliner opens it again)")
                    .clicked()
                {
                    app.show_outliner = false;
                }
            });
            let rows = outliner_rows(app.core.graph());
            if rows.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "No groups yet. Select nodes on the canvas and press ⌘G to group them.",
                    )
                    .weak(),
                );
                return;
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (depth, id) in rows {
                    outliner_row(app, ui, depth, id);
                }
            });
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
            ("+", "Expand")
        } else {
            ("−", "Collapse")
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
        tir_core::groups::group_nodes(&g, "Steps", &ids[1..3])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let mut p = Project::new("t");
        p.graph = g;
        (core_of(p), ids, gid)
    }

    fn core_of(p: Project) -> Core {
        Core::new(p, tir_nodes::shared_registry(), Mode::Advanced)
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
        tir_core::groups::group_nodes(&g, "Wet", &[r, after])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        tir_core::groups::group_nodes(&g, "Peak", &[m])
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
        assert!(set_result_action(&before, gid, pin(ids[2], 0)).is_err());
    }

    #[test]
    fn cutting_out_another_group_is_one_step() {
        let (mut core, ids, steps) = setup();
        let mut g = core.project.graph.clone();
        // A second group after Steps: Tidy = {remap}.
        tir_core::groups::group_nodes(&g, "Tidy", &[ids[3]])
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
            tir_core::groups::group_nodes(g, name, n)
                .unwrap()
                .apply(g)
                .unwrap();
        };
        group(&mut g, "Outer", &ids[0..2]); // 1
        group(&mut g, "Other", &ids[2..3]); // 2
        group(&mut g, "Inner", &ids[1..2]); // 3, inside Outer
        let rows = outliner_rows(&g);
        assert_eq!(
            rows,
            vec![(0, GroupId(1)), (1, GroupId(3)), (0, GroupId(2))]
        );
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
        let (sids, pins) = crate::canvas::update_snarl(&mut snarl, &g, None, false);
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
            tir_core::groups::group_nodes(g, name, n)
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
            tir_core::groups::group_nodes(&g, name, n)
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
    fn an_empty_mask_pin_cooks_as_the_whole_group() {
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
        tir_core::groups::group_nodes(&g, "Tidy", &[ids[3]])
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
}
