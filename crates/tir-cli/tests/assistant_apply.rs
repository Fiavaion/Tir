//! `tir ai --apply` makes the same lock check as the app's Assistant panel, and checks every
//! action against the node schemas before anything is applied.

use tir_core::{Action, NodeId, ParamValue, Params, PinRef, Wire};
use tir_project::Project;

fn set(node: NodeId, name: &str, v: ParamValue) -> Action {
    Action::SetParam {
        node,
        name: name.into(),
        old: None,
        new: v,
    }
}

#[test]
fn a_plan_that_changes_a_locked_node_is_not_applied() {
    let mut p = Project::new("t");
    let a = p.graph.add_node("fractal_noise", Params::new(), [0.0; 2]);
    let b = p.graph.add_node("fractal_noise", Params::new(), [0.0; 2]);
    p.graph.node_mut(b).unwrap().locked = true;
    let h = |node| set(node, "height", ParamValue::Float(100.0));
    let before = p.graph.clone();
    let err = tir_cli::apply_assistant_plan(&mut p, vec![h(a), h(b)]).unwrap_err();
    assert_eq!(err.to_string(), tir_cli::PLAN_LOCKED);
    assert_eq!(p.graph, before, "nothing applied");
    assert!(!p.history.can_undo());
    tir_cli::apply_assistant_plan(&mut p, vec![h(a)]).unwrap();
    assert!(p.graph.nodes[&a].params.contains_key("height"));
}

#[test]
fn a_hostile_plan_is_not_applied_and_numbers_are_clamped() {
    let mut p = Project::new("t");
    let a = p.graph.add_node("fractal_noise", Params::new(), [0.0; 2]);
    let t = p.graph.add_node("terrace", Params::new(), [0.0; 2]);
    let wire = |pin| Action::Connect {
        wire: Wire {
            from: PinRef { node: a, pin: 0 },
            to: PinRef { node: t, pin },
        },
    };
    let good = set(a, "height", ParamValue::Float(100.0));
    let before = p.graph.clone();
    for (bad, says) in [
        (set(a, "wobble", ParamValue::Float(1.0)), "wobble"),
        (set(a, "height", ParamValue::Text("tall".into())), "tall"),
        (wire(9), "no input 10"),
    ] {
        // The good first action is not applied either: the plan is checked as a whole.
        let err = tir_cli::apply_assistant_plan(&mut p, vec![good.clone(), bad]).unwrap_err();
        assert!(err.to_string().contains(says), "{err:#}");
        assert_eq!(p.graph, before);
        assert!(!p.history.can_undo());
    }
    tir_cli::apply_assistant_plan(
        &mut p,
        vec![set(a, "height", ParamValue::Float(1e12)), wire(0)],
    )
    .unwrap();
    let reg = tir_nodes::registry();
    let height = reg
        .schema("fractal_noise")
        .unwrap()
        .param_schema("height")
        .unwrap();
    assert_eq!(
        p.graph.nodes[&a].params["height"],
        height.clamp(ParamValue::Float(1e12))
    );
    assert_eq!(p.graph.wires.len(), 1);
}
