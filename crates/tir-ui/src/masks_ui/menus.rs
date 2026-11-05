//! The context-menu entries and the right panel's mask settings.

use super::*;

/// A menu entry that is either a submenu or, when `refusal` says why not, a greyed-out item
/// with the reason written under it.
pub(super) fn menu_or_refusal(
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
pub(super) fn refused(ui: &mut Ui, text: &str, why: &str) {
    ui.add_enabled(false, egui::Button::new(text))
        .on_disabled_hover_text(why);
    ui.label(egui::RichText::new(why).weak().small());
}

/// The choices of mask: an empty Mask pin to wire later, or any mask already in the graph.
pub(super) fn source_menu(
    core: &Core,
    exclude: &BTreeSet<NodeId>,
    ui: &mut Ui,
) -> Option<Option<PinRef>> {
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

pub(super) fn result_menu(
    core: &mut Core,
    grp: &tir_core::Group,
    inside: &BTreeSet<NodeId>,
    ui: &mut Ui,
) {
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

pub(super) fn cut_out_menu(core: &mut Core, cv: &mut CanvasView, id: GroupId, ui: &mut Ui) {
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
