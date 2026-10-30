//! Group edits built from plain requests: group some nodes, ungroup, mask a group or a node,
//! insert another graph as a group, set where the land enters a group. Each returns one
//! undoable action, checked against a copy of the graph first, or a plain message saying why
//! not.
//!
//! A mask is a real, visible Layer With Mask node: the land underneath goes into A, the old
//! result into B, and it takes over the old result's wires. Nothing about cooking changes.

use crate::graph::{Graph, GraphError, Group, GroupId, Node, NodeId, PinRef, Wire};
use crate::node::Registry;
use crate::{Action, DataKind};
use std::collections::{BTreeMap, BTreeSet};

pub const MASK_AFTER_WATER: &str = "Mask the land before the water: put Rivers after this group.";
pub const MASK_NEEDS_ENTRY: &str = "Set where the land enters this group first.";
pub const CUT_OUT_NEEDS_ENTRY: &str = "That group has no land input, so there is nothing to \
     compare its result with. Set where the land enters it first.";
const CUT_OUT_NEEDS_LAND: &str =
    "Nothing is wired into where the land enters that group, so it has no footprint yet.";
const MASK_NEEDS_LAND: &str =
    "Nothing is wired into where the land enters, so there is no land underneath to mask against.";
const MASK_NODE_GENERATOR: &str =
    "This node makes land from nothing, so there is no land underneath to mask against.";
const MASK_CYCLE: &str =
    "The mask comes from after this point in the graph; choose a mask made from earlier land.";

/// Node types that are sinks of a finished landscape: a Scene inserted as a group leaves them
/// out, so the project keeps its own colour and outputs.
pub const SCENE_SINKS: [&str; 4] = [
    "surface_colour",
    "splat_mixer",
    "export_height",
    "send_to_unreal",
];

/// Types that lay water. Masking at or after them would change the ground under the water.
const WATER: [&str; 2] = ["rivers", "sea"];

/// Group `nodes` as one undoable step. They must all sit at the same level (ungrouped, or
/// direct members of one group, which becomes the parent). The entry and exit are filled in
/// when the wires make them unambiguous: one input wired from outside, one output used
/// outside (or the graph's result).
pub fn group_nodes(g: &Graph, name: &str, nodes: &[NodeId]) -> Result<Action, String> {
    let members: BTreeSet<NodeId> = nodes.iter().copied().collect();
    if members.is_empty() {
        return Err("Choose some nodes to group.".into());
    }
    let parents: BTreeSet<Option<GroupId>> = members.iter().map(|n| g.group_of(*n)).collect();
    if parents.len() > 1 {
        return Err("These nodes are in different groups; group nodes from one place.".into());
    }
    let mut group = Group::new(g.next_group_id(), name, members.iter().copied());
    group.parent = parents.into_iter().next().flatten();
    let entries: BTreeSet<PinRef> = g
        .wires
        .iter()
        .filter(|w| members.contains(&w.to.node) && !members.contains(&w.from.node))
        .map(|w| w.to)
        .collect();
    if entries.len() == 1 {
        group.entry = entries.into_iter().next();
    }
    let exits: BTreeSet<PinRef> = g
        .wires
        .iter()
        .filter(|w| members.contains(&w.from.node) && !members.contains(&w.to.node))
        .map(|w| w.from)
        .collect();
    group.exit = if exits.len() == 1 {
        exits.into_iter().next()
    } else {
        g.result_node()
            .filter(|r| members.contains(r))
            .map(|node| PinRef { node, pin: 0 })
    };
    let pos = members
        .iter()
        .filter_map(|n| g.nodes.get(n))
        .map(|n| n.pos)
        .fold([f32::INFINITY; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]);
    group.pos = if pos[0].is_finite() { pos } else { [0.0; 2] };
    checked(g, Action::CreateGroup { group })
}

/// Ungroup: the nodes stay where they are.
pub fn ungroup(g: &Graph, id: GroupId) -> Result<Action, String> {
    let group = g
        .groups
        .get(&id)
        .ok_or("That group no longer exists.")?
        .clone();
    checked(g, Action::DeleteGroup { group })
}

