use super::*;
use tir_core::{Extent, Falloff, SculptList};

/// 8 km at 20 m cells; a cell centre sits on (4010, 4010).
const N: u32 = 400;
const MAP: Extent = Extent::square(8000.0);
const C: [f32; 2] = [4010.0, 4010.0];

fn stroke(tool: SculptTool, points: &[[f32; 2]]) -> SculptStroke {
    SculptStroke {
        points: points.to_vec(),
        ..SculptStroke::new(tool)
    }
}

/// Rolling ground, so every tool has something to change.
fn rolling() -> Field {
    Field::from_fn(N, N, MAP, |x, y| {
        300.0 + 40.0 * (x as f32 * 0.07).sin() + 25.0 * (y as f32 * 0.05).cos() + 0.3 * x as f32
    })
}

fn flat(z: f32) -> Field {
    Field::from_fn(N, N, MAP, |_, _| z)
}

fn cell_of(p: [f32; 2]) -> (u32, u32) {
    let cell = MAP.size_m[0] / N as f32;
    ((p[0] / cell) as u32, (p[1] / cell) as u32)
}

fn at(f: &Field, p: [f32; 2]) -> f32 {
    let (x, y) = cell_of(p);
    f.get(x, y)
}

fn run(ground: &Field, strokes: &[SculptStroke]) -> Field {
    sculpt_over(ground.clone(), strokes, &CancelToken::new()).unwrap()
}

/// Distance from `p` to the polyline `pts`.
fn to_line(p: [f32; 2], pts: &[[f32; 2]]) -> f32 {
    let seg = |a: [f32; 2], b: [f32; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
    };
    let mut d = seg(pts[0], pts[0]);
    for w in pts.windows(2) {
        d = d.min(seg(w[0], w[1]));
    }
    d
}

#[test]
fn each_tool_changes_the_centre_and_nothing_beyond_the_radius() {
    let ground = rolling();
    let line = [[3500.0, 3700.0], [C[0], C[1]], [4600.0, 4300.0]];
    let h0 = at(&ground, C);
    for tool in SculptTool::ALL {
        let mut s = stroke(tool, &line);
        s.radius_m = 300.0;
        s.amount_m = 50.0;
        s.strength = 1.0;
        s.level_m = 123.0;
        let f = run(&ground, std::slice::from_ref(&s));
        let h = at(&f, C);
        match tool {
            SculptTool::Raise => assert!((h - (h0 + 50.0)).abs() < 1e-3, "{h} vs {h0}"),
            SculptTool::Lower => assert!((h - (h0 - 50.0)).abs() < 1e-3, "{h} vs {h0}"),
            SculptTool::Flatten => assert_eq!(h, 123.0),
            SculptTool::Smooth | SculptTool::Push => {
                assert!(
                    (h - h0).abs() > 0.2,
                    "{tool:?} left the centre at {h} ({h0})"
                )
            }
        }
        // Push carries ground up to a radius along the drag, so it reads that far, but every
        // tool only changes cells within its radius of the line.
        for y in 0..N {
            for x in 0..N {
                let p = MAP.world_at(x, y, N, N);
                if to_line(p, &line) > s.radius_m {
                    assert_eq!(
                        f.get(x, y).to_bits(),
                        ground.get(x, y).to_bits(),
                        "{tool:?} changed ({x}, {y})"
                    );
                }
            }
        }
    }
}

#[test]
fn raise_and_lower_ignore_strength_and_the_others_scale_with_it() {
    let ground = flat(100.0);
    let dab = |tool: SculptTool, strength: f32| {
        let mut s = stroke(tool, &[C]);
        s.strength = strength;
        s.level_m = 0.0;
        at(&run(&ground, &[s]), C)
    };
    assert_eq!(dab(SculptTool::Raise, 0.1), dab(SculptTool::Raise, 1.0));
    assert_eq!(dab(SculptTool::Lower, 0.0), 100.0 - DEFAULT_AMOUNT);
    assert_eq!(dab(SculptTool::Flatten, 0.0), 100.0);
    assert!((dab(SculptTool::Flatten, 0.5) - 50.0).abs() < 1e-3);
    assert_eq!(dab(SculptTool::Flatten, 1.0), 0.0);
}

const DEFAULT_AMOUNT: f32 = tir_core::sculpt::DEFAULT_AMOUNT_M;

#[test]
fn flatten_reaches_its_level_at_strength_one() {
    let ground = rolling();
    let mut s = stroke(SculptTool::Flatten, &[[3000.0, 4010.0], [5000.0, 4010.0]]);
    s.strength = 1.0;
    s.hardness = 0.5;
    s.radius_m = 400.0;
    s.level_m = 250.0;
    let f = run(&ground, &[s]);
    // Within the solid half of the brush the ground is exactly at the level.
    for x in (3000..=5000).step_by(100) {
        for dy in [-180.0, 0.0, 180.0] {
            assert_eq!(at(&f, [x as f32 + 10.0, 4010.0 + dy]), 250.0, "{x}, {dy}");
        }
    }
}

