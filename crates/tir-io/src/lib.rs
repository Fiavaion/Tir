//! Heightfield file export and import with a JSON sidecar.
//!
//! 16-bit formats map a metre range linearly onto raw 0..=65535; the range is
//! recorded in the sidecar so an importer can restore metres. EXR stores the
//! heights as a single f32 channel named "Y".

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use tir_core::{ColourField, Extent, Field};

pub mod foliage;

/// Metadata written next to an exported image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sidecar {
    pub generator: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub extent: Extent,
    /// Metres mapped to raw 0 (exr: actual minimum).
    pub height_min_m: f32,
    /// Metres mapped to raw 65535 (exr: actual maximum).
    pub height_max_m: f32,
    pub encoding: String,
    pub metres_per_pixel: f32,
    pub ue: Option<serde_json::Value>,
    pub attribution: Vec<String>,
}

/// Metres mapped to raw 0 and 65535 for 16-bit formats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeightRange {
    pub lo_m: f32,
    pub hi_m: f32,
}

impl HeightRange {
    fn span(self) -> f32 {
        let s = self.hi_m - self.lo_m;
        if s.abs() < f32::MIN_POSITIVE { 1.0 } else { s }
    }

    fn encode(self, h: f32) -> u16 {
        let t = (h - self.lo_m) / self.span() * 65535.0;
        t.round().clamp(0.0, 65535.0) as u16
    }

    fn decode(self, raw: u16) -> f32 {
        self.lo_m + raw as f32 / 65535.0 * self.span()
    }
}

fn check_dims(w: u32, h: u32, len: usize) -> Result<()> {
    if w == 0 || h == 0 || (w as usize).checked_mul(h as usize) != Some(len) {
        bail!("field is {w}x{h} but holds {len} samples");
    }
    Ok(())
}

/// The most samples an import accepts (16384 x 16384). A file claims its own size, and the
/// field's index arithmetic is 32-bit, so a larger claim is refused before anything is
/// allocated.
pub const MAX_IMPORT_SAMPLES: u64 = 1 << 28;

fn check_import_size(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 {
        bail!("image is {w}x{h}");
    }
    if u64::from(w) * u64::from(h) > MAX_IMPORT_SAMPLES {
        bail!("image is {w}x{h}, larger than the {MAX_IMPORT_SAMPLES} samples Tir imports");
    }
    Ok(())
}

/// Heights must be finite: a NaN or infinity poisons erosion and normalisation downstream.
/// Each non-finite sample becomes the lowest finite one (0 when none is finite).
fn sanitise(f: &mut Field) {
    let lo = f
        .data
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(f32::INFINITY, f32::min);
    let lo = if lo.is_finite() { lo } else { 0.0 };
    for v in &mut f.data {
        if !v.is_finite() {
            *v = lo;
        }
    }
}

/// Write `bytes` to `path` so that a crash, a full disk or a failure part-way never leaves a
/// half file: the bytes go to a temporary file in the same folder, are flushed to disk, then
/// renamed over `path`. On any error the old `path` is untouched and the temporary is removed.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_with(path, |tmp| {
        std::fs::write(tmp, bytes).with_context(|| format!("writing {}", tmp.display()))
    })
}

