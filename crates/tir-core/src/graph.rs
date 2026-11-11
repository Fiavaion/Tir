//! The graph document: nodes with stable ids, parameters and wires.

use crate::schema::Params;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use thiserror::Error;

/// Stable node identity; never reused within a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PinRef {
    pub node: NodeId,
    pub pin: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Wire {
    pub from: PinRef,
    pub to: PinRef,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    #[serde(rename = "type")]
    pub type_id: String,
    #[serde(default)]
    pub params: Params,
    #[serde(default)]
    pub pos: [f32; 2],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bypass: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Locked in the Outliner: its parameters, wiring, place and group cannot be changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Frozen: keeps the result it had when frozen and is not cooked again when anything
    /// upstream changes. What it holds lives in the cook engine, not in the file, so after
    /// reopening a project it cooks once and then stays as it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub frozen: bool,
}

/// Stable group identity within a graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupId(pub u64);

/// A named set of nodes shown as one frame on the canvas. Groups are membership only: nodes
/// and wires stay in the flat graph, so grouping never changes what cooks.
///
/// `members` are the nodes directly in this group; a nested group's nodes are in that group
/// and belong here through its `parent`. A node is a direct member of at most one group, and
/// the members of a nested group come from its parent (from the top level for a top-level one).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    #[serde(default)]
    pub name: String,
    /// Frame colour, sRGB.
    #[serde(default)]
    pub colour: [u8; 3],
    #[serde(default)]
    pub members: BTreeSet<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<GroupId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
    #[serde(default)]
    pub pos: [f32; 2],
    /// The input pin inside the group that the land underneath feeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<PinRef>,
    /// The output pin that is the group's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<PinRef>,
    /// Hidden in the Outliner: every node in it cooks as if bypassed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Locked in the Outliner: the nodes in it, and the group itself, cannot be changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

impl Group {
    pub fn new(id: GroupId, name: &str, members: impl IntoIterator<Item = NodeId>) -> Self {
        Group {
            id,
            name: name.into(),
            colour: [96, 128, 160],
            members: members.into_iter().collect(),
            parent: None,
            collapsed: false,
            pos: [0.0; 2],
            entry: None,
            exit: None,
            hidden: false,
            locked: false,
        }
    }
}

/// The messages name nodes and pins by number, as people count them: these reach the status
/// line, the command line and the assistant's repair loop, where `NodeId(7)` and
/// `PinRef { node: NodeId(7), pin: 1 }` read as a crash.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum GraphError {
    #[error("node {} not found", .0.0)]
    NoNode(NodeId),
    #[error("wire would create a cycle")]
    Cycle,
    #[error("input {} of node {} is already connected", .0.pin as u32 + 1, .0.node.0)]
    InputTaken(PinRef),
    #[error("wire not found")]
    NoWire,
    #[error("group {} not found", .0.0)]
    NoGroup(GroupId),
    #[error("{0}")]
    Group(String),
    #[error("node {} does not end with that stroke", .0.0)]
    NoStroke(NodeId),
    #[error("node {} already exists", .0.0)]
    NodeExists(NodeId),
    #[error("node {} has no setting `{}` to reset", .0.0, .1)]
    NoParam(NodeId, String),
    /// The edit does not fit the node schemas (see [`crate::validate`]).
    #[error(transparent)]
    Invalid(#[from] crate::validate::Invalid),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Graph {
    pub nodes: BTreeMap<NodeId, Node>,
    /// Sorted set so serialisation is deterministic.
    pub wires: BTreeSet<Wire>,
    pub next_id: u64,
    /// The node the viewport shows by default (the graph's result).
    #[serde(default)]
    pub output: Option<NodeId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<GroupId, Group>,
}

impl Graph {
    pub fn new() -> Self {
        Graph {
            next_id: 1,
            ..Default::default()
        }
    }

    pub fn alloc_id(&mut self) -> NodeId {
        let id = NodeId(self.next_id);
        self.next_id += 1;
        id
    }

