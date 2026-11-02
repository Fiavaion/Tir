//! Groups on the canvas: what each node and group shows as at the current level (a node, a
//! collapsed box, an expanded frame, or nothing), the pins a collapsed box derives from the
//! wires crossing its edge, frames, drag-to-change-membership, the breadcrumb, and the group
//! commands (⌘G, ⇧⌘G, rename, colour, set entry, delete, insert a Scene as a group).
//!
//! Groups are membership only: nodes and wires stay in the flat graph and every edit is one
//! undoable action from `tir_core::groups` or `Action::SetGroup`.

use crate::{Core, Mode, TirApp};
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

/// What each mode may do with groups. Every mode may look inside a group, collapse and
/// expand it, and edit the nodes in it (Learning as Standard does); changing the groups
/// themselves is Advanced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupOp {
    /// Make, ungroup, rename, recolour, change members, set entry, delete, insert as group.
    Edit,
}

/// Advanced edits groups.
pub fn allowed(mode: Mode, op: GroupOp) -> bool {
    match op {
        GroupOp::Edit => mode == Mode::Advanced,
    }
}

/// `start` and the groups it sits in, innermost first.
fn chain(g: &Graph, start: Option<GroupId>) -> Vec<GroupId> {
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
fn inside_view(chain: &[GroupId], view: Option<GroupId>) -> Option<&[GroupId]> {
    match view {
        None => Some(chain),
        Some(v) => chain.iter().position(|&x| x == v).map(|i| &chain[..i]),
    }
}

fn is_collapsed(g: &Graph, id: GroupId) -> bool {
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
            let grp = work.entry(h).or_insert_with(|| g.groups[&h].clone());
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
        if let (Some(t), true) = (target, into || sideways) {
            work.entry(t)
                .or_insert_with(|| g.groups[&t].clone())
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

fn display_name(grp: &Group) -> &str {
    if grp.name.trim().is_empty() {
        "Group"
    } else {
        &grp.name
    }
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
fn adopt(scratch: &mut Graph, ids: &BTreeSet<NodeId>, view: Option<GroupId>) -> Vec<Action> {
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

/// Canvas state that is not part of the project: which level is shown, what is selected or
/// being renamed, and last frame's layout.
#[derive(Default)]
pub struct CanvasView {
    /// The group being looked inside; `None` shows the whole graph.
    pub view: Option<GroupId>,
    pub selected_group: Option<GroupId>,
    /// Nodes selected on the canvas (shift-click or shift-drag), for ⌘G.
    pub selection: Vec<NodeId>,
    pub renaming: Option<(GroupId, String)>,
    pub confirm_delete: Option<GroupId>,
    /// Built with the snarl: each collapsed group's pins and the snarl id of every item.
    pub pins: HashMap<GroupId, DerivedPins>,
    pub sids: HashMap<Item, egui_snarl::NodeId>,
    /// Last frame's rect of every item, in graph coordinates.
    pub rects: HashMap<Item, Rect>,
    pub frames: BTreeMap<GroupId, Rect>,
    /// Nodes moved during the current drag (moves and membership are applied on release).
    pub dragging: BTreeSet<NodeId>,
    /// Collapsed boxes moved during the current drag.
    pub dragged_boxes: BTreeSet<GroupId>,
    /// The frames as they were when the current drag began, to judge membership against.
    pub drag_frames: Option<BTreeMap<GroupId, Rect>>,
    /// An expanded group being moved by its title bar, and how far so far.
    pub header_drag: Option<(GroupId, Vec2)>,
    /// What the snarl was built for: structure revision and level.
    pub built: Option<(u64, Option<GroupId>)>,
    /// Graph-space rect to bring into view on the next frame.
    pub look_at: Option<Rect>,
    /// The project this view belongs to (`Core::load_count`).
    pub loaded: u64,
    /// The selected node as last seen, to notice a node being selected elsewhere.
    pub seen_selected: Option<NodeId>,
    presets: Option<(std::time::Instant, Vec<PathBuf>)>,
    /// "Cut out another group…" choices and the (project, edit, group) they were made for.
    pub cut_out_cache: Option<((u64, u64, GroupId), crate::masks_ui::CutOutChoices)>,
}

impl CanvasView {
    /// Show only what is inside `view` (or the whole graph) and frame it.
    pub fn enter(&mut self, g: &Graph, view: Option<GroupId>) {
        self.view = view;
        self.selected_group = None;
        self.renaming = None;
        self.dragging.clear();
        self.dragged_boxes.clear();
        self.drag_frames = None;
        self.header_drag = None;
        let nodes: Vec<NodeId> = match view {
            Some(v) => g.group_nodes(v).into_iter().collect(),
            None => g.nodes.keys().copied().collect(),
        };
        let r = nodes
            .iter()
            .filter_map(|n| g.nodes.get(n))
            .map(|n| Rect::from_min_size(Pos2::new(n.pos[0], n.pos[1]), Vec2::new(180.0, 140.0)))
            .fold(Rect::NOTHING, |a, b| a.union(b));
        self.look_at = r.is_positive().then_some(r);
    }

    /// Start fresh for the project loaded as `load_count`.
    pub fn reset(&mut self, load_count: u64) {
        *self = CanvasView {
            loaded: load_count,
            presets: self.presets.take(),
            ..CanvasView::default()
        };
    }

    /// Forget a level, selection or rename that no longer exists (after undo, or a new project).
    pub fn validate(&mut self, g: &Graph) {
        if self.view.is_some_and(|v| !g.groups.contains_key(&v)) {
            self.view = None;
        }
        if self
            .selected_group
            .is_some_and(|v| !g.groups.contains_key(&v))
        {
            self.selected_group = None;
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|(v, _)| !g.groups.contains_key(v))
        {
            self.renaming = None;
        }
    }
}

/// Give a symbol-only button a spoken name.
fn named(r: egui::Response, name: &str) -> egui::Response {
    let name = name.to_string();
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.clone()));
    r
}

fn node_label(core: &Core, n: NodeId) -> String {
    core.graph()
        .nodes
        .get(&n)
        .and_then(|node| core.registry.schema(&node.type_id))
        .map(|s| s.label.clone())
        .unwrap_or_else(|| "?".into())
}

/// The schema of input `p` (what it accepts, whether it takes a Mask only).
pub(crate) fn input_schema(core: &Core, p: PinRef) -> Option<tir_core::PinSchema> {
    core.graph()
        .nodes
        .get(&p.node)
        .and_then(|n| core.registry.schema(&n.type_id))
        .and_then(|s| s.inputs.get(p.pin as usize))
        .cloned()
}

/// Name and kind of a pin on a node.
pub(crate) fn pin_info(core: &Core, p: PinRef, input: bool) -> (String, DataKind) {
    core.graph()
        .nodes
        .get(&p.node)
        .and_then(|n| core.registry.schema(&n.type_id))
        .and_then(|s| {
            if input { &s.inputs } else { &s.outputs }
                .get(p.pin as usize)
                .map(|x| (x.name.clone(), x.kind))
        })
        .unwrap_or(("?".into(), DataKind::Height))
}

/// Label and tooltip of a collapsed group's derived pin.
pub(crate) fn derived_pin_label(
    core: &Core,
    grp: &Group,
    p: PinRef,
    input: bool,
) -> (String, String) {
    let (pin, _) = pin_info(core, p, input);
    let node = node_label(core, p.node);
    if input && grp.entry == Some(p) {
        (
            "▶ Land in".into(),
            format!("Where the land underneath enters this group ({node} › {pin})."),
        )
    } else if input && crate::masks_ui::mask_pin(core.graph(), grp.id) == Some(p) {
        (
            "Mask".into(),
            "Where this group applies: white keeps its result, black keeps the land \
             underneath. Wire any mask here; a height also works and is scaled to 0–1 first."
                .into(),
        )
    } else if !input && grp.exit == Some(p) {
        (
            "Result ▶".into(),
            format!("This group's result ({node} › {pin})."),
        )
    } else {
        (
            format!("{node} › {pin}"),
            format!("Wired to {node} › {pin} inside this group."),
        )
    }
}

fn set_group(core: &mut Core, new: Group) {
    if let Some(old) = core.project.graph.groups.get(&new.id).cloned()
        && old != new
    {
        core.pending.push(Action::SetGroup { old, new });
    }
}

pub(crate) fn set_collapsed(core: &mut Core, cv: &CanvasView, id: GroupId, collapsed: bool) {
    let Some(mut new) = core.project.graph.groups.get(&id).cloned() else {
        return;
    };
    new.collapsed = collapsed;
    if collapsed && let Some(f) = cv.frames.get(&id) {
        new.pos = [f.min.x, f.min.y];
    }
    set_group(core, new);
}

fn commit_rename(core: &mut Core, id: GroupId, name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    if let Some(mut new) = core.project.graph.groups.get(&id).cloned() {
        new.name = name.into();
        set_group(core, new);
    }
}

/// The title bar of a collapsed box (`boxed`) or an expanded frame: collapse toggle, name
/// (double-click to look inside; Rename is in the right-click menu) and Open.
pub(crate) fn group_header(
    core: &mut Core,
    cv: &mut CanvasView,
    id: GroupId,
    boxed: bool,
    read_only: bool,
    ui: &mut Ui,
) {
    let Some(grp) = core.graph().groups.get(&id).cloned() else {
        return;
    };
    let mode = core.mode;
    if !read_only {
        let (sym, name) = if boxed {
            ("+", "Expand group")
        } else {
            ("-", "Collapse group")
        };
        let r = named(ui.small_button(sym), name).on_hover_text(name);
        if r.clicked() {
            set_collapsed(core, cv, id, !boxed);
        }
    }
    let editing = allowed(mode, GroupOp::Edit) && !read_only;
    match cv.renaming.as_mut() {
        Some((rid, buf)) if *rid == id && editing => {
            let r = ui.add(
                egui::TextEdit::singleline(buf)
                    .desired_width(140.0)
                    .hint_text("Group name"),
            );
            r.request_focus();
            let (enter, escape) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Enter),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if escape {
                cv.renaming = None;
            } else if enter || r.lost_focus() {
                let name = buf.clone();
                cv.renaming = None;
                commit_rename(core, id, &name);
            }
        }
        _ => {
            let r = ui
                .add(
                    egui::Label::new(egui::RichText::new(display_name(&grp)).strong())
                        .sense(egui::Sense::click()),
                )
                .on_hover_text(if editing {
                    "A group of nodes. Double-click to look inside; right-click to rename it \
                     and more."
                } else {
                    "A group of nodes. Double-click to look inside; right-click for more."
                });
            if r.clicked() {
                cv.selected_group = Some(id);
                core.selected = None;
            }
            if r.double_clicked() {
                cv.enter(core.graph(), Some(id));
            }
        }
    }
    if grp.hidden {
        ui.label(egui::RichText::new("hidden").weak())
            .on_hover_text("Hidden in the Outliner: this group's nodes cook as if bypassed.");
    }
    if grp.locked {
        ui.label(egui::RichText::new("locked").weak())
            .on_hover_text("Locked in the Outliner: its nodes cannot be changed.");
    }
    let r = ui
        .small_button("Open")
        .on_hover_text("Look inside this group: show only its nodes");
    if r.clicked() {
        cv.enter(core.graph(), Some(id));
    }
}

/// The body of a collapsed box: its result's thumbnail, size, and the promoted sliders whose
/// node is inside it.
pub(crate) fn group_body(core: &mut Core, cv: &mut CanvasView, id: GroupId, ui: &mut Ui) {
    let g = core.graph();
    let Some(grp) = g.groups.get(&id) else {
        return;
    };
    let members = g.group_nodes(id);
    let count = members.len();
    let thumb = grp.exit.and_then(|p| core.thumbs.get(&p.node)).cloned();
    let mut open = false;
    if let Some(t) = thumb {
        let r = ui
            .add(
                egui::Image::new(&t)
                    .fit_to_exact_size(egui::vec2(96.0, 96.0))
                    .sense(egui::Sense::click()),
            )
            .on_hover_text("This group's result. Double-click to look inside.");
        open |= r.double_clicked();
    }
    let r = ui
        .add(
            egui::Label::new(
                egui::RichText::new(if count == 1 {
                    "1 node".to_string()
                } else {
                    format!("{count} nodes")
                })
                .weak(),
            )
            .sense(egui::Sense::click()),
        )
        .on_hover_text("Double-click to look inside.");
    open |= r.double_clicked();
    if open {
        cv.enter(core.graph(), Some(id));
    }
    let promoted: Vec<tir_core::Promoted> = core
        .project
        .promoted
        .iter()
        .filter(|p| members.contains(&p.node))
        .cloned()
        .collect();
    if core.replay.is_some() {
        return;
    }
    for p in promoted {
        group_slider(core, &p, ui);
    }
}

/// One promoted slider on a collapsed box.
fn group_slider(core: &mut Core, p: &tir_core::Promoted, ui: &mut Ui) {
    use tir_core::{ParamKind, ParamValue};
    let Some(node) = core.project.graph.nodes.get(&p.node) else {
        return;
    };
    let Some(ps) = core
        .registry
        .schema(&node.type_id)
        .and_then(|s| s.param_schema(&p.param))
        .cloned()
    else {
        return;
    };
    let mut v = ps.clamp(
        node.params
            .get(&p.param)
            .cloned()
            .unwrap_or_else(|| ps.default_value()),
    );
    let help = if p.help.is_empty() {
        ps.help.clone()
    } else {
        p.help.clone()
    };
    let locked = core.project.graph.is_locked(p.node);
    let changed =
        crate::sliders::unless_locked(ui, locked, core.mode, |ui| match (&ps.kind, &mut v) {
            (ParamKind::Seed { .. }, ParamValue::Int(i)) => {
                ui.horizontal(|ui| {
                    ui.label(&p.label);
                    ui.add(egui::DragValue::new(i)).changed()
                })
                .inner
            }
            (ParamKind::Int { .. }, ParamValue::Int(i)) => ui
                .add(egui::Slider::new(i, p.min as i32..=p.max as i32).text(&p.label))
                .changed(),
            (ParamKind::Bool { .. }, ParamValue::Bool(b)) => ui.checkbox(b, &p.label).changed(),
            (ParamKind::Enum { options, .. }, ParamValue::Enum(s)) => crate::panels::enum_combo(
                ui,
                egui::Id::new(("group-slider", p.node, &p.param)),
                &p.label,
                options,
                s,
            ),
            (_, ParamValue::Float(f)) => {
                let log = matches!(ps.kind, ParamKind::Float { log: true, .. }) && p.min > 0.0;
                ui.add(
                    egui::Slider::new(f, p.min..=p.max)
                        .logarithmic(log)
                        .suffix(p.unit.suffix())
                        .text(&p.label),
                )
                .on_hover_text(&help)
                .changed()
            }
            _ => false,
        });
    if changed {
        core.set_param(p.node, &p.param, v);
    }
}

/// Right-click menu of a group (box or frame title).
pub(crate) fn group_menu(
    core: &mut Core,
    cv: &mut CanvasView,
    id: GroupId,
    read_only: bool,
    ui: &mut Ui,
) {
    let Some(grp) = core.graph().groups.get(&id).cloned() else {
        return;
    };
    cv.selected_group = Some(id);
    if ui
        .button("Open group")
        .on_hover_text("Look inside this group: show only its nodes")
        .clicked()
    {
        cv.enter(core.graph(), Some(id));
        ui.close();
    }
    if !read_only {
        let label = if grp.collapsed { "Expand" } else { "Collapse" };
        if ui.button(label).clicked() {
            set_collapsed(core, cv, id, !grp.collapsed);
            ui.close();
        }
    }
    if !allowed(core.mode, GroupOp::Edit) || read_only {
        if !read_only {
            ui.label(
                egui::RichText::new("Switch to Advanced mode (View menu) to change groups.").weak(),
            );
        }
        return;
    }
    if ui
        .button("Rename")
        .on_hover_text("Type a new name in the group's title bar")
        .clicked()
    {
        cv.renaming = Some((id, grp.name.clone()));
        ui.close();
    }
    ui.menu_button("Colour", |ui| {
        for (name, rgb) in COLOURS {
            let c = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            let mark = if grp.colour == rgb { "⚫ " } else { "■ " };
            let r = ui.button(egui::RichText::new(format!("{mark}{name}")).color(c));
            if r.clicked() {
                let mut new = grp.clone();
                new.colour = rgb;
                set_group(core, new);
                ui.close();
            }
        }
    });
    ui.menu_button("Set entry…", |ui| {
        entry_menu(core, &grp, ui);
    })
    .response
    .on_hover_text(
        "Choose the input inside the group where the land underneath comes in. \
         Then wire your land into the group's ▶ Land in pin.",
    );
    crate::masks_ui::group_menu_items(core, cv, id, ui);
    ui.separator();
    if ui
        .button(format!("Ungroup   Shift+{}G", crate::platform::CMD))
        .on_hover_text("Remove the group; its nodes stay where they are")
        .clicked()
    {
        ungroup(core, id);
        ui.close();
    }
    if ui.button("Delete group and its nodes…").clicked() {
        cv.confirm_delete = Some(id);
        ui.close();
    }
}

/// Every land (Height) input on a node inside the group, to choose the entry from.
fn entry_menu(core: &mut Core, grp: &Group, ui: &mut Ui) {
    let g = core.graph();
    let inside = g.group_nodes(grp.id);
    let mut choices: Vec<(PinRef, String)> = vec![];
    for &n in &inside {
        let Some(schema) = g
            .nodes
            .get(&n)
            .and_then(|node| core.registry.schema(&node.type_id))
        else {
            continue;
        };
        for (i, pin) in schema.inputs.iter().enumerate() {
            if pin.kind == DataKind::Height {
                choices.push((
                    PinRef {
                        node: n,
                        pin: i as u16,
                    },
                    format!("{} › {}", schema.label, pin.name),
                ));
            }
        }
    }
    if choices.is_empty() {
        ui.label("No node inside takes land in.");
        return;
    }
    for (pin, label) in choices {
        let mark = if grp.entry == Some(pin) { "✔ " } else { "" };
        if ui
            .button(format!("{mark}{label}"))
            .on_hover_text(
                "A wire from inside the group into this input is removed; a wire from \
                 outside is kept.",
            )
            .clicked()
        {
            let g = core.graph();
            let land = g
                .input_wire(pin)
                .map(|w| w.from)
                .filter(|from| !inside.contains(&from.node));
            match tir_core::groups::set_group_entry(g, grp.id, pin, land) {
                Ok(a) => core.pending.push(a),
                Err(e) => core.status = e,
            }
            ui.close();
        }
    }
}

fn sentence(e: &str) -> String {
    let mut c = e.chars();
    let mut s = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    };
    if !s.ends_with('.') {
        s.push('.');
    }
    s
}

pub(crate) fn ungroup(core: &mut Core, id: GroupId) {
    match tir_core::groups::ungroup(&core.project.graph, id) {
        Ok(a) => core.pending.push(a),
        Err(e) => core.status = sentence(&e),
    }
}

/// ⌘G and Edit > Group: group the selected nodes under a default name.
pub(crate) fn group_selection(app: &mut TirApp) {
    if !allowed(app.core.mode, GroupOp::Edit) || app.core.replay.is_some() {
        return;
    }
    let mut ids: Vec<NodeId> = app.canvas.selection.clone();
    if let Some(n) = app.core.selected
        && !ids.contains(&n)
    {
        ids.push(n);
    }
    if ids.is_empty() {
        app.core.status = format!(
            "Select nodes first (shift-click them, or shift-drag around them), then press {}G.",
            crate::platform::CMD
        );
        return;
    }
    let g = &app.core.project.graph;
    let name = next_group_name(g);
    let id = g.next_group_id();
    match tir_core::groups::group_nodes(g, &app.core.registry, &name, &ids) {
        Ok(a) => {
            app.core.apply(a);
            app.canvas.selected_group = Some(id);
            app.core.status = format!("Grouped {} nodes as {name}.", ids.len());
        }
        Err(e) => app.core.status = sentence(&e),
    }
}

/// ⇧⌘G and Edit > Ungroup: the selected group, or the group of the selected node.
pub(crate) fn ungroup_selection(app: &mut TirApp) {
    if !allowed(app.core.mode, GroupOp::Edit) || app.core.replay.is_some() {
        return;
    }
    let target = app.canvas.selected_group.or_else(|| {
        app.core
            .selected
            .and_then(|n| app.core.project.graph.group_of(n))
    });
    match target {
        Some(id) => {
            ungroup(&mut app.core, id);
            app.canvas.selected_group = None;
        }
        None => app.core.status = "Select a group first.".into(),
    }
}

/// ⌘G and ⇧⌘G (Advanced). Shift+⌘G is read first so ⌘G does not take it.
pub(crate) fn shortcuts(app: &mut TirApp, ctx: &egui::Context) {
    use egui::{Key, Modifiers};
    if !allowed(app.core.mode, GroupOp::Edit) || ctx.egui_wants_keyboard_input() {
        return;
    }
    let (ungroup, group) = ctx.input_mut(|i| {
        let u = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::G);
        (u, !u && i.consume_key(Modifiers::COMMAND, Key::G))
    });
    if ungroup {
        ungroup_selection(app);
    }
    if group {
        group_selection(app);
    }
}

