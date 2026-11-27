//! Image In: a picture (PNG, JPEG, TIFF or EXR; 8, 16 or 32-bit; grey or colour) as a height
//! and as a mask.
//!
//! The picture is placed in world metres: stretched over the map (the default), or given a
//! size in metres, moved by an offset and turned by an angle. Every cell samples the picture
//! bilinearly at its centre's world position, so the result does not depend on the cook
//! resolution. Outside the picture its edge is stretched, the picture repeats, or nothing is
//! there (black). With the default placement the cook is the plain resample it always was, so
//! saved projects look the same.

use crate::util::*;
use std::path::Path;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

/// The picture files Image In reads (and the canvas takes when one is dropped on it).
pub const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "tif", "tiff", "exr"];

/// How the picture is placed: over the whole map, or at a size in metres.
const PLACEMENTS: [&str; 2] = ["fit to map", "size in metres"];
/// What lies outside the picture.
const EDGES: [&str; 3] = ["stretch edge", "repeat", "empty"];

/// The largest picture Image In will decode: 16384 samples a side and 1 GiB of working
/// memory. Past that, a small crafted file could ask for far more than the machine has.
fn image_limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_image_width = Some(16384);
    l.max_image_height = Some(16384);
    l.max_alloc = Some(1 << 30);
    l
}

/// Rec. 709 luminance of a linear colour.
fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Decode a picture to grey samples, 0..1 for 8 and 16-bit pictures (a float picture keeps
/// its values, which may pass 1). Colour is turned to its brightness. The picture's top row
/// stays field row 0, the north edge at the top of the map, which is how Export Height writes a
/// picture and how DEM In reads a geographic file, so an exported height reads back the way it
/// went out.
pub fn decode_grey(path: &Path) -> anyhow::Result<Field> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    reader.limits(image_limits());
    let img = reader.decode()?;
    let (w, h) = (img.width(), img.height());
    use image::DynamicImage as D;
    let data: Vec<f32> = match img {
        D::ImageLuma16(b) => b.pixels().map(|px| px.0[0] as f32 / 65535.0).collect(),
        D::ImageLumaA16(b) => b.pixels().map(|px| px.0[0] as f32 / 65535.0).collect(),
        img @ (D::ImageRgb16(_) | D::ImageRgba16(_)) => img
            .to_luma16()
            .pixels()
            .map(|px| px.0[0] as f32 / 65535.0)
            .collect(),
        D::ImageRgb32F(b) => b
            .pixels()
            .map(|px| luma(px.0[0], px.0[1], px.0[2]))
            .collect(),
        D::ImageRgba32F(b) => b
            .pixels()
            .map(|px| luma(px.0[0], px.0[1], px.0[2]))
            .collect(),
        other => other
            .to_luma8()
            .pixels()
            .map(|px| px.0[0] as f32 / 255.0)
            .collect(),
    };
    if data.iter().any(|v| !v.is_finite()) {
        anyhow::bail!("the picture holds values that are not numbers (NaN or infinity)");
    }
    Ok(Field {
        w,
        h,
        extent: tir_core::Extent::square(1.0),
        data,
    })
}

/// How far north (−y, the top of the map) the picture's centre is moved. Projects saved before
/// 15 Nov 2026 kept the move along +y, which is south, under `offset_y`.
const OFFSET_NORTH: &str = "offset_north";
const OLD_OFFSET: &str = "offset_y";

fn migrate_image_in(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(v) = p.remove(OLD_OFFSET) {
        p.entry(OFFSET_NORTH.into())
            .or_insert(tir_core::ParamValue::Float(-v.as_f32()));
    }
    p
}

fn migrate_image_in_slider(old: &str) -> Option<tir_core::SliderRename> {
    (old == OLD_OFFSET).then_some(tir_core::SliderRename {
        param: OFFSET_NORTH,
        scale: -1.0,
        offset: 0.0,
        unit: None,
        wrap: None,
    })
}

/// The last picture decoded, so a cook after a slider change does not decode it again.
static IMAGE_CACHE: FileCache<Field> = FileCache::new();

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edges {
    Stretch,
    Repeat,
    Empty,
}

