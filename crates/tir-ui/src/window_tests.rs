//! The whole window, driven by keys and frames: a key typed into a text box belongs to the box
//! and the same key with no box in use does its app-wide job; a graph with nothing to cook
//! shows no terrain and waits for nothing.

use crate::ui_shots::Shots;
use egui::{Key, Modifiers, vec2};

/// ⌘ or Ctrl held, as the platform's events carry it.
fn command() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers::MAC_CMD | Modifiers::COMMAND
    } else {
        Modifiers::CTRL | Modifiers::COMMAND
    }
}

fn window() -> Option<Shots> {
    let s = Shots::headless(vec2(1280.0, 800.0));
    if s.is_none() {
        eprintln!("no wgpu adapter: skipping the window test");
    }
    s
}

#[test]
fn backspace_and_delete_edit_the_text_box_in_use() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = window() else { return };
    s.app.picker.open = true;
    s.frames(6);
    s.type_text("abc");
    s.frames(2);
    assert_eq!(
        s.app.picker.query(),
        "abc",
        "the search box has the keyboard"
    );
    s.key(Key::Backspace, Modifiers::NONE);
    s.frames(2);
    assert_eq!(s.app.picker.query(), "ab", "Backspace rubs out a letter");
    s.key(Key::Home, Modifiers::NONE);
    s.key(Key::Delete, Modifiers::NONE);
    s.frames(2);
    assert_eq!(
        s.app.picker.query(),
        "b",
        "Delete takes the letter after the cursor"
    );
}

#[test]
fn undo_typed_in_a_text_box_leaves_the_project_alone() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = window() else { return };
    s.app.picker.open = false;
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    let n = s.app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
    s.frames(4);
    s.app.picker.open = true;
    s.frames(6);
    s.type_text("abc");
    s.key(Key::Z, command());
    s.frames(2);
    assert!(
        s.app.core.project.graph.nodes.contains_key(&n),
        "the node added before typing is still there"
    );
    s.app.picker.open = false;
    s.frames(4);
    s.key(Key::Z, command());
    s.frames(2);
    assert!(
        !s.app.core.project.graph.nodes.contains_key(&n),
        "with no text box in use, the key undoes the last edit"
    );
}

#[test]
fn delete_removes_the_selected_node_when_no_text_box_is_in_use() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = window() else { return };
    s.app.picker.open = false;
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    let n = s.app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
    s.app.core.selected = Some(n);
    s.frames(4);
    s.key(Key::Delete, Modifiers::NONE);
    s.frames(2);
    assert!(!s.app.core.project.graph.nodes.contains_key(&n));
}

/// A window for a test that waits on cooks: those need a real GPU. Microsoft's software
/// adapter (WARP, all a hosted CI runner has) draws each frame so slowly that a first cook is
/// not seen within two minutes, as the GPU parity tests skip there.
fn window_with_gpu() -> Option<Shots> {
    if tir_hal::test_support::gpu().is_none() {
        eprintln!("no hardware GPU: skipping the window test that waits on cooks");
        return None;
    }
    window()
}

