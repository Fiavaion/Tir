//! Mask / selector nodes.

use crate::shapes::node;
use crate::simulate::flow::{ROUTING_DEFAULT_SEED, drainage_seed, flow_accumulation};
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(HeightSelect);
    r.register(SlopeSelect);
    r.register(Curvature);
    r.register(Aspect);
    r.register(FlowWetness);
    r.register(Occlusion);
    r.register(ChangeMask);
}

node!(
    ChangeMask,
    NodeSchema::new(
        "change_mask",
        "Change Mask",
        "Masks",
        "White wherever the land after a step differs from the land before it: the step's footprint."
    )
    .synonyms(&[
        "footprint",
        "difference",
        "where changed",
        "changed",
        "compare",
        "delta"
    ])
    .input(PinSchema::new("before", DataKind::Height))
    .input(PinSchema::new("after", DataKind::Height))
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(ParamSchema::float(
        "threshold_m",
        "Threshold",
        "Height changes smaller than this are ignored.",
        Unit::Metres,
        0.0,
        1000.0,
        1.0
    ).key())
    .param(ParamSchema::float(
        "edge_m",
        "Soft edge",
        "How much more change it takes to go from black to fully white.",
        Unit::Metres,
        0.0,
        1000.0,
        2.0
    ).key()),
    |ctx, inputs, p| {
        let before = input_field(inputs, 0, "before")?;
        let after = input_field(inputs, 1, "after")?;
        let (t, edge) = (p_f32(p, "threshold_m"), p_f32(p, "edge_m"));
        Ok(vec![mask(zip(before, after, |b, a| {
            let d = (a - b).abs();
            if edge <= 0.0 {
                if d > t { 1.0 } else { 0.0 }
            } else {
                smoothstep(t, t + edge, d)
            }
        }))])
    }
);

node!(
    HeightSelect,
    NodeSchema::new("height_select", "Height Select", "Masks", "Selects everything between two heights, with a soft edge. Use it for snow lines and shorelines.")
        .beginner()
        .synonyms(&["altitude", "elevation", "snow line", "sea level", "band", "range", "above", "below"])
        .input(PinSchema::new("height", DataKind::Height))
        .output(PinSchema::new("mask", DataKind::Mask))
        .param(ParamSchema::float("min", "From", "Lowest height selected.", Unit::Metres, -5000.0, 9000.0, 500.0).key())
        .param(ParamSchema::float("max", "To", "Highest height selected.", Unit::Metres, -5000.0, 9000.0, 9000.0).key())
        .param(ParamSchema::float("softness", "Softness", "Width of the soft edge.", Unit::Metres, 0.0, 5000.0, 100.0).key()),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (lo, hi, soft) = (p_f32(p, "min"), p_f32(p, "max"), p_f32(p, "softness").max(1e-3));
        Ok(vec![mask(src.map(|v| smoothstep(lo - soft, lo, v) * (1.0 - smoothstep(hi, hi + soft, v))))])
    }
);

