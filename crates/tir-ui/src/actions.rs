//! The node and canvas commands, defined once: the canvas menus, the node flags, the details
//! panel and (next) the viewport menu all run the same [`Command`] through [`run`]. The undo
//! steps they make are built by plain functions on the graph, so each is tested alone.

use crate::groups_ui::{self, Item};
use crate::{Mode, TirApp};
use std::collections::{BTreeMap, BTreeSet};
use tir_core::{
    Action, Graph, GroupId, Node, NodeId, NodeSchema, ParamKind, ParamSchema, ParamValue, Params,
    Registry, Wire,
};

/// Something the student asked for on a node or the canvas.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    /// Select the node and show its settings in the details panel.
    OpenSettings(NodeId),
    /// Ask for a new name for the node.
    Rename(NodeId),
    ToggleView(NodeId),
    SetOutput(NodeId),
    ToggleBypass(NodeId),
    ToggleFreeze(NodeId),
    /// Select the node and turn on the viewport's Mask view for it.
    ShowMask(NodeId),
    /// Walk this node's result at eye level from the map centre.
    PlayHere(NodeId),
    /// Select this Paint Mask and take up its brush in the viewport.
    Paint(NodeId),
    /// Add a Paint Mask with this node's mask wired into its Base, and take up its brush.
    PaintOver(NodeId),
    Duplicate(NodeId),
    CopyNodes(Vec<NodeId>),
    /// Paste the copied nodes with their top-left corner at this canvas point.
    PasteNodes(egui::Pos2),
    CopySettings(NodeId),
    PasteSettings(NodeId),
    ResetNode(NodeId),
    Help(NodeId),
    Remove(NodeId),
    /// Choose a file for a file setting (on a worker thread).
    BrowseFile {
        node: NodeId,
        param: String,
    },
    FrameAll,
    /// Lay the nodes shown out in columns by how far down the flow they are.
    AutoArrange,
    FrameSelected,
    GroupSelected,
    Undo,
    Redo,
}

/// Nodes copied with the wires between them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CopiedNodes {
    pub nodes: Vec<Node>,
    pub wires: Vec<Wire>,
}

/// What Copy settings, Copy value and Copy node keep for pasting (inside Tír only).
#[derive(Clone, Debug, Default)]
pub(crate) struct Clipboard {
    /// A node type and its settings.
    pub settings: Option<(String, Params)>,
    /// One setting's value and the kind of setting it came from.
    pub value: Option<(std::mem::Discriminant<ParamKind>, ParamValue)>,
    pub nodes: Option<CopiedNodes>,
}

impl Clipboard {
    /// Copied settings can be pasted onto a node of `type_id`.
    pub(crate) fn settings_fit(&self, type_id: &str) -> bool {
        self.settings.as_ref().is_some_and(|(t, _)| t == type_id)
    }
}

/// Settings painted, drawn, placed or sculpted in the viewport: content, not settings, so
/// Reset node, the changed count and Copy settings leave them alone.
pub(crate) fn is_drawn(ps: &ParamSchema) -> bool {
    matches!(
        ps.kind,
        ParamKind::Strokes | ParamKind::Paths | ParamKind::Shapes | ParamKind::Sculpt
    )
}

/// `node`'s value of `ps`, read through the schema (a missing one is its default).
pub(crate) fn value_of(node: &Node, ps: &ParamSchema) -> ParamValue {
    ps.clamp(
        node.params
            .get(&ps.name)
            .cloned()
            .unwrap_or_else(|| ps.default_value()),
    )
}

/// True when `node`'s `ps` is not at its default.
pub(crate) fn is_changed(node: &Node, ps: &ParamSchema) -> bool {
    value_of(node, ps) != ps.default_value()
}

/// How many of `node`'s settings differ from their defaults (drawn content not counted).
pub(crate) fn changed_count(node: &Node, schema: &NodeSchema) -> usize {
    schema
        .params
        .iter()
        .filter(|ps| !is_drawn(ps) && is_changed(node, ps))
        .count()
}

/// The name the node is shown by: the one given with Rename, else its type's label.
pub(crate) fn node_title(node: &Node, schema: Option<&NodeSchema>) -> String {
    match node.note.trim() {
        "" => schema.map_or_else(|| "?".into(), |s| s.label.clone()),
        name => name.to_string(),
    }
}

/// The longest name Rename keeps.
pub(crate) const MAX_NAME_CHARS: usize = 60;