/// Delete with a group selected: ask first. True when a group was selected (the key is
/// handled), so the node delete does not run too.
pub(crate) fn ask_delete_group(app: &mut TirApp) -> bool {
    let Some(id) = app.canvas.selected_group else {
        return false;
    };
    if allowed(app.core.mode, GroupOp::Edit) {
        app.canvas.confirm_delete = Some(id);
    } else {
        app.core.status = "Switch to Advanced mode (View menu) to change groups.".into();
    }
    true
}

/// The "Delete the group and its N nodes?" question.
pub(crate) fn delete_dialog(app: &mut TirApp, ctx: &egui::Context) {
    let Some(id) = app.canvas.confirm_delete else {
        return;
    };
    let g = &app.core.project.graph;
    let Some(grp) = g.groups.get(&id) else {
        app.canvas.confirm_delete = None;
        return;
    };
    let n = g.group_nodes(id).len();
    let name = display_name(grp).to_string();
    let mut choice = None;
    let modal = egui::Modal::new(egui::Id::new("delete-group")).show(ctx, |ui| {
        ui.heading(format!("Delete the group and its {n} nodes?"));
        ui.label(format!(
            "“{name}” and every node inside it are removed. Undo ({}Z) brings them back.",
            crate::platform::CMD
        ));
        ui.horizontal(|ui| {
            if ui.button("Delete group and nodes").clicked() {
                choice = Some(true);
            }
            if ui
                .button("Ungroup only")
                .on_hover_text("Keep the nodes and remove just the group")
                .clicked()
            {
                choice = Some(false);
            }
            if ui.button("Cancel").clicked() {
                choice = None;
                app.canvas.confirm_delete = None;
            }
        });
    });
    if modal.should_close() {
        app.canvas.confirm_delete = None;
    }
    match choice {
        Some(true) => {
            match delete_group_and_nodes(&app.core.project.graph, id) {
                Ok(a) => {
                    let gone = app.core.project.graph.group_nodes(id);
                    app.core.apply(a);
                    if app.core.selected.is_some_and(|s| gone.contains(&s)) {
                        app.core.selected = None;
                    }
                    if app.core.solo.is_some_and(|s| gone.contains(&s)) {
                        app.core.solo = None;
                    }
                }
                Err(e) => app.core.status = sentence(&e),
            }
            app.canvas.confirm_delete = None;
            app.canvas.selected_group = None;
        }
        Some(false) => {
            ungroup(&mut app.core, id);
            app.canvas.confirm_delete = None;
            app.canvas.selected_group = None;
        }
        None => {}
    }
}

