//! The Learn layer (PRD §7.4): shipped Recipes, lesson scripts and their checker.
//!
//! A Recipe is an ordinary project built through the construction log with author captions,
//! so Replay (FR-L4) can show it assembling node by node. Lessons are text files
//! (`lessons/*.toml`) with Predict, Modify and Wire-it-up steps (FR-L5–L7, L11).

pub mod advanced_lessons;
pub mod lesson;
pub mod recipes;
pub mod scenes;

pub use advanced_lessons::{
    AdvancedLesson, advanced_lesson, all_advanced_lessons, build_advanced_lesson,
};
pub use lesson::{Lesson, Step, StepKind, check_lesson, load_lessons, normalised_graph};
pub use recipes::{Recipe, all_recipes, build_recipe, insert_recipe_as_group};
pub use scenes::{Scene, all_scenes, build_scene, insert_scene_as_group};

#[cfg(test)]
mod tests {
    use tir_project::Project;

    /// Every Recipe, Scene and Advanced lesson project, built into a temporary folder.
    fn every_project() -> Vec<(String, Project, tempfile::TempDir)> {
        let mut out = vec![];
        for r in crate::all_recipes() {
            let dir = tempfile::tempdir().unwrap();
            let p = crate::build_recipe(r.slug, dir.path()).unwrap();
            out.push((format!("recipe {}", r.slug), p, dir));
        }
        for s in crate::all_scenes() {
            let dir = tempfile::tempdir().unwrap();
            let p = crate::build_scene(s.slug, dir.path()).unwrap();
            out.push((format!("scene {}", s.slug), p, dir));
        }
        for l in crate::all_advanced_lessons() {
            let dir = tempfile::tempdir().unwrap();
            let p = crate::build_advanced_lesson(l.slug, dir.path()).unwrap();
            out.push((format!("lesson {}", l.slug), p, dir));
        }
        out
    }

    /// The node panel shows a node's key settings and keeps the rest behind "More settings",
    /// which it opens by itself for the setting a Modify step checks. Any other setting a step
    /// names that is not a key setting must be pointed out as being under More settings.
    #[test]
    fn every_setting_a_lesson_names_can_be_found_in_the_node_panel() {
        let reg = tir_nodes::shared_registry();
        let mut hidden = vec![];
        for (name, p, _dir) in every_project() {
            for (file, lesson) in crate::load_lessons(&p).unwrap() {
                for (i, step) in lesson.steps.iter().enumerate() {
                    // The label of the setting the step checks: the panel shows it.
                    let shown = step.target().and_then(|(id, param)| {
                        let n = p.graph.nodes.get(&id)?;
                        Some(reg.schema(&n.type_id)?.param_schema(param)?.label.clone())
                    });
                    let texts = std::iter::once(&step.prompt).chain(&step.hints);
                    for text in texts {
                        if text.contains("More settings") {
                            continue;
                        }
                        for n in p.graph.nodes.values() {
                            let Some(s) = reg.schema(&n.type_id) else {
                                continue;
                            };
                            // A node with no key settings shows them all.
                            if !s.params.iter().any(|p| p.key) {
                                continue;
                            }
                            for ps in s.params.iter().filter(|p| !p.key) {
                                let opened = shown.as_ref() == Some(&ps.label);
                                if text.contains(ps.label.as_str()) && !opened {
                                    hidden.push(format!(
                                        "{name} {file} step {}: {} on node {} ({}) in {text:?}",
                                        i + 1,
                                        ps.label,
                                        n.id.0,
                                        s.label
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(hidden.is_empty(), "{}", hidden.join("\n"));
    }
}
