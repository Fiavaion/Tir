//! The window layout: a panel width the user sets sticks, and no panel can push the viewport
//! out of the window.

use crate::project_io::Replace;
use crate::{Mode, TirApp};
use egui::{Context, Pos2, Rect, vec2};

struct Win {
    app: TirApp,
    ctx: Context,
    frame: eframe::Frame,
    size: egui::Vec2,
    t: f64,
}

impl Win {
    fn new(size: egui::Vec2) -> Option<Self> {
        let mut app = crate::test_app()?;
        app.picker.open = false;
        Some(Win {
            app,
            ctx: Context::default(),
            frame: eframe::Frame::_new_kittest(),
            size,
            t: 0.0,
        })
    }

    /// One frame with `events`; returns where the viewport was drawn.
    fn frame(&mut self, events: Vec<egui::Event>) -> Option<Rect> {
        self.t += 0.016;
        let id = egui::Id::new(crate::viewport_panel::VIEWPORT_RECT);
        self.ctx.data_mut(|d| d.remove::<Rect>(id));
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.t),
            events,
            ..Default::default()
        };
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(app, ui, frame));
        out.textures_delta.clear();
        self.ctx.data(|d| d.get_temp::<Rect>(id))
    }

    fn frames(&mut self, n: usize) -> Option<Rect> {
        let mut r = None;
        for _ in 0..n {
            r = self.frame(vec![]);
        }
        r
    }

    /// The right panel's width: what the viewport leaves of the window.
    fn right_width(&self, vp: Rect) -> f32 {
        self.size.x - vp.max.x
    }
}

