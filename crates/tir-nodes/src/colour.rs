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

    /// Surface Colour cooked on `h` with the node defaults plus `set`; masks in pin order.
    fn paint_with(
        h: &tir_core::Field,
        set: &[(&str, tir_core::ParamValue)],
        masks: [Option<&tir_core::Field>; 4],
    ) -> (ColourField, Vec<Vec<u8>>) {
        let mut p = SurfaceColour.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        let mut inputs = vec![Some(Value::Height(Arc::new(h.clone())))];
        inputs.extend(masks.map(|m| m.map(|f| Value::Mask(Arc::new(f.clone())))));
        let out = cook(&SurfaceColour, h.w, h.extent, &inputs, &p);
        let Value::Colour(c) = &out[0] else {
            panic!("colour")
        };
        ((**c).clone(), surface_layers_for_node(h, &p, masks))
    }

    fn en(s: &str) -> tir_core::ParamValue {
        tir_core::ParamValue::Enum(s.into())
    }

    #[test]
    fn ground_colour_follows_altitude_in_metres_not_the_maps_height_range() {
        // Flat ground at 200 m; one far corner rises to 300 m on one map and 3000 m on the
        // other. Away from the corner the colour is the same: the high map does not turn ochre.
        let e = tir_core::Extent::square(4000.0);
        let map = |top: f32| {
            tir_core::Field::from_fn(
                48,
                48,
                e,
                move |x, y| if x > 44 && y > 44 { top } else { 200.0 },
            )
        };
        let set = [("biome", en("tundra"))];
        let (low, _) = paint_with(&map(300.0), &set, [None; 4]);
        let (high, _) = paint_with(&map(3000.0), &set, [None; 4]);
        for i in [5 * 48 + 5, 20 * 48 + 30, 30 * 48 + 10] {
            assert_eq!(low.data[i], high.data[i], "pixel {i}");
        }
        // Above the tree line the same flat ground is upland, not the lowland colour.
        let flat = |m: f32| tir_core::Field::from_fn(16, 16, e, move |_, _| m);
        let set = [
            ("biome", en("temperate")),
            ("fields", tir_core::ParamValue::Bool(false)),
            ("forest", tir_core::ParamValue::Float(0.0)),
            ("tree_line", tir_core::ParamValue::Float(1000.0)),
        ];
        let (lo, _) = paint_with(&flat(200.0), &set, [None; 4]);
        let (hi, _) = paint_with(&flat(1800.0), &set, [None; 4]);
        let (a, b) = (lo.data[8 * 16 + 8], hi.data[8 * 16 + 8]);
        assert!(
            b[0] / b[1] > a[0] / a[1] + 0.1,
            "upland is browner: {a:?} {b:?}"
        );
    }

    #[test]
    fn rainforest_slopes_stay_wooded_where_alpine_ones_above_the_tree_line_are_rock() {
        // A 42° face.
        let e = tir_core::Extent::square(1000.0);
        let rise = 42f32.to_radians().tan() * 1000.0 / 32.0;
        let face =
            |base: f32| tir_core::Field::from_fn(32, 32, e, move |x, _| base + x as f32 * rise);
        let rock = |l: &[Vec<u8>]| {
            let r = &l[layer("Rock")];
            r.iter().map(|&v| f32::from(v)).sum::<f32>() / r.len() as f32 / 255.0
        };
        let (c, tropical) = paint_with(&face(200.0), &[("biome", en("tropical"))], [None; 4]);
        let (_, alpine) = paint_with(
            &face(2600.0),
            &[
                ("biome", en("alpine")),
                ("tree_line", tir_core::ParamValue::Float(1800.0)),
            ],
            [None; 4],
        );
        assert!(rock(&tropical) < 0.1, "tropical rock {}", rock(&tropical));
        let bare = |l: &[Vec<u8>]| rock(l) + f32::from(l[layer("Scree")][16 * 32 + 16]) / 255.0;
        assert!(
            bare(&alpine) > 0.6,
            "alpine rock and scree {}",
            bare(&alpine)
        );
        // The canopy is green and dark, and varies from crown to crown.
        let px = &c.data[16 * 32..17 * 32];
        assert!(
            px.iter().all(|p| p[1] > p[0] && p[1] > p[2] && p[1] < 0.2),
            "{:?}",
            px[5]
        );
        let spread = px.iter().map(|p| p[1]).fold(0.0f32, f32::max)
            - px.iter().map(|p| p[1]).fold(1.0f32, f32::min);
        assert!(spread > 0.005, "canopy texture {spread}");
    }

    #[test]
    fn fields_are_crisp_parcels_on_low_flat_temperate_ground_and_never_alpine() {
        let e = tir_core::Extent::square(4000.0);
        // About 10 m cells, as a render: hedges are a cell wide.
        let flat = tir_core::Field::from_fn(384, 384, e, |_, _| 100.0);
        let off = [("fields", tir_core::ParamValue::Bool(false))];
        let (plain, _) = paint_with(&flat, &off, [None; 4]);
        let (farmed, _) = paint_with(&flat, &[], [None; 4]);
        assert_ne!(plain.data, farmed.data);
        // Parcels are flat colour inside: most neighbours along a row match closely.
        let row = &farmed.data[192 * 384..193 * 384];
        let same = row
            .windows(2)
            .filter(|w| (0..3).all(|k| (w[0][k] - w[1][k]).abs() < 0.02))
            .count();
        assert!(same > 300, "{same} of 383 neighbours match");
        // And there are several different crops along it.
        let mut greens: Vec<i32> = row.iter().map(|p| (p[1] * 200.0) as i32).collect();
        greens.dedup();
        assert!(greens.len() > 4);
        let alpine = |f: bool| {
            paint_with(
                &flat,
                &[
                    ("biome", en("alpine")),
                    ("fields", tir_core::ParamValue::Bool(f)),
                ],
                [None; 4],
            )
            .0
        };
        assert_eq!(alpine(true).data, alpine(false).data);
    }

    #[test]
    fn the_beach_is_a_strip_metres_wide_along_the_open_sea_and_not_round_lakes() {
        // 2 km square: the sea along the left edge, a flat plain 1 m above it, and an inland
        // lake in the middle at the same level as the sea.
        let e = tir_core::Extent::square(2000.0);
        let h = tir_core::Field::from_fn(100, 100, e, |x, y| {
            let lake = (x as i32 - 60).pow(2) + (y as i32 - 50).pow(2) < 64;
            if x < 10 || lake { -2.0 } else { 1.0 }
        });
        let set = [
            ("sea", tir_core::ParamValue::Bool(true)),
            ("sea_level", tir_core::ParamValue::Float(0.0)),
            ("beach_width", tir_core::ParamValue::Float(60.0)),
            ("fields", tir_core::ParamValue::Bool(false)),
        ];
        let (_, l) = paint_with(&h, &set, [None; 4]);
        let sand = |x: usize, y: usize| l[layer("Sand")][y * 100 + x];
        // 20 m cells: the first cells inland are beach, 200 m inland is not.
        assert!(sand(11, 20) > 200, "{}", sand(11, 20));
        assert!(sand(20, 20) < 20, "{}", sand(20, 20));
        // Next to the lake: no beach.
        assert!(sand(60, 59) < 20, "{}", sand(60, 59));
    }

    #[test]
    fn snow_leaves_steep_faces_bare_and_gathers_in_couloirs() {
        let e = tir_core::Extent::square(1000.0);
        let snow_at = |h: &tir_core::Field, x: usize, y: usize| {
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
            l[layer("Snow")][y * h.w as usize + x]
        };
        // A 50° face well above the line sheds its snow.
        let rise = 50f32.to_radians().tan() * 1000.0 / 64.0;
        let steep = tir_core::Field::from_fn(64, 64, e, |x, _| 2600.0 + x as f32 * rise);
        assert!(snow_at(&steep, 32, 32) < 30);
        // A 25° face 30 m below the line: a gully cut into it holds snow, the face does not.
        let rise = 25f32.to_radians().tan() * 1000.0 / 64.0;
        let face = tir_core::Field::from_fn(64, 64, e, |x, y| {
            let gully = (-((y as f32 - 32.0) / 3.0).powi(2)).exp() * 25.0;
            1970.0 + (x as f32 - 32.0) * rise - gully
        });
        assert!(
            snow_at(&face, 32, 32) > 200,
            "gully {}",
            snow_at(&face, 32, 32)
        );
        assert!(
            snow_at(&face, 32, 10) < 30,
            "face {}",
            snow_at(&face, 32, 10)
        );
    }

    #[test]
    fn rock_types_tint_cliffs_and_sand_hue_turns_the_sand() {
        let e = tir_core::Extent::square(1000.0);
        let cliff = tir_core::Field::from_fn(32, 32, e, |x, _| x as f32 * 60.0);
        let lum = |rock: &str| {
            let (c, _) = paint_with(&cliff, &[("rock", en(rock))], [None; 4]);
            let p = c.data[16 * 32 + 16];
            p[0] + p[1] + p[2]
        };
        assert!(lum("chalk") > 2.0 * lum("granite"));
        assert!(lum("granite") > 1.5 * lum("basalt"));
        let (c, _) = paint_with(&cliff, &[("rock", en("sandstone"))], [None; 4]);
        let p = c.data[16 * 32 + 16];
        assert!(p[0] > 1.5 * p[2], "sandstone is red: {p:?}");
        // Sand hue: redder below zero, yellower above.
        let warm = [0.84, 0.50, 0.25];
        let (r, y) = (turn_hue(warm, -15.0), turn_hue(warm, 15.0));
        assert!(r[1] < warm[1] && y[1] > warm[1], "{r:?} {y:?}");
        assert_eq!(turn_hue(warm, 0.0), warm);
        let back = turn_hue(turn_hue(warm, 30.0), -30.0);
        assert!((0..3).all(|k| (back[k] - warm[k]).abs() < 1e-5));
    }

    #[test]
    fn projects_saved_before_the_new_settings_load_with_the_defaults() {
        use tir_core::ParamValue::Float;
        let s = SurfaceColour.schema();
        let mut old = Params::new();
        old.insert("biome".into(), en("alpine"));
        old.insert("snow_line".into(), Float(2400.0));
        let n = s.normalise_params(&old);
        assert_eq!(n["tree_line"].as_f32(), TREE_LINE_DEFAULT_M);
        assert_eq!(n["beach_width"].as_f32(), BEACH_DEFAULT_M);
        assert!(n["fields"].as_bool());
        assert_eq!(p_str(&n, "rock"), "biome");
        assert_eq!(p_str(&n, "biome"), "alpine");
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
    /// Ground below the tree line (grass, meadow, sand plain, tundra sedge).
    ground: [f32; 3],
    /// Damp hollows, valley floors and lake fringes.
    lush: [f32; 3],
    /// Second ground colour laid in patches (dry grass, heather, bracken), and its share.
    patch: [f32; 3],
    patch_share: f32,
    /// Just above the tree line (alpine meadow, heath), and the stony soil higher up.
    upland: [f32; 3],
    bare: [f32; 3],
    /// Canopy: broadleaf, conifer (near the tree line) and the shadowed crowns.
    forest: [f32; 3],
    conifer: [f32; 3],
    forest_dark: [f32; 3],
    /// Share of the ground below the tree line that is wooded (0 none, 1 all).
    forest_cover: f32,
    /// Slope (radians) above which trees thin out.
    forest_slope: f32,
    rock: RockColours,
    wet: [f32; 3],
    snow_share: f32,
    /// Slope (radians) where scree starts and where bare rock starts, above the tree line.
    /// Below it roots hold soil on steeper ground (see `ROOTS_HOLD`).
    scree_at: f32,
    rock_at: f32,
    /// Fields and hedgerows on low, gentle ground.
    fields: bool,
    /// Loose sand (dunes and beaches), and the darker, redder sand of slip faces and troughs.
    sand: [f32; 3],
    sand_shade: [f32; 3],
}

