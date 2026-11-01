//! Shape nodes: simple generators that are functions of world space.

use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(Plane);
    r.register(Mountain);
    r.register(RidgeLine);
    r.register(Crater);
    r.register(Dome);
    r.register(SlopeRamp);
    r.register(IslandFalloff);
    r.register(Dunes);
    r.register(ImageIn);
}

fn world_centre(ctx: &CookCtx) -> (f32, f32) {
    let e = ctx.extent;
    (
        e.origin_m[0] + e.size_m[0] * 0.5,
        e.origin_m[1] + e.size_m[1] * 0.5,
    )
}

fn half_size(ctx: &CookCtx) -> f32 {
    ctx.extent.size_m[0].min(ctx.extent.size_m[1]) * 0.5
}

macro_rules! node {
    ($t:ident, $schema:expr, |$ctx:ident, $inputs:ident, $p:ident| $body:expr) => {
        pub struct $t;
        impl NodeImpl for $t {
            fn schema(&self) -> &NodeSchema {
                static S: std::sync::OnceLock<NodeSchema> = std::sync::OnceLock::new();
                S.get_or_init(|| $schema)
            }
            #[allow(unused_variables)]
            fn cook(
                &self,
                $ctx: &CookCtx,
                $inputs: &[Option<Value>],
                $p: &Params,
            ) -> Result<Vec<Value>, CookError> {
                $body
            }
        }
    };
}
pub(crate) use node;

