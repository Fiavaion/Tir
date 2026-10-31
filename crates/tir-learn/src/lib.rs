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
