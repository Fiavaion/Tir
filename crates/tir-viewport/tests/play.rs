//! Ground-level (Play here) renders, offscreen: the sky is there, fog thickens with distance,
//! a full turn on the spot shows no holes in the ground, under water is tinted, and foliage
//! draws. Fixed terrain, pose and seed. GPU tests skip without a hardware adapter.

use std::sync::Arc;
use tir_core::{Extent, Field};
use tir_viewport::glam::Vec3;
use tir_viewport::walk::{Ground, WalkCamera, Walker};
use tir_viewport::{PlantBins, PlantInstance, TerrainRenderer, ViewSettings, wgpu};

const W: u32 = 240;
const H: u32 = 160;

fn gpu() -> Option<tir_hal::GpuBackend> {
    match tir_hal::GpuBackend::new() {
        Ok(g) => Some(g),
        Err(_) => {
            eprintln!("no GPU; skipping");
            None
        }
    }
}

/// Rolling hills 2 km across on 4 m cells, a lake in the south-west corner.
fn hills() -> Field {
    Field::from_fn(512, 512, Extent::square(2048.0), |x, y| {
        let (u, v) = (x as f32 * 4.0, y as f32 * 4.0);
        let base = 120.0
            + 40.0 * (u * 0.004).sin() * (v * 0.003).cos()
            + 8.0 * (u * 0.03 + v * 0.02).sin();
        let bowl = ((u - 400.0).powi(2) + (v - 400.0).powi(2)).sqrt();
        base - 60.0 * (1.0 - (bowl / 300.0).min(1.0))
    })
}

fn water(f: &Field) -> Field {
    Field::from_fn(f.w, f.h, f.extent, |x, y| {
        if f.get(x, y) < 95.0 { 95.0 } else { -1.0e9 }
    })
}

fn renderer(g: &tir_hal::GpuBackend, f: &Field) -> TerrainRenderer {
    let mut r = TerrainRenderer::new(&g.device, wgpu::TextureFormat::Rgba8Unorm);
    r.upload(&g.device, &g.queue, f, None, None, Some(&water(f)));
    r
}

fn ground_of(r: &TerrainRenderer, f: &Field) -> Ground {
    Ground::new(Arc::new(f.clone()), r.grid, 1.0)
        .with_water(Some(Arc::new(water(f))), f32::NEG_INFINITY)
}

fn play() -> ViewSettings {
    ViewSettings {
        ground_level: true,
        ..ViewSettings::default()
    }
}

fn shot(
    g: &tir_hal::GpuBackend,
    r: &mut TerrainRenderer,
    cam: &WalkCamera,
    s: &ViewSettings,
) -> Vec<u8> {
    r.render_to_image(&g.device, &g.queue, W, H, cam, s)
        .unwrap()
}

fn px(img: &[u8], x: u32, y: u32) -> [i32; 3] {
    let i = ((y * W + x) * 4) as usize;
    [img[i] as i32, img[i + 1] as i32, img[i + 2] as i32]
}

fn close(a: [i32; 3], b: [i32; 3], tol: i32) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= tol)
}

/// What the sky alone looks like through `cam`: the same view from far above everything.
fn sky_only(
    g: &tir_hal::GpuBackend,
    r: &mut TerrainRenderer,
    cam: &WalkCamera,
    s: &ViewSettings,
) -> Vec<u8> {
    let mut up = *cam;
    up.eye.y += 1.0e7;
    shot(g, r, &up, s)
}

#[test]
fn a_ground_level_view_shows_sky_above_and_ground_below() {
    let Some(g) = gpu() else { return };
    let f = hills();
    let mut r = renderer(&g, &f);
    let ground = ground_of(&r, &f);
    let w = Walker::spawn(&ground, 1300.0, 1100.0, 0.4);
    let cam = WalkCamera::of(&w);
    let s = play();
    let img = shot(&g, &mut r, &cam, &s);
    let sky = sky_only(&g, &mut r, &cam, &s);
    // Top row: sky, bluish. Bottom row: ground at the walker's feet, not sky.
    for x in (0..W).step_by(16) {
        let top = px(&img, x, 0);
        assert!(close(top, px(&sky, x, 0), 2), "top {x}: {top:?}");
        assert!(top[2] > top[0], "sky is blue: {top:?}");
        assert!(
            !close(px(&img, x, H - 1), px(&sky, x, H - 1), 6),
            "bottom {x}"
        );
    }
}

#[test]
fn fog_thickens_with_distance_at_ground_level() {
    let Some(g) = gpu() else { return };
    let f = hills();
    let mut r = renderer(&g, &f);
    let ground = ground_of(&r, &f);
    let mut w = Walker::spawn(&ground, 1300.0, 1100.0, 0.4);
    w.pitch = -0.05;
    let cam = WalkCamera::of(&w);
    let clear = ViewSettings { fog: 0.0, ..play() };
    let foggy = ViewSettings {
        fog: 0.002,
        ..play()
    };
    let a = shot(&g, &mut r, &cam, &clear);
    let b = shot(&g, &mut r, &cam, &foggy);
    let sky = sky_only(&g, &mut r, &cam, &clear);
    // Mean change by fog per row, over ground pixels only: near (bottom) rows change less
    // than far rows nearer the horizon.
    let change = |y: u32| {
        let (mut sum, mut n) = (0.0, 0);
        for x in 0..W {
            if close(px(&a, x, y), px(&sky, x, y), 3) {
                continue;
            }
            let (p, q) = (px(&a, x, y), px(&b, x, y));
            sum += (0..3).map(|k| (p[k] - q[k]).abs()).sum::<i32>() as f32;
            n += 1;
        }
        (n > W / 4).then(|| sum / n as f32)
    };
    let near = change(H - 2).expect("ground at the bottom");
    let far = (H / 2..H / 2 + 20)
        .filter_map(change)
        .fold(0.0f32, f32::max);
    assert!(far > near + 5.0, "fog near {near}, far {far}");
}