/// Frames until the cook has caught up with the project, or `secs` have gone.
fn cooked(s: &mut Shots, secs: u64) -> bool {
    let t0 = std::time::Instant::now();
    loop {
        s.frames(1);
        if s.app.cooked_rev == s.app.core.cook_rev && !s.app.cook_partial {
            return true;
        }
        if t0.elapsed().as_secs() >= secs {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn an_emptied_graph_shows_no_terrain_and_is_not_cooking() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = window_with_gpu() else {
        return;
    };
    s.app.picker.open = false;
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    let n = s.app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
    assert!(cooked(&mut s, 120), "the noise cooks");
    assert!(s.app.result.is_some());
    s.app.core.remove_node(n);
    assert!(
        cooked(&mut s, 5),
        "with no nodes there is nothing to wait for (the status bar would say cooking for ever)"
    );
    assert!(
        s.app.result.is_none(),
        "the old terrain is not left on show"
    );
}

#[test]
fn a_graph_with_nothing_wired_enough_to_cook_is_not_cooking() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = window_with_gpu() else {
        return;
    };
    s.app.picker.open = false;
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    let n = s.app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
    assert!(cooked(&mut s, 120), "the noise cooks");
    s.app.core.remove_node(n);
    // A Warp needs a height wired in: alone it cannot cook.
    s.app.core.add_node("warp", [0.0, 0.0]).unwrap();
    assert!(
        cooked(&mut s, 5),
        "nothing can cook, so nothing is waited for"
    );
    assert!(s.app.result.is_none());
    // Wiring something in cooks again.
    s.app.core.undo();
    s.app.core.undo();
    assert!(cooked(&mut s, 120));
    assert!(s.app.result.is_some(), "the noise is back and cooked");
}

/// True when every node of the open project is drawn inside the canvas.
fn every_node_is_in_view(s: &Shots) -> bool {
    let Some((canvas, offset, scale)) = s.app.canvas.shown_at else {
        return false;
    };
    let g = s.app.core.graph();
    let on_screen = |p: egui::Pos2| (p.to_vec2() * scale + offset).to_pos2();
    !g.nodes.is_empty()
        && g.nodes.iter().all(|(id, n)| {
            // The whole node as drawn, not only its top-left corner.
            let r = s
                .app
                .canvas
                .rects
                .get(&crate::groups_ui::Item::Node(*id))
                .copied()
                .unwrap_or_else(|| egui::Rect::from_min_size(n.pos.into(), egui::Vec2::ZERO));
            canvas.contains(on_screen(r.min)) && canvas.contains(on_screen(r.max))
        })
}

#[test]
fn a_wide_graph_opens_with_its_last_column_whole() {
    let _one = crate::test_support::one_app_at_a_time();
    // A narrow window, where the graph has to be shrunk to fit.
    let Some(mut s) = Shots::headless(vec2(1024.0, 640.0)) else {
        return;
    };
    s.app.picker.open = false;
    s.app.core.set_mode(crate::Mode::Standard);
    s.app.core.load_project(tir_project::Project::new("Wide"));
    for i in 0..4 {
        let x = 40.0 + 260.0 * i as f32;
        s.app
            .core
            .add_node("landscape_erosion", [x, 100.0])
            .unwrap();
    }
    s.app.core.mark_saved();
    s.frames(6);
    assert!(
        every_node_is_in_view(&s),
        "a node is cut off at the edge: {:?}",
        s.app.canvas.shown_at
    );
}

#[test]
fn the_graph_is_brought_into_view_when_another_project_opens() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = window() else { return };
    s.app.picker.open = false;
    s.app.core.set_mode(crate::Mode::Standard);
    let mut near = tir_project::Project::new("Near");
    s.app.core.load_project(near.clone());
    s.app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
    s.app
        .core
        .add_node("fractal_noise", [400.0, 200.0])
        .unwrap();
    s.frames(6);
    assert!(every_node_is_in_view(&s), "the first project opens in view");
    // Another project whose nodes sit far from where the first one was looked at.
    near.meta.name = "Far".into();
    s.app.core.load_project(near);
    s.app
        .core
        .add_node("fractal_noise", [9000.0, 7000.0])
        .unwrap();
    s.app
        .core
        .add_node("fractal_noise", [9400.0, 7200.0])
        .unwrap();
    s.app.core.mark_saved();
    s.frames(6);
    assert!(
        every_node_is_in_view(&s),
        "the canvas still looks where the last project was: {:?}",
        s.app.canvas.shown_at
    );
}

#[test]
fn a_long_name_in_the_outliner_does_not_push_its_buttons_out_of_the_panel() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = window() else { return };
    s.app.picker.open = false;
    s.app.core.set_mode(crate::Mode::Advanced);
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    // "Landscape Erosion" is the longest node name in the library.
    s.app
        .core
        .add_node("landscape_erosion", [0.0, 0.0])
        .unwrap();
    s.app.core.add_node("warp", [300.0, 0.0]).unwrap();
    s.app.show_outliner = true;
    s.frames(6);
    let locks: Vec<_> = s
        .texts()
        .into_iter()
        .filter(|(t, ..)| t == "Lock")
        .collect();
    assert_eq!(locks.len(), 2, "a Lock button for each node");
    for (_, rect, clip) in locks {
        assert!(
            rect.max.x <= clip.max.x,
            "Lock is cut off: it ends at {} in a panel that ends at {}",
            rect.max.x,
            clip.max.x
        );
    }
}