/// Rename `n` (an empty name goes back to the type's label): one undo step, `None` when the
/// name is the same.
pub(crate) fn rename_action(g: &Graph, n: NodeId, name: &str) -> Option<Action> {
    let old = g.nodes.get(&n)?.note.clone();
    let new: String = name.trim().chars().take(MAX_NAME_CHARS).collect();
    (old != new).then_some(Action::SetNote { node: n, old, new })
}

/// Every setting of `n` back to its default, as one undo step; `None` when none is changed.
pub(crate) fn reset_node_action(g: &Graph, reg: &Registry, n: NodeId) -> Option<Action> {
    let node = g.nodes.get(&n)?;
    let schema = reg.schema(&node.type_id)?;
    let actions: Vec<Action> = schema
        .params
        .iter()
        .filter(|ps| !is_drawn(ps) && is_changed(node, ps))
        .map(|ps| Action::SetParam {
            node: n,
            name: ps.name.clone(),
            old: node.params.get(&ps.name).cloned(),
            new: ps.default_value(),
        })
        .collect();
    (!actions.is_empty()).then(|| Action::Group {
        label: "Reset node".into(),
        actions,
    })
}

/// `n`'s settings for Copy settings (drawn content left out).
pub(crate) fn copy_settings(g: &Graph, reg: &Registry, n: NodeId) -> Option<(String, Params)> {
    let node = g.nodes.get(&n)?;
    let schema = reg.schema(&node.type_id)?;
    let params = schema
        .params
        .iter()
        .filter(|ps| !is_drawn(ps))
        .map(|ps| (ps.name.clone(), value_of(node, ps)))
        .collect();
    Some((node.type_id.clone(), params))
}

/// Paste copied settings onto `n` as one undo step. Refused for another node type; `Ok(None)`
/// when nothing would change.
pub(crate) fn paste_settings_action(
    g: &Graph,
    reg: &Registry,
    n: NodeId,
    copied: &(String, Params),
) -> Result<Option<Action>, String> {
    let node = g.nodes.get(&n).ok_or("That node is gone.")?;
    let schema = reg.schema(&node.type_id).ok_or("Unknown node type.")?;
    if copied.0 != node.type_id {
        return Err(format!(
            "Those settings are from another kind of node; paste them onto a {}.",
            reg.schema(&copied.0)
                .map_or("node of that kind", |s| s.label.as_str())
        ));
    }
    let actions: Vec<Action> = schema
        .params
        .iter()
        .filter(|ps| !is_drawn(ps))
        .filter_map(|ps| {
            let new = ps.clamp(copied.1.get(&ps.name)?.clone());
            (new != value_of(node, ps)).then(|| Action::SetParam {
                node: n,
                name: ps.name.clone(),
                old: node.params.get(&ps.name).cloned(),
                new,
            })
        })
        .collect();
    Ok((!actions.is_empty()).then(|| Action::Group {
        label: "Paste settings".into(),
        actions,
    }))
}

/// The node `n` can be painted over from: its first Mask output.
pub(crate) fn mask_output(g: &Graph, reg: &Registry, n: NodeId) -> Option<usize> {
    let node = g.nodes.get(&n)?;
    reg.schema(&node.type_id)?
        .outputs
        .iter()
        .position(|o| o.kind == tir_core::DataKind::Mask)
}

/// A Paint Mask beside `n` with `n`'s first Mask output wired into its Base (inside the group
/// being looked inside), as one undo step, and the new node's id.
pub(crate) fn paint_over_action(
    g: &Graph,
    reg: &Registry,
    view: Option<GroupId>,
    n: NodeId,
) -> Result<(Action, NodeId), String> {
    use tir_nodes::paint::PAINT_MASK;
    let node = g.nodes.get(&n).ok_or("That node is gone.")?;
    let pin = mask_output(g, reg, n).ok_or("This node makes no mask to paint over.")?;
    let schema = reg.schema(PAINT_MASK).ok_or("Unknown node type.")?;
    let id = NodeId(g.next_id);
    let paint = Node {
        id,
        type_id: PAINT_MASK.into(),
        params: schema.default_params(),
        pos: [node.pos[0] + 260.0, node.pos[1]],
        bypass: false,
        note: String::new(),
        locked: false,
        frozen: false,
    };
    let wire = Wire {
        from: tir_core::PinRef {
            node: n,
            pin: u16::try_from(pin).map_err(|_| "That output is out of range.")?,
        },
        to: tir_core::PinRef { node: id, pin: 0 },
    };
    let add = Action::Group {
        label: "Paint over".into(),
        actions: vec![Action::AddNode { node: paint }, Action::Connect { wire }],
    };
    Ok((groups_ui::place_in_view(g, add, view)?, id))
}

