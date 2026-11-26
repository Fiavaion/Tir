//! Play here wiring, headless: F5 and the menus start a walk, Esc ends it and gives back the
//! editing camera, keys never reach a text box, G flies, and the walker moves with time.

use super::*;
use crate::panels::tests::app;
use tir_core::{Extent, Field, Value};

/// The viewport (with Play's frame first) and a text box beside it.
fn draw(app: &mut TirApp, ui: &mut egui::Ui, text: &mut String) {
    app.play_frame(ui.ctx());
    egui::Panel::left("side").show(ui, |ui| {
        ui.add(egui::TextEdit::singleline(text).id(egui::Id::new("box")));
    });
    app.viewport_panel(ui);
}

struct Harness {
    ctx: egui::Context,
    time: f64,
    text: String,
}

impl Harness {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        Harness {
            ctx,
            time: 0.0,
            text: String::new(),
        }
    }

    /// One frame, 1/60 s after the last, with `events`.
    fn frame(&mut self, app: &mut TirApp, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let text = &mut self.text;
        let mut out = self.ctx.run_ui(input, |ui| draw(app, ui, text));
        out.textures_delta.clear();
        out
    }
}

fn key(k: Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: k,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    }
}

/// The app showing a gentle 2 km terrain, prepared and on screen.
fn with_terrain() -> Option<(std::sync::MutexGuard<'static, ()>, TirApp, Harness)> {
    let (guard, mut app) = app()?;
    app.core.project.meta.extent = Extent::square(2048.0);
    let f = Field::from_fn(256, 256, Extent::square(2048.0), |x, y| {
        100.0 + 10.0 * (x as f32 * 0.05).sin() + 8.0 * (y as f32 * 0.04).cos()
    });
    app.result = Some(vec![Value::Height(Arc::new(f))]);
    app.viewport.reset_camera(2048.0);
    let mut h = Harness::new();
    let t0 = std::time::Instant::now();
    while app.viewport.ground(None).is_none() {
        assert!(t0.elapsed().as_secs() < 60, "the view was never prepared");
        let _ = h.frame(&mut app, vec![]);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    h.frame(&mut app, vec![]);
    Some((guard, app, h))
}

#[test]
fn f5_starts_a_walk_and_esc_brings_back_the_editing_camera() {
    let Some((_g, mut app, mut h)) = with_terrain() else {
        return;
    };
    app.viewport.camera.yaw = 1.1;
    app.viewport.camera.distance = 777.0;
    app.viewport.settings.exaggeration = 2.0;
    let before = app.viewport.camera.clone();
    h.frame(&mut app, vec![key(Key::F5, true)]);
    h.frame(&mut app, vec![key(Key::F5, false)]);
    assert!(app.playing(), "F5 starts Play");
    assert!(app.viewport.walk.is_some());
    assert_eq!(
        app.viewport.settings.exaggeration, 1.0,
        "walking at real heights"
    );
    // The walker stands where the editing camera looked, on the ground.
    let st = app.play.as_ref().unwrap();
    let ground = app.viewport.ground(None).unwrap();
    assert!((st.walker.feet.x - before.target.x).abs() < 2.0);
    let floor = ground.support(
        st.walker.feet.x,
        st.walker.feet.z,
        tir_viewport::walk::RADIUS_M,
    );
    assert!((st.walker.feet.y - floor).abs() < 1e-3);
    // The orbit camera does not follow the mouse while playing.
    h.frame(
        &mut app,
        vec![egui::Event::MouseMoved(egui::vec2(40.0, 0.0))],
    );
    assert!(app.play.as_ref().unwrap().raw_seen);
    h.frame(&mut app, vec![key(Key::Escape, true)]);
    assert!(!app.playing(), "Esc ends Play");
    assert!(app.viewport.walk.is_none());
    let after = &app.viewport.camera;
    assert_eq!(
        (after.yaw, after.pitch, after.distance, after.target),
        (before.yaw, before.pitch, before.distance, before.target)
    );
    assert_eq!(
        app.viewport.settings.exaggeration, 2.0,
        "the exaggeration is back"
    );
}

#[test]
fn a_slot_draws_its_layers_kind_or_its_own_default() {
    use tir_nodes::foliage::FoliageKind as K;
    assert_eq!(plant_shape(Some(K::Rocks), 0), 5);
    assert_eq!(plant_shape(Some(K::Conifer), 3), 0);
    assert_eq!(plant_shape(Some(K::Grass), 0), 3);
    assert_eq!(plant_shape(Some(K::Custom), 2), 2);
    assert_eq!(plant_shape(None, 4), 4);
    assert_eq!(
        plant_shape(Some(K::Custom), 9),
        5,
        "later slots use the last shape"
    );
}

/// Wait for the foliage job, running the feed each frame.
fn settle_foliage(app: &mut TirApp, ctx: &egui::Context) {
    let t0 = std::time::Instant::now();
    loop {
        app.foliage_frame(ctx);
        if app.foliage.bins.is_some() && !app.foliage_busy() {
            return;
        }
        assert!(t0.elapsed().as_secs() < 120, "no foliage");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Plants by kind, and scattered again only when something they come from changes.
#[test]
fn foliage_follows_its_inputs_not_every_edit() {
    let Some((_g, mut app)) = app() else {
        return;
    };
    use tir_core::{Action, ParamValue, PinRef, Wire};
    use tir_nodes::foliage::{FOLIAGE_LAYER, preset_params};
    app.core.project.meta.extent = Extent::square(1024.0);
    let hills = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    let other = app.core.add_node("fractal_noise", [0.0, 300.0]).unwrap();
    let layer = app.core.add_node(FOLIAGE_LAYER, [200.0, 0.0]).unwrap();
    let scatter = app.core.add_node(FOLIAGE_SCATTER, [400.0, 0.0]).unwrap();
    let set = |app: &mut TirApp, node, name: &str, new: ParamValue| {
        let old = app.core.graph().nodes[&node].params.get(name).cloned();
        app.core.apply(Action::SetParam {
            node,
            name: name.into(),
            old,
            new,
        });
    };
    for (name, v) in preset_params("conifer").unwrap() {
        set(&mut app, layer, name, v);
    }
    set(&mut app, layer, "kind", ParamValue::Enum("conifer".into()));
    let wire = |app: &mut TirApp, from, to, pin| {
        app.core.apply(Action::Connect {
            wire: Wire {
                from: PinRef { node: from, pin: 0 },
                to: PinRef { node: to, pin },
            },
        });
    };
    wire(&mut app, hills, layer, 0);
    wire(&mut app, hills, scatter, 0);
    // The conifers go in slot 3, whose default shape is grass: they must draw as conifers.
    wire(&mut app, layer, scatter, 3);
    app.core.solo = Some(scatter);
    let ctx = egui::Context::default();
    settle_foliage(&mut app, &ctx);
    assert_eq!(app.foliage.runs, 1);
    let bins = app.foliage.bins.clone().unwrap();
    assert!(!bins.is_empty());
    assert!(
        bins.gpu.iter().all(|g| (g[2] / 8.0).floor() == 0.0),
        "conifer shapes"
    );
    // An edit to an unrelated node: same plants, nothing scattered again.
    set(&mut app, other, "seed", ParamValue::Int(77));
    for _ in 0..3 {
        app.foliage_frame(&ctx);
    }
    assert_eq!(app.foliage.runs, 1, "an unrelated edit does not rescatter");
    assert!(Arc::ptr_eq(app.foliage.bins.as_ref().unwrap(), &bins));
    // An edit upstream of the scatter: scattered again, the old plants shown meanwhile.
    set(&mut app, hills, "height", ParamValue::Float(900.0));
    app.foliage_frame(&ctx);
    assert_eq!(app.foliage.runs, 2);
    assert!(
        app.foliage.bins.is_some(),
        "the old plants stay up meanwhile"
    );
    settle_foliage(&mut app, &ctx);
    assert!(!Arc::ptr_eq(app.foliage.bins.as_ref().unwrap(), &bins));
}

#[test]
fn walking_moves_with_time_and_keys_never_reach_a_text_box() {
    let Some((_g, mut app, mut h)) = with_terrain() else {
        return;
    };
    // A text box has the keyboard before Play starts.
    h.ctx.memory_mut(|m| m.request_focus(egui::Id::new("box")));
    h.frame(&mut app, vec![egui::Event::Text("a".into())]);
    assert_eq!(h.text, "a", "the box takes typing while editing");
    app.request_play(PlayRequest::Here);
    h.frame(&mut app, vec![]);
    assert!(app.playing());
    let start = app.play.as_ref().unwrap().walker.feet;
    h.frame(
        &mut app,
        vec![key(Key::W, true), egui::Event::Text("w".into())],
    );
    for _ in 0..60 {
        h.frame(&mut app, vec![]);
    }
    h.frame(&mut app, vec![key(Key::W, false)]);
    assert_eq!(h.text, "a", "W walked; it did not type");
    let moved = (app.play.as_ref().unwrap().walker.feet - start).length();
    assert!(
        (moved - tir_viewport::walk::WALK_MPS).abs() < 0.3,
        "a second at walking pace: {moved} m"
    );
    assert!(
        h.ctx.memory(|m| m.focused()).is_none(),
        "nothing keeps focus"
    );
    // The arrow keys walk too.
    let start = app.play.as_ref().unwrap().walker.feet;
    h.frame(&mut app, vec![key(Key::ArrowUp, true)]);
    for _ in 0..30 {
        h.frame(&mut app, vec![]);
    }
    h.frame(&mut app, vec![key(Key::ArrowUp, false)]);
    assert!((app.play.as_ref().unwrap().walker.feet - start).length() > 0.4);
}

#[test]
fn g_toggles_flying_and_landing_puts_the_feet_on_the_ground() {
    let Some((_g, mut app, mut h)) = with_terrain() else {
        return;
    };
    app.request_play(PlayRequest::Here);
    h.frame(&mut app, vec![]);
    h.frame(&mut app, vec![key(Key::G, true)]);
    h.frame(&mut app, vec![key(Key::G, false)]);
    assert!(app.play.as_ref().unwrap().walker.flying, "G flies");
    // Space climbs while flying.
    let y0 = app.play.as_ref().unwrap().walker.feet.y;
    h.frame(&mut app, vec![key(Key::Space, true)]);
    for _ in 0..30 {
        h.frame(&mut app, vec![]);
    }
    h.frame(&mut app, vec![key(Key::Space, false)]);
    let w = &app.play.as_ref().unwrap().walker;
    assert!(w.feet.y > y0 + 3.0, "{} -> {}", y0, w.feet.y);
    h.frame(&mut app, vec![key(Key::G, true)]);
    h.frame(&mut app, vec![key(Key::G, false)]);
    let w = &app.play.as_ref().unwrap().walker;
    assert!(!w.flying);
    let ground = app.viewport.ground(None).unwrap();
    let floor = ground.support(w.feet.x, w.feet.z, tir_viewport::walk::RADIUS_M);
    assert!((w.feet.y - floor).abs() < 0.05, "{} vs {floor}", w.feet.y);
}

#[test]
fn play_starts_looking_out_near_level_in_the_orbit_cameras_heading() {
    let Some((_g, mut app, mut h)) = with_terrain() else {
        return;
    };
    app.viewport.camera.yaw = 0.7;
    app.viewport.camera.pitch = -1.4; // looking steeply down
    let want_yaw = heading_of(&app.viewport.camera);
    for spot in [
        None,
        Some(tir_viewport::glam::Vec3::new(300.0, 0.0, 1700.0)),
    ] {
        match spot {
            Some(p) => app.viewport.menu_pick = Some(ViewportPick::PlayHere(p)),
            None => app.viewport.play_clicked = true,
        }
        h.frame(&mut app, vec![]);
        let w = &app.play.as_ref().expect("playing").walker;
        assert!(
            (w.pitch.to_degrees() + 5.0).abs() < 3.0,
            "pitch {}",
            w.pitch
        );
        assert!((w.yaw - want_yaw).sin().abs() < 1e-4 && (w.yaw - want_yaw).cos() > 0.0);
        h.frame(&mut app, vec![key(Key::Escape, true)]);
        assert!(!app.playing());
    }
}

#[test]
fn the_menus_start_a_walk_where_they_say() {
    let Some((_g, mut app, mut h)) = with_terrain() else {
        return;
    };
    // The viewport's right-click menu: at the clicked spot.
    let spot = tir_viewport::glam::Vec3::new(300.0, 0.0, 1700.0);
    app.viewport.menu_pick = Some(ViewportPick::PlayHere(spot));
    h.frame(&mut app, vec![]);
    let w = &app.play.as_ref().expect("playing").walker;
    assert!((w.feet.x - 300.0).abs() < 0.01 && (w.feet.z - 1700.0).abs() < 0.01);
    h.frame(&mut app, vec![key(Key::Escape, true)]);
    assert!(!app.playing());
    // A node's menu: the map centre, viewing that node (not the output).
    let n = app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
    let out = app.core.add_node("fractal_noise", [300.0, 0.0]).unwrap();
    assert_eq!(app.core.graph().result_node(), Some(out));
    crate::actions::run(&mut app, crate::actions::Command::PlayHere(n));
    h.frame(&mut app, vec![]);
    let w = &app.play.as_ref().expect("playing").walker;
    assert!((w.feet.x - 1024.0).abs() < 0.01 && (w.feet.z - 1024.0).abs() < 0.01);
    assert_eq!(app.core.solo, Some(n), "the node's result is shown");
    // The Play button.
    h.frame(&mut app, vec![key(Key::Escape, true)]);
    app.viewport.play_clicked = true;
    h.frame(&mut app, vec![]);
    assert!(app.playing());
}

#[test]
fn a_right_click_on_the_terrain_offers_play_here() {
    let Some((_g, mut app, mut h)) = with_terrain() else {
        return;
    };
    // A right click (no drag) in the middle of the viewport opens its menu.
    let at = egui::pos2(800.0, 450.0);
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: Default::default(),
    };
    h.frame(&mut app, vec![egui::Event::PointerMoved(at)]);
    h.frame(&mut app, vec![press(true)]);
    h.frame(&mut app, vec![press(false)]);
    h.frame(&mut app, vec![]);
    // Find the menu's "Play here" and click it.
    let out = h.frame(&mut app, vec![]);
    let update = out.platform_output.accesskit_update.expect("accesskit");
    let button = update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Play here"))
        .and_then(|(_, n)| n.bounds())
        .expect("a Play here entry");
    let c = egui::pos2(
        ((button.x0 + button.x1) / 2.0) as f32,
        ((button.y0 + button.y1) / 2.0) as f32,
    );
    let click = |pressed| egui::Event::PointerButton {
        pos: c,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    h.frame(&mut app, vec![egui::Event::PointerMoved(c)]);
    h.frame(&mut app, vec![click(true)]);
    h.frame(&mut app, vec![click(false)]);
    h.frame(&mut app, vec![]);
    assert!(app.playing(), "Play here from the viewport menu");
    // The pointer still sits on the menu entry, away from the viewport's middle. That is where
    // the user clicked, not mouse motion: the view must not jump (it used to pitch down).
    h.frame(&mut app, vec![]);
    h.frame(&mut app, vec![]);
    let w = &app.play.as_ref().unwrap().walker;
    assert!(
        (w.pitch.to_degrees() + 5.0).abs() < 1.0,
        "pitch jumped to {:.1} degrees",
        w.pitch.to_degrees()
    );
}

#[test]
fn foliage_comes_from_the_viewed_scatter_or_the_one_walked_in() {
    let Some((_g, mut app)) = app() else {
        return;
    };
    let hills = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
    let other = app.core.add_node("fractal_noise", [0.0, 300.0]).unwrap();
    let scatter = app.core.add_node(FOLIAGE_SCATTER, [300.0, 0.0]).unwrap();
    app.core.apply(tir_core::Action::Connect {
        wire: tir_core::Wire {
            from: tir_core::PinRef {
                node: hills,
                pin: 0,
            },
            to: tir_core::PinRef {
                node: scatter,
                pin: 0,
            },
        },
    });
    // Viewing the scatter itself: its plants.
    app.core.solo = Some(scatter);
    assert_eq!(app.foliage_source(), Some(scatter));
    // Viewing the terrain it stands on, or something else: the ground alone.
    for shown in [hills, other] {
        app.core.solo = Some(shown);
        assert_eq!(app.foliage_source(), None);
    }
}

#[test]
fn absolute_mouse_positions_do_not_pin_the_view_to_the_ground() {
    let Some((_g, mut app, mut h)) = with_terrain() else {
        return;
    };
    app.viewport.play_clicked = true;
    h.frame(&mut app, vec![]);
    assert!(app.playing());
    // A remote-control tool reports where the pointer is (0 to 65535), not how far it moved.
    for _ in 0..5 {
        h.frame(
            &mut app,
            vec![egui::Event::MouseMoved(egui::vec2(30000.0, 34000.0))],
        );
    }
    let st = app.play.as_ref().unwrap();
    assert!(st.raw_absolute, "absolute readings noticed");
    assert!(
        (st.walker.pitch.to_degrees() + 5.0).abs() < 1.0,
        "pitch went to {:.1} degrees",
        st.walker.pitch.to_degrees()
    );
    // From then on the pointer is read instead, so even a small raw delta is ignored.
    let yaw = st.walker.yaw;
    h.frame(
        &mut app,
        vec![egui::Event::MouseMoved(egui::vec2(40.0, 0.0))],
    );
    assert_eq!(app.play.as_ref().unwrap().walker.yaw, yaw);
}
