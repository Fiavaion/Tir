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
    .param(
        ParamSchema::enumeration(
            "palette",
            "Palette",
            "Colour set to use.",
            &["temperate", "desert", "arctic", "volcanic", "greyscale"],
            0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "low",
            "Lowest colour at",
            "Height mapped to the first colour.",
            Unit::Metres,
            -5000.0,
            9000.0,
            0.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "high",
            "Highest colour at",
            "Height mapped to the last colour.",
            Unit::Metres,
            -5000.0,
            9000.0,
            2500.0
        )
        .key()
    ),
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
    .param(
        ParamSchema::float(
            "azimuth",
            "Sun direction",
            "Compass direction of the sun (0 = east, 90 = north).",
            Unit::Degrees,
            0.0,
            360.0,
            315.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "altitude",
            "Sun height",
            "Angle of the sun above the horizon.",
            Unit::Degrees,
            1.0,
            90.0,
            45.0
        )
        .key()
    ),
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
    NodeSchema::new("splat_mixer", "Splat Mixer", "Colour", "Mixes up to four masks (grass, rock, snow, sand) into paint layers for a game engine, coloured as Surface Colour paints them. Where no mask is set the grass layer fills.")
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
        let colours = [GRASS_SRGB, ROCK_SRGB, SNOW_SRGB, SAND_SRGB].map(lin);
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

    fn layer(name: &str) -> usize {
        SURFACE_LAYERS.iter().position(|n| *n == name).unwrap()
    }

    #[test]
    fn paint_layers_sum_to_one_and_land_where_the_colours_do() {
        let e = tir_core::Extent::square(1000.0);
        // Left half: flat lowland at 0 m. Right half: a cliff far steeper than the rock angle.
        let h = tir_core::Field::from_fn(32, 32, e, |x, _| {
            if x < 16 { 0.0 } else { (x - 15) as f32 * 200.0 }
        });
        let flow =
            tir_core::Field::from_fn(32, 32, e, |x, y| f32::from((3..=5).contains(&x) && y > 2));
        let sand = tir_core::Field::from_fn(32, 32, e, |x, y| f32::from(x < 8 && y > 24));
        let l = surface_layers(
            &h,
            "temperate",
            Some(1.0e9),
            Some(&flow),
            None,
            None,
            Some(&sand),
            7,
            1.0,
            None,
        );
        assert_eq!(l.len(), SURFACE_LAYERS.len());
        for i in 0..32 * 32 {
            let sum: u32 = l.iter().map(|m| u32::from(m[i])).sum();
            assert!((251..=259).contains(&sum), "pixel {i}: {sum}");
        }
        let at = |name: &str, x: usize, y: usize| l[layer(name)][y * 32 + x];
        assert!(at("Grass", 10, 10) > 200, "flat lowland is grass");
        assert!(at("Rock", 24, 10) > 128, "the cliff is rock");
        assert!(at("Sand", 3, 28) > 200, "the sand mask is sand");
        assert!(at("Riverbed", 4, 10) > 30, "the channel is wet");
        assert!(at("Riverbed", 10, 10) == 0 && at("Snow", 10, 10) == 0);
    }

    #[test]
    fn snow_layer_follows_the_snow_line_and_the_node_settings() {
        let e = tir_core::Extent::square(1000.0);
        let h = tir_core::Field::from_fn(16, 16, e, |x, y| 3000.0 + (x + y) as f32 * 0.01);
        let snowy = surface_layers(
            &h,
            "alpine",
            Some(1000.0),
            None,
            None,
            None,
            None,
            7,
            1.0,
            None,
        );
        assert!(snowy[layer("Snow")].iter().all(|&v| v > 240));
        // The node's default snow line (9000) means no snow at all.
        let reg = crate::registry();
        let p = reg.schema("surface_colour").unwrap().default_params();
        let none = surface_layers_for_node(&h, &p, [None; 4]);
        assert!(none[layer("Snow")].iter().all(|&v| v == 0));
    }

    #[test]
    fn snow_lies_lower_on_shaded_faces_and_ends_in_a_crisp_edge() {
        // Two 20° faces, 50 m below the snow line at their middle: one turned north (rising
        // towards +y), one south.
        let e = tir_core::Extent::square(1000.0);
        let rise = 20f32.to_radians().tan() * 1000.0 / 64.0;
        let face = |dir: f32| {
            tir_core::Field::from_fn(64, 64, e, move |_, y| {
                1950.0 + dir * (y as f32 - 31.5) * rise
            })
        };
        let snow = |h: &tir_core::Field| {
            let l = surface_layers(
                h,
                "alpine",
                Some(2000.0),
                None,
                None,
                None,
                None,
                7,
                0.0,
                None,
            );
            l[layer("Snow")].clone()
        };
        let (north, south) = (snow(&face(1.0)), snow(&face(-1.0)));
        let share = |s: &[u8]| s.iter().filter(|&&v| v > 128).count() as f32 / s.len() as f32;
        assert!(
            share(&north) > share(&south) + 0.2,
            "north {} south {}",
            share(&north),
            share(&south)
        );
        // The edge is a few metres of height, not a haze: few pixels are part-covered.
        let part = north.iter().filter(|&&v| v > 25 && v < 230).count();
        assert!(part <= 3 * 64, "{part} part-covered pixels");
    }

    fn cook(
        node: &dyn NodeImpl,
        w: u32,
        e: tir_core::Extent,
        inputs: &[Option<Value>],
        p: &Params,
    ) -> Vec<Value> {
        let cancel = tir_core::CancelToken::new();
        let ctx = CookCtx {
            w,
            h: w,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        node.cook(&ctx, inputs, p).unwrap()
    }

    #[test]
    fn gradient_map_runs_from_the_first_to_the_last_colour_and_carries_the_mask() {
        let e = tir_core::Extent::square(100.0);
        let h = Value::Height(Arc::new(tir_core::Field::from_fn(9, 9, e, |x, _| {
            x as f32 * 100.0
        })));
        let mut p = GradientMap.schema().default_params();
        p.insert(
            "palette".into(),
            tir_core::ParamValue::Enum("greyscale".into()),
        );
        p.insert("low".into(), tir_core::ParamValue::Float(0.0));
        p.insert("high".into(), tir_core::ParamValue::Float(800.0));
        let out = cook(&GradientMap, 9, e, &[Some(h.clone()), None], &p);
        let Value::Colour(c) = &out[0] else {
            panic!("colour")
        };
        assert_eq!(c.data[0], [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(c.data[8], [1.0, 1.0, 1.0, 1.0]);
        assert!((c.data[4][0] - 0.5).abs() < 1e-5);
        // A wired mask becomes the alpha.
        let m = Value::Mask(Arc::new(tir_core::Field::from_fn(9, 9, e, |_, _| 0.25)));
        let out = cook(&GradientMap, 9, e, &[Some(h), Some(m)], &p);
        let Value::Colour(c) = &out[0] else {
            panic!("colour")
        };
        assert!(c.data.iter().all(|px| px[3] == 0.25));
    }

    #[test]
    fn hillshade_is_brighter_facing_the_sun_than_away_from_it() {
        let e = tir_core::Extent::square(1000.0);
        // Rises towards +x: the slope faces west (away from an eastern sun).
        let h = Value::Height(Arc::new(tir_core::Field::from_fn(17, 17, e, |x, _| {
            x as f32 * 30.0
        })));
        let mut p = Hillshade.schema().default_params();
        p.insert("azimuth".into(), tir_core::ParamValue::Float(0.0));
        let east = cook(
            &Hillshade,
            17,
            e,
            std::slice::from_ref(&Some(h.clone())),
            &p,
        );
        p.insert("azimuth".into(), tir_core::ParamValue::Float(180.0));
        let west = cook(&Hillshade, 17, e, &[Some(h)], &p);
        let at = |v: &[Value]| v[0].field().unwrap().get(8, 8);
        // The slope rises to the east, so it faces west: a western sun lights it.
        assert!(
            at(&west) > at(&east) + 0.2,
            "{} vs {}",
            at(&west),
            at(&east)
        );
        assert!(at(&east) >= 0.0 && at(&west) <= 1.0);
    }

    #[test]
    fn splat_mixer_weights_sum_to_one_and_use_the_surface_layer_colours() {
        let e = tir_core::Extent::square(100.0);
        let n = 8;
        let field =
            |v: f32| Value::Mask(Arc::new(tir_core::Field::from_fn(n, n, e, move |_, _| v)));
        let base = Value::Height(Arc::new(tir_core::Field::new(n, n, e)));
        // Rock and snow both fully on: each takes half; grass and sand are empty.
        let out = cook(
            &SplatMixer,
            n,
            e,
            &[
                Some(base.clone()),
                None,
                Some(field(1.0)),
                Some(field(1.0)),
                None,
            ],
            &Params::new(),
        );
        let w = |i: usize| out[i].field().unwrap().data[0];
        assert_eq!((w(1), w(2), w(3), w(4)), (0.0, 0.5, 0.5, 0.0));
        let Value::Colour(c) = &out[0] else {
            panic!("colour")
        };
        let (rock, snow) = (lin(ROCK_SRGB), lin(SNOW_SRGB));
        for k in 0..3 {
            assert!((c.data[0][k] - 0.5 * (rock[k] + snow[k])).abs() < 1e-5);
        }
        // With no masks the first layer (grass) fills.
        let out = cook(
            &SplatMixer,
            n,
            e,
            &[Some(base), None, None, None, None],
            &Params::new(),
        );
        assert_eq!(out[1].field().unwrap().data[0], 1.0);
        // The output names are the surface model's layers, lower case.
        let names: Vec<&str> = SplatMixer.schema().outputs[1..]
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        let layers: Vec<String> = [GRASS, ROCK, SNOW, SAND]
            .iter()
            .map(|&i| SURFACE_LAYERS[i].to_lowercase())
            .collect();
        assert_eq!(names, layers);
    }

    #[test]
    fn old_projects_keep_their_snow_and_sea_through_the_new_switches() {
        use tir_core::ParamValue::Float;
        let s = SurfaceColour.schema();
        let mut old = Params::new();
        old.insert("snow_line".into(), Float(9000.0));
        old.insert("sea_level".into(), Float(-9999.0));
        let n = s.normalise_params(&old);
        assert!(!n["snow"].as_bool() && !n["sea"].as_bool());
        let mut old = Params::new();
        old.insert("snow_line".into(), Float(2200.0));
        old.insert("sea_level".into(), Float(40.0));
        let n = s.normalise_params(&old);
        assert!(n["snow"].as_bool() && n["sea"].as_bool());
        assert_eq!(
            (n["snow_line"].as_f32(), n["sea_level"].as_f32()),
            (2200.0, 40.0)
        );
        // Switches saved in the new form win over the levels.
        let mut new = Params::new();
        new.insert("snow".into(), tir_core::ParamValue::Bool(false));
        new.insert("snow_line".into(), Float(100.0));
        assert!(!s.normalise_params(&new)["snow"].as_bool());
        // A new node has neither.
        let d = s.default_params();
        assert!(!d["snow"].as_bool() && !d["sea"].as_bool());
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
    /// Loose sand (dunes and beaches), and the darker, redder sand of slip faces and troughs.
    sand: [f32; 3],
    sand_shade: [f32; 3],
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
        // Coastal dune grassland and heath: dull olive and straw, greener in damp slacks.
        "coastal" => (
            [0.40, 0.41, 0.28],
            [0.48, 0.46, 0.34],
            [0.55, 0.52, 0.42],
            ROCK_SRGB,
            [0.19, 0.18, 0.17],
            [0.24, 0.30, 0.17],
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
            GRASS_SRGB,
            [0.40, 0.41, 0.19],
            [0.47, 0.44, 0.38],
            ROCK_SRGB,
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
    // Desert sand is warm ochre, iron-stained; coastal and other sand pale quartz.
    let (sand, sand_shade) = match name {
        "desert" => ([0.86, 0.60, 0.35], [0.68, 0.40, 0.23]),
        "coastal" => ([0.76, 0.66, 0.47], [0.62, 0.53, 0.38]),
        _ => (SAND_SRGB, [0.68, 0.60, 0.46]),
    };
    Palette {
        veg,
        scree_at,
        rock_at,
        fields: matches!(name, "temperate" | "alpine"),
        sand: lin(sand),
        sand_shade: lin(sand_shade),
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

/// Distance at which `snow_cover` compares the ground around a cell with the cell, to find
/// hollows that hold snow and crests the wind scours (metres).
const SNOW_HOLLOW_M: f32 = 60.0;

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Paint layers of the surface model, as Unreal paint-layer (weightmap) names. Every pixel's
/// weights over these layers sum to 1.
pub const SURFACE_LAYERS: [&str; 7] =
    ["Grass", "Soil", "Scree", "Rock", "Riverbed", "Snow", "Sand"];
/// Preview colours (sRGB) of the four layers Surface Colour and Splat Mixer both paint, so the
/// two nodes show the same grass, rock, snow and sand.
const GRASS_SRGB: [f32; 3] = [0.22, 0.36, 0.12];
const ROCK_SRGB: [f32; 3] = [0.34, 0.31, 0.28];
const SNOW_SRGB: [f32; 3] = [0.85, 0.87, 0.92];
const SAND_SRGB: [f32; 3] = [0.80, 0.72, 0.56];
const GRASS: usize = 0;
const SOIL: usize = 1;
const SCREE: usize = 2;
const ROCK: usize = 3;
const RIVERBED: usize = 4;
const SNOW: usize = 5;
const SAND: usize = 6;

/// What the surface model does at a pixel: pull the surface `t` of the way towards a layer's
/// colour, or shade it. The colour brush mixes colours; the weight brush tracks how much of
/// each layer is showing, so paint layers and colours come from one model.
trait Brush {
    fn mix(&mut self, layer: usize, colour: [f32; 3], t: f32);
    fn shade(&mut self, f: f32);
}

struct ColourBrush([f32; 3]);

impl Brush for ColourBrush {
    fn mix(&mut self, _layer: usize, colour: [f32; 3], t: f32) {
        self.0 = mix3(self.0, colour, t);
    }
    fn shade(&mut self, f: f32) {
        self.0 = [self.0[0] * f, self.0[1] * f, self.0[2] * f];
    }
}

/// Starts as all Grass (the colour brush starts at the low colour).
struct WeightBrush([f32; SURFACE_LAYERS.len()]);

impl Brush for WeightBrush {
    fn mix(&mut self, layer: usize, _colour: [f32; 3], t: f32) {
        let t = t.clamp(0.0, 1.0);
        for w in self.0.iter_mut() {
            *w *= 1.0 - t;
        }
        self.0[layer] += t;
    }
    fn shade(&mut self, _f: f32) {}
}

/// The slope / height / wetness surface model, set up once per field.
struct SurfaceModel<'a> {
    height: &'a tir_core::Field,
    pal: Palette,
    sand: [f32; 3],
    wet_sand: [f32; 3],
    snow: [f32; 3],
    span: f32,
    lo: f32,
    snow_line: f32,
    flow: Option<tir_core::Field>,
    deposit: Option<&'a tir_core::Field>,
    wear: Option<&'a tir_core::Field>,
    bare_sand: Option<&'a tir_core::Field>,
    seed: u32,
    variation: f32,
    sea_level_m: Option<f32>,
}

impl<'a> SurfaceModel<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        height: &'a tir_core::Field,
        biome: &str,
        snow_line_m: Option<f32>,
        flow: Option<&tir_core::Field>,
        deposit: Option<&'a tir_core::Field>,
        wear: Option<&'a tir_core::Field>,
        bare_sand: Option<&'a tir_core::Field>,
        seed: u32,
        variation: f32,
        sea_level_m: Option<f32>,
    ) -> Self {
        let pal = biome_palette(biome);
        let sand = pal.sand;
        let (lo, hi) = height.min_max();
        // Height bands are measured from the shore when there is a sea: the sea floor is not land.
        let lo = sea_level_m.map_or(lo, |s| lo.max(s).min(hi));
        let span = (hi - lo).max(1.0);
        let snow_line = snow_line_m.unwrap_or(if pal.snow_share > 1.0 {
            1e9
        } else {
            lo + span * pal.snow_share
        });
        // Flow is a thin line per cell; a 3×3 mean keeps channels continuous at preview resolution.
        let flow = flow.map(|m| {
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
        SurfaceModel {
            height,
            pal,
            sand,
            wet_sand: lin([0.52, 0.44, 0.33]),
            snow: lin(SNOW_SRGB),
            span,
            lo,
            snow_line,
            flow,
            deposit,
            wear,
            bare_sand,
            seed,
            variation,
            sea_level_m,
        }
    }

    /// How much snow lies at a pixel (0..1). The line drops on shaded (north-facing, towards −y)
    /// faces and in hollows such as cirques, rises a little on sunny faces and crests, and is
    /// broken into patches below it by noise in world coordinates. The edge itself is a narrow
    /// band, so snow ends crisply instead of fading out like haze. Steep rock sheds it, less so
    /// well above the line.
    fn snow_cover(&self, x: u32, y: u32, hm: f32, slope: f32, p: [f32; 2]) -> f32 {
        let height = self.height;
        let mpp = height.extent.metres_per_px(height.w).max(1e-6);
        let (xi, yi) = (x as i64, y as i64);
        let at = |dx: i64, dy: i64| height.get_clamped(xi + dx, yi + dy);
        let gx = (at(1, 0) - at(-1, 0)) / (2.0 * mpp);
        let gy = (at(0, 1) - at(0, -1)) / (2.0 * mpp);
        // About sin(slope) on a face turned north, minus that on one turned south.
        let north = gy / (1.0 + gx * gx + gy * gy).sqrt();
        // Hollow (+) or crest (−): how far the ground around lies above the cell, in metres.
        let k = (SNOW_HOLLOW_M / mpp).round().max(1.0) as i64;
        let hollow = ((at(k, 0) + at(-k, 0) + at(0, k) + at(0, -k)) * 0.25 - hm).clamp(-30.0, 30.0);
        let seed = self.seed ^ 0x5e0;
        let patches = (crate::noise::gradient(p[0] / 700.0, p[1] / 700.0, seed) * 0.5
            + crate::noise::gradient(p[0] / 180.0, p[1] / 180.0, seed ^ 0x51) * 0.3
            + crate::noise::gradient(p[0] / 45.0, p[1] / 45.0, seed ^ 0x52) * 0.2)
            * 0.5
            + 0.5;
        let v = self.variation;
        let line = self.snow_line - north.max(0.0) * 300.0 + (-north).max(0.0) * 60.0
            - hollow * if hollow > 0.0 { 4.0 } else { 2.0 }
            + v * (40.0 - 220.0 * patches.clamp(0.0, 1.0));
        let lies = smoothstep(line - 6.0, line + 6.0, hm);
        let steepest = 0.62 + 0.15 * smoothstep(0.0, 500.0, hm - line);
        let fine = crate::noise::gradient(p[0] / 25.0, p[1] / 25.0, seed ^ 0x53) * 0.06 * v;
        lies * (1.0 - smoothstep(steepest, steepest + 0.1, slope + fine))
    }

    /// One pixel, in painting order. `b` starts at the low (Grass) colour.
    fn paint<B: Brush>(&self, x: u32, y: u32, b: &mut B) {
        let (pal, seed, variation) = (&self.pal, self.seed, self.variation);
        let height = self.height;
        let (w, h) = (height.w, height.h);
        let p = height.extent.world_at(x, y, w, h);
        let hm = height.get(x, y);
        let slope = height.slope_deg(x, y).to_radians();
        let t = (hm - self.lo) / self.span;
        let n1 = (crate::noise::gradient(p[0] * 0.004, p[1] * 0.004, seed) * 0.6
            + crate::noise::gradient(p[0] * 0.02, p[1] * 0.02, seed ^ 0x9e37) * 0.4)
            * 0.5
            + 0.5;
        let fine = crate::noise::gradient(p[0] * 0.08, p[1] * 0.08, seed ^ 0x1234) * 0.5 + 0.5;
        let dep = self.deposit.map(|m| m.get(x, y)).unwrap_or(0.0);
        let wr = self.wear.map(|m| m.get(x, y)).unwrap_or(0.0);
        let fl = self.flow.as_ref().map(|m| m.get(x, y)).unwrap_or(0.0);
        b.mix(
            SOIL,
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
            b.shade(0.94 + 0.12 * id * variation);
            b.mix(
                GRASS,
                ochre,
                smoothstep(0.7, 0.85, id2) * 0.3 * gentle * variation,
            );
            b.mix(
                GRASS,
                dark,
                smoothstep(0.8, 0.92, id) * 0.45 * gentle * variation,
            );
        }
        // Deposits are soil: keep them in the low colour. Wear exposes rock.
        b.mix(GRASS, pal.low, dep * 0.6);
        b.mix(
            SCREE,
            pal.scree,
            smoothstep(
                pal.scree_at,
                pal.scree_at + 0.2,
                slope + (n1 - 0.5) * 0.15 * variation,
            ),
        );
        b.mix(
            ROCK,
            pal.rock,
            smoothstep(
                pal.rock_at,
                pal.rock_at + 0.25,
                slope + ((n1 - 0.5) * 0.25 + (fine - 0.5) * 0.12) * variation,
            ) + wr * 0.5,
        );
        b.mix(ROCK, pal.dark, smoothstep(0.95, 1.3, slope) * 0.5);
        // Channels are darker and wetter; valley floors a little lusher.
        let channel = smoothstep(0.55, 1.0, fl);
        let floor = smoothstep(0.3, 0.6, fl) * (1.0 - smoothstep(0.3, 0.6, slope));
        b.mix(GRASS, pal.low, floor * 0.5);
        b.mix(RIVERBED, pal.wet, channel * 0.6);
        if self.snow_line < 1e8 {
            // Close to and above the line the ground between the snow is stony, not meadow.
            b.mix(
                SCREE,
                pal.scree,
                smoothstep(self.snow_line - 300.0, self.snow_line - 50.0, hm) * 0.7,
            );
            b.mix(SNOW, self.snow, self.snow_cover(x, y, hm, slope, p));
        }
        // Bare sand where the caller says so (dune crests, blowouts), whatever the biome. Slip
        // faces and the low ground between dunes are a little darker and redder.
        if let Some(m) = self.bare_sand {
            let s = m.get(x, y).clamp(0.0, 1.0);
            let shade = (0.6 * smoothstep(0.35, 0.6, slope)
                + 0.45 * (1.0 - smoothstep(0.05, 0.5, t)))
            .clamp(0.0, 1.0);
            let sand = mix3(self.sand, self.pal.sand_shade, shade);
            let tone = 0.94 + 0.12 * n1;
            b.mix(SAND, [sand[0] * tone, sand[1] * tone, sand[2] * tone], s);
        }
        if let Some(sea) = self.sea_level_m {
            // Beach: a sand band just above the water, wider on gentle ground; wet at the edge.
            let gentle = 1.0 - smoothstep(0.15, 0.4, slope);
            // Scaled by the relief so a flat plain is not all beach.
            let width = (self.span * 0.006).clamp(2.0, 12.0) * (0.4 + 0.6 * gentle);
            let beach = smoothstep(sea - 2.0, sea + 1.0, hm)
                * (1.0 - smoothstep(sea + width, sea + width * 2.0, hm));
            let bb = beach * (0.4 + 0.6 * gentle);
            b.mix(SAND, self.sand, bb);
            b.mix(
                SAND,
                self.wet_sand,
                smoothstep(sea + 3.0, sea - 1.0, hm) * beach,
            );
        }
        b.shade(0.9 + 0.2 * fine * variation);
    }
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
    let m = SurfaceModel::new(
        height,
        biome,
        snow_line_m,
        flow,
        deposit,
        wear,
        bare_sand,
        seed,
        variation,
        sea_level_m,
    );
    ColourField::from_fn(height.w, height.h, height.extent, |x, y| {
        let mut b = ColourBrush(m.pal.low);
        m.paint(x, y, &mut b);
        [b.0[0], b.0[1], b.0[2], 1.0]
    })
}

/// The same model as `surface_colour`, as paint-layer weights: one 8-bit image per entry of
/// `SURFACE_LAYERS` (row-major, the height's size). Weights at a pixel sum to 255 give or
/// take rounding, so a game engine's weight blending shows what the colour preview shows.
#[allow(clippy::too_many_arguments)]
pub fn surface_layers(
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
) -> Vec<Vec<u8>> {
    use rayon::prelude::*;
    const N: usize = SURFACE_LAYERS.len();
    let m = SurfaceModel::new(
        height,
        biome,
        snow_line_m,
        flow,
        deposit,
        wear,
        bare_sand,
        seed,
        variation,
        sea_level_m,
    );
    let w = height.w as usize;
    let mut px = vec![[0u8; N]; w * height.h as usize];
    px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, out) in row.iter_mut().enumerate() {
            let mut b = WeightBrush([0.0; N]);
            b.0[GRASS] = 1.0;
            m.paint(x as u32, y as u32, &mut b);
            for (o, v) in out.iter_mut().zip(b.0) {
                *o = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    });
    (0..N).map(|k| px.iter().map(|p| p[k]).collect()).collect()
}

/// `surface_colour` node settings: (biome, snow line, seed, variation, sea level).
fn surface_settings(p: &Params) -> (&str, Option<f32>, u32, f32, Option<f32>) {
    // With Snow off the line sits out of reach (the biome default only applies to the
    // viewport's look).
    let snow = Some(if p_bool(p, "snow") {
        p_f32(p, "snow_line")
    } else {
        1.0e9
    });
    (
        p_str(p, "biome"),
        snow,
        p_seed(p, "seed"),
        p_f32(p, "variation"),
        p_bool(p, "sea").then(|| p_f32(p, "sea_level")),
    )
}

/// Surface Colour once had no Snow and Sea switches: a snow line of 9000 meant no snow and a
/// sea level of -9999 meant no sea. Params saved that way get the switches that say the same,
/// and a real line or level turns its switch on.
fn migrate_surface_colour(old: &Params) -> Params {
    use tir_core::ParamValue::{Bool, Float};
    let mut p = old.clone();
    if !p.contains_key("snow")
        && let Some(line) = p.get("snow_line").map(|v| v.as_f32())
    {
        let none = line >= 8999.0;
        p.insert("snow".into(), Bool(!none));
        if none {
            p.insert("snow_line".into(), Float(SNOW_LINE_DEFAULT_M));
        }
    }
    if !p.contains_key("sea")
        && let Some(level) = p.get("sea_level").map(|v| v.as_f32())
    {
        let none = level <= -9998.0;
        p.insert("sea".into(), Bool(!none));
        if none {
            p.insert("sea_level".into(), Float(0.0));
        }
    }
    p
}

/// The snow line a Surface Colour node starts with (used once Snow is switched on).
const SNOW_LINE_DEFAULT_M: f32 = 3000.0;

/// Paint layers for a `surface_colour` node with these parameters and inputs (the node's
/// optional masks in pin order: flow, deposit, wear, sand).
pub fn surface_layers_for_node(
    height: &tir_core::Field,
    p: &Params,
    masks: [Option<&tir_core::Field>; 4],
) -> Vec<Vec<u8>> {
    let (biome, snow, seed, variation, sea) = surface_settings(p);
    let [flow, deposit, wear, sand] = masks;
    surface_layers(
        height, biome, snow, flow, deposit, wear, sand, seed, variation, sea,
    )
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
    .migrate(migrate_surface_colour)
    .param(ParamSchema::enumeration(
        "biome",
        "Biome",
        "Which climate the colours come from.",
        &["temperate", "alpine", "desert", "volcanic", "arctic", "barren", "coastal"],
        0
    ).key())
    .param(ParamSchema::boolean(
        "snow",
        "Snow cover",
        "Lay snow above the snow line.",
        false
    ))
    .param(ParamSchema::float(
        "snow_line",
        "Snow line",
        "Height above which snow lies on gentle slopes. Used while Snow cover is on.",
        Unit::Metres,
        -1000.0,
        9000.0,
        SNOW_LINE_DEFAULT_M
    ).key())
    .param(ParamSchema::float(
        "variation",
        "Variation",
        "How much the colours are broken up by patches and streaks.",
        Unit::Ratio,
        0.0,
        2.0,
        1.0
    ).key())
    .param(ParamSchema::seed_with("seed", "Pattern of the colour patches.", 7))
    .param(ParamSchema::boolean(
        "sea",
        "Sandy shore",
        "Give the shore a sandy beach just above the sea level.",
        false
    ))
    .param(ParamSchema::float(
        "sea_level",
        "Sea level",
        "Height of the sea, for a sandy shore just above it. Used while Sandy shore is on.",
        Unit::Metres,
        -5000.0,
        9000.0,
        0.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let (biome, snow, seed, variation, sea) = surface_settings(p);
        let c = surface_colour(
            src,
            biome,
            snow,
            opt_field(inputs, 1).map(|f| &**f),
            opt_field(inputs, 2).map(|f| &**f),
            opt_field(inputs, 3).map(|f| &**f),
            opt_field(inputs, 4).map(|f| &**f),
            seed,
            variation,
            sea,
        );
        Ok(vec![Value::Colour(Arc::new(c))])
    }
);
