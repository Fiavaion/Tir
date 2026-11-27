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

fn gpu() -> Option<std::sync::Arc<tir_hal::GpuBackend>> {
    let g = tir_hal::test_support::gpu();
    if g.is_none() {
        eprintln!("no GPU; skipping");
    }
    g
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

/// What the sky alone looks like through `cam`: the same view from far above everything, with
/// no ground drawn beyond the map.
fn sky_only(
    g: &tir_hal::GpuBackend,
    r: &mut TerrainRenderer,
    cam: &WalkCamera,
    s: &ViewSettings,
) -> Vec<u8> {
    let mut up = *cam;
    up.eye.y += 1.0e7;
    let s = ViewSettings {
        map_edge: false,
        ..s.clone()
    };
    shot(g, r, &up, &s)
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

fn luma(img: &[u8], x: u32, y: u32) -> f32 {
    let p = px(img, x, y);
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

/// For eyeballing: target/screenshots/<name>.
fn save_png(name: &str, img: &[u8]) {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screenshots");
    std::fs::create_dir_all(&dir).unwrap();
    let mut enc = png::Encoder::new(std::fs::File::create(dir.join(name)).unwrap(), W, H);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header().unwrap().write_image_data(img).unwrap();
}

/// Mean luma (0..255) of the ground in a picture: pixels that differ from the sky alone.
fn ground_luma(img: &[u8], sky: &[u8]) -> f32 {
    let (mut s, mut n) = (0.0, 0);
    for y in 0..H {
        for x in 0..W {
            if !close(px(img, x, y), px(sky, x, y), 2) {
                s += luma(img, x, y);
                n += 1;
            }
        }
    }
    assert!(n > (W * H / 4) as usize, "mostly sky");
    s / n as f32
}

/// Valleys running north–south, 300 m deep and 800 m apart, lit from the east at 40°: the
/// west-facing slopes (up to 50°) are in shadow. Seen from the valley floor and from the editor's orbit,
/// the shadowed slopes read as shaded ground (sky and bounce light), not black; the sunlit
/// ones look as before.
#[test]
fn shadowed_slopes_get_sky_and_bounce_light_not_black() {
    let Some(g) = gpu() else { return };
    let valleys = Field::from_fn(512, 512, Extent::square(2048.0), |x, _| {
        let xm = x as f32 * 4.0;
        150.0 * (1.0 - (xm / 800.0 * std::f32::consts::TAU).cos())
    });
    let mut r = TerrainRenderer::new(&g.device, wgpu::TextureFormat::Rgba8Unorm);
    r.upload(&g.device, &g.queue, &valleys, None, None, None);
    let s = ViewSettings {
        sun_bearing_deg: 90.0,
        sun_altitude_deg: 40.0,
        biome: tir_viewport::Biome::Alpine,
        ..play()
    };
    let editor = ViewSettings {
        ground_level: false,
        ..s.clone()
    };
    // From the valley floor at x = 800 m: east is a shadowed slope, west a sunlit one.
    let shadowed = WalkCamera::new(Vec3::new(805.0, 2.0, 1000.0), 0.0, 0.0);
    let sunlit = WalkCamera::new(Vec3::new(795.0, 2.0, 1000.0), std::f32::consts::PI, 0.0);
    let measure =
        |r: &mut TerrainRenderer, cam: &dyn tir_viewport::ViewCamera, s: &ViewSettings| {
            let img = r
                .render_to_image(&g.device, &g.queue, W, H, cam, s)
                .unwrap();
            // The sky alone: the same view with the terrain far below.
            let mut sky_s = s.clone();
            sky_s.exaggeration = 1e-6;
            sky_s.map_edge = false;
            let sky = r
                .render_to_image(&g.device, &g.queue, W, H, cam, &sky_s)
                .unwrap();
            (ground_luma(&img, &sky), img)
        };
    let (dark, img) = measure(&mut r, &shadowed, &s);
    save_png("play-shadowed-slope.png", &img);
    let (lit, _) = measure(&mut r, &sunlit, &s);
    // The editor's orbit, looking east down onto the shadowed slopes.
    let mut orbit = tir_viewport::Camera::for_terrain(2048.0, 150.0);
    orbit.target = Vec3::new(1000.0, 150.0, 1000.0);
    orbit.yaw = std::f32::consts::PI;
    orbit.pitch = 0.5;
    orbit.distance = 700.0;
    let (editor_dark, _) = measure(&mut r, &orbit, &editor);
    eprintln!("shadowed {dark:.1}, sunlit {lit:.1}, editor shadowed view {editor_dark:.1}");
    assert!(dark > SHADE_FLOOR, "shadowed slope at eye level: {dark:.1}");
    assert!(
        editor_dark > EDITOR_BEFORE + 10.0,
        "the editor's view of the shadowed slopes is lighter: {editor_dark:.1}"
    );
    assert!(
        lit > dark + 25.0,
        "sunlit {lit:.1} still well above shaded {dark:.1}"
    );
    assert!(
        lit < SUNLIT_BEFORE * 1.12,
        "sunlit ground keeps its look: {lit:.1} (was {SUNLIT_BEFORE})"
    );
}

/// The least a slope in shadow may average (luma 0..255). Without the sky and bounce fill
/// this view measured 32.6 (near black); with the first fill about 54, which left shaded faces
/// too pale against photos; with skylight cut by the sky the slope sees and light bounced
/// off the sunlit slopes it sees instead, about 39.
const SHADE_FLOOR: f32 = 36.0;
/// The sunlit view and the editor's view before the fill, for comparison.
const SUNLIT_BEFORE: f32 = 101.0;
const EDITOR_BEFORE: f32 = 74.9;

/// How far a picture's colours stray from their 7 × 7 neighbourhood, as the share of pixels
/// whose hue (red and blue against green) differs from the neighbourhood's mean by more than
/// `t` (0..255): colour streaks and specks, not shading.
fn colour_outliers(img: &[u8], w: u32, h: u32, rows: std::ops::Range<u32>, t: f32) -> f32 {
    let hue = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        let (r, g, b) = (img[i] as f32, img[i + 1] as f32, img[i + 2] as f32);
        (r - g, b - g)
    };
    let (mut n, mut hits) = (0, 0);
    for y in rows.clone() {
        if y < 3 || y + 3 >= h {
            continue;
        }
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
            if (a - mr).abs().max((b - mb).abs()) > t {
                hits += 1;
            }
            n += 1;
        }
    }
    hits as f32 / n as f32
}

/// Under water the picture is low in contrast, so anything the renderer adds in lines (ring
/// seams, creased normals, colours flipping at slope thresholds) stands out: a smooth sea
/// floor cut by erosion's narrow channels shows the channels, as the editor's shading does,
/// and no streaks of its own.
#[test]
fn a_flat_seabed_shows_no_thin_lines() {
    let Some(g) = gpu() else { return };
    // A nearly flat floor on 8 m cells, about 52 m high at the eye, 6 m under a lake, cut by
    // one-cell channels along x, z and a diagonal as erosion's flow routing leaves them. Their
    // walls (about 30°) sit right at the slope where the colour turns to scree.
    let floor = Field::from_fn(256, 256, Extent::square(2048.0), |x, y| {
        let channel = x % 7 == 0 || y % 9 == 0 || (x + y) % 11 == 0;
        50.0 + 0.008 * x as f32 + 0.3 * ((x as f32 * 0.61).sin() * (y as f32 * 0.53).cos())
            - if channel { 4.5 } else { 0.0 }
    });
    let lake = Field::from_fn(256, 256, floor.extent, |_, _| 58.0);
    let mut r = TerrainRenderer::new(&g.device, wgpu::TextureFormat::Rgba8Unorm);
    r.upload(&g.device, &g.queue, &floor, None, None, Some(&lake));
    let (w, h) = (960, 540);
    for k in 0..3 {
        let cam = WalkCamera::new(Vec3::new(1000.0, 56.0, 1000.0), 0.5 + k as f32 * 2.1, -0.2);
        let s = ViewSettings {
            underwater: true,
            biome: tir_viewport::Biome::Alpine,
            ..play()
        };
        let img = r
            .render_to_image(&g.device, &g.queue, w, h, &cam, &s)
            .unwrap();
        // The editor's shading of the same view: the channels are really there, so whatever
        // they show there is the terrain's own.
        let plain = r
            .render_to_image(
                &g.device,
                &g.queue,
                w,
                h,
                &cam,
                &ViewSettings {
                    ground_level: false,
                    ..s.clone()
                },
            )
            .unwrap();
        let share = colour_outliers(&img, w, h, h / 2..h, 6.0);
        let own = colour_outliers(&plain, w, h, h / 2..h, 6.0);
        eprintln!(
            "heading {k}: {:.3} % streaks ({:.3} % in the editor's shading)",
            share * 100.0,
            own * 100.0
        );
        assert!(
            share < own + 0.002,
            "heading {k}: {:.2} % of the floor is colour streaks ({:.2} % without ground detail)",
            share * 100.0,
            own * 100.0
        );
    }
}