    pub fn node(&self, id: NodeId) -> Result<&Node, GraphError> {
        self.nodes.get(&id).ok_or(GraphError::NoNode(id))
    }

    pub fn node_mut(&mut self, id: NodeId) -> Result<&mut Node, GraphError> {
        self.nodes.get_mut(&id).ok_or(GraphError::NoNode(id))
    }

    /// Insert a node with a fresh id.
    pub fn add_node(&mut self, type_id: &str, params: Params, pos: [f32; 2]) -> NodeId {
        let id = self.alloc_id();
        self.insert_node(Node {
            id,
            type_id: type_id.into(),
            params,
            pos,
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        });
        id
    }

    /// Insert a node that already has an id, replacing any node with that id. Undo, replay and
    /// loading go through [`Self::try_insert_node`], which refuses a duplicate instead.
    pub fn insert_node(&mut self, node: Node) {
        self.next_id = self.next_id.max(node.id.0.saturating_add(1));
        self.nodes.insert(node.id, node);
    }

    /// Insert a node that already has an id (undo, replay, a loaded file); an id already in
    /// use is refused and the graph is left as it was.
    pub fn try_insert_node(&mut self, node: Node) -> Result<(), GraphError> {
        if self.nodes.contains_key(&node.id) {
            return Err(GraphError::NodeExists(node.id));
        }
        self.insert_node(node);
        Ok(())
    }

    /// Remove a node and every wire touching it. Returns the removed node and wires.
    pub fn remove_node(&mut self, id: NodeId) -> Result<(Node, Vec<Wire>), GraphError> {
        let node = self.nodes.remove(&id).ok_or(GraphError::NoNode(id))?;
        let removed: Vec<Wire> = self
            .wires
            .iter()
            .filter(|w| w.from.node == id || w.to.node == id)
            .copied()
            .collect();
        for w in &removed {
            self.wires.remove(w);
        }
        if self.output == Some(id) {
            self.output = None;
        }
        for g in self.groups.values_mut() {
            g.members.remove(&id);
            if g.entry.is_some_and(|p| p.node == id) {
                g.entry = None;
            }
            if g.exit.is_some_and(|p| p.node == id) {
                g.exit = None;
            }
        }
        Ok((node, removed))
    }

    /// Groups that refer to `id` as a member, entry or exit, as they are now.
    pub fn groups_touching(&self, id: NodeId) -> Vec<Group> {
        self.groups
            .values()
            .filter(|g| {
                g.members.contains(&id)
                    || g.entry.is_some_and(|p| p.node == id)
                    || g.exit.is_some_and(|p| p.node == id)
            })
            .cloned()
            .collect()
    }

    /// A group id not in use.
    pub fn next_group_id(&self) -> GroupId {
        GroupId(self.groups.keys().next_back().map_or(1, |g| g.0 + 1))
    }

    /// The group `node` is a direct member of.
    pub fn group_of(&self, node: NodeId) -> Option<GroupId> {
        self.groups
            .values()
            .find(|g| g.members.contains(&node))
            .map(|g| g.id)
    }

    /// True if `inner` is `outer` or nested inside it.
    pub fn group_within(&self, inner: GroupId, outer: GroupId) -> bool {
        let mut cur = Some(inner);
        // Bounded so a malformed parent loop read from disk cannot hang.
        for _ in 0..=self.groups.len() {
            match cur {
                Some(g) if g == outer => return true,
                Some(g) => cur = self.groups.get(&g).and_then(|g| g.parent),
                None => return false,
            }
        }
        false
    }

    /// `start` and the groups it sits in, innermost first (only groups that exist).
    pub fn group_chain(&self, start: Option<GroupId>) -> Vec<GroupId> {
        let mut v = vec![];
        let mut cur = start;
        while let Some(id) = cur {
            // Bounded so a malformed parent loop read from disk cannot hang.
            let Some(grp) = self.groups.get(&id) else {
                break;
            };
            if v.contains(&id) {
                break;
            }
            v.push(id);
            cur = grp.parent;
        }
        v
    }

