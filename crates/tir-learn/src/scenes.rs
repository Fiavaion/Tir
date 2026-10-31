//! Shipped Scenes: finished landscapes as plain project files, grouped by kind. Each carries
//! promoted sliders for the Simple view and one short lesson on the landform it shows, but no
//! construction captions; they are worked examples of what the nodes can do, the starting
//! points for new projects, and the worked examples the assistant learns from.
//!
//! The source of truth is `scenes/<slug>.tir/` at the repository root (built from
//! `scenes/specs/<slug>.json` by `scripts/mkscene.py`, sliders and lesson included); the files
//! are compiled in.

use anyhow::{Context, Result};
use std::path::Path;
use tir_project::{Project, ProjectMeta};

#[derive(Clone, Debug)]
pub struct Scene {
    pub slug: &'static str,
    pub name: &'static str,
    /// Which menu group it sits in.
    pub group: &'static str,
    /// The plain-language brief the scene answers.
    pub description: &'static str,
    pub graph_toml: &'static str,
    pub project_toml: &'static str,
    pub promoted_toml: &'static str,
    /// `lessons/01-lesson.toml`.
    pub lesson_toml: &'static str,
}

/// The one lesson file every Scene ships.
pub const SCENE_LESSON: &str = "01-lesson.toml";

/// Label and help of the seed slider every Scene and Recipe promotes on its main shape.
pub const PATTERN_LABEL: &str = "Pattern";
pub const PATTERN_HELP: &str = "Try another version of this landscape with the same settings.";

type RawScene = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

macro_rules! scenes {
    ($( $group:literal : [ $( $slug:literal => $name:literal ),* $(,)? ] ),* $(,)?) => {
        fn raw_scenes() -> Vec<RawScene> {
            vec![$($( (
                $slug,
                $name,
                $group,
                include_str!(concat!("../../../scenes/", $slug, ".tir/graph.toml")),
                include_str!(concat!("../../../scenes/", $slug, ".tir/project.toml")),
                include_str!(concat!("../../../scenes/", $slug, ".tir/promoted.toml")),
                include_str!(concat!("../../../scenes/", $slug, ".tir/lessons/01-lesson.toml")),
            ), )*)*]
        }
    };
}

scenes! {
    "Mountains": [
        "alpine-massif" => "Alpine Massif",
        "glacial-trough" => "Glacial Trough",
        "dolomite-towers" => "Dolomite Towers",
        "icecap-nunataks" => "Icecap Nunataks",
        "mountain-lakes" => "Mountain Lakes",
        "scottish-glen" => "Scottish Glen",
        "appalachian-folds" => "Appalachian Folds",
        "guided-range" => "Guided Range",
    ],
    "Volcanic and craters": [
        "caldera" => "Caldera",
        "shield-volcano-coast" => "Shield Volcano Coast",
        "crater-field" => "Crater Field",
        "meteor-crater" => "Meteor Crater",
    ],
    "Desert": [
        "erg-sand-sea" => "Erg Sand Sea",
        "seif-corridors" => "Seif Corridors",
        "star-dune-field" => "Star Dune Field",
        "monument-buttes" => "Monument Buttes",
        "wadi-canyon" => "Wadi Canyon",
        "hoodoo-badlands" => "Hoodoo Badlands",
        "salt-flat-ranges" => "Salt Flat and Ranges",
    ],
    "Coast and water": [
        "chalk-sea-cliffs" => "Chalk Sea Cliffs",
        "river-delta" => "River Delta",
        "estuary-marsh" => "Estuary Marsh",
        "atoll-lagoon" => "Atoll Lagoon",
        "coastal-dunes" => "Coastal Dunes",
        "river-gorge" => "River Gorge",
        "drawn-river" => "Drawn River",
    ],
    "Temperate and tropical": [
        "rolling-farmland" => "Rolling Farmland",
        "karst-towers" => "Karst Towers",
        "table-mountain" => "Table Mountain",
        "terraced-hills" => "Terraced Hills",
        "rainforest-hills" => "Rainforest Hills",
        "tundra-lakes" => "Tundra Lakes",
    ],
}

