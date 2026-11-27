//! The Tír node library. Every node here has a schema, a CPU reference implementation and a
//! unit test; the ★ beginner nodes also dispatch to WGSL kernels through `tir-hal` when a GPU
//! backend is available.

pub mod colour;
pub mod combine;
pub mod crags;
pub mod craters;
pub mod dem;
pub mod direction;
pub mod fans;
pub mod fine_relief;
pub mod foliage;
pub mod geology;
pub mod glacial;
pub mod gpu;
pub mod icecap;
pub mod image_in;
pub mod landforms;
pub mod masks;
pub mod modify;
pub mod noise;
pub mod noise_nodes;
pub mod output;
pub mod paint;
pub mod path;
#[cfg(test)]
mod relief_metrics;
pub mod sculpt;
pub mod shapes;
pub mod shapes_node;
pub mod simulate;
pub mod solid;
pub mod thaw_lakes;
pub mod unreal;
pub mod util;

use std::sync::Arc;
use tir_core::Registry;

/// Build a registry with every node in the library.
pub fn registry() -> Registry {
    let mut r = Registry::new();
    shapes::register(&mut r);
    shapes_node::register(&mut r);
    craters::register(&mut r);
    noise_nodes::register(&mut r);
    combine::register(&mut r);
    modify::register(&mut r);
    geology::register(&mut r);
    unreal::register(&mut r);
    dem::register(&mut r);
    masks::register(&mut r);
    paint::register(&mut r);
    sculpt::register(&mut r);
    path::register(&mut r);
    colour::register(&mut r);
    simulate::register(&mut r);
    output::register(&mut r);
    // Phase 1c-B structural nodes.
    glacial::register(&mut r);
    icecap::register(&mut r);
    // Layered erosion (Phase 1c): Uplift, Landscape Erosion, Surface Erosion.
    simulate::landscape::register(&mut r);
    // Phase 5 foliage: Foliage Layer, Foliage Mix, Foliage Scatter.
    foliage::register(&mut r);
    // Landforms erosion does not make on its own: Tower Karst, Hoodoos.
    landforms::register(&mut r);
    // Rock detail on steep ground: gullies, ledges, crags and talus.
    crags::register(&mut r);
    // Lakes of a frozen plain: thermokarst basins, many ponds and few big lakes.
    thaw_lakes::register(&mut r);
    // Gravel fans at the foot of mountain fronts in dry basins.
    fans::register(&mut r);
    // Detail below the erosion solve's scale: hillside gullies and rubble.
    fine_relief::register(&mut r);
    r
}