/// Bare rock, its gullies (dark), its ribs (pale) and its scree, linear.
#[derive(Clone, Copy)]
struct RockColours {
    rock: [f32; 3],
    dark: [f32; 3],
    pale: [f32; 3],
    scree: [f32; 3],
}

impl RockColours {
    fn srgb(rock: [f32; 3], dark: [f32; 3], pale: [f32; 3], scree: [f32; 3]) -> Self {
        RockColours {
            rock: lin(rock),
            dark: lin(dark),
            pale: lin(pale),
            scree: lin(scree),
        }
    }
}

/// How much steeper vegetated ground below the tree line stays covered than open ground above
/// it (radians, about 6°).
const ROOTS_HOLD: f32 = 0.10;

/// Rock colours by rock type (the Surface Colour node's Rock setting); `None` for the biome's own.
fn rock_type(name: &str) -> Option<RockColours> {
    Some(match name {
        "granite" => RockColours::srgb(
            [0.30, 0.30, 0.30],
            [0.15, 0.15, 0.16],
            [0.40, 0.40, 0.39],
            [0.36, 0.36, 0.35],
        ),
        "limestone" => RockColours::srgb(
            [0.50, 0.49, 0.45],
            [0.28, 0.27, 0.25],
            [0.60, 0.59, 0.55],
            [0.54, 0.53, 0.49],
        ),
        "chalk" => RockColours::srgb(
            [0.86, 0.85, 0.80],
            [0.62, 0.61, 0.57],
            [0.94, 0.93, 0.90],
            [0.82, 0.80, 0.75],
        ),
        "basalt" => RockColours::srgb(
            [0.18, 0.17, 0.17],
            [0.08, 0.08, 0.08],
            [0.30, 0.29, 0.28],
            [0.23, 0.22, 0.21],
        ),
        "sandstone" => RockColours::srgb(
            [0.66, 0.38, 0.24],
            [0.40, 0.20, 0.13],
            [0.80, 0.56, 0.38],
            [0.70, 0.48, 0.32],
        ),
        // Desert varnish: dark brown-black skins on dry rock.
        "varnished" => RockColours::srgb(
            [0.27, 0.20, 0.16],
            [0.13, 0.09, 0.07],
            [0.42, 0.32, 0.24],
            [0.40, 0.30, 0.22],
        ),
        _ => return None,
    })
}

