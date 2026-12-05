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

/// Lambert hillshade; used for thumbnails too. `azimuth_deg` is a maths angle (from +x towards
/// +y); the node's Sun direction is a compass bearing, turned into one on the way in.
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
    .migrate(migrate_hillshade)
    .migrate_slider(migrate_hillshade_slider)
    .param(
        ParamSchema::float(
            HILLSHADE_SUN,
            "Sun direction",
            "Compass bearing of the sun, clockwise from north at the top of the map (0 north, 90 east, 180 south, 270 west).",
            Unit::Degrees,
            0.0,
            360.0,
            45.0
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
            tir_core::migrate::maths_from_bearing(p_f32(p, HILLSHADE_SUN)),
            p_f32(p, "altitude"),
        ))])
    }
);

/// Hillshade's sun, a compass bearing. Projects saved before 15 Nov 2026 kept it under
/// `azimuth` as a maths angle (0 east, 90 towards +y, which is south).
const HILLSHADE_SUN: &str = "sun_bearing";
const OLD_HILLSHADE_SUN: &str = "azimuth";

fn migrate_hillshade(old: &Params) -> Params {
    let mut p = old.clone();
    tir_core::migrate::move_maths_angle(&mut p, OLD_HILLSHADE_SUN, HILLSHADE_SUN);
    p
}

