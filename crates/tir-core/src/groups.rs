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
pub const MASK_ENTRY_NOT_LAND: &str = "Where the land enters this group is not a Height \
     input (it takes a Direction or a mask), so there is no land to mask against. Set where the \
     land enters this group first.";
pub const CUT_OUT_ENTRY_NOT_LAND: &str = "Where the land enters that group is not a Height \
     input (it takes a Direction or a mask), so it has no footprint. Set where the land enters \
     it first.";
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
pub const CUT_OUT_CYCLE: &str =
    "That group comes after this one, so its footprint depends on this group.";
const NOT_MASKED: &str = "This group has no mask.";

/// The `mask` input of Layer With Mask.
pub const MASK_INPUT: u16 = 2;
const LAYER_WITH_MASK: &str = "layer_with_mask";
const CHANGE_MASK: &str = "change_mask";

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

/// True unless input `pin` is known to take something other than Height: only land can enter
/// a group. A node type the registry does not know counts as taking land.
pub fn takes_land(g: &Graph, registry: &Registry, pin: PinRef) -> bool {
    g.nodes
        .get(&pin.node)
        .and_then(|n| registry.schema(&n.type_id))
        .and_then(|s| s.inputs.get(pin.pin as usize))
        .is_none_or(|p| p.kind == DataKind::Height)
}