/// "Mask this group": a Layer With Mask after the group's exit, blending the land underneath
/// (whatever feeds the entry) with the group's result by `mask`. With no mask the node's mask
/// input is left for the student to wire.
pub fn mask_group(
    g: &Graph,
    registry: &Registry,
    id: GroupId,
    mask: Option<PinRef>,
) -> Result<Action, String> {
    let group = g.groups.get(&id).ok_or("That group no longer exists.")?;
    let exit = group.exit.ok_or("Set this group's result first.")?;
    if after_water(g, exit.node) {
        return Err(MASK_AFTER_WATER.into());
    }
    let entry = group.entry.ok_or(MASK_NEEDS_ENTRY)?;
    insert_mask(g, registry, entry, exit, Some(id), mask, "Mask this group")
}

/// "Mask this node": the same insert after a single node, against the land on its first
/// height input.
pub fn mask_node(
    g: &Graph,
    registry: &Registry,
    node: NodeId,
    mask: Option<PinRef>,
) -> Result<Action, String> {
    let n = g.node(node).map_err(|e| e.to_string())?;
    if after_water(g, node) {
        return Err(MASK_AFTER_WATER.into());
    }
    let schema = registry
        .schema(&n.type_id)
        .ok_or_else(|| format!("unknown node type `{}`", n.type_id))?;
    let height_pin = |pins: &[crate::PinSchema]| {
        pins.iter()
            .position(|p| p.kind == DataKind::Height)
            .map(|i| i as u16)
    };
    let pin = height_pin(&schema.inputs).ok_or(MASK_NODE_GENERATOR)?;
    let out = height_pin(&schema.outputs).ok_or("This node does not make land to mask.")?;
    insert_mask(
        g,
        registry,
        PinRef { node, pin },
        PinRef { node, pin: out },
        g.group_of(node),
        mask,
        "Mask this node",
    )
}

/// "Cut out another group": mask group `id` so it leaves alone the land that group `other`
/// changed. A Change Mask compares `other`'s land underneath with its result (its footprint),
/// and `id` is masked by it inverted, all in one undoable step. The Change Mask sits beside
/// `id`, at the level `id` sits at, so it shows wired into `id`'s Mask pin.
pub fn cut_out_group(
    g: &Graph,
    registry: &Registry,
    id: GroupId,
    other: GroupId,
) -> Result<Action, String> {
    if id == other {
        return Err("Choose a different group to cut out.".into());
    }
    let a = g.groups.get(&id).ok_or("That group no longer exists.")?;
    let b = g.groups.get(&other).ok_or("That group no longer exists.")?;
    let after = b
        .exit
        .ok_or("That group has no result yet, so it has no footprint to cut out.")?;
    let entry = b.entry.ok_or(CUT_OUT_NEEDS_ENTRY)?;
    let before = g.input_wire(entry).ok_or(CUT_OUT_NEEDS_LAND)?.from;
    let cid = NodeId(g.next_id);
    let at = a
        .exit
        .and_then(|p| g.nodes.get(&p.node))
        .map_or(a.pos, |n| n.pos);
    let change = Node {
        id: cid,
        type_id: "change_mask".into(),
        params: registry
            .schema("change_mask")
            .map(|s| s.default_params())
            .unwrap_or_default(),
        pos: [at[0] + 110.0, at[1] + 200.0],
        bypass: false,
        note: format!("Where “{}” changed the land", b.name),
    };
    let mut actions = vec![Action::AddNode { node: change }];
    for (from, pin) in [(before, 0), (after, 1)] {
        actions.push(Action::Connect {
            wire: Wire {
                from,
                to: PinRef { node: cid, pin },
            },
        });
    }
    if let Some(parent) = a.parent.and_then(|p| g.groups.get(&p)) {
        let mut new = parent.clone();
        new.members.insert(cid);
        actions.push(Action::SetGroup {
            old: parent.clone(),
            new,
        });
    }
    let mut scratch = g.clone();
    for step in &actions {
        step.apply(&mut scratch).map_err(|e| e.to_string())?;
    }
    let lwm = NodeId(scratch.next_id);
    match mask_group(&scratch, registry, id, Some(PinRef { node: cid, pin: 0 }))? {
        Action::Group { actions: inner, .. } => actions.extend(inner),
        single => actions.push(single),
    }
    actions.push(Action::SetParam {
        node: lwm,
        name: "invert".into(),
        old: Some(crate::ParamValue::Bool(false)),
        new: crate::ParamValue::Bool(true),
    });
    checked(
        g,
        Action::Group {
            label: format!("Cut out {}", b.name),
            actions,
        },
    )
}

