//! What the foliage rules, the mix and the scatter do. The registry-wide tests in `lib.rs`
//! cover help, synonyms, key settings, seeds and determinism for all three nodes.

use super::layer::{KINDS, Masks, Rules, distance_to, suitability};
use super::*;
use std::sync::Arc;
use tir_core::{CancelToken, CookCtx, Extent, Field, ParamValue, Params, Value};

fn ctx(n: u32, size: f32, cancel: &CancelToken) -> CookCtx<'_> {
    CookCtx {
        w: n,
        h: n,
        extent: Extent::square(size),
        cancel,
        backend: None,
        project_dir: None,
    }
}

fn rules(kind: &str) -> Rules {
    let reg = crate::registry();
    let mut p = reg.schema(FOLIAGE_LAYER).unwrap().default_params();
    for (k, v) in preset_params(kind).unwrap() {
        p.insert(k.into(), v);
    }
    Rules::from_params(&p)
}

fn none() -> Masks<'static> {
    Masks {
        wetness: None,
        deposition: None,
        wear: None,
        snow: None,
        water: None,
        user: None,
    }
}

/// A plane at `base` metres tilted by `deg` towards +x, 64² over 640 m.
fn tilted(base: f32, deg: f32) -> Field {
    let t = deg.to_radians().tan();
    Field::from_fn(64, 64, Extent::square(640.0), |x, _| {
        base + (x as f32 + 0.5) * 10.0 * t
    })
}

fn constant(v: f32) -> Field {
    Field::from_fn(64, 64, Extent::square(640.0), |_, _| v)
}

fn mean(f: &Field) -> f32 {
    f.data.iter().sum::<f32>() / f.data.len() as f32
}

#[test]
fn schema_defaults_are_the_conifer_preset_and_every_kind_fills_every_rule() {
    let reg = crate::registry();
    let s = reg.schema(FOLIAGE_LAYER).unwrap();
    let d = s.default_params();
    for (k, v) in preset_params("conifer").unwrap() {
        assert_eq!(d[k], v, "{k}");
    }
    for kind in KINDS {
        match preset_params(kind) {
            Some(p) => {
                for (k, v) in p {
                    let ps = s.param_schema(k).unwrap();
                    assert_eq!(ps.clamp(v.clone()), v, "{kind}.{k} outside its range");
                }
            }
            None => assert_eq!(kind, "custom"),
        }
    }
    assert!(s.problems().is_empty(), "{:?}", s.problems());
    for t in [FOLIAGE_MIX, FOLIAGE_SCATTER] {
        assert!(reg.schema(t).unwrap().problems().is_empty());
    }
}

#[test]
fn trees_vanish_above_the_treeline_and_thin_below_it() {
    let r = rules("conifer");
    // Flat ground at a range of heights: no aspect, so no treeline shift.
    let at = |h: f32| mean(&suitability(&constant(h), &none(), &r));
    assert!(at(1000.0) > 0.75, "{}", at(1000.0));
    assert!(at(1650.0) < at(1000.0) && at(1650.0) > 0.0);
    assert_eq!(at(1800.0), 0.0);
    assert_eq!(at(2500.0), 0.0);
    // Shrubs (krummholz) still grow just above the trees' treeline.
    assert!(mean(&suitability(&constant(1850.0), &none(), &rules("shrubs"))) > 0.1);
}

/// A Foliage Layer saved before 15 Nov 2026 kept its sun as `sun_dir_deg`, a maths angle (0
/// east, 270 towards −y); it opens as the compass bearing of the same sun (270 is north, 0),
/// grows the same plants, converts once, and a promoted slider follows.
#[test]
fn a_foliage_sun_saved_as_a_maths_angle_opens_as_the_same_bearing() {
    let reg = crate::registry();
    let schema = reg.schema(FOLIAGE_LAYER).unwrap();
    let hill = Field::from_fn(48, 48, Extent::square(480.0), |x, y| {
        1700.0 + 40.0 * ((x as f32 * 0.2).sin() + (y as f32 * 0.15).cos())
    });
    for (old_deg, bearing) in [(270.0, 0.0), (0.0, 90.0), (90.0, 180.0), (200.5, 290.5)] {
        let mut old = Params::new();
        old.insert("sun_dir_deg".into(), ParamValue::Float(old_deg));
        old.insert("sun_pref".into(), ParamValue::Float(0.8));
        let once = schema.migrate_params(&old);
        assert_eq!(schema.migrate_params(&once), once);
        assert_eq!(once["sun_bearing"], ParamValue::Float(bearing));
        assert!(!once.contains_key("sun_dir_deg"));
        let r = Rules::from_params(&schema.normalise_params(&old));
        let mut want = r;
        want.sun_bearing = bearing;
        assert_eq!(
            suitability(&hill, &none(), &r).data,
            suitability(&hill, &none(), &want).data
        );
    }
    // The kinds' sun is the one they always had: 270 as a maths angle, bearing 0.
    assert_eq!(rules("conifer").sun_bearing, 0.0);
    let s = schema.migrate_slider_for("sun_dir_deg").unwrap();
    assert_eq!(
        (s.param, s.range(0.0, 360.0)),
        ("sun_bearing", (0.0, 360.0))
    );
}