#[test]
fn auto_arrange_leaves_room_for_the_wires_between_columns() {
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = window() else { return };
    s.app.picker.open = false;
    s.app.core.set_mode(crate::Mode::Standard);
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    // The widest nodes in the library, wired in a row.
    let a = s.app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
    let b = s
        .app
        .core
        .add_node("landscape_erosion", [10.0, 0.0])
        .unwrap();
    let c = s.app.core.add_node("thermal_erode", [20.0, 0.0]).unwrap();
    for (from, to) in [(a, b), (b, c)] {
        s.app.core.apply(tir_core::Action::Connect {
            wire: tir_core::Wire {
                from: tir_core::PinRef { node: from, pin: 0 },
                to: tir_core::PinRef { node: to, pin: 0 },
            },
        });
    }
    s.frames(4);
    crate::actions::run(&mut s.app, crate::actions::Command::AutoArrange);
    s.frames(6);
    let rect = |n| s.app.canvas.rects[&crate::groups_ui::Item::Node(n)];
    for (left, right) in [(a, b), (b, c)] {
        let gap = rect(right).min.x - rect(left).max.x;
        assert!(
            gap >= 40.0,
            "{gap} canvas points between two columns: a node {} wide leaves no room for a wire",
            rect(left).width()
        );
    }
}

#[test]
fn a_node_from_the_canvas_menu_lands_where_the_canvas_was_right_clicked() {
    let _one = crate::test_support::one_app_at_a_time();
    // 2560x1440 at scale 1.5, the 3D view on top and the canvas below (T-013).
    let Some(mut s) = Shots::headless(vec2(2560.0 / 1.5, 1440.0 / 1.5)) else {
        return;
    };
    s.app.picker.open = false;
    s.app.core.set_mode(crate::Mode::Standard);
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    s.app.show_graph = true;
    s.app.core.mark_saved();
    s.frames(6);
    let Some((canvas, ..)) = s.app.canvas.shown_at else {
        panic!("no canvas drawn");
    };
    let in_canvas = |s: &Shots, p: egui::Pos2| {
        let (_, offset, scale) = s.app.canvas.shown_at.unwrap();
        (p.to_vec2() * scale + offset).to_pos2()
    };
    // Low on the canvas, so the menu has no room below and opens upward.
    let click = egui::pos2(canvas.left() + 120.0, canvas.bottom() - 40.0);
    s.click_with(click, egui::PointerButton::Secondary);
    s.type_text("erosion");
    s.frames(3);
    let item = s
        .texts()
        .into_iter()
        .find(|(t, ..)| t == "Erosion")
        .map(|(_, r, _)| r)
        .expect("the menu lists Erosion");
    assert!(item.center().y < click.y, "the menu opened upward");
    s.click(item.center());
    let added: Vec<_> = s.app.core.graph().nodes.values().collect();
    assert_eq!(added.len(), 1, "Erosion was added");
    let at = in_canvas(&s, added[0].pos.into());
    assert!(
        at.distance(click) < 3.0,
        "the node is at {at:?} on screen, not at the right-click {click:?}"
    );

    // Paste node from the same menu lands there too.
    let first = *s.app.core.graph().nodes.keys().next().unwrap();
    crate::actions::run(&mut s.app, crate::actions::Command::CopyNodes(vec![first]));
    let click = egui::pos2(canvas.left() + 420.0, canvas.bottom() - 30.0);
    s.click_with(click, egui::PointerButton::Secondary);
    let item = s
        .texts()
        .into_iter()
        .find(|(t, ..)| t == "Paste node")
        .map(|(_, r, _)| r)
        .expect("the menu offers Paste node");
    assert!(item.center().y < click.y, "the menu opened upward");
    s.click(item.center());
    let pasted = s
        .app
        .core
        .graph()
        .nodes
        .iter()
        .find(|(id, _)| **id != first)
        .map(|(_, n)| n.pos)
        .expect("the node was pasted");
    let at = in_canvas(&s, pasted.into());
    assert!(
        at.distance(click) < 3.0,
        "the pasted node is at {at:?} on screen, not at the right-click {click:?}"
    );
}

