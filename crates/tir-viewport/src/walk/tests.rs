use super::*;
use std::sync::Arc;
use tir_core::{Extent, Field};

fn extent(w: f32, h: f32) -> Extent {
    Extent {
        origin_m: [0.0, 0.0],
        size_m: [w, h],
    }
}

/// Ground from `f(x_m, z_m)` sampled at texel centres, `cell` metres apart.
fn ground_fn(size: [f32; 2], cell: f32, f: impl Fn(f32, f32) -> f32 + Sync) -> Ground {
    let (w, h) = (
        (size[0] / cell).round() as u32,
        (size[1] / cell).round() as u32,
    );
    let field = Field::from_fn(w, h, extent(size[0], size[1]), |x, y| {
        f((x as f32 + 0.5) * cell, (y as f32 + 0.5) * cell)
    });
    Ground::from_field(Arc::new(field), 1.0)
}

fn run(w: &mut Walker, g: &Ground, input: WalkInput, seconds: f32, dt: f32) {
    let frames = (seconds / dt).round() as usize;
    for _ in 0..frames {
        w.update(g, input, dt);
    }
}

const FORWARD: WalkInput = WalkInput {
    forward: 1.0,
    right: 0.0,
    run: false,
    up: false,
    down: false,
};
const RUN: WalkInput = WalkInput {
    run: true,
    ..FORWARD
};

#[test]
fn distance_walked_does_not_depend_on_the_frame_rate() {
    // Gentle rolling ground.
    let g = ground_fn([400.0, 400.0], 1.0, |x, z| {
        3.0 * (x * 0.05).sin() + 2.0 * (z * 0.04).cos()
    });
    for input in [FORWARD, RUN] {
        let mut dist = Vec::new();
        for dt in [1.0 / 30.0, 1.0 / 144.0] {
            let mut w = Walker::spawn(&g, 50.0, 200.0, 0.3);
            let start = w.eye();
            run(&mut w, &g, input, 3.0, dt);
            dist.push((w.eye() - start).length());
        }
        let rel = (dist[0] - dist[1]).abs() / dist[1];
        assert!(rel < 0.01, "{dist:?}");
    }
    // Flat ground: walking and running speeds as specified.
    let flat = ground_fn([400.0, 400.0], 2.0, |_, _| 10.0);
    for (input, speed) in [(FORWARD, WALK_MPS), (RUN, RUN_MPS)] {
        let mut w = Walker::spawn(&flat, 50.0, 200.0, 0.0);
        run(&mut w, &flat, input, 2.0, 1.0 / 60.0);
        assert!((w.feet.x - 50.0 - 2.0 * speed).abs() < 0.05, "{}", w.feet.x);
    }
}

/// A ramp along +x rising at `deg` from x = 20 m.
fn ramp(deg: f32) -> Ground {
    let t = deg.to_radians().tan();
    ground_fn([80.0, 20.0], 0.1, move |x, _| (x - 20.0).max(0.0) * t)
}

#[test]
fn slopes_steeper_than_the_limit_block_and_gentler_ones_are_walked() {
    for deg in [50.0, 60.0, 75.0] {
        let g = ramp(deg);
        let mut w = Walker::spawn(&g, 15.0, 10.0, 0.0);
        run(&mut w, &g, RUN, 8.0, 1.0 / 60.0);
        assert!(
            w.feet.x < 20.5 && w.feet.y < 0.8,
            "{deg}°: climbed to {}",
            w.feet
        );
    }
    for deg in [20.0, 40.0, 44.0] {
        let g = ramp(deg);
        let mut w = Walker::spawn(&g, 15.0, 10.0, 0.0);
        run(&mut w, &g, RUN, 8.0, 1.0 / 60.0);
        assert!(w.feet.x > 35.0, "{deg}°: stuck at {}", w.feet);
        assert!((w.feet.y - g.support(w.feet.x, w.feet.z, RADIUS_M)).abs() < 1e-3);
    }
}

#[test]
fn a_walker_on_a_slope_too_steep_slides_down() {
    let g = ramp(60.0);
    let mut w = Walker::spawn(&g, 30.0, 10.0, std::f32::consts::FRAC_PI_2);
    let y0 = w.feet.y;
    run(&mut w, &g, WalkInput::default(), 3.0, 1.0 / 60.0);
    assert!(w.feet.y < y0 - 1.0, "{y0} -> {}", w.feet.y);
    // No jumping off it either.
    let mut w = Walker::spawn(&g, 30.0, 10.0, 0.0);
    w.press_jump();
    w.update(&g, WalkInput::default(), 1.0 / 60.0);
    assert!(w.velocity.y <= 0.0);
}