#[test]
fn a_full_turn_on_the_spot_shows_no_holes_in_the_ground() {
    let Some(g) = gpu() else { return };
    let f = hills();
    let mut r = renderer(&g, &f);
    let ground = ground_of(&r, &f);
    let s = ViewSettings { fog: 0.0, ..play() };
    // Two spots: one on a ring snap boundary's odd cell, one on a slope.
    for (x, z) in [(1024.13, 1031.9), (1500.0, 700.0)] {
        for k in 0..16 {
            let yaw = k as f32 / 16.0 * std::f32::consts::TAU;
            let w = Walker::spawn(&ground, x, z, yaw);
            // Level: every screen column is a vertical plane, so up each column the ground
            // can only give way to sky once.
            let cam = WalkCamera::of(&w);
            let img = shot(&g, &mut r, &cam, &s);
            let sky = sky_only(&g, &mut r, &cam, &s);
            for col in 0..W {
                let mut seen_sky = false;
                for row in (0..H).rev() {
                    let is_sky = close(px(&img, col, row), px(&sky, col, row), 2);
                    if row == H - 1 {
                        assert!(
                            !is_sky,
                            "({x}, {z}) yaw {yaw}: no ground under the feet at column {col}"
                        );
                    }
                    assert!(
                        !(seen_sky && !is_sky),
                        "({x}, {z}) yaw {yaw}: a hole at column {col}, row {row}"
                    );
                    seen_sky |= is_sky;
                }
            }
        }
    }
}

#[test]
fn under_water_the_view_is_tinted() {
    let Some(g) = gpu() else { return };
    let f = hills();
    let mut r = renderer(&g, &f);
    let ground = ground_of(&r, &f);
    // The lake's middle: deep enough to swim; dive the eye under.
    assert!(ground.water_depth(400.0, 400.0) > 5.0);
    let cam = WalkCamera::new(Vec3::new(400.0, 92.0, 400.0), 0.3, -0.1);
    assert!(ground.under_water(cam.eye));
    let under = shot(
        &g,
        &mut r,
        &cam,
        &ViewSettings {
            underwater: true,
            ..play()
        },
    );
    let dry = shot(&g, &mut r, &cam, &play());
    let mean = |img: &[u8]| {
        let mut m = [0.0f32; 3];
        for p in img.chunks(4) {
            for k in 0..3 {
                m[k] += p[k] as f32 / (W * H) as f32;
            }
        }
        m
    };
    let (u, d) = (mean(&under), mean(&dry));
    assert!(u[1] > u[0] && u[2] > u[0], "blue-green: {u:?}");
    assert!(
        u[0] + u[1] + u[2] < d[0] + d[1] + d[2],
        "darker than in air: {u:?} vs {d:?}"
    );
}

#[test]
fn foliage_draws_near_the_walker_and_only_with_show_foliage() {
    let Some(g) = gpu() else { return };
    let f = hills();
    let mut r = renderer(&g, &f);
    let ground = ground_of(&r, &f);
    let w = Walker::spawn(&ground, 1300.0, 1100.0, 0.4);
    // A grove of conifers and a carpet of grass right in front.
    let mut plants = Vec::new();
    for i in 0..400 {
        let a = i as f32 * 0.7;
        let d = 3.0 + (i % 40) as f32 * 2.0;
        plants.push(PlantInstance {
            x_m: 1300.0 + (0.4 + (a.sin() * 0.5)).cos() * d,
            y_m: 1100.0 + (0.4 + (a.sin() * 0.5)).sin() * d,
            yaw_deg: i as f32 * 37.0,
            scale: 1.0,
            layer: if i % 4 == 0 { 0 } else { 3 },
        });
    }
    let bins = Arc::new(PlantBins::new(&plants, [0.0, 0.0], [2048.0, 2048.0]));
    let cam = WalkCamera::of(&w);
    let bare = shot(&g, &mut r, &cam, &play());
    r.set_foliage(&g.device, &g.queue, Some(bins));
    let with = shot(&g, &mut r, &cam, &play());
    let hidden = shot(
        &g,
        &mut r,
        &cam,
        &ViewSettings {
            show_foliage: false,
            ..play()
        },
    );
    let changed = bare
        .chunks(4)
        .zip(with.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > (W * H / 20) as usize,
        "only {changed} pixels changed"
    );
    assert_eq!(bare, hidden);
    // Same instances, same picture.
    assert_eq!(with, shot(&g, &mut r, &cam, &play()));
}
