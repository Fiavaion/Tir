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
        "Generate",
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
        "Generate",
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
        "Generate",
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
        "Generate",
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
    ))
    .param(ParamSchema::float(
        "variation",
        "Variation",
        "How far this crater strays from the settings, up to about ±20% at 0.2: its depth, rim, size, floor shape and a rim that is not a perfect circle. 0 = exactly as set.",
        Unit::Ratio,
        0.0,
        1.0,
        0.2
    ))
    .param(ParamSchema::float(
        "complexity",
        "Complexity",
        "Large impact craters have a flat floor, a central peak and slumped terraces on their walls. 0 = a simple bowl.",
        Unit::Ratio,
        0.0,
        1.0,
        0.0
    ))
    .param(ParamSchema::seed_with("seed", "How this crater strays from the settings.", 1)),
    |ctx, inputs, p| {
        let e = ctx.extent;
        let cx = e.origin_m[0] + e.size_m[0] * p_f32(p, "x") / 100.0;
        let cy = e.origin_m[1] + e.size_m[1] * p_f32(p, "y") / 100.0;
        let c = CraterShape::new(
            p_f32(p, "depth"),
            p_f32(p, "rim"),
            p_f32(p, "radius"),
            [cx, cy],
            p_f32(p, "variation").clamp(0.0, 1.0),
            p_f32(p, "complexity").clamp(0.0, 1.0),
            p_seed_or(p, "seed", 1),
        );
        Ok(vec![height(from_world(ctx, |x, y| c.at(x, y)))])
    }
);

/// One crater's shape, its variation drawn from its centre's world position and the seed.
struct CraterShape {
    centre: [f32; 2],
    depth: f32,
    rim: f32,
    radius: f32,
    /// Floor exponent: higher is a flatter floor with steeper walls.
    power: f32,
    /// Where the rim starts to rise, as a share of the radius.
    lip: f32,
    /// Harmonics (k, amplitude of the radius, amplitude of the rim, phases) round the crater.
    waves: [(f32, f32, f32, f32, f32); 3],
    complexity: f32,
    peak: f32,
}

impl CraterShape {
    fn new(
        depth: f32,
        rim: f32,
        radius: f32,
        centre: [f32; 2],
        var: f32,
        complexity: f32,
        seed: u32,
    ) -> Self {
        use tir_core::hash::hash2;
        let (qx, qy) = (centre[0].round() as i32, centre[1].round() as i32);
        let r = |k: u32| 2.0 * hash2(qx, qy, seed.wrapping_mul(0x9e37_79b9) ^ k) - 1.0;
        let mut waves = [(0.0, 0.0, 0.0, 0.0, 0.0); 3];
        for (i, wv) in waves.iter_mut().enumerate() {
            let k = i as u32 * 4 + 10;
            *wv = (
                (i + 2) as f32,
                var * 0.12 * r(k) / (i + 1) as f32,
                var * 0.9 * r(k + 1) / (i + 1) as f32,
                std::f32::consts::PI * r(k + 2),
                std::f32::consts::PI * r(k + 3),
            );
        }
        CraterShape {
            centre,
            depth: depth * (1.0 + var * r(1)),
            rim: rim * (1.0 + var * r(2)),
            radius: radius.max(1.0) * (1.0 + 0.5 * var * r(3)),
            power: 4.0 * (1.0 + var * r(4)),
            lip: 0.6 + 0.5 * var * r(5),
            waves,
            complexity,
            peak: 0.45 * (1.0 + var * r(6)),
        }
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x - self.centre[0], y - self.centre[1]);
        let (mut stretch, mut lift) = (1.0f32, 1.0f32);
        if self.waves.iter().any(|w| w.1 != 0.0 || w.2 != 0.0) {
            let a = dy.atan2(dx);
            for &(k, ar, ah, pr, ph) in &self.waves {
                stretch += ar * (k * a + pr).cos();
                lift += ah * (k * a + ph).cos();
            }
        }
        let d = (dx * dx + dy * dy).sqrt() / (self.radius * stretch);
        let rim = self.rim * lift.max(0.0);
        if d >= 1.0 {
            return rim * (1.0 - smoothstep(1.0, 1.6, d));
        }
        let c = self.complexity;
        // A complex crater: a flat floor out to `f0`, then terraced walls.
        let f0 = 0.45 * c;
        let q = ((d - f0) / (1.0 - f0)).max(0.0);
        let q = if c > 0.0 {
            let x = q * 3.0;
            let stair = (x.floor() + smoothstep(0.25, 0.75, x.fract())) / 3.0;
            q + (stair - q) * 0.6 * c
        } else {
            q
        };
        let floor = -self.depth * (1.0 - q.powf(self.power));
        let lip = rim * smoothstep(self.lip, 1.0, d);
        let peak = c * self.depth * self.peak * (-(d / 0.15).powi(2)).exp();
        floor + lip + peak
    }
}