/// [`write_atomic`] for writers that need a path: `write` fills the temporary file it is given.
pub fn write_atomic_with(path: &Path, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let name = path
        .file_name()
        .with_context(|| format!("{} has no file name", path.display()))?
        .to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let done = (|| -> Result<()> {
        write(&tmp)?;
        // Flush to disk before the rename makes it the real file.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&tmp)
            .and_then(|f| f.sync_all())
            .with_context(|| format!("flushing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        #[cfg(unix)]
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            // Best effort: make the rename itself durable.
            let _ = File::open(dir).and_then(|d| d.sync_all());
        }
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

fn create(path: &Path) -> Result<BufWriter<File>> {
    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    Ok(BufWriter::new(file))
}

fn write_png(
    path: &Path,
    w: u32,
    h: u32,
    ct: png::ColorType,
    bd: png::BitDepth,
    data: &[u8],
) -> Result<()> {
    write_atomic_with(path, |tmp| {
        let mut enc = png::Encoder::new(create(tmp)?, w, h);
        enc.set_color(ct);
        enc.set_depth(bd);
        let mut writer = enc.write_header()?;
        writer.write_image_data(data)?;
        writer.finish()?;
        Ok(())
    })
}

/// 16-bit grayscale PNG (big-endian samples per the PNG spec).
pub fn export_png16(f: &Field, range: HeightRange, path: &Path) -> Result<()> {
    check_dims(f.w, f.h, f.data.len())?;
    let bytes: Vec<u8> = f
        .data
        .iter()
        .flat_map(|&v| range.encode(v).to_be_bytes())
        .collect();
    write_png(
        path,
        f.w,
        f.h,
        png::ColorType::Grayscale,
        png::BitDepth::Sixteen,
        &bytes,
    )
}

/// Raw little-endian u16, row-major, no header.
pub fn export_r16(f: &Field, range: HeightRange, path: &Path) -> Result<()> {
    check_dims(f.w, f.h, f.data.len())?;
    let bytes: Vec<u8> = f
        .data
        .iter()
        .flat_map(|&v| range.encode(v).to_le_bytes())
        .collect();
    write_atomic_with(path, |tmp| {
        let mut out = create(tmp)?;
        out.write_all(&bytes)?;
        out.flush()?;
        Ok(())
    })
}

/// Single f32 channel named "Y", uncompressed so values are bit-exact.
pub fn export_exr(f: &Field, path: &Path) -> Result<()> {
    use exr::prelude::*;
    check_dims(f.w, f.h, f.data.len())?;
    let w = f.w as usize;
    let channels = SpecificChannels::build()
        .with_channel("Y")
        .with_pixel_fn(|pos: Vec2<usize>| (f.data[pos.y() * w + pos.x()],));
    let mut image = Image::from_channels((w, f.h as usize), channels);
    image.layer_data.encoding.compression = Compression::Uncompressed;
    write_atomic_with(path, |tmp| {
        image
            .write()
            .to_file(tmp)
            .with_context(|| format!("writing {}", path.display()))
    })
}

/// 0..1 mask to 8-bit grayscale PNG.
pub fn export_mask_png8(f: &Field, path: &Path) -> Result<()> {
    let bytes: Vec<u8> = f
        .data
        .iter()
        .map(|&v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect();
    export_gray8(f.w, f.h, &bytes, path)
}

/// Row-major 8-bit grayscale pixels to PNG (weightmaps).
pub fn export_gray8(w: u32, h: u32, bytes: &[u8], path: &Path) -> Result<()> {
    check_dims(w, h, bytes.len())?;
    write_png(
        path,
        w,
        h,
        png::ColorType::Grayscale,
        png::BitDepth::Eight,
        bytes,
    )
}

/// Linear 0..1 to sRGB 0..1 (the exact curve, with its linear toe; not a 2.2 power).
pub fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Linear RGBA f32 to sRGB RGBA8: the sRGB curve on rgb, alpha linear.
pub fn export_colour_png8(c: &ColourField, path: &Path) -> Result<()> {
    check_dims(c.w, c.h, c.data.len())?;
    let enc = |v: f32, srgb: bool| {
        let v = if srgb {
            linear_to_srgb(v)
        } else {
            v.clamp(0.0, 1.0)
        };
        (v * 255.0).round() as u8
    };
    let bytes: Vec<u8> = c
        .data
        .iter()
        .flat_map(|p| {
            [
                enc(p[0], true),
                enc(p[1], true),
                enc(p[2], true),
                enc(p[3], false),
            ]
        })
        .collect();
    write_png(
        path,
        c.w,
        c.h,
        png::ColorType::Rgba,
        png::BitDepth::Eight,
        &bytes,
    )
}

pub fn write_sidecar(s: &Sidecar, path: &Path) -> Result<()> {
    let text = serde_json::to_string_pretty(s)?;
    write_atomic(path, text.as_bytes()).with_context(|| format!("writing {}", path.display()))
}

pub fn read_sidecar(path: &Path) -> Result<Sidecar> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

/// Import an 8 or 16-bit PNG (gray, gray+alpha, RGB or RGBA; the first channel
/// is used). Returns the field and the source bit depth.
pub fn import_png(path: &Path, range: HeightRange, extent: Extent) -> Result<(Field, u8)> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info()?;
    check_import_size(reader.info().width, reader.info().height)?;
    let mut buf = vec![0; reader.output_buffer_size().context("image too large")?];
    let info = reader.next_frame(&mut buf)?;
    let (depth, bpc) = match info.bit_depth {
        png::BitDepth::Eight => (8u8, 1usize),
        png::BitDepth::Sixteen => (16u8, 2usize),
        other => bail!("unsupported PNG bit depth {other:?}"),
    };
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => bail!("indexed PNG is not a heightmap"),
    };
    let (w, h) = (info.width, info.height);
    let stride = channels * bpc;
    let data = buf[..info.buffer_size()]
        .chunks_exact(stride)
        .map(|px| {
            range.decode(if bpc == 2 {
                u16::from_be_bytes([px[0], px[1]])
            } else {
                // Spread 8-bit onto the full 16-bit span.
                px[0] as u16 * 257
            })
        })
        .collect();
    let mut field = Field::from_data(w, h, extent, data)?;
    sanitise(&mut field);
    Ok((field, depth))
}

pub fn import_r16(
    path: &Path,
    w: u32,
    h: u32,
    range: HeightRange,
    extent: Extent,
) -> Result<Field> {
    check_import_size(w, h)?;
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let expect = w as usize * h as usize * 2;
    if bytes.len() != expect {
        bail!(
            "{} is {} bytes, expected {expect} for {w}x{h}",
            path.display(),
            bytes.len()
        );
    }
    let (pairs, _) = bytes.as_chunks::<2>();
    let data = pairs
        .iter()
        .map(|b| range.decode(u16::from_le_bytes(*b)))
        .collect();
    let mut field = Field::from_data(w, h, extent, data)?;
    sanitise(&mut field);
    Ok(field)
}

/// Refuse an EXR whose header says it is bigger than Tír imports, before any pixel is
/// decoded (a crafted or huge file would otherwise be read whole into memory first).
fn check_exr_header(path: &Path) -> Result<()> {
    let meta = exr::meta::MetaData::read_from_file(path, false)
        .with_context(|| format!("reading {}", path.display()))?;
    for h in &meta.headers {
        let (w, hh) = (h.layer_size.width() as u32, h.layer_size.height() as u32);
        check_import_size(w, hh)?;
        // Every channel is read in, each sample widened to f32 (4 bytes): the whole file in
        // memory must fit what one image of the largest size Tír imports takes.
        let pixels = u64::from(w) * u64::from(hh);
        let stored: u64 = h
            .channels
            .list
            .iter()
            .map(|c| c.sample_type.bytes_per_sample() as u64)
            .sum();
        let decoded = pixels * 4 * h.channels.list.len() as u64;
        let limit = MAX_IMPORT_SAMPLES * 4;
        if decoded.max(pixels * stored) > limit {
            bail!(
                "image is {w}x{hh} with {} channels ({} MB once read), larger than the {} MB \
                 Tir imports",
                h.channels.list.len(),
                decoded >> 20,
                limit >> 20
            );
        }
    }
    Ok(())
}

/// Reads the first channel of the first layer as f32.
pub fn import_exr(path: &Path, extent: Extent) -> Result<Field> {
    use exr::prelude::*;
    check_exr_header(path)?;
    let image = read_first_flat_layer_from_file(path)
        .with_context(|| format!("reading {}", path.display()))?;
    let layer = image.layer_data;
    let (w, h) = (layer.size.width() as u32, layer.size.height() as u32);
    check_import_size(w, h)?;
    let ch = layer
        .channel_data
        .list
        .first()
        .context("EXR has no channels")?;
    let mut field = Field::from_data(w, h, extent, ch.sample_data.values_as_f32().collect())?;
    sanitise(&mut field);
    Ok(field)
}

/// Named EXR channels (`R`, `G`, …), each row-major.
pub type ExrChannels = Vec<(String, Vec<f32>)>;

/// Every channel of the first flat layer of an EXR, by name, with the image size.
pub fn import_exr_channels(path: &Path) -> Result<(u32, u32, ExrChannels)> {
    use exr::prelude::*;
    check_exr_header(path)?;
    let image = read_first_flat_layer_from_file(path)
        .with_context(|| format!("reading {}", path.display()))?;
    let layer = image.layer_data;
    let (w, h) = (layer.size.width() as u32, layer.size.height() as u32);
    let mut out = Vec::new();
    for ch in &layer.channel_data.list {
        let data: Vec<f32> = ch.sample_data.values_as_f32().collect();
        check_dims(w, h, data.len())?;
        out.push((ch.name.to_string(), data));
    }
    Ok((w, h, out))
}

/// Same stem as the image, extension replaced with `.json`.
pub fn sidecar_path(image_path: &Path) -> PathBuf {
    image_path.with_extension("json")
}

/// Export with an automatic range (field min/max) and write the sidecar.
pub fn export_height(
    f: &Field,
    format: &str,
    path_no_ext: &Path,
    attribution: &[String],
) -> Result<(PathBuf, Sidecar)> {
    let (lo, hi) = f.min_max();
    let (lo, hi) = if lo.is_finite() { (lo, hi) } else { (0.0, 0.0) };
    let range = HeightRange {
        lo_m: lo,
        hi_m: if hi > lo { hi } else { lo + 1.0 },
    };
    let (ext, encoding) = match format {
        "png16" => ("png", "linear16"),
        "r16" => ("r16", "linear16"),
        "exr" => ("exr", "float32"),
        other => bail!("unknown height format {other:?} (expected png16, r16 or exr)"),
    };
    let mut name = path_no_ext.as_os_str().to_owned();
    name.push(".");
    name.push(ext);
    let img = PathBuf::from(name);
    let (min_m, max_m) = match format {
        "exr" => (lo, hi),
        _ => (range.lo_m, range.hi_m),
    };
    match format {
        "png16" => export_png16(f, range, &img)?,
        "r16" => export_r16(f, range, &img)?,
        _ => export_exr(f, &img)?,
    }
    let sidecar = Sidecar {
        generator: format!("tir {}", env!("CARGO_PKG_VERSION")),
        format: format.to_string(),
        width: f.w,
        height: f.h,
        extent: f.extent,
        height_min_m: min_m,
        height_max_m: max_m,
        encoding: encoding.to_string(),
        metres_per_pixel: f.extent.metres_per_px(f.w),
        ue: None,
        attribution: attribution.to_vec(),
    };
    write_sidecar(&sidecar, &sidecar_path(&img))?;
    Ok((img, sidecar))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp() -> Field {
        let e = Extent::square(160.0);
        Field::from_fn(16, 8, e, |x, y| {
            -120.0 + (x + y * 16) as f32 / 127.0 * 3120.0
        })
    }

    fn max_err(a: &Field, b: &Field) -> f32 {
        a.data
            .iter()
            .zip(&b.data)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn png16_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.png");
        let f = ramp();
        let (lo, hi) = f.min_max();
        let r = HeightRange { lo_m: lo, hi_m: hi };
        export_png16(&f, r, &p).unwrap();
        let (g, depth) = import_png(&p, r, f.extent).unwrap();
        assert_eq!(depth, 16);
        assert_eq!((g.w, g.h), (16, 8));
        assert!(max_err(&f, &g) <= (hi - lo) / 65535.0 + 1e-3);
    }

    #[test]
    fn r16_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.r16");
        let f = ramp();
        let (lo, hi) = f.min_max();
        let r = HeightRange { lo_m: lo, hi_m: hi };
        export_r16(&f, r, &p).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 16 * 8 * 2);
        let g = import_r16(&p, 16, 8, r, f.extent).unwrap();
        assert!(max_err(&f, &g) <= (hi - lo) / 65535.0 + 1e-3);
    }

    #[test]
    fn exr_round_trip_is_exact() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.exr");
        let f = ramp();
        export_exr(&f, &p).unwrap();
        let g = import_exr(&p, f.extent).unwrap();
        assert_eq!((g.w, g.h), (16, 8));
        assert_eq!(f.data, g.data);
    }

    /// Reviewer's probe: a size within the sample limit is still too much with several
    /// channels, each read in as f32. The header's channels count.
    #[test]
    fn an_exr_with_many_channels_is_measured_by_all_of_them() {
        use exr::prelude::*;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rgb.exr");
        Image::from_channels(
            (4usize, 4usize),
            SpecificChannels::rgb(|_: Vec2<usize>| (0.5f32, 0.5f32, 0.5f32)),
        )
        .write()
        .to_file(&p)
        .unwrap();
        // 10000² is under the sample limit for one channel, but not for three.
        let mut b = std::fs::read(&p).unwrap();
        for name in [&b"dataWindow\0box2i\0"[..], &b"displayWindow\0box2i\0"[..]] {
            let at = b
                .windows(name.len())
                .position(|w| w == name)
                .expect("the window attribute")
                + name.len()
                + 4;
            for (i, v) in [0i32, 0, 9_999, 9_999].iter().enumerate() {
                b[at + i * 4..at + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        std::fs::write(&p, &b).unwrap();
        const { assert!(10_000u64 * 10_000 < MAX_IMPORT_SAMPLES) };
        for e in [
            import_exr(&p, Extent::default()).unwrap_err(),
            import_exr_channels(&p).unwrap_err(),
        ] {
            assert!(format!("{e:#}").contains("3 channels"), "{e:#}");
        }
    }

    /// An EXR whose header claims a huge image is refused from the header, before decoding.
    #[test]
    fn an_exr_claiming_a_huge_size_is_refused_before_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.exr");
        export_exr(&ramp(), &p).unwrap();
        // dataWindow and displayWindow are box2i: name, type, size 16, then xMin yMin xMax yMax.
        let mut b = std::fs::read(&p).unwrap();
        for name in [&b"dataWindow\0box2i\0"[..], &b"displayWindow\0box2i\0"[..]] {
            let at = b
                .windows(name.len())
                .position(|w| w == name)
                .expect("the window attribute")
                + name.len()
                + 4;
            for (i, v) in [0i32, 0, 39_999, 39_999].iter().enumerate() {
                b[at + i * 4..at + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        std::fs::write(&p, &b).unwrap();
        for e in [
            import_exr(&p, Extent::default()).unwrap_err(),
            import_exr_channels(&p).unwrap_err(),
        ] {
            assert!(format!("{e:#}").contains("larger than"), "{e:#}");
        }
    }

    #[test]
    fn export_height_writes_image_and_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let f = ramp();
        let (lo, hi) = f.min_max();
        for fmt in ["png16", "r16", "exr"] {
            let (img, sc) =
                export_height(&f, fmt, &dir.path().join(format!("t_{fmt}")), &["x".into()])
                    .unwrap();
            assert!(img.exists());
            let back = read_sidecar(&sidecar_path(&img)).unwrap();
            assert_eq!(back, sc);
            assert_eq!(back.format, fmt);
            assert_eq!((back.width, back.height), (16, 8));
            assert_eq!(back.extent, f.extent);
            assert_eq!((back.height_min_m, back.height_max_m), (lo, hi));
            assert_eq!(back.attribution, vec!["x".to_string()]);
        }
    }

    #[test]
    fn flat_field_gets_nonzero_range() {
        let dir = tempfile::tempdir().unwrap();
        let f = Field::from_fn(4, 4, Extent::square(4.0), |_, _| 5.0);
        let (_, sc) = export_height(&f, "r16", &dir.path().join("flat"), &[]).unwrap();
        assert_eq!((sc.height_min_m, sc.height_max_m), (5.0, 6.0));
    }

    #[test]
    fn png8_import_reports_depth_8() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.png");
        let f = Field::from_fn(8, 8, Extent::square(8.0), |x, _| x as f32 / 7.0);
        export_mask_png8(&f, &p).unwrap();
        let r = HeightRange {
            lo_m: 0.0,
            hi_m: 1.0,
        };
        let (g, depth) = import_png(&p, r, f.extent).unwrap();
        assert_eq!(depth, 8);
        assert!(max_err(&f, &g) < 1.0 / 255.0);
    }

    #[test]
    fn colour_png8_is_rgba() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.png");
        let c = ColourField::from_fn(5, 3, Extent::square(5.0), |_, _| [0.5, 0.25, 1.0, 0.5]);
        export_colour_png8(&c, &p).unwrap();
        let img = image::open(&p).unwrap();
        assert_eq!((img.width(), img.height()), (5, 3));
        assert_eq!(img.color().channel_count(), 4);
        let px = img.to_rgba8().get_pixel(0, 0).0;
        assert_eq!(px[3], 128);
        assert_eq!(px[2], 255);
        // The sRGB curve, not a 2.2 power (which gives 136 here).
        assert_eq!(px[1], 137);
    }

    #[test]
    fn colour_png8_keeps_the_srgb_toe_in_the_darkest_tones() {
        // Linear 0.002 is 7 on the sRGB curve; a 2.2 power lifts it to 15.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("dark.png");
        let c = ColourField::from_fn(2, 2, Extent::square(2.0), |_, _| [0.002, 0.0, 1.0, 1.0]);
        export_colour_png8(&c, &p).unwrap();
        let px = image::open(&p).unwrap().to_rgba8().get_pixel(0, 0).0;
        assert_eq!(px, [7, 0, 255, 255]);
    }

    fn folder_names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_failed_atomic_write_leaves_the_old_file_and_no_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("graph.toml");
        write_atomic(&p, b"old").unwrap();
        let err = write_atomic_with(&p, |tmp| {
            std::fs::write(tmp, b"half a fi")?;
            bail!("disk full")
        })
        .unwrap_err();
        assert!(format!("{err:#}").contains("disk full"));
        assert_eq!(std::fs::read(&p).unwrap(), b"old");
        assert_eq!(folder_names(dir.path()), ["graph.toml"]);
        write_atomic(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        assert_eq!(folder_names(dir.path()), ["graph.toml"]);
    }

    #[test]
    fn a_failed_image_export_writes_no_sidecar_and_leaves_no_temporary() {
        let dir = tempfile::tempdir().unwrap();
        // The image's target is a folder, so the final rename fails.
        std::fs::create_dir(dir.path().join("out.png")).unwrap();
        let f = ramp();
        assert!(export_height(&f, "png16", &dir.path().join("out"), &[]).is_err());
        assert_eq!(folder_names(dir.path()), ["out.png"]);
    }

    #[test]
    fn a_successful_export_leaves_only_the_image_and_its_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let (img, _) = export_height(&ramp(), "r16", &dir.path().join("h"), &[]).unwrap();
        assert!(img.exists());
        assert_eq!(folder_names(dir.path()), ["h.json", "h.r16"]);
    }

    #[test]
    fn non_finite_exr_samples_import_as_the_lowest_finite_height() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("n.exr");
        let mut f = Field::new(4, 2, Extent::square(4.0));
        f.data = vec![
            5.0,
            f32::NAN,
            2.0,
            f32::INFINITY,
            7.0,
            f32::NEG_INFINITY,
            3.0,
            9.0,
        ];
        export_exr(&f, &p).unwrap();
        let g = import_exr(&p, f.extent).unwrap();
        assert!(g.data.iter().all(|v| v.is_finite()));
        assert_eq!(g.data[1], 2.0);
        assert_eq!(g.data[5], 2.0);
        // Nothing finite at all: zero.
        let mut all_bad = Field::new(2, 1, Extent::square(2.0));
        all_bad.data = vec![f32::NAN, f32::INFINITY];
        sanitise(&mut all_bad);
        assert_eq!(all_bad.data, [0.0, 0.0]);
    }

    #[test]
    fn an_import_that_claims_too_many_samples_is_refused_before_allocating() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.r16");
        std::fs::write(&p, [0u8; 4]).unwrap();
        let r = HeightRange {
            lo_m: 0.0,
            hi_m: 1.0,
        };
        let err = import_r16(&p, 70_000, 70_000, r, Extent::square(1.0)).unwrap_err();
        assert!(format!("{err:#}").contains("larger than"), "{err:#}");
        assert!(check_dims(70_000, 70_000, 4).is_err());
    }
}
