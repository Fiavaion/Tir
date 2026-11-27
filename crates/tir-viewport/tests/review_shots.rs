//! Offscreen review renders for eyeballing shading changes: a non-square extent and a lake
//! shoreline. Writes PNGs into the folder named by `TIR_REVIEW_SHOTS` (prefixed by
//! `TIR_REVIEW_TAG`). Run with `cargo test --release -p tir-viewport --test review_shots --
//! --ignored`.

use tir_core::{Extent, Field};
use tir_viewport::glam::Vec3;
use tir_viewport::{Camera, TerrainRenderer, ViewSettings, wgpu};

fn save(name: &str, img: &[u8], w: u32, h: u32) {
    let dir =
        std::path::PathBuf::from(std::env::var("TIR_REVIEW_SHOTS").expect("TIR_REVIEW_SHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let tag = std::env::var("TIR_REVIEW_TAG").unwrap_or_default();
    let path = dir.join(format!("{tag}{name}.png"));
    let mut enc = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header().unwrap().write_image_data(img).unwrap();
    eprintln!("wrote {}", path.display());
}

#[test]
#[ignore]
fn review_shots() {
    let Some(gpu) = tir_hal::test_support::gpu() else {
        eprintln!("no GPU; skipping");
        return;
    };
    let (w, h) = (960, 600);

    // A 4 km × 1.5 km strip on a square grid: cells are 20 m across and 7.5 m deep. Ridges
    // run along x, so every slope is a y slope.
    let extent = Extent {
        origin_m: [0.0, 0.0],
        size_m: [4000.0, 1500.0],
    };
    let strip = Field::from_fn(200, 200, extent, |x, y| {
        let z = (y as f32 + 0.5) * 7.5;
        let xm = (x as f32 + 0.5) * 20.0;
        300.0 + 120.0 * (z / 160.0).sin() + 60.0 * (xm / 700.0).cos()
    });
    let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    r.upload(&gpu.device, &gpu.queue, &strip, None, None, None);
    let mut cam = Camera::for_terrain(4000.0, 300.0);
    cam.target = Vec3::new(2000.0, 300.0, 750.0);
    cam.distance = 3200.0;
    cam.yaw = 1.2;
    cam.pitch = 0.5;
    let img = r
        .render_to_image(
            &gpu.device,
            &gpu.queue,
            w,
            h,
            &cam,
            &ViewSettings::default(),
        )
        .unwrap();
    save("non-square", &img, w, h);

    // A bowl 2 km across on a coarse 48² grid with a lake at 120 m, shown at exaggeration 2.
    let ext = Extent::square(2000.0);
    let n = 48;
    let bowl = Field::from_fn(n, n, ext, |x, y| {
        let (u, v) = (x as f32 / n as f32 - 0.5, y as f32 / n as f32 - 0.5);
        let r2 = u * u + v * v;
        40.0 + 900.0 * r2 + 25.0 * ((x as f32 * 0.7).sin() + (y as f32 * 0.5).cos())
    });
    let level = 120.0;
    let water = Field::from_fn(n, n, ext, |x, y| {
        if bowl.get(x, y) < level {
            level
        } else {
            -1.0e9
        }
    });
    let mut r = TerrainRenderer::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    r.upload(&gpu.device, &gpu.queue, &bowl, None, None, Some(&water));
    let mut cam = Camera::for_terrain(2000.0, 150.0);
    cam.distance = 1500.0;
    cam.pitch = 0.6;
    let s = ViewSettings {
        exaggeration: 2.0,
        ..ViewSettings::default()
    };
    let img = r
        .render_to_image(&gpu.device, &gpu.queue, w, h, &cam, &s)
        .unwrap();
    save("lake", &img, w, h);
}