/// The Surface Colour node's Rock options.
const ROCK_TYPES: [&str; 7] = [
    "biome",
    "granite",
    "limestone",
    "chalk",
    "basalt",
    "sandstone",
    "varnished",
];

/// The Surface Colour node's Biome options. New biomes go at the end (saved by name).
const BIOMES: [&str; 12] = [
    "temperate",
    "alpine",
    "desert",
    "volcanic",
    "arctic",
    "barren",
    "coastal",
    "tundra",
    "moorland",
    "tropical",
    "wetland",
    "red_desert",
];

fn lin(c: [f32; 3]) -> [f32; 3] {
    [c[0].powf(2.2), c[1].powf(2.2), c[2].powf(2.2)]
}

/// Turns an sRGB colour's hue by `deg` degrees, keeping its lightness and saturation.
fn turn_hue(c: [f32; 3], deg: f32) -> [f32; 3] {
    if deg == 0.0 {
        return c;
    }
    let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let d = mx - mn;
    if d < 1e-6 {
        return c;
    }
    let h = if mx == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if mx == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    let h = (h * 60.0 + deg).rem_euclid(360.0) / 60.0;
    let x = d * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (d, x, 0.0),
        1 => (x, d, 0.0),
        2 => (0.0, d, x),
        3 => (0.0, x, d),
        4 => (x, 0.0, d),
        _ => (d, 0.0, x),
    };
    [r + mn, g + mn, b + mn]
}