/// Group `nodes` as one undoable step. They must all sit at the same level (ungrouped, or
/// direct members of one group, which becomes the parent). The entry and exit are filled in
/// when the wires make them unambiguous: one Height input wired from outside (a Direction or
/// a mask wired in is never where the land enters), one output used outside (or the graph's
/// result).
pub fn group_nodes(
    g: &Graph,
    registry: &Registry,
    name: &str,
    nodes: &[NodeId],
) -> Result<Action, String> {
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
        .filter(|to| takes_land(g, registry, *to))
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
    if !takes_land(g, registry, entry) {
        return Err(MASK_ENTRY_NOT_LAND.into());
    }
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
    if !takes_land(g, registry, entry) {
        return Err(CUT_OUT_ENTRY_NOT_LAND.into());
    }
    let before = g.input_wire(entry).ok_or(CUT_OUT_NEEDS_LAND)?.from;
    let cid = NodeId(g.next_id);
    let at = a
        .exit
        .and_then(|p| g.nodes.get(&p.node))
        .map_or(a.pos, |n| n.pos);
    let change = Node {
        id: cid,
        type_id: CHANGE_MASK.into(),
        params: registry
            .schema(CHANGE_MASK)
            .map(|s| s.default_params())
            .unwrap_or_default(),
        pos: [at[0] + 110.0, at[1] + 200.0],
        bypass: false,
        note: format!("Where “{}” changed the land", b.name),
        locked: false,
        frozen: false,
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
    let mut scratch = g.clone();
    for step in &actions {
        step.apply(&mut scratch).map_err(|e| e.to_string())?;
    }
    actions.extend(join_group(&mut scratch, cid, a.parent, None)?);
    let lwm = NodeId(scratch.next_id);
    let masked = mask_group(&scratch, registry, id, Some(PinRef { node: cid, pin: 0 }));
    match masked.map_err(cut_out_reason)? {
        Action::Group { actions: inner, .. } => actions.extend(inner),
        single => actions.push(single),
    }
    // The Layer With Mask was just added with its schema's defaults (none without a schema),
    // so its old value is whatever that gave it, and undo puts exactly that back.
    let old = actions.iter().find_map(|a| match a {
        Action::AddNode { node } if node.id == lwm => node.params.get("invert").cloned(),
        _ => None,
    });
    actions.push(Action::SetParam {
        node: lwm,
        name: "invert".into(),
        old,
        new: crate::ParamValue::Bool(true),
    });
    checked(
        g,
        Action::Group {
            label: format!("Cut out {}", b.name),
            actions,
        },
    )
    .map_err(cut_out_reason)
}

/// A loop while cutting out a group means the other group's footprint depends on this one.
fn cut_out_reason(e: String) -> String {
    if e == MASK_CYCLE {
        CUT_OUT_CYCLE.into()
    } else {
        e
    }
}

/// True if `node` is a water node or downstream of one (bypassed or hidden ones do nothing).
fn after_water(g: &Graph, node: NodeId) -> bool {
    g.ancestors_topo(node).iter().any(|id| {
        g.nodes
            .get(id)
            .is_some_and(|n| !g.is_bypassed(*id) && WATER.contains(&n.type_id.as_str()))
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
        type_id: LAYER_WITH_MASK.into(),
        params: registry
            .schema(LAYER_WITH_MASK)
            .map(|s| s.default_params())
            .unwrap_or_default(),
        pos: [exit_pos[0] + 220.0, exit_pos[1]],
        bypass: false,
        note: String::new(),
        locked: false,
        frozen: false,
    };
    let to = |pin| PinRef { node: id, pin };
    let outs: Vec<Wire> = g.wires.iter().filter(|w| w.from == exit).copied().collect();
    let mut actions = vec![Action::AddNode { node }];
    actions.extend(outs.iter().map(|&wire| Action::Disconnect { wire }));
    let mut ins = vec![(land, to(0)), (exit, to(1))];
    ins.extend(outs.iter().map(|w| (to(0), w.to)));
    actions.extend(ins.into_iter().map(|(from, to)| Action::Connect {
        wire: Wire { from, to },
    }));
    let mut scratch = g.clone();
    for a in &actions {
        a.apply(&mut scratch).map_err(plain)?;
    }
    // The new node joins the group and becomes the result of every group whose result was
    // the old exit (the group and the ones it sits in).
    actions.extend(join_group(&mut scratch, id, group, Some((exit, to(0))))?);
    // A height as the mask goes through a Normalize (see `crate::height_mask`).
    if let Some(m) = mask {
        let (steps, _) = crate::height_mask::connect_steps(&scratch, registry, m, to(MASK_INPUT))?;
        for a in &steps {
            a.apply(&mut scratch).map_err(plain)?;
        }
        actions.extend(steps);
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

/// The steps that put `node`, freshly added and ungrouped, into group `into`: through each
/// group above it, outermost first, because a group takes new members only from its parent.
/// Each of those groups whose result was `exit.0` takes `exit.1` as its result instead. The
/// steps are applied to `scratch` as they are made.
pub(crate) fn join_group(
    scratch: &mut Graph,
    node: NodeId,
    into: Option<GroupId>,
    exit: Option<(PinRef, PinRef)>,
) -> Result<Vec<Action>, String> {
    let mut path = vec![];
    let mut cur = into;
    // Bounded so a malformed parent loop cannot hang.
    while let Some(gid) = cur {
        if path.contains(&gid) {
            break;
        }
        path.push(gid);
        cur = scratch.groups.get(&gid).and_then(|x| x.parent);
    }
    let mut out = vec![];
    for gid in path.into_iter().rev() {
        let old = scratch
            .groups
            .get(&gid)
            .ok_or("That group no longer exists.")?
            .clone();
        let mut new = old.clone();
        new.members.insert(node);
        if let Some((from, to)) = exit
            && new.exit == Some(from)
        {
            new.exit = Some(to);
        }
        let a = Action::SetGroup { old, new };
        a.apply(scratch).map_err(plain)?;
        out.push(a);
    }
    Ok(out)
}

/// The Layer With Mask that masks group `id`: the group's result, when that is a Layer With
/// Mask directly inside it.
pub fn masking_node(g: &Graph, id: GroupId) -> Option<NodeId> {
    let grp = g.groups.get(&id)?;
    let exit = grp.exit?;
    let is_mask = g.nodes.get(&exit.node)?.type_id == LAYER_WITH_MASK;
    (exit.pin == 0 && is_mask && grp.members.contains(&exit.node)).then_some(exit.node)
}

/// "Remove mask": undo what masking group `id` did, as one step. Its Layer With Mask goes,
/// the land it took in B is the group's result again and feeds what the mask fed, and a
/// Change Mask left with nothing to feed (from "Cut out another group") goes too.
pub fn unmask_group(g: &Graph, id: GroupId) -> Result<Action, String> {
    let m = masking_node(g, id).ok_or(NOT_MASKED)?;
    let out = PinRef { node: m, pin: 0 };
    let result = g
        .input_wire(PinRef { node: m, pin: 1 })
        .ok_or("Nothing is wired into the mask's B input, so there is no result to go back to.")?
        .from;
    let mut s = g.clone();
    let mut actions: Vec<Action> = g
        .groups
        .values()
        .filter(|x| x.exit == Some(out))
        .map(|old| {
            let mut new = old.clone();
            new.exit = Some(result);
            Action::SetGroup {
                old: old.clone(),
                new,
            }
        })
        .collect();
    if g.output == Some(m) {
        actions.push(Action::SetOutput {
            old: Some(m),
            new: Some(result.node),
        });
    }
    let fed: Vec<Wire> = g.wires.iter().filter(|w| w.from == out).copied().collect();
    actions.extend(fed.iter().map(|&wire| Action::Disconnect { wire }));
    for a in &actions {
        a.apply(&mut s).map_err(plain)?;
    }
    actions.extend(removal_steps(&mut s, &[m])?);
    actions.extend(fed.iter().map(|w| Action::Connect {
        wire: Wire {
            from: result,
            to: w.to,
        },
    }));
    checked(
        g,
        Action::Group {
            label: "Remove mask".into(),
            actions,
        },
    )
}

/// Change Masks (what "Cut out another group" adds) and Normalizes (what a height used as the
/// mask adds) that only fed the mask input of a Layer With Mask among `removed`: once those
/// go, nothing uses them.
pub fn left_over_cut_outs(g: &Graph, removed: &BTreeSet<NodeId>) -> Vec<NodeId> {
    g.nodes
        .values()
        .filter(|n| {
            (n.type_id == CHANGE_MASK || n.type_id == crate::height_mask::NORMALIZE)
                && !removed.contains(&n.id)
                && g.output != Some(n.id)
        })
        .filter(|n| {
            let mut outs = g.outputs_of(n.id).peekable();
            outs.peek().is_some()
                && outs.all(|w| {
                    removed.contains(&w.to.node)
                        && w.to.pin == MASK_INPUT
                        && g.nodes
                            .get(&w.to.node)
                            .is_some_and(|x| x.type_id == LAYER_WITH_MASK)
                })
        })
        .map(|n| n.id)
        .collect()
}

/// The steps that remove `ids`, then any Change Mask they leave over (`left_over_cut_outs`),
/// applied to `scratch` as they are made.
pub fn removal_steps(scratch: &mut Graph, ids: &[NodeId]) -> Result<Vec<Action>, String> {
    let set: BTreeSet<NodeId> = ids.iter().copied().collect();
    let left_over = left_over_cut_outs(scratch, &set);
    let mut out = vec![];
    for n in ids.iter().chain(&left_over) {
        if let Some(a) = Action::remove_node(scratch, *n) {
            a.apply(scratch).map_err(plain)?;
            out.push(a);
        }
    }
    Ok(out)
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

/// "Set result": make `exit`, an output on a node inside group `id`, the group's result. Each
/// group it sits in whose result was the old one follows, so the outer groups' results move
/// with it. One undoable step.
pub fn set_group_exit(g: &Graph, id: GroupId, exit: PinRef) -> Result<Action, String> {
    let grp = g.groups.get(&id).ok_or("That group no longer exists.")?;
    if !g.group_nodes(id).contains(&exit.node) {
        return Err("Choose an output on a node inside the group.".into());
    }
    let old_exit = grp.exit;
    if old_exit == Some(exit) {
        return Err("That is already this group's result.".into());
    }
    let actions: Vec<Action> = g
        .group_chain(Some(id))
        .into_iter()
        .filter_map(|gid| {
            let old = g.groups.get(&gid)?.clone();
            let follows = gid == id || (old_exit.is_some() && old.exit == old_exit);
            follows.then(|| {
                let mut new = old.clone();
                new.exit = Some(exit);
                Action::SetGroup { old, new }
            })
        })
        .collect();
    checked(
        g,
        Action::Group {
            label: "Set group result".into(),
            actions,
        },
    )
}

/// Return `a` if it applies cleanly to a copy of `g`, else a plain reason.
fn checked(g: &Graph, a: Action) -> Result<Action, String> {
    a.apply(&mut g.clone()).map_err(plain)?;
    Ok(a)
}

fn plain(e: GraphError) -> String {
    match e {
        GraphError::Cycle => MASK_CYCLE.into(),
        e => e.to_string(),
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
        let a = group_nodes(&g, &Registry::new(), "Middle", &ids[1..3]).unwrap();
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
        group_nodes(&g, &Registry::new(), "G", &ids[1..3])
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
        group_nodes(&g, &Registry::new(), "Water", &ids[1..])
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
        group_nodes(&g, &Registry::new(), "Gen", &ids)
            .unwrap()
            .apply(&mut g)
            .unwrap();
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
        group_nodes(&g, &Registry::new(), "Mesas", &ids[1..2])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        group_nodes(&g, &Registry::new(), "Dunes", &ids[2..3])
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
            Err(CUT_OUT_CYCLE.into())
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

    /// plane → warp → terrace → remap (the result); Outer = {warp, terrace, remap}, Inner =
    /// {terrace} and Tidy = {remap}, both inside Outer.
    fn nested() -> (Graph, Vec<NodeId>, [GroupId; 3]) {
        let (mut g, ids) = chain(&["plane", "warp", "terrace", "remap"]);
        g.output = Some(ids[3]);
        for (name, n) in [
            ("Outer", &ids[1..4]),
            ("Inner", &ids[2..3]),
            ("Tidy", &ids[3..4]),
        ] {
            group_nodes(&g, &Registry::new(), name, n)
                .unwrap()
                .apply(&mut g)
                .unwrap();
        }
        assert_eq!(g.groups[&GroupId(2)].parent, Some(GroupId(1)));
        assert_eq!(g.groups[&GroupId(3)].parent, Some(GroupId(1)));
        (g, ids, [GroupId(1), GroupId(2), GroupId(3)])
    }

    /// Apply `a`, check undo restores `before` exactly and redo gives the same graph again.
    fn round_trip(g: &mut Graph, a: &Action) {
        let before = g.clone();
        a.apply(g).unwrap();
        let after = g.clone();
        a.invert().apply(g).unwrap();
        let mut undone = g.clone();
        undone.next_id = before.next_id;
        assert_eq!(undone, before, "undo");
        a.apply(g).unwrap();
        assert_eq!(*g, after, "redo");
    }

    #[test]
    fn masking_inside_a_nested_group_adds_the_mask_at_every_level() {
        let reg = Registry::new();
        let (g0, ids, [outer, inner, _]) = nested();
        let mut g = g0.clone();
        let a = mask_group(&g, &reg, inner, None).unwrap();
        round_trip(&mut g, &a);
        let m = NodeId(g0.next_id);
        assert_eq!(g.group_of(m), Some(inner));
        assert!(g.group_nodes(outer).contains(&m));
        assert_eq!(g.groups[&inner].exit, Some(pin(m, 0)));
        assert_eq!(
            g.input_wire(pin(ids[3], 0)).map(|w| w.from),
            Some(pin(m, 0))
        );
        // A group whose result is also the result of the group it sits in (Tidy's remap is
        // Outer's result): both take the mask as their result.
        let mut g = g0.clone();
        let a = mask_group(&g, &reg, GroupId(3), None).unwrap();
        round_trip(&mut g, &a);
        assert_eq!(g.group_of(m), Some(GroupId(3)));
        assert_eq!(g.groups[&outer].exit, Some(pin(m, 0)));
        assert_eq!(g.output, Some(m));
    }

    #[test]
    fn setting_a_nested_groups_result_moves_its_parents_result_too() {
        let (mut g, ids, [outer, _, tidy]) = nested();
        // Deep = {remap} inside Tidy inside Outer: remap is the result of all three. A blur
        // after remap joins Deep.
        let deep = g.next_group_id();
        let mut d = Group::new(deep, "Deep", [ids[3]]);
        d.parent = Some(tidy);
        d.exit = Some(pin(ids[3], 0));
        Action::CreateGroup { group: d }.apply(&mut g).unwrap();
        let blur = g.add_node("blur", Params::new(), [0.0; 2]);
        g.connect(pin(ids[3], 0), pin(blur, 0)).unwrap();
        for a in join_group(&mut g.clone(), blur, Some(deep), None).unwrap() {
            a.apply(&mut g).unwrap();
        }
        assert_eq!(g.group_of(blur), Some(deep));
        // Setting Deep's result moves Tidy's and Outer's with it, in one undo step.
        let a = set_group_exit(&g, deep, pin(blur, 0)).unwrap();
        round_trip(&mut g, &a);
        for gid in [deep, tidy, outer] {
            assert_eq!(g.groups[&gid].exit, Some(pin(blur, 0)), "{gid:?}");
        }
        // Setting Tidy's moves Outer's but not Deep's, which sits inside it.
        let a = set_group_exit(&g, tidy, pin(ids[3], 0)).unwrap();
        let mut g2 = g.clone();
        round_trip(&mut g2, &a);
        assert_eq!(g2.groups[&outer].exit, Some(pin(ids[3], 0)));
        assert_eq!(g2.groups[&deep].exit, Some(pin(blur, 0)));
        // A parent whose result is something else keeps it.
        g.groups.get_mut(&outer).unwrap().exit = Some(pin(ids[2], 0));
        let a = set_group_exit(&g, deep, pin(ids[3], 0)).unwrap();
        a.apply(&mut g).unwrap();
        assert_eq!(g.groups[&tidy].exit, Some(pin(ids[3], 0)));
        assert_eq!(g.groups[&outer].exit, Some(pin(ids[2], 0)));
        // Refusals, in plain words.
        assert_eq!(
            set_group_exit(&g, deep, pin(ids[3], 0)),
            Err("That is already this group's result.".into())
        );
        assert_eq!(
            set_group_exit(&g, deep, pin(ids[1], 0)),
            Err("Choose an output on a node inside the group.".into())
        );
    }

    #[test]
    fn cutting_out_inside_a_nested_group_puts_both_new_nodes_at_their_levels() {
        let reg = Registry::new();
        let (mut g, ids, [outer, inner, tidy]) = nested();
        let first = g.next_id;
        let a = cut_out_group(&g, &reg, tidy, inner).unwrap();
        round_trip(&mut g, &a);
        let (change, lwm) = (NodeId(first), NodeId(first + 1));
        assert_eq!(g.group_of(change), Some(outer), "beside Tidy");
        assert_eq!(g.group_of(lwm), Some(tidy));
        assert_eq!(g.groups[&outer].exit, Some(pin(lwm, 0)));
        assert_eq!(
            g.input_wire(pin(change, 1)).map(|w| w.from),
            Some(pin(ids[2], 0))
        );
        // The other way round would loop, and says why in plain words.
        assert_eq!(
            cut_out_group(&g, &reg, inner, tidy),
            Err(CUT_OUT_CYCLE.into())
        );
    }

    #[test]
    fn removing_a_mask_restores_the_wiring_and_drops_its_cut_out() {
        let reg = Registry::new();
        let (g0, ids, [_, inner, tidy]) = nested();
        let mut g = g0.clone();
        mask_group(&g, &reg, inner, None)
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let un = unmask_group(&g, inner).unwrap();
        round_trip(&mut g, &un);
        g.next_id = g0.next_id;
        assert_eq!(g, g0, "as before the mask");
        // A cut-out: the Change Mask it added goes with the mask.
        let mut g = g0.clone();
        cut_out_group(&g, &reg, tidy, inner)
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let un = unmask_group(&g, tidy).unwrap();
        round_trip(&mut g, &un);
        g.next_id = g0.next_id;
        assert_eq!(g, g0, "the Change Mask is gone too");
        assert_eq!(unmask_group(&g, tidy), Err(NOT_MASKED.into()));
        let _ = ids;
    }

    #[test]
    fn a_change_mask_used_elsewhere_is_not_left_over() {
        let reg = Registry::new();
        let (mut g, ids, [_, inner, tidy]) = nested();
        let first = g.next_id;
        cut_out_group(&g, &reg, tidy, inner)
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let (change, lwm) = (NodeId(first), NodeId(first + 1));
        let gone = BTreeSet::from([lwm]);
        assert_eq!(left_over_cut_outs(&g, &gone), vec![change]);
        let other = g.add_node("blend", Params::new(), [0.0; 2]);
        g.connect(pin(change, 0), pin(other, 2)).unwrap();
        assert!(left_over_cut_outs(&g, &gone).is_empty());
        let _ = ids;
    }
}