/// "Graph › River Gorge › Banks": click a level to go back up to it.
pub(crate) fn breadcrumb_bar(app: &mut TirApp, ui: &mut Ui) {
    if app.canvas.view.is_none() {
        return;
    }
    let crumbs = breadcrumb(app.core.graph(), app.canvas.view);
    let mut go = None;
    ui.horizontal(|ui| {
        let last = crumbs.len() - 1;
        for (i, (level, name)) in crumbs.iter().enumerate() {
            if i > 0 {
                ui.label("›");
            }
            if i == last {
                ui.label(egui::RichText::new(name).strong());
            } else if ui
                .link(name)
                .on_hover_text(if level.is_none() {
                    "Back to the whole graph"
                } else {
                    "Back up to this group"
                })
                .clicked()
            {
                go = Some(*level);
            }
        }
        ui.label(
            egui::RichText::new("  Showing only the nodes inside this group.")
                .weak()
                .small(),
        );
    });
    if let Some(level) = go {
        app.canvas.enter(app.core.graph(), level);
    }
}

fn scene_list() -> &'static [(&'static str, &'static str, &'static str)] {
    static LIST: std::sync::OnceLock<Vec<(&str, &str, &str)>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        tir_learn::all_scenes()
            .into_iter()
            .map(|s| (s.slug, s.name, s.group))
            .collect()
    })
}

