//! Group membership, what each item shows at a level, derived pins, frames and the group edits that build one undoable action.

use super::*;

/// `start` and the groups it sits in, innermost first.
pub(super) fn chain(g: &Graph, start: Option<GroupId>) -> Vec<GroupId> {
    let mut v = vec![];
    let mut cur = start;
    while let Some(id) = cur {
        // Bounded so a malformed parent loop read from disk cannot hang.
        if v.contains(&id) || v.len() > g.groups.len() {
            break;
        }
        v.push(id);
        cur = g.groups.get(&id).and_then(|x| x.parent);
    }
    v
}

/// The part of `chain` strictly inside `view`, or `None` when the chain is not inside it.
pub(super) fn inside_view(chain: &[GroupId], view: Option<GroupId>) -> Option<&[GroupId]> {
    match view {
        None => Some(chain),
        Some(v) => chain.iter().position(|&x| x == v).map(|i| &chain[..i]),
    }
}

pub(super) fn is_collapsed(g: &Graph, id: GroupId) -> bool {
    g.groups.get(&id).is_some_and(|x| x.collapsed)
}

/// How node `n` appears when the canvas shows `view` (`None` = the whole graph).
pub fn node_rep(g: &Graph, view: Option<GroupId>, n: NodeId) -> Rep {
    let ch = chain(g, g.group_of(n));
    let Some(inner) = inside_view(&ch, view) else {
        return Rep::Hidden;
    };
    match inner.iter().rev().find(|id| is_collapsed(g, **id)) {
        Some(c) => Rep::Collapsed(*c),
        None => Rep::Node(n),
    }
}

/// How group `id` appears when the canvas shows `view`.
pub fn group_rep(g: &Graph, view: Option<GroupId>, id: GroupId) -> Rep {
    let ch = chain(g, Some(id));
    match inside_view(&ch, view) {
        None | Some([]) => Rep::Hidden,
        Some(inner) => match inner.iter().rev().find(|x| is_collapsed(g, **x)) {
            Some(c) => Rep::Collapsed(*c),
            None => Rep::Expanded(id),
        },
    }
}

/// The pins a collapsed group shows: each is a real pin on a member node. Inputs are the
/// entry (if set) then every member input wired from outside the group; outputs are the exit
/// (if set) then every member output wired to outside.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DerivedPins {
    pub inputs: Vec<PinRef>,
    pub outputs: Vec<PinRef>,
}

pub fn derived_pins(g: &Graph, id: GroupId) -> DerivedPins {
    let Some(grp) = g.groups.get(&id) else {
        return DerivedPins::default();
    };
    let inside = g.group_nodes(id);
    let crossing_in: BTreeSet<PinRef> = g
        .wires
        .iter()
        .filter(|w| inside.contains(&w.to.node) && !inside.contains(&w.from.node))
        .map(|w| w.to)
        .collect();
    let crossing_out: BTreeSet<PinRef> = g
        .wires
        .iter()
        .filter(|w| inside.contains(&w.from.node) && !inside.contains(&w.to.node))
        .map(|w| w.from)
        .collect();
    let first_then = |first: Option<PinRef>, rest: BTreeSet<PinRef>| -> Vec<PinRef> {
        first
            .into_iter()
            .chain(rest.into_iter().filter(|p| Some(*p) != first))
            .collect()
    };
    // A masked group's Mask pin comes last, wired or not, so a mask can be wired into it.
    let mask = crate::masks_ui::mask_pin(g, id).filter(|m| grp.entry != Some(*m));
    let mut inputs = first_then(
        grp.entry,
        crossing_in
            .into_iter()
            .filter(|p| Some(*p) != mask)
            .collect(),
    );
    inputs.extend(mask);
    DerivedPins {
        inputs,
        outputs: first_then(grp.exit, crossing_out),
    }
}

/// Space around a frame's contents, and above them for its title bar.
pub const FRAME_PAD: f32 = 12.0;
pub const TITLE_H: f32 = 34.0;