node!(
    Plane,
    NodeSchema::new(
        "plane",
        "Plane",
        "Shapes",
        "A flat surface at a chosen height."
    )
    .beginner()
    .synonyms(&["flat", "ground", "base", "constant"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "height",
            "Height",
            "Elevation of the plane.",
            Unit::Metres,
            -1000.0,
            9000.0,
            0.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let h = p_f32(p, "height");
        Ok(vec![height(Field::from_fn(
            ctx.w,
            ctx.h,
            ctx.extent,
            |_, _| h,
        ))])
    }
);

node!(
    Mountain,
    NodeSchema::new(
        "mountain",
        "Mountain",
        "Shapes",
        "A single peak you can place and size."
    )
    .beginner()
    .synonyms(&["cone", "peak", "hill", "bump", "massif"])
    .input(PinSchema::optional("direction", DataKind::Direction))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::float(
        "height",
        "Height",
        "Peak height above the base.",
        Unit::Metres,
        0.0,
        9000.0,
        1500.0
    ).key())
    .param(ParamSchema::float(
        "radius",
        "Radius",
        "Distance from the summit to where the slope reaches the base.",
        Unit::Metres,
        10.0,
        50000.0,
        1500.0
    ).key())
    .param(ParamSchema::float(
        "x",
        "Centre X",
        "Summit position across the terrain, 0–100 %.",
        Unit::Percent,
        0.0,
        100.0,
        50.0
    ))
    .param(ParamSchema::float(
        "y",
        "Centre Y",
        "Summit position up the terrain, 0–100 %.",
        Unit::Percent,
        0.0,
        100.0,
        50.0
    ))
    .param(ParamSchema::float(
        "sharpness",
        "Sharpness",
        "0 = rounded dome, 1 = pointed cone.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ).key())
    .param(ParamSchema::float(
        "stretch",
        "Stretch",
        "How many times longer than wide the peak grows along a wired Direction (from a Path), so it becomes a ridge that follows it. With nothing wired it does nothing.",
        Unit::None,
        1.0,
        16.0,
        3.0
    )),
    |ctx, inputs, p| {
        let (hgt, r, sharp) = (
            p_f32(p, "height"),
            p_f32(p, "radius"),
            p_f32(p, "sharpness"),
        );
        let e = ctx.extent;
        let cx = e.origin_m[0] + e.size_m[0] * p_f32(p, "x") / 100.0;
        let cy = e.origin_m[1] + e.size_m[1] * p_f32(p, "y") / 100.0;
        let shape = |d: f32| {
            let cone = (1.0 - d).max(0.0);
            let dome = (1.0 - d * d).max(0.0);
            hgt * (cone * sharp + dome * (1.0 - sharp))
        };
        let Some(dir) = crate::direction::opt_direction(inputs, 0) else {
            return Ok(vec![height(from_world(ctx, |x, y| {
                shape(((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / r)
            }))]);
        };
        // Along a Direction the distance to the summit counts `stretch` times less, so the
        // peak draws out into a ridge along the local axis (blended with the round peak by the
        // Direction's strength; the sign of the axis does not matter).
        let inv = 1.0 / p_f32(p, "stretch").max(1.0);
        Ok(vec![height(crate::direction::from_world_dir(
            ctx,
            dir,
            |x, y, d| {
                let (dx, dy) = (x - cx, y - cy);
                let round = (dx * dx + dy * dy).sqrt() / r;
                let s = d[2].clamp(0.0, 1.0);
                if s <= 0.0 {
                    return shape(round);
                }
                let along = (dx * d[0] + dy * d[1]) * inv;
                let across = -dx * d[1] + dy * d[0];
                let long = (along * along + across * across).sqrt() / r;
                shape(round + (long - round) * s)
            },
        ))])
    }
);

node!(
    RidgeLine,
    NodeSchema::new(
        "ridge_line",
        "Ridge Line",
        "Shapes",
        "A straight mountain ridge across the terrain."
    )
    .synonyms(&["range", "spine", "line", "wall"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "height",
            "Height",
            "Crest height.",
            Unit::Metres,
            0.0,
            9000.0,
            1200.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "width",
            "Width",
            "Distance from the crest to the foot of the ridge.",
            Unit::Metres,
            10.0,
            50000.0,
            1200.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "angle",
            "Angle",
            "Direction of the ridge.",
            Unit::Degrees,
            0.0,
            180.0,
            30.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "offset",
        "Offset",
        "Shift the ridge sideways, as a share of the terrain.",
        Unit::Percent,
        -50.0,
        50.0,
        0.0
    )),
    |ctx, inputs, p| {
        let (hgt, w, off) = (
            p_f32(p, "height"),
            p_f32(p, "width"),
            p_f32(p, "offset") / 100.0,
        );
        let a = p_f32(p, "angle").to_radians();
        let (nx, ny) = (-a.sin(), a.cos());
        let (cx, cy) = world_centre(ctx);
        let shift = off * ctx.extent.size_m[0];
        Ok(vec![height(from_world(ctx, |x, y| {
            let d = ((x - cx) * nx + (y - cy) * ny - shift).abs() / w;
            hgt * (1.0 - d * d).max(0.0)
        }))])
    }
);

node!(
    Crater,
    NodeSchema::new(
        "crater",
        "Crater",
        "Shapes",
        "A bowl with a raised rim, like an impact crater."
    )
    .synonyms(&["bowl", "impact", "caldera", "hole"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "depth",
            "Depth",
            "How far the floor sits below the surroundings.",
            Unit::Metres,
            0.0,
            5000.0,
            300.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "rim",
            "Rim height",
            "Height of the raised rim.",
            Unit::Metres,
            0.0,
            5000.0,
            120.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "radius",
            "Radius",
            "Distance from the centre to the rim crest.",
            Unit::Metres,
            10.0,
            50000.0,
            1000.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "x",
        "Centre X",
        "Centre position across the terrain.",
        Unit::Percent,
        0.0,
        100.0,
        50.0
    ))
    .param(ParamSchema::float(
        "y",
        "Centre Y",
        "Centre position up the terrain.",
        Unit::Percent,
        0.0,
        100.0,
        50.0
    )),
    |ctx, inputs, p| {
        let (depth, rim, r) = (p_f32(p, "depth"), p_f32(p, "rim"), p_f32(p, "radius"));
        let e = ctx.extent;
        let cx = e.origin_m[0] + e.size_m[0] * p_f32(p, "x") / 100.0;
        let cy = e.origin_m[1] + e.size_m[1] * p_f32(p, "y") / 100.0;
        Ok(vec![height(from_world(ctx, |x, y| {
            let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / r;
            if d < 1.0 {
                let floor = -depth * (1.0 - d * d * d * d);
                let lip = rim * smoothstep(0.6, 1.0, d);
                floor + lip
            } else {
                rim * (1.0 - smoothstep(1.0, 1.6, d))
            }
        }))])
    }
);

node!(
    Dome,
    NodeSchema::new("dome", "Dome", "Shapes", "A smooth rounded hill.")
        .synonyms(&["hill", "mound", "bulge", "round"])
        .output(PinSchema::new("height", DataKind::Height))
        .param(
            ParamSchema::float(
                "height",
                "Height",
                "Height of the dome.",
                Unit::Metres,
                0.0,
                9000.0,
                500.0
            )
            .key()
        )
        .param(
            ParamSchema::float(
                "radius",
                "Radius",
                "Footprint radius.",
                Unit::Metres,
                10.0,
                50000.0,
                1500.0
            )
            .key()
        ),
    |ctx, inputs, p| {
        let (hgt, r) = (p_f32(p, "height"), p_f32(p, "radius"));
        let (cx, cy) = world_centre(ctx);
        Ok(vec![height(from_world(ctx, |x, y| {
            let d2 = ((x - cx).powi(2) + (y - cy).powi(2)) / (r * r);
            hgt * (1.0 - d2).max(0.0).sqrt()
        }))])
    }
);

node!(
    SlopeRamp,
    NodeSchema::new(
        "slope_ramp",
        "Slope Ramp",
        "Shapes",
        "A tilted plane rising in one direction."
    )
    .synonyms(&["gradient", "tilt", "incline", "ramp"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "rise",
            "Rise",
            "Height gained from the low edge to the high edge.",
            Unit::Metres,
            -9000.0,
            9000.0,
            500.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "angle",
            "Direction",
            "Which way the ramp rises.",
            Unit::Degrees,
            0.0,
            360.0,
            0.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let rise = p_f32(p, "rise");
        let a = p_f32(p, "angle").to_radians();
        let (dx, dy) = (a.cos(), a.sin());
        let (cx, cy) = world_centre(ctx);
        let half = half_size(ctx);
        Ok(vec![height(from_world(ctx, |x, y| {
            let t = (((x - cx) * dx + (y - cy) * dy) / half).clamp(-1.0, 1.0);
            rise * (t + 1.0) * 0.5
        }))])
    }
);

node!(
    IslandFalloff,
    NodeSchema::new(
        "island_falloff",
        "Island Falloff",
        "Shapes",
        "A mask that fades to zero towards the edges, so land becomes an island."
    )
    .beginner()
    .synonyms(&["island", "edge", "fade", "vignette", "coast", "border"])
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(
        ParamSchema::float(
            "radius",
            "Island radius",
            "Distance from the centre where the fade begins.",
            Unit::Metres,
            10.0,
            100000.0,
            1400.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "falloff",
            "Falloff width",
            "Width of the fade from land to sea.",
            Unit::Metres,
            1.0,
            50000.0,
            800.0
        )
        .key()
    )
    .param(ParamSchema::enumeration(
        "shape",
        "Shape",
        "Round or square island outline.",
        &["round", "square"],
        0
    )),
    |ctx, inputs, p| {
        let (r, f) = (p_f32(p, "radius"), p_f32(p, "falloff"));
        let square = p_str(p, "shape") == "square";
        let (cx, cy) = world_centre(ctx);
        Ok(vec![mask(from_world(ctx, |x, y| {
            let d = if square {
                (x - cx).abs().max((y - cy).abs())
            } else {
                ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()
            };
            1.0 - smoothstep(r, r + f, d)
        }))])
    }
);

/// Image In: a PNG (8 or 16 bit) read as height or mask. The path is relative to the project.
pub struct ImageIn;
impl NodeImpl for ImageIn {
    fn schema(&self) -> &NodeSchema {
        static S: std::sync::OnceLock<NodeSchema> = std::sync::OnceLock::new();
        S.get_or_init(|| {
            NodeSchema::new("image_in", "Image In", "Shapes", "Loads a picture as height or as a mask. 8-bit images give stepped terraces; use 16-bit for smooth height.")
                .beginner()
                .synonyms(&["load", "import", "picture", "png", "heightmap", "file"])
                .output(PinSchema::new("height", DataKind::Height))
                .param(ParamSchema::text("path", "File", "PNG file, relative to the project folder.", "").key())
                .param(ParamSchema::float("low", "Black height", "Height of the darkest part of the picture.", Unit::Metres, -5000.0, 9000.0, 0.0))
                .param(ParamSchema::float("high", "White height", "Height of the brightest part of the picture.", Unit::Metres, -5000.0, 9000.0, 1000.0).key())
        })
    }
    fn cook(
        &self,
        ctx: &CookCtx,
        _: &[Option<Value>],
        p: &Params,
    ) -> Result<Vec<Value>, CookError> {
        let path = p_str(p, "path");
        let (lo, hi) = (p_f32(p, "low"), p_f32(p, "high"));
        if path.is_empty() {
            return Ok(vec![height(Field::new(ctx.w, ctx.h, ctx.extent))]);
        }
        let full = crate::util::resolve_project_path(ctx.project_dir, path, "Image In")?;
        let img = image::open(&full).map_err(|e| CookError::Node(format!("Image In: {e}")))?;
        let (w, h) = (img.width(), img.height());
        let data: Vec<f32> = match img {
            image::DynamicImage::ImageLuma16(b) => {
                b.pixels().map(|px| px.0[0] as f32 / 65535.0).collect()
            }
            image::DynamicImage::ImageLumaA16(b) => {
                b.pixels().map(|px| px.0[0] as f32 / 65535.0).collect()
            }
            image::DynamicImage::ImageRgb16(b) => {
                b.pixels().map(|px| px.0[0] as f32 / 65535.0).collect()
            }
            image::DynamicImage::ImageRgba16(b) => {
                b.pixels().map(|px| px.0[0] as f32 / 65535.0).collect()
            }
            other => other
                .to_luma8()
                .pixels()
                .map(|px| px.0[0] as f32 / 255.0)
                .collect(),
        };
        let src = Field {
            w,
            h,
            extent: ctx.extent,
            data,
        };
        let out = fit(ctx, &src).map(|v| lo + (hi - lo) * v);
        Ok(vec![height(out)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent};

    #[test]
    fn mountain_peaks_at_centre() {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 33,
            h: 33,
            extent: Extent::square(3000.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let out = Mountain
            .cook(&ctx, &[], &Mountain.schema().default_params())
            .unwrap();
        let f = out[0].field().unwrap();
        let (lo, hi) = f.min_max();
        assert_eq!(lo, 0.0);
        assert!((hi - 1500.0).abs() < 1.0, "peak {hi}");
        assert_eq!(f.get(16, 16), hi);
    }

    fn mountain_ctx(cancel: &CancelToken) -> CookCtx<'_> {
        CookCtx {
            w: 161,
            h: 161,
            extent: Extent::square(8000.0),
            cancel,
            backend: None,
            project_dir: None,
        }
    }

    #[test]
    fn an_unwired_mountain_is_byte_identical_to_before() {
        let cancel = CancelToken::new();
        let ctx = mountain_ctx(&cancel);
        let mut p = Mountain.schema().default_params();
        p.insert("x".into(), tir_core::ParamValue::Float(41.0));
        p.insert("stretch".into(), tir_core::ParamValue::Float(7.0));
        let (hgt, r, sharp) = (1500.0f32, 1500.0f32, 0.5f32);
        let (cx, cy) = (8000.0 * 41.0 / 100.0, 8000.0 * 50.0 / 100.0);
        let before = from_world(&ctx, |x, y| {
            let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / r;
            let cone = (1.0 - d).max(0.0);
            let dome = (1.0 - d * d).max(0.0);
            hgt * (cone * sharp + dome * (1.0 - sharp))
        });
        for inputs in [vec![], vec![None]] {
            let out = Mountain.cook(&ctx, &inputs, &p).unwrap();
            let f = out[0].field().unwrap();
            assert!(
                f.data
                    .iter()
                    .zip(&before.data)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
        }
    }

    #[test]
    fn a_wired_mountain_draws_out_into_a_ridge_along_the_direction() {
        use crate::direction::testing::uniform;
        let cancel = CancelToken::new();
        let ctx = mountain_ctx(&cancel);
        let p = Mountain.schema().default_params();
        // How far from the summit the slope reaches half height, along the axis at `deg`.
        let reach = |f: &Field, deg: f32| {
            let a = deg.to_radians();
            (0..4000)
                .map(|k| k as f32)
                .find(|k| f.sample_world(4000.0 + k * a.cos(), 4000.0 + k * a.sin()) < 750.0)
                .unwrap()
        };
        let round = Mountain.cook(&ctx, &[None], &p).unwrap();
        let round = round[0].field().unwrap();
        for deg in [0.0, 30.0, 115.0] {
            let d = Value::Direction(std::sync::Arc::new(uniform(161, ctx.extent, deg, 1.0)));
            let out = Mountain.cook(&ctx, &[Some(d)], &p).unwrap();
            let f = out[0].field().unwrap();
            let (along, across) = (reach(f, deg), reach(f, deg + 90.0));
            let (back, other) = (reach(f, deg + 180.0), reach(f, deg - 90.0));
            // Stretch 3: three times as long as wide, the same both ways along the axis.
            let ratio = along / across;
            assert!(
                ratio > 2.7 && ratio < 3.3,
                "{deg}°: {along} m along, {across} m across"
            );
            assert!((along - back).abs() < 60.0 && (across - other).abs() < 60.0);
            assert!(
                (across - reach(round, deg + 90.0)).abs() < 60.0,
                "as wide as before"
            );
            assert_eq!(f.min_max().1, round.min_max().1, "as high as before");
        }
        // At half strength it is between the two.
        let d = Value::Direction(std::sync::Arc::new(uniform(161, ctx.extent, 0.0, 0.5)));
        let out = Mountain.cook(&ctx, &[Some(d)], &p).unwrap();
        let half = reach(out[0].field().unwrap(), 0.0);
        assert!(
            half > reach(round, 0.0) * 1.2 && half < reach(round, 0.0) * 2.5,
            "{half}"
        );
    }

    #[test]
    fn image_in_reads_png16_with_project_relative_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.png");
        let mut buf = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut buf, 4, 4);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Sixteen);
            let mut w = enc.write_header().unwrap();
            let px: Vec<u8> = (0..16u16).flat_map(|i| (i * 4369).to_be_bytes()).collect();
            w.write_image_data(&px).unwrap();
        }
        std::fs::write(&path, buf).unwrap();
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 4,
            h: 4,
            extent: Extent::square(4.0),
            cancel: &cancel,
            backend: None,
            project_dir: Some(dir.path()),
        };
        let mut p = ImageIn.schema().default_params();
        p.insert("path".into(), tir_core::ParamValue::Text("h.png".into()));
        let out = ImageIn.cook(&ctx, &[], &p).unwrap();
        let f = out[0].field().unwrap();
        assert!((f.get(0, 0) - 0.0).abs() < 1e-3);
        assert!((f.get(3, 3) - 1000.0).abs() < 1.0);
    }
}

node!(
    Dunes,
    NodeSchema::new(
        "dunes",
        "Dunes",
        "Shapes",
        "A field of sand dunes: a gentle windward slope, a sharp crest and a steep slip face, lined up across the wind."
    )
    .beginner()
    .synonyms(&["sand", "desert", "erg", "dune sea", "barchan", "ripples", "wind"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "wavelength",
            "Dune spacing",
            "Distance from one crest to the next.",
            Unit::Metres,
            10.0,
            5000.0,
            300.0
        ).key()
        .log()
    )
    .param(ParamSchema::float(
        "height",
        "Dune height",
        "Height of a crest above the trough.",
        Unit::Metres,
        0.5,
        500.0,
        30.0
    ).key())
    .param(ParamSchema::float(
        "direction",
        "Wind direction",
        "Compass direction the wind blows towards; the steep slip faces are on that side.",
        Unit::Degrees,
        0.0,
        360.0,
        90.0
    ))
    .param(ParamSchema::float(
        "sinuosity",
        "Sinuosity",
        "0 = straight ridges, 1 = crests that wander and split.",
        Unit::Ratio,
        0.0,
        1.0,
        0.4
    ))
    .param(ParamSchema::enumeration(
        "form",
        "Dune form",
        "Transverse: linked sinuous ridges across the wind. Barchan: isolated crescents with horns pointing downwind. Linear: long seif ridges along the wind. Star: peaks with arms, where winds come from several directions.",
        &["transverse", "barchan", "linear", "star"],
        0
    ).key())
    .param(ParamSchema::seed_with("seed", "Which pattern of dunes.", 1)),
    |ctx, _inputs, p| {
        let wl = p_f32(p, "wavelength").max(1.0);
        let amp = p_f32(p, "height");
        let dir = p_f32(p, "direction").to_radians();
        let (dx, dy) = (dir.sin(), -dir.cos());
        let sin = p_f32(p, "sinuosity");
        let seed = p_seed(p, "seed");
        let form = p_str(p, "form").to_string();
        Ok(vec![height(dunes_field(
            ctx, wl, amp, dx, dy, sin, &form, seed,
        ))])
    }
);

/// Angle of repose of dry sand: every slip face falls at this angle.
const SLIP_DEG: f32 = 32.0;

/// A sand sea as a function of world space. `wl` is the crest spacing, `amp` the height of a
/// full-grown dune, `(dx, dy)` the unit wind vector (towards), `sin` the crest sinuosity.
#[allow(clippy::too_many_arguments)]
fn dunes_field(
    ctx: &CookCtx,
    wl: f32,
    amp: f32,
    dx: f32,
    dy: f32,
    sin: f32,
    form: &str,
    seed: u32,
) -> Field {
    let wander = crate::noise::Fractal {
        octaves: 3,
        lacunarity: 2.1,
        gain: 0.5,
        seed,
    };
    let envelope = crate::noise::Fractal {
        octaves: 3,
        lacunarity: 2.0,
        gain: 0.5,
        seed: seed ^ 0x77,
    };
    // Crest spacing stretches and squeezes across the field, so ridges drift apart, pinch
    // together and end against each other instead of running parallel.
    let stretch = crate::noise::Fractal {
        octaves: 2,
        lacunarity: 2.0,
        gain: 0.5,
        seed: seed ^ 0x1a2b,
    };
    let spacing = |x: f32, y: f32| -> f32 {
        stretch.fbm(x / (wl * 3.2), y / (wl * 3.2)) * wl * (0.6 + 1.0 * sin)
    };
    let contrast = |e: f32| (e * 1.7 - 0.35).clamp(0.0, 1.0);
    let tan_slip = SLIP_DEG.to_radians().tan();
    // Windward back: a gentle rise that steepens towards the brink.
    let windward = |s: f32| -> f32 {
        let s = s.clamp(0.0, 1.0);
        let a = (s * std::f32::consts::FRAC_PI_2).sin();
        a * a * (0.55 + 0.45 * s)
    };
    // One train of crests across the wind. `u` runs with the wind, `v` across it. Returns the
    // height in units of `amp`.
    let transverse = |u: f32, v: f32, x: f32, y: f32, isolated: bool| -> f32 {
        // How big the dune is here: slow noise across the field. Tall where the envelope is high,
        // fading to a sand sheet (or, for barchans, to bare interdune) where it is low.
        // The envelope is stretched along the crests so dunes swell and die along their
        // length and whole trains fade out.
        let e = contrast(envelope.fbm(u / (wl * 1.3), v / (wl * 2.8)) * 0.5 + 0.5);
        let size = if isolated {
            smoothstep(0.3, 0.62, e)
        } else {
            0.12 + 0.88 * smoothstep(0.0, 1.0, e)
        };
        if size <= 0.001 {
            return 0.0;
        }
        let u = u + spacing(x, y);
        // Crests wander across the wind; each successive crest wanders differently. Where the
        // dune is tall the crest lags upwind, so low sections run ahead as horns and the ridge
        // bows into linked crescents (barchanoid).
        let w = wander.fbm(v / (wl * 2.4), u / (wl * 6.0)) * sin * 0.9;
        let bow = -0.32 * size * (1.0 + 0.8 * sin);
        let t = (u / wl + w + bow).rem_euclid(1.0);
        // Along the wind: interdune flat, windward back, brink, slip face at the angle of repose.
        let h = amp * size;
        let slip = (h / (tan_slip * wl)).min(0.3);
        let flat = if isolated { 0.3 } else { 0.08 };
        let back = (1.0 - slip - flat).max(0.2);
        let prof = if t < flat {
            0.0
        } else if t < flat + back {
            windward((t - flat) / back)
        } else {
            (1.0 - (t - flat - back) / slip).max(0.0)
        };
        prof * size
    };
    // A ridge along the wind with a sharp crest and slip faces on both sides.
    let linear = |u: f32, v: f32, x: f32, y: f32| -> f32 {
        let e = contrast(envelope.fbm(u / (wl * 3.0), v / (wl * 0.9)) * 0.5 + 0.5);
        let size = smoothstep(0.08, 0.9, e);
        let w = wander.fbm(u / (wl * 3.0), v / (wl * 8.0)) * sin * 0.7;
        let v = v + spacing(y, x);
        let t = (v / wl + w).rem_euclid(1.0);
        let half = (amp * size / (tan_slip * wl)).clamp(0.08, 0.35);
        let d = (t - 0.5).abs();
        let prof = if d < half { 1.0 - d / half } else { 0.0 };
        // Soften the toe so the ridge sits on a sand sheet rather than a plane.
        prof.powf(1.15) * size
    };
    // Star dunes: a peak in each cell of a jittered lattice, with three sharp ridges running
    // through it (six arms), on a low sand sheet.
    let star = |x: f32, y: f32| -> f32 {
        use tir_core::hash::hash2;
        let cell = wl * 0.95;
        let (ix, iy) = ((x / cell).floor() as i32, (y / cell).floor() as i32);
        let mut best = 0.0f32;
        for oy in -1..=1 {
            for ox in -1..=1 {
                let (cx, cy) = (ix + ox, iy + oy);
                let jx = hash2(cx, cy, seed);
                let jy = hash2(cx, cy, seed ^ 0x5bd1e995);
                let id = hash2(cx, cy, seed ^ 0x2545f491);
                let px = (cx as f32 + 0.5 + (jx - 0.5) * 0.8) * cell;
                let py = (cy as f32 + 0.5 + (jy - 0.5) * 0.8) * cell;
                let (rx, ry) = (x - px, y - py);
                let d = (rx * rx + ry * ry).sqrt();
                let radius = wl * (0.45 + 0.2 * id);
                if d >= radius {
                    continue;
                }
                let size = 0.5 + 0.5 * hash2(cx, cy, seed ^ 0x9e37);
                let rot = id * std::f32::consts::PI
                    + wander.fbm(x / (wl * 0.9), y / (wl * 0.9)) * sin * 0.45;
                let ang = ry.atan2(rx) - rot;
                let mut ridge = 0.0f32;
                for k in 0..3 {
                    let a = k as f32 * std::f32::consts::FRAC_PI_3;
                    let perp = (d * (ang - a).sin()).abs();
                    let half = (size * amp / tan_slip).max(wl * 0.08);
                    ridge = ridge.max(1.0 - perp / half);
                }
                let cone = (1.0 - d / radius).max(0.0).powf(0.85);
                let h = size * cone * (0.45 + 0.55 * ridge.max(0.0));
                best = best.max(h);
            }
        }
        let e = contrast(envelope.fbm(x / (wl * 3.0), y / (wl * 3.0)) * 0.5 + 0.5);
        best.max(0.12 * e)
    };
    Field::from_fn(ctx.w, ctx.h, ctx.extent, |px, py| {
        let pt = ctx.extent.world_at(px, py, ctx.w, ctx.h);
        let (x, y) = (pt[0], pt[1]);
        let u = x * dx + y * dy;
        let v = -x * dy + y * dx;
        let value = match form {
            "barchan" => transverse(u, v, x, y, true),
            "linear" => linear(u, v, x, y),
            "star" => star(x, y),
            _ => transverse(u, v, x, y, false),
        };
        amp * value
    })
}