/// The colours of one biome. Sand turns by `sand_hue_deg`; `rock` overrides the biome's rock.
fn biome_palette(name: &str, rock: Option<RockColours>, sand_hue_deg: f32) -> Palette {
    // (ground, lush, patch, patch share, upland, bare)
    type Ground = ([f32; 3], [f32; 3], [f32; 3], f32, [f32; 3], [f32; 3]);
    let grey = RockColours::srgb(
        [0.28, 0.27, 0.26],
        [0.14, 0.14, 0.14],
        [0.37, 0.36, 0.34],
        [0.34, 0.33, 0.31],
    );
    let (ground, rock_own, wet, snow_share): (Ground, RockColours, [f32; 3], f32) = match name {
        "alpine" => (
            (
                [0.29, 0.38, 0.16],
                [0.23, 0.35, 0.13],
                [0.36, 0.39, 0.19],
                0.3,
                [0.44, 0.44, 0.26],
                [0.46, 0.43, 0.38],
            ),
            grey,
            [0.25, 0.27, 0.22],
            0.74,
        ),
        "desert" => (
            (
                [0.76, 0.56, 0.36],
                [0.62, 0.50, 0.34],
                [0.68, 0.50, 0.33],
                0.4,
                [0.66, 0.47, 0.31],
                [0.60, 0.43, 0.29],
            ),
            RockColours::srgb(
                [0.56, 0.32, 0.19],
                [0.30, 0.16, 0.11],
                [0.70, 0.48, 0.32],
                [0.62, 0.42, 0.27],
            ),
            [0.48, 0.38, 0.27],
            2.0,
        ),
        "red_desert" => (
            (
                [0.72, 0.41, 0.23],
                [0.60, 0.39, 0.25],
                [0.64, 0.35, 0.20],
                0.4,
                [0.66, 0.37, 0.21],
                [0.58, 0.33, 0.20],
            ),
            RockColours::srgb(
                [0.55, 0.26, 0.15],
                [0.28, 0.12, 0.08],
                [0.70, 0.40, 0.25],
                [0.62, 0.33, 0.19],
            ),
            [0.45, 0.30, 0.20],
            2.0,
        ),
        "volcanic" => (
            (
                [0.22, 0.32, 0.13],
                [0.19, 0.31, 0.11],
                [0.27, 0.30, 0.15],
                0.3,
                [0.27, 0.22, 0.16],
                [0.22, 0.18, 0.15],
            ),
            RockColours::srgb(
                [0.14, 0.12, 0.11],
                [0.07, 0.06, 0.06],
                [0.24, 0.21, 0.19],
                [0.24, 0.17, 0.13],
            ),
            [0.12, 0.11, 0.09],
            2.0,
        ),
        // Bare regolith: the Moon, Mars, ash plains. No soil, no vegetation, no snow.
        "barren" => (
            (
                [0.40, 0.38, 0.35],
                [0.38, 0.36, 0.33],
                [0.36, 0.34, 0.31],
                0.4,
                [0.38, 0.36, 0.33],
                [0.36, 0.34, 0.31],
            ),
            RockColours::srgb(
                [0.24, 0.22, 0.20],
                [0.12, 0.11, 0.10],
                [0.34, 0.32, 0.29],
                [0.30, 0.28, 0.26],
            ),
            [0.28, 0.26, 0.24],
            2.0,
        ),
        // Coastal dune grassland and heath: dull olive and straw, greener in damp slacks.
        "coastal" => (
            (
                [0.40, 0.41, 0.28],
                [0.24, 0.30, 0.17],
                [0.48, 0.46, 0.34],
                0.35,
                [0.48, 0.46, 0.34],
                [0.55, 0.52, 0.42],
            ),
            grey,
            [0.24, 0.30, 0.17],
            2.0,
        ),
        "arctic" => (
            (
                [0.55, 0.58, 0.60],
                [0.45, 0.47, 0.48],
                [0.47, 0.47, 0.46],
                0.35,
                [0.45, 0.45, 0.44],
                [0.40, 0.40, 0.40],
            ),
            RockColours::srgb(
                [0.30, 0.29, 0.29],
                [0.15, 0.15, 0.16],
                [0.44, 0.44, 0.44],
                [0.40, 0.40, 0.40],
            ),
            [0.22, 0.24, 0.26],
            0.15,
        ),
        // Treeless sedge, moss and lichen: tan and brown, olive where wet.
        "tundra" => (
            (
                [0.50, 0.45, 0.31],
                [0.37, 0.38, 0.24],
                [0.46, 0.40, 0.28],
                0.45,
                [0.54, 0.50, 0.38],
                [0.52, 0.49, 0.43],
            ),
            grey,
            [0.26, 0.27, 0.20],
            0.8,
        ),
        // Heather, bracken and rough grass: tan, rust and purple-brown, olive in the wet.
        "moorland" => (
            (
                [0.40, 0.37, 0.26],
                [0.32, 0.36, 0.20],
                [0.44, 0.31, 0.21],
                0.4,
                [0.36, 0.29, 0.26],
                [0.42, 0.39, 0.34],
            ),
            grey,
            [0.22, 0.24, 0.17],
            0.85,
        ),
        // Deep, saturated green under unbroken canopy.
        "tropical" => (
            (
                [0.17, 0.33, 0.10],
                [0.12, 0.31, 0.08],
                [0.21, 0.37, 0.10],
                0.3,
                [0.24, 0.35, 0.14],
                [0.42, 0.37, 0.28],
            ),
            RockColours::srgb(
                [0.32, 0.28, 0.24],
                [0.16, 0.14, 0.11],
                [0.42, 0.38, 0.32],
                [0.37, 0.33, 0.27],
            ),
            [0.16, 0.20, 0.12],
            2.0,
        ),
        // Saltmarsh, fen and reed bed: olive marsh grass, straw reeds, grey mud.
        "wetland" => (
            (
                [0.36, 0.40, 0.24],
                [0.28, 0.36, 0.20],
                [0.52, 0.46, 0.31],
                0.4,
                [0.44, 0.42, 0.28],
                [0.45, 0.42, 0.35],
            ),
            grey,
            [0.27, 0.27, 0.23],
            2.0,
        ),
        _ => (
            (
                [0.26, 0.37, 0.14],
                [0.20, 0.34, 0.11],
                [0.38, 0.40, 0.20],
                0.3,
                [0.42, 0.43, 0.24],
                [0.45, 0.41, 0.33],
            ),
            RockColours::srgb(
                [0.30, 0.28, 0.26],
                [0.15, 0.14, 0.13],
                [0.39, 0.37, 0.34],
                [0.36, 0.34, 0.31],
            ),
            [0.18, 0.22, 0.14],
            2.0,
        ),
    };
    // (broadleaf, conifer, shadowed crowns, cover, slope limit). Canopy albedo is low but not
    // black: a conifer stand reflects about 4% in green, so even shaded forest reads green.
    let (forest, conifer, forest_dark, forest_cover, forest_slope) = match name {
        "alpine" => (
            [0.17, 0.27, 0.12],
            [0.12, 0.21, 0.11],
            [0.08, 0.14, 0.07],
            0.75,
            0.72,
        ),
        "tropical" => (
            [0.11, 0.27, 0.08],
            [0.09, 0.23, 0.09],
            [0.05, 0.15, 0.05],
            1.0,
            1.0,
        ),
        "volcanic" => (
            [0.13, 0.25, 0.10],
            [0.11, 0.21, 0.10],
            [0.07, 0.14, 0.06],
            0.4,
            0.85,
        ),
        "coastal" => (
            [0.17, 0.25, 0.12],
            [0.13, 0.21, 0.11],
            [0.08, 0.13, 0.07],
            0.12,
            0.6,
        ),
        "moorland" => (
            [0.17, 0.25, 0.11],
            [0.12, 0.20, 0.10],
            [0.08, 0.13, 0.07],
            0.04,
            0.6,
        ),
        "wetland" => (
            [0.19, 0.28, 0.12],
            [0.13, 0.21, 0.10],
            [0.09, 0.15, 0.07],
            0.08,
            0.5,
        ),
        "temperate" | "" => (
            [0.18, 0.29, 0.11],
            [0.12, 0.21, 0.10],
            [0.08, 0.15, 0.06],
            0.45,
            0.8,
        ),
        // Deserts, ice, tundra and bare rock have no trees.
        _ => ([0.0; 3], [0.0; 3], [0.0; 3], 0.0, 0.0),
    };
    let (scree_at, rock_at) = match name {
        // Soil holds on ash, and rainforest roots hold soil on very steep ground.
        "volcanic" => (0.68f32, 0.88f32),
        "tropical" => (0.82, 0.95),
        "temperate" | "moorland" => (0.58, 0.72),
        "coastal" | "wetland" => (0.55, 0.70),
        "alpine" => (0.50, 0.64),
        "desert" | "red_desert" => (0.40, 0.55),
        "arctic" | "tundra" => (0.45, 0.62),
        _ => (0.42, 0.60),
    };
    // Desert sand is warm, saturated, iron-stained ochre; coastal and other sand pale quartz;
    // wetland "sand" is grey tidal mud.
    let (sand, sand_shade) = match name {
        "desert" => ([0.84, 0.50, 0.25], [0.64, 0.34, 0.17]),
        "red_desert" => ([0.78, 0.38, 0.18], [0.56, 0.24, 0.12]),
        "coastal" => ([0.66, 0.55, 0.37], [0.55, 0.45, 0.30]),
        "wetland" => ([0.42, 0.39, 0.32], [0.33, 0.31, 0.26]),
        _ => (SAND_SRGB, [0.68, 0.60, 0.46]),
    };
    let (g, lush, patch, patch_share, upland, bare) = ground;
    Palette {
        ground: lin(g),
        lush: lin(lush),
        patch: lin(patch),
        patch_share,
        upland: lin(upland),
        bare: lin(bare),
        forest: lin(forest),
        conifer: lin(conifer),
        forest_dark: lin(forest_dark),
        forest_cover,
        forest_slope,
        rock: rock.unwrap_or(rock_own),
        wet: lin(wet),
        snow_share,
        scree_at,
        rock_at,
        fields: matches!(name, "temperate"),
        sand: lin(turn_hue(sand, sand_hue_deg)),
        sand_shade: lin(turn_hue(sand_shade, sand_hue_deg)),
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

fn scale3(c: [f32; 3], f: f32) -> [f32; 3] {
    [c[0] * f, c[1] * f, c[2] * f]
}

/// Scale (metres) over which the surface model compares the ground around a cell with the
/// cell itself, to find hollows (gullies, couloirs, cirques) and crests (ribs, ridges).
const HOLLOW_M: f32 = 40.0;

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Paint layers of the surface model, as Unreal paint-layer (weightmap) names. Every pixel's
/// weights over these layers sum to 1. Forest and fields paint into Grass.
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

/// Crops of a field parcel (sRGB) and how often each comes up; the rest are woods. Seen from
/// the air farmland is mostly muted, varied greens (pasture), with a minority of muted ochre
/// and brown arable fields, and little contrast between neighbours.
const CROPS: [([f32; 3], f32); 7] = [
    ([0.31, 0.38, 0.20], 0.28), // pasture
    ([0.28, 0.36, 0.19], 0.18), // lush pasture
    ([0.34, 0.39, 0.23], 0.12), // rough grazing
    ([0.36, 0.40, 0.25], 0.08), // hay
    ([0.44, 0.42, 0.31], 0.07), // stubble
    ([0.38, 0.34, 0.27], 0.06), // ploughed
    ([0.46, 0.43, 0.29], 0.04), // ripe grain
];
/// Fields keep to slopes gentler than this (radians, about 8°).
const FIELD_SLOPE: f32 = 0.14;
/// Radius (m) of the neighbourhood that tells a valley floor from a ridge, for fields.
const VALLEY_M: f32 = 700.0;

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
        self.0 = scale3(self.0, f);
    }
}

