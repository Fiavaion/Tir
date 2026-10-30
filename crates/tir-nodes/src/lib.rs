//! The Tír node library. Every node here has a schema, a CPU reference implementation and a
//! unit test; the ★ beginner nodes also dispatch to WGSL kernels through `tir-hal` when a GPU
//! backend is available.

pub mod colour;
pub mod combine;
pub mod dem;
pub mod geology;
pub mod gpu;
pub mod masks;
pub mod modify;
pub mod noise;
pub mod noise_nodes;
pub mod output;
pub mod paint;
pub mod path;
pub mod shapes;
pub mod simulate;
pub mod unreal;
pub mod util;

use std::sync::Arc;
use tir_core::Registry;

/// Build a registry with every node in the library.
pub fn registry() -> Registry {
    let mut r = Registry::new();
    shapes::register(&mut r);
    noise_nodes::register(&mut r);
    combine::register(&mut r);
    modify::register(&mut r);
    geology::register(&mut r);
    unreal::register(&mut r);
    dem::register(&mut r);
    masks::register(&mut r);
    paint::register(&mut r);
    path::register(&mut r);
    colour::register(&mut r);
    simulate::register(&mut r);
    output::register(&mut r);
    r
}

pub fn shared_registry() -> Arc<Registry> {
    Arc::new(registry())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, CookCtx, DataKind, Extent, Field, Value};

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

    /// Generator nodes are functions of world space: cooking at 32² and at 64² then
    /// downsampling must agree closely.
    #[test]
    fn generators_are_resolution_independent() {
        let reg = registry();
        let extent = Extent::square(3000.0);
        let cancel = CancelToken::new();
        for schema in reg.schemas().filter(|s| {
            s.inputs.is_empty()
                && s.outputs
                    .first()
                    .map(|o| o.kind == DataKind::Height)
                    .unwrap_or(false)
        }) {
            if schema.type_id == "image_in" {
                continue;
            }
            let imp = reg.get(&schema.type_id).unwrap();
            let params = schema.default_params();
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
                    &[],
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
                    &[],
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