    /// True when node `id` cooks as bypassed: its own Bypass, or a hidden group it sits in.
    pub fn is_bypassed(&self, id: NodeId) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.bypass)
            || self
                .group_chain(self.group_of(id))
                .iter()
                .any(|g| self.groups[g].hidden)
    }

    /// True when group `id`, or a group it sits in, is locked.
    pub fn group_locked(&self, id: GroupId) -> bool {
        self.group_chain(Some(id))
            .iter()
            .any(|g| self.groups[g].locked)
    }

    /// True when node `id` is locked, or sits in a locked group.
    pub fn is_locked(&self, id: NodeId) -> bool {
        self.nodes.get(&id).is_some_and(|n| n.locked)
            || self.group_of(id).is_some_and(|g| self.group_locked(g))
    }

    /// Every node in `group`, including those in groups nested inside it.
    pub fn group_nodes(&self, group: GroupId) -> BTreeSet<NodeId> {
        self.groups
            .values()
            .filter(|g| self.group_within(g.id, group))
            .flat_map(|g| g.members.iter().copied())
            .collect()
    }

    /// Insert a new group. Its members move out of its parent: they must be direct members of
    /// the parent, or ungrouped for a top-level group.
    pub fn create_group(&mut self, group: Group) -> Result<(), GraphError> {
        if self.groups.contains_key(&group.id) {
            return Err(GraphError::Group(format!(
                "group {} already exists",
                group.id.0
            )));
        }
        if let Some(p) = group.parent
            && !self.groups.contains_key(&p)
        {
            return Err(GraphError::NoGroup(p));
        }
        for &n in &group.members {
            self.node(n)?;
            if self.group_of(n) != group.parent {
                return Err(in_another_group(n));
            }
        }
        check_pins(&group, &group.members)?;
        if let Some(p) = group.parent.and_then(|p| self.groups.get_mut(&p)) {
            p.members.retain(|n| !group.members.contains(n));
        }
        self.groups.insert(group.id, group);
        Ok(())
    }

    /// Remove a group (ungroup): its members return to its parent. `expect` must be the group
    /// as it is now, so that undo restores it exactly. Groups nested inside must be moved out
    /// or ungrouped first.
    pub fn delete_group(&mut self, expect: &Group) -> Result<(), GraphError> {
        let g = self
            .groups
            .get(&expect.id)
            .ok_or(GraphError::NoGroup(expect.id))?;
        if g != expect {
            return Err(GraphError::Group(format!(
                "group {} has changed",
                expect.id.0
            )));
        }
        if self.groups.values().any(|c| c.parent == Some(expect.id)) {
            return Err(GraphError::Group(
                "ungroup the groups inside this one first".into(),
            ));
        }
        let g = self.groups.remove(&expect.id).unwrap();
        if let Some(p) = g.parent.and_then(|p| self.groups.get_mut(&p)) {
            p.members.extend(g.members);
        }
        Ok(())
    }

    /// Replace a group's settings. Members added come from its parent (or the top level);
    /// members dropped go back there.
    pub fn set_group(&mut self, new: &Group) -> Result<(), GraphError> {
        let old = self
            .groups
            .get(&new.id)
            .ok_or(GraphError::NoGroup(new.id))?
            .clone();
        if new.parent != old.parent {
            if !old.members.is_empty() && new.members != old.members {
                return Err(GraphError::Group(
                    "move a group and change its members in separate steps".into(),
                ));
            }
            if let Some(p) = new.parent {
                if !self.groups.contains_key(&p) {
                    return Err(GraphError::NoGroup(p));
                }
                if self.group_within(p, new.id) {
                    return Err(GraphError::Group("a group cannot sit inside itself".into()));
                }
            }
        }
        let home = old.parent;
        for &n in new.members.difference(&old.members) {
            self.node(n)?;
            if self.group_of(n) != home {
                return Err(in_another_group(n));
            }
        }
        let mut nodes = self.group_nodes(new.id);
        nodes.retain(|n| !old.members.contains(n));
        nodes.extend(new.members.iter().copied());
        check_pins(new, &nodes)?;
        let added: Vec<NodeId> = new.members.difference(&old.members).copied().collect();
        let dropped: Vec<NodeId> = old.members.difference(&new.members).copied().collect();
        if let Some(p) = home.and_then(|p| self.groups.get_mut(&p)) {
            p.members.retain(|n| !added.contains(n));
            p.members.extend(dropped);
        }
        self.groups.insert(new.id, new.clone());
        Ok(())
    }

    pub fn connect(&mut self, from: PinRef, to: PinRef) -> Result<Wire, GraphError> {
        self.node(from.node)?;
        self.node(to.node)?;
        if self.input_wire(to).is_some() {
            return Err(GraphError::InputTaken(to));
        }
        if from.node == to.node || self.reaches(to.node, from.node) {
            return Err(GraphError::Cycle);
        }
        let w = Wire { from, to };
        self.wires.insert(w);
        Ok(w)
    }

    pub fn disconnect(&mut self, to: PinRef) -> Result<Wire, GraphError> {
        let w = self.input_wire(to).ok_or(GraphError::NoWire)?;
        self.wires.remove(&w);
        Ok(w)
    }

    pub fn input_wire(&self, to: PinRef) -> Option<Wire> {
        self.wires.iter().find(|w| w.to == to).copied()
    }

    pub fn inputs_of(&self, node: NodeId) -> impl Iterator<Item = &Wire> {
        self.wires.iter().filter(move |w| w.to.node == node)
    }

    /// The wires out of `node`. Wires sort by where they come from, so this reads only them.
    pub fn outputs_of(&self, node: NodeId) -> impl Iterator<Item = &Wire> {
        let first = Wire {
            from: PinRef { node, pin: 0 },
            to: PinRef {
                node: NodeId(0),
                pin: 0,
            },
        };
        self.wires
            .range(first..)
            .take_while(move |w| w.from.node == node)
    }

    /// Every node's input wires, each list in pin order: one pass over the wires, for work
    /// that asks about many nodes (cook order, cache keys) instead of scanning per node.
    pub fn inputs_by_node(&self) -> HashMap<NodeId, Vec<Wire>> {
        let mut by: HashMap<NodeId, Vec<Wire>> = HashMap::new();
        for w in &self.wires {
            by.entry(w.to.node).or_default().push(*w);
        }
        for ins in by.values_mut() {
            ins.sort_by_key(|w| w.to.pin);
        }
        by
    }

    /// True if `from` is upstream of (reaches) `to` by following wires downstream.
    pub fn reaches(&self, from: NodeId, to: NodeId) -> bool {
        let mut stack = vec![from];
        let mut seen = BTreeSet::new();
        while let Some(n) = stack.pop() {
            if n == to {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            stack.extend(self.outputs_of(n).map(|w| w.to.node));
        }
        false
    }

    /// Upstream nodes of `id` (inclusive), in topological (cook) order.
    pub fn ancestors_topo(&self, id: NodeId) -> Vec<NodeId> {
        let mut order = Vec::new();
        let ins = self.inputs_by_node();
        self.post_order([id], &ins, &mut BTreeSet::new(), &mut order);
        order
    }

    /// Every node in topological order (stable: ties broken by id).
    pub fn topo_order(&self) -> Vec<NodeId> {
        let mut order = Vec::new();
        let ins = self.inputs_by_node();
        let roots = self.nodes.keys().copied();
        self.post_order(roots, &ins, &mut BTreeSet::new(), &mut order);
        order
    }

    /// Depth-first post-order from each of `roots` in turn, inputs in pin order, skipping nodes
    /// in `seen`: each node after everything it reads. Iterative, so a long chain cannot
    /// overflow the stack, and a wire loop read from a damaged file cannot hang it.
    pub(crate) fn post_order(
        &self,
        roots: impl IntoIterator<Item = NodeId>,
        ins: &HashMap<NodeId, Vec<Wire>>,
        seen: &mut BTreeSet<NodeId>,
        order: &mut Vec<NodeId>,
    ) {
        let mut stack: Vec<(NodeId, usize)> = Vec::new();
        for root in roots {
            if !seen.insert(root) {
                continue;
            }
            stack.push((root, 0));
            while let Some((n, next)) = stack.last_mut() {
                let wires = ins.get(n).map_or(&[][..], Vec::as_slice);
                match wires.get(*next) {
                    Some(w) => {
                        *next += 1;
                        let up = w.from.node;
                        if self.nodes.contains_key(&up) && seen.insert(up) {
                            stack.push((up, 0));
                        }
                    }
                    None => {
                        order.push(*n);
                        stack.pop();
                    }
                }
            }
        }
    }

    /// Terminal nodes (no outgoing wires), sorted by id.
    pub fn sinks(&self) -> Vec<NodeId> {
        self.nodes
            .keys()
            .filter(|&&id| self.outputs_of(id).next().is_none())
            .copied()
            .collect()
    }

    /// The node to display: explicit output, else the last sink.
    pub fn result_node(&self) -> Option<NodeId> {
        self.output
            .filter(|id| self.nodes.contains_key(id))
            .or_else(|| self.sinks().last().copied())
    }

    /// Nodes whose required inputs are all wired, in topological order. Used to pick something
    /// sensible to show while a graph is half-built (Replay, Wire-it-up, a student mid-edit).
    pub fn cookable_in_order(&self, required: impl Fn(&Node, u16) -> bool) -> Vec<NodeId> {
        let ins = self.inputs_by_node();
        self.topo_order()
            .into_iter()
            .filter(|id| {
                let Some(n) = self.nodes.get(id) else {
                    return false;
                };
                let wired = ins.get(id).map_or(&[][..], Vec::as_slice);
                (0..64u16).all(|pin| !required(n, pin) || wired.iter().any(|w| w.to.pin == pin))
            })
            .collect()
    }

    /// True if the graph is a single chain (each node has ≤1 input and ≤1 output wire), so it
    /// can be shown as a layer stack (PRD FR-L3).
    pub fn is_chain(&self) -> bool {
        self.nodes
            .keys()
            .all(|&id| self.inputs_of(id).count() <= 1 && self.outputs_of(id).count() <= 1)
    }
}

