//! The mask commands: each is one undoable step with a status line.

use super::*;

/// Every mask output in the graph outside `exclude`, to choose a mask from.
pub(super) fn mask_sources(core: &Core, exclude: &BTreeSet<NodeId>) -> Vec<(PinRef, String)> {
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
        (Some(from), _) => crate::canvas::wire_action(g, &core.registry, from, to),
        (None, Some(wire)) => Ok((Action::Disconnect { wire }, None)),
        (None, None) => return,
    };
    // A Normalize that only turned the old height into this mask goes with it.
    let action = action.and_then(|(a, note)| {
        let Some(old) = tir_core::height_mask::sole_normalize(g, to) else {
            return Ok((a, note));
        };
        let mut after = g.clone();
        a.apply(&mut after).map_err(|e| e.to_string())?;
        let Some(gone) = Action::remove_node(&after, old) else {
            return Ok((a, note));
        };
        Ok((
            Action::Group {
                label: "Change mask".into(),
                actions: vec![a, gone],
            },
            note,
        ))
    });
    match action {
        Ok((a, note)) => {
            core.pending.push(a);
            if let Some(note) = note {
                core.status = note;
            }
        }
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
