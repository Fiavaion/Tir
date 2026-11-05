//! Nothing shipped wires a Height straight into a Mask input: each one goes through a
//! Normalize's Mask output (`tir_core::height_mask`), so no Scene, Recipe or lesson relies on
//! the pointwise clamp, and none opens with a Normalize put in or a load warning.

use tir_core::height_mask::needs_normalize;
use tir_core::{Graph, Registry};

fn direct(name: &str, g: &Graph, reg: &Registry) -> Vec<String> {
    g.wires
        .iter()
        .filter(|w| needs_normalize(g, reg, w.from, w.to))
        .map(|w| {
            format!(
                "{name}: {} {} -> {} {}",
                g.nodes[&w.from.node].type_id, w.from.pin, g.nodes[&w.to.node].type_id, w.to.pin
            )
        })
        .collect()
}

#[test]
fn no_shipped_graph_wires_a_height_straight_into_a_mask() {
    let reg = tir_nodes::registry();
    let mut found = vec![];
    for s in tir_learn::scenes::all_scenes() {
        let d = tempfile::tempdir().unwrap();
        let p = tir_learn::scenes::build_scene(s.slug, &d.path().join("s.tir")).unwrap();
        assert!(
            p.load_warnings.is_empty(),
            "{}: {:?}",
            s.slug,
            p.load_warnings
        );
        found.extend(direct(&format!("scene {}", s.slug), &p.graph, &reg));
    }
    for r in tir_learn::recipes::all_recipes() {
        let d = tempfile::tempdir().unwrap();
        let p = tir_learn::recipes::build_recipe(r.slug, &d.path().join("r.tir")).unwrap();
        found.extend(direct(&format!("recipe {}", r.slug), &p.graph, &reg));
    }
    for l in tir_learn::advanced_lessons::all_advanced_lessons() {
        let d = tempfile::tempdir().unwrap();
        let p = tir_learn::advanced_lessons::build_advanced_lesson(l.slug, &d.path().join("l.tir"))
            .unwrap();
        assert!(
            p.load_warnings.is_empty(),
            "{}: {:?}",
            l.slug,
            p.load_warnings
        );
        found.extend(direct(&format!("lesson {}", l.slug), &p.graph, &reg));
    }
    assert!(found.is_empty(), "{found:#?}");
}