/// Where the picture lies in the world: its centre and size in metres, and its turn.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub centre: [f32; 2],
    pub size: [f32; 2],
    pub degrees: f32,
    pub edges: Edges,
}

/// The placement node params ask for, or `None` for the default (stretched over the map,
/// not moved or turned), which cooks as a plain resample.
fn placement(ctx: &CookCtx, p: &Params) -> Option<Placement> {
    let e = ctx.extent;
    let sized = p_str(p, "placement") == PLACEMENTS[1];
    // North is −y, the top of the map.
    let (dx, dy, deg) = (
        p_f32(p, "offset_x"),
        -p_f32(p, OFFSET_NORTH),
        p_f32(p, "rotation"),
    );
    let edges = match p_str(p, "edges") {
        s if s == EDGES[1] => Edges::Repeat,
        s if s == EDGES[2] => Edges::Empty,
        _ => Edges::Stretch,
    };
    if !sized && dx == 0.0 && dy == 0.0 && deg.rem_euclid(360.0) == 0.0 {
        return None;
    }
    let size = if sized {
        [p_f32(p, "width").max(1.0), p_f32(p, "length").max(1.0)]
    } else {
        e.size_m
    };
    Some(Placement {
        centre: [
            e.origin_m[0] + e.size_m[0] * 0.5 + dx,
            e.origin_m[1] + e.size_m[1] * 0.5 + dy,
        ],
        size,
        degrees: deg,
        edges,
    })
}

/// Bilinear sample of `img` at continuous pixel coordinates, wrapping around its edges.
fn sample_wrapped(img: &Field, px: f32, py: f32) -> f32 {
    let (w, h) = (img.w as i64, img.h as i64);
    let (fx, fy) = (px - 0.5, py - 0.5);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let at = |x: i64, y: i64| img.get(x.rem_euclid(w) as u32, y.rem_euclid(h) as u32);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let a = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
    let b = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
    a * (1.0 - ty) + b * ty
}

/// The picture's grey value at every cell of the cook, placed by `pl`.
pub fn place(img: &Field, ctx: &CookCtx, pl: &Placement) -> Field {
    let e = ctx.extent;
    let (s, c) = pl.degrees.to_radians().sin_cos();
    let (iw, ih) = (img.w as f32, img.h as f32);
    Field::from_fn(ctx.w, ctx.h, e, |x, y| {
        let [wx, wy] = e.world_at(x, y, ctx.w, ctx.h);
        let (dx, dy) = (wx - pl.centre[0], wy - pl.centre[1]);
        // Into the picture's own frame: turn back by its angle (clockwise on the map, with
        // north at the top).
        let u = (dx * c + dy * s) / pl.size[0] + 0.5;
        let v = (-dx * s + dy * c) / pl.size[1] + 0.5;
        match pl.edges {
            Edges::Stretch => img.sample(u * iw, v * ih),
            Edges::Repeat => sample_wrapped(img, u.rem_euclid(1.0) * iw, v.rem_euclid(1.0) * ih),
            Edges::Empty if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) => 0.0,
            Edges::Empty => img.sample(u * iw, v * ih),
        }
    })
}