/// How far a duplicate or a second paste lands from the original, in canvas points.
const OFFSET: f32 = 40.0;

/// A fresh copy of `node` as node `id` at `pos`: not locked, not frozen.
fn copy_of(node: &Node, id: NodeId, pos: [f32; 2]) -> Node {
    Node {
        id,
        pos,
        locked: false,
        frozen: false,
        ..node.clone()
    }
}

/// A copy of `n` beside it (inside the group being looked inside), as one undo step, and the
/// copy's id.
pub(crate) fn duplicate_action(
    g: &Graph,
    view: Option<GroupId>,
    n: NodeId,
) -> Result<(Action, NodeId), String> {
    let node = g.nodes.get(&n).ok_or("That node is gone.")?;
    let id = NodeId(g.next_id);
    let add = Action::AddNode {
        node: copy_of(node, id, [node.pos[0] + OFFSET, node.pos[1] + OFFSET]),
    };
    Ok((groups_ui::place_in_view(g, add, view)?, id))
}

/// The nodes `ids` with the wires between them, for Copy node.
pub(crate) fn copy_nodes(g: &Graph, ids: &[NodeId]) -> Option<CopiedNodes> {
    let set: BTreeSet<NodeId> = ids.iter().copied().collect();
    let nodes: Vec<Node> = set.iter().filter_map(|n| g.nodes.get(n).cloned()).collect();
    if nodes.is_empty() {
        return None;
    }
    let wires = g
        .wires
        .iter()
        .filter(|w| set.contains(&w.from.node) && set.contains(&w.to.node))
        .copied()
        .collect();
    Some(CopiedNodes { nodes, wires })
}

/// Paste `copied` with its top-left node at `at`, wires between the copies kept, as one undo
/// step; the new ids in the order copied.
pub(crate) fn paste_nodes_action(
    g: &Graph,
    view: Option<GroupId>,
    copied: &CopiedNodes,
    at: egui::Pos2,
) -> Result<(Action, Vec<NodeId>), String> {
    let left = copied
        .nodes
        .iter()
        .map(|n| n.pos[0])
        .fold(f32::INFINITY, f32::min);
    let top = copied
        .nodes
        .iter()
        .map(|n| n.pos[1])
        .fold(f32::INFINITY, f32::min);
    let mut ids = BTreeMap::new();
    let mut actions = vec![];
    for (i, n) in copied.nodes.iter().enumerate() {
        let id = NodeId(g.next_id + i as u64);
        ids.insert(n.id, id);
        let pos = [at.x + n.pos[0] - left, at.y + n.pos[1] - top];
        actions.push(Action::AddNode {
            node: copy_of(n, id, pos),
        });
    }
    for w in &copied.wires {
        let mut w = *w;
        w.from.node = ids[&w.from.node];
        w.to.node = ids[&w.to.node];
        actions.push(Action::Connect { wire: w });
    }
    let label = match copied.nodes.len() {
        1 => "Paste node".to_string(),
        n => format!("Paste {n} nodes"),
    };
    let action = groups_ui::place_in_view(g, Action::Group { label, actions }, view)?;
    action.apply(&mut g.clone()).map_err(|e| e.to_string())?;
    Ok((action, ids.into_values().collect()))
}

/// Canvas points between the columns and rows Auto-arrange lays nodes out in. A node is up to
/// about 260 wide, so a column leaves room to see the wires into the next one.
pub(crate) const COLUMN: f32 = 320.0;
const ROW: f32 = 200.0;

