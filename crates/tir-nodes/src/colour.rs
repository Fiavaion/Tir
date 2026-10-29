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
    r.register(SurfaceColour);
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
    fn sand_mask_paints_bare_sand_and_absent_mask_changes_nothing() {
        let e = tir_core::Extent::square(1000.0);
        let h = tir_core::Field::from_fn(16, 16, e, |x, y| (x * 7 + y * 3) as f32);
        let none = surface_colour(&h, "temperate", None, None, None, None, None, 7, 1.0, None);
        let zero = tir_core::Field::from_fn(16, 16, e, |_, _| 0.0);
        let with_zero = surface_colour(
            &h,
            "temperate",
            None,
            None,
            None,
            None,
            Some(&zero),
            7,
            1.0,
            None,
        );
        assert_eq!(none.data, with_zero.data);
        let one = tir_core::Field::from_fn(16, 16, e, |_, _| 1.0);
        let sandy = surface_colour(
            &h,
            "temperate",
            None,
            None,
            None,
            None,
            Some(&one),
            7,
            1.0,
            None,
        );
        let c = sandy.data[8 * 16 + 8];
        // Sand is warm and pale: red above green above blue, unlike grass.
        assert!(c[0] > c[1] && c[1] > c[2], "{c:?}");
        let g = none.data[8 * 16 + 8];
        assert!(g[1] > g[0], "grass is green: {g:?}");
    }

    #[test]
    fn ramp_interpolates() {
        let s = palette("greyscale");
        assert_eq!(ramp(&s, 0.5), [0.5; 3]);
        assert_eq!(ramp(&s, 2.0), [1.0; 3]);
    }
}

/// Biome palette for `surface_colour`: sRGB colours converted to linear once.
struct Palette {
    low: [f32; 3],
    mid: [f32; 3],
    scree: [f32; 3],
    rock: [f32; 3],
    dark: [f32; 3],
    wet: [f32; 3],
    snow_share: f32,
    /// Share of the height span over which the low (vegetated/soil) colour fades to the upland colour.
    veg: (f32, f32),
    /// Slope (radians) where scree starts and where bare rock starts.
    scree_at: f32,
    rock_at: f32,
    /// Patchwork of fields and woods on the lowlands.
    fields: bool,
}

fn lin(c: [f32; 3]) -> [f32; 3] {
    [c[0].powf(2.2), c[1].powf(2.2), c[2].powf(2.2)]
}