/// Image In: a picture read as height between two heights, and as a 0–1 mask. The path is
/// relative to the project.
pub struct ImageIn;
impl NodeImpl for ImageIn {
    fn schema(&self) -> &NodeSchema {
        static S: std::sync::OnceLock<NodeSchema> = std::sync::OnceLock::new();
        S.get_or_init(|| {
            let sized = || tir_core::ParamValue::Enum(PLACEMENTS[1].into());
            NodeSchema::new("image_in", "Image In", "Input", "Loads a picture (PNG, JPEG, TIFF or EXR) as height, dark to light between two heights you choose, and as a mask. Place it over the whole map or at a size in metres; drop a picture on the window to add one. Use 16-bit pictures for smooth height.")
                .beginner()
                .synonyms(&["image", "picture", "photo", "load", "import", "heightmap", "png", "jpeg", "tiff", "exr", "stencil", "mask", "texture", "file"])
                .output(PinSchema::new("height", DataKind::Height))
                .output(PinSchema::new("mask", DataKind::Mask))
                .migrate(migrate_image_in)
                .migrate_slider(migrate_image_in_slider)
                .param(ParamSchema::file("path", "File", "The picture to load (PNG, JPEG, TIFF or EXR), kept in the project folder.", &IMAGE_EXTENSIONS).key())
                .param(ParamSchema::float("low", "Black height", "Height of the darkest part of the picture.", Unit::Metres, -5000.0, 9000.0, 0.0))
                .param(ParamSchema::float("high", "White height", "Height of the brightest part of the picture.", Unit::Metres, -5000.0, 9000.0, 1000.0).key())
                .param(ParamSchema::enumeration("placement", "Placement", "Stretch the picture over the whole map, or give it a size in metres.", &PLACEMENTS, 0).group("Placement"))
                .param(ParamSchema::float("width", "Width", "How wide the picture is, east to west.", Unit::Metres, 1.0, 200_000.0, 2000.0).log().group("Placement").when("placement", sized()))
                .param(ParamSchema::float("length", "Length", "How long the picture is, north to south.", Unit::Metres, 1.0, 200_000.0, 2000.0).log().group("Placement").when("placement", sized()))
                .param(ParamSchema::float("offset_x", "Move east", "Moves the picture's centre east (or west, below zero) of the map's centre.", Unit::Metres, -100_000.0, 100_000.0, 0.0).slider(-10_000.0, 10_000.0).group("Placement"))
                .param(ParamSchema::float(OFFSET_NORTH, "Move north", "Moves the picture's centre north, towards the top of the map (or south, below zero), of the map's centre.", Unit::Metres, -100_000.0, 100_000.0, 0.0).slider(-10_000.0, 10_000.0).group("Placement"))
                .param(ParamSchema::float("rotation", "Turn", "Turns the picture clockwise as seen on the map, north at the top (anticlockwise below zero).", Unit::Degrees, -180.0, 180.0, 0.0).group("Placement"))
                .param(ParamSchema::enumeration("edges", "Outside the picture", "What lies past the picture's edges: its edge stretched on, the picture repeated, or nothing (black).", &EDGES, 0).group("Placement"))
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
                "Image In: choose a picture (PNG, JPEG, TIFF or EXR) in the project folder, or drop one on the window".into(),
            ));
        }
        let full = resolve_project_path(ctx.project_dir, path, "Image In")?;
        if !full.is_file() {
            return Err(CookError::Node(format!(
                "Image In: the picture `{path}` is not in the project folder any more; choose it again"
            )));
        }
        let img = IMAGE_CACHE
            .get_or_load(&full, |_| decode_grey(&full))
            .map_err(|e| CookError::Node(format!("Image In: `{path}` could not be read: {e}")))?;
        let grey = match placement(ctx, p) {
            None => fit(
                ctx,
                &Field {
                    extent: ctx.extent,
                    ..(*img).clone()
                },
            ),
            Some(pl) => place(&img, ctx, &pl),
        };
        let mask_out = grey.map(|v| v.clamp(0.0, 1.0));
        let height_out = grey.map(|v| lo + (hi - lo) * v);
        Ok(vec![height(height_out), mask(mask_out)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent, ParamValue};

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

    fn cook_in(
        dir: &Path,
        n: u32,
        size_m: f32,
        set: &[(&str, ParamValue)],
    ) -> Result<Vec<Value>, CookError> {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent: Extent::square(size_m),
            cancel: &cancel,
            backend: None,
            project_dir: Some(dir),
        };
        let mut p = ImageIn.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        ImageIn.cook(&ctx, &[], &p)
    }

    fn text(s: &str) -> ParamValue {
        ParamValue::Text(s.into())
    }
    fn choice(s: &str) -> ParamValue {
        ParamValue::Enum(s.into())
    }

