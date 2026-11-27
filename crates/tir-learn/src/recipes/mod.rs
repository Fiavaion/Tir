//! Shipped Recipes (FR-L1). Each is built through the construction log with captions so Replay
//! shows it assembling, carries promoted sliders for the Simple view, and ships lesson scripts.

use crate::lesson::Lesson;
use anyhow::Result;
use std::path::Path;
use tir_core::Action;
use tir_project::Project;
mod builder;
use builder::Builder;
mod desert;
mod hills;
mod mountain;
mod start;
mod water;

#[derive(Clone, Debug)]
pub struct Recipe {
    pub slug: &'static str,
    pub name: &'static str,
    pub grade: &'static str,
    pub description: &'static str,
}

pub fn all_recipes() -> Vec<Recipe> {
    vec![
        Recipe {
            slug: "start-shapes",
            name: "Start from Shapes",
            grade: "starter",
            description: "A flat plain with one sphere on it, already eroded, with rivers and colour. Move it, resize it or add more shapes and watch the erosion work on them.",
        },
        Recipe {
            slug: "rolling-hills",
            name: "Rolling Hills",
            grade: "starter",
            description: "Gentle green hills: noise, a warp and a little erosion.",
        },
        Recipe {
            slug: "desert-mesas",
            name: "Desert Mesas",
            grade: "explorer",
            description: "Flat-topped mesas: caprock cliffs over scree aprons, layered rock, washes across the plain.",
        },
        Recipe {
            slug: "volcanic-island",
            name: "Volcanic Island",
            grade: "explorer",
            description: "A stratovolcano with parasitic cones and a crater, standing on a green coastal plain in a shallow sea.",
        },
        Recipe {
            slug: "alpine-range",
            name: "Alpine Range",
            grade: "explorer",
            description: "Ridged peaks carved by rivers, snow above the snow line.",
        },
        Recipe {
            slug: "river-valley",
            name: "River Valley",
            grade: "builder",
            description: "A tilted plain carved by long rain, with a river and lakes in the valley floor.",
        },
        Recipe {
            slug: "archipelago",
            name: "Archipelago",
            grade: "starter",
            description: "A scatter of green islands with beaches in a shallow sea.",
        },
        Recipe {
            slug: "highland-moor",
            name: "Highland Moor",
            grade: "starter",
            description: "Rounded upland, dark wet hollows, becks running off the tops.",
        },
        Recipe {
            slug: "canyonlands",
            name: "Canyonlands",
            grade: "explorer",
            description: "A high desert plateau cut by deep gorges, with layered walls and a river at the bottom.",
        },
        Recipe {
            slug: "badlands",
            name: "Badlands",
            grade: "explorer",
            description: "Soft striped rock gullied into knife-edge ridges by heavy rain.",
        },
        Recipe {
            slug: "fjord-coast",
            name: "Fjord Coast",
            grade: "builder",
            description: "Glacier-cut valleys drowned by the sea, snow on the tops.",
        },
    ]
}

/// Build a Recipe into `dir` (a `*.tir/` folder) and return the saved project.
pub fn build_recipe(slug: &str, dir: &Path) -> Result<Project> {
    let (mut p, lessons) = recipe_in_memory(slug)?;
    p.save(dir)?;
    for (name, lesson) in lessons {
        std::fs::write(dir.join("lessons").join(name), lesson.to_toml()?)?;
    }
    Ok(p)
}

/// One undoable step that copies Recipe `slug` into `host` as a collapsed group at `pos`
/// (named `name`), without its colour and output nodes. Built in memory: nothing is written.
pub fn insert_recipe_as_group(
    host: &tir_core::Graph,
    slug: &str,
    name: &str,
    pos: [f32; 2],
) -> std::result::Result<Action, String> {
    let (p, _) = recipe_in_memory(slug).map_err(|e| format!("{e:#}"))?;
    tir_core::groups::insert_as_group(host, &p.graph, &tir_core::groups::SCENE_SINKS, name, pos)
}