#[test]
fn smooth_lowers_a_spike_and_leaves_flat_ground_flat() {
    let mut ground = flat(50.0);
    let (cx, cy) = cell_of(C);
    ground.set(cx, cy, 250.0);
    let mut s = stroke(SculptTool::Smooth, &[C]);
    s.strength = 1.0;
    let f = run(&ground, &[s]);
    let spike = at(&f, C);
    assert!(spike < 60.0, "the spike is still {spike} m");
    assert!(spike > 50.0, "{spike}");
    // Away from the spike flat ground stays flat (within a quantum of the blur).
    let away = at(&f, [C[0] + 150.0, C[1]]);
    assert!((away - 50.0).abs() < 1e-3, "{away}");
}

#[test]
fn coverage_does_not_depend_on_how_densely_the_stroke_was_recorded() {
    let ground = rolling();
    let (a, b) = ([3200.0, 3600.0], [4800.0, 4400.0]);
    let dense: Vec<[f32; 2]> = (0..=40)
        .map(|i| {
            let t = i as f32 / 40.0;
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        })
        .collect();
    for tool in SculptTool::ALL {
        let mut sparse = stroke(tool, &[a, b]);
        sparse.strength = 0.8;
        sparse.radius_m = 250.0;
        let close = SculptStroke {
            points: dense.clone(),
            ..sparse.clone()
        };
        let (f, g) = (run(&ground, &[sparse]), run(&ground, &[close]));
        let worst = f
            .data
            .iter()
            .zip(&g.data)
            .map(|(p, q)| (p - q).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 0.05, "{tool:?}: {worst} m apart");
        assert_ne!(f.data, ground.data, "{tool:?} did something");
    }
}

#[test]
fn resampling_follows_the_line_at_an_even_step() {
    let q = resample(&[[0.0, 0.0], [10.0, 0.0], [10.0, 25.0]], 10.0);
    assert_eq!(
        q,
        vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [10.0, 20.0],
            [10.0, 25.0]
        ]
    );
    // More points along the same line give the same samples.
    let more = resample(
        &[
            [0.0, 0.0],
            [3.0, 0.0],
            [10.0, 0.0],
            [10.0, 7.0],
            [10.0, 25.0],
        ],
        10.0,
    );
    assert_eq!(more, q);
    assert_eq!(resample(&[[5.0, 5.0]], 10.0), vec![[5.0, 5.0]]);
    assert_eq!(resample(&[[0.0, 0.0], [20.0, 0.0]], 10.0).len(), 3);
}

#[test]
fn push_carries_a_bump_along_the_drag_but_never_further_than_a_radius() {
    // A round bump 100 m high on flat ground; Push it 1500 m east from its top.
    let start = [3010.0, 4010.0];
    let ground = Field::from_fn(N, N, MAP, |x, y| {
        let p = MAP.world_at(x, y, N, N);
        let d2 = (p[0] - start[0]).powi(2) + (p[1] - start[1]).powi(2);
        100.0 * (-d2 / (2.0 * 80.0 * 80.0)).exp()
    });
    let peak_x = |f: &Field| {
        let (_, row) = cell_of(start);
        (0..N)
            .max_by(|&a, &b| f.get(a, row).total_cmp(&f.get(b, row)))
            .map(|x| MAP.world_at(x, row, N, N)[0])
            .unwrap()
    };
    assert_eq!(peak_x(&ground), start[0]);
    for strength in [0.3, 1.0] {
        let mut s = stroke(SculptTool::Push, &[start, [4510.0, 4010.0]]);
        s.radius_m = 300.0;
        s.strength = strength;
        let f = run(&ground, &[s]);
        let moved = peak_x(&f) - start[0];
        assert!(moved >= 40.0, "strength {strength}: moved {moved} m");
        assert!(
            moved <= 300.0 + 20.0,
            "strength {strength}: moved {moved} m"
        );
        // It went east, along the drag, and kept roughly its height.
        let top = f.min_max().1;
        assert!(top > 80.0 && top <= 100.0 + 1e-3, "{top}");
    }
    // A Push dab (no drag) moves nothing.
    let dab = stroke(SculptTool::Push, &[start]);
    assert_eq!(run(&ground, &[dab]).data, ground.data);
}