    #[test]
    fn reads_png16_with_a_project_relative_path() {
        let dir = tempfile::tempdir().unwrap();
        let px: Vec<u16> = (0..16u16).map(|i| i * 4369).collect();
        std::fs::write(dir.path().join("h.png"), png16_bytes(4, 4, &px)).unwrap();
        let out = cook_in(dir.path(), 4, 4.0, &[("path", text("h.png"))]).unwrap();
        let f = out[0].field().unwrap();
        assert!((f.get(0, 0) - 0.0).abs() < 1e-3);
        assert!((f.get(3, 3) - 1000.0).abs() < 1.0);
        // The mask is the same picture, 0 to 1.
        let m = out[1].field().unwrap();
        assert_eq!(out[1].kind(), DataKind::Mask);
        assert!((m.get(3, 3) - 1.0).abs() < 1e-6 && m.get(0, 0) == 0.0);
    }

    #[test]
    fn keeps_the_top_row_as_row_zero_like_export_height() {
        let dir = tempfile::tempdir().unwrap();
        // Top row black, bottom row white.
        std::fs::write(
            dir.path().join("o.png"),
            png16_bytes(2, 2, &[0, 0, 65535, 65535]),
        )
        .unwrap();
        let out = cook_in(dir.path(), 2, 2.0, &[("path", text("o.png"))]).unwrap();
        let f = out[0].field().unwrap();
        assert_eq!((f.get(0, 0), f.get(0, 1)), (0.0, 1000.0));
    }

    #[test]
    fn asks_for_a_file_names_a_missing_one_and_refuses_a_huge_picture() {
        let dir = tempfile::tempdir().unwrap();
        let e = cook_in(dir.path(), 2, 2.0, &[]).unwrap_err().to_string();
        assert!(e.contains("choose a picture"), "{e}");
        let e = cook_in(dir.path(), 2, 2.0, &[("path", text("gone.png"))])
            .unwrap_err()
            .to_string();
        assert!(e.contains("gone.png"), "{e}");
        // 20000 samples wide: over the limit, small on disk.
        std::fs::write(
            dir.path().join("wide.png"),
            png16_bytes(20000, 1, &vec![0; 20000]),
        )
        .unwrap();
        let e = cook_in(dir.path(), 2, 2.0, &[("path", text("wide.png"))])
            .unwrap_err()
            .to_string();
        assert!(e.contains("could not be read"), "{e}");
        // Not a picture at all.
        std::fs::write(dir.path().join("junk.png"), b"not a picture").unwrap();
        assert!(cook_in(dir.path(), 2, 2.0, &[("path", text("junk.png"))]).is_err());
    }