/// Auto-arrange as one undo step: the nodes shown as nodes at level `view` in columns, left to
/// right, by their depth in the flow (a node one column right of everything wired into it, among
/// the nodes arranged), each column keeping its nodes' order from top to bottom (then by id), from
/// the top-left of where they are now. `None` when nothing would move.
pub(crate) fn arrange_action(g: &Graph, view: Option<GroupId>) -> Option<Action> {
    let shown: Vec<NodeId> = g
        .nodes
        .keys()
        .copied()
        .filter(|n| groups_ui::node_rep(g, view, *n) == groups_ui::Rep::Node(*n))
        .collect();
    let set: BTreeSet<NodeId> = shown.iter().copied().collect();
    // Longest path from a node with nothing wired in; the graph has no loops, so this settles
    // within one pass per node.
    let mut depth: BTreeMap<NodeId, usize> = shown.iter().map(|n| (*n, 0)).collect();
    for _ in 0..shown.len() {
        let mut moved = false;
        for w in &g.wires {
            if set.contains(&w.from.node) && set.contains(&w.to.node) {
                let d = depth[&w.from.node] + 1;
                if depth[&w.to.node] < d {
                    depth.insert(w.to.node, d);
                    moved = true;
                }
            }
        }
        if !moved {
            break;
        }
    }
    let pos = |n: &NodeId| g.nodes[n].pos;
    let left = shown
        .iter()
        .map(|n| pos(n)[0])
        .fold(f32::INFINITY, f32::min);
    let top = shown
        .iter()
        .map(|n| pos(n)[1])
        .fold(f32::INFINITY, f32::min);
    let mut columns: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
    for n in &shown {
        columns.entry(depth[n]).or_default().push(*n);
    }
    let mut actions = vec![];
    for (d, mut col) in columns {
        col.sort_by(|a, b| pos(a)[1].total_cmp(&pos(b)[1]).then(a.cmp(b)));
        for (row, n) in col.into_iter().enumerate() {
            let new = [left + d as f32 * COLUMN, top + row as f32 * ROW];
            let old = pos(&n);
            if old != new {
                actions.push(Action::MoveNode { node: n, old, new });
            }
        }
    }
    (!actions.is_empty()).then(|| Action::Group {
        label: "Auto-arrange".into(),
        actions,
    })
}

/// A setting's value halved (`double` false) or doubled, kept in its range; `None` for a
/// setting that is not a number.
pub(crate) fn scaled(ps: &ParamSchema, v: &ParamValue, double: bool) -> Option<ParamValue> {
    let out = match (&ps.kind, v) {
        (ParamKind::Float { .. }, ParamValue::Float(x)) => {
            ParamValue::Float(if double { x * 2.0 } else { x * 0.5 })
        }
        (ParamKind::Int { .. }, ParamValue::Int(x)) => {
            ParamValue::Int(if double { x.saturating_mul(2) } else { x / 2 })
        }
        _ => return None,
    };
    Some(ps.clamp(out))
}

/// The copied value as a value of `ps`: only from the same kind of setting, and for a choice
/// only one of its own options.
pub(crate) fn pasted(ps: &ParamSchema, clip: &Clipboard) -> Option<ParamValue> {
    let (kind, v) = clip.value.as_ref()?;
    if *kind != std::mem::discriminant(&ps.kind) || is_drawn(ps) {
        return None;
    }
    if let (ParamKind::Enum { options, .. }, ParamValue::Enum(s)) = (&ps.kind, v)
        && !options.contains(s)
    {
        return None;
    }
    Some(ps.clamp(v.clone()))
}

/// One value edit (reset, paste, halve, double) as an undo step of its own, never merged with
/// a drag before or after it.
pub(crate) fn set_value_alone(core: &mut crate::Core, n: NodeId, ps: &ParamSchema, v: ParamValue) {
    core.set_param_alone(n, &ps.name, v);
    core.project.history.seal();
}

/// Apply a whole step built above as its own undo step. [`crate::Core::apply`] checks it
/// against the node schemas, so no menu or panel edit can write a setting the node lacks or a
/// value it does not take.
pub(crate) fn apply_alone(core: &mut crate::Core, a: Action) {
    core.project.history.seal();
    core.apply(a);
    core.project.history.seal();
}

/// The canvas rectangle of `nodes` (their drawn rects, else their places).
fn frame_of(app: &TirApp, nodes: impl Iterator<Item = NodeId>) -> Option<egui::Rect> {
    let g = app.core.graph();
    let r = nodes
        .filter_map(|n| {
            app.canvas.rects.get(&Item::Node(n)).copied().or_else(|| {
                let p = g.nodes.get(&n)?.pos;
                Some(egui::Rect::from_min_size(
                    egui::pos2(p[0], p[1]),
                    crate::groups_ui::NODE_GUESS,
                ))
            })
        })
        .fold(egui::Rect::NOTHING, |a, b| a.union(b));
    r.is_positive().then_some(r)
}