/// The frame of every expanded group shown at `view`, from the rects of the items drawn last
/// frame. Nodes in `exclude` (being dragged) are left out so the frame does not follow them.
/// A frame holds its members, collapsed boxes inside it and the frames nested in it.
pub fn frame_rects(
    g: &Graph,
    view: Option<GroupId>,
    rects: &HashMap<Item, Rect>,
    exclude: &BTreeSet<NodeId>,
) -> BTreeMap<GroupId, Rect> {
    let mut expanded: Vec<(usize, GroupId)> = g
        .groups
        .keys()
        .filter(|id| group_rep(g, view, **id) == Rep::Expanded(**id))
        .map(|id| (chain(g, Some(*id)).len(), *id))
        .collect();
    // Deepest first, so a frame can include the frames nested in it.
    expanded.sort_by(|a, b| b.cmp(a));
    let mut frames: BTreeMap<GroupId, Rect> = BTreeMap::new();
    for (_, e) in expanded {
        let members = g.group_nodes(e);
        let mut r = Rect::NOTHING;
        for (item, rect) in rects {
            let inside = match *item {
                Item::Node(n) => {
                    !exclude.contains(&n)
                        && members.contains(&n)
                        && node_rep(g, view, n) == Rep::Node(n)
                }
                Item::Group(c) => c != e && g.group_within(c, e),
                Item::Header(_) => false,
            };
            if inside {
                r = r.union(*rect);
            }
        }
        for (c, fr) in &frames {
            if *c != e && g.group_within(*c, e) {
                r = r.union(*fr);
            }
        }
        if r.is_positive() {
            let mut f = r.expand(FRAME_PAD);
            f.min.y -= TITLE_H;
            frames.insert(e, f);
        }
    }
    frames
}

/// Where an expanded group's title bar sits: the top-left of its frame, or the group's
/// stored position when the frame is empty.
pub fn header_pos(frame: Option<&Rect>, pos: [f32; 2]) -> Pos2 {
    match frame {
        Some(f) => f.min + Vec2::new(FRAME_PAD / 2.0, 2.0),
        None => Pos2::new(pos[0], pos[1]),
    }
}

/// What dropping dragged nodes does to group membership: one undoable step (if anything
/// changes) and a note for the status bar when a drop was refused or cleared an entry.
#[derive(Debug, Default)]
pub struct Membership {
    pub action: Option<Action>,
    pub note: Option<String>,
}

/// The membership change after dropping `moved` nodes (each with its rect on the canvas
/// showing `view`), judged against `frames` as they were before the drag. A node whose centre
/// is dropped inside an expanded group's frame joins it; one leaves its group only when its
/// whole rect is outside that group's frame, so a nudge near the edge changes nothing. Only
/// moves of one level in, one level out, or into a sibling group count. A group never loses
/// its last member or its result node; a node that leaves as the entry clears the entry.
pub fn membership_change(
    g: &Graph,
    view: Option<GroupId>,
    moved: &[(NodeId, Rect)],
    frames: &BTreeMap<GroupId, Rect>,
) -> Membership {
    let parent_of = |x: Option<GroupId>| x.and_then(|x| g.groups.get(&x)).and_then(|x| x.parent);
    let mut work: BTreeMap<GroupId, Group> = BTreeMap::new();
    let mut lost: BTreeSet<GroupId> = BTreeSet::new();
    let mut gained: BTreeSet<GroupId> = BTreeSet::new();
    let mut note = None;
    for &(n, rect) in moved {
        if !g.nodes.contains_key(&n) {
            continue;
        }
        let cur = g.group_of(n);
        let target = frames
            .iter()
            .filter(|(_, r)| r.contains(rect.center()))
            .max_by_key(|(id, _)| chain(g, Some(**id)).len())
            .map(|(id, _)| *id)
            .or(view);
        if target == cur {
            continue;
        }
        let into = target.is_some() && parent_of(target) == cur;
        let out = cur.is_some() && parent_of(cur) == target;
        let sideways = cur.is_some() && target.is_some() && parent_of(cur) == parent_of(target);
        if !(into || out || sideways) {
            continue;
        }
        if let (Some(h), true) = (cur, out || sideways) {
            let clearly_out = frames.get(&h).is_some_and(|f| !f.intersects(rect));
            if !clearly_out {
                continue;
            }
            let Some(home) = g.groups.get(&h) else {
                continue;
            };
            let grp = work.entry(h).or_insert_with(|| home.clone());
            if grp.members.len() <= 1 {
                continue;
            }
            if grp.exit.is_some_and(|p| p.node == n) {
                note = Some("This node is the group's result; set another result first.".into());
                continue;
            }
            grp.members.remove(&n);
            if grp.entry.is_some_and(|p| p.node == n) {
                grp.entry = None;
                note = Some(format!(
                    "“{}” has no land input now. Right-click it and choose Set entry… to pick one.",
                    display_name(grp)
                ));
            }
            lost.insert(h);
        }
        if let (Some(t), true) = (target, into || sideways)
            && let Some(dest) = g.groups.get(&t)
        {
            work.entry(t)
                .or_insert_with(|| dest.clone())
                .members
                .insert(n);
            gained.insert(t);
        }
    }
    // Members leave first, so they are back at the level the groups they join sit at.
    let order = lost
        .iter()
        .chain(gained.iter().filter(|t| !lost.contains(t)));
    let actions: Vec<Action> = order
        .filter_map(|id| {
            let new = work.get(id)?.clone();
            let old = g.groups.get(id)?.clone();
            (new != old).then_some(Action::SetGroup { old, new })
        })
        .collect();
    let action = match actions.len() {
        0 => None,
        1 => actions.into_iter().next(),
        _ => Some(Action::Group {
            label: "Change group members".into(),
            actions,
        }),
    };
    Membership {
        action: action.filter(|a| a.apply(&mut g.clone()).is_ok()),
        note,
    }
}

