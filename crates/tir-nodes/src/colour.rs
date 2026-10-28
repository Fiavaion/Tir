//! Colour / surface nodes.

use crate::shapes::node;
use crate::util::*;
use std::sync::Arc;
use tir_core::{
    ColourField, CookCtx, CookError, DataKind, NodeImpl, NodeSchema, ParamSchema, Params,
    PinSchema, Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(GradientMap);
    r.register(Hillshade);
    r.register(SplatMixer);
}

/// Simple named palettes; each is a list of (t, rgb) stops.
fn palette(name: &str) -> Vec<(f32, [f32; 3])> {
    match name {
        "desert" => vec![
            (0.0, [0.55, 0.42, 0.28]),
            (0.4, [0.80, 0.65, 0.40]),
            (0.8, [0.90, 0.82, 0.62]),
            (1.0, [0.98, 0.95, 0.85]),
        ],
        "arctic" => vec![
            (0.0, [0.25, 0.30, 0.38]),
            (0.5, [0.65, 0.70, 0.75]),
            (0.8, [0.92, 0.94, 0.97]),
            (1.0, [1.0, 1.0, 1.0]),
        ],
        "volcanic" => vec![
            (0.0, [0.05, 0.05, 0.06]),
            (0.5, [0.25, 0.20, 0.18]),
            (0.85, [0.45, 0.35, 0.30]),
            (1.0, [0.9, 0.3, 0.1]),
        ],
        "greyscale" => vec![(0.0, [0.0; 3]), (1.0, [1.0; 3])],
        _ => vec![
            (0.0, [0.08, 0.25, 0.45]),
            (0.15, [0.75, 0.70, 0.50]),
            (0.3, [0.25, 0.45, 0.18]),
            (0.6, [0.40, 0.36, 0.28]),
            (0.85, [0.55, 0.52, 0.50]),
            (1.0, [0.98, 0.98, 1.0]),
        ],
    }
}

fn ramp(stops: &[(f32, [f32; 3])], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let u = ((t - t0) / (t1 - t0).max(1e-6)).clamp(0.0, 1.0);
            return [
                c0[0] + (c1[0] - c0[0]) * u,
                c0[1] + (c1[1] - c0[1]) * u,
                c0[2] + (c1[2] - c0[2]) * u,
            ];
        }
    }
    stops.last().map(|s| s.1).unwrap_or([0.0; 3])
}