#[test]
fn a_click_on_a_nodes_flag_over_a_wire_behind_it_reaches_the_flag() {
    let _one = crate::test_support::one_app_at_a_time();
    // Caldera at 2560x1440, scale 1.5: a wire into Landscape Erosion runs behind its View flag,
    // and egui-snarl's hovered-wire widget took the flag's clicks (T-016).
    let Some(mut s) = Shots::headless(vec2(2560.0 / 1.5, 1440.0 / 1.5)) else {
        return;
    };
    s.app.picker.open = false;
    s.app.core.set_mode(crate::Mode::Standard);
    s.open(crate::project_io::Replace::Scene("caldera".into()));
    s.app.show_graph = true;
    s.frames(6);
    let g = s.app.core.graph();
    let id = *g
        .nodes
        .iter()
        .find(|(_, n)| n.type_id == "landscape_erosion")
        .map(|(id, _)| id)
        .expect("Caldera has Landscape Erosion");
    let wires = g.wires.len();
    let texts = s.texts();
    let title = texts
        .iter()
        .find(|(t, ..)| t == "Landscape Erosion")
        .map(|(_, r, _)| *r)
        .expect("its title is drawn");
    // Its View flag: the eye on the title's row, nearest to its left.
    let eye = texts
        .iter()
        .filter(|(t, r, _)| {
            t == "👁" && (r.center().y - title.center().y).abs() < 4.0 && r.max.x <= title.min.x
        })
        .map(|(_, r, _)| r.center())
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .expect("its View flag is drawn");
    // A right-click there is not a right-click on the wire: nothing is disconnected.
    s.click_with(eye, egui::PointerButton::Secondary);
    s.frames(2);
    assert_eq!(s.app.core.graph().wires.len(), wires, "no wire was cut");
    for want in [Some(id), None] {
        s.click(eye);
        s.frames(2);
        assert_eq!(s.app.core.solo, want, "the click on the View flag set it");
    }
}

#[test]
fn ticking_the_beginner_palette_in_the_canvas_menu_keeps_the_menu_open() {
    let _one = crate::test_support::one_app_at_a_time();
    // 2560x1440 at scale 1.5, Standard mode, as FiavaionTuts' 202 (T-017).
    let Some(mut s) = Shots::headless(vec2(2560.0 / 1.5, 1440.0 / 1.5)) else {
        return;
    };
    s.app.picker.open = false;
    s.app.core.set_mode(crate::Mode::Standard);
    s.app
        .core
        .load_project(tir_project::Project::new("Untitled"));
    s.app.show_graph = true;
    s.app.core.mark_saved();
    s.frames(6);
    let Some((canvas, ..)) = s.app.canvas.shown_at else {
        panic!("no canvas drawn");
    };
    s.click_with(
        egui::pos2(canvas.left() + 120.0, canvas.top() + 60.0),
        egui::PointerButton::Secondary,
    );
    s.type_text("rain");
    s.frames(3);
    let count = |s: &Shots| {
        s.texts().into_iter().find_map(|(t, ..)| {
            t.strip_suffix(" nodes")
                .and_then(|n| n.parse::<usize>().ok())
        })
    };
    let all = count(&s).expect("the menu shows how many nodes match");
    assert!(!s.app.core.beginner_palette, "off in Standard mode");
    for (on, want) in [(true, "fewer"), (false, "all")] {
        let check = s
            .texts()
            .into_iter()
            .find(|(t, ..)| t == "Beginner palette (★)")
            .map(|(_, r, _)| r.center())
            .expect("the menu is open with its Beginner palette check");
        s.click(check);
        s.frames(2);
        assert_eq!(s.app.core.beginner_palette, on, "the click ticked it {on}");
        let n = count(&s).expect("the menu is still open");
        if on {
            assert!(n < all, "{n} starred of {all}: {want}");
        } else {
            assert_eq!(n, all, "unticked shows {want} again");
        }
        assert_eq!(s.app.core.search, "rain", "the search is kept");
    }
    // Escape and a click outside the menu still close it.
    let open_at = egui::pos2(canvas.left() + 120.0, canvas.top() + 60.0);
    s.key(egui::Key::Escape, egui::Modifiers::NONE);
    s.frames(2);
    assert!(count(&s).is_none(), "Escape closed the menu");
    s.click_with(open_at, egui::PointerButton::Secondary);
    s.frames(2);
    assert!(count(&s).is_some(), "the menu opened again");
    s.click(egui::pos2(canvas.right() - 60.0, canvas.bottom() - 60.0));
    s.frames(2);
    assert!(count(&s).is_none(), "a click outside closed the menu");
}