#[test]
fn the_treeline_climbs_on_slopes_facing_the_sun() {
    let r = rules("conifer");
    // 20° slopes at 1750 m facing east and west; a sun in the east favours the east face.
    let mut r_east = r;
    r_east.sun_bearing = 90.0;
    let west_facing = suitability(&tilted(1750.0 - 320.0 * 0.364, 20.0), &none(), &r_east);
    let east_facing = suitability(
        &Field::from_fn(64, 64, Extent::square(640.0), |x, _| {
            1750.0 + 320.0 * 0.364 - (x as f32 + 0.5) * 10.0 * 0.364
        }),
        &none(),
        &r_east,
    );
    assert!(east_facing.get(32, 32) > west_facing.get(32, 32) + 0.1);
}

#[test]
fn trees_vanish_on_steep_slopes_and_rocks_prefer_them() {
    let conifer = rules("conifer");
    let rocks = rules("rocks");
    let gentle = tilted(500.0, 10.0);
    let steep = tilted(500.0, 50.0);
    assert!(suitability(&gentle, &none(), &conifer).get(32, 32) > 0.7);
    assert_eq!(suitability(&steep, &none(), &conifer).get(32, 32), 0.0);
    let rock_steep = suitability(&steep, &none(), &rocks).get(32, 32);
    let rock_gentle = suitability(&gentle, &none(), &rocks).get(32, 32);
    assert!(rock_steep > 0.4 && rock_steep > 2.0 * rock_gentle);
}

#[test]
fn rocks_gather_on_worn_ground_and_trees_leave_it() {
    let ground = tilted(500.0, 15.0);
    let worn = constant(1.0);
    let fresh = constant(0.0);
    fn with_wear(w: &Field) -> Masks<'_> {
        Masks {
            wear: Some(w),
            ..none()
        }
    }
    let rocks = rules("rocks");
    let conifer = rules("conifer");
    let on = |m: &Field, r: &Rules| suitability(&ground, &with_wear(m), r).get(32, 32);
    assert!(on(&worn, &rocks) > on(&fresh, &rocks) * 3.0);
    assert_eq!(on(&worn, &conifer), 0.0);
    assert!(on(&fresh, &conifer) > 0.5);
}

#[test]
fn nothing_grows_in_water_or_under_snow() {
    let ground = constant(500.0);
    // A river along x = 300..340 m.
    let water = Field::from_fn(64, 64, Extent::square(640.0), |x, _| {
        if (30..34).contains(&x) { 1.0 } else { 0.0 }
    });
    let snow = Field::from_fn(64, 64, Extent::square(640.0), |x, _| {
        if x < 16 { 1.0 } else { 0.0 }
    });
    for kind in ["conifer", "broadleaf", "shrubs", "grass", "flowers"] {
        let r = rules(kind);
        let m = Masks {
            water: Some(&water),
            snow: Some(&snow),
            ..none()
        };
        let d = suitability(&ground, &m, &r);
        assert_eq!(d.get(32, 10), 0.0, "{kind} in water");
        assert_eq!(d.get(5, 10), 0.0, "{kind} under snow");
        assert!(d.get(50, 10) > 0.2, "{kind} on open ground");
    }
}

