//! The graph document: nodes with stable ids, parameters and wires.

use crate::schema::Params;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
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
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GraphError {
    #[error("node {0:?} not found")]
    NoNode(NodeId),
    #[error("wire would create a cycle")]
    Cycle,
    #[error("input {0:?} already connected")]
    InputTaken(PinRef),
    #[error("wire not found")]
    NoWire,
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
        });
        id
    }

    /// Insert a node that already has an id (used by undo and replay).
    pub fn insert_node(&mut self, node: Node) {
        self.next_id = self.next_id.max(node.id.0 + 1);
        self.nodes.insert(node.id, node);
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
        Ok((node, removed))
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

    pub fn outputs_of(&self, node: NodeId) -> impl Iterator<Item = &Wire> {
        self.wires.iter().filter(move |w| w.from.node == node)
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
        let mut seen = BTreeSet::new();
        fn visit(g: &Graph, n: NodeId, seen: &mut BTreeSet<NodeId>, order: &mut Vec<NodeId>) {
            if !seen.insert(n) {
                return;
            }
            let mut ins: Vec<_> = g.inputs_of(n).collect();
            ins.sort_by_key(|w| w.to.pin);
            for w in ins {
                if g.nodes.contains_key(&w.from.node) {
                    visit(g, w.from.node, seen, order);
                }
            }
            order.push(n);
        }
        visit(self, id, &mut seen, &mut order);
        order
    }

    /// Every node in topological order (stable: ties broken by id).
    pub fn topo_order(&self) -> Vec<NodeId> {
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        for &id in self.nodes.keys() {
            for n in self.ancestors_topo(id) {
                if seen.insert(n) {
                    order.push(n);
                }
            }
        }
        order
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
        self.topo_order()
            .into_iter()
            .filter(|id| {
                let Some(n) = self.nodes.get(id) else {
                    return false;
                };
                (0..64u16).all(|pin| {
                    !required(n, pin) || self.input_wire(PinRef { node: *id, pin }).is_some()
                })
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