/// True if `node` is a water node or downstream of one (bypassed ones do nothing).
fn after_water(g: &Graph, node: NodeId) -> bool {
    g.ancestors_topo(node).iter().any(|id| {
        g.nodes
            .get(id)
            .is_some_and(|n| !n.bypass && WATER.contains(&n.type_id.as_str()))
    })
}

fn insert_mask(
    g: &Graph,
    registry: &Registry,
    entry: PinRef,
    exit: PinRef,
    group: Option<GroupId>,
    mask: Option<PinRef>,
    label: &str,
) -> Result<Action, String> {
    let land = g.input_wire(entry).ok_or(MASK_NEEDS_LAND)?.from;
    let exit_pos = g.node(exit.node).map_err(|e| e.to_string())?.pos;
    let id = NodeId(g.next_id);
    let node = Node {
        id,
        type_id: "layer_with_mask".into(),
        params: registry
            .schema("layer_with_mask")
            .map(|s| s.default_params())
            .unwrap_or_default(),
        pos: [exit_pos[0] + 220.0, exit_pos[1]],
        bypass: false,
        note: String::new(),
    };
    let to = |pin| PinRef { node: id, pin };
    let outs: Vec<Wire> = g.wires.iter().filter(|w| w.from == exit).copied().collect();
    let mut actions = vec![Action::AddNode { node }];
    actions.extend(outs.iter().map(|&wire| Action::Disconnect { wire }));
    let mut ins = vec![(land, to(0)), (exit, to(1))];
    ins.extend(mask.map(|m| (m, to(2))));
    ins.extend(outs.iter().map(|w| (to(0), w.to)));
    actions.extend(ins.into_iter().map(|(from, to)| Action::Connect {
        wire: Wire { from, to },
    }));
    // The new node joins the group and becomes the result of every group whose result was
    // the old exit (the group and the ones it sits in).
    let mut cur = group;
    let mut first = true;
    while let Some(gid) = cur {
        let old = g.groups.get(&gid).ok_or("That group no longer exists.")?;
        let mut new = old.clone();
        if first {
            new.members.insert(id);
            first = false;
        }
        if new.exit == Some(exit) {
            new.exit = Some(to(0));
        }
        if new != *old {
            actions.push(Action::SetGroup {
                old: old.clone(),
                new,
            });
        }
        cur = old.parent;
    }
    if g.output == Some(exit.node) {
        actions.push(Action::SetOutput {
            old: g.output,
            new: Some(id),
        });
    }
    checked(
        g,
        Action::Group {
            label: label.into(),
            actions,
        },
    )
}