#[test]
fn clipped_resampling_keeps_exactly_the_samples_inside() {
    let line = [
        [-500.0, 30.0],
        [2600.0, 1900.0],
        [700.0, 3300.0],
        [9000.0, 40.0],
    ];
    let all = resample_within(&line, 37.5, None);
    let rect = [0.0, 0.0, 2000.0, 2000.0];
    let inside = |p: [f32; 2]| p[0] >= 0.0 && p[0] <= 2000.0 && p[1] >= 0.0 && p[1] <= 2000.0;
    let want: Vec<_> = all.iter().copied().filter(|(_, p)| inside(*p)).collect();
    assert!(want.len() > 20 && want.len() < all.len());
    assert_eq!(resample_within(&line, 37.5, Some(rect)), want);
}

#[test]
fn a_push_across_a_continent_cooks_only_what_reaches_the_map() {
    // A drag 4000 km long at the smallest brush crosses the map once: it must not walk (or
    // bucket) a million steps off the map, and on the map it pushes as a short drag does.
    let mut long = stroke(SculptTool::Push, &[[-2.0e6, 4010.0], [2.0e6, 4010.0]]);
    long.radius_m = 5.0;
    let started = std::time::Instant::now();
    let f = run(&rolling(), &[long]);
    assert!(started.elapsed().as_secs_f32() < 10.0);
    assert_ne!(f.data, rolling().data);
}

/// Strokes on and over the edges of the tile used below, every tool.
fn tile_strokes() -> Vec<SculptStroke> {
    let mut v = vec![];
    for (i, tool) in SculptTool::ALL.into_iter().enumerate() {
        let o = 150.0 * i as f32;
        let mut s = stroke(
            tool,
            &[
                [900.0 + o, 1400.0 + o],
                [1300.0 + o, 1700.0],
                [2100.0, 2000.0 + o],
            ],
        );
        s.radius_m = 160.0 + 40.0 * i as f32;
        s.strength = 0.7;
        s.amount_m = 30.0;
        s.level_m = 200.0;
        s.falloff = Falloff::ALL[i % 3];
        v.push(s);
    }
    // A second Smooth and Push over the first ones, so their reaches add up.
    let mut smooth = stroke(SculptTool::Smooth, &[[1000.0, 1600.0], [1500.0, 1550.0]]);
    smooth.radius_m = 300.0;
    let mut push = stroke(SculptTool::Push, &[[1100.0, 1500.0], [1400.0, 1650.0]]);
    push.radius_m = 250.0;
    push.strength = 1.0;
    v.extend([smooth, push]);
    v
}

#[test]
fn a_tile_cooked_with_its_halo_matches_the_whole_map_exactly() {
    // 8 m cells. The tile is cells 384..640 each way (3072..5120 m), cooked inside a 512-cell
    // field round it (a power of two, so cell centres are the same exact numbers as the whole
    // map's).
    let (n, e) = (1024u32, Extent::square(8192.0));
    let cell = 8.0;
    let ground_at = |x: u32, y: u32| (x as f32 * 0.37).sin() * 30.0 + y as f32 * 0.9;
    let strokes: Vec<SculptStroke> = tile_strokes()
        .into_iter()
        .map(|mut s| {
            for p in &mut s.points {
                *p = [p[0] + 2048.0, p[1] + 2048.0];
            }
            s
        })
        .collect();
    let whole = sculpt_over(
        Field::from_fn(n, n, e, ground_at),
        &strokes,
        &CancelToken::new(),
    )
    .unwrap();
    assert_ne!(whole, Field::from_fn(n, n, e, ground_at));
    let (t0, tn) = (384u32, 256u32);
    let rect = [3072.0, 3072.0, 5120.0, 5120.0];
    let halo = halo_m(&strokes, rect, cell);
    assert!(
        halo > 300.0,
        "the strokes over the tile need a halo: {halo}"
    );
    assert!(halo <= 128.0 * cell, "{halo}");
    let cook_tile = |g: u32| {
        let (x0, w) = (t0 - g, tn + 2 * g);
        let ext = Extent {
            origin_m: [x0 as f32 * cell, x0 as f32 * cell],
            size_m: [w as f32 * cell, w as f32 * cell],
        };
        let part = Field::from_fn(w, w, ext, |x, y| ground_at(x + x0, y + x0));
        (
            sculpt_over(part, &strokes, &CancelToken::new()).unwrap(),
            x0,
        )
    };
    // The tile cooked with the halo `halo_m` asks for (in whole cells) matches the whole map.
    let (part, x0) = cook_tile((halo / cell).ceil() as u32);
    for y in t0..t0 + tn {
        for x in t0..t0 + tn {
            assert_eq!(
                part.get(x - x0, y - x0).to_bits(),
                whole.get(x, y).to_bits(),
                "({x}, {y})"
            );
        }
    }
    // Without the halo the edge of the tile differs.
    let (bare, x0) = cook_tile(0);
    let differs = (t0..t0 + tn)
        .flat_map(|y| (t0..t0 + tn).map(move |x| (x, y)))
        .any(|(x, y)| bare.get(x - x0, y - x0) != whole.get(x, y));
    assert!(differs);
}

