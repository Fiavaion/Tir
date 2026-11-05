//! Play here review shots: the Alpine Range recipe with a six-layer foliage chain, seen at
//! ground level, flying, and under water, plus the GPU frame time at ground level. Writes
//! PNGs into the folder named by `TIR_REVIEW_SHOTS`. Run with `cargo test --release -p tir-cli
//! --test play_shots -- --ignored --nocapture`.

mod common;

use std::sync::Arc;
use tir_core::{CancelToken, CookTarget, Graph, NodeId, ParamValue, PinRef};
use tir_nodes::foliage::{FOLIAGE_LAYER, FOLIAGE_MIX, FOLIAGE_SCATTER, preset_params};
use tir_viewport::glam::Vec3;
use tir_viewport::walk::{Ground, WalkCamera, Walker};
use tir_viewport::{Biome, PlantBins, PlantInstance, TerrainRenderer, ViewSettings, wgpu};

fn add(g: &mut Graph, t: &str, params: &[(&str, ParamValue)]) -> NodeId {
    let reg = tir_nodes::registry();
    let mut p = reg.schema(t).unwrap().default_params();
    for (k, v) in params {
        p.insert((*k).into(), v.clone());
    }
    g.add_node(t, p, [0.0, 0.0])
}

fn pin(node: NodeId, pin: u16) -> PinRef {
    PinRef { node, pin }
}

/// Six layers (the scatter slots' default kinds) fed by `height`, mixed and scattered.
fn foliage_chain(g: &mut Graph, height: NodeId) -> NodeId {
    let wet = add(g, "flow_wetness", &[]);
    g.connect(pin(height, 0), pin(wet, 0)).unwrap();
    let mix = add(g, FOLIAGE_MIX, &[]);
    for (slot, kind) in [
        "conifer",
        "broadleaf",
        "shrubs",
        "grass",
        "flowers",
        "rocks",
    ]
    .into_iter()
    .enumerate()
    {
        let mut set: Vec<(&str, ParamValue)> = preset_params(kind).unwrap();
        set.push(("kind", ParamValue::Enum(kind.into())));
        let l = add(g, FOLIAGE_LAYER, &set);
        g.connect(pin(height, 0), pin(l, 0)).unwrap();
        g.connect(pin(wet, 0), pin(l, 1)).unwrap();
        g.connect(pin(l, 0), pin(mix, slot as u16)).unwrap();
    }
    let scatter = add(g, FOLIAGE_SCATTER, &[]);
    g.connect(pin(height, 0), pin(scatter, 0)).unwrap();
    for slot in 0..6u16 {
        g.connect(pin(mix, slot), pin(scatter, slot + 1)).unwrap();
    }
    scatter
}

/// Share of pixels in the lower half whose hue (red and blue against green) strays from their
/// 7 × 7 neighbourhood's mean by more than 6 (0..255): colour streaks and specks, not shading.
fn colour_outliers(img: &[u8], w: u32, h: u32) -> f32 {
    let hue = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        let (r, g, b) = (img[i] as f32, img[i + 1] as f32, img[i + 2] as f32);
        (r - g, b - g)
    };
    let (mut n, mut hits) = (0, 0);
    for y in h / 2..h - 3 {
        for x in 3..w - 3 {
            let (mut mr, mut mb) = (0.0, 0.0);
            for dy in 0..7 {
                for dx in 0..7 {
                    let (a, b) = hue(x + dx - 3, y + dy - 3);
                    mr += a / 49.0;
                    mb += b / 49.0;
                }
            }
            let (a, b) = hue(x, y);
            hits += ((a - mr).abs().max((b - mb).abs()) > 6.0) as u32;
            n += 1;
        }
    }
    hits as f32 / n as f32
}

fn save(name: &str, img: &[u8], w: u32, h: u32) {
    let dir =
        std::path::PathBuf::from(std::env::var("TIR_REVIEW_SHOTS").expect("TIR_REVIEW_SHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.png"));
    let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header().unwrap().write_image_data(img).unwrap();
    eprintln!("wrote {}", path.display());
}