/// The breadcrumb from the whole graph down to `view`: (level, name), outermost first.
pub fn breadcrumb(g: &Graph, view: Option<GroupId>) -> Vec<(Option<GroupId>, String)> {
    let mut ch = chain(g, view);
    ch.reverse();
    let mut v = vec![(None, "Graph".to_string())];
    v.extend(ch.into_iter().filter_map(|id| {
        g.groups
            .get(&id)
            .map(|grp| (Some(id), display_name(grp).to_string()))
    }));
    v
}

/// "Group N" with the smallest N not already used.
pub fn next_group_name(g: &Graph) -> String {
    let used: BTreeSet<&str> = g.groups.values().map(|x| x.name.as_str()).collect();
    (1..)
        .map(|n| format!("Group {n}"))
        .find(|name| !used.contains(name.as_str()))
        .unwrap_or_default()
}

/// One undoable step that removes group `id`, the groups inside it, and every node in them,
/// with a Change Mask that only fed a mask among them (from "Cut out another group").
pub fn delete_group_and_nodes(g: &Graph, id: GroupId) -> Result<Action, String> {
    if !g.groups.contains_key(&id) {
        return Err("That group no longer exists.".into());
    }
    let mut scratch = g.clone();
    let mut inner: Vec<(usize, GroupId)> = g
        .groups
        .keys()
        .filter(|c| g.group_within(**c, id))
        .map(|c| (chain(g, Some(*c)).len(), *c))
        .collect();
    inner.sort_by(|a, b| b.cmp(a));
    let mut actions = vec![];
    for (_, c) in inner {
        let a = Action::DeleteGroup {
            group: scratch.groups[&c].clone(),
        };
        a.apply(&mut scratch).map_err(|e| e.to_string())?;
        actions.push(a);
    }
    let nodes: Vec<NodeId> = g.group_nodes(id).into_iter().collect();
    actions.extend(tir_core::groups::removal_steps(&mut scratch, &nodes)?);
    Ok(Action::Group {
        label: "Delete group".into(),
        actions,
    })
}

/// The steps that move freshly added, ungrouped `ids` into `view` (through each group above
/// it, outermost first), applied to `scratch` as they are made.
pub(super) fn adopt(
    scratch: &mut Graph,
    ids: &BTreeSet<NodeId>,
    view: Option<GroupId>,
) -> Vec<Action> {
    let mut path = chain(scratch, view);
    path.reverse();
    let mut out = vec![];
    for gid in path {
        let Some(old) = scratch.groups.get(&gid).cloned() else {
            break;
        };
        let mut new = old.clone();
        new.members.extend(ids.iter().copied());
        let a = Action::SetGroup { old, new };
        if a.apply(scratch).is_err() {
            break;
        }
        out.push(a);
    }
    out
}

/// Make an insert (nodes added, then optionally a new group) land inside `view`: the new
/// nodes join the group being looked inside, and a new group becomes its child.
pub fn place_in_view(g: &Graph, action: Action, view: Option<GroupId>) -> Result<Action, String> {
    if view.is_none() {
        return Ok(action);
    }
    let (label, mut actions) = match action {
        Action::Group { label, actions } => (label, actions),
        a => (a.describe(), vec![a]),
    };
    let create = match actions.last() {
        Some(Action::CreateGroup { .. }) => actions.pop(),
        _ => None,
    };
    let mut scratch = g.clone();
    let mut ids = BTreeSet::new();
    for a in &actions {
        a.apply(&mut scratch).map_err(|e| e.to_string())?;
        if let Action::AddNode { node } = a {
            ids.insert(node.id);
        }
    }
    actions.extend(adopt(&mut scratch, &ids, view));
    if let Some(Action::CreateGroup { mut group }) = create {
        group.parent = view;
        actions.push(Action::CreateGroup { group });
    }
    let out = Action::Group { label, actions };
    out.apply(&mut g.clone()).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Frame colours: the colour-blind-safe set the canvas uses, muted, with plain names.
pub const COLOURS: [(&str, [u8; 3]); 8] = [
    ("Slate", [96, 128, 160]),
    ("Blue", [0, 114, 178]),
    ("Sky", [86, 180, 233]),
    ("Green", [0, 158, 115]),
    ("Yellow", [240, 228, 66]),
    ("Orange", [230, 159, 0]),
    ("Red", [213, 94, 0]),
    ("Pink", [204, 121, 167]),
];

pub fn group_colour(grp: &Group) -> Color32 {
    Color32::from_rgb(grp.colour[0], grp.colour[1], grp.colour[2])
}