/// Where an insert comes from.
enum Source {
    Scene(&'static str),
    Recipe(&'static str, &'static str),
    Preset(PathBuf),
}

/// The "Scenes…" submenu of the add-node menu (Advanced): copy a Scene, Recipe or one of My
/// Presets into this graph as one collapsed group at `pos`.
pub(crate) fn insert_menu(core: &mut Core, cv: &mut CanvasView, pos: Pos2, ui: &mut Ui) {
    let mut pick = None;
    ui.menu_button("Scenes…", |ui| {
        ui.label(
            egui::RichText::new(
                "Add a whole landscape as one group. Its colour and export nodes are left out.",
            )
            .weak()
            .small(),
        );
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| {
                let mut last_group = "";
                for &(slug, name, group) in scene_list() {
                    if group != last_group {
                        ui.label(egui::RichText::new(group).strong());
                        last_group = group;
                    }
                    if ui.button(name).clicked() {
                        pick = Some(Source::Scene(slug));
                    }
                }
                ui.separator();
                ui.label(egui::RichText::new("Recipes").strong());
                for r in tir_learn::all_recipes() {
                    if ui.button(r.name).on_hover_text(r.description).clicked() {
                        pick = Some(Source::Recipe(r.slug, r.name));
                    }
                }
                let stale = cv
                    .presets
                    .as_ref()
                    .is_none_or(|(t, _)| t.elapsed().as_secs() > 3);
                if stale {
                    cv.presets = Some((
                        std::time::Instant::now(),
                        crate::presets::scan_presets(&crate::presets::presets_root()),
                    ));
                }
                let presets = cv.presets.as_ref().map(|p| p.1.clone()).unwrap_or_default();
                if !presets.is_empty() {
                    ui.separator();
                    ui.label(egui::RichText::new("My Presets").strong());
                    for dir in presets {
                        let name = dir
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if ui.button(&name).clicked() {
                            pick = Some(Source::Preset(dir));
                        }
                    }
                }
            });
    });
    let Some(src) = pick else {
        return;
    };
    let g = &core.project.graph;
    let p = [pos.x, pos.y];
    let sinks = &tir_core::groups::SCENE_SINKS;
    let made = match src {
        Source::Scene(slug) => tir_learn::insert_scene_as_group(g, slug, p),
        Source::Recipe(slug, name) => tir_learn::insert_recipe_as_group(g, slug, name, p),
        Source::Preset(dir) => {
            let name = dir
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            std::fs::read_to_string(dir.join("graph.toml"))
                .map_err(|e| e.to_string())
                .and_then(|t| tir_project::graph_from_toml(&t).map_err(|e| format!("{e:#}")))
                .and_then(|src| tir_core::groups::insert_as_group(g, &src, sinks, &name, p))
        }
    };
    let id = g.next_group_id();
    match made.and_then(|a| place_in_view(g, a, cv.view)) {
        Ok(a) => {
            core.pending.push(a);
            cv.selected_group = Some(id);
            core.status = "Added as a collapsed group. Right-click it and choose Set entry… \
                           to feed it your land."
                .into();
        }
        Err(e) => core.status = sentence(&e),
    }
    ui.close();
}

