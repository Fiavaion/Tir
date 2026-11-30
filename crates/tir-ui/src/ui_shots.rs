//! The app's whole window driven off-screen, for tests that press keys and click, and for
//! pictures of the interface: one PNG per screen, drawn on the test binary's device, so the
//! interface can be reviewed without a desktop screenshot.
//!
//! `TIR_UI_SHOTS=<folder> cargo test -p tir-ui ui_shots -- --ignored --nocapture` writes the
//! pictures into `<folder>`. Without the variable that test does nothing.

use crate::project_io::Replace;
use crate::{Mode, TirApp};
use egui::{Context, Pos2, Rect, vec2};
use std::path::PathBuf;

/// The app in a window `size` points across, with the frames it has drawn.
pub(crate) struct Shots {
    pub app: TirApp,
    rs: egui_wgpu::RenderState,
    pub ctx: Context,
    frame: eframe::Frame,
    pub size: egui::Vec2,
    /// Pixels per point of the window (1 unless made with [`Shots::scaled`]).
    pub ppp: f32,
    t: f64,
    /// Where pictures go; `None` for a test that takes none.
    dir: Option<PathBuf>,
    /// The last frame's shapes and scale, for the picture.
    last: Option<(Vec<egui::epaint::ClippedShape>, f32)>,
    /// The last accessibility tree egui sent (only with `ctx.enable_accesskit()`).
    pub a11y: Option<egui::accesskit::TreeUpdate>,
    /// Textures the last frame stopped using, freed once the next one is drawn.
    free: Vec<egui::TextureId>,
}

impl Shots {
    /// The app in a window of `size` that takes no pictures.
    pub(crate) fn headless(size: egui::Vec2) -> Option<Self> {
        Self::new(size, None)
    }

    /// The app in a window `px` physical pixels across at `ppp` pixels per point, as on a
    /// scaled display: the screen is `px / ppp` points and the pictures are `px` pixels.
    pub(crate) fn scaled(px: egui::Vec2, ppp: f32, dir: Option<PathBuf>) -> Option<Self> {
        let mut s = Self::new(px / ppp, dir)?;
        s.ppp = ppp;
        Some(s)
    }

    pub(crate) fn new(size: egui::Vec2, dir: Option<PathBuf>) -> Option<Self> {
        let rs = crate::test_render_state()?;
        crate::settings::set_test_home();
        let app = TirApp::with_render_state(&rs);
        if let Some(d) = &dir {
            std::fs::create_dir_all(d).ok()?;
        }
        Some(Shots {
            app,
            rs,
            ctx: Context::default(),
            frame: eframe::Frame::_new_kittest(),
            size,
            ppp: 1.0,
            t: 0.0,
            dir,
            last: None,
            a11y: None,
            free: vec![],
        })
    }