node!(
    Dome,
    NodeSchema::new("dome", "Dome", "Generate", "A smooth rounded hill.")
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
        )
        .param(ParamSchema::float(
            "x",
            "Centre X",
            "Dome position across the terrain, 0-100 %.",
            Unit::Percent,
            0.0,
            100.0,
            50.0
        ))
        .param(ParamSchema::float(
            "y",
            "Centre Y",
            "Dome position up the terrain, 0-100 %.",
            Unit::Percent,
            0.0,
            100.0,
            50.0
        )),
    |ctx, inputs, p| {
        // A radius under a metre is no dome at all; the schema's own floor is 10 m.
        let (hgt, r) = (p_f32(p, "height"), p_f32(p, "radius").max(1.0));
        let e = ctx.extent;
        let cx = e.origin_m[0] + e.size_m[0] * p_f32(p, "x") / 100.0;
        let cy = e.origin_m[1] + e.size_m[1] * p_f32(p, "y") / 100.0;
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
        "Generate",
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
        "Generate",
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

/// The largest picture Image In will decode: 16384 samples a side and 1 GiB of working
/// memory. Past that, a small crafted file could ask for far more than the machine has.
fn image_limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_image_width = Some(16384);
    l.max_image_height = Some(16384);
    l.max_alloc = Some(1 << 30);
    l
}

/// Decode a picture to grey samples 0..1. The picture's top row stays field row 0, which is
/// how Export Height writes a picture, so an exported height reads back the way it went out
/// (DEM In differs: geographic files start at the north edge and are flipped).
fn decode_grey(path: &std::path::Path) -> anyhow::Result<Field> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    reader.limits(image_limits());
    let img = reader.decode()?;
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
    Ok(Field {
        w,
        h,
        extent: tir_core::Extent::square(1.0),
        data,
    })
}

/// The last picture decoded, so a cook after a slider change does not decode it again.
static IMAGE_CACHE: FileCache<Field> = FileCache::new();

