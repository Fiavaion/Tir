//! Graph lints: plain-language warnings about graphs that cook but give a wrong-looking result.

use crate::{DataKind, Graph, NodeId, Registry};
use std::collections::BTreeSet;

/// Plain-language warnings for `graph`, one sentence each, in a stable order.
pub fn lint(graph: &Graph, registry: &Registry) -> Vec<String> {
    rivers_last(graph, registry)
}

/// Rivers lays its water on the ground it is given. A node that changes the height between
/// Rivers and the result moves the ground the viewport draws away from that water, so it
/// floats, sinks or runs uphill. A later Rivers lays the water again, so the check stops there.
fn rivers_last(graph: &Graph, registry: &Registry) -> Vec<String> {
    let Some(result) = graph.result_node() else {
        return vec![];
    };
    let label = |id: NodeId| {
        let ty = &graph.nodes[&id].type_id;
        registry
            .schema(ty)
            .map(|s| s.label.clone())
            .unwrap_or_else(|| ty.clone())
    };
    let changes_height = |id: NodeId| {
        let n = &graph.nodes[&id];
        !graph.is_bypassed(id)
            && registry
                .schema(&n.type_id)
                .is_some_and(|s| s.outputs.iter().any(|o| o.kind == DataKind::Height))
    };
    let is_rivers = |id: NodeId| {
        let n = &graph.nodes[&id];
        n.type_id == "rivers" && !graph.is_bypassed(id)
    };
    // `from` changes what the result shows without a Rivers in between to lay the water again.
    let shows = |from: NodeId| {
        let mut todo = vec![from];
        let mut seen = BTreeSet::new();
        while let Some(n) = todo.pop() {
            if !seen.insert(n) || !graph.nodes.contains_key(&n) {
                continue;
            }
            if n != from && is_rivers(n) {
                continue;
            }
            if n == result {
                return true;
            }
            todo.extend(graph.outputs_of(n).map(|w| w.to.node));
        }
        false
    };
    let mut out = Vec::new();
    for &id in graph.nodes.keys() {
        if !is_rivers(id) || !shows(id) {
            continue;
        }
        let mut after = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut todo: Vec<NodeId> = graph.outputs_of(id).map(|w| w.to.node).collect();
        while let Some(n) = todo.pop() {
            if !seen.insert(n) || !graph.nodes.contains_key(&n) {
                continue;
            }
            if is_rivers(n) {
                continue;
            }
            if changes_height(n) && shows(n) {
                after.insert(label(n));
            }
            todo.extend(graph.outputs_of(n).map(|w| w.to.node));
        }
        if !after.is_empty() {
            let names: Vec<String> = after.into_iter().collect();
            out.push(format!(
                "{} changes the ground after {} laid its water, so the water may float or run \
                 uphill. Put {} last, just before the result.",
                names.join(", "),
                label(id),
                label(id)
            ));
        }
    }
    out.dedup();
    out
}