    /// One frame with `events`.
    pub(crate) fn frame(&mut self, events: Vec<egui::Event>) {
        self.t += 1.0 / 60.0;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.t),
            events,
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.ppp);
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(app, ui, frame));
        let mut r = self.rs.renderer.write();
        for id in self.free.drain(..) {
            r.free_texture(&id);
        }
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas {
                r.update_texture(&self.rs.device, &self.rs.queue, *id, delta);
            }
        }
        self.free = out.textures_delta.free.iter().copied().collect();
        out.textures_delta.clear();
        // egui sends the whole tree each frame it is on (every node of the pass, under the
        // root): the newest one replaces the last.
        if let Some(u) = out.platform_output.accesskit_update.take() {
            self.a11y = Some(u);
        }
        self.last = Some((out.shapes, out.pixels_per_point));
    }

    pub(crate) fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    /// Frames until the open or save in progress is done and the cook has caught up (at most
    /// `secs` seconds), then a few more for the picture to settle.
    pub(crate) fn settle(&mut self, secs: u64) {
        let t0 = std::time::Instant::now();
        loop {
            self.frame(vec![]);
            let busy = self.app.io.is_some()
                || self.app.cooked_rev != self.app.core.cook_rev
                || self.app.cook_partial;
            if !busy || t0.elapsed().as_secs() >= secs {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        self.frames(8);
    }

    /// Click `button` at `p`.
    pub(crate) fn click_with(&mut self, p: Pos2, button: egui::PointerButton) {
        self.frame(vec![egui::Event::PointerMoved(p)]);
        let press = |pressed| egui::Event::PointerButton {
            pos: p,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![press(true)]);
        self.frame(vec![press(false)]);
        self.frames(3);
    }

    pub(crate) fn click(&mut self, p: Pos2) {
        self.click_with(p, egui::PointerButton::Primary);
    }

    /// Press and release `key` with `modifiers`.
    pub(crate) fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let ev = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![ev(true)]);
        self.frame(vec![ev(false)]);
    }

    /// Type `text` into whatever has the keyboard.
    pub(crate) fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.to_string())]);
    }

    /// Every piece of text the last frame drew: what it says, where, and the rect it was
    /// clipped to (text reaching past that rect is cut off on screen).
    pub(crate) fn texts(&self) -> Vec<(String, Rect, Rect)> {
        fn walk(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect, Rect)>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                egui::Shape::Text(t) => out.push((
                    t.galley.text().to_string(),
                    t.galley.rect.translate(t.pos.to_vec2()),
                    clip,
                )),
                _ => {}
            }
        }
        let mut out = vec![];
        for s in self.last.iter().flat_map(|(shapes, _)| shapes) {
            walk(&s.shape, s.clip_rect, &mut out);
        }
        out
    }

    /// Every circle the last frame drew, centre and radius: the canvas's pins among them.
    pub(crate) fn circles(&self) -> Vec<(Pos2, f32)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(Pos2, f32)>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::Shape::Circle(c) => out.push((c.center, c.radius)),
                _ => {}
            }
        }
        let mut out = vec![];
        for s in self.last.iter().flat_map(|(shapes, _)| shapes) {
            walk(&s.shape, &mut out);
        }
        out
    }

    /// Write the last frame as `<name>.png`.
    pub(crate) fn shot(&mut self, name: &str) {
        let (Some((shapes, ppp)), Some(dir)) = (self.last.clone(), self.dir.clone()) else {
            return;
        };
        let jobs = self.ctx.tessellate(shapes, ppp);
        let px = (self.size * self.ppp).round();
        let (w, h) = (px.x as u32, px.y as u32);
        let sd = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [w, h],
            pixels_per_point: ppp,
        };
        let (device, queue) = (&self.rs.device, &self.rs.queue);
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ui shot"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.rs.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        let bpr = (w * 4).div_ceil(256) * 256;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui shot"),
            size: u64::from(bpr) * u64::from(h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        let mut r = self.rs.renderer.write();
        let extra = r.update_buffers(device, queue, &mut enc, &jobs, &sd);
        {
            let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ui shot"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            r.render(&mut pass.forget_lifetime(), &jobs, &sd);
        }
        drop(r);
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(h),
                },
            },
            size,
        );
        queue.submit(extra.into_iter().chain([enc.finish()]));
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device answers");
        rx.recv().expect("mapped").expect("mapped");
        let data = slice.get_mapped_range().expect("mapped");
        // The window's format is BGRA: the PNG wants RGBA, opaque.
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h {
            let s = (row * bpr) as usize;
            for px in data[s..s + (w * 4) as usize].as_chunks::<4>().0 {
                rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        drop(data);
        staging.unmap();
        let path = dir.join(format!("{name}.png"));
        image::save_buffer(&path, &rgba, w, h, image::ColorType::Rgba8)
            .expect("the PNG is written");
        eprintln!("ui shot: {}", path.display());
    }

    /// Open the shipped Scene or Recipe and wait for its first cook.
    pub(crate) fn open(&mut self, r: Replace) {
        self.app.replace_project(r);
        self.settle(300);
    }
}

