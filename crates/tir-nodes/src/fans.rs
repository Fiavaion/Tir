//! Alluvial Fans: where a stream leaves a mountain front for the flat floor of a dry basin it
//! loses its confinement and its speed, and drops its gravel in a cone spreading from the
//! canyon mouth. Neighbouring cones merge into one apron along the whole front (a bajada).
//!
//! The fans are built as the upper envelope of cones. Every channel cell (flow above a
//! threshold) lying no higher than the fan height above the basin floor is an apex; from each,
//! the ground falls away at the fan slope in every direction. The envelope (a max-plus
//! distance transform, run as two chamfer passes with a 5 × 5 mask so the cones are near
//! round) is bent concave, steeper near the apex and flattening onto the floor, as real fans
//! are, and the ground is raised to it wherever it lies below. Mountains, which stand above the
//! cones, are left alone; the lower canyons fill with gravel to the fan head.

use crate::shapes::node;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(AlluvialFans);
}

/// Gravel this deep counts as fully fan in the Fans mask, metres.
const FANS_FULL_M: f32 = 20.0;

/// The fan surface over `ground`: the cones' envelope from the apexes, bent concave; −∞
/// where no cone reaches (no apex anywhere). `flow`, when given, is on the same grid.
fn fan_surface(
    ground: &Field,
    flow: Option<&Field>,
    fan_height: f32,
    slope_deg: f32,
    channel: f32,
    concavity: f32,
) -> Vec<f32> {
    let (w, h) = (ground.w as usize, ground.h as usize);
    let (floor, _) = ground.min_max();
    let top = floor + fan_height.max(0.0);
    let mpp = ground.extent.metres_per_px(ground.w);
    let fall = slope_deg.to_radians().tan() * mpp;
    let mut f: Vec<f32> = (0..w * h)
        .map(|i| {
            let z = ground.data[i];
            let feeds = flow.is_none_or(|m| m.data[i] >= channel);
            if feeds && z <= top {
                z
            } else {
                f32::NEG_INFINITY
            }
        })
        .collect();
    // 5 × 5 chamfer: steps to the 16 neighbours in the half-plane already visited.
    let steps: [(i64, i64, f32); 8] = [
        (-1, 0, 1.0),
        (-1, -1, std::f32::consts::SQRT_2),
        (0, -1, 1.0),
        (1, -1, std::f32::consts::SQRT_2),
        (-2, -1, 2.236_068),
        (-1, -2, 2.236_068),
        (1, -2, 2.236_068),
        (2, -1, 2.236_068),
    ];
    let pass = |f: &mut Vec<f32>, flip: bool| {
        for yy in 0..h as i64 {
            for xx in 0..w as i64 {
                let (x, y) = if flip {
                    (w as i64 - 1 - xx, h as i64 - 1 - yy)
                } else {
                    (xx, yy)
                };
                let i = (y * w as i64 + x) as usize;
                let mut best = f[i];
                for &(dx, dy, len) in &steps {
                    let (dx, dy) = if flip { (-dx, -dy) } else { (dx, dy) };
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    best = best.max(f[(ny * w as i64 + nx) as usize] - fall * len);
                }
                f[i] = best;
            }
        }
    };
    pass(&mut f, false);
    pass(&mut f, true);
    let span = (top - floor).max(1e-3);
    let power = 1.0 + 1.5 * concavity.clamp(0.0, 1.0);
    f.iter()
        .map(|&v| {
            if v.is_finite() {
                floor + span * ((v - floor) / span).clamp(0.0, 1.0).powf(power)
            } else {
                f32::NEG_INFINITY
            }
        })
        .collect()
}