/// Copy `src` into `host` as one collapsed group at `pos`: ids are renumbered above the
/// host's, nodes of the `omit` types (and anything fed only by them) are left out, and the
/// group's exit is `src`'s result. The entry is left unset for the student to choose.
pub fn insert_as_group(
    host: &Graph,
    src: &Graph,
    omit: &[&str],
    name: &str,
    pos: [f32; 2],
) -> Result<Action, String> {
    let result = src.result_node().ok_or("There is nothing to insert.")?;
    let mut left_out: BTreeSet<NodeId> = src
        .nodes
        .values()
        .filter(|n| omit.contains(&n.type_id.as_str()))
        .map(|n| n.id)
        .collect();
    loop {
        let fed_only_by_left_out: Vec<NodeId> = src
            .nodes
            .keys()
            .filter(|id| {
                !left_out.contains(id)
                    && src.inputs_of(**id).next().is_some()
                    && src.inputs_of(**id).all(|w| left_out.contains(&w.from.node))
            })
            .copied()
            .collect();
        if fed_only_by_left_out.is_empty() {
            break;
        }
        left_out.extend(fed_only_by_left_out);
    }
    if left_out.contains(&result) {
        return Err("Its result is a colour or export node; there is no land to insert.".into());
    }
    let keep: Vec<&Node> = src
        .nodes
        .values()
        .filter(|n| !left_out.contains(&n.id))
        .collect();
    let ids: BTreeMap<NodeId, NodeId> = keep
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id, NodeId(host.next_id + i as u64)))
        .collect();
    let corner = keep.iter().fold([f32::INFINITY; 2], |a, n| {
        [a[0].min(n.pos[0]), a[1].min(n.pos[1])]
    });
    let mut actions: Vec<Action> = keep
        .iter()
        .map(|n| Action::AddNode {
            node: Node {
                id: ids[&n.id],
                pos: [n.pos[0] - corner[0] + pos[0], n.pos[1] - corner[1] + pos[1]],
                ..(*n).clone()
            },
        })
        .collect();
    let remap = |p: PinRef| ids.get(&p.node).map(|&node| PinRef { node, pin: p.pin });
    actions.extend(src.wires.iter().filter_map(|w| {
        Some(Action::Connect {
            wire: Wire {
                from: remap(w.from)?,
                to: remap(w.to)?,
            },
        })
    }));
    let mut group = Group::new(host.next_group_id(), name, ids.values().copied());
    group.exit = remap(PinRef {
        node: result,
        pin: 0,
    });
    group.collapsed = true;
    group.pos = pos;
    actions.push(Action::CreateGroup { group });
    checked(
        host,
        Action::Group {
            label: format!("Insert {name}"),
            actions,
        },
    )
}

/// Set where the land enters group `id`: `entry` is an input pin on a node inside it, and
/// `land` (if given) replaces whatever is wired into that pin.
pub fn set_group_entry(
    g: &Graph,
    id: GroupId,
    entry: PinRef,
    land: Option<PinRef>,
) -> Result<Action, String> {
    let old = g.groups.get(&id).ok_or("That group no longer exists.")?;
    if !g.group_nodes(id).contains(&entry.node) {
        return Err("Choose an input on a node inside the group.".into());
    }
    let mut actions = vec![];
    if let Some(wire) = g.input_wire(entry) {
        actions.push(Action::Disconnect { wire });
    }
    if let Some(from) = land {
        actions.push(Action::Connect {
            wire: Wire { from, to: entry },
        });
    }
    let mut new = old.clone();
    new.entry = Some(entry);
    actions.push(Action::SetGroup {
        old: old.clone(),
        new,
    });
    checked(
        g,
        Action::Group {
            label: "Set where the land enters".into(),
            actions,
        },
    )
}