fn biome_palette(name: &str) -> Palette {
    let (low, mid, scree, rock, dark, wet, snow_share) = match name {
        "alpine" => (
            [0.28, 0.37, 0.16],
            [0.42, 0.38, 0.24],
            [0.35, 0.32, 0.28],
            [0.25, 0.23, 0.21],
            [0.20, 0.19, 0.18],
            [0.25, 0.27, 0.22],
            0.74,
        ),
        "desert" => (
            [0.72, 0.55, 0.36],
            [0.66, 0.44, 0.27],
            [0.58, 0.36, 0.22],
            [0.52, 0.26, 0.15],
            [0.30, 0.16, 0.11],
            [0.42, 0.32, 0.22],
            2.0,
        ),
        "volcanic" => (
            [0.22, 0.32, 0.13],
            [0.27, 0.22, 0.16],
            [0.24, 0.17, 0.13],
            [0.14, 0.12, 0.11],
            [0.07, 0.06, 0.06],
            [0.12, 0.11, 0.09],
            2.0,
        ),
        // Bare regolith: the Moon, Mars, ash plains. No soil, no vegetation, no snow.
        "barren" => (
            [0.40, 0.38, 0.35],
            [0.36, 0.34, 0.31],
            [0.30, 0.28, 0.26],
            [0.24, 0.22, 0.20],
            [0.12, 0.11, 0.10],
            [0.28, 0.26, 0.24],
            2.0,
        ),
        "arctic" => (
            [0.55, 0.58, 0.60],
            [0.45, 0.45, 0.44],
            [0.40, 0.40, 0.40],
            [0.28, 0.27, 0.27],
            [0.15, 0.15, 0.16],
            [0.22, 0.24, 0.26],
            0.15,
        ),
        _ => (
            [0.22, 0.36, 0.12],
            [0.40, 0.41, 0.19],
            [0.47, 0.44, 0.38],
            [0.34, 0.31, 0.28],
            [0.19, 0.18, 0.17],
            [0.18, 0.22, 0.14],
            2.0,
        ),
    };
    let (scree_at, rock_at) = match name {
        // Volcanic flanks are vegetated at 30°: soil holds on ash.
        "volcanic" => (0.68f32, 0.88f32),
        _ => (0.42, 0.60),
    };
    let veg = match name {
        "volcanic" => (0.25, 0.55),
        "desert" => (0.1, 0.9),
        _ => (0.15, 0.75),
    };
    Palette {
        veg,
        scree_at,
        rock_at,
        fields: matches!(name, "temperate" | "alpine"),
        low: lin(low),
        mid: lin(mid),
        scree: lin(scree),
        rock: lin(rock),
        dark: lin(dark),
        wet: lin(wet),
        snow_share,
    }
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The slope / height / wetness colour model shared with the viewport's default look.
/// `wear`, `deposit`, `flow` are optional 0..1 masks; `snow_line_m` of `None` uses the biome.
#[allow(clippy::too_many_arguments)]
pub fn surface_colour(
    height: &tir_core::Field,
    biome: &str,
    snow_line_m: Option<f32>,
    flow: Option<&tir_core::Field>,
    deposit: Option<&tir_core::Field>,
    wear: Option<&tir_core::Field>,
    bare_sand: Option<&tir_core::Field>,
    seed: u32,
    variation: f32,
    sea_level_m: Option<f32>,
) -> ColourField {
    let pal = biome_palette(biome);
    let sand = lin([0.80, 0.72, 0.56]);
    let wet_sand = lin([0.52, 0.44, 0.33]);
    let (lo, hi) = height.min_max();
    // Height bands are measured from the shore when there is a sea: the sea floor is not land.
    let lo = sea_level_m.map_or(lo, |s| lo.max(s).min(hi));
    let span = (hi - lo).max(1.0);
    let snow_line = snow_line_m.unwrap_or(if pal.snow_share > 1.0 {
        1e9
    } else {
        lo + span * pal.snow_share
    });
    let snow = lin([0.85, 0.87, 0.92]);
    let (w, h) = (height.w, height.h);
    // Flow is a thin line per cell; a 3×3 mean keeps channels continuous at preview resolution.
    let flow_soft = flow.map(|m| {
        tir_core::Field::from_fn(m.w, m.h, m.extent, |x, y| {
            let mut sum = 0.0;
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    sum += m.get_clamped(x as i64 + dx, y as i64 + dy);
                }
            }
            sum / 9.0
        })
    });
    let flow = flow_soft.as_ref();
    ColourField::from_fn(w, h, height.extent, |x, y| {
        let p = height.extent.world_at(x, y, w, h);
        let hm = height.get(x, y);
        let slope = height.slope_deg(x, y).to_radians();
        let t = (hm - lo) / span;
        let n1 = (crate::noise::gradient(p[0] * 0.004, p[1] * 0.004, seed) * 0.6
            + crate::noise::gradient(p[0] * 0.02, p[1] * 0.02, seed ^ 0x9e37) * 0.4)
            * 0.5
            + 0.5;
        let fine = crate::noise::gradient(p[0] * 0.08, p[1] * 0.08, seed ^ 0x1234) * 0.5 + 0.5;
        let dep = deposit.map(|m| m.get(x, y)).unwrap_or(0.0);
        let wr = wear.map(|m| m.get(x, y)).unwrap_or(0.0);
        let fl = flow.map(|m| m.get(x, y)).unwrap_or(0.0);
        let mut c = mix3(
            pal.low,
            pal.mid,
            smoothstep(pal.veg.0, pal.veg.1, t + (n1 - 0.5) * 0.18 * variation),
        );
        // Lowland patchwork: fields and woods of slightly different greens and ochres on
        // gentle ground, with a soft edge so it reads as land use, not tiles.
        if pal.fields {
            // Cell edges are softened with a wobble so no straight borders show.
            let wob = crate::noise::gradient(p[0] / 150.0, p[1] / 150.0, seed ^ 0x5a) * 110.0;
            // Patch strength saturates: "variation" above 1 breaks up grass, not land use.
            let variation = variation.min(1.0);
            let (id, _) =
                crate::noise::cell_id((p[0] + wob) / 520.0, (p[1] - wob) / 520.0, seed ^ 0x77, 0.9);
            let (id2, _) = crate::noise::cell_id(
                (p[0] - wob) / 1500.0,
                (p[1] + wob) / 1500.0,
                seed ^ 0x99,
                0.8,
            );
            let gentle = 1.0 - smoothstep(0.25, 0.45, slope);
            let ochre = lin([0.50, 0.45, 0.22]);
            let dark = lin([0.15, 0.27, 0.10]);
            let shade = 0.94 + 0.12 * id * variation;
            c = [c[0] * shade, c[1] * shade, c[2] * shade];
            c = mix3(
                c,
                ochre,
                smoothstep(0.7, 0.85, id2) * 0.3 * gentle * variation,
            );
            c = mix3(
                c,
                dark,
                smoothstep(0.8, 0.92, id) * 0.45 * gentle * variation,
            );
        }
        // Deposits are soil: keep them in the low colour. Wear exposes rock.
        c = mix3(c, pal.low, dep * 0.6);
        c = mix3(
            c,
            pal.scree,
            smoothstep(
                pal.scree_at,
                pal.scree_at + 0.2,
                slope + (n1 - 0.5) * 0.15 * variation,
            ),
        );
        c = mix3(
            c,
            pal.rock,
            smoothstep(pal.rock_at, pal.rock_at + 0.25, slope) + wr * 0.5,
        );
        c = mix3(c, pal.dark, smoothstep(0.95, 1.3, slope) * 0.5);
        // Channels are darker and wetter; valley floors a little lusher.
        let channel = smoothstep(0.55, 1.0, fl);
        let floor = smoothstep(0.3, 0.6, fl) * (1.0 - smoothstep(0.3, 0.6, slope));
        c = mix3(c, pal.low, floor * 0.5);
        c = mix3(c, pal.wet, channel * 0.6);
        if snow_line < 1e8 {
            let line = snow_line + (n1 - 0.5) * 120.0 * variation;
            let sh = smoothstep(line - 60.0, line + 60.0, hm);
            let ss = 1.0 - smoothstep(0.65, 0.95, slope);
            c = mix3(c, snow, sh * ss);
        }
        // Bare sand where the caller says so (dune crests, blowouts), whatever the biome.
        if let Some(m) = bare_sand {
            let s = m.get(x, y).clamp(0.0, 1.0);
            let tone = 0.92 + 0.16 * n1;
            c = mix3(c, [sand[0] * tone, sand[1] * tone, sand[2] * tone], s);
        }
        if let Some(sea) = sea_level_m {
            // Beach: a sand band just above the water, wider on gentle ground; wet at the edge.
            let gentle = 1.0 - smoothstep(0.15, 0.4, slope);
            // Scaled by the relief so a flat plain is not all beach.
            let width = (span * 0.006).clamp(2.0, 12.0) * (0.4 + 0.6 * gentle);
            let beach = smoothstep(sea - 2.0, sea + 1.0, hm)
                * (1.0 - smoothstep(sea + width, sea + width * 2.0, hm));
            let b = beach * (0.4 + 0.6 * gentle);
            c = mix3(c, sand, b);
            c = mix3(c, wet_sand, smoothstep(sea + 3.0, sea - 1.0, hm) * beach);
        }
        let v = 0.9 + 0.2 * fine * variation;
        [c[0] * v, c[1] * v, c[2] * v, 1.0]
    })
}