/// A step of `height` at x = 20 m, on fine cells.
fn step(height: f32) -> Ground {
    ground_fn(
        [40.0, 10.0],
        0.05,
        move |x, _| if x > 20.0 { height } else { 0.0 },
    )
}

#[test]
fn a_low_step_is_climbed_and_a_high_one_is_not() {
    let g = step(0.3);
    let mut w = Walker::spawn(&g, 15.0, 5.0, 0.0);
    run(&mut w, &g, FORWARD, 8.0, 1.0 / 60.0);
    assert!(
        w.feet.x > 22.0 && (w.feet.y - 0.3).abs() < 1e-3,
        "{}",
        w.feet
    );
    let g = step(0.6);
    let mut w = Walker::spawn(&g, 15.0, 5.0, 0.0);
    run(&mut w, &g, FORWARD, 8.0, 1.0 / 60.0);
    assert!(w.feet.x < 20.0 && w.feet.y < 0.01, "{}", w.feet);
    // But a jump gets up it.
    w.press_jump();
    run(&mut w, &g, FORWARD, 2.0, 1.0 / 60.0);
    assert!(
        w.feet.x > 21.0 && (w.feet.y - 0.6).abs() < 1e-3,
        "{}",
        w.feet
    );
}

#[test]
fn a_jump_peaks_at_v_squared_over_2g() {
    let g = ground_fn([100.0, 100.0], 1.0, |_, _| 5.0);
    for dt in [1.0 / 30.0, 1.0 / 60.0, 1.0 / 144.0] {
        let mut w = Walker::spawn(&g, 50.0, 50.0, 0.0);
        w.press_jump();
        let mut top = 0.0f32;
        for _ in 0..(2.0 / dt) as usize {
            w.update(&g, WalkInput::default(), dt);
            top = top.max(w.feet.y - 5.0);
        }
        let want = JUMP_MPS * JUMP_MPS / (2.0 * GRAVITY);
        assert!((top - want).abs() / want < 0.02, "{dt}: {top} vs {want}");
        assert!(w.on_ground() && (w.feet.y - 5.0).abs() < 1e-4);
    }
}

#[test]
fn a_late_jump_press_counts_and_a_jump_just_off_a_ledge_counts() {
    let g = ground_fn([100.0, 100.0], 1.0, |_, _| 0.0);
    // Pressed while still falling: just before landing it makes a second jump; long before,
    // it is forgotten.
    for (press_below, second) in [(0.25, true), (1.1, false)] {
        let mut w = Walker::spawn(&g, 50.0, 50.0, 0.0);
        w.press_jump();
        let mut pressed = false;
        let mut landed = false;
        let mut top_after = 0.0f32;
        for _ in 0..600 {
            if !pressed && !w.on_ground() && w.velocity.y < 0.0 && w.feet.y < press_below {
                w.press_jump();
                pressed = true;
            }
            w.update(&g, WalkInput::default(), 1.0 / 120.0);
            landed |= pressed && w.feet.y < 0.05;
            if landed {
                top_after = top_after.max(w.feet.y);
            }
        }
        assert!(pressed);
        assert_eq!(
            top_after > 1.0,
            second,
            "pressed below {press_below}: {top_after}"
        );
    }
    let g = ground_fn([60.0, 10.0], 0.1, |x, _| if x < 20.0 { 3.0 } else { 0.0 });
    let mut w = Walker::spawn(&g, 18.0, 5.0, 0.0);
    // Run off the ledge, then press jump within the grace time.
    let mut jumped = false;
    for _ in 0..240 {
        if !w.on_ground() && !jumped && w.velocity.y <= 0.0 {
            w.press_jump();
            jumped = true;
            w.update(&g, RUN, 1.0 / 120.0);
            assert!(w.velocity.y > 0.0, "coyote jump");
            break;
        }
        w.update(&g, RUN, 1.0 / 120.0);
    }
    assert!(jumped);
}

fn lcg(seed: &mut u64) -> f32 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*seed >> 40) as f32 / (1u64 << 24) as f32
}