node!(
    SlopeSelect,
    NodeSchema::new(
        "slope_select",
        "Slope Select",
        "Masks",
        "Selects steep or gentle ground by its angle. Cliffs are steep; meadows are gentle."
    )
    .beginner()
    .synonyms(&[
        "steep", "cliff", "angle", "gradient", "flat", "gentle", "incline"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(
        ParamSchema::float(
            "min",
            "From",
            "Gentlest slope selected.",
            Unit::Degrees,
            0.0,
            90.0,
            30.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "max",
            "To",
            "Steepest slope selected.",
            Unit::Degrees,
            0.0,
            90.0,
            90.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "softness",
            "Softness",
            "Width of the soft edge.",
            Unit::Degrees,
            0.0,
            45.0,
            5.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (lo, hi, soft) = (
            p_f32(p, "min"),
            p_f32(p, "max"),
            p_f32(p, "softness").max(1e-3),
        );
        Ok(vec![mask(Field::from_fn(
            ctx.w,
            ctx.h,
            ctx.extent,
            |x, y| {
                let s = src.slope_deg(x, y);
                smoothstep(lo - soft, lo, s) * (1.0 - smoothstep(hi, hi + soft, s))
            },
        ))])
    }
);

node!(
    Curvature,
    NodeSchema::new(
        "curvature",
        "Curvature",
        "Masks",
        "Finds ridges (convex) or valleys (concave)."
    )
    .synonyms(&[
        "ridges", "valleys", "convex", "concave", "edges", "crest", "gully"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(
        ParamSchema::enumeration(
            "mode",
            "Find",
            "Ridges (convex) or valleys (concave).",
            &["ridges", "valleys"],
            0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "radius",
            "Radius",
            "Size of the features to find.",
            Unit::Metres,
            1.0,
            5000.0,
            60.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "strength",
            "Strength",
            "Contrast of the result.",
            Unit::Ratio,
            0.1,
            50.0,
            4.0
        )
        .key()
        .log()
    )
    .reach(5000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let sigma = p_f32(p, "radius") * ctx.px_per_metre() / 2.0;
        let strength = p_f32(p, "strength");
        let ridges = p_str(p, "mode") == "ridges";
        let b = gaussian_blur(src, sigma);
        let r = p_f32(p, "radius").max(1.0);
        Ok(vec![mask(zip(src, &b, |v, bv| {
            let c = (v - bv) / r * strength;
            (if ridges { c } else { -c }).clamp(0.0, 1.0)
        }))])
    }
);

node!(
    Aspect,
    NodeSchema::new(
        "aspect",
        "Aspect",
        "Masks",
        "Selects slopes that face a chosen direction, for sunlit or shaded sides."
    )
    .synonyms(&["facing", "direction", "sunny", "north", "south", "shade"])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("mask", DataKind::Mask))
    .migrate(migrate_aspect)
    .migrate_slider(migrate_aspect_slider)
    .param(
        ParamSchema::float(
            ASPECT_BEARING,
            "Direction",
            "Compass bearing the slope should face, clockwise from north at the top of the map (0 north, 90 east, 180 south, 270 west).",
            Unit::Degrees,
            0.0,
            360.0,
            180.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "softness",
            "Softness",
            "How wide the accepted range of directions is.",
            Unit::Degrees,
            1.0,
            180.0,
            60.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        // Worked through the maths angle (from +x towards +y) the node once saved, so projects
        // cook exactly as before.
        let a = tir_core::migrate::maths_from_bearing(p_f32(p, ASPECT_BEARING)).to_radians();
        let (dx, dy) = (a.cos(), a.sin());
        let soft = p_f32(p, "softness").to_radians();
        Ok(vec![mask(Field::from_fn(
            ctx.w,
            ctx.h,
            ctx.extent,
            |x, y| {
                let (xi, yi) = (x as i64, y as i64);
                let gx = src.get_clamped(xi + 1, yi) - src.get_clamped(xi - 1, yi);
                let gy = src.get_clamped(xi, yi + 1) - src.get_clamped(xi, yi - 1);
                let len = (gx * gx + gy * gy).sqrt();
                if len < 1e-6 {
                    return 0.5;
                }
                // Downhill direction is -gradient.
                let cos = (-gx * dx - gy * dy) / len;
                let ang = cos.clamp(-1.0, 1.0).acos();
                1.0 - smoothstep(soft * 0.5, soft, ang)
            },
        ))])
    }
);

/// The way the selected slopes face, a compass bearing. Projects saved before 15 Nov 2026 kept
/// it under `direction` as a maths angle (0 east, 90 towards +y, which is south).
const ASPECT_BEARING: &str = "bearing";
const OLD_ASPECT: &str = "direction";

fn migrate_aspect(old: &Params) -> Params {
    let mut p = old.clone();
    tir_core::migrate::move_maths_angle(&mut p, OLD_ASPECT, ASPECT_BEARING);
    p
}

fn migrate_aspect_slider(old: &str) -> Option<tir_core::SliderRename> {
    (old == OLD_ASPECT).then_some(tir_core::migrate::maths_angle_slider(ASPECT_BEARING))
}

node!(
    FlowWetness,
    NodeSchema::new(
        "flow_wetness",
        "Flow / Wetness",
        "Masks",
        "Shows where water collects: streams, rivers and wet valley floors."
    )
    .synonyms(&[
        "water",
        "river",
        "stream",
        "drainage",
        "wet",
        "accumulation",
        "basin"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(
        ParamSchema::float(
            "strength",
            "Strength",
            "How quickly small streams show up.",
            Unit::Ratio,
            0.1,
            20.0,
            2.0
        ).key()
        .log()
    )
    .param(ParamSchema::boolean(
        "multi",
        "Spread flow",
        "Spread water across several downhill neighbours for softer results.",
        true
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Changes which way water wanders across flat ground, without changing how much land drains.",
        ROUTING_DEFAULT_SEED
    ))
    .reach(100000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let acc = flow_accumulation(
            src,
            p_bool(p, "multi"),
            drainage_seed(p_seed_or(p, "seed", ROUTING_DEFAULT_SEED)),
        );
        let strength = p_f32(p, "strength");
        let cell_area = ctx.cell_m().powi(2);
        // Log contributing area against a fixed reference (a big river's catchment), not the
        // map's own area, so a place reads the same on any map or tile.
        let full = crate::simulate::maps::DRAINAGE_FULL_M2.ln();
        Ok(vec![mask(acc.map(|a| {
            ((1.0 + a * cell_area).ln() / full * strength).clamp(0.0, 1.0)
        }))])
    }
);

node!(
    Occlusion,
    NodeSchema::new(
        "occlusion",
        "Occlusion",
        "Masks",
        "Marks sheltered hollows and valley floors that see less sky."
    )
    .synonyms(&["ambient", "cavity", "hollow", "shelter", "sky"])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(
        ParamSchema::float(
            "radius",
            "Radius",
            "How far to look for surrounding higher ground.",
            Unit::Metres,
            1.0,
            10000.0,
            300.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "strength",
            "Strength",
            "Contrast of the result.",
            Unit::Ratio,
            0.1,
            20.0,
            1.0
        )
        .key()
        .log()
    )
    .reach(10000.0),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let r = p_f32(p, "radius");
        let sigma = r * ctx.px_per_metre() / 2.0;
        let strength = p_f32(p, "strength");
        let b = gaussian_blur(src, sigma);
        Ok(vec![mask(zip(src, &b, |v, bv| {
            ((bv - v) / r * strength).clamp(0.0, 1.0)
        }))])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tir_core::{CancelToken, Extent};

    /// Aspect on a 16-cell ramp falling towards −y (facing north, the top of the map) at
    /// `params`.
    fn aspect_on_north_face(p: &Params) -> Field {
        let cancel = CancelToken::new();
        let e = Extent::square(160.0);
        let ctx = CookCtx {
            w: 16,
            h: 16,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let src = Value::Height(Arc::new(Field::from_fn(16, 16, e, |x, y| {
            y as f32 * 5.0 + (x as f32 * 0.9).sin()
        })));
        let p = Aspect.schema().normalise_params(p);
        let out = Aspect.cook(&ctx, &[Some(src)], &p).unwrap();
        (*out[0].field().unwrap().clone()).clone()
    }

    #[test]
    fn aspect_bearing_zero_selects_the_slopes_facing_the_top_of_the_map() {
        let at = |b: f32| {
            let mut p = Params::new();
            p.insert(ASPECT_BEARING.into(), tir_core::ParamValue::Float(b));
            aspect_on_north_face(&p).get(8, 8)
        };
        assert!(at(0.0) > 0.9, "north {}", at(0.0));
        assert!(at(180.0) < 0.1, "south {}", at(180.0));
    }

    /// An Aspect saved before 15 Nov 2026 (a maths `direction`) selects byte for byte the same
    /// slopes, converts to a bearing once, and a promoted slider follows.
    #[test]
    fn an_aspect_saved_with_a_maths_direction_selects_the_same_and_converts_once() {
        let schema = Aspect.schema();
        for a in [
            None,
            Some(0.0),
            Some(90.0),
            Some(147.5),
            Some(270.0),
            Some(359.0),
        ] {
            let mut old = Params::new();
            old.insert("softness".into(), tir_core::ParamValue::Float(40.0));
            if let Some(a) = a {
                old.insert(OLD_ASPECT.into(), tir_core::ParamValue::Float(a));
            }
            let once = schema.migrate_params(&old);
            assert_eq!(schema.migrate_params(&once), once);
            assert!(!once.contains_key(OLD_ASPECT));
            let got = aspect_on_north_face(&old);
            // The old formula: facing (cos a, sin a) of the saved maths angle.
            let e = Extent::square(160.0);
            let src = Field::from_fn(16, 16, e, |x, y| y as f32 * 5.0 + (x as f32 * 0.9).sin());
            let r = a.unwrap_or(90.0).to_radians();
            let (dx, dy) = (r.cos(), r.sin());
            let soft = 40f32.to_radians();
            let want = Field::from_fn(16, 16, e, |x, y| {
                let (xi, yi) = (x as i64, y as i64);
                let gx = src.get_clamped(xi + 1, yi) - src.get_clamped(xi - 1, yi);
                let gy = src.get_clamped(xi, yi + 1) - src.get_clamped(xi, yi - 1);
                let len = (gx * gx + gy * gy).sqrt();
                if len < 1e-6 {
                    return 0.5;
                }
                let cos = (-gx * dx - gy * dy) / len;
                1.0 - smoothstep(soft * 0.5, soft, cos.clamp(-1.0, 1.0).acos())
            });
            assert!(
                got.data
                    .iter()
                    .zip(&want.data)
                    .all(|(x, y)| x.to_bits() == y.to_bits()),
                "{a:?}"
            );
        }
        let r = schema.migrate_slider_for(OLD_ASPECT).unwrap();
        assert_eq!(
            (r.param, r.range(0.0, 360.0)),
            (ASPECT_BEARING, (0.0, 360.0))
        );
    }

    #[test]
    fn slope_select_flags_a_45_degree_plane() {
        let cancel = CancelToken::new();
        let e = Extent::square(16.0);
        let ctx = CookCtx {
            w: 16,
            h: 16,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let src = Value::Height(Arc::new(Field::from_fn(16, 16, e, |x, _| x as f32)));
        let mut p = SlopeSelect.schema().default_params();
        p.insert("min".into(), tir_core::ParamValue::Float(40.0));
        let out = SlopeSelect.cook(&ctx, &[Some(src)], &p).unwrap();
        assert!(out[0].field().unwrap().get(8, 8) > 0.99);
    }

    #[test]
    fn change_mask_marks_where_the_land_changed() {
        use tir_core::ParamValue::Float;
        let cancel = CancelToken::new();
        let e = Extent::square(16.0);
        let ctx = CookCtx {
            w: 16,
            h: 1,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let before = Value::Height(Arc::new(Field::from_fn(16, 1, e, |_, _| 200.0)));
        // Lowered by x metres at column x: 0 m … 15 m.
        let after = Value::Height(Arc::new(Field::from_fn(16, 1, e, |x, _| 200.0 - x as f32)));
        let cook = |p: &Params| {
            ChangeMask
                .cook(&ctx, &[Some(before.clone()), Some(after.clone())], p)
                .unwrap()[0]
                .field()
                .unwrap()
                .data
                .clone()
        };
        let mut p = ChangeMask.schema().default_params();
        p.insert("threshold_m".into(), Float(4.0));
        p.insert("edge_m".into(), Float(4.0));
        let m = cook(&p);
        assert!(m[..=4].iter().all(|&v| v == 0.0), "{m:?}");
        assert!(m[6] > 0.0 && m[6] < 1.0, "soft edge: {}", m[6]);
        assert!(m[8..].iter().all(|&v| v == 1.0), "{m:?}");
        assert!(m.windows(2).all(|w| w[0] <= w[1]));
        // No edge: a hard step just above the threshold.
        p.insert("edge_m".into(), Float(0.0));
        let m = cook(&p);
        assert_eq!(&m[3..7], &[0.0, 0.0, 1.0, 1.0]);
        // Unchanged land is black everywhere.
        let same = ChangeMask
            .cook(&ctx, &[Some(before.clone()), Some(before.clone())], &p)
            .unwrap();
        assert!(same[0].field().unwrap().data.iter().all(|&v| v == 0.0));
    }
}