/// The screens a student meets, in each mode, at the default window size and a small one.
#[test]
#[ignore = "writes pictures of the interface; needs TIR_UI_SHOTS=<folder>"]
fn ui_shots() {
    let Some(dir) = std::env::var_os("TIR_UI_SHOTS").map(PathBuf::from) else {
        eprintln!("TIR_UI_SHOTS is not set: no pictures taken");
        return;
    };
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = Shots::new(vec2(1440.0, 900.0), Some(dir.clone())) else {
        eprintln!("no wgpu adapter: no pictures taken");
        return;
    };
    // First launch: Learning, the Recipe it opens on, the picker over it.
    s.app.core.set_mode(Mode::Learning);
    s.settle(120);
    s.shot("01-launch");
    s.app.picker.open = true;
    s.settle(30);
    s.frames(30);
    s.shot("02-picker");
    s.app.picker.open = false;
    s.settle(10);
    s.shot("03-learning-simple");
    // "How is this made?": the graph revealed in Learning.
    s.app.show_graph = true;
    s.frames(90);
    s.settle(10);
    s.shot("04-learning-graph");
    // The menus.
    for (i, x) in [20.0, 53.0, 91.0, 133.0, 173.0].into_iter().enumerate() {
        s.click(Pos2::new(x, 10.0));
        // Menus fade in.
        s.frames(20);
        s.shot(&format!("05-menu-{i}"));
        s.key(egui::Key::Escape, egui::Modifiers::NONE);
        s.frames(3);
    }
    s.app.show_keys = true;
    s.frames(10);
    s.shot("05-keys-and-mouse");
    s.app.show_keys = false;
    s.frames(3);
    // Standard: a Scene on the graph with a node selected.
    s.app.core.set_mode(Mode::Standard);
    s.open(Replace::Scene("caldera".into()));
    s.shot("06-standard-scene");
    if let Some(n) = s.app.core.project.graph.result_node() {
        s.app.core.selected = Some(n);
    }
    s.frames(10);
    s.shot("07-standard-node-selected");
    // The add-node menu on the canvas.
    let canvas = Pos2::new(400.0, s.size.y - 200.0);
    s.click_with(canvas, egui::PointerButton::Secondary);
    s.frames(5);
    s.shot("08-canvas-menu");
    s.type_text("ero");
    s.frames(5);
    s.shot("09-canvas-menu-search");
    s.key(egui::Key::Escape, egui::Modifiers::NONE);
    s.frames(3);
    // The viewport's right-click menu.
    s.click_with(Pos2::new(500.0, 250.0), egui::PointerButton::Secondary);
    s.frames(5);
    s.shot("10-viewport-menu");
    s.key(egui::Key::Escape, egui::Modifiers::NONE);
    s.frames(3);
    // The dialogs.
    s.app.build.open = true;
    s.frames(10);
    s.shot("11-build");
    s.app.build.open = false;
    s.app.unreal.open = true;
    s.frames(10);
    s.shot("12-unreal");
    s.app.unreal.open = false;
    s.app.materials.open = true;
    s.frames(20);
    s.shot("13-material");
    s.app.materials.open = false;
    s.app.assistant.open = true;
    s.frames(10);
    s.shot("14-assistant");
    s.app.assistant.open = false;
    // Advanced, with the Outliner.
    s.app.core.set_mode(Mode::Advanced);
    s.app.show_outliner = true;
    s.frames(20);
    s.shot("15-advanced-outliner");
    s.app.show_outliner = false;
    // An unsaved change, then New: the question.
    s.app.core.new_seeds_for_everything();
    s.settle(120);
    s.app.replace_project(Replace::Empty);
    s.frames(10);
    s.shot("16-unsaved-question");
    s.app.confirm = None;
    // A small window.
    drop(s);
    let Some(mut s) = Shots::new(vec2(1024.0, 640.0), Some(dir)) else {
        return;
    };
    s.app.core.set_mode(Mode::Learning);
    s.settle(120);
    s.app.picker.open = false;
    s.frames(10);
    s.shot("20-small-learning");
    s.app.core.set_mode(Mode::Standard);
    s.app.show_graph = true;
    s.frames(20);
    s.settle(30);
    s.shot("21-small-standard");
    s.app.picker.open = true;
    s.frames(40);
    s.shot("22-small-picker");
    // The light theme, which the app takes from a system set to light.
    s.app.picker.open = false;
    s.ctx.set_theme(egui::Theme::Light);
    s.frames(10);
    s.shot("30-light-standard");
    s.app.core.set_mode(Mode::Learning);
    s.app.show_graph = false;
    s.frames(10);
    s.shot("31-light-learning");
    s.app.picker.open = true;
    s.frames(40);
    s.shot("32-light-picker");
}

