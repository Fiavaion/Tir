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

/// Pin `pin` of node `n`, cooked small on the CPU.
fn cooked(p: &Project, g: &Graph, n: u64, pin: usize) -> tir_core::Field {
    let engine = tir_cli::make_engine(true);
    let target = CookTarget::square(129, p.meta.extent);
    let (v, _) = engine
        .cook(g, NodeId(n), &target, &CancelToken::new(), None)
        .unwrap();
    (**v[pin].field().unwrap()).clone()
}

/// The graph after the lesson's modify steps, as the student leaves it before the prediction.
fn after_modify_steps(p: &Project) -> Graph {
    let lessons = tir_learn::load_lessons(p).unwrap();
    let mut g = tir_learn::normalised_graph(&p.graph, &tir_nodes::registry());
    for s in lessons[0]
        .1
        .steps
        .iter()
        .filter(|s| s.kind == StepKind::Modify)
    {
        let sol = s.solution.as_ref().unwrap();
        g.node_mut(sol.node)
            .unwrap()
            .params
            .insert(sol.param.clone(), sol.value.clone());
    }
    g
}

/// Mean height and mean steepness (height change per cell, from central differences) of `h`
/// where `mask` is above one half. Steepness is the ruggedness measure: scree relaxes steep
/// ground into straight slopes, so a cell's bump against its neighbours' mean says little
/// about how rugged an eroded range is, while its slopes do.
fn band_stats(h: &tir_core::Field, mask: &tir_core::Field) -> (f32, f32, usize) {
    let (w, ht) = (h.w as usize, h.h as usize);
    let (mut sum, mut steep, mut n) = (0.0, 0.0, 0);
    for y in 1..ht - 1 {
        for x in 1..w - 1 {
            if mask.data[y * w + x] <= 0.5 {
                continue;
            }
            let gx = (h.data[y * w + x + 1] - h.data[y * w + x - 1]) / 2.0;
            let gy = (h.data[(y + 1) * w + x] - h.data[(y - 1) * w + x]) / 2.0;
            sum += h.data[y * w + x];
            steep += (gx * gx + gy * gy).sqrt();
            n += 1;
        }
    }
    (sum / n as f32, steep / n as f32, n)
}

/// What the Draw a Range prediction says Plateau does, checked on the cook: across the band
/// the land is raised higher and more of it carries the steered peaks, so its slopes are
/// steeper than under Ridge: more rugged, not a flat top.
#[test]
fn the_draw_a_range_prediction_matches_the_cook() {
    let p = Project::load(&dir("draw-a-range.tir")).unwrap();
    let ridge = after_modify_steps(&p);
    let lessons = tir_learn::load_lessons(&p).unwrap();
    let predict = lessons[0].1.steps.last().unwrap();
    let claim = &predict.options[predict.answer.unwrap()];
    assert!(
        claim.contains("broader and more rugged"),
        "the answer is the claim checked here: {claim}"
    );
    let mut plateau = ridge.clone();
    predict
        .action
        .as_ref()
        .unwrap()
        .apply(&mut plateau)
        .unwrap();
    let out = p.graph.output.unwrap().0;
    let mask = cooked(&p, &ridge, 1, 1);
    let (r_mean, r_steep, n) = band_stats(&cooked(&p, &ridge, out, 0), &mask);
    let (p_mean, p_steep, _) = band_stats(&cooked(&p, &plateau, out, 0), &mask);
    assert!(n > 500, "the band covers part of the map");
    assert!(
        p_mean > r_mean * 1.1,
        "the band is raised: {p_mean} against {r_mean}"
    );
    assert!(
        p_steep > r_steep * 1.1,
        "more rugged, steeper: {p_steep} against {r_steep}"
    );
}

/// Mask a Group's first step says From selects the high ground, about a quarter of the map:
/// anywhere in the range its check allows selects the high ground only, never nearly all of it.
#[test]
fn the_mask_lesson_selects_the_high_ground() {
    let p = Project::load(&dir("mask-a-group.tir")).unwrap();
    let lessons = tir_learn::load_lessons(&p).unwrap();
    let step = &lessons[0].1.steps[0];
    let check = step.check.as_ref().unwrap();
    let land = cooked(&p, &p.graph, 1, 0);
    let (lo, hi) = land.min_max();
    let share = |from: f32| {
        land.data.iter().filter(|&&h| h >= from).count() as f32 / land.data.len() as f32
    };
    let from = step.solution.as_ref().unwrap().value.as_f32();
    assert!(from > lo && from < hi, "{from} in {lo}..{hi}");
    assert!(
        (0.2..=0.35).contains(&share(from)),
        "the solution selects {}",
        share(from)
    );
    for edge in [check.min.unwrap(), check.max.unwrap()] {
        assert!(
            (0.05..=0.55).contains(&share(edge)),
            "From {edge} m selects {} of the map",
            share(edge)
        );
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