/// Image In: a PNG (8 or 16 bit) read as height. The path is relative to the project.
pub struct ImageIn;
impl NodeImpl for ImageIn {
    fn schema(&self) -> &NodeSchema {
        static S: std::sync::OnceLock<NodeSchema> = std::sync::OnceLock::new();
        S.get_or_init(|| {
            NodeSchema::new("image_in", "Image In", "Input", "Loads a picture as height, dark to light between two heights you choose. The picture's top is where Export Height puts it. 8-bit images give stepped terraces; use 16-bit for smooth height.")
                .beginner()
                .synonyms(&["load", "import", "picture", "png", "heightmap", "file"])
                .output(PinSchema::new("height", DataKind::Height))
                .param(ParamSchema::file("path", "File", "The picture to load (PNG, JPEG or TIFF), kept in the project folder.", &["png", "jpg", "jpeg", "tif", "tiff"]).key())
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
            return Err(CookError::Node(
                "Image In: choose a picture (PNG) in the project folder".into(),
            ));
        }
        let full = crate::util::resolve_project_path(ctx.project_dir, path, "Image In")?;
        let img = IMAGE_CACHE
            .get_or_load(&full, |_| decode_grey(&full))
            .map_err(|e| CookError::Node(format!("Image In: {e}")))?;
        let src = Field {
            extent: ctx.extent,
            ..(*img).clone()
        };
        let out = fit(ctx, &src).map(|v| lo + (hi - lo) * v);
        Ok(vec![height(out)])
    }
}

/// The neighbour offsets of a 5 × 5 chamfer, the half a forward raster sweep looks back on.
const CHAMFER: [(i64, i64); 8] = [
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
    (-2, -1),
    (-1, -2),
    (1, -2),
    (2, -1),
];

/// `f` with no slope steeper than `tan`: the mean of its lowest cover from above and highest
/// from below by cones of that slope (each the max or min over the field of a cone set on every
/// cell), so a slope already gentler is untouched and a steeper one is laid back about its
/// middle. The cones are measured with a 5 × 5 chamfer (16 directions, within 3% of
/// Euclidean) in two raster sweeps, so the cost is linear and the result exact for that metric.
pub(crate) fn avalanche(f: &Field, tan: f32) -> Field {
    let (w, h) = (f.w as i64, f.h as i64);
    let cell = f.extent.metres_per_px(f.w);
    let limit: Vec<f32> = CHAMFER
        .iter()
        .map(|&(dx, dy)| tan * cell * ((dx * dx + dy * dy) as f32).sqrt())
        .collect();
    // `sign` 1: highest field below `f` (cut the brinks); -1: lowest above (fill the toes).
    let sweep = |sign: f32| -> Vec<f32> {
        let mut g = f.data.clone();
        let at = |x: i64, y: i64| (y * w + x) as usize;
        for pass in 0..2 {
            for k in 0..w * h {
                let k = if pass == 0 { k } else { w * h - 1 - k };
                let (x, y) = (k % w, k / w);
                let mut v = g[k as usize];
                for (&(dx, dy), &lim) in CHAMFER.iter().zip(&limit) {
                    let (dx, dy) = if pass == 0 { (dx, dy) } else { (-dx, -dy) };
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    let n = g[at(nx, ny)];
                    v = if sign > 0.0 {
                        v.min(n + lim)
                    } else {
                        v.max(n - lim)
                    };
                }
                g[k as usize] = v;
            }
        }
        g
    };
    let (below, above) = (sweep(1.0), sweep(-1.0));
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: below
            .iter()
            .zip(&above)
            .map(|(a, b)| 0.5 * (a + b))
            .collect(),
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

    fn png16_bytes(w: u32, h: u32, px: &[u16]) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut buf, w, h);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Sixteen);
            let mut wr = enc.write_header().unwrap();
            let bytes: Vec<u8> = px.iter().flat_map(|v| v.to_be_bytes()).collect();
            wr.write_image_data(&bytes).unwrap();
        }
        buf
    }

    #[test]
    fn image_in_keeps_the_top_row_as_row_zero_like_export_height() {
        let dir = tempfile::tempdir().unwrap();
        // Top row black, bottom row white.
        std::fs::write(
            dir.path().join("o.png"),
            png16_bytes(2, 2, &[0, 0, 65535, 65535]),
        )
        .unwrap();
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 2,
            h: 2,
            extent: Extent::square(2.0),
            cancel: &cancel,
            backend: None,
            project_dir: Some(dir.path()),
        };
        let mut p = ImageIn.schema().default_params();
        p.insert("path".into(), tir_core::ParamValue::Text("o.png".into()));
        let out = ImageIn.cook(&ctx, &[], &p).unwrap();
        let f = out[0].field().unwrap();
        assert_eq!((f.get(0, 0), f.get(0, 1)), (0.0, 1000.0));
    }

    #[test]
    fn image_in_asks_for_a_file_and_refuses_a_huge_picture() {
        let dir = tempfile::tempdir().unwrap();
        // 20000 samples wide: over the limit, small on disk.
        std::fs::write(
            dir.path().join("wide.png"),
            png16_bytes(20000, 1, &vec![0; 20000]),
        )
        .unwrap();
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 2,
            h: 2,
            extent: Extent::square(2.0),
            cancel: &cancel,
            backend: None,
            project_dir: Some(dir.path()),
        };
        let mut p = ImageIn.schema().default_params();
        let e = ImageIn.cook(&ctx, &[], &p).unwrap_err().to_string();
        assert!(e.contains("choose a picture"), "{e}");
        p.insert("path".into(), tir_core::ParamValue::Text("wide.png".into()));
        assert!(ImageIn.cook(&ctx, &[], &p).is_err());
    }

    use tir_core::ParamValue;

    fn cook_at(
        node: &dyn NodeImpl,
        n: u32,
        size_m: f32,
        set: &[(&str, ParamValue)],
    ) -> std::sync::Arc<Field> {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent: Extent::square(size_m),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = node.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        let a = node.cook(&ctx, &[], &p).unwrap();
        let b = node.cook(&ctx, &[], &p).unwrap();
        let (a, b) = (a[0].field().unwrap(), b[0].field().unwrap());
        assert!(
            a.data
                .iter()
                .zip(&b.data)
                .all(|(x, y)| x.to_bits() == y.to_bits()),
            "{}: not byte-identical",
            node.schema().type_id
        );
        a.clone()
    }

    fn f(v: f32) -> ParamValue {
        ParamValue::Float(v)
    }

    /// Mean height on a ring of radius `r` about `c`, and how much it varies round the ring.
    fn ring(f: &Field, c: [f32; 2], r: f32) -> (f32, f32) {
        let v: Vec<f32> = (0..90)
            .map(|k| {
                let a = (k as f32 * 4.0).to_radians();
                f.sample_world(c[0] + r * a.cos(), c[1] + r * a.sin())
            })
            .collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt();
        (mean, sd)
    }

    /// Two craters with the same settings in different places, or with another seed, are not
    /// the same stamp: their depth, rim and profile differ, by at most about a fifth, and the
    /// rim is not a perfect circle. Variation 0 gives the settings exactly.
    #[test]
    fn craters_vary_with_place_and_seed() {
        let size = 8000.0;
        let crater = |x: f32, y: f32, seed: i32, var: f32| {
            cook_at(
                &Crater,
                256,
                size,
                &[
                    ("x", f(x)),
                    ("y", f(y)),
                    ("seed", ParamValue::Int(seed)),
                    ("variation", f(var)),
                ],
            )
        };
        let profile = |fl: &Field, x: f32, y: f32| -> Vec<f32> {
            let c = [size * x / 100.0, size * y / 100.0];
            (0..16).map(|k| ring(fl, c, k as f32 * 100.0).0).collect()
        };
        let differ = |a: &[f32], b: &[f32]| {
            a.iter()
                .zip(b)
                .fold(0.0f32, |m, (x, y)| m.max((x - y).abs()))
        };
        let a = crater(30.0, 30.0, 1, 0.2);
        let b = crater(70.0, 65.0, 1, 0.2);
        let (pa, pb) = (profile(&a, 30.0, 30.0), profile(&b, 70.0, 65.0));
        assert!(differ(&pa, &pb) > 12.0, "same stamp in two places: {pa:?}");
        let c = crater(30.0, 30.0, 2, 0.2);
        assert!(
            differ(&pa, &profile(&c, 30.0, 30.0)) > 12.0,
            "the seed changes nothing"
        );
        // Within about a fifth of the 300 m depth.
        for p in [&pa, &pb] {
            assert!(
                p[0] < -300.0 * 0.75 && p[0] > -300.0 * 1.25,
                "floor {}",
                p[0]
            );
        }
        // The rim crest is not the same height all round.
        let (rim, sd) = ring(&a, [2400.0, 2400.0], 1000.0);
        assert!(sd > 0.03 * rim.abs().max(10.0), "rim {rim} ± {sd}");
        // No variation: the bowl exactly as set, round and 300 m deep.
        let exact = crater(30.0, 30.0, 1, 0.0);
        let (floor, sd0) = ring(&exact, [2400.0, 2400.0], 0.0);
        assert!((floor + 300.0).abs() < 1.0 && sd0 < 1e-3);
        assert!(ring(&exact, [2400.0, 2400.0], 700.0).1 < 0.5);
    }

    /// A complex crater has a central peak standing above its floor.
    #[test]
    fn a_complex_crater_has_a_central_peak() {
        let fl = cook_at(
            &Crater,
            256,
            12000.0,
            &[
                ("radius", f(3000.0)),
                ("depth", f(600.0)),
                ("complexity", f(1.0)),
            ],
        );
        let c = [6000.0, 6000.0];
        let centre = ring(&fl, c, 0.0).0;
        let floor = ring(&fl, c, 1000.0).0;
        assert!(centre > floor + 60.0, "peak {centre} over floor {floor}");
        let simple = cook_at(
            &Crater,
            256,
            12000.0,
            &[("radius", f(3000.0)), ("depth", f(600.0))],
        );
        assert!(ring(&simple, c, 0.0).0 < ring(&simple, c, 1000.0).0 + 1.0);
    }
}