/// A picture of the editor on a Scene-sized map: a selected sphere with its handles and a box
/// beside it. `TIR_UI_SHOTS=<folder> cargo test -p tir-ui ui_shots::shapes_editor -- --ignored`.
#[test]
#[ignore = "writes a picture of the Shapes editor; needs TIR_UI_SHOTS=<folder>"]
fn shapes_editor() {
    use crate::shapes_ui::*;
    use tir_core::{Action, Shape, ShapeKind, ShapeList};
    let Some(dir) = std::env::var_os("TIR_UI_SHOTS").map(PathBuf::from) else {
        eprintln!("TIR_UI_SHOTS is not set: no picture taken");
        return;
    };
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = Shots::new(egui::vec2(1440.0, 900.0), Some(dir)) else {
        eprintln!("no wgpu adapter: no picture taken");
        return;
    };
    s.app.core.set_mode(Mode::Advanced);
    s.app.replace_project(Replace::Empty);
    s.settle(60);
    let core = &mut s.app.core;
    let e = core.project.meta.extent;
    let c = [
        e.origin_m[0] + e.size_m[0] * 0.5,
        e.origin_m[1] + e.size_m[1] * 0.5,
    ];
    let plane = core.add_node("plane", [0.0, 0.0]).unwrap();
    let node = core
        .add_node(tir_nodes::shapes_node::SHAPES, [250.0, 0.0])
        .unwrap();
    core.apply(Action::Connect {
        wire: tir_core::Wire {
            from: tir_core::PinRef {
                node: plane,
                pin: 0,
            },
            to: tir_core::PinRef { node, pin: 0 },
        },
    });
    let size = new_shape_size(e);
    let (l, _) = with_shape_added(&ShapeList::default(), ShapeKind::Sphere, c, 0.0, size);
    let (mut l, _) = with_shape_added(
        &l,
        ShapeKind::Box,
        [c[0] + size * 1.2, c[1] - size * 0.4],
        0.0,
        size * 0.7,
    );
    l = with_shape_set(
        &l,
        1,
        Shape {
            turn_deg: 30.0,
            height_m: 300.0,
            ..l.0[1]
        },
    );
    commit(core, node, "Add shape", l);
    core.selected = Some(node);
    s.app.shapes.select(&s.app.core, node, 0);
    s.app.picker.open = false;
    s.settle(120);
    // The view is drawn a few frames after the cook lands.
    for _ in 0..120 {
        s.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    s.shot("shapes-editor");
}

/// A picture of the Sculpt editor: a Sculpt node over a plane with a raised ridge and a dug
/// hollow, its toolbar, the five tools in the palette, and the brush ring under the pointer.
/// `TIR_UI_SHOTS=<folder> cargo test -p tir-ui ui_shots::sculpt_editor -- --ignored`.
#[test]
#[ignore = "writes a picture of the Sculpt editor; needs TIR_UI_SHOTS=<folder>"]
fn sculpt_editor() {
    use tir_core::{Action, ParamValue, SCULPT_PARAM, SculptList, SculptStroke, SculptTool};
    let Some(dir) = std::env::var_os("TIR_UI_SHOTS").map(PathBuf::from) else {
        eprintln!("TIR_UI_SHOTS is not set: no picture taken");
        return;
    };
    let _one = crate::test_support::one_app_at_a_time();
    let Some(mut s) = Shots::new(egui::vec2(1440.0, 900.0), Some(dir)) else {
        eprintln!("no wgpu adapter: no picture taken");
        return;
    };
    s.app.core.set_mode(Mode::Advanced);
    s.app.replace_project(Replace::Empty);
    s.settle(60);
    let core = &mut s.app.core;
    let e = core.project.meta.extent;
    let at = |u: f32, v: f32| {
        [
            e.origin_m[0] + e.size_m[0] * u,
            e.origin_m[1] + e.size_m[1] * v,
        ]
    };
    let plane = core.add_node("plane", [0.0, 0.0]).unwrap();
    let node = core
        .add_node(tir_nodes::sculpt::SCULPT, [250.0, 0.0])
        .unwrap();
    core.apply(Action::Connect {
        wire: tir_core::Wire {
            from: tir_core::PinRef {
                node: plane,
                pin: 0,
            },
            to: tir_core::PinRef { node, pin: 0 },
        },
    });
    let radius = e.size_m[0] * 0.06;
    let ridge = SculptStroke {
        radius_m: radius,
        amount_m: e.size_m[0] * 0.03,
        points: (0..=8)
            .map(|i| at(0.25 + 0.05 * i as f32, 0.4 + 0.04 * (i as f32 * 0.8).sin()))
            .collect(),
        ..SculptStroke::new(SculptTool::Raise)
    };
    let hollow = SculptStroke {
        radius_m: radius * 1.4,
        amount_m: e.size_m[0] * 0.015,
        points: vec![at(0.62, 0.62)],
        ..SculptStroke::new(SculptTool::Lower)
    };
    core.apply(Action::SetParam {
        node,
        name: SCULPT_PARAM.into(),
        old: core
            .project
            .graph
            .nodes
            .get(&node)
            .and_then(|n| n.params.get(SCULPT_PARAM))
            .cloned(),
        new: ParamValue::Sculpt(SculptList::new(vec![ridge, hollow])),
    });
    core.selected = Some(node);
    s.app.sculpt.brush.radius_m = radius * 2.5;
    s.app.picker.open = false;
    s.settle(120);
    for _ in 0..120 {
        s.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    // The brush ring under the pointer, on the ground between the ridge and the hollow.
    let view = s
        .ctx
        .data(|d| d.get_temp::<Rect>(egui::Id::new(crate::viewport_panel::VIEWPORT_RECT)))
        .expect("the viewport was drawn");
    let ground = tir_viewport::glam::Vec3::new(e.size_m[0] * 0.45, 0.0, e.size_m[1] * 0.55);
    let p = crate::tool_ui::screen_point(&s.app.viewport.camera, view, ground)
        .expect("the map is in view");
    s.frame(vec![egui::Event::PointerMoved(p)]);
    s.frames(3);
    s.shot("sculpt-editor");
}