/// Add a node; inside a group it joins that group, in the same undo step.
pub(crate) fn add_node_in_view(core: &mut Core, view: Option<GroupId>, type_id: &str, pos: Pos2) {
    if view.is_none() {
        core.add_node(type_id, [pos.x, pos.y]);
        return;
    }
    let Some(schema) = core.registry.schema(type_id) else {
        return;
    };
    let id = NodeId(core.project.graph.next_id);
    let add = Action::AddNode {
        node: tir_core::Node {
            id,
            type_id: type_id.into(),
            params: schema.default_params(),
            pos: [pos.x, pos.y],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        },
    };
    match place_in_view(&core.project.graph, add, view) {
        Ok(a) => {
            core.apply(a);
            core.selected = Some(id);
        }
        Err(e) => core.status = sentence(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Params;

    fn pin(node: NodeId, pin: u16) -> PinRef {
        PinRef { node, pin }
    }

    /// a → b → c → d, with b and c grouped (entry b:0, exit c:0).
    fn chain_graph() -> (Graph, [NodeId; 4], GroupId) {
        let mut g = Graph::new();
        let ids = [0.0, 200.0, 400.0, 600.0].map(|x| g.add_node("t", Params::new(), [x, 0.0]));
        for w in ids.windows(2) {
            g.connect(pin(w[0], 0), pin(w[1], 0)).unwrap();
        }
        let a =
            tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Banks", &ids[1..3]).unwrap();
        a.apply(&mut g).unwrap();
        let gid = *g.groups.keys().next().unwrap();
        (g, ids, gid)
    }

    fn collapse(g: &mut Graph, id: GroupId) {
        g.groups.get_mut(&id).unwrap().collapsed = true;
    }

    #[test]
    fn derived_pins_are_the_wires_crossing_the_edge_entry_and_exit_first() {
        let (mut g, [_, b, c, d], gid) = chain_graph();
        let grp = &g.groups[&gid];
        assert_eq!(grp.entry, Some(pin(b, 0)));
        assert_eq!(grp.exit, Some(pin(c, 0)));
        let p = derived_pins(&g, gid);
        assert_eq!(p.inputs, vec![pin(b, 0)]);
        assert_eq!(p.outputs, vec![pin(c, 0)]);
        // A second wire out of b to d's second input adds an output pin after the exit.
        g.connect(pin(b, 0), pin(d, 1)).unwrap();
        let p = derived_pins(&g, gid);
        assert_eq!(p.outputs, vec![pin(c, 0), pin(b, 0)]);
        // An unwired entry still shows, so land can be wired into it.
        g.disconnect(pin(b, 0)).unwrap();
        let p = derived_pins(&g, gid);
        assert_eq!(p.inputs, vec![pin(b, 0)]);
        // Wires inside the group are not pins.
        assert!(!p.inputs.contains(&pin(c, 0)));
    }

    #[test]
    fn reps_follow_collapse_and_view() {
        let (mut g, [a, b, _, _], gid) = chain_graph();
        assert_eq!(node_rep(&g, None, a), Rep::Node(a));
        assert_eq!(node_rep(&g, None, b), Rep::Node(b));
        assert_eq!(group_rep(&g, None, gid), Rep::Expanded(gid));
        collapse(&mut g, gid);
        assert_eq!(node_rep(&g, None, b), Rep::Collapsed(gid));
        assert_eq!(group_rep(&g, None, gid), Rep::Collapsed(gid));
        // Inside the group: its members are nodes, the rest is hidden, the group itself too.
        assert_eq!(node_rep(&g, Some(gid), b), Rep::Node(b));
        assert_eq!(node_rep(&g, Some(gid), a), Rep::Hidden);
        assert_eq!(group_rep(&g, Some(gid), gid), Rep::Hidden);
    }

    #[test]
    fn nested_groups_show_as_the_outermost_collapsed_one() {
        let (mut g, [_, b, c, _], outer) = chain_graph();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Inner", &[c])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let inner = g.groups.keys().copied().find(|k| *k != outer).unwrap();
        collapse(&mut g, inner);
        assert_eq!(node_rep(&g, None, c), Rep::Collapsed(inner));
        assert_eq!(node_rep(&g, None, b), Rep::Node(b));
        collapse(&mut g, outer);
        assert_eq!(node_rep(&g, None, c), Rep::Collapsed(outer));
        assert_eq!(group_rep(&g, None, inner), Rep::Collapsed(outer));
        assert_eq!(group_rep(&g, Some(outer), inner), Rep::Collapsed(inner));
        assert_eq!(
            breadcrumb(&g, Some(inner)),
            vec![
                (None, "Graph".to_string()),
                (Some(outer), "Banks".to_string()),
                (Some(inner), "Inner".to_string()),
            ]
        );
    }

    #[test]
    fn breadcrumb_at_the_top_is_just_the_graph() {
        let (g, _, gid) = chain_graph();
        assert_eq!(breadcrumb(&g, None), vec![(None, "Graph".to_string())]);
        assert_eq!(breadcrumb(&g, Some(gid)).len(), 2);
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
    }

    #[test]
    fn frames_wrap_members_and_skip_dragged_nodes() {
        let (g, [a, b, c, _], gid) = chain_graph();
        let rects: HashMap<Item, Rect> = [
            (Item::Node(a), rect(0.0, 0.0, 100.0, 80.0)),
            (Item::Node(b), rect(200.0, 0.0, 100.0, 80.0)),
            (Item::Node(c), rect(400.0, 0.0, 100.0, 80.0)),
        ]
        .into();
        let f = frame_rects(&g, None, &rects, &BTreeSet::new());
        let fr = f[&gid];
        assert!(fr.contains(Pos2::new(250.0, 40.0)) && fr.contains(Pos2::new(450.0, 40.0)));
        assert!(!fr.contains(Pos2::new(50.0, 40.0)));
        assert_eq!(fr.min.y, -FRAME_PAD - TITLE_H);
        let f = frame_rects(&g, None, &rects, &[c].into());
        assert!(!f[&gid].contains(Pos2::new(450.0, 40.0)));
        // Collapsed groups have no frame.
        let mut g = g;
        collapse(&mut g, gid);
        assert!(frame_rects(&g, None, &rects, &BTreeSet::new()).is_empty());
    }

    /// A node's rect on the canvas, centred on (x, y).
    fn at(x: f32, y: f32) -> Rect {
        Rect::from_center_size(Pos2::new(x, y), Vec2::new(100.0, 80.0))
    }

    #[test]
    fn dragging_a_node_into_or_out_of_a_frame_changes_membership_in_one_step() {
        let (g, [a, b, _, d], gid) = chain_graph();
        let frames: BTreeMap<GroupId, Rect> = [(gid, rect(190.0, -40.0, 320.0, 140.0))].into();
        // a dropped inside the frame joins.
        let act = membership_change(&g, None, &[(a, at(250.0, 40.0))], &frames)
            .action
            .unwrap();
        let mut g2 = g.clone();
        act.apply(&mut g2).unwrap();
        assert_eq!(g2.group_of(a), Some(gid));
        assert!(matches!(act, Action::SetGroup { .. }));
        // b dropped outside leaves; it was the entry, so the entry is cleared, and said so.
        let m = membership_change(&g, None, &[(b, at(900.0, 40.0))], &frames);
        assert!(m.note.is_some());
        let mut g3 = g.clone();
        m.action.unwrap().apply(&mut g3).unwrap();
        assert_eq!(g3.group_of(b), None);
        assert_eq!(g3.groups[&gid].entry, None);
        // Dropped where it already belongs: nothing.
        let none = |g: &Graph, n: NodeId, r: Rect| {
            membership_change(g, None, &[(n, r)], &frames)
                .action
                .is_none()
        };
        assert!(none(&g, d, at(900.0, 40.0)));
        assert!(none(&g, b, at(250.0, 40.0)));
        // Still touching the frame it was in: not clearly out, so it stays.
        assert!(none(&g, b, at(150.0, 40.0)));
        // A group never loses its last member.
        let mut g4 = g.clone();
        g4.groups.get_mut(&gid).unwrap().exit = None;
        let act = membership_change(&g4, None, &[(b, at(900.0, 40.0))], &frames)
            .action
            .unwrap();
        act.apply(&mut g4).unwrap();
        let c = *g4.groups[&gid].members.iter().next().unwrap();
        assert!(none(&g4, c, at(900.0, 40.0)));
    }

    #[test]
    fn the_result_node_cannot_be_dragged_out_of_its_group() {
        let (g, [_, _, c, _], gid) = chain_graph();
        let frames: BTreeMap<GroupId, Rect> = [(gid, rect(190.0, -40.0, 320.0, 140.0))].into();
        let m = membership_change(&g, None, &[(c, at(900.0, 40.0))], &frames);
        assert!(m.action.is_none());
        assert_eq!(
            m.note.as_deref(),
            Some("This node is the group's result; set another result first.")
        );
    }

    #[test]
    fn moving_between_sibling_groups_is_one_undo_step() {
        let (mut g, [a, b, _, _], g1) = chain_graph();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Other", &[a])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let g2 = g.groups.keys().copied().find(|k| *k != g1).unwrap();
        let frames: BTreeMap<GroupId, Rect> = [
            (g1, rect(190.0, -40.0, 320.0, 140.0)),
            (g2, rect(-10.0, -40.0, 120.0, 140.0)),
        ]
        .into();
        let act = membership_change(&g, None, &[(b, at(50.0, 40.0))], &frames)
            .action
            .unwrap();
        assert!(matches!(act, Action::Group { .. }));
        let mut after = g.clone();
        act.apply(&mut after).unwrap();
        assert_eq!(after.group_of(b), Some(g2));
        act.invert().apply(&mut after).unwrap();
        assert_eq!(after, g);
    }

    #[test]
    fn mode_rules() {
        use GroupOp::*;
        assert!(allowed(Mode::Advanced, Edit));
        assert!(!allowed(Mode::Standard, Edit));
        assert!(!allowed(Mode::Learning, Edit));
    }

    #[test]
    fn default_names_skip_used_ones() {
        let (mut g, _, gid) = chain_graph();
        assert_eq!(next_group_name(&g), "Group 1");
        g.groups.get_mut(&gid).unwrap().name = "Group 1".into();
        assert_eq!(next_group_name(&g), "Group 2");
    }

    #[test]
    fn delete_group_and_nodes_is_one_undoable_step() {
        let (mut g, [_, b, c, _], gid) = chain_graph();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Inner", &[c])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let before = g.clone();
        let act = delete_group_and_nodes(&g, gid).unwrap();
        act.apply(&mut g).unwrap();
        assert!(g.groups.is_empty());
        assert!(!g.nodes.contains_key(&b) && !g.nodes.contains_key(&c));
        act.invert().apply(&mut g).unwrap();
        assert_eq!(g, before);
    }

    #[test]
    fn inserts_inside_a_group_land_in_it() {
        let (mut g, [_, _, c, _], outer) = chain_graph();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Inner", &[c])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let inner = g.groups.keys().copied().find(|k| *k != outer).unwrap();
        // A plain node added while looking inside the inner group.
        let id = NodeId(g.next_id);
        let add = Action::AddNode {
            node: tir_core::Node {
                id,
                type_id: "t".into(),
                params: Params::new(),
                pos: [0.0; 2],
                bypass: false,
                note: String::new(),
                locked: false,
                frozen: false,
            },
        };
        let mut g2 = g.clone();
        place_in_view(&g, add, Some(inner))
            .unwrap()
            .apply(&mut g2)
            .unwrap();
        assert_eq!(g2.group_of(id), Some(inner));
        // A whole graph inserted as a group while looking inside the outer group.
        let mut src = Graph::new();
        let s1 = src.add_node("t", Params::new(), [0.0; 2]);
        let s2 = src.add_node("t", Params::new(), [100.0, 0.0]);
        src.connect(pin(s1, 0), pin(s2, 0)).unwrap();
        src.output = Some(s2);
        let ins = tir_core::groups::insert_as_group(&g, &src, &[], "Hills", [0.0; 2]).unwrap();
        let new_group = g.next_group_id();
        let mut g3 = g.clone();
        place_in_view(&g, ins, Some(outer))
            .unwrap()
            .apply(&mut g3)
            .unwrap();
        assert_eq!(g3.groups[&new_group].parent, Some(outer));
        assert!(g3.groups[&new_group].collapsed);
        assert_eq!(
            group_rep(&g3, Some(outer), new_group),
            Rep::Collapsed(new_group)
        );
        // And while looking inside the inner group, two levels down.
        let mut g4 = g.clone();
        let ins = tir_core::groups::insert_as_group(&g, &src, &[], "Hills", [0.0; 2]).unwrap();
        place_in_view(&g, ins, Some(inner))
            .unwrap()
            .apply(&mut g4)
            .unwrap();
        assert_eq!(g4.groups[&new_group].parent, Some(inner));
        assert!(g4.group_nodes(outer).contains(&NodeId(g.next_id)));
    }

    fn core_with(g: Graph, mode: Mode) -> Core {
        let mut p = tir_project::Project::new("t");
        p.graph = g;
        Core::new(p, tir_nodes::shared_registry(), mode)
    }

    /// One headless frame of `add` at `time` with `events`; returns where each piece of text
    /// was drawn.
    fn frame(
        ctx: &egui::Context,
        time: f64,
        events: Vec<egui::Event>,
        add: &mut dyn FnMut(&mut Ui),
    ) -> Vec<(String, Rect)> {
        let input = egui::RawInput {
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| add(ui));
        out.textures_delta.clear();
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_string(),
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect()
    }

    fn click(at: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    #[test]
    fn double_clicking_a_groups_name_opens_it_in_every_mode() {
        for mode in [Mode::Advanced, Mode::Standard, Mode::Learning] {
            let (g, _, gid) = chain_graph();
            let mut core = core_with(g, mode);
            let mut cv = CanvasView::default();
            let ctx = egui::Context::default();
            let mut add = |ui: &mut Ui| group_header(&mut core, &mut cv, gid, false, false, ui);
            let texts = frame(&ctx, 1.0, vec![], &mut add);
            let at = texts
                .iter()
                .find(|(t, _)| t == "Banks")
                .map(|(_, r)| r.center())
                .expect("the name is drawn");
            let mut t = 1.0;
            for events in [
                vec![egui::Event::PointerMoved(at)],
                vec![click(at, true)],
                vec![click(at, false)],
                vec![click(at, true)],
                vec![click(at, false)],
                vec![],
            ] {
                t += 0.05;
                frame(&ctx, t, events, &mut add);
            }
            assert_eq!(cv.view, Some(gid), "{mode:?} opened the group");
            assert!(cv.renaming.is_none(), "{mode:?} did not start a rename");
        }
    }

    #[test]
    fn rename_is_in_the_groups_right_click_menu() {
        let (g, _, gid) = chain_graph();
        let mut core = core_with(g, Mode::Advanced);
        let mut cv = CanvasView::default();
        let ctx = egui::Context::default();
        let texts = frame(&ctx, 1.0, vec![], &mut |ui| {
            group_menu(&mut core, &mut cv, gid, false, ui)
        });
        assert!(texts.iter().any(|(t, _)| t == "Rename"), "{texts:?}");
        assert!(texts.iter().any(|(t, _)| t == "Open group"));
        // Outside Advanced the menu still opens and collapses groups, but does not rename.
        let mut core = core_with(chain_graph().0, Mode::Learning);
        let texts = frame(&ctx, 2.0, vec![], &mut |ui| {
            group_menu(&mut core, &mut cv, gid, false, ui)
        });
        assert!(texts.iter().any(|(t, _)| t == "Collapse"), "{texts:?}");
        assert!(!texts.iter().any(|(t, _)| t == "Rename"));
    }
}