/// A Recipe's project and lessons, built in memory.
fn recipe_in_memory(slug: &str) -> Result<(Project, Vec<(String, Lesson)>)> {
    let recipe = all_recipes()
        .into_iter()
        .find(|r| r.slug == slug)
        .ok_or_else(|| anyhow::anyhow!("no recipe `{slug}`"))?;
    let mut b = Builder::new(&recipe);
    let lessons = match slug {
        "start-shapes" => start::start_shapes(&mut b),
        "rolling-hills" => hills::rolling_hills(&mut b),
        "desert-mesas" => desert::desert_mesas(&mut b),
        "volcanic-island" => mountain::volcanic_island(&mut b),
        "alpine-range" => mountain::alpine_range(&mut b),
        "river-valley" => water::river_valley(&mut b),
        "archipelago" => water::archipelago(&mut b),
        "highland-moor" => hills::highland_moor(&mut b),
        "canyonlands" => desert::canyonlands(&mut b),
        "badlands" => desert::badlands(&mut b),
        "fjord-coast" => mountain::fjord_coast(&mut b),
        other => anyhow::bail!("recipe `{other}` has no builder"),
    };
    if let Some(e) = b.error {
        anyhow::bail!("recipe `{slug}` could not be built: {e}");
    }
    Ok((b.project, lessons))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lesson::{check_lesson, load_lessons};
    use tir_core::{CancelToken, CookTarget, Engine, History};

    #[test]
    fn a_recipe_inserts_as_a_group_built_in_memory() {
        let tmp = std::env::temp_dir().join("tir-insert-rolling-hills.tir");
        let existed = tmp.exists();
        let host = tir_core::Graph::new();
        let a = insert_recipe_as_group(&host, "rolling-hills", "Rolling Hills", [0.0; 2]).unwrap();
        let mut g = host.clone();
        a.apply(&mut g).unwrap();
        assert_eq!(g.groups.len(), 1);
        assert!(!g.nodes.is_empty());
        assert!(existed || !tmp.exists(), "nothing is written to disk");
        assert!(insert_recipe_as_group(&host, "no-such", "x", [0.0; 2]).is_err());
    }

    #[test]
    fn no_two_nodes_of_a_recipe_touch() {
        // A node is up to about 260 wide and 200 tall.
        for r in all_recipes() {
            let (p, _) = recipe_in_memory(r.slug).unwrap();
            let nodes: Vec<_> = p.graph.nodes.values().collect();
            for (i, a) in nodes.iter().enumerate() {
                for b in &nodes[i + 1..] {
                    let (dx, dy) = ((a.pos[0] - b.pos[0]).abs(), (a.pos[1] - b.pos[1]).abs());
                    assert!(
                        dx >= 300.0 || dy >= 200.0,
                        "{}: {} at {:?} and {} at {:?}",
                        r.slug,
                        a.type_id,
                        a.pos,
                        b.type_id,
                        b.pos
                    );
                }
            }
        }
    }

    #[test]
    fn every_recipe_builds_replays_cooks_and_passes_lesson_check() {
        let reg = tir_nodes::shared_registry();
        let engine = Engine::new(reg.clone());
        for r in all_recipes() {
            let dir = tempfile::tempdir().unwrap();
            let p = build_recipe(r.slug, dir.path()).unwrap();
            let loaded = Project::load(dir.path()).unwrap();
            assert_eq!(loaded.graph, p.graph, "{}", r.slug);
            assert_eq!(
                History::replay(&loaded.history.log, None).unwrap(),
                loaded.graph,
                "{} replay",
                r.slug
            );
            assert!(
                loaded.history.log.iter().any(|e| !e.caption.is_empty()),
                "{} has captions",
                r.slug
            );
            let limit = match r.grade {
                "starter" => 8,
                "explorer" => 20,
                _ => 40,
            };
            assert!(
                loaded.graph.nodes.len() <= limit,
                "{}: {} nodes exceeds {limit}",
                r.slug,
                loaded.graph.nodes.len()
            );
            assert!(!loaded.promoted.is_empty());
            let patterns: Vec<_> = loaded
                .promoted
                .iter()
                .filter(|pr| pr.param == "seed")
                .collect();
            assert_eq!(patterns.len(), 1, "{}: one Pattern slider", r.slug);
            assert_eq!(
                loaded.promoted[0].param, "seed",
                "{}: Pattern first",
                r.slug
            );
            assert_eq!(
                patterns[0].label,
                crate::scenes::PATTERN_LABEL,
                "{}",
                r.slug
            );
            for pr in &loaded.promoted {
                let n = loaded.graph.node(pr.node).unwrap();
                assert!(
                    reg.schema(&n.type_id)
                        .unwrap()
                        .param_schema(&pr.param)
                        .is_some(),
                    "{}: promoted {}.{}",
                    r.slug,
                    n.type_id,
                    pr.param
                );
            }
            // Every node's params are valid for its schema (names exist).
            for n in loaded.graph.nodes.values() {
                let s = reg
                    .schema(&n.type_id)
                    .unwrap_or_else(|| panic!("{}: unknown type {}", r.slug, n.type_id));
                for k in n.params.keys() {
                    assert!(
                        s.param_schema(k).is_some(),
                        "{}: {} has no param {k}",
                        r.slug,
                        n.type_id
                    );
                }
            }
            let out = loaded.graph.result_node().unwrap();
            let t = CookTarget::square(48, loaded.meta.extent);
            let (v, _) = engine
                .cook(
                    &loaded.graph,
                    out,
                    &t,
                    &CancelToken::new(),
                    Some(dir.path()),
                )
                .unwrap_or_else(|e| panic!("{}: {e}", r.slug));
            assert!(v[0].field().unwrap().data.iter().all(|x| x.is_finite()));
            let lessons = load_lessons(&loaded).unwrap();
            assert_eq!(lessons.len(), 3, "{}", r.slug);
            for (name, l) in &lessons {
                check_lesson(&loaded, l, &reg).unwrap_or_else(|e| panic!("{}/{name}: {e}", r.slug));
            }
        }
    }
}