/// Starts as all Grass (the colour brush starts at the ground colour).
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

/// The Surface Colour settings beyond the biome, snow and sea.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceLook<'a> {
    /// Height above which no trees grow (metres).
    pub tree_line_m: f32,
    /// Forest cover as a factor of the biome's own (0..2).
    pub forest: f32,
    /// Fields and hedgerows where the biome farms.
    pub fields: bool,
    /// One of `ROCK_TYPES`; "biome" keeps the biome's rock.
    pub rock: &'a str,
    /// Turns the sand's hue (degrees; negative redder, positive yellower).
    pub sand_hue_deg: f32,
    /// How far the sandy shore reaches inland from the sea (metres).
    pub beach_m: f32,
}

impl Default for SurfaceLook<'_> {
    fn default() -> Self {
        SurfaceLook {
            tree_line_m: TREE_LINE_DEFAULT_M,
            forest: 1.0,
            fields: true,
            rock: "biome",
            sand_hue_deg: 0.0,
            beach_m: BEACH_DEFAULT_M,
        }
    }
}

const TREE_LINE_DEFAULT_M: f32 = 2000.0;
const BEACH_DEFAULT_M: f32 = 60.0;

/// The slope / altitude / wetness surface model, set up once per field.
struct SurfaceModel<'a> {
    height: &'a tir_core::Field,
    pal: Palette,
    wet_sand: [f32; 3],
    snow: [f32; 3],
    snow_line: f32,
    tree_line: f32,
    forest: f32,
    fields: bool,
    beach_m: f32,
    mpp: f32,
    flow: Option<tir_core::Field>,
    /// How far the ground around lies above each cell, over `HOLLOW_M` (metres; + hollow).
    hollow: tir_core::Field,
    /// Distance from each cell to the open sea (water joined to the map edge), in metres.
    sea_dist: Option<Vec<f32>>,
    /// How far each cell stands above what still counts as low ground around it (metres;
    /// fields only where ≤ 0), so ridges between valleys stay wooded. Only with fields on.
    ridge: Option<tir_core::Field>,
    deposit: Option<&'a tir_core::Field>,
    wear: Option<&'a tir_core::Field>,
    bare_sand: Option<&'a tir_core::Field>,
    seed: u32,
    variation: f32,
    sea_level_m: Option<f32>,
}