pub fn shared_registry() -> Arc<Registry> {
    Arc::new(registry())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, CookCtx, DataKind, Extent, Field, Value};

    /// Nodes that cook only from a file or an Unreal pull.
    const FILE_NODES: [&str; 3] = ["image_in", "dem_in", "unreal_landscape_in"];

    fn gradient_input(kind: DataKind, w: u32, h: u32, extent: Extent) -> Value {
        let f = Arc::new(Field::from_fn(w, h, extent, |x, y| {
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            match kind {
                DataKind::Height => 200.0 * (fx * 6.0).sin() * (fy * 4.0).cos() + 100.0 * fx,
                _ => (fx + fy) * 0.5,
            }
        }));
        match kind {
            DataKind::Height => Value::Height(f),
            DataKind::Mask => Value::Mask(f),
            DataKind::Colour => Value::Colour(Arc::new(tir_core::ColourField::from_fn(
                w,
                h,
                extent,
                |x, _| [x as f32 / w as f32, 0.5, 0.2, 1.0],
            ))),
            // A direction that turns across the map and fades towards one side.
            DataKind::Direction => {
                let mut d = tir_core::DirectionField::new(w, h, extent);
                for y in 0..h {
                    for x in 0..w {
                        let a = 3.0 * x as f32 / w as f32;
                        let [ax, ay] = tir_core::axis(a.cos(), a.sin());
                        d.data[(y * w + x) as usize] = [ax, ay, y as f32 / h as f32];
                    }
                }
                Value::Direction(Arc::new(d))
            }
        }
    }

    /// Every node cooks with default params on synthetic inputs, returns the declared outputs
    /// with the declared kinds and resolution, and produces only finite values. Run twice to
    /// check byte-identical determinism.
    #[test]
    fn every_node_cooks_deterministically() {
        let reg = registry();
        assert!(reg.len() >= 28, "expected ≥28 nodes, found {}", reg.len());
        let (w, h) = (48, 40);
        let extent = Extent::square(2000.0);
        let cancel = CancelToken::new();
        for schema in reg.schemas() {
            // These read a file or an Unreal pull and ask for one when none is chosen; each
            // has its own test with a file.
            if FILE_NODES.contains(&schema.type_id.as_str()) {
                continue;
            }
            let imp = reg.get(&schema.type_id).unwrap();
            let inputs: Vec<Option<Value>> = schema
                .inputs
                .iter()
                .map(|p| Some(gradient_input(p.kind, w, h, extent)))
                .collect();
            let params = schema.default_params();
            let ctx = CookCtx {
                w,
                h,
                extent,
                cancel: &cancel,
                backend: None,
                project_dir: None,
            };
            let a = imp
                .cook(&ctx, &inputs, &params)
                .unwrap_or_else(|e| panic!("{} failed: {e}", schema.type_id));
            let b = imp.cook(&ctx, &inputs, &params).unwrap();
            assert_eq!(
                a.len(),
                schema.outputs.len(),
                "{}: output count",
                schema.type_id
            );
            for (i, (v, pin)) in a.iter().zip(&schema.outputs).enumerate() {
                assert_eq!(v.kind(), pin.kind, "{}: output {i} kind", schema.type_id);
                assert_eq!(
                    v.resolution(),
                    (w, h),
                    "{}: output {i} resolution",
                    schema.type_id
                );
                match v {
                    Value::Height(f) | Value::Mask(f) => {
                        assert!(
                            f.data.iter().all(|x| x.is_finite()),
                            "{}: non-finite output",
                            schema.type_id
                        );
                        if matches!(v, Value::Mask(_)) {
                            assert!(
                                f.data.iter().all(|x| (0.0..=1.0).contains(x)),
                                "{}: mask out of range",
                                schema.type_id
                            );
                        }
                        assert_eq!(
                            f.data,
                            b[i].field().unwrap().data,
                            "{}: not deterministic",
                            schema.type_id
                        );
                    }
                    Value::Colour(c) => {
                        assert!(
                            c.data.iter().flatten().all(|x| x.is_finite()),
                            "{}: non-finite colour",
                            schema.type_id
                        );
                    }
                    Value::Direction(d) => {
                        for &[x, y, s] in &d.data {
                            assert!(
                                ((x * x + y * y).sqrt() - 1.0).abs() < 1e-4 && x >= 0.0,
                                "{}: not a unit axis",
                                schema.type_id
                            );
                            assert!((0.0..=1.0).contains(&s), "{}: strength", schema.type_id);
                        }
                        assert_eq!(
                            d.data,
                            b[i].direction().unwrap().data,
                            "{}: not deterministic",
                            schema.type_id
                        );
                    }
                }
            }
            // Every parameter has help text and a label; every node has help and a family.
            assert!(!schema.help.is_empty(), "{}: no help", schema.type_id);
            assert!(
                !schema.synonyms.is_empty(),
                "{}: no synonyms",
                schema.type_id
            );
            for p in &schema.params {
                assert!(
                    !p.label.is_empty() && !p.help.is_empty(),
                    "{}.{}: label/help missing",
                    schema.type_id,
                    p.name
                );
            }
        }
    }

    /// The file nodes skipped by the cook test above still have help, synonyms and labelled
    /// settings, and cook with a clear message (not a silent flat field) when nothing is chosen.
    #[test]
    fn file_nodes_are_documented_and_ask_for_their_file() {
        let reg = registry();
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 8,
            h: 8,
            extent: Extent::square(800.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        for ty in ["image_in", "dem_in"] {
            let s = reg.schema(ty).unwrap();
            assert!(!s.help.is_empty() && !s.synonyms.is_empty(), "{ty}");
            assert!(
                s.params
                    .iter()
                    .all(|p| !p.label.is_empty() && !p.help.is_empty())
            );
            let err = reg
                .get(ty)
                .unwrap()
                .cook(&ctx, &[], &s.default_params())
                .unwrap_err();
            assert!(err.to_string().contains("choose"), "{ty}: {err}");
        }
    }

    /// Every node with settings marks one to three of them as key (the ones a student changes
    /// first, shown above "More settings"); a node with no settings has none to mark.
    #[test]
    fn every_node_has_one_to_three_key_settings() {
        for s in registry().schemas() {
            let keys = s.key_params().count();
            if s.params.is_empty() {
                assert_eq!(keys, 0, "{}", s.type_id);
            } else {
                assert!(
                    (1..=3).contains(&keys),
                    "{}: {keys} key settings",
                    s.type_id
                );
            }
        }
    }

    /// Every node that draws random numbers has a seed of the Seed kind (the New seed button,
    /// Edit > New seeds for everything): another seed changes the result, and the same seed
    /// gives the same result again.
    #[test]
    fn every_seed_changes_the_pattern_and_is_deterministic() {
        use tir_core::{ParamKind, ParamValue};
        let reg = registry();
        let (w, h) = (96, 80);
        let extent = Extent::square(4000.0);
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w,
            h,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let bits = |v: &[Value]| -> Vec<Vec<u32>> {
            v.iter()
                .map(|v| match v {
                    Value::Height(f) | Value::Mask(f) => {
                        f.data.iter().map(|x| x.to_bits()).collect()
                    }
                    Value::Colour(c) => c.data.iter().flatten().map(|x| x.to_bits()).collect(),
                    Value::Direction(d) => d.data.iter().flatten().map(|x| x.to_bits()).collect(),
                })
                .collect()
        };
        let mut seeded = vec![];
        for schema in reg.schemas() {
            let Some((name, default)) = schema.params.iter().find_map(|p| match p.kind {
                ParamKind::Seed { default } => Some((p.name.clone(), default)),
                _ => None,
            }) else {
                continue;
            };
            seeded.push(schema.type_id.clone());
            let imp = reg.get(&schema.type_id).unwrap();
            let inputs: Vec<Option<Value>> = schema
                .inputs
                .iter()
                .map(|p| Some(gradient_input(p.kind, w, h, extent)))
                .collect();
            let mut params = schema.default_params();
            // A Path draws nothing until it has a path, so give it one.
            if schema.type_id == path::PATH {
                params.insert(
                    tir_core::PATHS_PARAM.into(),
                    ParamValue::Paths(tir_core::PathList::new(vec![tir_core::Path {
                        name: "Test".into(),
                        points: vec![
                            tir_core::PathPoint::new([200.0, 300.0], 800.0, 300.0),
                            tir_core::PathPoint::new([1800.0, 1500.0], 800.0, 300.0),
                        ],
                    }])),
                );
            }
            // Crags carve only steep ground; the test slope is gentle, so let them carve it.
            if schema.type_id == "crags" {
                params.insert("min_slope".into(), ParamValue::Float(5.0));
                params.insert("rock_slope".into(), ParamValue::Float(5.0));
            }
            // Fine Relief's gullies are finer than the test grid's 40 m cells, so give it
            // rubble on that grid.
            if schema.type_id == "fine_relief" {
                params.insert("roughness".into(), ParamValue::Float(2.0));
                params.insert("rubble_size".into(), ParamValue::Float(100.0));
            }
            let base = bits(&imp.cook(&ctx, &inputs, &params).unwrap());
            params.insert(name, ParamValue::Int(default as i32 + 1));
            let other = bits(&imp.cook(&ctx, &inputs, &params).unwrap());
            assert_ne!(base, other, "{}: the seed changes nothing", schema.type_id);
            let again = bits(&imp.cook(&ctx, &inputs, &params).unwrap());
            assert_eq!(other, again, "{}: not deterministic", schema.type_id);
        }
        for t in [
            "erosion",
            "rivers",
            "flow_wetness",
            "dunes",
            "strata",
            "surface_colour",
            "fractal_noise",
            "ridged_noise",
            "cells",
            "warp",
        ] {
            assert!(seeded.iter().any(|s| s == t), "{t} has no seed");
        }
    }

    /// The engine refuses a Direction into a Height or Mask input, and a Height into a
    /// Direction input, as it does every other mismatch; Direction into Direction cooks.
    #[test]
    fn the_engine_cooks_a_direction_only_into_a_direction_input() {
        use tir_core::{CookError, CookTarget, Engine, Graph, PinRef};
        let reg = shared_registry();
        let engine = Engine::new(reg.clone());
        let pin = |node, pin| PinRef { node, pin };
        let t = CookTarget::square(32, Extent::square(4000.0));
        let cook = |g: &Graph, n| engine.cook(g, n, &t, &CancelToken::new(), None);
        let add = |g: &mut Graph, ty: &str| {
            g.add_node(ty, reg.schema(ty).unwrap().default_params(), [0.0; 2])
        };
        let mut g = Graph::new();
        let path = add(&mut g, "path");
        let noise = add(&mut g, "ridged_noise");
        g.connect(pin(path, 2), pin(noise, 0)).unwrap();
        assert!(cook(&g, noise).is_ok());
        for (ty, input) in [("terrace", 0), ("layer_with_mask", 2)] {
            let other = add(&mut g, ty);
            let hills = add(&mut g, "fractal_noise");
            for i in 0..reg.schema(ty).unwrap().inputs.len() as u16 {
                let from = if i == input {
                    pin(path, 2)
                } else {
                    pin(hills, 0)
                };
                g.connect(from, pin(other, i)).unwrap();
            }
            assert!(
                matches!(cook(&g, other), Err(CookError::WrongType(_))),
                "{ty} took a Direction"
            );
        }
        let mut g = Graph::new();
        let hills = add(&mut g, "fractal_noise");
        let warp = add(&mut g, "warp");
        g.connect(pin(hills, 0), pin(warp, 0)).unwrap();
        g.connect(pin(hills, 0), pin(warp, 1)).unwrap();
        assert!(matches!(cook(&g, warp), Err(CookError::WrongType(_))));
        // A bypassed Path passes on no direction at all.
        let mut g = Graph::new();
        let path = add(&mut g, "path");
        g.node_mut(path).unwrap().bypass = true;
        let (v, _) = cook(&g, path).unwrap();
        assert!(v[2].direction().unwrap().data.iter().all(|d| d[2] == 0.0));
    }

    /// Generator nodes are functions of world space: cooking at 32² and at 64² then
    /// downsampling must agree closely.
    #[test]
    fn generators_are_resolution_independent() {
        let reg = registry();
        let extent = Extent::square(3000.0);
        let cancel = CancelToken::new();
        for schema in reg.schemas().filter(|s| {
            s.inputs.iter().all(|p| p.optional)
                && s.outputs
                    .first()
                    .map(|o| o.kind == DataKind::Height)
                    .unwrap_or(false)
        }) {
            if FILE_NODES.contains(&schema.type_id.as_str()) {
                continue;
            }
            let imp = reg.get(&schema.type_id).unwrap();
            let params = schema.default_params();
            let none: Vec<Option<Value>> = vec![None; schema.inputs.len()];
            let lo = imp
                .cook(
                    &CookCtx {
                        w: 32,
                        h: 32,
                        extent,
                        cancel: &cancel,
                        backend: None,
                        project_dir: None,
                    },
                    &none,
                    &params,
                )
                .unwrap();
            let hi = imp
                .cook(
                    &CookCtx {
                        w: 64,
                        h: 64,
                        extent,
                        cancel: &cancel,
                        backend: None,
                        project_dir: None,
                    },
                    &none,
                    &params,
                )
                .unwrap();
            let lo = lo[0].field().unwrap();
            let hi = hi[0].field().unwrap();
            let (mn, mx) = hi.min_max();
            let range = (mx - mn).max(1e-6);
            let mut err = 0.0f32;
            for y in 0..32 {
                for x in 0..32 {
                    // Compare the low-res pixel against the hi-res value sampled at the same world point.
                    let wp = extent.world_at(x, y, 32, 32);
                    err += (lo.get(x, y) - hi.sample_world(wp[0], wp[1])).abs() / range;
                }
            }
            let mean = err / 1024.0;
            assert!(
                mean < 0.08,
                "{}: mean normalised error {mean}",
                schema.type_id
            );
        }
    }
}