fn in_another_group(n: NodeId) -> GraphError {
    GraphError::Group(format!("node {} is already in another group", n.0))
}

/// A group's entry and exit must be pins of nodes inside it.
fn check_pins(group: &Group, nodes: &BTreeSet<NodeId>) -> Result<(), GraphError> {
    for (what, pin) in [("entry", group.entry), ("exit", group.exit)] {
        if pin.is_some_and(|p| !nodes.contains(&p.node)) {
            return Err(GraphError::Group(format!(
                "the group's {what} must be on a node inside it"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(n: NodeId, p: u16) -> PinRef {
        PinRef { node: n, pin: p }
    }

    #[test]
    fn connect_rejects_cycles_and_double_inputs() {
        let mut g = Graph::new();
        let a = g.add_node("a", Params::new(), [0.0; 2]);
        let b = g.add_node("b", Params::new(), [0.0; 2]);
        let c = g.add_node("c", Params::new(), [0.0; 2]);
        g.connect(pin(a, 0), pin(b, 0)).unwrap();
        g.connect(pin(b, 0), pin(c, 0)).unwrap();
        assert_eq!(g.connect(pin(c, 0), pin(a, 0)), Err(GraphError::Cycle));
        assert_eq!(
            g.connect(pin(a, 0), pin(b, 0)),
            Err(GraphError::InputTaken(pin(b, 0)))
        );
        assert_eq!(g.ancestors_topo(c), vec![a, b, c]);
        assert!(g.is_chain());
        assert_eq!(g.result_node(), Some(c));
        // Said as a person counts, with no Rust type names.
        assert_eq!(
            GraphError::InputTaken(pin(b, 0)).to_string(),
            format!("input 1 of node {} is already connected", b.0)
        );
        assert_eq!(
            GraphError::NoNode(NodeId(7)).to_string(),
            "node 7 not found"
        );
        for e in [
            GraphError::NoGroup(GroupId(3)),
            GraphError::NoStroke(a),
            GraphError::NodeExists(a),
            GraphError::NoParam(a, "height".into()),
        ] {
            let said = e.to_string();
            assert!(!said.contains("Id(") && !said.contains('{'), "{said}");
        }
    }

    #[test]
    fn a_long_chain_orders_without_recursion() {
        // Far deeper than the old recursive visit could go on a test thread's stack.
        let mut g = Graph::new();
        let ids: Vec<NodeId> = (0..200_000)
            .map(|_| g.add_node("n", Params::new(), [0.0; 2]))
            .collect();
        for w in ids.windows(2) {
            g.wires.insert(Wire {
                from: pin(w[0], 0),
                to: pin(w[1], 0),
            });
        }
        assert_eq!(g.ancestors_topo(*ids.last().unwrap()), ids);
        assert_eq!(g.topo_order(), ids);
    }

    #[test]
    fn topo_order_reads_inputs_in_pin_order_and_survives_a_loop() {
        let mut g = Graph::new();
        let [a, b, c, d, e] =
            ["a", "b", "c", "d", "e"].map(|t| g.add_node(t, Params::new(), [0.0; 2]));
        g.connect(pin(a, 0), pin(c, 1)).unwrap();
        g.connect(pin(b, 0), pin(c, 0)).unwrap();
        g.connect(pin(a, 0), pin(d, 0)).unwrap();
        g.connect(pin(c, 0), pin(d, 1)).unwrap();
        assert_eq!(g.ancestors_topo(d), vec![a, b, c, d]);
        assert_eq!(g.ancestors_topo(c), vec![b, a, c]);
        assert_eq!(g.topo_order(), vec![a, b, c, d, e]);
        assert_eq!(g.outputs_of(a).count(), 2);
        assert!(g.outputs_of(e).next().is_none());
        assert_eq!(
            g.cookable_in_order(|n, pin| n.type_id == "d" && pin == 2),
            vec![a, b, c, e]
        );
        // A wire loop from a damaged file ends instead of hanging.
        g.wires.insert(Wire {
            from: pin(d, 0),
            to: pin(a, 0),
        });
        assert_eq!(g.topo_order().len(), 5);
    }

    #[test]
    fn a_node_id_in_use_is_refused() {
        let mut g = Graph::new();
        let a = g.add_node("a", Params::new(), [0.0; 2]);
        let mut twin = g.nodes[&a].clone();
        twin.type_id = "b".into();
        assert_eq!(g.try_insert_node(twin), Err(GraphError::NodeExists(a)));
        assert_eq!(g.nodes[&a].type_id, "a");
    }

    #[test]
    fn remove_node_drops_wires_and_ids_are_not_reused() {
        let mut g = Graph::new();
        let a = g.add_node("a", Params::new(), [0.0; 2]);
        let b = g.add_node("b", Params::new(), [0.0; 2]);
        g.connect(pin(a, 0), pin(b, 0)).unwrap();
        let (_, wires) = g.remove_node(a).unwrap();
        assert_eq!(wires.len(), 1);
        assert!(g.wires.is_empty());
        let c = g.add_node("c", Params::new(), [0.0; 2]);
        assert_ne!(c, a);
    }
}