/// Cells at or below `sea` that join the map edge through other such cells: the open sea, not
/// lakes or pans inland.
fn open_sea(height: &tir_core::Field, sea: f32) -> Vec<bool> {
    let (w, h) = (height.w as usize, height.h as usize);
    let mut sea_cells = vec![false; w * h];
    let mut stack: Vec<usize> = (0..w * h)
        .filter(|&i| {
            let (x, y) = (i % w, i / w);
            (x == 0 || y == 0 || x == w - 1 || y == h - 1) && height.data[i] <= sea
        })
        .collect();
    for &i in &stack {
        sea_cells[i] = true;
    }
    while let Some(i) = stack.pop() {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                continue;
            }
            let j = ny as usize * w + nx as usize;
            if !sea_cells[j] && height.data[j] <= sea {
                sea_cells[j] = true;
                stack.push(j);
            }
        }
    }
    sea_cells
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
        look: &SurfaceLook,
    ) -> Self {
        let pal = biome_palette(biome, rock_type(look.rock), look.sand_hue_deg);
        let (lo, hi) = height.min_max();
        // With no snow line given, the biome's share of the land's height range.
        let lo = sea_level_m.map_or(lo, |s| lo.max(s).min(hi));
        let snow_line = snow_line_m.unwrap_or(if pal.snow_share > 1.0 {
            1e9
        } else {
            lo + (hi - lo).max(1.0) * pal.snow_share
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
        let mpp = height.extent.metres_per_px(height.w).max(1e-6);
        let blurred = crate::util::gaussian_blur(height, HOLLOW_M / mpp);
        let hollow = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
            (blurred.get(x, y) - height.get(x, y)).clamp(-60.0, 60.0)
        });
        let sea_dist = sea_level_m.map(|sea| {
            let inside = open_sea(height, sea);
            crate::geology::distance_to(&inside, height.w as usize, height.h as usize)
                .into_iter()
                .map(|d| d * mpp)
                .collect()
        });
        // A ridge stands well above the mean of the ground around it, by more than that ground
        // varies; gentle swells (farmland's crests) do not count.
        let ridge = (pal.fields && look.fields).then(|| {
            let sigma = VALLEY_M / mpp;
            let mean = crate::util::gaussian_blur(height, sigma);
            let dev = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                (height.get(x, y) - mean.get(x, y)).powi(2)
            });
            let var = crate::util::gaussian_blur(&dev, sigma);
            tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                let above = height.get(x, y) - mean.get(x, y);
                above - (0.8 * var.get(x, y).max(0.0).sqrt()).max(40.0)
            })
        });
        SurfaceModel {
            height,
            ridge,
            wet_sand: mix3(pal.sand_shade, lin([0.40, 0.36, 0.30]), 0.5),
            pal,
            snow: lin(SNOW_SRGB),
            snow_line,
            tree_line: look.tree_line_m,
            forest: look.forest.clamp(0.0, 2.0),
            fields: look.fields,
            beach_m: look.beach_m.max(0.0),
            mpp,
            flow,
            hollow,
            sea_dist,
            deposit,
            wear,
            bare_sand,
            seed,
            variation,
            sea_level_m,
        }
    }

    /// Downhill-facing gradient at a pixel (rise per metre along x and y).
    fn gradient(&self, x: u32, y: u32) -> [f32; 2] {
        let height = self.height;
        let (xi, yi) = (x as i64, y as i64);
        let at = |dx: i64, dy: i64| height.get_clamped(xi + dx, yi + dy);
        [
            (at(1, 0) - at(-1, 0)) / (2.0 * self.mpp),
            (at(0, 1) - at(0, -1)) / (2.0 * self.mpp),
        ]
    }

    /// How much snow lies at a pixel (0..1). The line drops on shaded (north-facing, towards −y)
    /// faces, in hollows such as couloirs and cirques and in gullies where avalanches gather
    /// snow, and rises on sunny faces and on ribs the wind scours. Only fine noise breaks the
    /// edge, so the pattern follows the ground. Ground steeper than about 40° sheds snow,
    /// couloirs a little less.
    #[allow(clippy::too_many_arguments)]
    fn snow_cover(
        &self,
        hm: f32,
        slope: f32,
        p: [f32; 2],
        grad: [f32; 2],
        hollow: f32,
        fl: f32,
    ) -> f32 {
        let [gx, gy] = grad;
        // About sin(slope) on a face turned north, minus that on one turned south.
        let north = gy / (1.0 + gx * gx + gy * gy).sqrt();
        let hollow = hollow.clamp(-30.0, 30.0);
        let gully = smoothstep(0.3, 0.75, fl);
        let seed = self.seed ^ 0x5e0;
        let v = self.variation;
        let ragged = (crate::noise::gradient(p[0] / 140.0, p[1] / 140.0, seed) * 30.0
            + crate::noise::gradient(p[0] / 35.0, p[1] / 35.0, seed ^ 0x51) * 12.0)
            * v;
        let line = self.snow_line - north.max(0.0) * 300.0 + (-north).max(0.0) * 80.0
            - hollow * if hollow > 0.0 { 9.0 } else { 3.0 }
            - gully * 150.0
            + ragged;
        let lies = smoothstep(line - 6.0, line + 6.0, hm);
        let couloir = smoothstep(2.0, 12.0, hollow).max(gully);
        let steepest = 0.66 + 0.06 * smoothstep(0.0, 600.0, hm - line) + 0.08 * couloir;
        let fine = crate::noise::gradient(p[0] / 25.0, p[1] / 25.0, seed ^ 0x53) * 0.04 * v;
        lies * (1.0 - smoothstep(steepest, steepest + 0.08, slope + fine))
    }

    /// Field parcel at a world point: (how farmed, crop colour, hedge strength, woods, metres
    /// to the parcel's edge). Parcels are rectangles in rows, about 140–480 m across, turned
    /// per farm block by a smooth field. A parcel is farmed when the ground at its middle is
    /// low, gentle and dry, and not on a ridge, so whole parcels switch.
    fn parcel(&self, p: [f32; 2]) -> (f32, [f32; 3], f32, bool, f32) {
        use tir_core::hash::hash2;
        let seed = self.seed ^ 0xf1e1d;
        const BLOCK_M: f32 = 1800.0;
        let (bid, centre) = crate::noise::cell_point(p[0] / BLOCK_M, p[1] / BLOCK_M, seed, 0.8);
        let (f1, f2) = crate::noise::cells(p[0] / BLOCK_M, p[1] / BLOCK_M, seed, 0.8);
        // The rows' direction comes from a smooth field sampled at the block's centre, so
        // neighbouring blocks lie nearly parallel and parcels never fan out where they meet.
        let turn = crate::noise::gradient(centre[0] * 0.22, centre[1] * 0.22, seed ^ 0x7e);
        let theta = (hash2(0, 0, seed ^ 0x7f) + 0.15 * turn) * std::f32::consts::PI;
        let (s, c) = theta.sin_cos();
        let (u, v) = (p[0] * c + p[1] * s, -p[0] * s + p[1] * c);
        let block = (bid * 65536.0) as i32;
        let row_h = 140.0 + 180.0 * hash2(block, 7, seed);
        let r = (v / row_h).floor();
        let rv = v - r * row_h;
        let ri = r as i32;
        let col_w = 160.0 + 320.0 * hash2(ri, block, seed ^ 0x3);
        let off = hash2(ri, block, seed ^ 0x5) * col_w;
        let k = ((u + off) / col_w).floor();
        let cu = u + off - k * col_w;
        let id = hash2(k as i32, ri ^ block.wrapping_mul(31), seed ^ 0x9);
        // Middle of the parcel, back in world coordinates, and the ground there.
        let (mu, mv) = (k * col_w - off + col_w * 0.5, r * row_h + row_h * 0.5);
        let mid = [mu * c - mv * s, mu * s + mv * c];
        let e = self.height.extent;
        let (w, h) = (self.height.w, self.height.h);
        let px = ((mid[0] - e.origin_m[0]) / e.size_m[0] * w as f32 - 0.5).round() as i64;
        let py = ((mid[1] - e.origin_m[1]) / e.size_m[1] * h as f32 - 0.5).round() as i64;
        let (cx, cy) = (
            px.clamp(0, w as i64 - 1) as u32,
            py.clamp(0, h as i64 - 1) as u32,
        );
        let mh = self.height.get(cx, cy);
        let ms = self.height.slope_deg(cx, cy).to_radians();
        let mfl = self.flow.as_ref().map_or(0.0, |f| f.get(cx, cy));
        let farm_top = (self.tree_line - 600.0).min(1500.0);
        let above_sea = self.sea_level_m.is_none_or(|s| mh > s + 1.5);
        // Not on crests or ridges: farms keep to the lower, sheltered ground.
        let crest = self.hollow.get(cx, cy) < -4.0
            || self.ridge.as_ref().is_some_and(|r| r.get(cx, cy) > 0.0);
        let farmed = f32::from(
            ms < FIELD_SLOPE - 0.02 && mh < farm_top && mfl < 0.45 && above_sea && !crest,
        );
        // Edges in metres: within the parcel, and the farm block's own border.
        let edge = rv
            .min(row_h - rv)
            .min(cu)
            .min(col_w - cu)
            .min((f2 - f1) * BLOCK_M * 0.5);
        let hedge = 1.0 - smoothstep(0.5 * self.mpp, 1.3 * self.mpp, edge);
        // Pick a crop by its share; what is left over is woods.
        let mut acc = 0.0;
        for (crop, share) in CROPS {
            acc += share;
            if id < acc {
                let tone = 0.96 + 0.08 * hash2(k as i32, ri, seed ^ 0x11);
                return (farmed, scale3(lin(crop), tone), hedge, false, edge);
            }
        }
        (farmed, [0.0; 3], hedge, true, edge)
    }

    /// The canopy colour at a point: conifers near the tree line, broadleaf lower, with crowns
    /// and clumps of crowns in and out of shadow.
    fn canopy(&self, p: [f32; 2], above: f32) -> [f32; 3] {
        let seed = self.seed ^ 0xca70;
        let pal = &self.pal;
        let crowns = crate::noise::gradient(p[0] / 11.0, p[1] / 11.0, seed) * 0.5 + 0.5;
        let clumps = crate::noise::gradient(p[0] / 60.0, p[1] / 60.0, seed ^ 0x1) * 0.5 + 0.5;
        let stands = crate::noise::gradient(p[0] / 400.0, p[1] / 400.0, seed ^ 0x2) * 0.5 + 0.5;
        let conifer = smoothstep(-800.0, -200.0, above).max(smoothstep(0.65, 0.8, stands) * 0.6);
        let base = mix3(pal.forest, pal.conifer, conifer);
        let shadow = (crowns * 0.55 + clumps * 0.45 - 0.3).clamp(0.0, 1.0);
        mix3(
            base,
            pal.forest_dark,
            shadow * 0.5 * self.variation.min(1.5),
        )
    }

    /// One pixel, in painting order. `b` starts at the ground (Grass) colour.
    fn paint<B: Brush>(&self, x: u32, y: u32, b: &mut B) {
        let (pal, seed, variation) = (&self.pal, self.seed, self.variation);
        let height = self.height;
        let (w, h) = (height.w, height.h);
        let p = height.extent.world_at(x, y, w, h);
        let hm = height.get(x, y);
        let slope = height.slope_deg(x, y).to_radians();
        let grad = self.gradient(x, y);
        let hollow = self.hollow.get(x, y);
        let n1 = (crate::noise::gradient(p[0] * 0.004, p[1] * 0.004, seed) * 0.6
            + crate::noise::gradient(p[0] * 0.02, p[1] * 0.02, seed ^ 0x9e37) * 0.4)
            * 0.5
            + 0.5;
        let fine = crate::noise::gradient(p[0] * 0.08, p[1] * 0.08, seed ^ 0x1234) * 0.5 + 0.5;
        let dep = self.deposit.map(|m| m.get(x, y)).unwrap_or(0.0);
        let wr = self.wear.map(|m| m.get(x, y)).unwrap_or(0.0);
        let fl = self.flow.as_ref().map(|m| m.get(x, y)).unwrap_or(0.0);
        let v1 = variation.min(1.0);
        // Height above the tree line, with a ragged edge.
        let above = hm - (self.tree_line + (n1 - 0.5) * 160.0 * variation);

        // Ground: patches of a second cover, drier crests, meadow then stony soil above the
        // tree line, lusher in hollows and along water.
        let pn = (crate::noise::gradient(p[0] / 320.0, p[1] / 320.0, seed ^ 0x7a) * 0.65
            + crate::noise::gradient(p[0] / 90.0, p[1] / 90.0, seed ^ 0x7b) * 0.35)
            * 0.5
            + 0.5;
        let cut = 1.0 - pal.patch_share;
        b.mix(
            GRASS,
            pal.patch,
            smoothstep(cut - 0.08, cut + 0.08, pn) * 0.8 * v1,
        );
        b.mix(SOIL, pal.upland, smoothstep(3.0, 15.0, -hollow) * 0.35);
        b.mix(GRASS, pal.upland, smoothstep(-60.0, 250.0, above));
        b.mix(
            SOIL,
            pal.bare,
            smoothstep(350.0, 900.0, above + (n1 - 0.5) * 300.0 * variation),
        );
        let flat = 1.0 - smoothstep(0.25, 0.5, slope);
        let damp = (smoothstep(0.2, 0.55, fl) + smoothstep(3.0, 15.0, hollow) * 0.5).min(1.0);
        b.mix(GRASS, pal.lush, damp * flat * 0.7);
        // Deposits are soil: keep them in the ground colour.
        b.mix(GRASS, pal.ground, dep * 0.5);

        // Fields: crisp parcels with hedgerows on low, gentle, dry ground.
        let mut farmed = 0.0;
        if pal.fields && self.fields {
            let (f, crop, hedge, woods, edge) = self.parcel(p);
            // Banks steeper than about 8° stay wild.
            farmed = f * (1.0 - smoothstep(FIELD_SLOPE - 0.02, FIELD_SLOPE + 0.02, slope));
            if farmed > 0.0 {
                let crop = if woods { self.canopy(p, above) } else { crop };
                b.mix(GRASS, crop, farmed);
                b.mix(GRASS, pal.forest_dark, hedge * farmed * 0.45);
                // Hedgerow trees: crowns strung along the hedges, with gaps between them.
                let crowns =
                    crate::noise::gradient(p[0] / 9.0, p[1] / 9.0, seed ^ 0x4e) * 0.5 + 0.5;
                let reach = self.mpp.max(4.0);
                let line = 1.0 - smoothstep(1.5 * reach, 2.5 * reach, edge);
                let tree = line * smoothstep(0.5, 0.6, crowns) * farmed;
                if tree > 0.0 && !woods {
                    b.mix(GRASS, self.canopy(p, above), tree);
                }
            }
        }

        // Forest below the tree line, on slopes that are not too steep. Hollows, valley sides
        // and damp ground are favoured; dry crests less so.
        let cover = pal.forest_cover * self.forest;
        if cover > 0.0 {
            let stands = (crate::noise::gradient(p[0] / 700.0, p[1] / 700.0, seed ^ 0xf0) * 0.6
                + crate::noise::gradient(p[0] / 180.0, p[1] / 180.0, seed ^ 0xf1) * 0.4)
                * 0.5
                + 0.5
                + 0.12 * smoothstep(0.0, 12.0, hollow)
                - 0.08 * smoothstep(0.0, 12.0, -hollow)
                + 0.08 * damp;
            let cut = 1.0 - cover.min(1.0);
            let present = if cover >= 1.0 {
                1.0
            } else {
                smoothstep(cut - 0.05, cut + 0.05, stands)
            };
            let below = 1.0 - smoothstep(-220.0, 0.0, above);
            let gentle = 1.0 - smoothstep(pal.forest_slope - 0.06, pal.forest_slope + 0.08, slope);
            let channel = smoothstep(0.6, 0.9, fl);
            let f = present * below * gentle * (1.0 - farmed) * (1.0 - channel);
            if f > 0.0 {
                b.mix(GRASS, self.canopy(p, above), f);
            }
        }

        // Scree, then bare rock: steeper below the tree line, where roots hold the soil.
        let roots = (1.0 - smoothstep(-100.0, 200.0, above)) * ROOTS_HOLD;
        let rk = &pal.rock;
        let rib = smoothstep(2.0, 14.0, -hollow);
        let gully = smoothstep(2.0, 14.0, hollow).max(smoothstep(0.35, 0.8, fl));
        let scree = mix3(mix3(rk.scree, rk.pale, rib * 0.3), rk.dark, gully * 0.2);
        b.mix(
            SCREE,
            scree,
            smoothstep(
                pal.scree_at + roots,
                pal.scree_at + roots + 0.2,
                slope + (n1 - 0.5) * 0.15 * variation,
            ),
        );
        // Streaks run down the fall line: noise stretched along the gradient.
        let gl = (grad[0] * grad[0] + grad[1] * grad[1]).sqrt().max(1e-6);
        let (dx, dy) = (grad[0] / gl, grad[1] / gl);
        let along = p[0] * dx + p[1] * dy;
        let across = -p[0] * dy + p[1] * dx;
        let streak = crate::noise::gradient(across / 8.0, along / 90.0, seed ^ 0x57) * 0.5 + 0.5;
        let rock = mix3(mix3(rk.rock, rk.pale, rib * 0.45), rk.dark, gully * 0.65);
        let rock = scale3(rock, 1.0 + (streak - 0.5) * 0.35 * v1);
        b.mix(
            ROCK,
            rock,
            smoothstep(
                pal.rock_at + roots,
                pal.rock_at + roots + 0.22,
                slope + ((n1 - 0.5) * 0.25 + (fine - 0.5) * 0.12) * variation,
            ) + wr * 0.5,
        );
        b.mix(ROCK, rk.dark, smoothstep(0.95, 1.3, slope) * 0.35);

        // Channels are darker and wetter.
        b.mix(RIVERBED, pal.wet, smoothstep(0.55, 1.0, fl) * 0.6);
        if self.snow_line < 1e8 {
            // Close to and above the line the ground between the snow is stony, not meadow.
            b.mix(
                SCREE,
                rk.scree,
                smoothstep(self.snow_line - 300.0, self.snow_line - 50.0, hm) * 0.7,
            );
            b.mix(
                SNOW,
                self.snow,
                self.snow_cover(hm, slope, p, grad, hollow, fl),
            );
        }
        // Bare sand where the caller says so (dune crests, blowouts), whatever the biome. Slip
        // faces and the hollows between dunes are a little darker and redder.
        if let Some(m) = self.bare_sand {
            let s = m.get(x, y).clamp(0.0, 1.0);
            let shade = (0.35 * smoothstep(0.35, 0.6, slope) + 0.3 * smoothstep(1.0, 10.0, hollow))
                .clamp(0.0, 1.0);
            let sand = mix3(pal.sand, pal.sand_shade, shade);
            b.mix(SAND, scale3(sand, 0.94 + 0.12 * n1), s);
        }
        if let (Some(sea), Some(dist)) = (self.sea_level_m, &self.sea_dist) {
            // Beach: a band of sand a set distance inland from the open sea, narrower on
            // steeper ground and never up a cliff; wet at the water's edge.
            let d = dist[(y * w + x) as usize];
            let gentle = 1.0 - smoothstep(0.12, 0.35, slope);
            let width = self.beach_m
                * (0.5 + 0.5 * gentle)
                * (1.0 + crate::noise::gradient(p[0] / 300.0, p[1] / 300.0, seed ^ 0xbe) * 0.4);
            let band = 1.0 - smoothstep(width * 0.75, width.max(1e-3), d);
            let low = 1.0 - smoothstep(sea + 3.0 + width * 0.05, sea + 6.0 + width * 0.1, hm);
            let cliff = 1.0 - smoothstep(0.45, 0.7, slope);
            b.mix(SAND, pal.sand, band * low * cliff);
            let edge = 1.0 - smoothstep(width * 0.1, width * 0.3, d);
            b.mix(
                SAND,
                self.wet_sand,
                edge.max(f32::from(d == 0.0)) * low * cliff,
            );
            // A few metres down the sea floor is clean, pale sand again: shallows (an atoll's
            // lagoon) read light through clear water.
            let under = f32::from(d == 0.0) * (1.0 - smoothstep(sea - 3.0, sea - 0.5, hm));
            b.mix(SAND, pal.sand, under * cliff);
        }
        // Fields keep a flat colour inside; the rest is broken up a little.
        b.shade(0.9 + 0.2 * fine * variation * (1.0 - 0.8 * farmed));
    }
}