fn migrate_hillshade_slider(old: &str) -> Option<tir_core::SliderRename> {
    (old == OLD_HILLSHADE_SUN).then_some(tir_core::migrate::maths_angle_slider(HILLSHADE_SUN))
}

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
    use tir_core::ParamValue;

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

    /// The hash `surface_colour_saved_by_each_older_tir_paints_as_before` got from the
    /// colour model on mvp/night-1 (commit 8bf6fc9), before it had a sun side. The test
    /// terrain uses `sin` and `cos`, which macOS rounds differently from Windows, so each
    /// platform has its own: the Windows one from 8bf6fc9, the Mac one from v0.5.0, where
    /// Windows still matched its own.
    #[cfg(not(target_os = "macos"))]
    const OLD_PAINT_HASH: u64 = 0x9956_2747_d641_40d6;
    #[cfg(target_os = "macos")]
    const OLD_PAINT_HASH: u64 = 0x3928_fc61_39d1_f00f;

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
        let none = surface_layers_for_node(&h, &p, [None; SURFACE_MASKS]);
        assert!(none[layer("Snow")].iter().all(|&v| v == 0));
    }

    /// Two 20° faces, 50 m below the snow line at their middle, one facing north (the ground
    /// falls towards −y, the top of the map) and one south: the share of each under snow, with
    /// the node's Midday sun at `sun` (its default when `None`), and the north face's snow.
    fn snow_on_faces(sun: Option<&str>) -> (f32, f32, Vec<u8>) {
        let e = tir_core::Extent::square(1000.0);
        let rise = 20f32.to_radians().tan() * 1000.0 / 64.0;
        let face = |falls_north: f32| {
            tir_core::Field::from_fn(64, 64, e, move |_, y| {
                1950.0 + falls_north * (y as f32 - 31.5) * rise
            })
        };
        let reg = crate::registry();
        let schema = reg.schema("surface_colour").unwrap();
        let mut p = schema.default_params();
        p.insert("biome".into(), ParamValue::Enum("alpine".into()));
        p.insert("snow".into(), ParamValue::Bool(true));
        p.insert("snow_line".into(), ParamValue::Float(2000.0));
        p.insert("variation".into(), ParamValue::Float(0.0));
        if let Some(s) = sun {
            p.insert(SUN.into(), ParamValue::Enum(s.into()));
        }
        let snow = |h: &tir_core::Field| {
            surface_layers_for_node(h, &p, [None; SURFACE_MASKS])[layer("Snow")].clone()
        };
        let (north, south) = (snow(&face(1.0)), snow(&face(-1.0)));
        let share = |s: &[u8]| s.iter().filter(|&&v| v > 128).count() as f32 / s.len() as f32;
        (share(&north), share(&south), north)
    }

    #[test]
    fn snow_lies_lower_on_shaded_faces_and_ends_in_a_crisp_edge() {
        // A new node has the midday sun in the south: the north-facing (−y) face is shaded.
        let (north, south, snow) = snow_on_faces(None);
        assert!(north > south + 0.2, "north {north} south {south}");
        // The edge is a few metres of height, not a haze: few pixels are part-covered.
        let part = snow.iter().filter(|&&v| v > 25 && v < 230).count();
        assert!(part <= 3 * 64, "{part} part-covered pixels");
        // With the sun in the north the south face is the shaded one.
        let (north, south, _) = snow_on_faces(Some("north"));
        assert!(south > north + 0.2, "north {north} south {south}");
    }

    /// A Surface Colour saved before 14 Nov 2026 (no Midday sun setting) shades the faces
    /// that are north-facing now (rising towards +y): today's default, a sun in the south. One
    /// saved on 14 Nov with `sun` = north (north then at +y) paints the same, and becomes a
    /// sun in the south; its `sun` = south becomes north. Each paints byte for byte as before
    /// and migrating again changes nothing.
    #[test]
    fn surface_colour_saved_by_each_older_tir_paints_as_before() {
        let reg = crate::registry();
        let schema = reg.schema("surface_colour").unwrap();
        let mut old = Params::new();
        old.insert("biome".into(), ParamValue::Enum("alpine".into()));
        old.insert("snow".into(), ParamValue::Bool(true));
        old.insert("snow_line".into(), ParamValue::Float(2000.0));
        old.insert("tree_line".into(), ParamValue::Float(1900.0));
        // Hills turned every way, across the snow and tree lines.
        let e = tir_core::Extent::square(2000.0);
        let h = tir_core::Field::from_fn(64, 64, e, |x, y| {
            let (u, v) = (x as f32 / 64.0 * 6.3, y as f32 / 64.0 * 6.3);
            1950.0 + 120.0 * u.sin() * v.cos() + 4.0 * y as f32
        });
        // FNV-1a of the layers and the colour.
        let paint_hash = |p: &Params| {
            let got = surface_layers_for_node(&h, p, [None; SURFACE_MASKS]);
            let colour = colour_of(&model_for_node(&h, p, [None; SURFACE_MASKS]));
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            let bytes = got.iter().flatten().copied().chain(
                colour
                    .data
                    .iter()
                    .flat_map(|c| c.iter().flat_map(|v| v.to_bits().to_le_bytes())),
            );
            for b in bytes {
                hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
            }
            hash
        };
        let once = schema.migrate_params(&old);
        assert_eq!(once, old);
        assert_eq!(
            paint_hash(&schema.normalise_params(&old)),
            OLD_PAINT_HASH,
            "before 14 Nov"
        );
        let mut nov14 = old.clone();
        nov14.insert(OLD_SUN.into(), ParamValue::Enum("north".into()));
        let once = schema.migrate_params(&nov14);
        assert_eq!(once[SUN], ParamValue::Enum("south".into()));
        assert!(!once.contains_key(OLD_SUN));
        assert_eq!(schema.migrate_params(&once), once);
        assert_eq!(
            paint_hash(&schema.normalise_params(&nov14)),
            OLD_PAINT_HASH,
            "14 Nov, sun north"
        );
        // A node made on 14 Nov (its sun at −y then, "south") shades the other side, as it did.
        nov14.insert(OLD_SUN.into(), ParamValue::Enum("south".into()));
        let once = schema.migrate_params(&nov14);
        assert_eq!(once[SUN], ParamValue::Enum("north".into()));
        assert_eq!(schema.migrate_params(&once), once);
        let mut north = schema.normalise_params(&old);
        north.insert(SUN.into(), ParamValue::Enum("north".into()));
        assert_eq!(
            paint_hash(&schema.normalise_params(&nov14)),
            paint_hash(&north)
        );
        assert_ne!(paint_hash(&north), OLD_PAINT_HASH);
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
        p.insert(HILLSHADE_SUN.into(), tir_core::ParamValue::Float(90.0));
        let east = cook(
            &Hillshade,
            17,
            e,
            std::slice::from_ref(&Some(h.clone())),
            &p,
        );
        p.insert(HILLSHADE_SUN.into(), tir_core::ParamValue::Float(270.0));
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

    /// A sun at bearing 0 is in the north, at the top of the map (−y): it lights slopes that
    /// face it, falling towards −y.
    #[test]
    fn a_hillshade_sun_in_the_north_lights_the_slopes_facing_the_top_of_the_map() {
        let e = tir_core::Extent::square(1000.0);
        let h = Value::Height(Arc::new(tir_core::Field::from_fn(17, 17, e, |_, y| {
            y as f32 * 30.0
        })));
        let mut p = Hillshade.schema().default_params();
        p.insert(HILLSHADE_SUN.into(), tir_core::ParamValue::Float(0.0));
        let north = cook(
            &Hillshade,
            17,
            e,
            std::slice::from_ref(&Some(h.clone())),
            &p,
        );
        p.insert(HILLSHADE_SUN.into(), tir_core::ParamValue::Float(180.0));
        let south = cook(&Hillshade, 17, e, &[Some(h)], &p);
        let at = |v: &[Value]| v[0].field().unwrap().get(8, 8);
        assert!(at(&north) > at(&south) + 0.2);
    }

    /// A Hillshade saved before 15 Nov 2026 (a maths `azimuth`) shades byte for byte as its
    /// old formula did, converts to a bearing once, and its promoted slider follows.
    #[test]
    fn a_hillshade_saved_with_a_maths_azimuth_shades_the_same_and_converts_once() {
        let e = tir_core::Extent::square(1000.0);
        let f = tir_core::Field::from_fn(17, 17, e, |x, y| {
            ((x as f32 * 0.7).sin() + (y as f32 * 0.4).cos()) * 60.0
        });
        let h = Value::Height(Arc::new(f.clone()));
        let schema = Hillshade.schema();
        for az in [
            None,
            Some(0.0),
            Some(90.0),
            Some(135.5),
            Some(270.0),
            Some(315.0),
        ] {
            let mut old = Params::new();
            if let Some(a) = az {
                old.insert(OLD_HILLSHADE_SUN.into(), tir_core::ParamValue::Float(a));
            }
            let once = schema.migrate_params(&old);
            assert_eq!(schema.migrate_params(&once), once);
            assert!(!once.contains_key(OLD_HILLSHADE_SUN));
            let got = cook(
                &Hillshade,
                17,
                e,
                std::slice::from_ref(&Some(h.clone())),
                &schema.normalise_params(&old),
            );
            let want = hillshade_field(&f, az.unwrap_or(315.0), 45.0);
            assert!(
                got[0]
                    .field()
                    .unwrap()
                    .data
                    .iter()
                    .zip(&want.data)
                    .all(|(a, b)| a.to_bits() == b.to_bits()),
                "{az:?}"
            );
        }
        let r = schema.migrate_slider_for(OLD_HILLSHADE_SUN).unwrap();
        assert_eq!(
            (r.param, r.range(0.0, 360.0)),
            (HILLSHADE_SUN, (0.0, 360.0))
        );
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
        masks: [Option<&tir_core::Field>; SURFACE_MASKS],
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
        let (low, _) = paint_with(&map(300.0), &set, [None; SURFACE_MASKS]);
        let (high, _) = paint_with(&map(3000.0), &set, [None; SURFACE_MASKS]);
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
        let (lo, _) = paint_with(&flat(200.0), &set, [None; SURFACE_MASKS]);
        let (hi, _) = paint_with(&flat(1800.0), &set, [None; SURFACE_MASKS]);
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
        let (c, tropical) = paint_with(
            &face(200.0),
            &[("biome", en("tropical"))],
            [None; SURFACE_MASKS],
        );
        let (_, alpine) = paint_with(
            &face(2600.0),
            &[
                ("biome", en("alpine")),
                ("tree_line", tir_core::ParamValue::Float(1800.0)),
            ],
            [None; SURFACE_MASKS],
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
    fn the_colour_carries_the_share_under_tree_crowns_and_the_crown_width() {
        let e = tir_core::Extent::square(2000.0);
        let flat = tir_core::Field::from_fn(32, 32, e, |_, _| 200.0);
        let share = |c: &ColourField| {
            let cv = c.cover.as_ref().expect("cover");
            assert_eq!(cv.woods.len(), c.data.len());
            cv.woods.iter().sum::<f32>() / cv.woods.len() as f32
        };
        // Rainforest is all crowns; with Forest at 0, none; on bare desert, none.
        let (rain, _) = paint_with(&flat, &[("biome", en("tropical"))], [None; SURFACE_MASKS]);
        assert!(share(&rain) > 0.95, "rainforest {}", share(&rain));
        let (open, _) = paint_with(
            &flat,
            &[
                ("biome", en("tropical")),
                ("forest", tir_core::ParamValue::Float(0.0)),
            ],
            [None; SURFACE_MASKS],
        );
        assert_eq!(share(&open), 0.0);
        let (desert, _) = paint_with(&flat, &[("biome", en("desert"))], [None; SURFACE_MASKS]);
        assert_eq!(share(&desert), 0.0);
        // Snow over the woods hides them.
        let (snowed, _) = paint_with(
            &flat,
            &[
                ("biome", en("tropical")),
                ("snow", tir_core::ParamValue::Bool(true)),
                ("snow_line", tir_core::ParamValue::Float(0.0)),
            ],
            [None; SURFACE_MASKS],
        );
        assert!(share(&snowed) < 0.05, "under snow {}", share(&snowed));
        // Rainforest crowns are broader than temperate ones, and spruce narrower still.
        let crown = |set: &[(&str, tir_core::ParamValue)]| {
            let (c, _) = paint_with(&flat, set, [None; SURFACE_MASKS]);
            c.cover.as_ref().unwrap().crown_m
        };
        let temperate = crown(&[("biome", en("temperate"))]);
        assert!(crown(&[("biome", en("tropical"))]) > temperate);
        assert!(
            crown(&[
                ("biome", en("temperate")),
                ("conifer", tir_core::ParamValue::Float(1.0)),
            ]) < temperate
        );
    }

    #[test]
    fn the_cover_carries_the_conifer_share_of_the_woods() {
        // Rainforest up a hillside to the tree line: broadleaf low, conifer near the line.
        let e = tir_core::Extent::square(4000.0);
        let hill = tir_core::Field::from_fn(48, 48, e, |x, _| 100.0 + x as f32 * 22.0);
        let line = ("tree_line", tir_core::ParamValue::Float(1000.0));
        let check = |c: &ColourField| {
            let cv = c.cover.as_ref().expect("cover");
            assert_eq!(cv.conifer.len(), cv.woods.len());
            for (k, w) in cv.conifer.iter().zip(&cv.woods) {
                assert!((0.0..=1.0).contains(k), "share {k}");
                if *w == 0.0 {
                    assert_eq!(*k, 0.0, "no share without woods");
                }
            }
            cv.conifer
                .iter()
                .zip(&cv.woods)
                .filter(|(_, w)| **w > 0.0)
                .map(|(k, _)| *k)
                .collect::<Vec<f32>>()
        };
        let (mixed, _) = paint_with(
            &hill,
            &[("biome", en("tropical")), line.clone()],
            [None; SURFACE_MASKS],
        );
        let shares = check(&mixed);
        assert!(!shares.is_empty(), "the hillside is wooded");
        assert!(shares.iter().any(|k| *k < 0.5), "broadleaf woods");
        assert!(shares.iter().any(|k| *k > 0.5), "conifer woods");
        // Dark conifer at 1 turns every wood to spruce and fir.
        let (spruce, _) = paint_with(
            &hill,
            &[
                ("biome", en("tropical")),
                line.clone(),
                ("conifer", tir_core::ParamValue::Float(1.0)),
            ],
            [None; SURFACE_MASKS],
        );
        assert!(check(&spruce).iter().all(|k| *k > 0.999));
        // No woods, no conifers.
        let (desert, _) = paint_with(&hill, &[("biome", en("desert"))], [None; SURFACE_MASKS]);
        assert!(check(&desert).is_empty());
    }

    #[test]
    fn the_woods_and_scree_outputs_show_where_the_colour_paints_them() {
        // Temperate hillside from the valley floor up through the tree line to a scree slope.
        let e = tir_core::Extent::square(4000.0);
        let hill = tir_core::Field::from_fn(48, 48, e, |x, y| {
            100.0 + x as f32 * 40.0 + if x > 30 { (x - 30) as f32 * 60.0 } else { 0.0 } + y as f32
        });
        let mut p = SurfaceColour.schema().default_params();
        p.insert("tree_line".into(), tir_core::ParamValue::Float(1200.0));
        let mut inputs = vec![Some(Value::Height(Arc::new(hill.clone())))];
        inputs.extend((0..SURFACE_MASKS + 1).map(|_| None));
        let out = cook(&SurfaceColour, hill.w, hill.extent, &inputs, &p);
        assert_eq!(out.len(), 4, "colour, conifers, broadleaves, scree");
        let Value::Colour(c) = &out[0] else {
            panic!("colour")
        };
        let field = |v: &Value| v.field().expect("a mask").clone();
        let (conifers, broadleaves, scree) = (field(&out[1]), field(&out[2]), field(&out[3]));
        let cv = c.cover.as_ref().expect("cover");
        for i in 0..cv.woods.len() {
            let (k, b) = (conifers.data[i], broadleaves.data[i]);
            assert!((0.0..=1.0).contains(&k) && (0.0..=1.0).contains(&b));
            assert!(
                (k + b - cv.woods[i]).abs() < 1e-5,
                "the kinds add up to the woods"
            );
        }
        assert!(
            conifers.data.iter().any(|v| *v > 0.1),
            "conifers near the line"
        );
        assert!(
            broadleaves.data.iter().any(|v| *v > 0.1),
            "broadleaves lower"
        );
        // Scree is the Scree paint layer's weight, the same as the layers sent to Unreal.
        let layers = surface_layers_for_node(&hill, &p, [None; SURFACE_MASKS]);
        let paint = &layers[layer("Scree")];
        assert!(paint.iter().any(|v| *v > 64), "the steep slope is scree");
        for (s, l) in scree.data.iter().zip(paint) {
            assert!(
                (s * 255.0 - f32::from(*l)).abs() <= 1.0,
                "scree {s} vs layer {l}"
            );
        }
    }

    #[test]
    fn steepest_plants_keeps_a_steep_wall_wooded_and_zero_keeps_the_biome() {
        // A 65° wall, as on a karst tower.
        let e = tir_core::Extent::square(1000.0);
        let rise = 65f32.to_radians().tan() * 1000.0 / 32.0;
        let wall = tir_core::Field::from_fn(32, 32, e, move |x, _| 100.0 + x as f32 * rise);
        let bare = |l: &[Vec<u8>]| {
            let r = &l[layer("Rock")];
            r.iter().map(|&v| f32::from(v)).sum::<f32>() / r.len() as f32 / 255.0
        };
        let tropical = ("biome", en("tropical"));
        let (_, own) = paint_with(
            &wall,
            std::slice::from_ref(&tropical),
            [None; SURFACE_MASKS],
        );
        let (_, zero) = paint_with(
            &wall,
            &[
                tropical.clone(),
                ("plant_slope", tir_core::ParamValue::Float(0.0)),
            ],
            [None; SURFACE_MASKS],
        );
        let (_, clinging) = paint_with(
            &wall,
            &[tropical, ("plant_slope", tir_core::ParamValue::Float(76.0))],
            [None; SURFACE_MASKS],
        );
        assert_eq!(own, zero);
        assert!(bare(&own) > 0.3, "biome's own {}", bare(&own));
        assert!(bare(&clinging) < 0.1, "clinging {}", bare(&clinging));
    }

    #[test]
    fn woods_among_fields_are_lifted_crowns_thinning_to_a_ragged_edge() {
        let e = tir_core::Extent::square(4000.0);
        let flat = tir_core::Field::from_fn(400, 400, e, |_, _| 100.0);
        let on = [("fields", tir_core::ParamValue::Bool(true))];
        let (farmed, _) = paint_with(&flat, &on, [None; SURFACE_MASKS]);
        let cv = farmed.cover.as_ref().expect("cover");
        assert_eq!(cv.lifted.len(), cv.woods.len());
        assert!(cv.lifted.iter().zip(&cv.woods).all(|(l, w)| *l <= *w));
        // Wood parcels: whole woods inside, a band of thinner crowns towards their sides.
        let full = cv.lifted.iter().filter(|&&l| l > 0.95).count();
        let thin = cv.lifted.iter().filter(|&&l| l > 0.2 && l < 0.9).count();
        assert!(full > 0 && thin > full / 10, "full {full}, thinning {thin}");
        // Forest away from fields is not lifted, and a cover without lifted woods is empty.
        let (wild, _) = paint_with(&flat, &[("biome", en("tropical"))], [None; SURFACE_MASKS]);
        assert!(wild.cover.as_ref().unwrap().lifted.is_empty());
    }

    #[test]
    fn fields_are_crisp_parcels_on_low_flat_temperate_ground_and_never_alpine() {
        let e = tir_core::Extent::square(4000.0);
        // About 10 m cells, as a render: hedges are a cell wide.
        let flat = tir_core::Field::from_fn(384, 384, e, |_, _| 100.0);
        let off = [("fields", tir_core::ParamValue::Bool(false))];
        let on = [("fields", tir_core::ParamValue::Bool(true))];
        let (plain, _) = paint_with(&flat, &off, [None; SURFACE_MASKS]);
        let (farmed, _) = paint_with(&flat, &on, [None; SURFACE_MASKS]);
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
                [None; SURFACE_MASKS],
            )
            .0
        };
        assert_eq!(alpine(true).data, alpine(false).data);
    }

    #[test]
    fn fields_are_off_unless_asked_for_and_parcels_vary_in_size() {
        let e = tir_core::Extent::square(4000.0);
        let flat = tir_core::Field::from_fn(256, 256, e, |_, _| 100.0);
        let off = [("fields", tir_core::ParamValue::Bool(false))];
        assert_eq!(
            paint_with(&flat, &[], [None; SURFACE_MASKS]).0.data,
            paint_with(&flat, &off, [None; SURFACE_MASKS]).0.data
        );
        // Parcel areas (counted in 16 m samples) span a wide range, not one grid cell size.
        let mut p = SurfaceColour.schema().default_params();
        p.insert("fields".into(), tir_core::ParamValue::Bool(true));
        let m = model_for_node(&flat, &p, [None; SURFACE_MASKS]);
        let mut area: std::collections::HashMap<(i32, i32, i32), u32> =
            std::collections::HashMap::new();
        for j in 0..250 {
            for i in 0..250 {
                let q = [
                    e.origin_m[0] + i as f32 * 16.0,
                    e.origin_m[1] + j as f32 * 16.0,
                ];
                *area.entry(m.parcel(q).key).or_insert(0) += 1;
            }
        }
        let ha = |n: u32| n as f32 * 256.0 / 10000.0;
        let (lo, hi) = area.values().fold((f32::MAX, 0.0f32), |(l, h), &n| {
            (l.min(ha(n)), h.max(ha(n)))
        });
        assert!(hi > 6.0 * lo.max(0.3), "{lo} .. {hi} ha");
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
        let (_, l) = paint_with(&h, &set, [None; SURFACE_MASKS]);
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
            let (c, _) = paint_with(&cliff, &[("rock", en(rock))], [None; SURFACE_MASKS]);
            let p = c.data[16 * 32 + 16];
            p[0] + p[1] + p[2]
        };
        assert!(lum("chalk") > 2.0 * lum("granite"));
        assert!(lum("granite") > 1.5 * lum("basalt"));
        let (c, _) = paint_with(&cliff, &[("rock", en("sandstone"))], [None; SURFACE_MASKS]);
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
        assert!(!n["fields"].as_bool());
        assert_eq!(p_str(&n, "rock"), "biome");
        assert_eq!(p_str(&n, "biome"), "alpine");
    }

    #[test]
    fn ramp_interpolates() {
        let s = palette("greyscale");
        assert_eq!(ramp(&s, 0.5), [0.5; 3]);
        assert_eq!(ramp(&s, 2.0), [1.0; 3]);
    }

    fn luma(c: [f32; 4]) -> f32 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    #[test]
    fn pans_paint_pale_clay_white_salt_or_dark_gravel_over_the_sand() {
        let e = tir_core::Extent::square(1000.0);
        let flat = tir_core::Field::from_fn(16, 16, e, |_, _| 10.0);
        let one = tir_core::Field::from_fn(16, 16, e, |_, _| 1.0);
        let desert = |cover: &str, pan: Option<&tir_core::Field>| {
            let set = [("biome", en("desert")), ("pan_cover", en(cover))];
            paint_with(&flat, &set, [None, None, None, Some(&one), pan, None])
        };
        let (sand, _) = desert("clay", None);
        let (clay, cl) = desert("clay", Some(&one));
        let (salt, _) = desert("salt", Some(&one));
        let (gravel, gl) = desert("gravel", Some(&one));
        let at = |c: &ColourField| c.data[8 * 16 + 8];
        // Clay is near-white buff, well above the sand; salt whiter still and nearly grey-free.
        assert!(luma(at(&clay)) > 2.0 * luma(at(&sand)), "{:?}", at(&clay));
        // The crust is cracked into polygons a hundred metres across, so judge the mean.
        let mean =
            |c: &ColourField| c.data.iter().map(|&p| luma(p)).sum::<f32>() / c.data.len() as f32;
        assert!(mean(&salt) > mean(&clay), "{} {}", mean(&salt), mean(&clay));
        let s = salt.data.iter().fold([0.0f32; 4], |mut a, p| {
            (0..4).for_each(|k| a[k] += p[k] / salt.data.len() as f32);
            a
        });
        assert!(s[0] - s[2] < 0.05, "salt is white: {s:?}");
        // Gravel is darker than the sand and red-grey: red above blue, less saturated.
        let (g, d) = (at(&gravel), at(&sand));
        assert!(luma(g) < 0.6 * luma(d), "{g:?} {d:?}");
        assert!(g[0] > g[2] && g[2] / g[0] > d[2] / d[0], "{g:?} {d:?}");
        // The pan is a paint layer of its own: soil for clay, scree for gravel.
        assert!(cl[layer("Soil")][8 * 16 + 8] > 240 && cl[layer("Sand")][8 * 16 + 8] < 15);
        assert!(gl[layer("Scree")][8 * 16 + 8] > 240);
        // No pan wired changes nothing.
        let (zero, _) = desert(
            "salt",
            Some(&tir_core::Field::from_fn(16, 16, e, |_, _| 0.0)),
        );
        assert_eq!(zero.data, sand.data);
    }

    /// An ice mask paints white-blue snow and ice on the Snow layer, over bare rock too; where
    /// the ice steepens (an outlet tongue) it is bluer and crossed by crevasses; no ice wired,
    /// or a zero mask, changes nothing.
    #[test]
    fn ice_paints_snow_and_blue_crevassed_tongues() {
        let e = tir_core::Extent::square(2000.0);
        // Left: a gentle 3° dome flank. Right: a 14° icefall. Bottom rows: a 50° rock face.
        let h = tir_core::Field::from_fn(200, 200, e, |x, y| {
            if y >= 180 {
                return 1000.0 + (y - 180) as f32 * 10.0 * 50f32.to_radians().tan();
            }
            let slope: f32 = if x < 100 { 3.0 } else { 14.0 };
            1000.0 + y as f32 * 10.0 * slope.to_radians().tan()
        });
        let one = tir_core::Field::from_fn(200, 200, e, |_, _| 1.0);
        let zero = tir_core::Field::from_fn(200, 200, e, |_, _| 0.0);
        let set = [("biome", en("arctic"))];
        let none = [None; SURFACE_MASKS];
        let (bare, _) = paint_with(&h, &set, none);
        let (iced, l) = paint_with(&h, &set, [None, None, None, None, None, Some(&one)]);
        let (unset, _) = paint_with(&h, &set, [None, None, None, None, None, Some(&zero)]);
        assert_eq!(bare.data, unset.data);
        for (x, y) in [(50, 50), (150, 50), (100, 190)] {
            let i = y * 200 + x;
            assert!(l[layer("Snow")][i] > 240, "({x}, {y}) is not snow");
            let c = iced.data[i];
            assert!(c[2] >= c[0] && luma(c) > 2.0 * luma(bare.data[i]), "{c:?}");
        }
        // The icefall is bluer on average than the dome, and has dark crevasse lines.
        let row = |x0: usize| -> Vec<[f32; 4]> {
            (0..100)
                .map(|k| iced.data[(20 + k) * 200 + x0 + 10])
                .collect()
        };
        let (dome, tongue) = (row(30), row(130));
        let blueness = |v: &[[f32; 4]]| v.iter().map(|c| c[2] / c[0]).sum::<f32>() / v.len() as f32;
        assert!(blueness(&tongue) > blueness(&dome) + 0.02);
        let darkest = |v: &[[f32; 4]]| v.iter().map(|c| luma(*c)).fold(f32::INFINITY, f32::min);
        assert!(darkest(&tongue) < 0.8 * darkest(&dome), "no crevasses");
    }

    #[test]
    fn sand_is_lighter_on_crests_redder_on_slip_faces_and_duller_in_troughs() {
        // A dune 30 m tall across x: a gentle windward back, a crest, a 32° slip face and a
        // flat trough.
        let e = tir_core::Extent::square(1600.0);
        let h = tir_core::Field::from_fn(160, 16, e, |x, _| {
            let xm = x as f32 * 10.0;
            if xm < 600.0 {
                30.0 * (xm / 600.0).powf(0.7)
            } else {
                (30.0 - (xm - 600.0) * 0.62).max(0.0)
            }
        });
        let one = tir_core::Field::from_fn(160, 16, e, |_, _| 1.0);
        let (c, _) = paint_with(
            &h,
            &[
                ("biome", en("desert")),
                ("variation", tir_core::ParamValue::Float(0.0)),
            ],
            [None, None, None, Some(&one), None, None],
        );
        let at = |x: usize| c.data[8 * 160 + x];
        let (crest, slip, trough) = (at(59), at(62), at(68));
        assert!(luma(crest) > luma(trough), "{crest:?} {trough:?}");
        let red = |p: [f32; 4]| p[0] / p[1];
        assert!(red(slip) > red(crest), "{slip:?} {crest:?}");
    }

    #[test]
    fn ground_under_the_sea_is_sand_even_on_a_reef_wall() {
        // The open sea along the left; a 70° reef wall rising from -60 m to just under the
        // surface, then a flat reef top at -1 m out to the right.
        let e = tir_core::Extent::square(800.0);
        let h = tir_core::Field::from_fn(80, 80, e, |x, _| {
            (-60.0 + (x as f32 - 20.0) * 10.0 * 70f32.to_radians().tan()).clamp(-60.0, -1.0)
        });
        let set = [
            ("biome", en("tropical")),
            ("sea", tir_core::ParamValue::Bool(true)),
            ("sea_level", tir_core::ParamValue::Float(0.0)),
        ];
        let (_, l) = paint_with(&h, &set, [None; SURFACE_MASKS]);
        let wall = 40 * 80 + 21;
        assert!(h.slope_deg(21, 40) > 45.0, "{}", h.slope_deg(21, 40));
        assert!(
            l[layer("Rock")][wall] < 10,
            "rock {}",
            l[layer("Rock")][wall]
        );
        assert!(l[layer("Sand")][wall] > 240);
    }

    #[test]
    fn the_shore_floods_the_same_open_sea_as_the_sea_node() {
        // Ground exactly at sea level is dry for the Sea node, so it is no sea floor here.
        let e = tir_core::Extent::square(1000.0);
        let level = tir_core::Field::from_fn(16, 16, e, |x, _| if x < 4 { -1.0 } else { 0.0 });
        let p = {
            let mut p = SurfaceColour.schema().default_params();
            p.insert("sea".into(), tir_core::ParamValue::Bool(true));
            p
        };
        let m = model_for_node(&level, &p, [None; SURFACE_MASKS]);
        let dist = m.sea_dist.as_ref().unwrap();
        let sea = crate::simulate::rivers::open_sea(&level, 0.0);
        for (i, (&d, &s)) in dist.iter().zip(&sea).enumerate() {
            assert_eq!(d == 0.0, s, "cell {i}");
        }
        assert!(sea[0] && !sea[8]);
    }

    #[test]
    fn fall_line_patterns_change_smoothly_from_cell_to_cell_far_from_the_origin() {
        // A point 5 km out whose downhill direction turns by 0.01 rad, as fine relief turns it
        // from one cell to the next: the streak there must barely change, else neighbouring
        // cells land on unrelated parts of it and it breaks into one-cell dashes. Laid along
        // each cell's own direction from the world position, the turn moved it 50 m across.
        let p = [5000.0f32, 4200.0];
        let mut worst = 0.0f32;
        for k in 0..400 {
            let a = k as f32 * 0.0157;
            let (s, c) = a.sin_cos();
            let (s2, c2) = (a + 0.01).sin_cos();
            let n1 = Fall::new(p, [c, s]).noise(4.5, 160.0, 7);
            let n2 = Fall::new(p, [c2, s2]).noise(4.5, 160.0, 7);
            worst = worst.max((n1 - n2).abs());
        }
        assert!(worst < 0.1, "a 0.01 rad turn changes the streak by {worst}");
        // And it does not jump where the fall line turns past the end of the axes (half a
        // turn round is the same line).
        let a = Fall::new(p, [1.0, 1e-4]).noise(8.0, 90.0, 3);
        let b = Fall::new(p, [-1.0, 1e-4]).noise(8.0, 90.0, 3);
        let c = Fall::new(p, [1.0, -1e-4]).noise(8.0, 90.0, 3);
        assert!((a - b).abs() < 0.02 && (a - c).abs() < 0.02, "{a} {b} {c}");
    }

    #[test]
    fn rock_far_from_the_origin_has_no_one_cell_specks_where_fine_relief_turns_the_slope() {
        // A 60° granite face 5 km out in 1.5 m cells, its fall line turned a little from cell
        // to cell by fine ripples (as fine relief turns a 4K build's): the tone of neighbouring
        // cells must stay close. Laid along each cell's own direction, the streaks broke into
        // one-cell dashes here.
        let e = tir_core::Extent {
            origin_m: [5000.0, 4200.0],
            size_m: [192.0, 192.0],
        };
        let face = tir_core::Field::from_fn(128, 128, e, |x, y| {
            1000.0 + y as f32 * 2.6 + 0.4 * (x as f32 * 1.9).sin() * (y as f32 * 1.3).cos()
        });
        let (c, _) = paint_with(
            &face,
            &[("biome", en("desert")), ("rock", en("granite"))],
            [None; SURFACE_MASKS],
        );
        let l = |x: usize, y: usize| luma(c.data[y * 128 + x]);
        let (mut step, mut sum) = (0.0f32, 0.0f32);
        for y in 16..112 {
            for x in 16..112 {
                step += (l(x + 1, y) - l(x, y)).abs();
                sum += l(x, y);
            }
        }
        // About 0.034 of the tone; 0.099 with the streaks laid along each cell's direction.
        let rel = step / sum;
        assert!(rel < 0.06, "neighbouring cells differ by {rel} of the tone");
    }

    #[test]
    fn rock_faces_vary_in_beds_and_stains_and_the_variation_setting_scales_it() {
        // A 62° limestone wall rising 600 m: many beds, streaks and blotches across it. It
        // faces north (−y), the shaded side with the default midday sun, so moss shows too.
        let e = tir_core::Extent::square(400.0);
        let wall = tir_core::Field::from_fn(128, 128, e, |_, y| 1000.0 + y as f32 * 6.0);
        let spread = |variation: f32| {
            let (c, _) = paint_with(
                &wall,
                &[
                    ("biome", en("alpine")),
                    ("rock", en("limestone")),
                    ("variation", tir_core::ParamValue::Float(variation)),
                ],
                [None; SURFACE_MASKS],
            );
            // The middle of the wall: its edges and its clamped gradient are not rock beds.
            let l: Vec<f32> = (32..96usize)
                .flat_map(|y| (32..96usize).map(move |x| (x, y)))
                .map(|(x, y)| luma(c.data[y * 128 + x]))
                .collect();
            let mean = l.iter().sum::<f32>() / l.len() as f32;
            let var = l.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / l.len() as f32;
            var.sqrt() / mean
        };
        let (flat, rich) = (spread(0.0), spread(1.0));
        // About 0.08 here (it was over 0.1): the streaks and stains down the fall line were
        // made softer and shorter so a slope no longer reads as drawn lines.
        assert!(rich > 0.07, "rock tone varies by {rich}");
        assert!(rich > flat * 1.5, "variation 1 {rich} against 0 {flat}");
    }

    #[test]
    fn a_beds_mask_paints_pale_and_dark_bands_across_bare_rock_and_leaves_the_layers() {
        // A 58° sandstone wall in 0.5 m cells; the Beds mask (a Strata Layer output)
        // alternates every 16 rows between a pale bed and a deep orange one.
        let n = 128usize;
        let wall_of = |size: f32, rise: f32| {
            tir_core::Field::from_fn(
                n as u32,
                n as u32,
                tir_core::Extent::square(size),
                move |_, y| y as f32 * rise,
            )
        };
        let wall = wall_of(64.0, 0.8);
        let e = wall.extent;
        let beds = tir_core::Field::from_fn(n as u32, n as u32, e, |_, y| {
            if (y / 16) % 2 == 0 { 0.1 } else { 0.9 }
        });
        let mut p = SurfaceColour.schema().default_params();
        p.insert("biome".into(), en("red_desert"));
        p.insert("rock".into(), en("sandstone"));
        let plain = model_for_node(&wall, &p, [None; SURFACE_MASKS]);
        let mut banded = model_for_node(&wall, &p, [None; SURFACE_MASKS]);
        banded.beds = Some(&beds);
        let (c0, c1) = (colour_of(&plain), colour_of(&banded));
        // Mean luma and blue share of the rows inside each kind of bed (away from the edges).
        let rows = |c: &ColourField, pale: bool| {
            let (mut l, mut b, mut k) = (0.0f32, 0.0f32, 0.0f32);
            for y in 20..108usize {
                if ((y / 16) % 2 == 0) != pale || y % 16 < 2 || y % 16 > 13 {
                    continue;
                }
                for x in 20..108usize {
                    let v = c.data[y * n + x];
                    l += luma(v);
                    b += v[2] / (v[0] + v[1] + v[2]).max(1e-4);
                    k += 1.0;
                }
            }
            (l / k, b / k)
        };
        let ((pale_l, pale_b), (dark_l, dark_b)) = (rows(&c1, true), rows(&c1, false));
        assert!(
            pale_l > dark_l * 1.25,
            "pale beds {pale_l}, others {dark_l}"
        );
        assert!(
            pale_b > dark_b,
            "pale beds bluer (whiter) {pale_b} than orange {dark_b}"
        );
        // Without the mask the two kinds of row look alike.
        let ((a, _), (b, _)) = (rows(&c0, true), rows(&c0, false));
        assert!((a / b - 1.0).abs() < 0.1, "unbanded rows {a} and {b}");
        // It changes colour only, not the paint layers.
        assert_eq!(layers_of(&plain), layers_of(&banded));
        // Where one cell spans several metres of the wall's height, a cell's one bed would be
        // drawn down the face as a streak: the beds fade out there.
        let coarse = wall_of(400.0, 5.4);
        let beds = tir_core::Field {
            extent: coarse.extent,
            ..beds
        };
        let mut banded = model_for_node(&coarse, &p, [None; SURFACE_MASKS]);
        banded.beds = Some(&beds);
        let c = colour_of(&banded);
        let ((a, _), (b, _)) = (rows(&c, true), rows(&c, false));
        assert!((a / b - 1.0).abs() < 0.1, "coarse wall rows {a} and {b}");
    }

    #[test]
    fn rock_beds_fade_where_one_cell_spans_more_height_than_a_bed() {
        // 3.125 m cells. On gentle ground the beds change from one cell to the next; on a wall
        // where one cell spans about 18 m of height they would be sampled at random (and drawn
        // down the wall as vertical streaks), so they are left to the viewport, which draws
        // them per pixel.
        let e = tir_core::Extent::square(400.0);
        let flat = tir_core::Field::from_fn(128, 128, e, |_, _| 0.0);
        let mut p = SurfaceColour.schema().default_params();
        p.insert("rock".into(), en("sandstone"));
        let m = model_for_node(&flat, &p, [None; SURFACE_MASKS]);
        let spread = |slope: f32| {
            let v: Vec<f32> = (0..400)
                .map(|k| m.strata([37.0, 81.0], k as f32 * 0.5, slope))
                .collect();
            v.iter().fold(0.0f32, |a, b| a.max(b.abs()))
        };
        assert!(spread(0.05) > 0.3, "gentle {}", spread(0.05));
        assert!(spread(1.4) < 0.02, "wall {}", spread(1.4));
    }

    #[test]
    fn dense_rainforest_shows_scars_on_steep_ground_and_none_on_flat() {
        let e = tir_core::Extent::square(1000.0);
        let soil = |h: &tir_core::Field| {
            let (_, l) = paint_with(h, &[("biome", en("tropical"))], [None; SURFACE_MASKS]);
            l[layer("Soil")].iter().map(|&v| f32::from(v)).sum::<f32>()
                / (255.0 * l[0].len() as f32)
        };
        let rise = 40f32.to_radians().tan() * 1000.0 / 128.0;
        let steep = tir_core::Field::from_fn(128, 128, e, move |x, _| 200.0 + x as f32 * rise);
        let flat = tir_core::Field::from_fn(128, 128, e, |_, _| 200.0);
        assert!(soil(&steep) > 0.02, "steep scars {}", soil(&steep));
        assert!(soil(&flat) < 0.005, "flat soil {}", soil(&flat));
    }

    #[test]
    fn natural_woods_follow_the_stream_and_leave_open_ground_away_from_it() {
        // Flat temperate ground 3 km across with one stream down the middle: the land along
        // the stream is wooded (dark), the land far from it mostly open (lighter).
        let n = 192;
        let e = tir_core::Extent::square(3000.0);
        let flat = tir_core::Field::from_fn(n, n, e, |_, _| 100.0);
        let flow = tir_core::Field::from_fn(n, n, e, move |x, _| f32::from(x == n / 2));
        let (c, _) = paint_with(&flat, &[], [Some(&flow), None, None, None, None, None]);
        let mpp = 3000.0 / n as f32;
        let mean = |near: bool| {
            let mut v = Vec::new();
            for y in 0..n as usize {
                for x in 0..n as usize {
                    let d = (x as f32 - (n / 2) as f32).abs() * mpp;
                    if (near && d > 10.0 && d < 60.0) || (!near && d > 700.0 && d < 1200.0) {
                        v.push(luma(c.data[y * n as usize + x]));
                    }
                }
            }
            v.iter().sum::<f32>() / v.len() as f32
        };
        let (near, far) = (mean(true), mean(false));
        assert!(
            near < far * 0.85,
            "stream side {near} against open ground {far}"
        );
    }

    #[test]
    fn narrow_ledges_between_cliffs_are_rock_and_scree_not_meadow() {
        // A stepped cliff: 9 m risers at about 80° with 4 m flat ledges between them.
        let n = 160;
        let e = tir_core::Extent::square(320.0);
        let wall = tir_core::Field::from_fn(n, n, e, |x, _| {
            let (step, riser) = (6u32, 4.0f32);
            let k = x / step;
            let i = (x % step) as f32;
            k as f32 * 9.0 * riser / 2.0 + (i.min(riser) / riser) * 9.0 * riser / 2.0
        });
        let (_, l) = paint_with(
            &wall,
            &[
                ("biome", en("alpine")),
                ("tree_line", tir_core::ParamValue::Float(0.0)),
            ],
            [None; SURFACE_MASKS],
        );
        let grass = &l[layer("Grass")];
        let ledges: Vec<f32> = (20..140u32)
            .filter(|x| x % 6 == 5)
            .flat_map(|x| (20..140u32).map(move |y| (x, y)))
            .map(|(x, y)| f32::from(grass[(y * n + x) as usize]) / 255.0)
            .collect();
        let share = ledges.iter().sum::<f32>() / ledges.len() as f32;
        assert!(share < 0.35, "ledges are {share} meadow");
    }

    #[test]
    fn field_parcels_leave_no_slivers_at_farm_block_borders() {
        // Every parcel wholly inside a 5 km square, sampled every 8 m, is at least about 60 m
        // across somewhere: its deepest point lies 25 m or more from its edge.
        let e = tir_core::Extent::square(5000.0);
        let flat = tir_core::Field::from_fn(64, 64, e, |_, _| 50.0);
        let mut p = SurfaceColour.schema().default_params();
        p.insert("fields".into(), tir_core::ParamValue::Bool(true));
        let m = model_for_node(&flat, &p, [None; SURFACE_MASKS]);
        let mut deepest: std::collections::HashMap<(i32, i32, i32), (f32, bool)> =
            std::collections::HashMap::new();
        let n = 600;
        for j in 0..n {
            for i in 0..n {
                let q = [
                    e.origin_m[0] + 100.0 + i as f32 * 8.0,
                    e.origin_m[1] + 100.0 + j as f32 * 8.0,
                ];
                let parcel = m.parcel(q);
                let (key, edge) = (parcel.key, parcel.edge);
                let border = i == 0 || j == 0 || i == n - 1 || j == n - 1;
                let d = deepest.entry(key).or_insert((0.0, false));
                d.0 = d.0.max(edge);
                d.1 |= border;
            }
        }
        let inside: Vec<_> = deepest.values().filter(|d| !d.1).collect();
        assert!(inside.len() > 50, "{} parcels", inside.len());
        let thin = inside.iter().filter(|d| d.0 < 25.0).count();
        assert_eq!(thin, 0, "{thin} slivers of {}", inside.len());
    }

    #[test]
    fn salt_marsh_zones_follow_height_above_the_sea() {
        // Mud, then low marsh, then high marsh, then dry land, each by height alone.
        let at = |z: f32| marsh_zones(z);
        assert!(at(0.5)[0] > 0.99, "{:?}", at(0.5));
        assert!(at(MUD_TOP_M + 0.3)[1] > 0.6, "{:?}", at(MUD_TOP_M + 0.3));
        assert!(at(3.6)[2] > 0.99, "{:?}", at(3.6));
        assert!(at(8.0).iter().all(|&v| v < 1e-6), "{:?}", at(8.0));
        for k in 0..200 {
            let s: f32 = at(k as f32 * 0.05 - 1.0).iter().sum();
            assert!(s <= 1.0 + 1e-5, "zones overlap at {k}: {s}");
        }
        // On a gentle shore rising from the sea the tidal flats are mud (Soil), the marsh
        // above them plants (Grass), olive below and browner higher up, and no beige blots
        // repeat on the dry land: away from the shore it is one even ground.
        let e = tir_core::Extent::square(2000.0);
        let n = 100u32;
        let shore = tir_core::Field::from_fn(n, n, e, |x, _| -2.0 + x as f32 * 14.0 / 99.0);
        let set = [
            ("biome", en("wetland")),
            ("sea", tir_core::ParamValue::Bool(true)),
            ("sea_level", tir_core::ParamValue::Float(0.0)),
            ("forest", tir_core::ParamValue::Float(0.0)),
        ];
        let (c, l) = paint_with(&shore, &set, [None; SURFACE_MASKS]);
        let col = |z: f32| ((z + 2.0) * 99.0 / 14.0).round() as u32;
        let w = |name: &str, z: f32| {
            (20..80u32)
                .map(|y| f32::from(l[layer(name)][(y * n + col(z)) as usize]) / 255.0)
                .sum::<f32>()
                / 60.0
        };
        assert!(w("Soil", 1.0) > 0.6, "mudflat soil {}", w("Soil", 1.0));
        assert!(
            w("Grass", 3.6) > 0.8,
            "high marsh grass {}",
            w("Grass", 3.6)
        );
        let px = |z: f32| c.data[(50 * n + col(z)) as usize];
        let (low, high) = (px(MUD_TOP_M + 0.3), px(3.8));
        assert!(
            high[0] / high[1] > low[0] / low[1] + 0.05,
            "high marsh browner than low: {low:?} {high:?}"
        );
    }

    #[test]
    fn wood_edges_are_a_narrow_band_and_crowns_only_fray_them() {
        // Ill-suited ground never gets a tree and well-suited ground never a gap, whatever
        // the crown noise says, and the change from open to wooded is quick.
        for k in 0..=20 {
            let crown = k as f32 / 10.0 - 1.0;
            assert!(wood_edge(0.3, crown) < 1e-6, "tree on open ground {crown}");
            assert!(wood_edge(0.62, crown) > 0.999, "gap in the wood {crown}");
        }
        let band = (0..=1000)
            .map(|k| k as f32 / 1000.0)
            .filter(|&p| (0.05..0.95).contains(&wood_edge(p, 0.0)))
            .count();
        assert!(band < 120, "edge band {band} of 1000");
    }

    #[test]
    fn terraced_hillsides_are_fields_on_the_treads_not_scree_on_the_risers() {
        // Treads 14 m wide and 9 m risers 4 m wide on a hillside (mean slope about 27°).
        let n = 160u32;
        let e = tir_core::Extent::square(320.0);
        let hill = tir_core::Field::from_fn(n, n, e, |x, _| {
            let m = x as f32 * 2.0;
            let k = (m / 18.0).floor();
            let i = m - k * 18.0;
            k * 9.0 + ((i - 14.0).max(0.0) / 4.0) * 9.0
        });
        let bare = |l: &[Vec<u8>]| {
            let mut s = 0.0;
            for y in 20..140u32 {
                for x in 20..140u32 {
                    let i = (y * n + x) as usize;
                    s += f32::from(l[layer("Scree")][i]) + f32::from(l[layer("Rock")][i]);
                }
            }
            s / (255.0 * 120.0 * 120.0)
        };
        let base = [
            ("biome", en("temperate")),
            ("forest", tir_core::ParamValue::Float(0.0)),
        ];
        let (_, wild) = paint_with(&hill, &base, [None; SURFACE_MASKS]);
        let mut farmed = base.to_vec();
        farmed.push(("fields", tir_core::ParamValue::Bool(true)));
        let (_, terraces) = paint_with(&hill, &farmed, [None; SURFACE_MASKS]);
        assert!(bare(&wild) > 0.15, "wild risers bare {}", bare(&wild));
        assert!(
            bare(&terraces) < 0.05,
            "terrace risers bare {}",
            bare(&terraces)
        );
        // An evenly sloping hillside and a cliff are not terraces.
        assert!(terraced(0.45, 0.02) < 1e-6);
        assert!(terraced(1.1, 0.3) < 1e-6);
        assert!(terraced(0.45, 0.3) > 0.99);
        // A tread's crop is the same along it (a contour) and changes from tread to tread.
        let defaults = SurfaceColour.schema().default_params();
        let m = model_for_node(&hill, &defaults, [None; SURFACE_MASKS]);
        let along: Vec<_> = (0..20)
            .map(|k| m.terrace_colour([100.0, k as f32 * 5.0], 45.0, 0.0))
            .collect();
        let across: Vec<_> = (0..20)
            .map(|k| m.terrace_colour([100.0, 0.0], k as f32 * 9.0, 0.0))
            .collect();
        let spread = |v: &[[f32; 3]]| {
            v.iter().map(|c| c[1]).fold(0.0f32, f32::max)
                - v.iter().map(|c| c[1]).fold(1.0f32, f32::min)
        };
        assert!(
            spread(&along) * 4.0 < spread(&across),
            "along {} across {}",
            spread(&along),
            spread(&across)
        );
    }

    #[test]
    fn upland_cover_follows_snow_lie_aspect_and_exposure() {
        // Lush turf where snow lies and water gathers, dry turf on sunny convex ground.
        let (dry_h, lush_h) =
            meadow_cover(ground_wetness(0.0, 10.0, 0.6, 0.3, 0.0), 0.3, 10.0, 0.0);
        let (dry_c, lush_c) =
            meadow_cover(ground_wetness(0.0, -10.0, 0.3, -0.3, 0.0), -0.3, -10.0, 0.0);
        assert!(lush_h > lush_c + 0.1, "lush {lush_h} {lush_c}");
        assert!(dry_c > dry_h + 0.3, "dry {dry_c} {dry_h}");
        // Noise alone cannot turn a sunny crest lush or a shaded hollow dry.
        let (_, lush_n) =
            meadow_cover(ground_wetness(0.0, -10.0, 0.3, -0.3, 1.0), -0.3, -10.0, 1.0);
        let (dry_n, _) = meadow_cover(ground_wetness(0.0, 10.0, 0.6, 0.3, -1.0), 0.3, 10.0, -1.0);
        assert!(lush_n < 0.05 && dry_n < 0.05, "{lush_n} {dry_n}");
        // The tree line drops on the shaded side and climbs on the sunny side; soil holds
        // steeper in a gully than on a rib.
        assert!(tree_line_shift(0.4) < -50.0 && tree_line_shift(-0.4) > 30.0);
        assert!(soil_hold(10.0) > 0.0 && soil_hold(-10.0) < 0.0);
    }

    #[test]
    fn woods_follow_drainage_lines_up_a_hillside() {
        // A 7° temperate hillside with faint drainage lines every 300 m: the ground along the
        // lines is wooded (darker) and between them open.
        let n = 192u32;
        let e = tir_core::Extent::square(3000.0);
        let mpp = 3000.0 / n as f32;
        let slope = tir_core::Field::from_fn(n, n, e, |_, y| 100.0 + y as f32 * 2.0);
        let flow = tir_core::Field::from_fn(n, n, e, move |x, _| {
            let d = (x as f32 * mpp).rem_euclid(300.0);
            if d < 2.0 * mpp { 0.2 } else { 0.0 }
        });
        let set = [("fields", tir_core::ParamValue::Bool(false))];
        let (c, _) = paint_with(&slope, &set, [Some(&flow), None, None, None, None, None]);
        let (mut near, mut far) = (Vec::new(), Vec::new());
        for y in 20..(n - 20) {
            for x in 20..(n - 20) {
                let d = (x as f32 * mpp)
                    .rem_euclid(300.0)
                    .min(300.0 - (x as f32 * mpp).rem_euclid(300.0));
                let v = luma(c.data[(y * n + x) as usize]);
                if d < 25.0 {
                    near.push(v);
                } else if d > 110.0 {
                    far.push(v);
                }
            }
        }
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        assert!(
            mean(&near) < mean(&far) * 0.85,
            "along drainage {} between {}",
            mean(&near),
            mean(&far)
        );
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
    /// Slope (radians) from which faces darken towards shadowed rock.
    dark_at: f32,
    /// Fields and hedgerows on low, gentle ground.
    fields: bool,
    /// Loose sand (dunes and beaches), and the darker, redder sand of slip faces and troughs.
    sand: [f32; 3],
    sand_shade: [f32; 3],
    /// Sand on crests and windward backs (lighter, yellower) and in the troughs between dunes
    /// (duller, browner).
    sand_crest: [f32; 3],
    sand_trough: [f32; 3],
    /// How much moss and lichen tint shaded, damp rock (0 none, 1 rainforest).
    moss: f32,
    /// Lava flows: lobes of lighter, weathered flow running down the fall line (0 none, 1 full).
    lava: f32,
    /// Desert ground: stony pavement and drifting tone instead of one colour.
    arid: bool,
    /// Upland moor: heather, bracken and rough grass laid by the lie of the land.
    heath: bool,
    /// Salt marsh and fen: mud, low and high marsh in zones by height above the water.
    marsh: bool,
    /// Tundra on permafrost: sedge, tussock and lichen by wetness, ice-wedge polygons.
    tundra: bool,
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

/// The Surface Colour node's Pan cover options.
const PAN_COVERS: [&str; 3] = ["clay", "salt", "gravel"];

/// What a pan of this cover paints: (layer, linear colour). Dry clay pans are near-white
/// buff, salt crust whiter still, and desert gravel (reg, serir) a dark red-grey well below
/// the sand.
fn pan_cover(name: &str) -> (usize, [f32; 3]) {
    match name {
        "salt" => (SOIL, lin([0.94, 0.94, 0.92])),
        "gravel" => (SCREE, lin([0.47, 0.33, 0.25])),
        _ => (SOIL, lin([0.88, 0.84, 0.78])),
    }
}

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
                [0.36, 0.42, 0.22],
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
                [0.22, 0.21, 0.14],
                [0.15, 0.13, 0.12],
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
        // Treeless sedge, moss and lichen: tan and brown, dark olive-brown where wet.
        "tundra" => (
            (
                [0.50, 0.45, 0.31],
                [0.33, 0.32, 0.22],
                [0.46, 0.40, 0.28],
                0.45,
                [0.54, 0.50, 0.38],
                [0.52, 0.49, 0.43],
            ),
            grey,
            [0.21, 0.20, 0.15],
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
        // Deep, saturated green under unbroken canopy; above the tree line low, grey-green
        // scrub and bog (tepui summits, páramo), never lawn.
        "tropical" => (
            (
                [0.17, 0.33, 0.10],
                [0.12, 0.31, 0.08],
                [0.21, 0.37, 0.10],
                0.3,
                [0.28, 0.30, 0.22],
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
            [0.14, 0.24, 0.12],
            [0.10, 0.17, 0.08],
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
            [0.14, 0.24, 0.11],
            [0.10, 0.17, 0.07],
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
        "desert" => ([0.86, 0.49, 0.21], [0.66, 0.32, 0.14]),
        "red_desert" => ([0.80, 0.37, 0.15], [0.58, 0.23, 0.10]),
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
        dark_at: 0.95,
        // Wetland farms the grazing marsh and low ground behind the salt marsh.
        fields: matches!(name, "temperate" | "wetland"),
        sand: lin(turn_hue(sand, sand_hue_deg)),
        sand_shade: lin(turn_hue(sand_shade, sand_hue_deg)),
        sand_crest: lin(turn_hue(
            scale3(sand, 1.05).map(|v| v.min(1.0)),
            sand_hue_deg + 5.0,
        )),
        sand_trough: lin(turn_hue(
            mix3(sand_shade, [0.55, 0.47, 0.40], 0.3),
            sand_hue_deg,
        )),
        moss: match name {
            "tropical" => 0.9,
            "temperate" | "" | "moorland" | "wetland" | "coastal" | "tundra" => 0.6,
            "alpine" | "volcanic" => 0.5,
            _ => 0.0,
        },
        lava: f32::from(name == "volcanic"),
        arid: matches!(name, "desert" | "red_desert"),
        heath: name == "moorland",
        marsh: name == "wetland",
        tundra: name == "tundra",
    }
}

/// Luminance of a linear colour.
fn lum3(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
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
/// Tundra: the wet low ground is judged against the ground this far around (metres).
const TUNDRA_LOW_M: f32 = 220.0;
/// Tundra: a basin this far (metres) below the plain around it is a lake.
const TUNDRA_LAKE_M: f32 = 2.5;
/// Tundra: wet sedge ground reaches this far from a lake (metres), and fills the ground
/// between lakes where they crowd within `TUNDRA_CROWD_M`.
const TUNDRA_BELT_M: f32 = 180.0;
const TUNDRA_CROWD_M: f32 = 260.0;
/// Tundra: ice-wedge polygons are about this wide (metres).
const POLYGON_M: f32 = 44.0;
/// Salt pans: the damp, brown edge gives way to dry white salt over about this far (metres).
const SALT_EDGE_M: f32 = 350.0;
/// Salt pans: the crust's polygons are about this wide (metres).
const SALT_POLYGON_M: f32 = 110.0;

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far the tree line moves (metres) on a face turned `shade` away from the midday sun (about
/// the sine of its slope that way; negative facing the sun): down on the cold, shaded side, up on
/// the sunny side.
fn tree_line_shift(shade: f32) -> f32 {
    -220.0 * shade.max(0.0) + 120.0 * (-shade).max(0.0)
}

/// Fixed axes that patterns drawn down the fall line are laid along (over half a turn).
const FALL_AXES: u32 = 12;

/// Where a point lies along and across the fall line, for patterns drawn down it (streaks,
/// stains, flushes, crevasses).
///
/// A pattern laid along each cell's own downhill direction, from its world position, jumps
/// wherever that direction turns: a world point thousands of metres out moves several
/// metres across the pattern for a thousandth of a radian, so on a finely detailed slope
/// neighbouring cells landed on unrelated parts of it and the streaks broke into one-cell
/// dashes, worse at every finer build. Instead each pattern is laid along a few fixed axes,
/// whose coordinates change smoothly with position, and the two axes either side of the fall
/// line are blended by how near it each lies.
pub(crate) struct Fall {
    p: [f32; 2],
    /// The two axes either side of the fall line (index into the fixed axes).
    axes: [u32; 2],
    /// Their blend weights (sum 1).
    w: [f32; 2],
}

impl Fall {
    /// At world point `p` (metres) with unit downhill direction `dir`.
    pub(crate) fn new(p: [f32; 2], dir: [f32; 2]) -> Self {
        let turn = dir[1].atan2(dir[0]) / std::f32::consts::PI;
        let ax = (turn + 2.0).rem_euclid(1.0) * FALL_AXES as f32;
        let j0 = (ax.floor() as u32).min(FALL_AXES - 1);
        let t = (ax - j0 as f32).clamp(0.0, 1.0);
        Fall {
            p,
            axes: [j0, (j0 + 1) % FALL_AXES],
            w: [1.0 - t, t],
        }
    }

    /// `f(along, across, salt)` on the two axes either side of the fall line, blended.
    /// `salt` differs per axis, so each axis has its own pattern.
    pub(crate) fn blend(&self, f: impl Fn(f32, f32, u32) -> f32) -> f32 {
        let at = |j: u32| {
            let phi = j as f32 * std::f32::consts::PI / FALL_AXES as f32;
            let (s, c) = phi.sin_cos();
            let along = self.p[0] * c + self.p[1] * s;
            let across = -self.p[0] * s + self.p[1] * c;
            f(along, across, j.wrapping_mul(0x9e37_79b9))
        };
        self.w[0] * at(self.axes[0]) + self.w[1] * at(self.axes[1])
    }

    /// Gradient noise (about -1..1) stretched down the fall line: features about `across_m`
    /// wide and `along_m` long. The blend keeps the noise's spread (weights over their norm).
    pub(crate) fn noise(&self, across_m: f32, along_m: f32, seed: u32) -> f32 {
        let norm = (self.w[0] * self.w[0] + self.w[1] * self.w[1])
            .sqrt()
            .max(1e-6);
        self.blend(|along, across, salt| {
            crate::noise::gradient(across / across_m, along / along_m, seed ^ salt)
        }) / norm
    }
}

/// How wet the ground is (0..1) by the lie of the land: along water (`river`, 0..1), in
/// hollows (`hollow`, metres the ground around stands above), low in a valley (`lower`, 0..1)
/// and on the shaded side (`shade`). `drift` (-1..1, broad noise) only nudges it.
fn ground_wetness(river: f32, hollow: f32, lower: f32, shade: f32, drift: f32) -> f32 {
    (0.22
        + 0.5 * river
        + 0.3 * smoothstep(0.0, 12.0, hollow)
        + 0.3 * (lower - 0.5)
        + 0.25 * shade.clamp(0.0, 0.5)
        + 0.1 * drift)
        .clamp(0.0, 1.0)
}

/// Meadow above the tree line by the lie of the land: how much dry and how much lush turf
/// shows, each 0..1. Lush where snow lies late and water gathers (`wet`); dry, thin turf on
/// sunny (`shade` < 0) and convex (`hollow` < 0) ground. `blot` (-1..1 noise) only shifts each
/// a little, so the patches follow the ground.
fn meadow_cover(wet: f32, shade: f32, hollow: f32, blot: f32) -> (f32, f32) {
    let sunny = smoothstep(0.0, 0.35, -shade);
    let convex = smoothstep(1.0, 10.0, -hollow);
    let dry = smoothstep(
        0.15,
        0.85,
        0.5 * sunny + 0.5 * convex + 0.4 * (0.4 - wet) + 0.08 * blot,
    ) * 0.65;
    let lush = smoothstep(0.45, 0.85, wet + 0.06 * blot) * 0.5;
    (dry, lush)
}

/// How much canopy stands where the ground is `present` (0..1) suited to woods: closed canopy
/// on well-suited ground, open ground on poorly suited, changing over a narrow band so a wood
/// has an edge. `crown` (-1..1, crown-sized noise) frays that edge by a tree or so; it never
/// scatters single crowns over a wide band, which reads as dithered noise from the air.
fn wood_edge(present: f32, crown: f32) -> f32 {
    smoothstep(0.4, 0.52, present + 0.05 * crown)
}

/// How much of the ground is farmed terraces (0..1): the slope swings between flat treads and
/// steep risers within a few metres (`steps`, the spread of slope over `LEDGE_M`, radians)
/// while the mean slope over the same reach (`around`, radians) is a hillside's, not a cliff's.
fn terraced(around: f32, steps: f32) -> f32 {
    smoothstep(0.1, 0.18, steps)
        * smoothstep(0.08, 0.16, around)
        * (1.0 - smoothstep(0.7, 0.9, around))
}

/// How much steeper (radians) planted ground keeps its soil in a hollow or gully, where soil
/// and water gather (positive), and how much sooner it gives way on a convex rib (negative).
/// `hollow` is how far the ground around stands above (metres).
fn soil_hold(hollow: f32) -> f32 {
    0.08 * smoothstep(1.0, 12.0, hollow) - 0.06 * smoothstep(1.0, 12.0, -hollow)
}

/// Height above mean sea level (metres) up to which the tidal flats are bare mud.
const MUD_TOP_M: f32 = 2.2;
/// Height above mean sea level (metres) where the low marsh gives way to the high marsh.
const LOW_MARSH_TOP_M: f32 = 2.8;
/// Height above mean sea level (metres) where the high marsh gives way to dry land, a little
/// above the highest tides.
const MARSH_TOP_M: f32 = 4.8;

/// Salt-marsh zones at `z` metres above mean sea level, for a tide range of about 6 m: how
/// much (mudflat, low marsh, high marsh) shows, each 0..1, the rest being dry land. Bare mud
/// below about mid-flood; low marsh (cordgrass, glasswort: greener) a little above; high
/// marsh (sea purslane, rushes: browner) up to the highest tides. Each boundary is a contour,
/// blended over a few tens of centimetres of height.
fn marsh_zones(z: f32) -> [f32; 3] {
    let mud = 1.0 - smoothstep(MUD_TOP_M - 0.3, MUD_TOP_M + 0.3, z);
    let high = smoothstep(LOW_MARSH_TOP_M - 0.25, LOW_MARSH_TOP_M + 0.25, z);
    let land = smoothstep(MARSH_TOP_M - 0.6, MARSH_TOP_M + 0.6, z);
    [mud, (1.0 - mud) * (1.0 - high), high * (1.0 - land)]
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
/// The pale beds a Beds mask paints into layered rock: white limestone and pale clay.
const BED_PALE_SRGB: [f32; 3] = [0.90, 0.82, 0.70];
/// Height one cell may span (metres) before the Beds mask's colours fade on a steep face.
const BED_CELL_RISE_M: f32 = 1.0;
/// Bare glacier ice: a pale blue.
const ICE_SRGB: [f32; 3] = [0.66, 0.78, 0.90];
/// Spacing of crevasses across a steepening glacier (m).
const CREVASSE_M: f32 = 32.0;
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
/// How far a wood among fields is lifted from the forest canopy towards pasture.
const WOODLAND_LIFT: f32 = 0.5;
/// How strongly the height pulls the long hedges round (m of hedge position per metre of
/// height): on slopes they run along the contours.
const CONTOUR_PULL: f32 = 6.0;
/// Width (m) of the wooded and lush belt along a river.
const RIPARIAN_M: f32 = 70.0;
/// Flow (after the 3×3 mean) from which a cell counts as a stream channel, to full.
const CHANNEL_FLOW: (f32, f32) = (0.15, 0.45);
/// Flow from which a cell lies on a drainage line down a hillside, to full: fainter than a
/// channel.
const DRAINAGE_FLOW: (f32, f32) = (0.08, 0.18);
/// Radius (m) of the belt of woods along a drainage line.
const DRAINAGE_M: f32 = 45.0;
/// Width (m) of the broad floodplain woods some stretches of a river carry.
const FLOODPLAIN_M: f32 = 260.0;
/// Radius (m) over which the height that steers hedge directions is smoothed.
const PARCEL_SMOOTH_M: f32 = 120.0;
/// Radius (m) of the neighbourhood that tells the lower slopes and floor of a valley from the
/// high ground around it, for natural woods.
const LOWER_M: f32 = 450.0;
/// Radius (m) over which slope is averaged to find narrow ledges and steps on a cliff.
const LEDGE_M: f32 = 15.0;

/// One field parcel.
#[derive(Clone, Copy)]
struct Parcel {
    /// Which parcel (district, strip, first cut). Tests tell parcels apart by it.
    #[allow(dead_code)]
    key: (i32, i32, i32),
    /// How farmed (0 or 1): the ground at its middle is low, gentle and dry.
    farmed: f32,
    /// Crop index into `CROPS`, or `None` for woods.
    crop: Option<usize>,
    /// Crop colour with this parcel's own tone (linear).
    colour: [f32; 3],
    /// Metres to the nearest side, hedged or not. Tests measure slivers with it; a wood's
    /// crowns thin out towards it.
    edge: f32,
    /// Metres to the nearest hedged side.
    hedge_edge: f32,
    /// Metres to the nearest lane (a track along a strip's side).
    lane_edge: f32,
    /// Direction of the crop rows (cos, sin).
    rows: [f32; 2],
    /// Metres between crop rows.
    row_gap: f32,
    /// Whether a copse stands in this parcel.
    copse: bool,
}

/// Fields keep to slopes gentler than this (radians, about 8°).
const FIELD_SLOPE: f32 = 0.14;
/// Radius (m) of the neighbourhood that tells a valley floor from a ridge, for fields.
const VALLEY_M: f32 = 700.0;

/// How the ground lies at a point, for colouring what stands on it: the shaded side (turned
/// away from the midday sun), crests and hollows (each 0..1).
#[derive(Clone, Copy)]
struct Land {
    shaded: f32,
    crest: f32,
    gully: f32,
}

/// Level ground with no aspect, for places that colour a canopy without the ground's shape.
const FLAT_LAND: Land = Land {
    shaded: 0.0,
    crest: 0.0,
    gully: 0.0,
};

/// Moss and lichen on damp rock (sRGB).
const MOSS_SRGB: [f32; 3] = [0.27, 0.33, 0.15];

/// What the surface model does at a pixel: pull the surface `t` of the way towards a layer's
/// colour, or shade it. The colour brush mixes colours; the weight brush tracks how much of
/// each layer is showing, so paint layers and colours come from one model.
trait Brush {
    fn mix(&mut self, layer: usize, colour: [f32; 3], t: f32);
    /// As `mix`, where `trees` (0..1) of what is laid down stands as tree crowns, `conifer`
    /// (0..1) of them conifers; `lifted` when `colour` is already the wood as seen from above
    /// (see `Cover::lifted`).
    fn mix_trees(
        &mut self,
        layer: usize,
        colour: [f32; 3],
        t: f32,
        _trees: f32,
        _conifer: f32,
        _lifted: bool,
    ) {
        self.mix(layer, colour, t);
    }
    fn shade(&mut self, f: f32);
}

/// The colour, how much of what shows is tree crowns (0..1), how much is lifted crowns
/// (part of the crowns) and how much is conifer crowns (part of the crowns): whatever is laid
/// over the crowns later (scree, snow, a channel) hides that share of them. Last, the Scree
/// paint layer's weight, as the weight brush works it out.
struct ColourBrush([f32; 3], f32, f32, f32, f32);

impl Brush for ColourBrush {
    fn mix(&mut self, layer: usize, colour: [f32; 3], t: f32) {
        self.0 = mix3(self.0, colour, t);
        let t = t.clamp(0.0, 1.0);
        self.1 *= 1.0 - t;
        self.2 *= 1.0 - t;
        self.3 *= 1.0 - t;
        self.4 = self.4 * (1.0 - t) + if layer == SCREE { t } else { 0.0 };
    }
    fn mix_trees(
        &mut self,
        layer: usize,
        colour: [f32; 3],
        t: f32,
        trees: f32,
        conifer: f32,
        lifted: bool,
    ) {
        self.mix(layer, colour, t);
        let added = t.clamp(0.0, 1.0) * trees.clamp(0.0, 1.0);
        self.1 += added;
        self.3 += added * conifer.clamp(0.0, 1.0);
        if lifted {
            self.2 += added;
        }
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
    /// One of `PAN_COVERS`: what the pan mask paints.
    pub pan_cover: &'a str,
    /// Steepest slope plants still cover (degrees); 0 keeps the biome's own.
    pub plant_slope_deg: f32,
    /// How far the woods turn to dark blue-green conifer (0 the biome's own, 1 spruce).
    pub conifer: f32,
    /// How far above the tree line meadow gives way to bare rock, against the usual
    /// distance (1 the usual; lower, rock sooner).
    pub rock_zone: f32,
    /// Width of a tree crown (metres); 0 keeps the usual 11 m.
    pub crown_m: f32,
    /// Fine ground pattern: 0 leaves the cover as it was; 1 breaks fields, marsh and canopy
    /// into small mottled patches, pans and lit crowns.
    pub pattern: f32,
    /// The midday sun is in the north (south of the tropics), so the shaded faces are the
    /// south-facing ones; false, the usual case, puts it in the south. North is −y, the top of
    /// the map.
    pub sun_in_north: bool,
}

impl Default for SurfaceLook<'_> {
    fn default() -> Self {
        SurfaceLook {
            tree_line_m: TREE_LINE_DEFAULT_M,
            forest: 1.0,
            fields: false,
            rock: "biome",
            sand_hue_deg: 0.0,
            beach_m: BEACH_DEFAULT_M,
            pan_cover: "clay",
            plant_slope_deg: 0.0,
            conifer: 0.0,
            rock_zone: 1.0,
            crown_m: 0.0,
            pattern: 0.0,
            sun_in_north: false,
        }
    }
}

const TREE_LINE_DEFAULT_M: f32 = 2000.0;
/// Spruce and fir seen from the air: dark, a little blue (sRGB).
const DARK_CONIFER_SRGB: [f32; 3] = [0.06, 0.115, 0.095];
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
    conifer: f32,
    rock_zone: f32,
    crown_m: f32,
    /// Width of a tree crown as the viewport draws the woods (metres).
    tree_crown_m: f32,
    pattern: f32,
    fields: bool,
    beach_m: f32,
    mpp: f32,
    flow: Option<tir_core::Field>,
    /// How far the ground around lies above each cell, over `HOLLOW_M` (metres; + hollow).
    hollow: tir_core::Field,
    /// The height smoothed over `HOLLOW_M`: its downhill direction steers the patterns drawn
    /// down the fall line ([`Surface::fall_dir`]).
    broad: tir_core::Field,
    /// Distance from each cell to the open sea (water joined to the map edge), in metres.
    sea_dist: Option<Vec<f32>>,
    /// How far each cell stands above what still counts as low ground around it (metres;
    /// fields only where ≤ 0), so ridges between valleys stay wooded. Only with fields on.
    ridge: Option<tir_core::Field>,
    /// The height smoothed over `PARCEL_SMOOTH_M`, which steers the parcels. Fields only.
    smooth_h: Option<tir_core::Field>,
    /// How near water each cell is (0..1): the flow mask blurred over `RIPARIAN_M`.
    near_water: Option<tir_core::Field>,
    /// How near water each cell is over the wider `FLOODPLAIN_M` (0..1). Only where the
    /// biome grows woods.
    floodplain: Option<tir_core::Field>,
    /// How near a drainage line (a hollow or stream head down a hillside) each cell is
    /// (0..1), over `DRAINAGE_M`. Only where the biome grows woods and flow is given.
    drainage: Option<tir_core::Field>,
    /// How low each cell lies in its neighbourhood (0 high ground, 1 the valley floor and
    /// lower slopes), over `LOWER_M`. Only where the biome grows woods.
    lower: Option<tir_core::Field>,
    /// Slope (radians) averaged over `LEDGE_M`: high on a narrow ledge between steep faces,
    /// lower on open ground at the top or foot of a wall.
    wall: tir_core::Field,
    /// How much slope varies over `LEDGE_M` (radians, standard deviation): high on a stepped
    /// face of ledges and risers, low on an evenly steep or evenly rough slope.
    steps: tir_core::Field,
    /// How far the ground around lies above each cell over `TUNDRA_LOW_M` (metres; + low).
    /// Tundra only.
    tundra_low: Option<tir_core::Field>,
    /// How wet the ground is from lakes near it (0..1): a belt around each lake and the
    /// whole ground between lakes where they crowd. Tundra only.
    tundra_wet: Option<tir_core::Field>,
    /// How far into a salt pan each cell lies (0 at the edge, 1 over `SALT_EDGE_M` in). Salt
    /// pans only.
    salt_inner: Option<tir_core::Field>,
    deposit: Option<&'a tir_core::Field>,
    wear: Option<&'a tir_core::Field>,
    bare_sand: Option<&'a tir_core::Field>,
    /// Pan mask and what it paints: (layer, colour).
    pan: Option<&'a tir_core::Field>,
    pan_cover: (usize, [f32; 3]),
    /// Glacier ice mask (an Ice Cap's ice): snow and ice, crevassed where it steepens.
    ice: Option<&'a tir_core::Field>,
    seed: u32,
    variation: f32,
    sea_level_m: Option<f32>,
    /// Plants cling to steep walls (the Steepest plants setting is on).
    clings: bool,
    /// How strongly rock shows beds (1 sedimentary and flow rock, 0 granite and other
    /// crystalline rock).
    bedding: f32,
    /// A Strata node's Layer mask: each bed its own colour on bare rock and scree.
    beds: Option<&'a tir_core::Field>,
    /// +1 with the midday sun in the south (shaded, north-facing faces rise towards +y, away
    /// from north at −y), −1 with it in the north (shaded faces rise towards −y). See
    /// [`SurfaceModel::away`].
    sun_y: f32,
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
        pan: Option<&'a tir_core::Field>,
        ice: Option<&'a tir_core::Field>,
        seed: u32,
        variation: f32,
        sea_level_m: Option<f32>,
        look: &SurfaceLook,
    ) -> Self {
        let mut pal = biome_palette(biome, rock_type(look.rock), look.sand_hue_deg);
        if look.plant_slope_deg > 0.0 {
            // Plants cling up to the chosen slope (tropical karst is wooded on 70° walls);
            // scree and bare rock start there, bare rock on the steepest faces only.
            let s = look.plant_slope_deg.to_radians();
            pal.forest_slope = s;
            pal.scree_at = s - 0.12;
            pal.rock_at = s - 0.08;
            pal.dark_at = pal.dark_at.max(s - 0.08);
        }
        if look.conifer > 0.0 {
            // Dark conifer country: the open ground is muted too, tawny meadow and dull
            // green turf instead of lawn colours, so the woods read as the dark mass.
            let k = look.conifer.clamp(0.0, 1.0) * 0.7;
            pal.ground = mix3(pal.ground, lin([0.22, 0.28, 0.14]), k);
            pal.lush = mix3(pal.lush, lin([0.17, 0.25, 0.13]), k);
            pal.patch = mix3(pal.patch, lin([0.30, 0.31, 0.17]), k);
            pal.upland = mix3(pal.upland, lin([0.33, 0.31, 0.20]), k);
        }
        let (lo, hi) = height.min_max();
        // With no snow line given, the biome's share of the land's height range.
        let lo = sea_level_m.map_or(lo, |s| lo.max(s).min(hi));
        let snow_line = snow_line_m.unwrap_or(if pal.snow_share > 1.0 {
            1e9
        } else {
            lo + (hi - lo).max(1.0) * pal.snow_share
        });
        let mpp = height.extent.metres_per_px(height.w).max(1e-6);
        // The drainage lines down every hillside (hollows and the heads of streams, fainter
        // flow than a channel), widened into a belt: woods follow them up the slopes. A line
        // is a cell or two wide; blurred and rescaled it becomes a belt about `DRAINAGE_M`
        // wide either side.
        let drainage = flow
            .filter(|_| pal.forest_cover * look.forest > 0.0)
            .map(|f| {
                let lines = tir_core::Field::from_fn(f.w, f.h, f.extent, |x, y| {
                    smoothstep(DRAINAGE_FLOW.0, DRAINAGE_FLOW.1, f.get(x, y))
                });
                let sigma = DRAINAGE_M / mpp;
                let blur = crate::util::gaussian_blur(&lines, sigma);
                let k = sigma * 2.5066 * 0.5;
                tir_core::Field::from_fn(f.w, f.h, f.extent, |x, y| (blur.get(x, y) * k).min(1.0))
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
        let blurred = crate::util::gaussian_blur(height, HOLLOW_M / mpp);
        let hollow = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
            (blurred.get(x, y) - height.get(x, y)).clamp(-60.0, 60.0)
        });
        let sea_dist = sea_level_m.map(|sea| {
            // The same open sea the Sea node floods: ground below the level joined to the edge.
            let inside = crate::simulate::rivers::open_sea(height, sea);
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
        let smooth_h = (pal.fields && look.fields)
            .then(|| crate::util::gaussian_blur(height, PARCEL_SMOOTH_M / mpp));
        // Only the channels themselves count as water: a flow mask is faint over every
        // hillside that drains, and blurred and rescaled that faint flow would read as a
        // stream everywhere.
        let channels = flow.as_ref().map(|f| {
            tir_core::Field::from_fn(f.w, f.h, f.extent, |x, y| {
                smoothstep(CHANNEL_FLOW.0, CHANNEL_FLOW.1, f.get(x, y))
            })
        });
        // A channel is a thin line; blurred and rescaled it becomes a belt along the water.
        let near_water = channels.as_ref().map(|f| {
            let sigma = RIPARIAN_M / mpp;
            let blur = crate::util::gaussian_blur(f, sigma);
            let k = sigma * 2.5066;
            tir_core::Field::from_fn(f.w, f.h, f.extent, |x, y| (blur.get(x, y) * k).min(1.0))
        });
        // Lower ground: how far below the neighbourhood's mean a cell lies, against how much
        // that neighbourhood varies, so a valley floor counts whatever the relief.
        let lower = (pal.forest_cover * look.forest > 0.0).then(|| {
            let sigma = LOWER_M / mpp;
            let mean = crate::util::gaussian_blur(height, sigma);
            let dev = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                (height.get(x, y) - mean.get(x, y)).powi(2)
            });
            let var = crate::util::gaussian_blur(&dev, sigma);
            // The blur repeats the edge cells past the map's edge, which biases the mean
            // there; near the edge the measure fades to neutral.
            let (w, h) = (height.w as f32, height.h as f32);
            tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                let below = mean.get(x, y) - height.get(x, y);
                let low = smoothstep(-0.6, 0.8, below / var.get(x, y).max(0.0).sqrt().max(20.0));
                let edge = (x as f32)
                    .min(y as f32)
                    .min(w - 1.0 - x as f32)
                    .min(h - 1.0 - y as f32);
                0.5 + (low - 0.5) * smoothstep(0.5 * sigma, 1.5 * sigma, edge)
            })
        });
        let slope = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
            height.slope_deg(x, y).to_radians()
        });
        let wall = crate::util::gaussian_blur(&slope, LEDGE_M / mpp);
        let sq = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
            slope.get(x, y).powi(2)
        });
        let sq = crate::util::gaussian_blur(&sq, LEDGE_M / mpp);
        let steps = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
            (sq.get(x, y) - wall.get(x, y).powi(2)).max(0.0).sqrt()
        });
        let floodplain = channels
            .as_ref()
            .filter(|_| pal.forest_cover * look.forest > 0.0)
            .map(|f| {
                let sigma = FLOODPLAIN_M / mpp;
                let blur = crate::util::gaussian_blur(f, sigma);
                let k = sigma * 2.5066;
                tir_core::Field::from_fn(f.w, f.h, f.extent, |x, y| (blur.get(x, y) * k).min(1.0))
            });
        let tundra_low = pal.tundra.then(|| {
            let mean = crate::util::gaussian_blur(height, TUNDRA_LOW_M / mpp);
            tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                (mean.get(x, y) - height.get(x, y)).clamp(-20.0, 20.0)
            })
        });
        let tundra_wet = tundra_low.as_ref().map(|low| {
            // Lakes are the basins well below the plain around them.
            let water: Vec<bool> = low.data.iter().map(|&l| l > TUNDRA_LAKE_M).collect();
            let dist = crate::geology::distance_to(&water, height.w as usize, height.h as usize);
            let mask = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                f32::from(water[(y * height.w + x) as usize])
            });
            let crowd = crate::util::gaussian_blur(&mask, TUNDRA_CROWD_M / mpp);
            tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                let d = dist[(y * height.w + x) as usize] * mpp;
                let belt = 1.0 - smoothstep(TUNDRA_BELT_M * 0.2, TUNDRA_BELT_M, d);
                belt.max(0.85 * smoothstep(0.1, 0.3, crowd.get(x, y)))
            })
        });
        let salt_inner = pan.filter(|_| look.pan_cover == "salt").map(|m| {
            let m = tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                let q = height.extent.world_at(x, y, height.w, height.h);
                m.sample_world(q[0], q[1]).clamp(0.0, 1.0)
            });
            let blur = crate::util::gaussian_blur(&m, SALT_EDGE_M / mpp);
            tir_core::Field::from_fn(height.w, height.h, height.extent, |x, y| {
                smoothstep(0.5, 0.97, blur.get(x, y)) * m.get(x, y)
            })
        });
        SurfaceModel {
            height,
            tundra_low,
            tundra_wet,
            salt_inner,
            ridge,
            smooth_h,
            near_water,
            floodplain,
            drainage,
            lower,
            wall,
            steps,
            wet_sand: mix3(pal.sand_shade, lin([0.40, 0.36, 0.30]), 0.5),
            pal,
            snow: lin(SNOW_SRGB),
            snow_line,
            tree_line: look.tree_line_m,
            forest: look.forest.clamp(0.0, 2.0),
            conifer: look.conifer.clamp(0.0, 1.0),
            rock_zone: look.rock_zone.clamp(0.1, 1.5),
            crown_m: if look.crown_m > 0.0 {
                look.crown_m
            } else {
                11.0
            },
            // Real crowns, whatever size the canopy colour's pattern has: rainforest crowns
            // are broad, the few trees of moor and marsh small, spruce and fir narrow.
            tree_crown_m: match biome {
                "tropical" => 14.0,
                "moorland" | "coastal" | "wetland" => 7.0,
                _ => 10.0,
            } * (1.0 - 0.4 * look.conifer.clamp(0.0, 1.0)),
            pattern: look.pattern.clamp(0.0, 1.0),
            fields: look.fields,
            beach_m: look.beach_m.max(0.0),
            mpp,
            flow,
            hollow,
            broad: blurred,
            sea_dist,
            deposit,
            wear,
            bare_sand,
            pan,
            pan_cover: pan_cover(look.pan_cover),
            ice,
            seed,
            variation,
            sea_level_m,
            clings: look.plant_slope_deg > 0.0,
            bedding: match look.rock {
                "limestone" | "chalk" | "sandstone" | "basalt" | "varnished" => 1.0,
                "granite" => 0.0,
                _ => match biome {
                    "desert" | "red_desert" | "volcanic" => 0.8,
                    _ => 0.0,
                },
            },
            beds: None,
            sun_y: if look.sun_in_north { -1.0 } else { 1.0 },
        }
    }

    /// `c` (a bare rock or scree colour) as the bed at world point `p` colours it, by the
    /// Beds mask: white limestone and pale clay, the rock's own colour, pink and deep orange
    /// iron-stained beds, so the beds read as bands across every exposed slope. `c` unchanged
    /// with no Beds mask. On a face so steep that one cell spans more height than a thin bed
    /// (`slope` in radians) the beds fade out: a cell's one bed would be drawn down the whole
    /// face as a vertical streak (the viewport draws bedding on such faces per pixel).
    fn bed_tint(&self, c: [f32; 3], p: [f32; 2], slope: f32, strength: f32) -> [f32; 3] {
        let Some(m) = self.beds else { return c };
        let step = slope.min(1.55).tan() * self.mpp;
        let strength = strength * (1.0 - smoothstep(BED_CELL_RISE_M, 3.0 * BED_CELL_RISE_M, step));
        let v = m.sample_world(p[0], p[1]).clamp(0.0, 1.0);
        let l = lum3(c);
        let target = if v < 0.22 {
            // Pale beds keep a little of the rock's tint.
            mix3(lin(BED_PALE_SRGB), c, 0.25)
        } else if v < 0.55 {
            // Most beds: the rock's colour, a little paler.
            mix3(c, lin(BED_PALE_SRGB), 0.2)
        } else if v < 0.8 {
            [c[0] * 1.1, c[1] * 0.9, c[2] * 0.92]
        } else {
            [c[0] * 1.12, c[1] * 0.8, c[2] * 0.62]
        };
        // Keep the brightness the light and the rock's own pattern gave the colour, except
        // for the pale beds, which are lighter.
        let target = if v < 0.55 {
            target
        } else {
            scale3(target, l / lum3(target).max(1e-4))
        };
        mix3(c, target, strength.clamp(0.0, 1.0))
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

    /// The fall line's direction at a pixel (unit, along x and y; it points uphill, which the
    /// patterns laid along it do not mind) of the ground smoothed over `HOLLOW_M`, so it turns
    /// smoothly from cell to cell; (1, 0) on flat ground.
    fn fall_dir(&self, x: u32, y: u32) -> [f32; 2] {
        let (xi, yi) = (x as i64, y as i64);
        let at = |dx: i64, dy: i64| self.broad.get_clamped(xi + dx, yi + dy);
        let g = [at(1, 0) - at(-1, 0), at(0, 1) - at(0, -1)];
        let l = (g[0] * g[0] + g[1] * g[1]).sqrt();
        if l < 1e-9 {
            [1.0, 0.0]
        } else {
            [g[0] / l, g[1] / l]
        }
    }

    /// How far the ground rises towards the midday sun along y (rise per metre): positive on a
    /// face turned away from the sun, the shaded side. With the sun in the south (north = −y)
    /// that is a north-facing face, whose ground rises towards +y.
    #[inline]
    fn away(&self, grad: [f32; 2]) -> f32 {
        self.sun_y * grad[1]
    }

    /// How much snow lies at a pixel (0..1). The line drops on shaded faces (turned away from
    /// the midday sun: north-facing with the sun in the south), in hollows such as couloirs and
    /// cirques and in gullies where avalanches gather snow, and rises on sunny faces and on
    /// ribs the wind scours. Only fine noise breaks the edge, so the pattern follows the
    /// ground. Ground steeper than about 40° sheds snow, couloirs a little less.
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
        // About sin(slope) on a face turned away from the sun, minus that on one turned to it.
        let shade = self.away(grad) / (1.0 + gx * gx + gy * gy).sqrt();
        let hollow = hollow.clamp(-30.0, 30.0);
        let gully = smoothstep(0.3, 0.75, fl);
        let seed = self.seed ^ 0x5e0;
        let v = self.variation;
        let ragged = (crate::noise::gradient(p[0] / 140.0, p[1] / 140.0, seed) * 30.0
            + crate::noise::gradient(p[0] / 35.0, p[1] / 35.0, seed ^ 0x51) * 12.0)
            * v;
        let line = self.snow_line - shade.max(0.0) * 300.0 + (-shade).max(0.0) * 80.0
            - hollow * if hollow > 0.0 { 9.0 } else { 3.0 }
            - gully * 150.0
            + ragged;
        let lies = smoothstep(line - 6.0, line + 6.0, hm);
        let couloir = smoothstep(2.0, 12.0, hollow).max(gully);
        let steepest = 0.66 + 0.06 * smoothstep(0.0, 600.0, hm - line) + 0.08 * couloir;
        let fine = crate::noise::gradient(p[0] / 25.0, p[1] / 25.0, seed ^ 0x53) * 0.04 * v;
        lies * (1.0 - smoothstep(steepest, steepest + 0.08, slope + fine))
    }

    /// Glacier ice where the ice mask is `s`: snow-covered firn on the cap (whose surface slopes
    /// a few degrees), turning to bluer bare ice where it steepens into an icefall or a
    /// tongue's snout, crossed there by crevasses across the flow in patches. All of it is the
    /// Snow paint layer.
    fn paint_ice<B: Brush>(&self, s: f32, p: [f32; 2], grad: [f32; 2], fall: &Fall, b: &mut B) {
        if s <= 0.0 {
            return;
        }
        let gl = (grad[0] * grad[0] + grad[1] * grad[1]).sqrt();
        // About 7° to 17°: an ice cap's dome is gentler, icefalls and snouts steeper.
        let steep = smoothstep(0.12, 0.3, gl);
        let blue = lin(ICE_SRGB);
        b.mix(SNOW, mix3(self.snow, blue, 0.15 + 0.6 * steep), s);
        if steep <= 0.0 {
            return;
        }
        let seed = self.seed ^ 0x1ce;
        // Each axis's crevasses are cut before the two are blended: blending the waves first
        // left only the overlaps of two crest families above the cut, short dashes.
        let cracks = fall.blend(|along, across, k| {
            let wobble = crate::noise::gradient(across / 150.0, along / 150.0, seed ^ k) * 25.0;
            smoothstep(
                0.7,
                0.95,
                ((along + wobble) / CREVASSE_M * std::f32::consts::TAU).cos(),
            )
        });
        let patch = smoothstep(
            0.0,
            0.35,
            crate::noise::gradient(p[0] / 400.0, p[1] / 400.0, seed ^ 0x9),
        );
        let crevasse = cracks * steep * patch;
        b.mix(SNOW, scale3(blue, 0.45), crevasse * s * 0.8);
    }

    /// The enclosure coordinates of a ground point: (F, G). Hedges lie along whole values of
    /// F (long lines) and G (cross cuts). Both are the ground's own coordinates pushed about
    /// by slow noise, so the long hedges bend and change direction from one neighbourhood
    /// to the next, and F also follows the height, so on slopes they run along the contours.
    fn enclosure(&self, p: [f32; 2], seed: u32) -> [f32; 2] {
        use tir_core::hash::hash2;
        let g = crate::noise::gradient;
        let ang = hash2(1, 2, seed ^ 0x3) * std::f32::consts::PI;
        let (s, c) = ang.sin_cos();
        let (u, v) = (p[0] * c + p[1] * s, -p[0] * s + p[1] * c);
        let h = self
            .smooth_h
            .as_ref()
            .map_or(0.0, |f| f.sample_world(p[0], p[1]));
        let f = v
            + 650.0 * g(p[0] / 2600.0, p[1] / 2600.0, seed ^ 0x51)
            + 110.0 * g(p[0] / 800.0, p[1] / 800.0, seed ^ 0x53)
            + 12.0 * g(p[0] / 150.0, p[1] / 150.0, seed ^ 0x55)
            + CONTOUR_PULL * h;
        let gg = u
            + 500.0 * g(p[0] / 2200.0 + 4.1, p[1] / 2200.0 + 8.3, seed ^ 0x52)
            + 90.0 * g(p[0] / 700.0 + 1.7, p[1] / 700.0 + 5.9, seed ^ 0x54)
            + 12.0 * g(p[0] / 140.0 + 3.3, p[1] / 140.0 + 2.2, seed ^ 0x56);
        [f, gg]
    }

    /// The parcel at a world point: strips between whole values of F of mixed widths, cut
    /// across by hedges that run on through several strips (strips in a run share their cuts)
    /// and are missing in places, so parcels are long rectangles and wedges of many sizes.
    fn parcel(&self, p: [f32; 2]) -> Parcel {
        use tir_core::hash::hash2;
        let seed = self.seed ^ 0xf1e1d;
        let d = 6.0;
        let [f0, g0] = self.enclosure(p, seed);
        let [fx, gx] = self.enclosure([p[0] + d, p[1]], seed);
        let [fy, gy] = self.enclosure([p[0], p[1] + d], seed);
        // Jacobian of (F, G) with respect to the ground.
        let j = [
            [(fx - f0) / d, (fy - f0) / d],
            [(gx - g0) / d, (gy - g0) / d],
        ];
        let (nf, ng) = (
            (j[0][0] * j[0][0] + j[0][1] * j[0][1]).sqrt().max(0.3),
            (j[1][0] * j[1][0] + j[1][1] * j[1][1]).sqrt().max(0.3),
        );
        let (f, gc) = (f0, g0);
        // Strips: sides near multiples of the strip width, nudged either way.
        let sw = 190.0;
        let edge_f = |n: i32| (n as f32 + 0.5 * (hash2(n, 3, seed ^ 0x6) - 0.5)) * sw;
        let n0 = (f / sw).floor() as i32;
        let n = if edge_f(n0 + 1) <= f {
            n0 + 1
        } else if edge_f(n0) <= f {
            n0
        } else {
            n0 - 1
        };
        let (fa, fb) = (edge_f(n), edge_f(n + 1));
        // Strips with the same run number share their cross cuts.
        let run = ((crate::noise::gradient((fa + fb) * 0.5 / 560.0, 0.37, seed ^ 0x7) * 0.5 + 0.5)
            * 4.0)
            .floor() as i32;
        let cl = 280.0 + 120.0 * hash2(run, 5, seed ^ 0x8);
        let off = hash2(run, 6, seed ^ 0x9) * cl;
        let cut = |m: i32| (m as f32 + 0.5 * (hash2(m, run, seed ^ 0xa) - 0.5)) * cl - off;
        let present = |m: i32| hash2(m, run, seed ^ 0xb) < 0.72;
        let m0 = ((gc + off) / cl).floor() as i32;
        let m = if cut(m0 + 1) <= gc {
            m0 + 1
        } else if cut(m0) <= gc {
            m0
        } else {
            m0 - 1
        };
        // The parcel runs from the nearest cut that is present behind to the one ahead.
        let mut back = m;
        while !present(back) && back > m - 4 {
            back -= 1;
        }
        let mut fore = m + 1;
        while !present(fore) && fore < m + 5 {
            fore += 1;
        }
        let (ga, gb) = (cut(back), cut(fore));
        // Metres to each side: below, above (the strips' long sides), behind, ahead.
        let sides = [(f - fa) / nf, (fb - f) / nf, (gc - ga) / ng, (gb - gc) / ng];
        let long_hedge = |a: i32| hash2(a, 8, seed ^ 0xc) < 0.9;
        let lane = |a: i32| hash2(a, 9, seed ^ 0xd) < 0.06;
        let hedged = [long_hedge(n), long_hedge(n + 1), true, true];
        let edge = sides.into_iter().fold(f32::INFINITY, f32::min);
        let hedge_edge = (0..4)
            .filter(|&i| hedged[i])
            .map(|i| sides[i])
            .fold(f32::INFINITY, f32::min);
        let lane_edge = [(lane(n), sides[0]), (lane(n + 1), sides[1])]
            .into_iter()
            .filter(|l| l.0)
            .map(|l| l.1)
            .fold(f32::INFINITY, f32::min);
        // The parcel's middle on the ground: two Newton steps from here.
        let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
        let det = if det.abs() < 0.05 { 0.05 } else { det };
        let target = [(fa + fb) * 0.5, (ga + gb) * 0.5];
        let (df, dg) = (target[0] - f0, target[1] - g0);
        let mid = [
            p[0] + (j[1][1] * df - j[0][1] * dg) / det,
            p[1] + (-j[1][0] * df + j[0][0] * dg) / det,
        ];
        let id = hash2(back, n, seed ^ 0xe);
        let pc = n ^ back.wrapping_mul(31);
        // Tone: lighter or darker, a touch warmer or greener.
        let tone = 0.86 + 0.28 * hash2(pc, 1, seed ^ 0x11);
        let warm = 0.93 + 0.14 * hash2(pc, 2, seed ^ 0x12);
        // Crop rows run along the strip.
        let (rows_x, rows_y) = (-j[0][1] / nf, j[0][0] / nf);
        let mut parcel = Parcel {
            key: (n, back, 0),
            farmed: self.farmed_at(mid),
            crop: None,
            colour: [0.0; 3],
            edge,
            hedge_edge,
            lane_edge,
            rows: [rows_x, rows_y],
            row_gap: 7.0 + 8.0 * hash2(pc, 3, seed ^ 0x14),
            copse: hash2(pc, 4, seed ^ 0x15) < 0.35,
        };
        // Pick a crop by its share; what is left over is woods.
        let mut acc = 0.0;
        for (i, (crop, share)) in CROPS.into_iter().enumerate() {
            acc += share;
            if id < acc {
                let l = lin(crop);
                parcel.crop = Some(i);
                parcel.colour = scale3([l[0] * warm, l[1], l[2] / warm], tone);
                break;
            }
        }
        parcel
    }

    /// Whether ground at a world point is farmed (1) or not (0): low, gentle, dry, not a crest.
    fn farmed_at(&self, mid: [f32; 2]) -> f32 {
        let e = self.height.extent;
        let (iw, ih) = (self.height.w, self.height.h);
        let px = ((mid[0] - e.origin_m[0]) / e.size_m[0] * iw as f32 - 0.5).round() as i64;
        let py = ((mid[1] - e.origin_m[1]) / e.size_m[1] * ih as f32 - 0.5).round() as i64;
        let (cx, cy) = (
            px.clamp(0, iw as i64 - 1) as u32,
            py.clamp(0, ih as i64 - 1) as u32,
        );
        let mh = self.height.get(cx, cy);
        let ms = self.height.slope_deg(cx, cy).to_radians();
        let mfl = self.flow.as_ref().map_or(0.0, |f| f.get(cx, cy));
        let farm_top = (self.tree_line - 600.0).min(1500.0);
        let above_sea = self.sea_level_m.is_none_or(|s| mh > s + 1.5);
        // Not on crests or ridges: farms keep to the lower, sheltered ground.
        let crest = self.hollow.get(cx, cy) < -4.0
            || self.ridge.as_ref().is_some_and(|r| r.get(cx, cy) > 0.0);
        f32::from(ms < FIELD_SLOPE - 0.02 && mh < farm_top && mfl < 0.45 && above_sea && !crest)
    }

    /// The canopy colour at a point: conifers near the tree line, broadleaf lower, in patches of
    /// species of different hue (yellower, bluer), with crowns and clumps of crowns in and out
    /// of shadow, the odd gap where a tree has fallen, darker on the shaded side and in
    /// gullies and lighter on crests. Also the share of those crowns that are conifers (0..1).
    fn canopy(&self, p: [f32; 2], above: f32, land: Land) -> ([f32; 3], f32) {
        use crate::noise::gradient as g;
        let seed = self.seed ^ 0xca70;
        let pal = &self.pal;
        let v = self.variation.min(1.5);
        let crown_m = self.crown_m.max(2.2 * self.mpp);
        let crowns = g(p[0] / crown_m, p[1] / crown_m, seed) * 0.5 + 0.5;
        let small = g(p[0] / (crown_m * 0.5), p[1] / (crown_m * 0.5), seed ^ 0x5) * 0.5 + 0.5;
        let clumps = g(p[0] / 60.0, p[1] / 60.0, seed ^ 0x1) * 0.5 + 0.5;
        let stands = g(p[0] / 400.0, p[1] / 400.0, seed ^ 0x2) * 0.5 + 0.5;
        let conifer = smoothstep(-800.0, -200.0, above).max(smoothstep(0.65, 0.8, stands) * 0.6);
        let mut base = mix3(pal.forest, pal.conifer, conifer);
        base = mix3(base, lin(DARK_CONIFER_SRGB), self.conifer);
        // Dark conifer turns the rest of the woods to spruce and fir as it turns their colour.
        let share = conifer + (1.0 - conifer) * self.conifer.clamp(0.0, 1.0);
        let species = 1.0 - 0.8 * self.conifer;
        // Species patches: a yellower broadleaf or regrowth, a bluer-green stand. Kept
        // subtle and gradual: from the air a wood is one mass that drifts in hue, not a
        // patchwork of light and dark blots.
        let yellow = smoothstep(-0.2, 0.6, g(p[0] / 170.0, p[1] / 170.0, seed ^ 0x3));
        let blue = smoothstep(-0.15, 0.65, g(p[0] / 300.0, p[1] / 300.0, seed ^ 0x4));
        base = mix3(
            base,
            [base[0] * 1.6, base[1] * 1.15, base[2] * 0.7],
            yellow * 0.35 * v.min(1.2) * species,
        );
        base = mix3(
            base,
            [base[0] * 0.7, base[1] * 0.95, base[2] * 1.5],
            blue * 0.3 * v.min(1.2) * species,
        );
        // Whole stands are lighter or darker than their neighbours.
        base = scale3(
            base,
            1.0 + 0.3 * g(p[0] / 260.0, p[1] / 260.0, seed ^ 0x7) * v.min(1.2),
        );
        // Crowns in each other's shadow, kept light: the renderer shades the canopy again,
        // and a stand already in a valley's shadow must still read green, not black.
        let shadow = (crowns * 0.55 + clumps * 0.45 - 0.3).clamp(0.0, 1.0);
        let mut c = mix3(base, pal.forest_dark, shadow * 0.4 * v);
        // Crown texture: bright rounded tops against dark gaps between them.
        let tex = crowns * 0.5 + small * 0.3 + clumps * 0.2 - 0.5;
        c = scale3(c, (1.0 + tex * (0.9 + 1.1 * self.pattern) * v).max(0.0));
        if self.pattern > 0.0 {
            // Sunlit crown tops are yellower and lighter, the gaps between them bluer.
            let top = smoothstep(0.55, 0.85, crowns * 0.7 + small * 0.3);
            let lit = [c[0] * 1.5, c[1] * 1.3, c[2] * 0.8];
            c = mix3(c, lit, top * 0.55 * self.pattern);
        }
        // Gaps: a fallen tree opens a patch of low, light regrowth.
        let gap = smoothstep(
            0.72,
            0.86,
            g(p[0] / 27.0, p[1] / 27.0, seed ^ 0x6) * 0.5 + 0.5,
        );
        c = mix3(c, scale3(pal.lush, 1.5), gap * 0.4 * v);
        // The shaded side and the gullies are darker, crests lighter.
        c = mix3(
            c,
            pal.forest_dark,
            (land.shaded * 0.3 + land.gully * 0.3).min(0.5) * v * (1.0 + 0.8 * self.pattern),
        );
        (
            scale3(c, 1.0 + (0.2 + 0.3 * self.pattern) * land.crest * v),
            share,
        )
    }

    /// Layered rock bands of irregular thickness (roughly 4 to 25 m), warped by slow noise so
    /// the beds are not level: -1..1. `slope` (radians) sets how many metres of height one
    /// cell spans: each set of bands fades out where a band would span under about three
    /// cells, as the viewport's bedding does per pixel. Sampled any coarser, a wall only a few
    /// cells wide picks band values at random and the renderer draws them down the wall as
    /// vertical streaks (a smeared, stretched texture).
    fn strata(&self, p: [f32; 2], hm: f32, slope: f32) -> f32 {
        use crate::noise::gradient as g;
        let seed = self.seed ^ 0x57a7;
        let step = slope.min(1.55).tan() * self.mpp;
        let seen = |period: f32| 1.0 - smoothstep(0.1, 0.3, step / period);
        let z = hm
            + g(p[0] / 230.0, p[1] / 230.0, seed) * 14.0
            + g(p[0] / 60.0, p[1] / 60.0, seed ^ 1) * 3.0;
        ((g(z / 22.0, 3.7, seed ^ 2) * 0.5 * seen(22.0)
            + g(z / 9.0, 9.1, seed ^ 3) * 0.3 * seen(9.0)
            + g(z / 4.0, 1.3, seed ^ 4) * 0.2 * seen(4.0))
            * 1.6)
            .clamp(-1.0, 1.0)
    }

    /// Bare rock at a point: beds of different tone and warmth, crags at several scales,
    /// dark water and varnish streaks down steep faces, lighter fresh rock on the steepest
    /// faces and darker weathered rock on the ledges, moss and lichen on the shaded, damp
    /// faces, pale ribs and dark gullies.
    #[allow(clippy::too_many_arguments)]
    fn rock_colour(
        &self,
        p: [f32; 2],
        hm: f32,
        slope: f32,
        grad: [f32; 2],
        hollow: f32,
        fl: f32,
        fall: &Fall,
    ) -> [f32; 3] {
        use crate::noise::gradient as g;
        let (pal, v) = (&self.pal, self.variation.min(1.5));
        let rk = &pal.rock;
        let seed = self.seed ^ 0x40c;
        let rib = smoothstep(2.0, 14.0, -hollow);
        let gully = smoothstep(2.0, 14.0, hollow).max(smoothstep(0.35, 0.8, fl));
        let mut c = mix3(mix3(rk.rock, rk.pale, rib * 0.45), rk.dark, gully * 0.65);
        let steep = smoothstep(0.5, 1.0, slope);
        // Beds: lighter and darker, warm and grey, of uneven thickness.
        let band = self.strata(p, hm, slope);
        let seen = (0.4 + 0.6 * steep) * self.bedding;
        let warm = [c[0] * 1.14, c[1] * 1.02, c[2] * 0.82];
        c = mix3(c, warm, smoothstep(0.05, 0.5, band) * 0.8 * v * seen);
        c = scale3(c, 1.0 + 0.3 * band * v * seen);
        // Crags and blotches at three scales.
        let crag = g(p[0] / 55.0, p[1] / 55.0, seed) * 0.5
            + g(p[0] / 17.0, p[1] / 17.0, seed ^ 1) * 0.3
            + g(p[0] / 5.5, p[1] / 5.5, seed ^ 2) * 0.2;
        c = scale3(c, 1.0 + 0.18 * crag * v);
        // Streaks run down the fall line: noise stretched along the gradient, soft and only a
        // few times longer than wide (longer, a slope reads as brushed: drawn lines down it).
        let streak = fall.noise(10.0, 30.0, self.seed ^ 0x57) * 0.5 + 0.5;
        c = scale3(c, 1.0 + (streak - 0.5) * 0.35 * v.min(1.0));
        // Water and varnish stains: darker runs down steep faces, soft-edged and a few cells
        // wide at any build size (thin runs drew dark lines at 4K and 8K).
        let run = fall.noise(8.0, 24.0, self.seed ^ 0x5a1) * 0.5 + 0.5;
        let stain = smoothstep(0.5, 0.85, run) * smoothstep(0.5, 1.0, slope);
        c = mix3(c, scale3(rk.dark, 0.85), stain * 0.5 * v);
        // Fresh pale rock where it is steepest, weathered dark rock on the ledges.
        let fresh = smoothstep(0.9, 1.3, slope);
        c = mix3(c, rk.pale, fresh * 0.2 * v.min(1.0));
        c = mix3(
            c,
            rk.dark,
            (1.0 - smoothstep(0.6, 1.0, slope)) * 0.2 * v.min(1.0),
        );
        // Moss and lichen gather on the shaded and the damp faces, not on fresh rock.
        if pal.moss > 0.0 {
            let shaded = smoothstep(0.0, 0.3, self.away(grad));
            let damp = (smoothstep(0.0, 12.0, hollow) * 0.6 + fl).min(1.0);
            let blot = g(p[0] / 24.0, p[1] / 24.0, seed ^ 0x3055) * 0.6
                + g(p[0] / 6.5, p[1] / 6.5, seed ^ 0x3056) * 0.4;
            let moss = smoothstep(0.15, 0.6, blot + 0.45 * shaded + 0.4 * damp - 0.15)
                * pal.moss
                * (1.0 - 0.7 * fresh);
            c = mix3(c, lin(MOSS_SRGB), moss * 0.55 * v.min(1.0));
        }
        self.bed_tint(c, p, slope, 0.8)
    }

    /// Scree and talus: a little lighter and greyer than the rock it falls from, lighter again
    /// at the feet of walls, and speckled.
    fn scree_colour(&self, p: [f32; 2], hollow: f32, fl: f32) -> [f32; 3] {
        let (rk, v) = (&self.pal.rock, self.variation.min(1.5));
        let rib = smoothstep(2.0, 14.0, -hollow);
        let gully = smoothstep(2.0, 14.0, hollow).max(smoothstep(0.35, 0.8, fl));
        let c = mix3(mix3(rk.scree, rk.pale, rib * 0.3), rk.dark, gully * 0.2);
        let l = lum3(c) * 1.1;
        let c = mix3(c, [l, l, l], 0.2);
        let foot = smoothstep(0.0, 10.0, hollow);
        let speck = crate::noise::gradient(p[0] / 4.5, p[1] / 4.5, self.seed ^ 0x5c1);
        // Scree mostly lies where it fell, so the beds still show through it, more faintly.
        let c = self.bed_tint(c, p, 0.0, 0.5);
        scale3(c, 1.0 + 0.1 * foot + 0.14 * speck * v)
    }

    /// A terrace field at a point `hm` metres high: young or grown rice, here and there
    /// ripening or fallow. The crop is read from noise along the height, so it stays the same
    /// along a tread (a contour) and changes from one tread to the next, drifting only slowly
    /// along the hillside. `riser` is how much steeper the ground is than the slope around
    /// (radians): risers are banks of darker rough grass and stone.
    fn terrace_colour(&self, p: [f32; 2], hm: f32, riser: f32) -> [f32; 3] {
        use crate::noise::gradient as g;
        let seed = self.seed ^ 0x7e7;
        let v = self.variation.min(1.5);
        let crop = g(hm / 11.0, p[0] / 700.0 + p[1] / 900.0, seed);
        let ripe = g(hm / 23.0 + 7.1, p[0] / 1100.0 - p[1] / 800.0, seed ^ 1);
        let mut c = mix3(
            lin([0.30, 0.42, 0.14]),
            lin([0.21, 0.33, 0.11]),
            smoothstep(-0.5, 0.5, crop),
        );
        c = mix3(c, lin([0.46, 0.43, 0.25]), smoothstep(0.3, 0.6, ripe) * 0.7);
        c = scale3(c, 1.0 + 0.08 * crop * v);
        mix3(
            c,
            lin([0.21, 0.26, 0.14]),
            smoothstep(0.05, 0.3, riser) * 0.75,
        )
    }

    /// Wetland ground. Inland it is rough grass by the lie of the land: pale straw on dry,
    /// convex and sunny ground, lush where water gathers. Beside the sea it falls into salt-
    /// marsh zones by height above the sea (see `marsh_zones`): mud, the greener low marsh
    /// (also fringing the creeks, which lie lower), the browner high marsh. Returns how much
    /// of the ground is tidal (0..1), which later damp and deposit tints leave alone.
    #[allow(clippy::too_many_arguments)]
    fn paint_marsh<B: Brush>(
        &self,
        p: [f32; 2],
        hm: f32,
        slope: f32,
        hollow: f32,
        shade: f32,
        wet: f32,
        dry: f32,
        b: &mut B,
    ) -> f32 {
        use crate::noise::gradient as g;
        let pal = &self.pal;
        let v1 = self.variation.min(1.0);
        let seed = self.seed ^ 0x3a5;
        let tone =
            g(p[0] / 180.0, p[1] / 180.0, seed) * 0.6 + g(p[0] / 45.0, p[1] / 45.0, seed ^ 1) * 0.4;
        let sunny = smoothstep(0.0, 0.25, -shade) * smoothstep(0.03, 0.15, slope);
        b.mix(GRASS, pal.patch, (dry * 0.55 + sunny * 0.2) * v1);
        b.mix(GRASS, pal.lush, smoothstep(0.4, 0.85, wet) * 0.45 * v1);
        b.shade(1.0 + 0.05 * tone * v1);
        let Some(sea) = self.sea_level_m else {
            return 0.0;
        };
        // Creeks and pans lie lower than the marsh around them, so low marsh fringes them.
        let z = hm - sea - 0.12 * hollow.clamp(0.0, 6.0)
            + 0.15 * g(p[0] / 300.0, p[1] / 300.0, seed ^ 2);
        let [mud, low, high] = marsh_zones(z);
        let tidal = mud + low + high;
        if tidal <= 0.0 {
            return 0.0;
        }
        // High marsh drifts between olive and a greyer, purplish brown (sea purslane, sea
        // lavender) in broad sweeps; low marsh is a darker green.
        let purple = smoothstep(-0.3, 0.5, g(p[0] / 260.0, p[1] / 260.0, seed ^ 3));
        let high_c = mix3(
            lin([0.45, 0.42, 0.29]),
            lin([0.40, 0.35, 0.31]),
            purple * 0.6 * v1,
        );
        let low_c = lin([0.30, 0.36, 0.20]);
        let shade = 1.0 + 0.06 * tone * v1;
        b.mix(GRASS, scale3(high_c, shade), high);
        b.mix(GRASS, scale3(low_c, shade), low);
        b.mix(
            SOIL,
            scale3(lin([0.40, 0.37, 0.31]), 1.0 + 0.04 * tone * v1),
            mud,
        );
        if self.pattern > 0.0 {
            let k = self.pattern;
            // Mottle at several scales over the vegetated marsh, and pans: shallow, dark
            // pools standing in hollows of the high marsh. Mud is silvery and darker towards
            // the water.
            let mott = g(p[0] / 9.0, p[1] / 9.0, seed ^ 5) * 0.4
                + g(p[0] / 26.0, p[1] / 26.0, seed ^ 6) * 0.35
                + g(p[0] / 75.0, p[1] / 75.0, seed ^ 7) * 0.25;
            b.shade(1.0 + 0.3 * k * mott * (high + low).min(1.0));
            let (f1, _) = crate::noise::cells(p[0] / 130.0, p[1] / 130.0, seed ^ 8, 0.9);
            let (id, _) = crate::noise::cell_id(p[0] / 130.0, p[1] / 130.0, seed ^ 8, 0.9);
            let pan = (1.0 - smoothstep(0.14, 0.34, f1))
                * smoothstep(0.45, 0.7, id)
                * (high + 0.5 * low).min(1.0);
            b.mix(SOIL, lin([0.19, 0.20, 0.17]), pan * 0.85 * k);
            let wetness = 1.0 - smoothstep(-0.4, MUD_TOP_M, z);
            b.mix(SOIL, lin([0.26, 0.25, 0.22]), mud * wetness * 0.7 * k);
            b.shade(1.0 + 0.12 * k * mott * mud);
        }
        tidal
    }

    /// Tundra ground on permafrost, laid by how wet it is rather than by noise. Low ground and
    /// drained lake basins (the flow mask) are wet sedge meadow, dark olive-brown, with
    /// low-centred ice-wedge polygons whose centres hold water; the drier swells are tussock
    /// and dwarf shrub, tan to russet, cut by the polygons' troughs, with pale lichen on the
    /// driest rises. Thaw banks above a lake are dark slumped peat, and right along the water
    /// a thin fringe of green sedge and moss.
    #[allow(clippy::too_many_arguments)]
    fn paint_tundra<B: Brush>(
        &self,
        p: [f32; 2],
        x: u32,
        y: u32,
        slope: f32,
        hollow: f32,
        fl: f32,
        b: &mut B,
    ) {
        use crate::noise::gradient as g;
        let v1 = self.variation.min(1.0);
        let seed = self.seed ^ 0x7d4a;
        let low = self.tundra_low.as_ref().map_or(0.0, |f| f.get(x, y));
        // Wetness: low ground holds the meltwater, and a broad drift only nudges the line.
        let drift = g(p[0] / 900.0, p[1] / 900.0, seed) * 0.6
            + g(p[0] / 260.0, p[1] / 260.0, seed ^ 1) * 0.4;
        let near = self.tundra_wet.as_ref().map_or(0.0, |f| f.get(x, y));
        let wet = smoothstep(-0.2, 0.25, low + 0.2 * drift).max(fl).max(near);
        let dry = 1.0 - wet;
        let sedge = lin([0.25, 0.25, 0.17]);
        let tussock = lin([0.40, 0.35, 0.26]);
        let shrub = lin([0.42, 0.33, 0.26]);
        let lichen = lin([0.57, 0.55, 0.47]);
        let pond = lin([0.11, 0.12, 0.11]);
        b.mix(GRASS, tussock, 0.8);
        // Dwarf shrub (russet in late summer) in patches over the middle ground; lichen on the
        // highest, driest rises.
        let patch = g(p[0] / 140.0, p[1] / 140.0, seed ^ 2) * 0.6
            + g(p[0] / 45.0, p[1] / 45.0, seed ^ 3) * 0.4;
        b.mix(GRASS, shrub, smoothstep(0.0, 0.5, patch) * dry * 0.55 * v1);
        let rise = smoothstep(0.2, 0.6, -low - 0.2 * drift) * dry;
        b.mix(
            GRASS,
            lichen,
            rise * (0.25 + 0.3 * smoothstep(-0.2, 0.4, -patch)) * v1,
        );
        b.mix(GRASS, sedge, wet * 0.85);
        // Ice-wedge polygons, about 20 m across: troughs along the cell edges, each polygon a
        // little different in tone. Wet polygons are low-centred, their middles ponded.
        let (f1, f2) = crate::noise::cells(p[0] / POLYGON_M, p[1] / POLYGON_M, seed ^ 4, 0.8);
        let (id, _) = crate::noise::cell_id(p[0] / POLYGON_M, p[1] / POLYGON_M, seed ^ 4, 0.8);
        let trough = 1.0 - smoothstep(0.02, 0.2, f2 - f1);
        let centre = 1.0 - smoothstep(0.1, 0.42, f1);
        // Only the wettest ground ponds, and not every polygon of it.
        let ponded = centre * smoothstep(0.5, 0.95, wet) * smoothstep(0.35, 0.75, id);
        b.mix(GRASS, pond, ponded * 0.75 * v1);
        b.mix(GRASS, scale3(sedge, 0.7), trough * (0.4 + 0.3 * dry) * v1);
        b.shade(1.0 + (id - 0.5) * 0.3 * v1);
        // A pale, shallow shelf of silt where the plain first drops into a lake.
        let shelf =
            smoothstep(0.8, 1.6, low) * (1.0 - smoothstep(TUNDRA_LAKE_M - 0.6, TUNDRA_LAKE_M, low));
        b.mix(SOIL, lin([0.50, 0.48, 0.38]), shelf * 0.85);
        // Banks: dark peat where the plain breaks down to a lake, a green fringe at its foot.
        let bank = smoothstep(0.25, 0.6, slope);
        b.mix(SOIL, lin([0.24, 0.20, 0.15]), bank * 0.8);
        // Only below a thaw bank: a drained basin's floor is a hollow too, but sedge and ponds.
        let fringe = smoothstep(1.0, 2.5, hollow) * (1.0 - bank) * (1.0 - fl);
        b.mix(GRASS, lin([0.29, 0.33, 0.20]), fringe * 0.6 * v1);
    }

    /// A salt pan, `s` of the ground under it (the pan mask) and `inner` how far into the pan
    /// (0 at its edge, 1 well inside). Groundwater seeps in from the fans, so the edge is damp
    /// mud and brown, rough crust and the middle the driest, whitest salt: a gradient set by
    /// the pan's own shape, not by noise. The crust is cracked into polygons a few tens of
    /// metres across whose pressure ridges show as faint lines, rougher and browner near the
    /// edge.
    fn paint_salt<B: Brush>(&self, p: [f32; 2], inner: f32, s: f32, b: &mut B) {
        let v1 = self.variation.min(1.0);
        let seed = self.seed ^ 0x5a17;
        let (_, white) = self.pan_cover;
        let mud = lin([0.45, 0.39, 0.32]);
        let crust = lin([0.80, 0.77, 0.71]);
        let dry = smoothstep(0.0, 1.0, inner);
        let base = mix3(
            mix3(mud, crust, smoothstep(0.0, 0.35, dry)),
            white,
            smoothstep(0.3, 0.9, dry),
        );
        let (f1, f2) =
            crate::noise::cells(p[0] / SALT_POLYGON_M, p[1] / SALT_POLYGON_M, seed, 0.85);
        let ridge = 1.0 - smoothstep(0.02, 0.14, f2 - f1);
        let (id, _) =
            crate::noise::cell_id(p[0] / SALT_POLYGON_M, p[1] / SALT_POLYGON_M, seed, 0.85);
        let rough = 1.0 - 0.35 * dry;
        // A second, finer set of crust polygons inside the first.
        let (g1, g2) = crate::noise::cells(
            p[0] / (SALT_POLYGON_M * 0.38),
            p[1] / (SALT_POLYGON_M * 0.38),
            seed ^ 9,
            0.85,
        );
        let fine = 1.0 - smoothstep(0.03, 0.2, g2 - g1);
        let tone =
            1.0 - ridge * 0.34 * rough * v1 + (id - 0.5) * 0.14 * rough * v1 - fine * 0.1 * v1;
        // Faint damp seams where seep water from the fans runs across the margin: the zero
        // line of a slow noise, meandering, fading out towards the dry middle.
        let seam = 1.0
            - smoothstep(
                0.0,
                0.03,
                crate::noise::gradient(p[0] / 600.0, p[1] / 600.0, seed ^ 0x21).abs(),
            );
        let seep = seam * (1.0 - smoothstep(0.05, 0.8, dry));
        let base = mix3(base, scale3(mud, 0.8), seep * 0.6 * v1);
        b.mix(SOIL, scale3(base, tone), s);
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
        // The fall line, for patterns drawn down it.
        let fall = Fall::new(p, self.fall_dir(x, y));
        let n1 = (crate::noise::gradient(p[0] * 0.004, p[1] * 0.004, seed) * 0.6
            + crate::noise::gradient(p[0] * 0.02, p[1] * 0.02, seed ^ 0x9e37) * 0.4)
            * 0.5
            + 0.5;
        let fine = crate::noise::gradient(p[0] * 0.08, p[1] * 0.08, seed ^ 0x1234) * 0.5 + 0.5;
        let dep = self.deposit.map(|m| m.get(x, y)).unwrap_or(0.0);
        let wr = self.wear.map(|m| m.get(x, y)).unwrap_or(0.0);
        let fl = self.flow.as_ref().map(|m| m.get(x, y)).unwrap_or(0.0);
        let v1 = variation.min(1.0);
        // About sin(slope) on a face turned away from the midday sun, negative on one turned
        // to it.
        let shade = self.away(grad) / (1.0 + grad[0] * grad[0] + grad[1] * grad[1]).sqrt();
        // Plants grow on: woods, moor, marsh and meadow. Their edges follow the lie of the
        // land; bare-ground biomes (desert, ice, tundra, regolith) keep their own.
        let planted = pal.forest_cover > 0.0 || pal.heath || pal.marsh;
        // Height above the tree line. On planted ground the line climbs on the sunny side and
        // drops on the shaded side, with only a little noise; elsewhere a ragged edge.
        let above = if planted {
            hm - (self.tree_line + tree_line_shift(shade) + (n1 - 0.5) * 70.0 * variation)
        } else {
            hm - (self.tree_line + (n1 - 0.5) * 160.0 * variation)
        };
        let lower = self.lower.as_ref().map_or(0.5, |f| f.get(x, y));
        let around = self.wall.get(x, y);
        // The slope that decides between plants, scree and rock on planted ground: the
        // cell's own slope steadied by the slope over `LEDGE_M` around it, so a few metres of
        // fine relief do not fleck a hillside with grass and scree.
        let lie = if planted {
            0.6 * slope + 0.4 * around
        } else {
            slope
        };

        // Ground: patches of a second cover, drier crests, meadow then stony soil above the
        // tree line, lusher in hollows and along water.
        let pn = (crate::noise::gradient(p[0] / 320.0, p[1] / 320.0, seed ^ 0x7a) * 0.65
            + crate::noise::gradient(p[0] / 90.0, p[1] / 90.0, seed ^ 0x7b) * 0.35)
            * 0.5
            + 0.5;
        let cut = 1.0 - pal.patch_share;
        // Where it is wet (along water, in hollows, low in the valleys, on the shaded side)
        // the ground is lush and where it is dry (exposed crests, high ground) it turns to the
        // second cover; the change is gradual, never an edge. A broad drift only nudges it.
        let river = self.near_water.as_ref().map_or(0.0, |f| f.get(x, y));
        let drift = crate::noise::gradient(p[0] / 1300.0, p[1] / 1300.0, seed ^ 0x7c);
        let wet = ground_wetness(river, hollow, lower, shade, drift);
        let dry = smoothstep(2.0, 12.0, -hollow) * (1.0 - wet);
        // Only land that grows woods gets this treatment; marsh, moor and shore keep their own.
        let wooded = pal.forest_cover >= 0.3;
        // How much of the ground is salt marsh and tidal mud (wetland by the sea).
        let mut tidal = 0.0;
        if wooded {
            // The second cover keeps to the dry ground; noise only breaks it up a little.
            b.mix(
                GRASS,
                pal.patch,
                (smoothstep(cut - 0.35, cut + 0.35, pn) * 0.12 + dry * 0.45).min(0.7) * v1,
            );
            b.mix(GRASS, pal.lush, smoothstep(0.45, 1.0, wet) * 0.4 * v1);
        } else if pal.marsh {
            tidal = self.paint_marsh(p, hm, slope, hollow, shade, wet, dry, b);
        } else if pal.tundra {
            self.paint_tundra(p, x, y, slope, hollow, fl, b);
        } else if pal.heath {
            // Moor: heather on the drier, higher and convex ground, bracken on the
            // well-drained lower and middle slopes facing the sun, greener rough grass in the
            // damp hollows, along the becks and in flushes down the slope. Each blends into
            // the next over tens of metres.
            use crate::noise::gradient as g;
            let n = g(p[0] / 420.0, p[1] / 420.0, seed ^ 0x6e1) * 0.5
                + g(p[0] / 130.0, p[1] / 130.0, seed ^ 0x6e2) * 0.3
                + g(p[0] / 40.0, p[1] / 40.0, seed ^ 0x6e3) * 0.2;
            let heather = smoothstep(
                -0.35,
                0.45,
                n + 0.45 * dry + 0.35 * (0.5 - lower) - 0.5 * wet,
            );
            b.mix(GRASS, pal.upland, heather * 0.75 * v1);
            let sunny = smoothstep(-0.1, 0.25, -self.away(grad));
            let drained = smoothstep(0.1, 0.3, slope) * (1.0 - smoothstep(0.55, 0.8, slope));
            let bn = g(p[0] / 220.0, p[1] / 220.0, seed ^ 0x6e4) * 0.6
                + g(p[0] / 60.0, p[1] / 60.0, seed ^ 0x6e5) * 0.4;
            let bracken = smoothstep(
                0.0,
                0.8,
                drained * (0.5 + 0.5 * sunny) * (0.4 + 0.6 * lower) + 0.35 * bn - 0.1,
            );
            b.mix(GRASS, pal.patch, bracken * 0.65 * v1);
            let flush = smoothstep(0.55, 0.8, fall.noise(18.0, 140.0, seed ^ 0x6e6) * 0.5 + 0.5)
                * smoothstep(0.08, 0.25, slope)
                * (0.3 + 0.7 * smoothstep(0.0, 8.0, hollow));
            b.mix(
                GRASS,
                pal.lush,
                (smoothstep(0.3, 1.0, wet) * 0.5 + flush * 0.35) * v1,
            );
            let mott = g(p[0] / 30.0, p[1] / 30.0, seed ^ 0x6e7) * 0.6
                + g(p[0] / 9.0, p[1] / 9.0, seed ^ 0x6e8) * 0.4;
            b.shade(1.0 + 0.08 * mott * v1);
        } else {
            b.mix(
                GRASS,
                pal.patch,
                smoothstep(cut - 0.08, cut + 0.08, pn) * 0.8 * v1,
            );
        }
        if wooded {
            // Vegetated ground is muted: olive and ochre rather than lawn green, with tone
            // changing at every scale (patches of tens of metres, mottle of a few).
            let grey = lum3(pal.ground);
            let olive = mix3([grey, grey, grey], pal.patch, 0.45);
            b.mix(GRASS, olive, 0.4);
            // Dry, yellowish straw on sunny (sun-facing) convex ground; the hollows keep
            // their lush colour.
            let sunny = smoothstep(0.0, 0.2, -self.away(grad))
                * (0.4 + 0.6 * smoothstep(0.0, 8.0, -hollow))
                * (1.0 - smoothstep(0.35, 0.6, slope));
            let straw = mix3(pal.patch, lin([0.60, 0.54, 0.32]), 0.45);
            b.mix(GRASS, straw, sunny * 0.45 * v1);
            // Wet ground (along water, in hollows and valley bottoms, on the shaded side) is
            // lusher; a broad, faint drift between straw-olive and green keeps a hillside
            // from being one flat colour without laying blots over the landform.
            b.mix(GRASS, pal.lush, smoothstep(0.4, 0.85, wet) * 0.3 * v1);
            let hue = crate::noise::gradient(p[0] / 520.0, p[1] / 520.0, seed ^ 0x90) * 0.6
                + crate::noise::gradient(p[0] / 150.0, p[1] / 150.0, seed ^ 0x91) * 0.4;
            b.mix(
                GRASS,
                straw,
                smoothstep(-0.1, 0.6, hue) * 0.18 * v1 * (1.0 - wet),
            );
            b.mix(GRASS, pal.lush, smoothstep(0.05, 0.45, -hue) * 0.18 * v1);
            // Tone changes a little from place to place and is mottled at the scale of tufts.
            let tone = crate::noise::gradient(p[0] / 230.0, p[1] / 230.0, seed ^ 0x7f) * 0.6
                + crate::noise::gradient(p[0] / 75.0, p[1] / 75.0, seed ^ 0x80) * 0.4;
            b.shade(1.0 + 0.08 * tone * v1);
            let mott = crate::noise::gradient(p[0] / 40.0, p[1] / 40.0, seed ^ 0x7d) * 0.5
                + crate::noise::gradient(p[0] / 11.0, p[1] / 11.0, seed ^ 0x7e) * 0.5;
            b.shade(1.0 + 0.06 * mott * v1);
        }
        if pal.arid {
            // Desert ground drifts between darker, browner stony pavement and paler sand at
            // several scales, flecked with gravel.
            let drift = crate::noise::gradient(p[0] / 600.0, p[1] / 600.0, seed ^ 0xa1) * 0.5
                + crate::noise::gradient(p[0] / 160.0, p[1] / 160.0, seed ^ 0xa2) * 0.35
                + crate::noise::gradient(p[0] / 35.0, p[1] / 35.0, seed ^ 0xa3) * 0.15;
            b.mix(GRASS, pal.bare, smoothstep(0.0, 0.4, drift) * 0.55 * v1);
            b.mix(
                GRASS,
                lin([0.86, 0.72, 0.52]),
                smoothstep(0.0, 0.4, -drift) * 0.4 * v1,
            );
            let fleck = crate::noise::gradient(p[0] / 5.0, p[1] / 5.0, seed ^ 0xa4);
            b.shade(1.0 + 0.1 * fleck * v1);
        }
        b.mix(SOIL, pal.upland, smoothstep(3.0, 15.0, -hollow) * 0.35);
        b.mix(GRASS, pal.upland, smoothstep(-60.0, 250.0, above));
        // Stony soil takes over higher up: sooner on exposed, convex ground the wind strips
        // and later in the hollows where snow lies and soil gathers.
        let stony_at = if planted {
            above + 140.0 * smoothstep(2.0, 14.0, -hollow) - 140.0 * smoothstep(2.0, 14.0, hollow)
                + (n1 - 0.5) * 100.0 * variation
        } else {
            above + (n1 - 0.5) * 300.0 * variation
        };
        let stony_at = stony_at / self.rock_zone;
        let stony = smoothstep(350.0, 900.0, stony_at);
        b.mix(SOIL, pal.bare, stony);
        if planted {
            // Well above the tree line the soil is thin and the wind strips the open ground to
            // bare rock pavement, weathered grey and dark by lichen and algae; turf and scrub
            // keep to the hollows and joints.
            let pavement =
                smoothstep(250.0, 700.0, stony_at) * (1.0 - smoothstep(0.0, 5.0, hollow));
            if pavement > 0.0 {
                let rock = self.rock_colour(p, hm, slope, grad, hollow, fl, &fall);
                let l = lum3(rock) * 0.8;
                let weathered = mix3(mix3(rock, pal.rock.dark, 0.4), [l, l, l], 0.6);
                b.mix(ROCK, weathered, pavement * 0.75);
            }
        }
        // Meadow above the tree line is not one colour. On planted ground the lie of the land
        // decides: lush turf where snow lies late and water gathers (hollows, the shaded side,
        // along streams), thin, dry turf on sunny and convex ground, with only faint noise
        // inside each. Elsewhere drier and lusher patches at several scales.
        let grassy = smoothstep(-60.0, 250.0, above) * (1.0 - stony);
        if grassy > 0.0 {
            let blot = crate::noise::gradient(p[0] / 130.0, p[1] / 130.0, seed ^ 0x8a) * 0.6
                + crate::noise::gradient(p[0] / 37.0, p[1] / 37.0, seed ^ 0x8b) * 0.4;
            let dry_turf = mix3(pal.upland, lin([0.34, 0.30, 0.22]), 0.5);
            let (dry, lush) = if planted {
                meadow_cover(wet, shade, hollow, blot)
            } else {
                (
                    smoothstep(0.0, 0.4, blot) * 0.65,
                    smoothstep(0.1, 0.45, -blot) * 0.45,
                )
            };
            // Lush turf keeps to gentle hollows; down a steep gully it is broken by stones.
            let lush = if planted {
                lush * (1.0 - 0.7 * smoothstep(0.3, 0.55, lie))
            } else {
                lush
            };
            b.mix(GRASS, dry_turf, grassy * dry * v1);
            b.mix(GRASS, pal.lush, grassy * lush * v1);
            let mott = crate::noise::gradient(p[0] / 11.0, p[1] / 11.0, seed ^ 0x8c);
            let amp = if planted { 0.06 } else { 0.14 };
            b.shade(1.0 + grassy * amp * (blot * 0.6 + mott * 0.4) * v1);
            if planted {
                // Turf on steeper ground above the tree line is broken by stones, more so the
                // steeper it is, so meadow grades into scree instead of ending in green
                // patches against grey.
                b.mix(
                    SCREE,
                    self.scree_colour(p, hollow, fl),
                    grassy * smoothstep(0.22, 0.5, lie) * 0.5,
                );
            }
        }
        let flat = 1.0 - smoothstep(0.25, 0.5, slope);
        let damp = (smoothstep(0.2, 0.55, fl) + smoothstep(3.0, 15.0, hollow) * 0.5).min(1.0);
        b.mix(GRASS, pal.lush, damp * flat * 0.7 * (1.0 - tidal));
        // Deposits are soil: keep them in the ground colour.
        b.mix(GRASS, pal.ground, dep * 0.5 * (1.0 - tidal));

        // Fields: irregular parcels with wobbling hedgerows on low, gentle, dry ground.
        let mut farmed = 0.0;
        if pal.fields && self.fields {
            let parcel = self.parcel(p);
            // Banks steeper than about 8° stay wild.
            // The tide's reach stays salt marsh and mud.
            farmed = parcel.farmed
                * (1.0 - smoothstep(FIELD_SLOPE - 0.02, FIELD_SLOPE + 0.02, slope))
                * (1.0 - tidal);
            if farmed > 0.0 {
                let reach = self.mpp.max(4.0);
                // Hedges wander a few metres either side of the parcel's side.
                let wobble = 5.0 * crate::noise::gradient(p[0] / 38.0, p[1] / 38.0, seed ^ 0x4d);
                let hedge_edge = (parcel.hedge_edge + wobble).max(0.0);
                // Hedges are not whole: gaps and thin stretches, some bare sides.
                let whole = 0.3
                    + 0.7
                        * smoothstep(
                            -0.15,
                            0.3,
                            crate::noise::gradient(p[0] / 110.0, p[1] / 110.0, seed ^ 0x4c),
                        );
                let hedge = (1.0 - smoothstep(0.4 * self.mpp, 1.1 * self.mpp, hedge_edge)) * whole;
                // Small woods among fields are seen from above as sunlit crowns, a little
                // lighter than a forest's mass, so they sit in the patchwork instead of
                // reading as holes.
                let (canopy, conifer) = self.canopy(p, above, FLAT_LAND);
                let wood = |amount: f32| mix3(canopy, lin(CROPS[1].0), amount);
                // How much of the parcel is woods (a wood parcel, or its copse).
                let trees;
                let crop = match parcel.crop {
                    None => {
                        // The crowns (not the colour) thin out towards the parcel's sides
                        // along a ragged line, so the viewport draws a wood's edge as single
                        // trees and bays, not the ruler-straight side of the parcel.
                        let ragged = parcel.edge
                            + 24.0 * crate::noise::gradient(p[0] / 70.0, p[1] / 70.0, seed ^ 0x4f)
                            + 9.0 * crate::noise::gradient(p[0] / 23.0, p[1] / 23.0, seed ^ 0x50);
                        trees = 0.25 + 0.75 * smoothstep(4.0, 28.0, ragged);
                        wood(WOODLAND_LIFT)
                    }
                    Some(n) => {
                        // Inside the parcel: crop rows on arable, mottling on grass.
                        let arable = matches!(n, 3..=6);
                        let across = p[0] * -parcel.rows[1] + p[1] * parcel.rows[0];
                        let gap = parcel.row_gap.max(2.5 * reach);
                        let rows = (across / gap * std::f32::consts::TAU).cos();
                        let mottle = crate::noise::gradient(p[0] / 26.0, p[1] / 26.0, seed ^ 0x3c)
                            * 0.6
                            + crate::noise::gradient(p[0] / 9.0, p[1] / 9.0, seed ^ 0x3d) * 0.4;
                        let amp = if n == 2 { 0.14 } else { 0.07 };
                        let wave = if arable {
                            0.6 * rows + 0.4 * mottle
                        } else {
                            mottle
                        };
                        // With the fine pattern on, tone also drifts across a parcel in
                        // swathes tens of metres wide (mowing, grazing, drainage).
                        let swathe = self.pattern
                            * (crate::noise::gradient(p[0] / 85.0, p[1] / 85.0, seed ^ 0x3f) * 0.8
                                + crate::noise::gradient(p[0] / 40.0, p[1] / 40.0, seed ^ 0x40)
                                    * 0.5);
                        let amp = amp * (1.0 + 2.0 * self.pattern);
                        let crop = scale3(
                            parcel.colour,
                            1.0 + amp * (wave + swathe) * self.variation.min(1.5),
                        );
                        // A copse standing in some parcels, a few tens of metres across.
                        let blob = crate::noise::gradient(p[0] / 95.0, p[1] / 95.0, seed ^ 0x3e);
                        let copse = if parcel.copse {
                            smoothstep(0.3, 0.42, blob)
                        } else {
                            0.0
                        };
                        // Crowns only where the copse's colour mostly shows: its soft rim is
                        // crop in the colour already, and thinned crowns there would be drawn
                        // with grass between them, a pale ring round the copse.
                        trees = smoothstep(0.36, 0.44, copse);
                        mix3(crop, wood(0.35), copse)
                    }
                };
                b.mix_trees(GRASS, crop, farmed, trees, conifer, true);
                b.mix(GRASS, pal.forest_dark, hedge * farmed * 0.4);
                // A few lanes: a pale track between hedges.
                let lane = 1.0 - smoothstep(0.5 * reach, 1.4 * reach, parcel.lane_edge + wobble);
                b.mix(SOIL, lin([0.47, 0.42, 0.32]), lane * farmed * 0.8);
                // Hedgerow trees: crowns dotted along the hedges, a few pixels across.
                let dots = (3.0 * reach).max(16.0);
                let thin =
                    crate::noise::gradient(p[0] / dots, p[1] / dots, seed ^ 0x4e) * 0.5 + 0.5;
                let line = 1.0 - smoothstep(0.8 * reach, 2.4 * reach, hedge_edge);
                let tree = line * whole * smoothstep(0.5, 0.7, thin) * farmed;
                if tree > 0.0 && parcel.crop.is_some() {
                    b.mix_trees(
                        GRASS,
                        mix3(pal.forest, pal.forest_dark, 0.35),
                        tree,
                        1.0,
                        0.0,
                        false,
                    );
                }
            }
        }

        // Farmed terraces on stepped hillsides (where the biome farms): every tread is a flat
        // field along the contour, its crop changing from one tread to the next and only
        // slowly along it, so the pattern follows the steps; risers are banks of grass and
        // stone, not scree. Steep gullies stay wild.
        let terraced = if pal.fields && self.fields {
            terraced(around, self.steps.get(x, y))
                * (1.0 - farmed.max(tidal))
                * (1.0 - smoothstep(4.0, 14.0, hollow))
                * (1.0 - smoothstep(-100.0, 0.0, above))
        } else {
            0.0
        };
        if terraced > 0.0 {
            b.mix(GRASS, self.terrace_colour(p, hm, slope - around), terraced);
        }

        // Forest below the tree line, on slopes that are not too steep. Hollows, valley sides
        // and damp ground are favoured; dry crests less so.
        let cover = pal.forest_cover * self.forest;
        // How much of the ground here is under woods (0..1), for the scree and rock below.
        let mut wood = 0.0;
        if cover > 0.0 {
            use crate::noise::gradient as g;
            // Landform first: woods follow the streams, fill the gullies, the valley floors
            // and lower slopes and the steep, shaded valley sides, and leave the exposed
            // crests and high ground open. How much of that suitable ground is wooded is the
            // cover: sparse cover keeps only the best of it (the stream sides and gully
            // floors), dense cover spreads out from there.
            // The water and the lower ground are read a little off to one side, by a warp of
            // a few tens of metres, so a wood's edge wanders in bays and tongues instead of
            // running parallel to the stream or a contour.
            let wp = [
                p[0] + 30.0 * g(p[0] / 140.0, p[1] / 140.0, seed ^ 0xf7),
                p[1] + 30.0 * g(p[0] / 140.0 + 5.2, p[1] / 140.0 + 1.3, seed ^ 0xf8),
            ];
            // Along some stretches the woods fill a broad floodplain, along others they are a
            // thin line of trees on the bank.
            let broad = smoothstep(
                0.35,
                0.75,
                g(p[0] / 900.0, p[1] / 900.0, seed ^ 0xfb) * 0.5 + 0.5,
            );
            let river = self
                .near_water
                .as_ref()
                .map_or(0.0, |f| f.sample_world(wp[0], wp[1]))
                .max(
                    broad
                        * self
                            .floodplain
                            .as_ref()
                            .map_or(0.0, |f| f.sample_world(wp[0], wp[1])),
                );
            let lower = self
                .lower
                .as_ref()
                .map_or(0.5, |f| f.sample_world(wp[0], wp[1]));
            let gully = smoothstep(-1.0, 14.0, hollow);
            let steep = smoothstep(0.12, 0.45, slope);
            let shaded = smoothstep(0.0, 0.25, self.away(grad)) * smoothstep(0.05, 0.25, slope);
            let crest = smoothstep(2.0, 12.0, -hollow) * (1.0 - steep);
            // The wooded belt along a stream widens and narrows along its course.
            let belt = 0.55 + 0.9 * (g(p[0] / 320.0, p[1] / 320.0, seed ^ 0xf6) * 0.5 + 0.5);
            // Only on hillsides: across a flat plain faint flow spreads everywhere and is no
            // sign of a hollow.
            let drainage = self
                .drainage
                .as_ref()
                .map_or(0.0, |f| f.sample_world(wp[0], wp[1]))
                * smoothstep(0.02, 0.08, around);
            let suited = 0.5 * river * belt
                + 0.4 * drainage
                + 0.22 * gully
                + 0.26 * (lower - 0.5)
                + 0.24 * steep * (0.4 + 0.6 * lower)
                + 0.12 * shaded
                - 0.3 * crest * (1.0 - cover.min(1.0))
                + 0.06 * damp
                - 0.05;
            // Stands: broad tracts and single woods, kept faint so the landform decides where
            // woods stand and noise only shifts their edges.
            let stands = 0.08 * g(p[0] / 1100.0, p[1] / 1100.0, seed ^ 0xf0)
                + 0.04 * g(p[0] / 260.0, p[1] / 260.0, seed ^ 0xf1)
                + 0.025 * g(p[0] / 75.0, p[1] / 75.0, seed ^ 0xf4);
            let density = 0.31 + suited + stands;
            let cut = 1.0 - cover.min(1.0);
            // How suited the ground here is to woods, 0..1, changing gradually.
            let present = if cover >= 1.0 {
                1.0
            } else {
                smoothstep(cut - 0.3, cut + 0.2, density)
            };
            // On the moor the few trees keep to shelter: the stream sides and gully floors,
            // most of them low in the glen, not the open hillsides.
            let sparse = if pal.heath {
                1.0 - smoothstep(0.1, 0.4, cover)
            } else {
                0.0
            };
            let shelter = smoothstep(0.3, 0.7, river.max(smoothstep(3.0, 12.0, hollow)))
                * (0.3 + 0.7 * lower);
            let crown_m = (16.0f32).max(3.0 * self.mpp);
            let crown = g(p[0] / crown_m, p[1] / crown_m, seed ^ 0xf2) * 0.65
                + g(
                    p[0] / (crown_m * 0.45),
                    p[1] / (crown_m * 0.45),
                    seed ^ 0xf3,
                ) * 0.35;
            let open = 0.5 + 0.5 * smoothstep(0.1, 0.4, cover);
            // A wood ends at an edge a tree or two wide, not in a scatter of single crowns: a
            // few metres a pixel, scattered crowns read as dithered noise. The crown noise
            // only frays the edge line. Sparse cover is open woodland: a thinner canopy.
            let woods = wood_edge(present, crown) * open;
            // The few trees of a moor are single trees and clumps scattered through the
            // shelter (where the crown noise clears a bar that falls as the shelter grows),
            // not woods with edges.
            let trees = if sparse > 0.0 {
                let scattered = present * open * (1.0 - sparse + sparse * shelter);
                let bar = 1.0 - scattered * 1.1;
                let crown01 = smoothstep(0.25, 0.75, crown * 0.5 + 0.5);
                woods * (1.0 - sparse) + smoothstep(bar - 0.1, bar + 0.1, crown01) * sparse
            } else {
                woods
            };
            // The woods end at the tree line within a few tens of metres of height, reaching
            // a little higher up the ribs and stopping lower in the gullies, where avalanches
            // and cold air keep trees out.
            let below = 1.0 - smoothstep(-90.0, 0.0, above + 5.0 * hollow.clamp(-12.0, 12.0));
            let gentle = 1.0 - smoothstep(pal.forest_slope - 0.06, pal.forest_slope + 0.08, lie);
            let channel = smoothstep(0.6, 0.9, fl);
            let f =
                trees * below * gentle * (1.0 - farmed.max(terraced).max(tidal)) * (1.0 - channel);
            wood = f;
            if f > 0.0 {
                let land = Land {
                    shaded,
                    crest: smoothstep(2.0, 12.0, -hollow),
                    gully: smoothstep(2.0, 12.0, hollow),
                };
                let (canopy, conifer) = self.canopy(p, above, land);
                b.mix_trees(GRASS, canopy, f, 1.0, conifer, false);
            }
        }

        // Dense rainforest on steep ground is not unbroken: landslide scars of bare brown earth
        // run down the fall line and crags of rock stand through the canopy.
        if pal.forest_cover >= 0.9 && !self.clings {
            let steep = smoothstep(0.45, 0.8, slope);
            if steep > 0.0 {
                let s_n = fall.noise(30.0, 120.0, seed ^ 0x5ca) * 0.5 + 0.5;
                let scar = smoothstep(0.62, 0.76, s_n) * steep;
                let earth = mix3(pal.bare, pal.rock.rock, 0.3);
                // With the fine pattern on, the scars are small, dark, wet earth.
                let earth = mix3(earth, lin([0.2, 0.15, 0.11]), 0.6 * self.pattern);
                let tone =
                    1.0 + 0.25 * crate::noise::gradient(p[0] / 9.0, p[1] / 9.0, seed ^ 0x5cb);
                b.mix(
                    SOIL,
                    scale3(earth, tone),
                    scar * 0.8 * v1 * (1.0 - 0.4 * self.pattern),
                );
                let c_n =
                    crate::noise::gradient(p[0] / 55.0, p[1] / 55.0, seed ^ 0x0c1) * 0.5 + 0.5;
                let crag = smoothstep(0.72, 0.84, c_n) * steep;
                if crag > 0.0 {
                    let rock = self.rock_colour(p, hm, slope, grad, hollow, fl, &fall);
                    b.mix(ROCK, rock, crag * 0.8 * v1);
                }
            }
        }

        // Narrow ledges and steps between steep faces hold almost no soil: they are rock and
        // fallen scree with a few dark, broken tufts of plants, never a band of meadow ringing
        // the cliff. Where plants cling to walls (the Steepest plants setting) or rainforest
        // roots hold them they stay planted; bare-ground biomes, marsh and moor keep their own
        // ground.
        if !self.clings && (0.1..0.9).contains(&pal.forest_cover) {
            // A ledge is gentler than the faces around it on a stepped face (slope swings
            // between ledge and riser); an evenly steep or evenly rough mountainside is not a
            // ledge and keeps its plants.
            let ledge = smoothstep(0.5, 0.75, around)
                * smoothstep(0.12, 0.25, self.steps.get(x, y))
                * smoothstep(-0.05, 0.1, around - slope)
                * (1.0 - terraced);
            if ledge > 0.0 {
                // Tufts keep to the back of the ledge, where soil gathers against the riser.
                let tuft = smoothstep(1.0, 8.0, hollow);
                b.mix(
                    GRASS,
                    mix3(pal.forest_dark, pal.rock.dark, 0.3),
                    ledge * 0.7,
                );
                b.mix(
                    SCREE,
                    self.scree_colour(p, hollow, fl),
                    ledge * (1.0 - 0.85 * tuft),
                );
            }
        }

        // Scree, then bare rock: steeper below the tree line, where roots hold the soil.
        // Where plants cling to near-vertical walls they hold the ledges (horizontal beds that
        // stand back) and the gullies, so bare faces are the convex, steepest parts and the
        // foot of a wall (concave) stays planted.
        let roots = (1.0 - smoothstep(-100.0, 200.0, above)) * ROOTS_HOLD;
        let held = if self.clings {
            0.3 * smoothstep(1.0, 10.0, hollow)
                .max(smoothstep(0.1, 0.55, self.strata(p, hm, slope)))
                .max(0.5 * smoothstep(0.35, 0.8, fl))
                // Planted runs down the face break the bare band into vertical streaks, so no
                // ring of bare rock circles a tower at one slope.
                .max(
                    0.9 * (1.0
                        - smoothstep(0.35, 0.6, fall.noise(14.0, 80.0, seed ^ 0xc1) * 0.5 + 0.5)),
                )
        } else {
            0.0
        };
        // On planted ground soil (and its plants) holds a little steeper in hollows and gullies
        // and gives way sooner on convex ribs; under woods roots hold it up to the slope the
        // trees stop at, and terrace risers are faced banks. The edge between plants and bare
        // ground then follows the landform, with only broad noise, never fine speckle.
        if planted && !self.clings {
            // Open grass on steep ground below the tree line is thin turf between stones too,
            // so it greys into the scree above it rather than ending in bright patches.
            let open = (1.0 - wood)
                * (1.0 - farmed.max(terraced).max(tidal))
                * (1.0 - smoothstep(-60.0, 250.0, above));
            b.mix(
                SCREE,
                self.scree_colour(p, hollow, fl),
                open * smoothstep(0.3, 0.6, lie - soil_hold(hollow)) * 0.45,
            );
        }
        let (bare_slope, scree_jitter, rock_jitter) = if planted && !self.clings {
            let broad = crate::noise::gradient(p[0] / 250.0, p[1] / 250.0, seed) * 0.5;
            // Rainforest's own limits already allow for its roots; its bare ground is the
            // scars and crags above.
            let roots_hold = if pal.forest_cover >= 0.9 {
                0.0
            } else {
                (pal.forest_slope - pal.scree_at - ROOTS_HOLD).max(0.0)
            };
            (
                lie - soil_hold(hollow) - wood * roots_hold - terraced * 0.6,
                broad * 0.1 * variation,
                broad * 0.16 * variation,
            )
        } else {
            (
                slope - held,
                (n1 - 0.5) * 0.15 * variation,
                ((n1 - 0.5) * 0.25 + (fine - 0.5) * 0.12) * variation,
            )
        };
        b.mix(
            SCREE,
            self.scree_colour(p, hollow, fl),
            smoothstep(
                pal.scree_at + roots,
                pal.scree_at + roots + 0.2,
                bare_slope + scree_jitter,
            ) * if self.clings { 0.3 } else { 1.0 },
        );
        let rock = self.rock_colour(p, hm, slope, grad, hollow, fl, &fall);
        b.mix(
            ROCK,
            rock,
            smoothstep(
                pal.rock_at + roots,
                pal.rock_at + roots + 0.22,
                bare_slope + rock_jitter,
            ) + wr * 0.5,
        );
        b.mix(
            ROCK,
            pal.rock.dark,
            smoothstep(pal.dark_at, pal.dark_at + 0.35, slope) * 0.15,
        );

        // Lava flows: lobes of lighter, weathered flow run down the fall line over the upper
        // slopes, the old ground and its plants showing between them.
        if pal.lava > 0.0 {
            let lobes = smoothstep(
                0.44,
                0.62,
                fall.noise(70.0, 500.0, seed ^ 0x1a7) * 0.5
                    + 0.5
                    + 0.12 * crate::noise::gradient(p[0] / 60.0, p[1] / 60.0, seed ^ 0x1a8),
            );
            let high = 0.25 + 0.75 * smoothstep(-900.0, -100.0, above);
            let tone = 1.0 + 0.2 * crate::noise::gradient(p[0] / 14.0, p[1] / 14.0, seed ^ 0x1a9);
            let flow_rock = scale3(mix3(pal.rock.rock, pal.rock.pale, 0.85), tone);
            b.mix(ROCK, flow_rock, lobes * high * 0.8 * v1 * pal.lava);
        }

        // Channels are darker and wetter.
        b.mix(RIVERBED, pal.wet, smoothstep(0.55, 1.0, fl) * 0.6);
        if self.snow_line < 1e8 {
            // Close to and above the line the ground between the snow is stony, not meadow.
            b.mix(
                SCREE,
                pal.rock.scree,
                smoothstep(self.snow_line - 300.0, self.snow_line - 50.0, hm) * 0.7,
            );
            b.mix(
                SNOW,
                self.snow,
                self.snow_cover(hm, slope, p, grad, hollow, fl),
            );
        }
        if let Some(m) = self.ice {
            self.paint_ice(m.get(x, y).clamp(0.0, 1.0), p, grad, &fall, b);
        }
        // Bare sand where the caller says so (dune crests, blowouts), whatever the biome. A
        // field of dunes is one sand. Desert sand is far less saturated than the iron-stained
        // grains look in hand (a sand sea seen from the air or across the dunes is tan to
        // salmon, not orange): the light and the slopes make the pattern, not the paint.
        // Slip faces are a little darker where fresh avalanches roughen them, crests and
        // windward backs a little paler where the wind sorts the finest sand, and the
        // hollows between dunes greyer where silt and salt crust the floor.
        if let Some(m) = self.bare_sand {
            let s = m.get(x, y).clamp(0.0, 1.0);
            let dull = |c: [f32; 3]| mix3(c, [lum3(c); 3], if pal.arid { 0.35 } else { 0.0 });
            let slip = smoothstep(0.35, 0.6, slope);
            let trough = smoothstep(1.0, 10.0, hollow) * (1.0 - slip);
            let crest = smoothstep(1.0, 8.0, -hollow) * (1.0 - slip);
            let sand = mix3(dull(pal.sand), dull(pal.sand_crest), crest * 0.25);
            let floor = mix3(dull(pal.sand_trough), [lum3(pal.sand); 3], 0.5);
            let sand = mix3(sand, floor, trough * 0.3);
            let sand = mix3(sand, dull(pal.sand_shade), slip * 0.2);
            let broad =
                crate::noise::gradient(p[0] / 1500.0, p[1] / 1500.0, seed ^ 0x5a) * 0.5 + 0.5;
            let tone = 0.97 + 0.06 * n1 + (broad - 0.5) * 0.08 * v1;
            b.mix(SAND, scale3(sand, tone), s);
        }
        // Pans (clay, salt or gravel) where the caller marks them, over sand and ground. A
        // little mottling: clay and salt crusts are even, gravel patchier.
        if let Some(m) = self.pan {
            let s = m.get(x, y).clamp(0.0, 1.0);
            let (layer, colour) = self.pan_cover;
            if let Some(inner) = &self.salt_inner {
                self.paint_salt(p, inner.get(x, y), s, b);
            } else {
                let mottle = if layer == SCREE { 0.18 } else { 0.06 };
                let tone = 1.0 + ((n1 - 0.5) * 0.7 + (fine - 0.5) * 0.3) * mottle * 2.0 * v1;
                b.mix(layer, scale3(colour, tone), s);
            }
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
            // lagoon) read light through clear water. Steep ground under water (a reef wall, a
            // pass through the reef) is reef and sand too, a little darker, never bare rock.
            let under = f32::from(d == 0.0) * (1.0 - smoothstep(sea - 3.0, sea - 0.5, hm));
            let reef = mix3(pal.sand, pal.sand_shade, 0.6 * (1.0 - cliff));
            b.mix(SAND, reef, under);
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
        None,
        None,
        seed,
        variation,
        sea_level_m,
        &SurfaceLook::default(),
    );
    colour_of(&m)
}

