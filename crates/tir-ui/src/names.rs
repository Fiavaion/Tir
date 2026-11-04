//! The names the editing panels call nodes and groups by, in one place so a menu, the Outliner
//! and a status message never disagree.

use crate::Core;
use tir_core::{Graph, Group, GroupId, NodeId};

/// A group's name, or "Group" when it has none.
pub(crate) fn group_display(grp: &Group) -> &str {
    if grp.name.trim().is_empty() {
        "Group"
    } else {
        &grp.name
    }
}

/// Group `id`'s name as the panels show it (empty when there is no such group).
pub(crate) fn group_name(g: &Graph, id: GroupId) -> String {
    g.groups
        .get(&id)
        .map(|x| group_display(x).to_string())
        .unwrap_or_default()
}

/// The type label of node `n` ("Fractal Noise"), or "?" when it is gone or unknown.
pub(crate) fn node_label(core: &Core, n: NodeId) -> String {
    core.graph()
        .nodes
        .get(&n)
        .and_then(|node| core.registry.schema(&node.type_id))
        .map_or_else(|| "?".into(), |s| s.label.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nameless_group_is_called_group() {
        let mut grp = Group::new(GroupId(1), "  ", []);
        assert_eq!(group_display(&grp), "Group");
        grp.name = "Banks".into();
        assert_eq!(group_display(&grp), "Banks");
    }
}