#[test]
fn the_halo_counts_only_strokes_that_reach_the_tile() {
    let rect = [0.0, 0.0, 1000.0, 1000.0];
    let mut smooth = stroke(SculptTool::Smooth, &[[500.0, 500.0]]);
    smooth.radius_m = 200.0;
    let mut push = stroke(SculptTool::Push, &[[500.0, 500.0], [600.0, 500.0]]);
    push.radius_m = 200.0;
    let raise = stroke(SculptTool::Raise, &[[500.0, 500.0]]);
    let far = SculptStroke {
        points: vec![[9000.0, 9000.0]],
        ..push.clone()
    };
    assert_eq!(
        halo_m(std::slice::from_ref(&raise), rect, 10.0),
        0.0,
        "Raise reads only its own cell"
    );
    let one = halo_m(std::slice::from_ref(&smooth), rect, 10.0);
    assert!(one > 0.0);
    assert_eq!(halo_m(&[smooth.clone(), far], rect, 10.0), one);
    let both = halo_m(&[smooth, push.clone()], rect, 10.0);
    assert_eq!(both, one + stroke_reach_m(&push, 10.0));
}

#[test]
fn the_node_is_deterministic_at_any_thread_count_and_passes_its_input_through_when_empty() {
    let cancel = CancelToken::new();
    let ctx = CookCtx {
        w: 256,
        h: 256,
        extent: MAP,
        cancel: &cancel,
        backend: None,
        project_dir: None,
    };
    let ground = Field::from_fn(256, 256, MAP, |x, y| (x * 3 + y * 2) as f32 * 0.5);
    let input = [Some(height(ground.clone()))];
    let strokes = SculptList::new(
        tile_strokes()
            .into_iter()
            .map(|s| {
                let mut s = s;
                for p in &mut s.points {
                    *p = [p[0] * 1.5 + 1000.0, p[1] * 1.5 + 500.0];
                }
                s
            })
            .collect(),
    );
    let cook = |list: &SculptList| {
        let p = Params::from([(SCULPT_PARAM.into(), ParamValue::Sculpt(list.clone()))]);
        let v = SculptNode.cook(&ctx, &input, &p).unwrap();
        v[0].field()
            .unwrap()
            .data
            .iter()
            .map(|x| x.to_bits())
            .collect::<Vec<u32>>()
    };
    let a = cook(&strokes);
    assert_eq!(a, cook(&strokes));
    let one = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap()
        .install(|| sculpt_over(ground.clone(), &strokes.0, &cancel).unwrap());
    assert_eq!(a, one.data.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
    assert_ne!(
        a,
        ground.data.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
    );
    // No strokes: the input, unchanged to the bit.
    assert_eq!(
        cook(&SculptList::default()),
        ground.data.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
    );
    // Nothing wired in is an error that names the input.
    let err = SculptNode
        .cook(&ctx, &[None], &SculptNode.schema().default_params())
        .unwrap_err();
    assert!(err.to_string().contains("height"), "{err}");
}

/// One 2048² cook with 50 strokes (ten of each tool, 200 m brush, about 1.5 km long), in an
/// optimised build: `cargo test --release -p tir-nodes sculpt_cost -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run alone with --release --ignored"]
fn sculpt_cost_of_fifty_strokes_at_2048() {
    let (n, e) = (2048u32, Extent::square(8192.0));
    let ground = Field::from_fn(n, n, e, |x, y| {
        (x as f32 * 0.01).sin() * 200.0 + y as f32 * 0.1
    });
    let strokes: Vec<SculptStroke> = (0..50)
        .map(|i| {
            let tool = SculptTool::ALL[i % 5];
            let (ox, oy) = (500.0 + 140.0 * i as f32, 1000.0 + 120.0 * i as f32);
            let pts: Vec<[f32; 2]> = (0..40)
                .map(|k| {
                    let t = k as f32 * 38.0;
                    [ox + t, oy + (t * 0.004).sin() * 300.0]
                })
                .collect();
            let mut s = stroke(tool, &pts);
            s.strength = 0.6;
            s
        })
        .collect();
    let best = (0..3)
        .map(|_| {
            let t0 = std::time::Instant::now();
            let f = sculpt_over(ground.clone(), &strokes, &CancelToken::new()).unwrap();
            std::hint::black_box(f);
            t0.elapsed().as_secs_f64() * 1e3
        })
        .fold(f64::INFINITY, f64::min);
    let t0 = std::time::Instant::now();
    std::hint::black_box(ground.clone());
    let copy = t0.elapsed().as_secs_f64() * 1e3;
    eprintln!(
        "sculpt: 50 strokes at 2048²: {best:.1} ms (best of 3; copying the input {copy:.1} ms)"
    );
}