#[test]
fn ten_thousand_random_steps_never_go_under_the_ground_or_off_the_map() {
    let size = [300.0, 220.0];
    let g = ground_fn(size, 2.0, |x, z| {
        40.0 * (x * 0.031).sin() * (z * 0.027).cos()
            + 12.0 * (x * 0.21 + z * 0.13).sin()
            + if (x - 150.0).abs() < 8.0 { 6.0 } else { 0.0 }
    });
    let water = Field::from_fn(150, 110, extent(size[0], size[1]), |_, _| -5.0);
    let g = g.with_water(Some(Arc::new(water)), f32::NEG_INFINITY);
    let mut s = 7u64;
    let mut w = Walker::spawn(&g, 10.0, 10.0, 0.0);
    for i in 0..10_000 {
        let input = WalkInput {
            forward: lcg(&mut s) * 2.0 - 0.6,
            right: lcg(&mut s) * 2.0 - 1.0,
            run: lcg(&mut s) < 0.6,
            up: lcg(&mut s) < 0.2,
            down: lcg(&mut s) < 0.1,
        };
        if lcg(&mut s) < 0.05 {
            w.press_jump();
        }
        if lcg(&mut s) < 0.003 {
            w.toggle_fly(&g);
        }
        w.look((lcg(&mut s) - 0.5) * 0.4, (lcg(&mut s) - 0.5) * 0.2);
        let dt = lcg(&mut s) * 0.08;
        w.update(&g, input, dt);
        let (p, sz) = (w.feet, g.size());
        assert!(
            p.x >= 0.0 && p.z >= 0.0 && p.x <= sz[0] && p.z <= sz[1],
            "step {i}: off the map at {p}"
        );
        assert!(p.is_finite(), "step {i}: {p}");
        if w.flying {
            assert!(w.feet.y + EYE_M >= g.height(p.x, p.z) + FLY_FLOOR_M - 1e-3);
        } else {
            assert!(
                p.y >= g.height(p.x, p.z) - 1e-3,
                "step {i}: under the ground at {p} (ground {})",
                g.height(p.x, p.z)
            );
        }
    }
}

#[test]
fn the_walker_stops_at_the_map_edge() {
    let g = ground_fn([200.0, 200.0], 1.0, |_, _| 0.0);
    let mut w = Walker::spawn(&g, 150.0, 100.0, 0.0);
    run(&mut w, &g, RUN, 40.0, 1.0 / 60.0);
    let edge = 200.0 - EDGE_MARGIN_M - RADIUS_M;
    assert!(
        w.feet.x <= edge + 1e-4 && w.feet.x > edge - 0.5,
        "{}",
        w.feet.x
    );
    // Slows down near it: halfway into the soft band it is slower than running.
    let mut w = Walker::spawn(&g, 150.0, 100.0, 0.0);
    let mut slow = false;
    for _ in 0..2400 {
        w.update(&g, RUN, 1.0 / 60.0);
        if (edge - w.feet.x) < EDGE_SOFT_M * 0.5 && w.speed() > 0.0 {
            slow |= w.speed() < RUN_MPS * 0.6;
        }
    }
    assert!(slow);
}

#[test]
fn wading_slows_and_deep_water_is_swum() {
    // A shore sloping gently into a sea at 0 m: dry at x = 0, 6 m deep at x = 200.
    let g = ground_fn([220.0, 20.0], 1.0, |x, _| 2.0 - x * 0.04).with_water(None, 0.0);
    let mut w = Walker::spawn(&g, 5.0, 10.0, 0.0);
    let mut seen = Vec::new();
    let mut speeds: std::collections::HashMap<&str, Vec<f32>> = Default::default();
    for _ in 0..(200.0 / (1.0 / 60.0)) as usize {
        w.update(&g, RUN, 1.0 / 60.0);
        let m = w.medium();
        if seen.last() != Some(&m) {
            seen.push(m);
        }
        let key = format!("{m:?}");
        speeds
            .entry(Box::leak(key.into_boxed_str()))
            .or_default()
            .push(w.speed());
        if m == Medium::Swimming {
            let level = g.water_level(w.feet.x, w.feet.z).unwrap();
            let eye = w.feet.y + EYE_M;
            // Floating: the eye just above the surface (or the feet still on the bottom where
            // swimming starts, 1.4 m down).
            let top = level + SWIM_EYE_ABOVE_M.max(EYE_M - SWIM_LEAVE_M) + 1e-3;
            assert!(eye >= level - 0.6 && eye <= top, "{eye} {level}");
        }
    }
    assert_eq!(
        seen,
        vec![Medium::Dry, Medium::Shallow, Medium::Deep, Medium::Swimming]
    );
    let median = |k: &str| {
        let mut v = speeds[k].clone();
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    };
    assert!((median("Dry") - RUN_MPS).abs() < 0.05);
    assert!((median("Shallow") - RUN_MPS * WADE_SHALLOW_FACTOR).abs() < 0.05);
    assert!((median("Deep") - RUN_MPS * WADE_DEEP_FACTOR).abs() < 0.05);
    assert!(median("Swimming") <= SWIM_FAST_MPS + 0.01);
    // Diving goes under; letting go floats back up.
    w.update(&g, WalkInput::default(), 0.0);
    let dive = WalkInput {
        down: true,
        ..Default::default()
    };
    run(&mut w, &g, dive, 1.0, 1.0 / 60.0);
    assert!(g.under_water(w.eye()), "dived to {}", w.eye());
    run(&mut w, &g, WalkInput::default(), 4.0, 1.0 / 60.0);
    assert!(!g.under_water(w.eye()), "floated to {}", w.eye());
    // Back to the shore: wading again, then dry.
    w.yaw = std::f32::consts::PI;
    let mut back = Vec::new();
    for _ in 0..(120.0 / (1.0 / 60.0)) as usize {
        w.update(&g, RUN, 1.0 / 60.0);
        if back.last() != Some(&w.medium()) {
            back.push(w.medium());
        }
    }
    assert_eq!(
        back,
        vec![Medium::Swimming, Medium::Deep, Medium::Shallow, Medium::Dry]
    );
}

