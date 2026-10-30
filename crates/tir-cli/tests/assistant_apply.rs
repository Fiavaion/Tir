//! `tir ai --apply` makes the same lock check as the app's Assistant panel.

use tir_core::{Action, ParamValue, Params};
use tir_project::Project;

#[test]
fn a_plan_that_changes_a_locked_node_is_not_applied() {
    let mut p = Project::new("t");
    let a = p.graph.add_node("t", Params::new(), [0.0; 2]);
    let b = p.graph.add_node("t", Params::new(), [0.0; 2]);
    p.graph.node_mut(b).unwrap().locked = true;
    let set = |node| Action::SetParam {
        node,
        name: "v".into(),
        old: None,
        new: ParamValue::Float(1.0),
    };
    let before = p.graph.clone();
    let err = tir_cli::apply_assistant_plan(&mut p, vec![set(a), set(b)]).unwrap_err();
    assert_eq!(err.to_string(), tir_cli::PLAN_LOCKED);
    assert_eq!(p.graph, before, "nothing applied");
    assert!(!p.history.can_undo());
    tir_cli::apply_assistant_plan(&mut p, vec![set(a)]).unwrap();
    assert!(p.graph.nodes[&a].params.contains_key("v"));
}