#[test]
#[ignore]
fn play_here_review_shots() {
    let Some(gpu) = tir_hal::test_support::gpu() else {
        eprintln!("no GPU; skipping");
        return;
    };
    let engine = common::engine(false);
    let dir = tempfile::tempdir().unwrap();
    let project =
        tir_learn::recipes::build_recipe("alpine-range", &dir.path().join("a.tir")).unwrap();
    let extent = project.meta.extent;
    let mut graph = project.graph.clone();
    let terrain = graph.result_node().unwrap();
    // The height the recipe's colour node reads: the node feeding its output.
    let height_node = graph
        .input_wire(pin(terrain, 0))
        .map(|w| w.from.node)
        .unwrap_or(terrain);
    let scatter = foliage_chain(&mut graph, height_node);
    let res = 1024;
    let cancel = CancelToken::new();
    let t0 = std::time::Instant::now();
    let (v, _) = engine
        .cook(
            &graph,
            height_node,
            &CookTarget::square(res, extent),
            &cancel,
            None,
        )
        .unwrap();
    let height = Arc::new((**v[0].field().unwrap()).clone());
    let instances =
        tir_cli::foliage::scatter_instances(&graph, &engine, scatter, extent, res, None, &cancel)
            .unwrap();
    eprintln!(
        "cooked {res}² and scattered {} instances in {:.1} s",
        instances.len(),
        t0.elapsed().as_secs_f32()
    );
    let plants: Vec<PlantInstance> = instances
        .iter()
        .map(|i| PlantInstance {
            x_m: i.x_m,
            y_m: i.y_m,
            yaw_deg: i.yaw_deg,
            scale: i.scale,
            layer: i.layer,
        })
        .collect();
    let bins = Arc::new(PlantBins::new(&plants, extent.origin_m, extent.size_m));
    // Same seed, same bytes.
    assert_eq!(
        bins.bytes(),
        PlantBins::new(&plants, extent.origin_m, extent.size_m).bytes()
    );

    let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    let (lo, hi) = height.min_max();
    let sea = lo + 0.02 * (hi - lo);
    r.upload(&gpu.device, &gpu.queue, &height, None, None, None);
    r.set_foliage(&gpu.device, &gpu.queue, Some(bins.clone()));
    let ground = Ground::new(height.clone(), r.grid, 1.0).with_water(None, sea);
    let settings = ViewSettings {
        biome: Biome::Alpine,
        ground_level: true,
        water_level_m: sea,
        ..ViewSettings::default()
    };

    // Ground level: among the conifers well above the sea, the sun behind.
    let o = extent.origin_m;
    let mut trees: Vec<&PlantInstance> = plants
        .iter()
        .filter(|p| p.layer == 0 && ground.height(p.x_m - o[0], p.y_m - o[1]) > sea + 40.0)
        .collect();
    trees.sort_by(|a, b| a.x_m.total_cmp(&b.x_m).then(a.y_m.total_cmp(&b.y_m)));
    let spot = trees.get(trees.len() / 2).copied().unwrap_or(&plants[0]);
    let (x, z) = (spot.x_m - o[0] + 6.0, spot.y_m - o[1] + 6.0);
    let sun = settings.atmosphere(lo).sun_dir;
    let yaw = (-sun.z).atan2(-sun.x) + 0.5;
    let mut w = Walker::spawn(&ground, x, z, yaw);
    w.pitch = 0.08;
    let (sw, sh) = (1280, 720);
    let cam = WalkCamera::of(&w);
    let img = r
        .render_to_image(&gpu.device, &gpu.queue, sw, sh, &cam, &settings)
        .unwrap();
    save("play-ground", &img, sw, sh);
    // The other way, down the valley.
    let back = WalkCamera::new(cam.eye, yaw + std::f32::consts::PI, -0.05);
    let img = r
        .render_to_image(&gpu.device, &gpu.queue, sw, sh, &back, &settings)
        .unwrap();
    save("play-ground-valley", &img, sw, sh);

    // Flying 120 m up, looking across the range.
    let fly = WalkCamera::new(
        Vec3::new(x, ground.height(x, z) + 120.0, z),
        yaw + 0.6,
        -0.18,
    );
    let img = r
        .render_to_image(&gpu.device, &gpu.queue, sw, sh, &fly, &settings)
        .unwrap();
    save("play-fly", &img, sw, sh);

    // Under the sea: the deepest point.
    let mut deep = (0.0, 0.0, 0.0f32);
    for j in (0..height.h).step_by(8) {
        for i in (0..height.w).step_by(8) {
            let (px, pz) = (
                (i as f32 + 0.5) / height.w as f32 * extent.size_m[0],
                (j as f32 + 0.5) / height.h as f32 * extent.size_m[1],
            );
            let d = ground.water_depth(px, pz);
            if d > 3.0 && (d - 6.0).abs() < (deep.2 - 6.0).abs() {
                deep = (px, pz, d);
            }
        }
    }
    if deep.2 > 3.0 {
        let eye = Vec3::new(deep.0, sea - 2.0, deep.1);
        let cam = WalkCamera::new(eye, 0.5, -0.2);
        assert!(ground.under_water(eye));
        let s = ViewSettings {
            underwater: true,
            ..settings.clone()
        };
        let under = r
            .render_to_image(&gpu.device, &gpu.queue, sw, sh, &cam, &s)
            .unwrap();
        save("play-underwater", &under, sw, sh);
        // The same view with the editor's shading (no rings, no micro-relief), and how many
        // cells around it are narrow channels (lower than both neighbours along x, z or a
        // diagonal by over 0.2 m): lines in both pictures that follow channels are the
        // terrain's, not the renderer's.
        let img = r
            .render_to_image(
                &gpu.device,
                &gpu.queue,
                sw,
                sh,
                &cam,
                &ViewSettings {
                    ground_level: false,
                    ..s
                },
            )
            .unwrap();
        save("play-underwater-editor-shading", &img, sw, sh);
        // Colour streaks on the sea floor: no more at ground level than in the editor's
        // shading of the same view (the channels themselves are the terrain's).
        let streaks = colour_outliers(&under, sw, sh);
        let own = colour_outliers(&img, sw, sh);
        eprintln!(
            "sea floor colour streaks: {:.3} % at ground level, {:.3} % in the editor's shading",
            streaks * 100.0,
            own * 100.0
        );
        if let Ok(old) = std::env::var("TIR_SCORE_PNG") {
            let dec =
                png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&old).unwrap()));
            let mut reader = dec.read_info().unwrap();
            let mut buf = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut buf).unwrap();
            eprintln!(
                "{old}: {:.3} % colour streaks",
                colour_outliers(&buf[..info.buffer_size()], info.width, info.height) * 100.0
            );
        }
        // The old shading measured 0.49 % here against 0.34 % in the editor's.
        assert!(
            streaks < own + 0.0005,
            "the sea floor shows colour streaks: {:.2} % (editor {:.2} %)",
            streaks * 100.0,
            own * 100.0
        );
        let cell = extent.size_m[0] / height.w as f32;
        let (ci, cj) = ((deep.0 / cell) as i64, (deep.1 / cell) as i64);
        let (mut n, mut channels) = (0, 0);
        for j in cj - 15..cj + 15 {
            for i in ci - 15..ci + 15 {
                let h = |a: i64, b: i64| height.get_clamped(a, b);
                let c = h(i, j);
                let low = [(1, 0), (0, 1), (1, 1), (1, -1)]
                    .iter()
                    .any(|&(dx, dy)| h(i - dx, j - dy) - c > 0.2 && h(i + dx, j + dy) - c > 0.2);
                channels += low as u32;
                n += 1;
            }
        }
        eprintln!(
            "sea floor around the dive: {channels} of {n} cells are narrow channels ({cell:.1} m cells)"
        );
    } else {
        eprintln!("no water deeper than 3 m; no underwater shot");
    }

    // Frame time at ground level, 1920 × 1080, waiting for the GPU each frame.
    let (fw, fh) = (1920, 1080);
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: fw,
            height: fh,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    let mut frame = |cam: &WalkCamera, s: &ViewSettings| {
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        r.render(&gpu.device, &gpu.queue, &mut enc, &view, fw, fh, cam, s);
        gpu.queue.submit([enc.finish()]);
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
    };
    for (label, s) in [
        ("ground level, foliage", settings.clone()),
        (
            "ground level, no foliage",
            ViewSettings {
                show_foliage: false,
                ..settings.clone()
            },
        ),
    ] {
        for _ in 0..10 {
            frame(&cam, &s);
        }
        let n = 120;
        let t = std::time::Instant::now();
        for k in 0..n {
            let mut c = cam;
            c.yaw += k as f32 * 0.05;
            frame(&c, &s);
        }
        let ms = t.elapsed().as_secs_f64() * 1e3 / n as f64;
        eprintln!("frame at 1920×1080, {label}: {ms:.2} ms (CPU submit + GPU, waited)");
    }
}