/// Return `a` if it applies cleanly to a copy of `g`, else a plain reason.
fn checked(g: &Graph, a: Action) -> Result<Action, String> {
    match a.apply(&mut g.clone()) {
        Ok(()) => Ok(a),
        Err(GraphError::Cycle) => Err(MASK_CYCLE.into()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::Params;

    fn pin(node: NodeId, pin: u16) -> PinRef {
        PinRef { node, pin }
    }

    /// plane → warp → terrace → remap, with rivers available to put on the end.
    fn chain(types: &[&str]) -> (Graph, Vec<NodeId>) {
        let mut g = Graph::new();
        let ids: Vec<NodeId> = types
            .iter()
            .enumerate()
            .map(|(i, t)| g.add_node(t, Params::new(), [i as f32 * 200.0, 0.0]))
            .collect();
        for w in ids.windows(2) {
            g.connect(pin(w[0], 0), pin(w[1], 0)).unwrap();
        }
        (g, ids)
    }

    #[test]
    fn grouping_finds_the_entry_and_exit() {
        let (g, ids) = chain(&["plane", "warp", "terrace", "remap"]);
        let a = group_nodes(&g, "Middle", &ids[1..3]).unwrap();
        let mut g2 = g.clone();
        a.apply(&mut g2).unwrap();
        let grp = &g2.groups[&GroupId(1)];
        assert_eq!(grp.entry, Some(pin(ids[1], 0)));
        assert_eq!(grp.exit, Some(pin(ids[2], 0)));
        assert_eq!(g2.wires, g.wires);
        let un = ungroup(&g2, GroupId(1)).unwrap();
        un.apply(&mut g2).unwrap();
        assert_eq!(g2, g);
    }

    #[test]
    fn masking_a_group_rewires_through_a_layer_with_mask() {
        let (mut g, ids) = chain(&["plane", "warp", "terrace", "remap"]);
        let sel = g.add_node("height_select", Params::new(), [0.0, 200.0]);
        g.connect(pin(ids[0], 0), pin(sel, 0)).unwrap();
        g.output = Some(ids[3]);
        group_nodes(&g, "G", &ids[1..3])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let reg = Registry::new();
        let a = mask_group(&g, &reg, GroupId(1), Some(pin(sel, 0))).unwrap();
        let before = g.clone();
        a.apply(&mut g).unwrap();
        let m = NodeId(before.next_id);
        assert_eq!(g.nodes[&m].type_id, "layer_with_mask");
        let into = |p: u16| g.input_wire(pin(m, p)).map(|w| w.from);
        assert_eq!(into(0), Some(pin(ids[0], 0)), "land underneath into A");
        assert_eq!(into(1), Some(pin(ids[2], 0)), "old exit into B");
        assert_eq!(into(2), Some(pin(sel, 0)));
        assert_eq!(
            g.input_wire(pin(ids[3], 0)).map(|w| w.from),
            Some(pin(m, 0))
        );
        let grp = &g.groups[&GroupId(1)];
        assert!(grp.members.contains(&m));
        assert_eq!(grp.exit, Some(pin(m, 0)));
        // One undo step (ids are never reused, so only next_id stays moved on).
        a.invert().apply(&mut g).unwrap();
        g.next_id = before.next_id;
        assert_eq!(g, before);
        // A mask taken from downstream would loop.
        assert_eq!(
            mask_group(&g, &reg, GroupId(1), Some(pin(ids[3], 0))),
            Err(MASK_CYCLE.into())
        );
    }

    #[test]
    fn masking_refuses_after_water_and_without_an_entry() {
        let reg = Registry::new();
        let (mut g, ids) = chain(&["plane", "rivers", "remap"]);
        group_nodes(&g, "Water", &ids[1..])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        assert_eq!(
            mask_group(&g, &reg, GroupId(1), None),
            Err(MASK_AFTER_WATER.into())
        );
        assert_eq!(
            mask_node(&g, &reg, ids[1], None),
            Err(MASK_AFTER_WATER.into())
        );
        // A generator group has no land underneath.
        let (mut g, ids) = chain(&["plane", "warp"]);
        group_nodes(&g, "Gen", &ids).unwrap().apply(&mut g).unwrap();
        assert_eq!(
            mask_group(&g, &reg, GroupId(1), None),
            Err(MASK_NEEDS_ENTRY.into())
        );
    }

    #[test]
    fn cutting_out_another_group_masks_by_its_footprint_inverted() {
        let reg = Registry::new();
        // plane → [warp] → [terrace] → remap: Mesas = {warp}, Dunes = {terrace}.
        let (mut g, ids) = chain(&["plane", "warp", "terrace", "remap"]);
        group_nodes(&g, "Mesas", &ids[1..2])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        group_nodes(&g, "Dunes", &ids[2..3])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let (mesas, dunes) = (GroupId(1), GroupId(2));
        let before = g.clone();
        let a = cut_out_group(&g, &reg, dunes, mesas).unwrap();
        a.apply(&mut g).unwrap();
        let change = NodeId(before.next_id);
        let lwm = NodeId(before.next_id + 1);
        assert_eq!(g.nodes[&change].type_id, "change_mask");
        let into = |n: NodeId, p: u16| g.input_wire(pin(n, p)).map(|w| w.from);
        assert_eq!(into(change, 0), Some(pin(ids[0], 0)), "before: Mesas' land");
        assert_eq!(
            into(change, 1),
            Some(pin(ids[1], 0)),
            "after: Mesas' result"
        );
        assert_eq!(into(lwm, 2), Some(pin(change, 0)));
        assert_eq!(
            g.nodes[&lwm].params.get("invert"),
            Some(&crate::ParamValue::Bool(true))
        );
        assert_eq!(g.groups[&dunes].exit, Some(pin(lwm, 0)));
        assert_eq!(g.group_of(change), None, "beside Dunes, not in it");
        a.invert().apply(&mut g).unwrap();
        g.next_id = before.next_id;
        assert_eq!(g, before, "one undo step");
        // Refusals: itself, and a group with no land input.
        assert!(cut_out_group(&g, &reg, dunes, dunes).is_err());
        let mut no_entry = g.clone();
        no_entry.groups.get_mut(&mesas).unwrap().entry = None;
        assert_eq!(
            cut_out_group(&no_entry, &reg, dunes, mesas),
            Err(CUT_OUT_NEEDS_ENTRY.into())
        );
        // Cutting Dunes out of Mesas would loop: Mesas' footprint would depend on Dunes.
        assert_eq!(
            cut_out_group(&g, &reg, mesas, dunes),
            Err(MASK_CYCLE.into())
        );
    }

    #[test]
    fn inserting_a_graph_leaves_out_sinks_and_renumbers() {
        let (mut src, ids) = chain(&["plane", "warp", "rivers"]);
        let colour = src.add_node("surface_colour", Params::new(), [0.0; 2]);
        let after_colour = src.add_node("export_png", Params::new(), [0.0; 2]);
        src.connect(pin(ids[2], 0), pin(colour, 0)).unwrap();
        src.connect(pin(colour, 0), pin(after_colour, 0)).unwrap();
        src.output = Some(ids[2]);
        let (host, _) = chain(&["mountain", "surface_colour"]);
        let a = insert_as_group(&host, &src, &SCENE_SINKS, "Gorge", [500.0, 500.0]).unwrap();
        let mut g = host.clone();
        a.apply(&mut g).unwrap();
        assert_eq!(g.nodes.len(), host.nodes.len() + 3);
        let grp = &g.groups[&GroupId(1)];
        assert_eq!(grp.members.len(), 3);
        assert!(grp.members.iter().all(|m| m.0 >= host.next_id));
        assert_eq!(grp.exit, Some(pin(NodeId(host.next_id + 2), 0)));
        assert_eq!(grp.entry, None);
        assert!(grp.collapsed);
        assert_eq!(g.wires.len(), host.wires.len() + 2);
        // Set the entry on the warp, fed by the host's mountain: one step.
        let warp = NodeId(host.next_id + 1);
        let e = set_group_entry(&g, GroupId(1), pin(warp, 0), Some(pin(NodeId(1), 0))).unwrap();
        let before = g.clone();
        e.apply(&mut g).unwrap();
        assert_eq!(g.input_wire(pin(warp, 0)).unwrap().from, pin(NodeId(1), 0));
        assert_eq!(g.groups[&GroupId(1)].entry, Some(pin(warp, 0)));
        e.invert().apply(&mut g).unwrap();
        assert_eq!(g, before);
        assert!(set_group_entry(&g, GroupId(1), pin(NodeId(1), 0), None).is_err());
    }
}
