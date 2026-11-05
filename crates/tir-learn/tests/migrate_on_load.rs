//! A project saved by an older Tír opens showing the current params at once (not only after
//! the next cook), and saves them back in the new form.

use tir_core::{ParamValue, Params};
use tir_project::Project;

fn params(items: &[(&str, ParamValue)]) -> Params {
    items
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

#[test]
fn old_params_open_as_the_new_ones_and_are_saved_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Project::new("Old");
    let send = p.graph.add_node(
        "send_to_unreal",
        params(&[("resolution", ParamValue::Int(1000))]),
        [0.0, 0.0],
    );
    let none = p.graph.add_node(
        "surface_colour",
        params(&[
            ("snow_line", ParamValue::Float(9000.0)),
            ("sea_level", ParamValue::Float(-9999.0)),
        ]),
        [0.0, 100.0],
    );
    let real = p.graph.add_node(
        "surface_colour",
        params(&[
            ("snow_line", ParamValue::Float(2200.0)),
            ("sea_level", ParamValue::Float(40.0)),
        ]),
        [0.0, 200.0],
    );
    p.save(dir.path()).unwrap();

    let mut q = Project::load(dir.path()).unwrap();
    let n = &q.graph.nodes;
    assert_eq!(
        n[&send].params["resolution"],
        ParamValue::Enum("1009".into())
    );
    assert!(!n[&none].params["snow"].as_bool() && !n[&none].params["sea"].as_bool());
    assert!(n[&real].params["snow"].as_bool() && n[&real].params["sea"].as_bool());
    assert_eq!(n[&real].params["snow_line"].as_f32(), 2200.0);
    assert_eq!(n[&real].params["sea_level"].as_f32(), 40.0);

    // Saved back in the new form, and stable on the next load.
    q.save(dir.path()).unwrap();
    let text = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
    assert!(!text.contains("9000") && !text.contains("-9999"), "{text}");
    let r = Project::load(dir.path()).unwrap();
    assert_eq!(r.graph, q.graph);
}