/// Open the Scene `slug` the way the browser does and settle the open.
fn open_scene(w: &mut Win, slug: &str) -> Option<Rect> {
    w.app.replace_project(Replace::Scene(slug.to_string()));
    let t0 = std::time::Instant::now();
    while w.app.io.is_some() {
        assert!(t0.elapsed().as_secs() < 60, "the Scene {slug} did not open");
        w.frame(vec![]);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    w.frames(5)
}

/// Drag the right panel's edge (at `from`) to `to`, a frame at a time.
fn drag_edge(w: &mut Win, from: f32, to: f32, y: f32) {
    let pos = |x: f32| Pos2::new(x, y);
    let button = |x: f32, pressed: bool| egui::Event::PointerButton {
        pos: pos(x),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    w.frame(vec![egui::Event::PointerMoved(pos(from))]);
    w.frame(vec![button(from, true)]);
    let steps = 8;
    for i in 1..=steps {
        let x = from + (to - from) * i as f32 / steps as f32;
        let r = w.frame(vec![egui::Event::PointerMoved(pos(x))]);
        let _ = r;
    }
    w.frame(vec![button(to, false)]);
}

/// Drag the right panel to `target` points wide and report its width on each of the next
/// frames (a revert shows up as a changed width).
fn drag_and_watch(w: &mut Win, vp: Rect, target: f32, frames: usize) -> Vec<f32> {
    let to = w.size.x - target;
    drag_edge(w, vp.max.x + 2.0, to, 300.0);
    (0..frames)
        .map(|_| {
            let r = w.frame(vec![]).expect("the viewport is drawn");
            w.right_width(r)
        })
        .collect()
}

#[test]
fn a_dragged_right_panel_width_sticks_in_every_mode_and_tab() {
    let _g = crate::test_support::one_app_at_a_time();
    let Some(mut w) = Win::new(vec2(1440.0, 900.0)) else {
        return;
    };
    let slug = tir_learn::all_scenes()[0].slug;
    for mode in [Mode::Standard, Mode::Learning, Mode::Advanced] {
        for tab in [crate::details::Tab::Details, crate::details::Tab::Sliders] {
            w.app.core.set_mode(mode);
            let vp = open_scene(&mut w, slug).expect("the viewport is drawn");
            w.app.inspector.set_tab(tab);
            w.frames(3);
            for target in [330.0, 450.0] {
                let vp = w.frames(2).unwrap_or(vp);
                let widths = drag_and_watch(&mut w, vp, target, 120);
                for (i, got) in widths.iter().enumerate() {
                    assert!(
                        (got - target).abs() < 3.0,
                        "{mode:?} {tab:?}: width {got} on frame {i} after a drag to {target}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_viewport_keeps_room_in_every_scene_mode_and_window() {
    let _g = crate::test_support::one_app_at_a_time();
    for size in [vec2(1440.0, 900.0), vec2(1000.0, 640.0)] {
        let Some(mut w) = Win::new(size) else {
            return;
        };
        for scene in tir_learn::all_scenes() {
            for mode in [Mode::Learning, Mode::Standard, Mode::Advanced] {
                w.app.core.set_mode(mode);
                let vp = open_scene(&mut w, scene.slug);
                let vp = vp.unwrap_or_else(|| panic!("{}: no viewport in {mode:?}", scene.slug));
                let enough = |vp: Rect| vp.width() >= 0.4 * size.x && vp.height() >= 0.25 * size.y;
                assert!(
                    enough(vp),
                    "{} in {mode:?} at {size:?}: the viewport is only {:?}",
                    scene.slug,
                    vp.size()
                );
                // Each node selected in turn: its Details are the widest thing in the panel.
                let ids: Vec<_> = w.app.core.graph().nodes.keys().copied().collect();
                w.app.inspector.set_tab(crate::details::Tab::Details);
                // The small window only: every node is the slow part.
                let ids = if size.x < 1200.0 && mode == Mode::Standard {
                    ids
                } else {
                    vec![]
                };
                for id in ids {
                    w.app.core.selected = Some(id);
                    let vp = w.frames(3).expect("the viewport is drawn");
                    assert!(
                        enough(vp),
                        "{} in {mode:?} at {size:?} with node {} selected: the viewport is only {:?}",
                        scene.slug,
                        id.0,
                        vp.size()
                    );
                }
                w.app.core.selected = None;
            }
        }
    }
}

/// A panel size remembered from some other window (egui keeps it in its memory).
fn remember_panel_size(w: &Win, id: &str, size: egui::Vec2) {
    let state = egui::containers::panel::PanelState {
        outer_rect: Rect::from_min_size(Pos2::ZERO, size),
    };
    w.ctx
        .data_mut(|d| d.insert_persisted(egui::Id::new(id), state));
}

#[test]
fn a_huge_remembered_or_dragged_panel_never_takes_the_viewport_away() {
    let _g = crate::test_support::one_app_at_a_time();
    for size in [vec2(1440.0, 900.0), vec2(900.0, 600.0)] {
        let Some(mut w) = Win::new(size) else {
            return;
        };
        let slug = tir_learn::all_scenes()[0].slug;
        for mode in [Mode::Learning, Mode::Standard, Mode::Advanced] {
            w.app.core.set_mode(mode);
            w.app.show_outliner = true;
            let vp = open_scene(&mut w, slug).expect("the viewport is drawn");
            let enough = |vp: Rect| vp.width() >= 0.38 * size.x && vp.height() >= 0.1 * size.y;
            for id in ["inspector", "simple", "outliner", "canvas", "assistant"] {
                remember_panel_size(&w, id, vec2(5000.0, 5000.0));
            }
            w.app.assistant.open = true;
            let vp2 = w.frames(3).expect("the viewport is drawn");
            assert!(
                enough(vp2),
                "{mode:?} at {size:?}: remembered sizes leave {:?}",
                vp2.size()
            );
            w.app.assistant.open = false;
            // Dragged as far as the pointer goes.
            drag_edge(&mut w, vp.max.x + 2.0, 1.0, 200.0);
            let vp3 = w.frames(3).expect("the viewport is drawn");
            assert!(
                enough(vp3),
                "{mode:?} at {size:?}: a drag leaves {:?}",
                vp3.size()
            );
        }
    }
}