#[test]
fn broadleaf_crowds_the_riverbanks() {
    let ground = constant(500.0);
    let water = Field::from_fn(64, 64, Extent::square(640.0), |x, _| {
        if (30..34).contains(&x) { 1.0 } else { 0.0 }
    });
    let m = Masks {
        water: Some(&water),
        ..none()
    };
    let d = suitability(&ground, &m, &rules("broadleaf"));
    // 15 m from the bank against 200 m away.
    let near = d.get(35, 20);
    let far = d.get(54, 20);
    assert!(near > far + 0.2, "near {near} far {far}");
    // Conifers get no riverside boost.
    let c = suitability(&ground, &m, &rules("conifer"));
    assert!(c.get(35, 20) <= c.get(54, 20) + 1e-6);
}

#[test]
fn distance_to_water_is_euclidean_in_metres() {
    let e = Extent::square(100.0);
    let mut m = Field::new(10, 10, e);
    m.set(2, 3, 1.0);
    let d = distance_to(&m).unwrap();
    // Cells are 10 m: (5, 7) is 3 across and 4 up from (2, 3).
    assert!((d[7 * 10 + 5] - 50.0).abs() < 1e-3);
    assert_eq!(d[3 * 10 + 2], 0.0);
    assert!(distance_to(&Field::new(4, 4, e)).is_none());
}

/// A smooth synthetic valley with a river, at any resolution over the same 4 km.
fn valley(n: u32) -> (Field, Field) {
    let e = Extent::square(4000.0);
    let h = Field::from_fn(n, n, e, |x, y| {
        let [wx, wy] = e.world_at(x, y, n, n);
        1200.0 + 0.0004 * (wx - 2000.0).powi(2) + 300.0 * (wy / 900.0).sin()
    });
    let w = Field::from_fn(n, n, e, |x, y| {
        let [wx, _] = e.world_at(x, y, n, n);
        if (wx - 2000.0).abs() < 40.0 { 1.0 } else { 0.0 }
    });
    (h, w)
}

#[test]
fn densities_agree_at_256_and_512() {
    let cancel = CancelToken::new();
    let reg = crate::registry();
    let node = reg.get(FOLIAGE_LAYER).unwrap();
    for kind in ["conifer", "broadleaf", "rocks"] {
        let mut p = reg.schema(FOLIAGE_LAYER).unwrap().default_params();
        for (k, v) in preset_params(kind).unwrap() {
            p.insert(k.into(), v);
        }
        let cook = |n: u32| {
            let (h, w) = valley(n);
            let inputs = vec![
                Some(Value::Height(Arc::new(h))),
                None,
                None,
                None,
                None,
                Some(Value::Mask(Arc::new(w))),
                None,
            ];
            node.cook(&ctx(n, 4000.0, &cancel), &inputs, &p).unwrap()[0]
                .field()
                .unwrap()
                .clone()
        };
        let (lo, hi) = (cook(256), cook(512));
        let mut err = 0.0;
        for y in 0..256 {
            for x in 0..256 {
                let [wx, wy] = lo.extent.world_at(x, y, 256, 256);
                err += (lo.get(x, y) - hi.sample_world(wx, wy)).abs();
            }
        }
        let err = err / (256.0 * 256.0);
        assert!(err < 0.02, "{kind}: mean difference {err}");
    }
}

fn mix(layers: &[Option<Field>], set: &[(&str, f32)]) -> Vec<Field> {
    let cancel = CancelToken::new();
    let reg = crate::registry();
    let mut p = reg.schema(FOLIAGE_MIX).unwrap().default_params();
    for (k, v) in set {
        p.insert((*k).into(), ParamValue::Float(*v));
    }
    let mut inputs: Vec<Option<Value>> = layers
        .iter()
        .map(|l| l.clone().map(|f| Value::Mask(Arc::new(f))))
        .collect();
    inputs.resize(LAYER_SLOTS, None);
    reg.get(FOLIAGE_MIX)
        .unwrap()
        .cook(&ctx(64, 640.0, &cancel), &inputs, &p)
        .unwrap()
        .iter()
        .map(|v| (**v.field().unwrap()).clone())
        .collect()
}