/// Every shipped Scene. The list is built once (the picker asks every frame).
pub fn all_scenes() -> Vec<Scene> {
    static ALL: std::sync::OnceLock<Vec<Scene>> = std::sync::OnceLock::new();
    ALL.get_or_init(build_all).clone()
}

fn build_all() -> Vec<Scene> {
    raw_scenes()
        .into_iter()
        .map(
            |(slug, name, group, graph_toml, project_toml, promoted_toml, lesson_toml)| {
                let description = toml::from_str::<ProjectMeta>(project_toml)
                    .map(|m| &*Box::leak(m.description.into_boxed_str()))
                    .unwrap_or("");
                Scene {
                    slug,
                    name,
                    group,
                    description,
                    graph_toml,
                    project_toml,
                    promoted_toml,
                    lesson_toml,
                }
            },
        )
        .collect()
}

pub fn scene(slug: &str) -> Option<Scene> {
    all_scenes().into_iter().find(|s| s.slug == slug)
}

/// One undoable step that copies Scene `slug` into `host` as a collapsed group at `pos`,
/// without its colour and output nodes; its exit is the Scene's result and its entry is left
/// for the student to set (`tir_core::groups::set_group_entry`). For a Recipe or preset, call
/// `tir_core::groups::insert_as_group` with its graph and `SCENE_SINKS`.
pub fn insert_scene_as_group(
    host: &tir_core::Graph,
    slug: &str,
    pos: [f32; 2],
) -> std::result::Result<tir_core::Action, String> {
    let s = scene(slug).ok_or_else(|| format!("There is no Scene called {slug}."))?;
    let src = tir_project::graph_from_toml(s.graph_toml).map_err(|e| format!("{e:#}"))?;
    tir_core::groups::insert_as_group(host, &src, &tir_core::groups::SCENE_SINKS, s.name, pos)
}