/// Do `cmd`. Edits are refused (with the reason in the status line) during Replay and, by
/// [`crate::Core::apply`], on locked or frozen nodes.
pub(crate) fn run(app: &mut TirApp, cmd: Command) {
    let editing = app.core.replay.is_none();
    let view = app.canvas.view;
    let edit = |app: &mut TirApp, f: &dyn Fn(&mut TirApp)| {
        if editing {
            f(app)
        } else {
            app.core.status = "Replay is showing; exit it to change the project.".into();
        }
    };
    match cmd {
        Command::OpenSettings(n) => {
            app.core.selected = Some(n);
            app.canvas.selected_group = None;
            app.inspector.show_details();
        }
        Command::Rename(n) => edit(app, &|app| {
            let name = app.core.graph().nodes.get(&n).map(|x| x.note.clone());
            if let Some(name) = name {
                app.inspector.rename = Some(crate::details::Rename::new(n, name));
            }
        }),
        Command::ToggleView(n) => app.core.toggle_solo(n),
        Command::PlayHere(n) => app.request_play(crate::play::PlayRequest::Node(n)),
        Command::SetOutput(n) => edit(app, &|app| {
            let old = app.core.graph().output;
            if old != Some(n) {
                app.core.apply(Action::SetOutput { old, new: Some(n) });
            }
        }),
        Command::ToggleBypass(n) => edit(app, &|app| {
            if let Some(old) = app.core.graph().nodes.get(&n).map(|x| x.bypass) {
                app.core.apply(Action::SetBypass {
                    node: n,
                    old,
                    new: !old,
                });
            }
        }),
        Command::ToggleFreeze(n) => edit(app, &|app| {
            if let Some(old) = app.core.graph().nodes.get(&n).map(|x| x.frozen) {
                app.core.apply(Action::SetFrozen {
                    node: n,
                    old,
                    new: !old,
                });
            }
        }),
        Command::Paint(n) => edit(app, &|app| {
            app.canvas.selected_group = None;
            crate::paint_ui::start(&mut app.core, &mut app.paint, n);
        }),
        Command::PaintOver(n) => edit(app, &|app| {
            let reg = app.core.registry.clone();
            match paint_over_action(app.core.graph(), &reg, view, n) {
                Ok((a, id)) => {
                    apply_alone(&mut app.core, a);
                    if app.core.graph().nodes.contains_key(&id) {
                        app.canvas.selected_group = None;
                        crate::paint_ui::start(&mut app.core, &mut app.paint, id);
                    }
                }
                Err(e) => app.core.status = e,
            }
        }),
        Command::ShowMask(n) => {
            app.core.selected = Some(n);
            app.canvas.selected_group = None;
            app.viewport.settings.overlay = tir_viewport::Overlay::Mask;
            app.viewport.dirty = true;
        }
        Command::Duplicate(n) => edit(
            app,
            &|app| match duplicate_action(app.core.graph(), view, n) {
                Ok((a, id)) => {
                    apply_alone(&mut app.core, a);
                    if app.core.graph().nodes.contains_key(&id) {
                        app.core.selected = Some(id);
                    }
                }
                Err(e) => app.core.status = e,
            },
        ),
        Command::CopyNodes(ids) => {
            app.inspector.clip.nodes = copy_nodes(app.core.graph(), &ids);
            if let Some(c) = &app.inspector.clip.nodes {
                app.core.status = match c.nodes.len() {
                    1 => "Copied the node. Right-click the canvas to paste it.".into(),
                    k => format!("Copied {k} nodes. Right-click the canvas to paste them."),
                };
            }
        }
        Command::PasteNodes(at) => edit(app, &|app| {
            let Some(copied) = app.inspector.clip.nodes.clone() else {
                return;
            };
            match paste_nodes_action(app.core.graph(), view, &copied, at) {
                Ok((a, ids)) => {
                    apply_alone(&mut app.core, a);
                    if let Some(first) = ids.first()
                        && app.core.graph().nodes.contains_key(first)
                    {
                        app.core.selected = Some(*first);
                    }
                }
                Err(e) => app.core.status = e,
            }
        }),
        Command::CopySettings(n) => {
            app.inspector.clip.settings = copy_settings(app.core.graph(), &app.core.registry, n);
            app.core.status =
                "Copied the settings. Paste them onto a node of the same kind.".into();
        }
        Command::PasteSettings(n) => edit(app, &|app| {
            let Some(copied) = app.inspector.clip.settings.clone() else {
                return;
            };
            match paste_settings_action(app.core.graph(), &app.core.registry, n, &copied) {
                Ok(Some(a)) => apply_alone(&mut app.core, a),
                Ok(None) => app.core.status = "Those settings are already this node's.".into(),
                Err(e) => app.core.status = e,
            }
        }),
        Command::ResetNode(n) => edit(app, &|app| {
            if let Some(a) = reset_node_action(app.core.graph(), &app.core.registry, n) {
                apply_alone(&mut app.core, a);
            }
        }),
        Command::Help(n) => {
            run(app, Command::OpenSettings(n));
            let help = app
                .core
                .graph()
                .nodes
                .get(&n)
                .and_then(|x| app.core.registry.schema(&x.type_id))
                .map(|s| format!("{}: {}", s.label, s.help));
            if let Some(h) = help {
                app.core.status = h;
            }
        }
        Command::Remove(n) => edit(app, &|app| app.core.remove_node(n)),
        Command::BrowseFile { node, param } => edit(app, &|app| {
            crate::details::start_browse(app, node, &param);
        }),
        Command::AutoArrange => edit(app, &|app| match arrange_action(app.core.graph(), view) {
            Some(a) => {
                apply_alone(&mut app.core, a);
                // The canvas keeps its own node places and only takes the project's when it is
                // rebuilt: without this the nodes would stay put on screen until the next undo.
                app.core.structure_rev += 1;
                app.canvas.rects.clear();
                run(app, Command::FrameAll);
            }
            None => app.core.status = "The nodes are arranged already.".into(),
        }),
        Command::FrameAll => {
            let g = app.core.graph();
            let shown: Vec<NodeId> = g
                .nodes
                .keys()
                .copied()
                .filter(|n| groups_ui::node_rep(g, view, *n) == groups_ui::Rep::Node(*n))
                .collect();
            app.canvas.look_at = frame_of(app, shown.into_iter());
        }
        Command::FrameSelected => {
            let mut ids = app.canvas.selection.clone();
            ids.extend(app.core.selected);
            match frame_of(app, ids.into_iter()) {
                Some(r) => app.canvas.look_at = Some(r),
                None => app.core.status = "Select a node first.".into(),
            }
        }
        Command::GroupSelected => groups_ui::group_selection(app),
        Command::Undo => edit(app, &|app| app.core.undo()),
        Command::Redo => edit(app, &|app| app.core.redo()),
    }
}