/// The colours, with the share of each cell under tree crowns as the field's cover.
fn colour_of(m: &SurfaceModel) -> ColourField {
    paint_of(m).0
}

/// [`colour_of`], and the Scree paint layer's weight per cell (row-major, the height's size),
/// worked out in the same pass.
fn paint_of(m: &SurfaceModel) -> (ColourField, Vec<f32>) {
    use rayon::prelude::*;
    let height = m.height;
    let w = height.w as usize;
    let mut px = vec![([0.0f32; 4], 0.0f32, 0.0f32, 0.0f32, 0.0f32); w * height.h as usize];
    px.par_chunks_mut(w.max(1))
        .enumerate()
        .for_each(|(y, row)| {
            for (x, out) in row.iter_mut().enumerate() {
                let mut b = ColourBrush(m.pal.ground, 0.0, 0.0, 0.0, 0.0);
                m.paint(x as u32, y as u32, &mut b);
                let woods = b.1.clamp(0.0, 1.0);
                // The conifer share of the crowns that show, none where there are none.
                let conifer = if b.1 > 0.0 {
                    (b.3 / b.1).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                *out = (
                    [b.0[0], b.0[1], b.0[2], 1.0],
                    woods,
                    b.2.clamp(0.0, woods),
                    conifer,
                    b.4.clamp(0.0, 1.0),
                );
            }
        });
    let mut c = ColourField::new(height.w, height.h, height.extent);
    c.data = px.iter().map(|p| p.0).collect();
    let lifted = if px.iter().any(|p| p.2 > 0.0) {
        px.iter().map(|p| p.2).collect()
    } else {
        Vec::new()
    };
    c.cover = Some(Arc::new(tir_core::Cover {
        woods: px.iter().map(|p| p.1).collect(),
        lifted,
        conifer: px.iter().map(|p| p.3).collect(),
        crown_m: m.tree_crown_m,
    }));
    (c, px.iter().map(|p| p.4).collect())
}

/// Where a colour's woods stand, split by kind: (conifers, broadleaves), each 0..1 = the share
/// of the cell under that kind's crowns, at the colour's size.
pub fn woods_masks(c: &ColourField) -> (tir_core::Field, tir_core::Field) {
    let n = c.data.len();
    let (woods, conifer) = match c.cover.as_deref() {
        Some(cv) => (cv.woods.as_slice(), cv.conifer.as_slice()),
        None => (&[][..], &[][..]),
    };
    let at = |v: &[f32], i: usize| v.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
    let split = |share: &dyn Fn(usize) -> f32| {
        let data = (0..n).map(|i| at(woods, i) * share(i)).collect();
        tir_core::Field::from_data(c.w, c.h, c.extent, data).expect("the colour's size")
    };
    (split(&|i| at(conifer, i)), split(&|i| 1.0 - at(conifer, i)))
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
        None,
        None,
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
        pan_cover: p_str(p, "pan_cover"),
        plant_slope_deg: p_f32(p, "plant_slope"),
        conifer: p_f32(p, "conifer"),
        rock_zone: p_f32(p, "rock_zone"),
        crown_m: p_f32(p, "crown_size"),
        pattern: p_f32(p, "pattern"),
        sun_in_north: p_str(p, SUN) == SUN_SIDES[1],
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
/// wear, sand, pan, ice).
fn model_for_node<'a>(
    height: &'a tir_core::Field,
    p: &'a Params,
    masks: [Option<&'a tir_core::Field>; SURFACE_MASKS],
) -> SurfaceModel<'a> {
    let (biome, snow, seed, variation, sea, look) = surface_settings(p);
    let [flow, deposit, wear, sand, pan, ice] = masks;
    SurfaceModel::new(
        height, biome, snow, flow, deposit, wear, sand, pan, ice, seed, variation, sea, &look,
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
    // On 14 Nov 2026 the Midday sun was saved under `sun` with north at +y, so its south and
    // north were today's north and south. Before that there was no setting, and the faces
    // shaded were today's north-facing ones: the default, a sun in the south.
    if let Some(v) = p.remove(OLD_SUN) {
        let side = if v.as_str() == SUN_SIDES[0] {
            SUN_SIDES[1]
        } else {
            SUN_SIDES[0]
        };
        p.entry(SUN.into())
            .or_insert(tir_core::ParamValue::Enum(side.into()));
    }
    p
}

/// Which side of the sky the midday sun is on: the shaded faces look the other way.
const SUN: &str = "midday_sun";
const OLD_SUN: &str = "sun";
const SUN_SIDES: [&str; 2] = ["south", "north"];

/// The snow line a Surface Colour node starts with (used once Snow is switched on).
const SNOW_LINE_DEFAULT_M: f32 = 3000.0;

/// How many optional mask inputs Surface Colour has (after the height).
pub const SURFACE_MASKS: usize = 6;

/// Paint layers for a `surface_colour` node with these parameters and inputs (the node's
/// optional masks in pin order: flow, deposit, wear, sand, pan, ice).
pub fn surface_layers_for_node(
    height: &tir_core::Field,
    p: &Params,
    masks: [Option<&tir_core::Field>; SURFACE_MASKS],
) -> Vec<Vec<u8>> {
    layers_of(&model_for_node(height, p, masks))
}

node!(
    SurfaceColour,
    NodeSchema::new(
        "surface_colour",
        "Surface Colour",
        "Colour",
        "Paints the land the way it would look from the air: fields and forest low down, meadow above the tree line, rock on cliffs, snow up high, darker in the river channels. Its Conifers, Broadleaves and Scree outputs show where it paints them, for a Foliage Scatter to plant trees and rocks."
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
        "crops",
        "agriculture",
        "farm",
        "hedgerows",
        "terraces",
        "salt marsh",
        "beach",
        "vegetation"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("flow", DataKind::Mask))
    .input(PinSchema::optional("deposit", DataKind::Mask))
    .input(PinSchema::optional("wear", DataKind::Mask))
    .input(PinSchema::optional("sand", DataKind::Mask))
    .input(PinSchema::optional("pan", DataKind::Mask))
    .input(PinSchema::optional("ice", DataKind::Mask))
    .input(PinSchema::optional("beds", DataKind::Mask))
    .output(PinSchema::new("colour", DataKind::Colour))
    .output(PinSchema::new(SURFACE_CONIFERS, DataKind::Mask))
    .output(PinSchema::new(SURFACE_BROADLEAVES, DataKind::Mask))
    .output(PinSchema::new(SURFACE_SCREE, DataKind::Mask))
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
        "Turn on farmland: a patchwork of fields, hedgerows and copses on low, gentle ground and crops along the steps of terraced hillsides, in biomes that farm (temperate, wetland). Off leaves the land in its natural cover.",
        false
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
    ))
    .param(ParamSchema::enumeration(
        "pan_cover",
        "Pan cover",
        "What covers the ground the Pan mask marks: pale dry clay, white salt crust, or dark desert gravel.",
        &PAN_COVERS,
        0
    ))
    .param(ParamSchema::float(
        "plant_slope",
        "Steepest plants",
        "The steepest slope plants and trees still cover; steeper faces are bare rock. 0 uses the biome's own (rainforest clings to steeper ground than alpine meadow).",
        Unit::Degrees,
        0.0,
        89.0,
        0.0
    ))
    .param(ParamSchema::float(
        "conifer",
        "Dark conifer",
        "How far the woods turn to dark blue-green spruce and fir instead of the biome's lighter green.",
        Unit::Ratio,
        0.0,
        1.0,
        0.0
    ))
    .param(ParamSchema::float(
        "rock_zone",
        "Rock zone",
        "How far above the tree line meadow gives way to bare rock, as a share of the usual distance: lower and the rock starts sooner.",
        Unit::Ratio,
        0.1,
        1.5,
        1.0
    ))
    .param(ParamSchema::float(
        "crown_size",
        "Tree crown size",
        "Width of a tree crown in the canopy colour; wider crowns read as a bumpy canopy from far away. 0 uses the usual 11 m.",
        Unit::Metres,
        0.0,
        100.0,
        0.0
    ))
    .param(ParamSchema::float(
        "pattern",
        "Fine pattern",
        "How strongly fields, marsh and forest canopy are broken up into small patches, pans and lit crowns. 0 leaves them plain.",
        Unit::Ratio,
        0.0,
        1.0,
        0.0
    ))
    .param(ParamSchema::enumeration(
        SUN,
        "Midday sun",
        "Which side of the sky the sun is on at midday; slopes facing away from it are the shaded ones, where snow lies lower, the tree line drops and the ground stays wetter. South (north of the tropics): north-facing slopes are shaded. North (south of the tropics): south-facing slopes are.",
        &SUN_SIDES,
        0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let masks = [1, 2, 3, 4, 5, 6].map(|i| opt_field(inputs, i).map(|f| &**f));
        let mut model = model_for_node(src, p, masks);
        // A Strata node's Layer mask: each bed its own colour (it changes no paint layer).
        model.beds = opt_field(inputs, 7).map(|f| &**f);
        let (c, scree) = paint_of(&model);
        let (conifers, broadleaves) = woods_masks(&c);
        let scree = tir_core::Field::from_data(c.w, c.h, c.extent, scree)
            .map_err(|e| CookError::Node(e.to_string()))?;
        Ok(vec![
            Value::Colour(Arc::new(c)),
            mask(conifers),
            mask(broadleaves),
            mask(scree),
        ])
    }
);

/// Surface Colour's outputs after the colour (pins 1, 2, 3): where it paints conifer woods,
/// broadleaf woods and scree, as 0..1 masks.
pub const SURFACE_CONIFERS: &str = "conifers";
pub const SURFACE_BROADLEAVES: &str = "broadleaves";
pub const SURFACE_SCREE: &str = "scree";
