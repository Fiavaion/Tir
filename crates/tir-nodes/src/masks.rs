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
}

node!(
    HeightSelect,
    NodeSchema::new("height_select", "Height Select", "Masks", "Selects everything between two heights, with a soft edge. Use it for snow lines and shorelines.")
        .beginner()
        .synonyms(&["altitude", "elevation", "snow line", "sea level", "band", "range", "above", "below"])
        .input(PinSchema::new("height", DataKind::Height))
        .output(PinSchema::new("mask", DataKind::Mask))
        .param(ParamSchema::float("min", "From", "Lowest height selected.", Unit::Metres, -5000.0, 9000.0, 500.0))
        .param(ParamSchema::float("max", "To", "Highest height selected.", Unit::Metres, -5000.0, 9000.0, 9000.0))
        .param(ParamSchema::float("softness", "Softness", "Width of the soft edge.", Unit::Metres, 0.0, 5000.0, 100.0)),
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
    .param(ParamSchema::float(
        "min",
        "From",
        "Gentlest slope selected.",
        Unit::Degrees,
        0.0,
        90.0,
        30.0
    ))
    .param(ParamSchema::float(
        "max",
        "To",
        "Steepest slope selected.",
        Unit::Degrees,
        0.0,
        90.0,
        90.0
    ))
    .param(ParamSchema::float(
        "softness",
        "Softness",
        "Width of the soft edge.",
        Unit::Degrees,
        0.0,
        45.0,
        5.0
    )),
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
    .param(ParamSchema::enumeration(
        "mode",
        "Find",
        "Ridges (convex) or valleys (concave).",
        &["ridges", "valleys"],
        0
    ))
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
    .param(ParamSchema::float(
        "direction",
        "Direction",
        "Compass direction the slope should face (0 = east, 90 = north).",
        Unit::Degrees,
        0.0,
        360.0,
        90.0
    ))
    .param(ParamSchema::float(
        "softness",
        "Softness",
        "How wide the accepted range of directions is.",
        Unit::Degrees,
        1.0,
        180.0,
        60.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let a = p_f32(p, "direction").to_radians();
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
        )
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
        let cell_area = ctx.metres_per_px().powi(2);
        // Log-scaled contributing area normalised against the field's area.
        let total = (ctx.w * ctx.h) as f32 * cell_area;
        Ok(vec![mask(acc.map(|a| {
            ((1.0 + a * cell_area).ln() / total.ln() * strength).clamp(0.0, 1.0)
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
}