#[test]
fn the_mix_lets_higher_layers_win() {
    let full = constant(1.0);
    let half = constant(0.5);
    let out = mix(
        &[Some(full.clone()), Some(half.clone())],
        &[("shade_2", 0.2)],
    );
    // Layer 1 keeps everything; layer 2 keeps only its shade-tolerant share under full cover.
    assert_eq!(mean(&out[0]), 1.0);
    assert!((mean(&out[1]) - 0.5 * 0.2).abs() < 1e-4);
    // Swap the order: now the half layer is untouched and the full one gives way.
    let out = mix(&[Some(half), Some(full)], &[("shade_2", 0.2)]);
    assert!((mean(&out[0]) - 0.5).abs() < 1e-6);
    assert!((mean(&out[1]) - (1.0 - 0.5 * 0.8)).abs() < 1e-4);
    // A layer that casts no shade (crown 0) leaves the ones below alone; unwired slots are 0.
    let out = mix(
        &[Some(constant(1.0)), Some(constant(0.5))],
        &[("crown_1", 0.0)],
    );
    assert!((mean(&out[1]) - 0.5).abs() < 1e-6);
    assert_eq!(mean(&out[5]), 0.0);
}

#[test]
fn a_crown_shades_around_its_trunk() {
    // One dense patch in layer 1 shades layer 2 a little beyond its own edge.
    let patch = Field::from_fn(64, 64, Extent::square(640.0), |x, _| {
        if x < 32 { 1.0 } else { 0.0 }
    });
    let out = mix(
        &[Some(patch), Some(constant(1.0))],
        &[("crown_1", 20.0), ("shade_2", 0.0)],
    );
    // 10 m past the patch edge is shaded; 200 m past it is not.
    assert!(out[1].get(32, 32) < 0.9);
    assert!(out[1].get(52, 32) > 0.99);
}

#[test]
fn each_layer_tolerates_its_own_share_of_shade() {
    // Under full cover from layer 1, layers 2..6 keep exactly their shade tolerance; rocks
    // (slot 6, default 1) ignore the shade entirely.
    let full = || Some(constant(1.0));
    let out = mix(
        &[full(), full(), full(), full(), full(), full()],
        &[
            ("crown_2", 0.0),
            ("crown_3", 0.0),
            ("shade_2", 0.0),
            ("shade_3", 0.7),
        ],
    );
    assert!(mean(&out[1]).abs() < 1e-4);
    assert!((mean(&out[2]) - 0.7).abs() < 1e-4);
    assert!((mean(&out[5]) - 1.0).abs() < 1e-6);
}

#[test]
fn a_mix_saved_with_one_understory_gives_it_to_every_layer() {
    let s = crate::registry().schema(FOLIAGE_MIX).unwrap().clone();
    let old = Params::from([
        ("understory".into(), ParamValue::Float(0.25)),
        ("crown_1".into(), ParamValue::Float(6.0)),
    ]);
    let p = s.normalise_params(&old);
    for i in 1..=6 {
        assert_eq!(p[&format!("shade_{i}")], ParamValue::Float(0.25));
    }
    assert_eq!(p["crown_1"], ParamValue::Float(6.0));
    assert!(!p.contains_key("understory"));
    // A Mix saved after the change keeps its own shades.
    let new = Params::from([("shade_6".into(), ParamValue::Float(1.0))]);
    assert_eq!(s.normalise_params(&new)["shade_6"], ParamValue::Float(1.0));
    assert_eq!(s.normalise_params(&new)["shade_1"], ParamValue::Float(0.3));
}

#[test]
fn choosing_a_kind_fills_in_its_rules_and_custom_keeps_them() {
    let s = crate::registry().schema(FOLIAGE_LAYER).unwrap().clone();
    let mut p = s.default_params();
    p.insert("treeline_m".into(), ParamValue::Float(2222.0));
    p.insert("name".into(), ParamValue::Text("Oaks".into()));
    p.insert("kind".into(), ParamValue::Enum("broadleaf".into()));
    let after = s.params_after_change("kind", &p).unwrap();
    for (k, v) in preset_params("broadleaf").unwrap() {
        assert_eq!(after[k], v, "{k}");
    }
    assert_eq!(after["name"], ParamValue::Text("Oaks".into()));
    assert_eq!(after["kind"], ParamValue::Enum("broadleaf".into()));
    // Custom, or a change to any other setting, leaves the rules as they are.
    p.insert("kind".into(), ParamValue::Enum("custom".into()));
    assert!(s.params_after_change("kind", &p).is_none());
    assert!(s.params_after_change("treeline_m", &p).is_none());
}

fn settings() -> ScatterSettings {
    ScatterSettings {
        jitter: 0.5,
        scale_min: 0.8,
        scale_max: 1.2,
        clumping: 0.0,
        clump_size_m: 80.0,
        max_instances: 50_000_000,
        seed: 7,
    }
}