    #[test]
    fn reads_8_and_16_bit_grey_and_colour_png_tiff_and_float_exr() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        image::GrayImage::from_pixel(2, 2, image::Luma([255]))
            .save(d.join("g8.png"))
            .unwrap();
        image::ImageBuffer::<image::Luma<u16>, _>::from_pixel(2, 2, image::Luma([32768u16]))
            .save(d.join("g16.tif"))
            .unwrap();
        // Pure green is bright (0.7152 of white).
        image::RgbImage::from_pixel(2, 2, image::Rgb([0, 255, 0]))
            .save(d.join("rgb8.png"))
            .unwrap();
        image::ImageBuffer::<image::Rgb<u16>, _>::from_pixel(2, 2, image::Rgb([0, 65535, 0]))
            .save(d.join("rgb16.png"))
            .unwrap();
        image::Rgb32FImage::from_pixel(2, 2, image::Rgb([0.25f32, 0.25, 0.25]))
            .save(d.join("f32.exr"))
            .unwrap();
        image::RgbImage::from_pixel(2, 2, image::Rgb([128, 128, 128]))
            .save(d.join("photo.jpg"))
            .unwrap();
        let grey = |name: &str| {
            let out = cook_in(d, 2, 2.0, &[("path", text(name))]).unwrap();
            out[1].field().unwrap().get(0, 0)
        };
        assert_eq!(grey("g8.png"), 1.0);
        assert!((grey("g16.tif") - 32768.0 / 65535.0).abs() < 1e-6);
        assert!(
            (grey("rgb8.png") - 0.7152).abs() < 0.01,
            "{}",
            grey("rgb8.png")
        );
        assert!((grey("rgb16.png") - 0.7152).abs() < 0.01);
        assert!((grey("f32.exr") - 0.25).abs() < 1e-3);
        assert!((grey("photo.jpg") - 0.5).abs() < 0.02);
    }

    /// A 2x2 picture: black, white across the top row; white, black below.
    fn checker(d: &Path) {
        std::fs::write(d.join("c.png"), png16_bytes(2, 2, &[0, 65535, 65535, 0])).unwrap();
    }

    #[test]
    fn the_default_placement_cooks_as_it_always_did() {
        let dir = tempfile::tempdir().unwrap();
        checker(dir.path());
        let out = cook_in(dir.path(), 8, 1000.0, &[("path", text("c.png"))]).unwrap();
        let src = decode_grey(&dir.path().join("c.png")).unwrap();
        let old = Field {
            extent: Extent::square(1000.0),
            ..src
        }
        .resampled(8, 8)
        .map(|v| 1000.0 * v);
        assert_eq!(out[0].field().unwrap().data, old.data);
    }

    #[test]
    fn sampling_is_bilinear_and_resolution_independent() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ramp.png"), png16_bytes(2, 1, &[0, 65535])).unwrap();
        // Placed by size (not the default resample), 2 km wide over a 2 km map.
        let set = [
            ("path", text("ramp.png")),
            ("placement", choice(PLACEMENTS[1])),
            ("width", ParamValue::Float(2000.0)),
            ("length", ParamValue::Float(2000.0)),
        ];
        let lo = cook_in(dir.path(), 16, 2000.0, &set).unwrap();
        let hi = cook_in(dir.path(), 64, 2000.0, &set).unwrap();
        let (lo, hi) = (lo[0].field().unwrap(), hi[0].field().unwrap());
        // The same world point gives the same height at either resolution.
        for wx in [600.0, 1000.0, 1300.0] {
            let (a, b) = (lo.sample_world(wx, 1000.0), hi.sample_world(wx, 1000.0));
            assert!((a - b).abs() < 20.0, "{wx}: {a} vs {b}");
        }
        // Halfway between the two pixel centres (500 m and 1500 m) is half height.
        assert!((hi.sample_world(1000.0, 1000.0) - 500.0).abs() < 20.0);
    }

    #[test]
    fn size_offset_and_turn_place_the_picture_in_metres() {
        let dir = tempfile::tempdir().unwrap();
        checker(dir.path());
        // A 400 m picture moved 200 m east and 100 m south (+y, down the map) of a 2 km
        // map's centre.
        let base = [
            ("path", text("c.png")),
            ("placement", choice(PLACEMENTS[1])),
            ("width", ParamValue::Float(400.0)),
            ("length", ParamValue::Float(400.0)),
            ("offset_x", ParamValue::Float(200.0)),
            (OFFSET_NORTH, ParamValue::Float(-100.0)),
            ("edges", choice(EDGES[2])),
        ];
        let out = cook_in(dir.path(), 200, 2000.0, &base).unwrap();
        let m = out[1].field().unwrap();
        // Centre at (1200, 1100); quarters 200 m across. Top-left (low x, low y) black,
        // low-y high-x white, high-y low-x white.
        assert!(m.sample_world(1100.0, 1000.0) < 0.05);
        assert!(m.sample_world(1300.0, 1000.0) > 0.95);
        assert!(m.sample_world(1100.0, 1200.0) > 0.95);
        // Outside: empty.
        assert_eq!(m.sample_world(500.0, 500.0), 0.0);
        // Turned 90° clockwise on the map: the white quarter east of centre moves south of it.
        let mut turned = base.to_vec();
        turned.push(("rotation", ParamValue::Float(90.0)));
        let out = cook_in(dir.path(), 200, 2000.0, &turned).unwrap();
        let t = out[1].field().unwrap();
        // Picture point (+100, -100) (white) goes to world (+100, +100) from the centre.
        assert!(t.sample_world(1300.0, 1200.0) > 0.95);
        // Picture point (-100, -100) (black) goes to world (+100, -100).
        assert!(t.sample_world(1300.0, 1000.0) < 0.05);
    }

    /// An Image In saved before 15 Nov 2026 (`offset_y`, a move towards +y) lands in the same
    /// place, converts once, and a promoted slider follows.
    #[test]
    fn a_picture_moved_along_y_by_an_older_tir_lands_in_the_same_place() {
        let dir = tempfile::tempdir().unwrap();
        checker(dir.path());
        let schema = ImageIn.schema();
        let mut old = Params::new();
        for (k, v) in [
            ("path", text("c.png")),
            ("placement", choice(PLACEMENTS[1])),
            ("width", ParamValue::Float(400.0)),
            ("length", ParamValue::Float(400.0)),
            (OLD_OFFSET, ParamValue::Float(130.5)),
            ("rotation", ParamValue::Float(30.0)),
        ] {
            old.insert(k.into(), v);
        }
        let once = schema.migrate_params(&old);
        assert_eq!(schema.migrate_params(&once), once);
        assert_eq!(once[OFFSET_NORTH], ParamValue::Float(-130.5));
        let opened = schema.normalise_params(&old);
        let set: Vec<(&str, ParamValue)> = opened
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let got = cook_in(dir.path(), 200, 2000.0, &set).unwrap();
        let m = got[1].field().unwrap();
        // The picture's centre is 130.5 m towards +y of the map's: its black quarter (picture
        // point (−100, −100), turned 30° clockwise) lies there.
        let (s, c) = 30f32.to_radians().sin_cos();
        let (px, py) = (-100.0 * c + 100.0 * s, -100.0 * s - 100.0 * c);
        assert!(m.sample_world(1000.0 + px, 1130.5 + py) < 0.05);
        let (px, py) = (100.0 * c + 100.0 * s, 100.0 * s - 100.0 * c);
        assert!(m.sample_world(1000.0 + px, 1130.5 + py) > 0.95);
        let r = schema.migrate_slider_for(OLD_OFFSET).unwrap();
        assert_eq!(
            (r.param, r.range(-500.0, 2000.0)),
            (OFFSET_NORTH, (-2000.0, 500.0))
        );
    }

    #[test]
    fn repeat_tiles_the_picture_and_stretch_carries_its_edge_on() {
        let dir = tempfile::tempdir().unwrap();
        checker(dir.path());
        let set = |edges: &str| {
            vec![
                ("path", text("c.png")),
                ("placement", choice(PLACEMENTS[1])),
                ("width", ParamValue::Float(400.0)),
                ("length", ParamValue::Float(400.0)),
                ("edges", choice(edges)),
            ]
        };
        let rep = cook_in(dir.path(), 200, 2000.0, &set(EDGES[1])).unwrap();
        let r = rep[1].field().unwrap();
        // One picture (400 m) further on, the same value.
        for (x, y) in [(900.0, 900.0), (1100.0, 900.0), (900.0, 1100.0)] {
            let a = r.sample_world(x, y);
            let b = r.sample_world(x + 400.0, y + 800.0);
            assert!((a - b).abs() < 0.02, "{x},{y}: {a} {b}");
        }
        let st = cook_in(dir.path(), 200, 2000.0, &set(EDGES[0])).unwrap();
        let s = st[1].field().unwrap();
        // Far west and south of the picture: its low-x low-y corner (black) carried on.
        assert!(s.sample_world(10.0, 10.0) < 0.05);
        // Far east and south: the white pixel at low y, high x.
        assert!(s.sample_world(1990.0, 10.0) > 0.95);
    }

    #[test]
    fn has_help_and_synonyms_and_cooks_the_same_twice() {
        let s = ImageIn.schema();
        assert!(!s.help.is_empty());
        for word in [
            "image",
            "picture",
            "photo",
            "heightmap",
            "stencil",
            "texture",
        ] {
            assert!(s.synonyms.iter().any(|w| w == word), "{word}");
        }
        let dir = tempfile::tempdir().unwrap();
        checker(dir.path());
        let set = [
            ("path", text("c.png")),
            ("rotation", ParamValue::Float(33.0)),
        ];
        let a = cook_in(dir.path(), 32, 1000.0, &set).unwrap();
        let b = cook_in(dir.path(), 32, 1000.0, &set).unwrap();
        let bits = |v: &Value| -> Vec<u32> {
            v.field()
                .unwrap()
                .data
                .iter()
                .map(|x| x.to_bits())
                .collect()
        };
        assert_eq!(bits(&a[0]), bits(&b[0]));
    }
}