/// Whether node menu entries that change the project are offered in `mode` the way the node's
/// flags are: Learning has no Output and shows Freeze only to unfreeze.
pub(crate) fn offers_output(mode: Mode) -> bool {
    mode != Mode::Learning
}

pub(crate) fn offers_freeze(mode: Mode, frozen: bool) -> bool {
    mode != Mode::Learning || frozen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Core;
    use tir_project::Project;

    fn core() -> Core {
        Core::new(
            Project::new("t"),
            tir_nodes::shared_registry(),
            Mode::Standard,
        )
    }

    fn height(core: &Core, n: NodeId) -> f32 {
        core.graph().nodes[&n].params["height"].as_f32()
    }

    #[test]
    fn reset_node_is_one_undo_step() {
        let mut c = core();
        let n = c.add_node("mountain", [0.0, 0.0]).unwrap();
        let reg = c.registry.clone();
        let schema = reg.schema("mountain").unwrap();
        let first = height(&c, n);
        c.set_param_alone(n, "height", ParamValue::Float(3000.0));
        let other = schema
            .params
            .iter()
            .find(|p| matches!(p.kind, ParamKind::Float { .. }) && p.name != "height")
            .unwrap();
        let v = scaled(other, &other.default_value(), true).unwrap();
        c.set_param_alone(n, &other.name, v);
        c.project.history.seal();
        assert_eq!(changed_count(&c.graph().nodes[&n], schema), 2);
        let a = reset_node_action(c.graph(), &reg, n).unwrap();
        apply_alone(&mut c, a);
        assert_eq!(changed_count(&c.graph().nodes[&n], schema), 0);
        assert_eq!(height(&c, n), first);
        c.undo();
        assert_eq!(
            changed_count(&c.graph().nodes[&n], schema),
            2,
            "one step back"
        );
        assert!(reset_node_action(&Graph::new(), &reg, n).is_none());
    }

    #[test]
    fn settings_paste_onto_the_same_kind_of_node_only_in_one_step() {
        let mut c = core();
        let a = c.add_node("mountain", [0.0, 0.0]).unwrap();
        let b = c.add_node("mountain", [300.0, 0.0]).unwrap();
        let other = c.add_node("erosion", [600.0, 0.0]).unwrap();
        c.set_param_alone(a, "height", ParamValue::Float(4321.0));
        let reg = c.registry.clone();
        let copied = copy_settings(c.graph(), &reg, a).unwrap();
        assert!(paste_settings_action(c.graph(), &reg, other, &copied).is_err());
        let before = height(&c, b);
        let step = paste_settings_action(c.graph(), &reg, b, &copied)
            .unwrap()
            .unwrap();
        apply_alone(&mut c, step);
        assert_eq!(height(&c, b), 4321.0);
        assert!(
            paste_settings_action(c.graph(), &reg, b, &copied)
                .unwrap()
                .is_none(),
            "nothing left to change"
        );
        c.undo();
        assert_eq!(height(&c, b), before);
    }

    #[test]
    fn duplicate_and_paste_nodes_are_one_step_each_and_keep_wires() {
        let mut c = core();
        let m = c.add_node("mountain", [0.0, 0.0]).unwrap();
        let e = c.add_node("erosion", [300.0, 0.0]).unwrap();
        let wire = Wire {
            from: tir_core::PinRef { node: m, pin: 0 },
            to: tir_core::PinRef { node: e, pin: 0 },
        };
        c.apply(Action::Connect { wire });
        let count = |c: &Core| (c.graph().nodes.len(), c.graph().wires.len());
        let (a, id) = duplicate_action(c.graph(), None, m).unwrap();
        apply_alone(&mut c, a);
        assert_eq!(count(&c), (3, 1));
        assert_eq!(c.graph().nodes[&id].pos, [OFFSET, OFFSET]);
        c.undo();
        assert_eq!(count(&c), (2, 1), "Duplicate undoes in one step");
        let copied = copy_nodes(c.graph(), &[m, e]).unwrap();
        let (a, ids) =
            paste_nodes_action(c.graph(), None, &copied, egui::pos2(1000.0, 500.0)).unwrap();
        apply_alone(&mut c, a);
        assert_eq!(count(&c), (4, 2), "the wire between the copies comes too");
        assert_eq!(c.graph().nodes[&ids[0]].pos, [1000.0, 500.0]);
        c.undo();
        assert_eq!(count(&c), (2, 1), "Paste undoes in one step");
    }

    #[test]
    fn rename_is_one_step_and_an_empty_name_goes_back_to_the_label() {
        let mut c = core();
        let n = c.add_node("mountain", [0.0, 0.0]).unwrap();
        let reg = c.registry.clone();
        let schema = reg.schema("mountain");
        let a = rename_action(c.graph(), n, "  North ridge ").unwrap();
        apply_alone(&mut c, a);
        assert_eq!(node_title(&c.graph().nodes[&n], schema), "North ridge");
        assert!(rename_action(c.graph(), n, "North ridge").is_none());
        let a = rename_action(c.graph(), n, "").unwrap();
        apply_alone(&mut c, a);
        assert_eq!(node_title(&c.graph().nodes[&n], schema), "Mountain");
        c.undo();
        assert_eq!(node_title(&c.graph().nodes[&n], schema), "North ridge");
        let long = "x".repeat(200);
        let a = rename_action(c.graph(), n, &long).unwrap();
        let Action::SetNote { new, .. } = a else {
            panic!("a rename")
        };
        assert_eq!(new.chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn auto_arrange_lays_the_flow_out_left_to_right_in_one_step() {
        let mut c = core();
        // Added out of order and scattered: an erosion fed by two mountains.
        let e = c.add_node("erosion", [-500.0, 900.0]).unwrap();
        let m1 = c.add_node("mountain", [700.0, 40.0]).unwrap();
        let m2 = c.add_node("mountain", [300.0, 10.0]).unwrap();
        let blend = c.add_node("blend", [0.0, 0.0]).unwrap();
        for (from, to, pin) in [(m2, blend, 0), (m1, blend, 1), (blend, e, 0)] {
            c.apply(Action::Connect {
                wire: Wire {
                    from: tir_core::PinRef { node: from, pin: 0 },
                    to: tir_core::PinRef { node: to, pin },
                },
            });
        }
        let before: Vec<[f32; 2]> = [e, m1, m2, blend].map(|n| c.graph().nodes[&n].pos).to_vec();
        let a = arrange_action(c.graph(), None).unwrap();
        apply_alone(&mut c, a);
        let p = |n: NodeId| c.graph().nodes[&n].pos;
        assert_eq!(p(m2), [-500.0, 0.0], "column 0, the higher one first");
        assert_eq!(p(m1), [-500.0, ROW]);
        assert_eq!(p(blend), [-500.0 + COLUMN, 0.0]);
        assert_eq!(p(e), [-500.0 + 2.0 * COLUMN, 0.0]);
        assert!(
            arrange_action(c.graph(), None).is_none(),
            "arranged already"
        );
        c.undo();
        let after: Vec<[f32; 2]> = [e, m1, m2, blend].map(|n| c.graph().nodes[&n].pos).to_vec();
        assert_eq!(after, before, "one undo step");
    }

    #[test]
    fn halve_and_double_stay_in_range_and_skip_non_numbers() {
        let f = ParamSchema::float("h", "H", "", tir_core::Unit::Metres, 10.0, 100.0, 60.0);
        assert_eq!(
            scaled(&f, &ParamValue::Float(60.0), true),
            Some(ParamValue::Float(100.0))
        );
        assert_eq!(
            scaled(&f, &ParamValue::Float(15.0), false),
            Some(ParamValue::Float(10.0))
        );
        let i = ParamSchema::int("n", "N", "", 0, 10, 3);
        assert_eq!(
            scaled(&i, &ParamValue::Int(7), true),
            Some(ParamValue::Int(10))
        );
        assert_eq!(
            scaled(&i, &ParamValue::Int(7), false),
            Some(ParamValue::Int(3))
        );
        let b = ParamSchema::boolean("b", "B", "", false);
        assert_eq!(scaled(&b, &ParamValue::Bool(true), true), None);
        assert_eq!(
            scaled(&ParamSchema::seed("s"), &ParamValue::Int(4), true),
            None
        );
    }

    #[test]
    fn a_value_pastes_only_onto_the_same_kind_of_setting() {
        let f = ParamSchema::float("h", "H", "", tir_core::Unit::Metres, 0.0, 100.0, 1.0);
        let g = ParamSchema::float("w", "W", "", tir_core::Unit::Metres, 0.0, 50.0, 1.0);
        let i = ParamSchema::int("n", "N", "", 0, 10, 3);
        let e = ParamSchema::enumeration("p", "P", "", &["A", "B"], 0);
        let mut clip = Clipboard::default();
        assert_eq!(pasted(&f, &clip), None);
        clip.value = Some((std::mem::discriminant(&f.kind), ParamValue::Float(80.0)));
        assert_eq!(pasted(&g, &clip), Some(ParamValue::Float(50.0)), "clamped");
        assert_eq!(pasted(&i, &clip), None);
        clip.value = Some((
            std::mem::discriminant(&e.kind),
            ParamValue::Enum("C".into()),
        ));
        assert_eq!(pasted(&e, &clip), None, "not one of its options");
    }

    #[test]
    fn paint_over_adds_a_wired_paint_mask_as_one_step() {
        let mut c = core();
        let img = c.add_node("image_in", [100.0, 40.0]).unwrap();
        let plane = c.add_node("plane", [0.0, 0.0]).unwrap();
        let reg = c.registry.clone();
        // Image In's Mask is its second output; a Plane makes no mask.
        assert_eq!(mask_output(c.graph(), &reg, img), Some(1));
        assert!(paint_over_action(c.graph(), &reg, None, plane).is_err());
        let count = |c: &Core| (c.graph().nodes.len(), c.graph().wires.len());
        let before = count(&c);
        let (a, id) = paint_over_action(c.graph(), &reg, None, img).unwrap();
        apply_alone(&mut c, a);
        assert_eq!(count(&c), (before.0 + 1, before.1 + 1));
        let paint = &c.graph().nodes[&id];
        assert_eq!(paint.type_id, tir_nodes::paint::PAINT_MASK);
        assert_eq!(paint.pos, [360.0, 40.0]);
        let w = *c.graph().wires.iter().next().unwrap();
        assert_eq!(
            (w.from.node, w.from.pin, w.to.node, w.to.pin),
            (img, 1, id, 0)
        );
        c.undo();
        assert_eq!(count(&c), before, "one undo step");
    }
}