fn flat(n: u32, size: f32) -> Field {
    Field::from_fn(n, n, Extent::square(size), |x, y| {
        100.0 + x as f32 + 0.5 * y as f32
    })
}

fn uniform(n: u32, size: f32, d: f32) -> Field {
    Field::from_fn(n, n, Extent::square(size), |_, _| d)
}

fn bytes(list: &[FoliageInstance]) -> Vec<u32> {
    list.iter()
        .flat_map(|i| {
            [
                i.x_m.to_bits(),
                i.y_m.to_bits(),
                i.z_m.to_bits(),
                i.yaw_deg.to_bits(),
                i.scale.to_bits(),
                i.layer,
            ]
        })
        .collect()
}

#[test]
fn scatter_is_byte_identical_twice_and_follows_the_seed() {
    let (h, d) = (flat(64, 1000.0), uniform(64, 1000.0, 0.6));
    let layer = ScatterLayer {
        density: &d,
        spacing_m: 5.0,
        clearance_m: 3.0,
    };
    let mut s = settings();
    s.clumping = 0.5;
    let run = |s: &ScatterSettings| {
        scatter(
            &h,
            &[Some(layer), None, Some(layer)],
            h.extent,
            s,
            &CancelToken::new(),
        )
        .unwrap()
    };
    let a = run(&s);
    assert!(!a.is_empty());
    assert_eq!(bytes(&a), bytes(&run(&s)));
    s.seed = 8;
    assert_ne!(bytes(&a), bytes(&run(&s)));
    for i in &a {
        assert!((0.0..360.0).contains(&i.yaw_deg));
        assert!((0.8..=1.2).contains(&i.scale));
        assert!(i.layer == 0 || i.layer == 2);
        assert!((i.z_m - h.sample_world(i.x_m, i.y_m)).abs() < 1e-3);
    }
}

#[test]
fn instance_count_follows_density() {
    let size = 2000.0;
    let h = flat(32, size);
    for d in [0.1f32, 0.5, 0.9] {
        let dens = uniform(32, size, d);
        let layer = ScatterLayer {
            density: &dens,
            spacing_m: 4.0,
            clearance_m: 0.0,
        };
        let n = scatter(
            &h,
            &[Some(layer)],
            h.extent,
            &settings(),
            &CancelToken::new(),
        )
        .unwrap()
        .len() as f32;
        // Cell = spacing / (1 - jitter) = 8 m: (2000 / 8)² candidates.
        let expect = d * (size / 8.0).powi(2);
        assert!(
            (n - expect).abs() / expect < 0.03,
            "density {d}: {n} against {expect}"
        );
    }
}

#[test]
fn spacing_and_clearance_are_honoured() {
    let size = 400.0;
    let h = flat(32, size);
    let full = uniform(32, size, 1.0);
    let trees = ScatterLayer {
        density: &full,
        spacing_m: 6.0,
        clearance_m: 4.0,
    };
    let grass = ScatterLayer {
        density: &full,
        spacing_m: 1.5,
        clearance_m: 0.0,
    };
    let list = scatter(
        &h,
        &[Some(trees), Some(grass)],
        h.extent,
        &settings(),
        &CancelToken::new(),
    )
    .unwrap();
    let of = |l: u32| -> Vec<(f32, f32)> {
        list.iter()
            .filter(|i| i.layer == l)
            .map(|i| (i.x_m, i.y_m))
            .collect()
    };
    let (t, g) = (of(0), of(1));
    assert!(!t.is_empty() && !g.is_empty());
    let d2 = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2);
    for (k, a) in t.iter().enumerate() {
        for b in &t[k + 1..] {
            assert!(d2(*a, *b) >= 36.0 - 1e-3, "two trees closer than 6 m");
        }
    }
    let mut min_g = f32::MAX;
    for a in &g {
        for b in &t {
            assert!(d2(*a, *b) >= 16.0, "grass inside a tree's clearance");
        }
        min_g = min_g.min(t.iter().map(|b| d2(*a, *b)).fold(f32::MAX, f32::min));
    }
    // The clearance is a ring, not a wide gap: grass grows right up to it.
    assert!(min_g < 25.0);
}