/// The slope / altitude / wetness colour model with the default look settings.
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
        &SurfaceLook::default(),
    );
    colour_of(&m)
}

fn colour_of(m: &SurfaceModel) -> ColourField {
    let height = m.height;
    ColourField::from_fn(height.w, height.h, height.extent, |x, y| {
        let mut b = ColourBrush(m.pal.ground);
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
        &SurfaceLook::default(),
    );
    layers_of(&m)
}

fn layers_of(m: &SurfaceModel) -> Vec<Vec<u8>> {
    use rayon::prelude::*;
    const N: usize = SURFACE_LAYERS.len();
    let height = m.height;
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

/// `surface_colour` node settings: (biome, snow line, seed, variation, sea level, look).
type SurfaceSettings<'a> = (&'a str, Option<f32>, u32, f32, Option<f32>, SurfaceLook<'a>);

fn surface_settings(p: &Params) -> SurfaceSettings<'_> {
    // With Snow off the line sits out of reach (the biome default only applies to the
    // viewport's look).
    let snow = Some(if p_bool(p, "snow") {
        p_f32(p, "snow_line")
    } else {
        1.0e9
    });
    let look = SurfaceLook {
        tree_line_m: p_f32(p, "tree_line"),
        forest: p_f32(p, "forest"),
        fields: p_bool(p, "fields"),
        rock: p_str(p, "rock"),
        sand_hue_deg: p_f32(p, "sand_hue"),
        beach_m: p_f32(p, "beach_width"),
    };
    (
        p_str(p, "biome"),
        snow,
        p_seed(p, "seed"),
        p_f32(p, "variation"),
        p_bool(p, "sea").then(|| p_f32(p, "sea_level")),
        look,
    )
}

/// The surface model for a node's settings and inputs (masks in pin order: flow, deposit,
/// wear, sand).
fn model_for_node<'a>(
    height: &'a tir_core::Field,
    p: &'a Params,
    masks: [Option<&'a tir_core::Field>; 4],
) -> SurfaceModel<'a> {
    let (biome, snow, seed, variation, sea, look) = surface_settings(p);
    let [flow, deposit, wear, sand] = masks;
    SurfaceModel::new(
        height, biome, snow, flow, deposit, wear, sand, seed, variation, sea, &look,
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
    layers_of(&model_for_node(height, p, masks))
}

node!(
    SurfaceColour,
    NodeSchema::new(
        "surface_colour",
        "Surface Colour",
        "Colour",
        "Paints the land the way it would look from the air: fields and forest low down, meadow above the tree line, rock on cliffs, snow up high, darker in the river channels."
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
        "realistic",
        "forest",
        "trees",
        "fields",
        "farmland",
        "beach",
        "vegetation"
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
        &BIOMES,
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
        "tree_line",
        "Tree line",
        "Height above which no trees grow; meadow and then stony ground take over above it.",
        Unit::Metres,
        -1000.0,
        6000.0,
        TREE_LINE_DEFAULT_M
    ))
    .param(ParamSchema::float(
        "forest",
        "Forest",
        "How much of the ground below the tree line is wooded, as a share of what the biome usually has.",
        Unit::Ratio,
        0.0,
        2.0,
        1.0
    ))
    .param(ParamSchema::boolean(
        "fields",
        "Fields",
        "Farm fields with hedgerows on low, gentle ground, in biomes that farm.",
        true
    ))
    .param(ParamSchema::enumeration(
        "rock",
        "Rock type",
        "Colour of bare rock: the biome's own, or a rock type.",
        &ROCK_TYPES,
        0
    ))
    .param(ParamSchema::float(
        "sand_hue",
        "Sand hue",
        "Turns the colour of the sand: below zero redder, above zero yellower.",
        Unit::Degrees,
        -40.0,
        40.0,
        0.0
    ))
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
        "Give the shore of the open sea a sandy beach.",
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
    ))
    .param(ParamSchema::float(
        "beach_width",
        "Beach width",
        "How far the sandy shore reaches inland from the sea. Used while Sandy shore is on.",
        Unit::Metres,
        0.0,
        500.0,
        BEACH_DEFAULT_M
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let masks = [1, 2, 3, 4].map(|i| opt_field(inputs, i).map(|f| &**f));
        let c = colour_of(&model_for_node(src, p, masks));
        Ok(vec![Value::Colour(Arc::new(c))])
    }
);
