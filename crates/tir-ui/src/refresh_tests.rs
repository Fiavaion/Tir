//! Shipped Recipes, Scenes and Advanced lessons open as copies in the Tír folder.

use crate::refresh_shipped;
use tir_project::Project;

/// The tests that open Advanced lessons share this run's Documents/Tir/Lessons folder.
static LESSONS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn a_changed_shipped_copy_is_kept_and_an_untouched_one_is_replaced() {
    let root = std::env::temp_dir().join(format!("tir-refresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("rolling-hills.tir");
    let build = |d: &std::path::Path| tir_learn::build_recipe("rolling-hills", d).map(|_| ());
    assert_eq!(refresh_shipped(&dir, build).unwrap(), None);
    // Opening it again without changes keeps nothing extra.
    assert_eq!(refresh_shipped(&dir, build).unwrap(), None);
    // A student's edit survives the next open.
    let g = dir.join("graph.toml");
    let edited = std::fs::read_to_string(&g).unwrap() + "\n# edited\n";
    std::fs::write(&g, &edited).unwrap();
    let kept = refresh_shipped(&dir, build).unwrap().expect("edits kept");
    assert!(kept.ends_with("rolling-hills (your edits 1).tir"));
    assert_eq!(
        std::fs::read_to_string(kept.join("graph.toml")).unwrap(),
        edited
    );
    assert_ne!(std::fs::read_to_string(&g).unwrap(), edited);
    std::fs::remove_dir_all(&root).unwrap();
}

/// Every file under the shipped `lessons/advanced/` folder with its bytes.
fn shipped_lessons() -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lessons/advanced");
    let mut out = vec![];
    let mut stack = vec![root];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((p.clone(), std::fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn an_advanced_lesson_opens_as_a_copy_in_lessons_and_saves_never_reach_the_shipped_files() {
    let _one_at_a_time = crate::test_support::one_at_a_time(&LESSONS, "refresh_tests::LESSONS");
    let before = shipped_lessons();
    assert!(before.len() >= 6, "both lessons are in the repository");
    for l in tir_learn::all_advanced_lessons() {
        let mut p = crate::open_advanced_lesson(l.slug).unwrap();
        let dir = crate::tir_home()
            .join("Lessons")
            .join(format!("{}.tir", l.slug));
        assert_eq!(p.dir.as_deref(), Some(dir.as_path()), "{}", l.slug);
        assert_eq!(p.meta.name, l.name);
        let lessons = tir_learn::load_lessons(&p).unwrap();
        assert!(lessons.len() == 1 && lessons[0].1.advanced, "{}", l.slug);
        // The student changes it and saves: the save goes to the copy.
        p.meta.description.push_str(" (changed)");
        p.save(&dir).unwrap();
        assert_eq!(
            shipped_lessons(),
            before,
            "{}: shipped files changed",
            l.slug
        );
        // Opening it again gives a fresh copy and keeps the changed one beside it.
        let again = crate::open_advanced_lesson(l.slug).unwrap();
        assert_eq!(again.meta.description, l.description);
        let kept = dir
            .parent()
            .unwrap()
            .join(format!("{} (your edits 1).tir", l.slug));
        assert!(
            Project::load(&kept)
                .unwrap()
                .meta
                .description
                .ends_with("(changed)"),
            "{}",
            l.slug
        );
    }
    assert_eq!(shipped_lessons(), before);
    std::fs::remove_dir_all(crate::tir_home().join("Lessons")).unwrap();
}

/// Choosing an Advanced lesson opens that lesson (not a Scene or Recipe of the same name),
/// and its lessons panel shows in the modes whose picker offers it.
#[test]
fn replacing_with_a_lesson_opens_it_with_its_panel() {
    use crate::{Core, Mode, Replace, learn, load_shipped, open_shipped};
    let _one_at_a_time = crate::test_support::one_at_a_time(&LESSONS, "refresh_tests::LESSONS");
    let reg = tir_nodes::shared_registry();
    for l in tir_learn::all_advanced_lessons() {
        for (mode, panel) in [
            (Mode::Learning, true),
            (Mode::Standard, false),
            (Mode::Advanced, true),
        ] {
            let (kind, opened) = open_shipped(&Replace::Lesson(l.slug.into()), None).unwrap();
            assert_eq!(kind, "Lesson");
            let p = opened.unwrap().project;
            assert!(
                p.dir
                    .as_ref()
                    .unwrap()
                    .ends_with(format!("Lessons/{}.tir", l.slug)),
                "{:?}",
                p.dir
            );
            let mut core = Core::new(Project::new("Untitled"), reg.clone(), mode);
            let mut state = learn::LearnState::default();
            load_shipped(&mut core, &mut state, p);
            assert_eq!(core.project.meta.name, l.name);
            assert!(state.lessons.len() == 1 && state.lessons[0].1.advanced);
            assert_eq!(
                learn::show_panel(mode, &state),
                panel,
                "{}: {mode:?}",
                l.slug
            );
        }
    }
    assert!(open_shipped(&Replace::Empty, None).is_none());
    std::fs::remove_dir_all(crate::tir_home().join("Lessons")).unwrap();
}