#[test]
fn tiles_place_exactly_what_the_whole_map_places() {
    let size = 1200.0;
    let h = flat(48, size);
    let a = Field::from_fn(48, 48, Extent::square(size), |x, _| x as f32 / 47.0);
    let b = Field::from_fn(48, 48, Extent::square(size), |_, y| y as f32 / 47.0);
    let layers = [
        Some(ScatterLayer {
            density: &a,
            spacing_m: 5.0,
            clearance_m: 6.0,
        }),
        Some(ScatterLayer {
            density: &b,
            spacing_m: 2.0,
            clearance_m: 1.0,
        }),
        Some(ScatterLayer {
            density: &b,
            spacing_m: 1.0,
            clearance_m: 0.0,
        }),
    ];
    let mut s = settings();
    s.clumping = 0.6;
    let whole = scatter(&h, &layers, h.extent, &s, &CancelToken::new()).unwrap();
    let mut tiled = Vec::new();
    for ty in 0..3 {
        for tx in 0..3 {
            let tile = Extent {
                origin_m: [tx as f32 * 400.0, ty as f32 * 400.0],
                size_m: [400.0, 400.0],
            };
            tiled.extend(scatter(&h, &layers, tile, &s, &CancelToken::new()).unwrap());
        }
    }
    let key = |i: &FoliageInstance| (i.layer, i.x_m.to_bits(), i.y_m.to_bits());
    let mut w: Vec<_> = whole.iter().map(key).collect();
    let mut t: Vec<_> = tiled.iter().map(key).collect();
    w.sort();
    t.sort();
    assert_eq!(w.len(), t.len());
    assert!(w == t, "tiles disagree with the whole map");
}

#[test]
fn scatter_statistics_hold_across_resolutions() {
    let cancel = CancelToken::new();
    let reg = crate::registry();
    let p = reg.schema(FOLIAGE_SCATTER).unwrap().default_params();
    let run = |n: u32| {
        let (h, _) = valley(n);
        let e = h.extent;
        let d1 = Field::from_fn(n, n, e, |x, y| {
            let [wx, wy] = e.world_at(x, y, n, n);
            (0.5 + 0.5 * (wx / 600.0).sin() * (wy / 700.0).cos()).clamp(0.0, 1.0)
        });
        let d2 = Field::from_fn(n, n, e, |x, _| x as f32 / (n - 1) as f32);
        let mut c = vec![0usize; 2];
        for i in scatter_from_params(&h, &[Some(&d1), Some(&d2)], &p, e, &cancel).unwrap() {
            c[i.layer as usize] += 1;
        }
        c
    };
    let (lo, hi) = (run(256), run(512));
    for k in 0..2 {
        let rel = (lo[k] as f32 - hi[k] as f32).abs() / hi[k] as f32;
        assert!(rel < 0.01, "layer {k}: {} vs {}", lo[k], hi[k]);
    }
}

#[test]
fn the_ceiling_caps_and_thins_every_layer() {
    let size = 1000.0;
    let h = flat(32, size);
    let full = uniform(32, size, 1.0);
    let l = ScatterLayer {
        density: &full,
        spacing_m: 2.0,
        clearance_m: 0.0,
    };
    let mut s = settings();
    s.max_instances = 5000;
    let list = scatter(&h, &[Some(l), Some(l)], h.extent, &s, &CancelToken::new()).unwrap();
    assert!(list.len() <= 5000 && list.len() > 4000, "{}", list.len());
    let first = list.iter().filter(|i| i.layer == 0).count();
    assert!(first > 2000 && first < 3000, "layer 1 has {first}");
}

#[test]
fn the_scatter_node_previews_what_it_placed() {
    let cancel = CancelToken::new();
    let reg = crate::registry();
    let mut p: Params = reg.schema(FOLIAGE_SCATTER).unwrap().default_params();
    p.insert("clumping".into(), ParamValue::Float(0.0));
    let n = 32;
    let mut inputs = vec![
        Some(Value::Height(Arc::new(flat(n, 640.0)))),
        Some(Value::Mask(Arc::new(uniform(n, 640.0, 0.5)))),
    ];
    inputs.resize(LAYER_SLOTS + 1, None);
    let out = reg
        .get(FOLIAGE_SCATTER)
        .unwrap()
        .cook(&ctx(n, 640.0, &cancel), &inputs, &p)
        .unwrap();
    let f = out[0].field().unwrap();
    // 20 m pixels hold about 11 cells of 6 m each: the preview reads back the 0.5 density.
    assert!((mean(f) - 0.5).abs() < 0.05, "{}", mean(f));
}