/// Write a Scene into `dir` (a `*.tir/` folder) and return the loaded project.
pub fn build_scene(slug: &str, dir: &Path) -> Result<Project> {
    let s = scene(slug).with_context(|| format!("no scene named {slug}"))?;
    std::fs::create_dir_all(dir)?;
    for sub in ["assets", "cache", "lessons"] {
        std::fs::create_dir_all(dir.join(sub))?;
    }
    std::fs::write(dir.join("graph.toml"), s.graph_toml)?;
    std::fs::write(dir.join("project.toml"), s.project_toml)?;
    std::fs::write(dir.join("promoted.toml"), s.promoted_toml)?;
    std::fs::write(dir.join("lessons").join(SCENE_LESSON), s.lesson_toml)?;
    Project::load(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, CookTarget, Engine};

    /// graph.toml exactly as Tír wrote it before graphs had groups.
    #[derive(serde::Serialize)]
    struct GraphDocBeforeGroups {
        next_id: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        output: Option<tir_core::NodeId>,
        nodes: Vec<tir_core::Node>,
        wires: Vec<tir_core::Wire>,
    }

    fn before_groups(g: &tir_core::Graph) -> String {
        toml::to_string_pretty(&GraphDocBeforeGroups {
            next_id: g.next_id,
            output: g.output,
            nodes: g.nodes.values().cloned().collect(),
            wires: g.wires.iter().copied().collect(),
        })
        .unwrap()
    }

    #[test]
    fn every_scene_and_recipe_graph_toml_is_unchanged_by_groups() {
        let mut graphs: Vec<(String, tir_project::Project)> = vec![];
        for s in all_scenes() {
            let dir = tempfile::tempdir().unwrap();
            graphs.push((s.slug.into(), build_scene(s.slug, dir.path()).unwrap()));
        }
        for r in crate::all_recipes() {
            let dir = tempfile::tempdir().unwrap();
            let p = crate::build_recipe(r.slug, dir.path()).unwrap();
            let on_disk = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
            assert_eq!(on_disk, before_groups(&p.graph), "{}", r.slug);
            graphs.push((r.slug.into(), p));
        }
        for (slug, p) in graphs {
            assert!(p.graph.groups.is_empty(), "{slug}");
            let text = p.graph_toml().unwrap();
            assert_eq!(text, before_groups(&p.graph), "{slug}");
            assert!(!text.contains("group"), "{slug}");
        }
    }

    /// Sliders on a rivers node that shape the valley rather than the water.
    const WIDTH_AS_SHAPE: [(&str, &str); 3] = [
        ("glacial-trough", "Trough width"),
        ("scottish-glen", "Glen floor width"),
        ("wadi-canyon", "Wadi width"),
    ];

    #[test]
    fn every_scene_promoted_toml_is_unchanged_by_load_and_save() {
        for s in all_scenes() {
            let sliders = tir_project::promoted_from_toml(s.promoted_toml).unwrap();
            // A section is written only where a spec chooses one (a rivers node used to carve
            // a valley floor is Shape, not Water).
            for p in &sliders {
                assert_eq!(
                    p.section.is_some(),
                    WIDTH_AS_SHAPE.contains(&(s.slug, p.label.as_str())),
                    "{}: {}",
                    s.slug,
                    p.label
                );
            }
            assert_eq!(
                tir_project::promoted_to_toml(&sliders).unwrap(),
                s.promoted_toml,
                "{}: promoted.toml changes on re-save",
                s.slug
            );
            // Through a full project save too.
            let dir = tempfile::tempdir().unwrap();
            let mut p = build_scene(s.slug, dir.path()).unwrap();
            p.save(dir.path()).unwrap();
            assert_eq!(
                std::fs::read_to_string(dir.path().join("promoted.toml")).unwrap(),
                s.promoted_toml,
                "{}",
                s.slug
            );
        }
    }

    #[test]
    fn every_scene_has_no_material_and_its_files_ignore_one() {
        const FILES: [&str; 4] = [
            "project.toml",
            "graph.toml",
            "promoted.toml",
            "history.jsonl",
        ];
        for s in all_scenes() {
            let dir = tempfile::tempdir().unwrap();
            let mut p = build_scene(s.slug, dir.path()).unwrap();
            assert!(p.materials.is_none(), "{}", s.slug);
            p.save(dir.path()).unwrap();
            assert!(!dir.path().join("materials.toml").exists(), "{}", s.slug);
            assert!(!dir.path().join("materials").exists(), "{}", s.slug);
            let read = || FILES.map(|f| std::fs::read(dir.path().join(f)).unwrap());
            let plain = read();
            // Adding a material touches only materials.toml and materials/; removing it again
            // leaves the project files exactly as they were.
            p.materials = Some(tir_core::Materials::starter());
            p.save(dir.path()).unwrap();
            assert!(dir.path().join("materials.toml").exists());
            assert_eq!(read(), plain, "{}", s.slug);
            p.materials = None;
            p.save(dir.path()).unwrap();
            assert!(!dir.path().join("materials.toml").exists());
            assert_eq!(read(), plain, "{}", s.slug);
        }
    }

    #[test]
    fn every_scene_slider_has_a_section_and_pattern_is_the_seed() {
        use tir_core::Section;
        let reg = tir_nodes::shared_registry();
        for s in all_scenes() {
            let dir = tempfile::tempdir().unwrap();
            let p = build_scene(s.slug, dir.path()).unwrap();
            let sections: Vec<Section> = p
                .promoted
                .iter()
                .map(|pr| pr.resolved_section(&p.graph, &reg))
                .collect();
            assert_eq!(sections[0], Section::Pattern, "{}", s.slug);
            assert_eq!(
                sections.iter().filter(|x| **x == Section::Pattern).count(),
                1,
                "{}",
                s.slug
            );
            for (pr, sec) in p.promoted.iter().zip(&sections) {
                if pr.label == "Erosion age" {
                    assert_eq!(*sec, Section::Erosion, "{}", s.slug);
                }
                if pr.label == "Snow line" {
                    assert_eq!(*sec, Section::Surface, "{}", s.slug);
                }
                if WIDTH_AS_SHAPE.contains(&(s.slug, pr.label.as_str())) {
                    assert_eq!(*sec, Section::Shape, "{}: {}", s.slug, pr.label);
                }
            }
        }
    }

    #[test]
    fn the_scene_list_is_built_once() {
        // Descriptions are leaked when the list is built; one address means one build.
        let (a, b) = (all_scenes(), all_scenes());
        assert!(std::ptr::eq(a[0].description, b[0].description));
    }

    #[test]
    fn every_scene_loads_and_cooks() {
        let reg = tir_nodes::shared_registry();
        let engine = Engine::new(reg.clone());
        for s in all_scenes() {
            let dir = tempfile::tempdir().unwrap();
            let p = build_scene(s.slug, dir.path()).unwrap();
            assert!(!s.description.is_empty(), "{} has no description", s.slug);
            let node = p.graph.result_node().expect("output node");
            let target = CookTarget::square(65, p.meta.extent);
            let (v, _) = engine
                .cook(&p.graph, node, &target, &CancelToken::new(), None)
                .unwrap_or_else(|e| panic!("{} failed to cook: {e}", s.slug));
            let f = v[0].field().expect("height output");
            assert!(f.data.iter().all(|x| x.is_finite()), "{} has NaN", s.slug);
        }
    }

    #[test]
    fn every_scene_has_world_unit_sliders_and_a_lesson_that_passes_lesson_check() {
        use crate::lesson::{check_lesson, load_lessons, normalised_graph};
        use tir_core::{ParamKind, Unit};
        let reg = tir_nodes::shared_registry();
        let repo_scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes");
        for s in all_scenes() {
            let dir = tempfile::tempdir().unwrap();
            let p = build_scene(s.slug, dir.path()).unwrap();
            let g = normalised_graph(&p.graph, &reg);
            // One Pattern slider (a seed on the main shape) plus 3 to 5 world-unit sliders.
            let (pattern, world): (Vec<_>, Vec<_>) =
                p.promoted.iter().partition(|pr| pr.param == "seed");
            assert!(
                (3..=5).contains(&world.len()),
                "{}: {} sliders",
                s.slug,
                world.len()
            );
            assert_eq!(pattern.len(), 1, "{}: one Pattern slider", s.slug);
            assert_eq!(p.promoted[0].param, "seed", "{}: Pattern first", s.slug);
            let pr = pattern[0];
            assert_eq!(
                (pr.label.as_str(), pr.help.as_str()),
                (PATTERN_LABEL, PATTERN_HELP),
                "{}",
                s.slug
            );
            let node = g.node(pr.node).unwrap();
            assert!(
                matches!(
                    reg.schema(&node.type_id)
                        .unwrap()
                        .param_schema("seed")
                        .unwrap()
                        .kind,
                    ParamKind::Seed { .. }
                ),
                "{}: Pattern is not a seed",
                s.slug
            );
            for pr in world {
                let what = format!("{}: slider {}", s.slug, pr.label);
                assert!(
                    !pr.label.is_empty() && !pr.help.is_empty(),
                    "{what}: no help"
                );
                assert!(
                    matches!(pr.unit, Unit::Metres | Unit::Degrees | Unit::Years),
                    "{what}: {:?} is not a world unit",
                    pr.unit
                );
                let node = g
                    .node(pr.node)
                    .unwrap_or_else(|_| panic!("{what}: no node"));
                let ps = reg
                    .schema(&node.type_id)
                    .and_then(|sc| sc.param_schema(&pr.param))
                    .unwrap_or_else(|| panic!("{what}: {} has no {}", node.type_id, pr.param));
                let ParamKind::Float { min, max, .. } = ps.kind else {
                    panic!("{what}: not a number")
                };
                assert!(
                    min <= pr.min && pr.min < pr.max && pr.max <= max,
                    "{what}: {}..{} outside {min}..{max}",
                    pr.min,
                    pr.max
                );
                let v = node.params[&pr.param].as_f32();
                assert!(
                    (pr.min..=pr.max).contains(&v),
                    "{what}: value {v} off the slider"
                );
            }
            let lessons = load_lessons(&p).unwrap();
            assert_eq!(lessons.len(), 1, "{}", s.slug);
            for (name, l) in &lessons {
                assert_eq!(name, SCENE_LESSON);
                assert!((2..=4).contains(&l.steps.len()), "{}: steps", s.slug);
                check_lesson(&p, l, &reg).unwrap_or_else(|e| panic!("{}/{name}: {e}", s.slug));
            }
            // Only the lesson that is compiled in may sit in the shipped folder.
            let shipped: Vec<_> =
                std::fs::read_dir(repo_scenes.join(format!("{}.tir/lessons", s.slug)))
                    .unwrap()
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
            assert_eq!(shipped, [SCENE_LESSON], "{}", s.slug);
        }
    }
}