node!(
    AlluvialFans,
    NodeSchema::new(
        "alluvial_fans",
        "Alluvial Fans",
        "Simulate",
        "Spreads cones of gravel where streams leave the mountains for a flat basin floor, merging into one gentle apron along the mountain front. Wire in a Flow map so only the streams build fans."
    )
    .synonyms(&[
        "fan",
        "bajada",
        "apron",
        "outwash",
        "debris cone",
        "piedmont",
        "basin and range",
        "gravel",
        "deposition"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("flow", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("fans", DataKind::Mask))
    .param(
        ParamSchema::float(
            "height",
            "Fan height",
            "How far above the lowest ground the fans' heads reach up the mountain front.",
            Unit::Metres,
            1.0,
            3000.0,
            250.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "slope",
            "Fan slope",
            "How steeply a fan falls away from its head; real fans are 1 to 6 degrees.",
            Unit::Degrees,
            0.2,
            20.0,
            3.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "channel",
        "Feeding streams",
        "How much flow a channel needs to build a fan: higher keeps fans to the big canyons. Used while a Flow map is wired in.",
        Unit::Ratio,
        0.0,
        1.0,
        0.35
    ))
    .param(ParamSchema::float(
        "concavity",
        "Concavity",
        "0 straight-sided cones; 1 fans steep at the head that flatten out onto the floor.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .reach(30000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = fit(ctx, input_field(inputs, 0, "height")?);
        let flow = opt_field(inputs, 1).map(|f| fit(ctx, f));
        ctx.cancel.check()?;
        let fan = fan_surface(
            &src,
            flow.as_ref(),
            p_f32(p, "height"),
            p_f32(p, "slope"),
            p_f32(p, "channel"),
            p_f32(p, "concavity"),
        );
        ctx.cancel.check()?;
        let out = Field {
            data: src.data.iter().zip(&fan).map(|(&g, &f)| g.max(f)).collect(),
            ..src.clone()
        };
        let fans = Field {
            data: src
                .data
                .iter()
                .zip(&out.data)
                .map(|(&g, &o)| ((o - g) / FANS_FULL_M).clamp(0.0, 1.0))
                .collect(),
            ..src
        };
        Ok(vec![height(out), mask(fans)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent, ParamValue};

    fn cook(ground: Field, flow: Option<Field>, set: &[(&str, f32)]) -> Vec<Field> {
        let node = AlluvialFans;
        let mut p = node.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), ParamValue::Float(*v));
        }
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: ground.w,
            h: ground.h,
            extent: ground.extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let inputs = [
            Some(Value::Height(std::sync::Arc::new(ground))),
            flow.map(|f| Value::Mask(std::sync::Arc::new(f))),
        ];
        node.cook(&ctx, &inputs, &p)
            .unwrap()
            .into_iter()
            .map(|v| match v {
                Value::Height(f) | Value::Mask(f) => (*f).clone(),
                _ => panic!("field expected"),
            })
            .collect()
    }

    /// A mountain front along y = 0 rising north, a canyon cut into it at x = 64, and a flat
    /// basin floor at 100 m to the south. 10 m cells.
    fn front() -> (Field, Field) {
        let e = Extent::square(1280.0);
        let ground = Field::from_fn(128, 128, e, |x, y| {
            let mountain = (y as f32 - 64.0).max(0.0) * 8.0;
            let canyon = (1.0 - ((x as f32 - 64.0) / 4.0).powi(2)).max(0.0) * mountain * 0.8;
            100.0 + mountain - canyon
        });
        let flow = Field::from_fn(128, 128, e, |x, y| {
            if (x as i32 - 64).abs() <= 1 && y >= 64 {
                1.0
            } else {
                0.0
            }
        });
        (ground, flow)
    }

    #[test]
    fn a_fan_spreads_from_the_canyon_mouth_and_falls_away_at_its_slope() {
        let (ground, flow) = front();
        let set = [("height", 60.0), ("slope", 3.0), ("concavity", 0.0)];
        let out = cook(ground.clone(), Some(flow), &set);
        let (fan, mask) = (&out[0], &out[1]);
        // Raised in front of the mouth, highest near it, and falling away down-fan.
        let near = fan.get(64, 60) - ground.get(64, 60);
        let far = fan.get(64, 30) - ground.get(64, 30);
        assert!(
            near > 10.0 && far > 0.0 && near > far,
            "near {near}, far {far}"
        );
        // Fans are round: about as high to the side as straight ahead at the same distance.
        let side = fan.get(44, 64) - ground.get(44, 64);
        let ahead = fan.get(64, 44) - ground.get(64, 44);
        assert!(
            (side - ahead).abs() < 0.25 * ahead.max(1.0),
            "side {side}, ahead {ahead}"
        );
        assert!(mask.get(64, 50) > 0.0);
        // A low fan stops short: far along the front, away from the canyon, nothing is laid.
        let low = cook(ground.clone(), Some(front().1), &[("height", 20.0)]);
        assert!(low[1].get(4, 30) == 0.0 && low[1].get(64, 60) > 0.0);
        // Never steeper than the fan slope: the step between neighbours on the fan.
        let mpp = 10.0;
        for y in 20..62u32 {
            let d = (fan.get(64, y + 1) - fan.get(64, y)).abs() / mpp;
            assert!(d <= 3f32.to_radians().tan() * 1.05 + 1e-4, "y {y}: {d}");
        }
        // The mountain above the fan head is untouched.
        assert_eq!(fan.get(20, 120), ground.get(20, 120));
    }

    #[test]
    fn higher_fans_and_gentler_slopes_reach_further_out() {
        let (ground, flow) = front();
        let reach = |set: &[(&str, f32)]| {
            let out = cook(ground.clone(), Some(flow.clone()), set);
            out[1].data.iter().filter(|&&v| v > 0.0).count()
        };
        let base = reach(&[("height", 40.0), ("slope", 4.0)]);
        assert!(reach(&[("height", 80.0), ("slope", 4.0)]) > base);
        assert!(reach(&[("height", 40.0), ("slope", 2.0)]) > base);
    }

    #[test]
    fn concave_fans_are_steeper_at_the_head_than_the_toe() {
        let (ground, flow) = front();
        let out = cook(
            ground.clone(),
            Some(flow),
            &[("height", 60.0), ("concavity", 1.0)],
        );
        let fan = &out[0];
        let head = fan.get(64, 62) - fan.get(64, 58);
        let toe = fan.get(64, 50) - fan.get(64, 46);
        assert!(head > toe, "head {head}, toe {toe}");
    }
}