#[test]
fn flying_keeps_above_the_ground_and_landing_snaps_to_it() {
    let g = ground_fn([400.0, 400.0], 2.0, |x, z| {
        30.0 * (x * 0.02).sin() + 20.0 * (z * 0.03).cos()
    });
    let mut w = Walker::spawn(&g, 100.0, 100.0, 0.5);
    w.toggle_fly(&g);
    assert!(w.flying);
    // Dive into the ground at full speed.
    w.pitch = -1.3;
    let fast = WalkInput {
        run: true,
        down: true,
        ..FORWARD
    };
    for _ in 0..600 {
        w.update(&g, fast, 1.0 / 60.0);
        let e = w.eye();
        assert!(e.y >= g.height(e.x, e.z) + FLY_FLOOR_M - 1e-3, "{e}");
    }
    // Climb, then land: the feet go straight to the ground below.
    w.pitch = 0.0;
    run(
        &mut w,
        &g,
        WalkInput {
            up: true,
            ..Default::default()
        },
        2.0,
        1.0 / 60.0,
    );
    assert!(w.feet.y > g.height(w.feet.x, w.feet.z) + 10.0);
    let (x, z) = (w.feet.x, w.feet.z);
    w.toggle_fly(&g);
    assert!(!w.flying);
    assert_eq!((w.feet.x, w.feet.z), (x, z));
    assert!((w.feet.y - g.support(x, z, RADIUS_M)).abs() < 1e-5);
    // The wheel sets the fly speed, within its range.
    w.toggle_fly(&g);
    let s0 = w.fly_speed;
    w.wheel(2.0);
    assert!((w.fly_speed - s0 * FLY_WHEEL_FACTOR.powi(2)).abs() < 1e-3);
    w.wheel(-100.0);
    assert_eq!(w.fly_speed, FLY_SPEED_MIN);
    // Shift flies five times as fast.
    let mut a = Walker::spawn(&g, 100.0, 100.0, 0.0);
    a.toggle_fly(&g);
    a.pitch = 0.4;
    let mut b = a.clone();
    run(&mut a, &g, FORWARD, 0.5, 1.0 / 60.0);
    run(&mut b, &g, RUN, 0.5, 1.0 / 60.0);
    let (da, db) = (a.speed(), b.speed());
    assert!((db / da - FLY_FAST).abs() < 1e-3, "{da} {db}");
}

#[test]
fn the_walk_camera_looks_where_the_walker_looks() {
    let g = ground_fn([100.0, 100.0], 1.0, |_, _| 2.0);
    let mut w = Walker::spawn(&g, 50.0, 50.0, 0.0);
    w.look(std::f32::consts::FRAC_PI_2, 10.0);
    assert!((w.pitch - PITCH_LIMIT).abs() < 1e-6, "pitch is clamped");
    let cam = WalkCamera::of(&w);
    assert!((cam.eye.y - (2.0 + EYE_M)).abs() < 1e-5);
    let f = cam.frame(1.5, SceneBounds::UNKNOWN);
    assert!((f.forward - w.forward()).length() < 1e-5);
    // Compass: +x is east (90°), −z north (0°).
    let east = WalkCamera::new(Vec3::ZERO, 0.0, 0.0);
    assert!((east.compass_deg() - 90.0).abs() < 1e-3);
    let north = WalkCamera::new(Vec3::ZERO, -std::f32::consts::FRAC_PI_2, 0.0);
    assert!(north.compass_deg() < 1e-3 || north.compass_deg() > 359.999);
}
