//! The Advanced lesson projects in `lessons/advanced/` (ADVANCED-PLAN phase 6): each passes
//! `tir lesson-check`, is marked Advanced, keeps its predict step last, and every step changes
//! the terrain when done in order, so none is a step that shows nothing.

use std::path::{Path, PathBuf};
use std::process::Command;
use tir_core::{CancelToken, CookTarget, Graph, NodeId, Value};
use tir_learn::StepKind;
use tir_project::Project;

const PROJECTS: [(&str, &str); 2] = [
    ("mask-a-group.tir", "01-mask-a-group.toml"),
    ("draw-a-range.tir", "01-draw-a-range.toml"),
];

fn dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../lessons/advanced")
        .join(name)
}

#[test]
fn the_advanced_lesson_projects_pass_lesson_check() {
    for (project, lesson) in PROJECTS {
        let o = Command::new(env!("CARGO_BIN_EXE_tir"))
            .args(["lesson-check", dir(project).to_str().unwrap(), "--require"])
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{project}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&o.stdout).trim(),
            format!("ok  {lesson}")
        );
    }
}

/// The bits of the graph's result, cooked small on the CPU.
fn result_bits(engine: &tir_core::Engine, p: &Project, g: &Graph) -> Vec<u32> {
    let target = CookTarget::square(129, p.meta.extent);
    let out = g.output.expect("a result node");
    let (v, _) = engine
        .cook(g, out, &target, &CancelToken::new(), None)
        .unwrap();
    match &v[0] {
        Value::Height(f) | Value::Mask(f) => f.data.iter().map(|x| x.to_bits()).collect(),
        other => panic!("result is {other:?}"),
    }
}

#[test]
fn every_step_changes_the_terrain_when_done_in_order_and_predict_comes_last() {
    let engine = tir_cli::make_engine(true);
    for (project, _) in PROJECTS {
        let p = Project::load(&dir(project)).unwrap();
        let lessons = tir_learn::load_lessons(&p).unwrap();
        assert_eq!(lessons.len(), 1, "{project}");
        let l = &lessons[0].1;
        assert!(l.advanced, "{project} is an Advanced lesson");
        let kinds: Vec<StepKind> = l.steps.iter().map(|s| s.kind).collect();
        assert!(kinds.contains(&StepKind::Modify) && kinds.contains(&StepKind::Predict));
        let first_predict = kinds.iter().position(|k| *k == StepKind::Predict).unwrap();
        assert!(
            kinds[first_predict..]
                .iter()
                .all(|k| *k == StepKind::Predict),
            "{project}: predict steps come last, {kinds:?}"
        );
        // As a student would do them: each modify's solution, then each prediction's change,
        // on top of the steps before.
        let mut g = tir_learn::normalised_graph(&p.graph, &tir_nodes::registry());
        for (i, s) in l.steps.iter().enumerate() {
            let mut after = g.clone();
            match s.kind {
                StepKind::Modify => {
                    let sol = s.solution.as_ref().unwrap();
                    after
                        .node_mut(sol.node)
                        .unwrap()
                        .params
                        .insert(sol.param.clone(), sol.value.clone());
                    assert!(
                        s.check.as_ref().unwrap().passes(&after),
                        "{project} step {}",
                        i + 1
                    );
                }
                StepKind::Predict => s.action.as_ref().unwrap().apply(&mut after).unwrap(),
                StepKind::Wire => continue,
            }
            assert_ne!(
                result_bits(&engine, &p, &g),
                result_bits(&engine, &p, &after),
                "{project} step {} changes nothing",
                i + 1
            );
            g = after;
        }
    }
}

#[test]
fn the_mask_lesson_starts_from_a_masked_group_as_mask_this_group_makes_it() {
    let p = Project::load(&dir("mask-a-group.tir")).unwrap();
    let g = &p.graph;
    let (id, grp) = g.groups.iter().next().expect("one group");
    assert_eq!(grp.name, "Erosion");
    let mask = tir_core::groups::masking_node(g, *id).expect("the group is masked");
    assert_eq!(mask, NodeId(4));
    assert_eq!(
        grp.exit.map(|e| e.node),
        Some(mask),
        "its result is the mask node"
    );
    // The Draw a Range Path has one named path.
    let p = Project::load(&dir("draw-a-range.tir")).unwrap();
    let paths = p.graph.nodes[&NodeId(1)].params[tir_core::PATHS_PARAM]
        .paths()
        .unwrap()
        .clone();
    assert_eq!(paths.len(), 1);
    assert_eq!(paths.0[0].name, "Range");
}