node!(
    GradientMap,
    NodeSchema::new(
        "gradient_map",
        "Gradient Map",
        "Colour",
        "Paints the terrain by height: water low down, grass, rock and snow up top."
    )
    .beginner()
    .synonyms(&[
        "colour",
        "color",
        "paint",
        "palette",
        "ramp",
        "satellite",
        "look"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("mask", DataKind::Mask))
    .output(PinSchema::new("colour", DataKind::Colour))
    .param(ParamSchema::enumeration(
        "palette",
        "Palette",
        "Colour set to use.",
        &["temperate", "desert", "arctic", "volcanic", "greyscale"],
        0
    ))
    .param(ParamSchema::float(
        "low",
        "Lowest colour at",
        "Height mapped to the first colour.",
        Unit::Metres,
        -5000.0,
        9000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "high",
        "Highest colour at",
        "Height mapped to the last colour.",
        Unit::Metres,
        -5000.0,
        9000.0,
        2500.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let stops = palette(p_str(p, "palette"));
        let (lo, hi) = (p_f32(p, "low"), p_f32(p, "high"));
        let range = (hi - lo).max(1e-6);
        let m = opt_field(inputs, 1).cloned();
        Ok(vec![Value::Colour(Arc::new(ColourField::from_fn(
            ctx.w,
            ctx.h,
            ctx.extent,
            |x, y| {
                let t = (src.get(x, y) - lo) / range;
                let c = ramp(&stops, t);
                let a = m.as_ref().map(|m| m.get(x, y)).unwrap_or(1.0);
                [c[0], c[1], c[2], a]
            },
        )))])
    }
);

/// Lambert hillshade; used for thumbnails too (see `hillshade_field`).
pub fn hillshade_field(
    src: &tir_core::Field,
    azimuth_deg: f32,
    altitude_deg: f32,
) -> tir_core::Field {
    let az = azimuth_deg.to_radians();
    let alt = altitude_deg.to_radians();
    let l = [az.cos() * alt.cos(), az.sin() * alt.cos(), alt.sin()];
    let mpp = src.extent.metres_per_px(src.w).max(1e-6);
    tir_core::Field::from_fn(src.w, src.h, src.extent, |x, y| {
        let (xi, yi) = (x as i64, y as i64);
        let dx = (src.get_clamped(xi + 1, yi) - src.get_clamped(xi - 1, yi)) / (2.0 * mpp);
        let dy = (src.get_clamped(xi, yi + 1) - src.get_clamped(xi, yi - 1)) / (2.0 * mpp);
        let n = [-dx, -dy, 1.0];
        let len = (n[0] * n[0] + n[1] * n[1] + 1.0).sqrt();
        ((n[0] * l[0] + n[1] * l[1] + n[2] * l[2]) / len).clamp(0.0, 1.0)
    })
}

node!(
    Hillshade,
    NodeSchema::new(
        "hillshade",
        "Hillshade",
        "Colour",
        "Lights the terrain from a chosen sun direction, as a grey mask."
    )
    .synonyms(&["shade", "light", "sun", "shadow", "relief"])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(ParamSchema::float(
        "azimuth",
        "Sun direction",
        "Compass direction of the sun (0 = east, 90 = north).",
        Unit::Degrees,
        0.0,
        360.0,
        315.0
    ))
    .param(ParamSchema::float(
        "altitude",
        "Sun height",
        "Angle of the sun above the horizon.",
        Unit::Degrees,
        1.0,
        90.0,
        45.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        Ok(vec![mask(hillshade_field(
            src,
            p_f32(p, "azimuth"),
            p_f32(p, "altitude"),
        ))])
    }
);

node!(
    SplatMixer,
    NodeSchema::new("splat_mixer", "Splat Mixer", "Colour", "Mixes up to four masks into paint layers for a game engine, each with its own colour for preview.")
        .synonyms(&["weightmap", "paint layers", "material", "layers", "unreal"])
        .input(PinSchema::new("height", DataKind::Height))
        .input(PinSchema::optional("grass", DataKind::Mask))
        .input(PinSchema::optional("rock", DataKind::Mask))
        .input(PinSchema::optional("snow", DataKind::Mask))
        .input(PinSchema::optional("sand", DataKind::Mask))
        .output(PinSchema::new("colour", DataKind::Colour))
        .output(PinSchema::new("grass", DataKind::Mask))
        .output(PinSchema::new("rock", DataKind::Mask))
        .output(PinSchema::new("snow", DataKind::Mask))
        .output(PinSchema::new("sand", DataKind::Mask)),
    |ctx, inputs, p| {
        let base = input_field(inputs, 0, "height")?;
        let colours = [[0.25, 0.45, 0.18], [0.45, 0.42, 0.40], [0.95, 0.96, 1.0], [0.85, 0.75, 0.50]];
        let masks: Vec<tir_core::Field> = (1..=4)
            .map(|i| opt_field(inputs, i).map(|f| (**f).clone()).unwrap_or_else(|| tir_core::Field::new(ctx.w, ctx.h, ctx.extent)))
            .collect();
        // Normalise so weights sum to 1 where any mask is set; the first layer fills the rest.
        let mut normalised: Vec<tir_core::Field> = masks.clone();
        for i in 0..base.data.len() {
            let sum: f32 = masks.iter().map(|m| m.data[i]).sum();
            if sum > 1.0 {
                for m in normalised.iter_mut() {
                    m.data[i] /= sum;
                }
            } else {
                normalised[0].data[i] += 1.0 - sum;
            }
        }
        let colour = ColourField::from_fn(ctx.w, ctx.h, ctx.extent, |x, y| {
            let i = (y * ctx.w + x) as usize;
            let mut c = [0.0f32; 3];
            for (m, col) in normalised.iter().zip(&colours) {
                for k in 0..3 {
                    c[k] += m.data[i] * col[k];
                }
            }
            [c[0], c[1], c[2], 1.0]
        });
        let mut out = vec![Value::Colour(Arc::new(colour))];
        out.extend(normalised.into_iter().map(|m| mask(m.map(|v| v.clamp(0.0, 1.0)))));
        Ok(out)
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramp_interpolates() {
        let s = palette("greyscale");
        assert_eq!(ramp(&s, 0.5), [0.5; 3]);
        assert_eq!(ramp(&s, 2.0), [1.0; 3]);
    }
}