node!(
    SurfaceColour,
    NodeSchema::new(
        "surface_colour",
        "Surface Colour",
        "Colour",
        "Paints the land the way it would look from the air: grass on flats, rock on cliffs, snow up high, darker in the river channels."
    )
    .beginner()
    .synonyms(&[
        "texture",
        "satellite",
        "paint",
        "colour",
        "color",
        "look",
        "biome",
        "material",
        "realistic"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("flow", DataKind::Mask))
    .input(PinSchema::optional("deposit", DataKind::Mask))
    .input(PinSchema::optional("wear", DataKind::Mask))
    .input(PinSchema::optional("sand", DataKind::Mask))
    .output(PinSchema::new("colour", DataKind::Colour))
    .param(ParamSchema::enumeration(
        "biome",
        "Biome",
        "Which climate the colours come from.",
        &["temperate", "alpine", "desert", "volcanic", "arctic", "barren"],
        0
    ))
    .param(ParamSchema::float(
        "snow_line",
        "Snow line",
        "Height above which snow lies on gentle slopes. 9000 means no snow.",
        Unit::Metres,
        -1000.0,
        9000.0,
        9000.0
    ))
    .param(ParamSchema::float(
        "variation",
        "Variation",
        "How much the colours are broken up by patches and streaks.",
        Unit::Ratio,
        0.0,
        2.0,
        1.0
    ))
    .param(ParamSchema::int("seed", "Seed", "Pattern of the colour patches.", 0, 9999, 7))
    .param(ParamSchema::float(
        "sea_level",
        "Sea level",
        "Height of the sea, for a sandy shore just above it. -9999 means no sea.",
        Unit::Metres,
        -9999.0,
        9000.0,
        -9999.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let snow = p_f32(p, "snow_line");
        // 9000 means no snow at all (the biome default only applies to the viewport's look).
        let snow = if snow >= 8999.0 { Some(1.0e9) } else { Some(snow) };
        let c = surface_colour(
            src,
            p_str(p, "biome"),
            snow,
            opt_field(inputs, 1).map(|f| &**f),
            opt_field(inputs, 2).map(|f| &**f),
            opt_field(inputs, 3).map(|f| &**f),
            opt_field(inputs, 4).map(|f| &**f),
            p_seed(p, "seed"),
            p_f32(p, "variation"),
            Some(p_f32(p, "sea_level")).filter(|v| *v > -9998.0),
        );
        Ok(vec![Value::Colour(Arc::new(c))])
    }
);
