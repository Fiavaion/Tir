//! DEM In: real-world elevation files (SRTM `.hgt`, GeoTIFF, ESRI ASCII grid) as a height field.
//!
//! Formats are parsed here with no GDAL: `.hgt` by hand, GeoTIFF with the MIT/Apache `tiff`
//! crate, `.asc` as text. Every reader returns a [`Dem`] with heights in metres, rows in file
//! order (north first), voids filled from neighbours, and the real-world size when known.
//! The node keeps that order: field row 0 is the north edge, the top of the map on screen and
//! the top row of an exported image (north is −y), then stretches the DEM over the project
//! extent. 16-bit PNG heightmaps have no geography; use Image In for those.

use crate::shapes::node;
use crate::util::*;
use std::path::Path;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Value,
};

pub fn register(r: &mut Registry) {
    r.register(DemIn);
}

/// Metres per degree of latitude (mean) and of longitude at the equator.
const M_PER_DEG_LAT: f64 = 111_132.0;
const M_PER_DEG_LON_EQ: f64 = 111_320.0;

/// A decoded elevation grid.
#[derive(Debug, Clone)]
pub struct Dem {
    pub w: u32,
    pub h: u32,
    /// Heights in metres, row 0 = north edge.
    pub data: Vec<f32>,
    /// Real-world width and height in metres, when the file says (or implies) it.
    pub size_m: Option<[f32; 2]>,
    /// How many void/nodata cells were filled.
    pub voids_filled: usize,
}

impl Dem {
    pub fn height_range(&self) -> (f32, f32) {
        self.data
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &v| {
                (lo.min(v), hi.max(v))
            })
    }

    /// One line for the student: size in samples, real-world extent and height range.
    pub fn describe(&self) -> String {
        let (lo, hi) = self.height_range();
        let size = match self.size_m {
            Some([x, y]) => format!("{:.1} km x {:.1} km", x / 1000.0, y / 1000.0),
            None => "unknown real-world size".to_string(),
        };
        format!(
            "{}x{} samples, {size}, heights {lo:.0} to {hi:.0} m, {} voids filled",
            self.w, self.h, self.voids_filled
        )
    }
}

/// Width and height in metres of a lat/long box of `dlon` x `dlat` degrees centred on `lat`.
fn degrees_to_metres(dlon: f64, dlat: f64, lat: f64) -> [f32; 2] {
    [
        (dlon * M_PER_DEG_LON_EQ * lat.to_radians().cos().max(0.01)) as f32,
        (dlat * M_PER_DEG_LAT) as f32,
    ]
}

/// Fill NaN cells from their neighbours, spreading inwards one ring at a time. Returns the
/// number filled. Errors if no cell holds a value.
fn fill_voids(w: usize, h: usize, data: &mut [f32]) -> anyhow::Result<usize> {
    let mut remaining: Vec<usize> = (0..data.len()).filter(|&i| data[i].is_nan()).collect();
    let total = remaining.len();
    if total == data.len() {
        anyhow::bail!("the file has no valid heights");
    }
    while !remaining.is_empty() {
        let mut filled = Vec::new();
        let mut next = Vec::new();
        for &i in &remaining {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let (mut sum, mut n) = (0.0f32, 0u32);
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    let (nx, ny) = (x + dx, y + dy);
                    if (dx, dy) != (0, 0) && nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64 {
                        let v = data[ny as usize * w + nx as usize];
                        if !v.is_nan() {
                            sum += v;
                            n += 1;
                        }
                    }
                }
            }
            if n > 0 {
                filled.push((i, sum / n as f32));
            } else {
                next.push(i);
            }
        }
        for (i, v) in filled {
            data[i] = v;
        }
        remaining = next;
    }
    Ok(total)
}

/// Largest DEM we will load, in samples: about 800 MB as f32, far beyond any student need.
const MAX_SAMPLES: u64 = 200_000_000;

fn check_size(what: &str, samples: u64) -> anyhow::Result<()> {
    if samples > MAX_SAMPLES {
        anyhow::bail!(
            "this {what} is too big to load ({} million samples; the limit is {} million). Crop or downsample it first",
            samples / 1_000_000,
            MAX_SAMPLES / 1_000_000
        );
    }
    Ok(())
}

/// SRTM `.hgt`: big-endian i16, square, -32768 = void. Latitude comes from the file name
/// (`N45E006`); without it the equator is assumed.
pub fn read_hgt(bytes: &[u8], file_name: &str) -> anyhow::Result<Dem> {
    let samples = bytes.len() / 2;
    check_size("elevation tile", samples as u64)?;
    let n = (samples as f64).sqrt().round() as usize;
    if !bytes.len().is_multiple_of(2) || n < 2 || n * n != samples {
        anyhow::bail!(
            "{} bytes is not a square 16-bit .hgt tile (expected 1201x1201 or 3601x3601 samples)",
            bytes.len()
        );
    }
    let mut data: Vec<f32> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| {
            let v = i16::from_be_bytes(*c);
            if v == i16::MIN { f32::NAN } else { v as f32 }
        })
        .collect();
    let voids_filled = fill_voids(n, n, &mut data)?;
    let lat = hgt_tile_lat(file_name).map_or(0.0, |s| s + 0.5);
    Ok(Dem {
        w: n as u32,
        h: n as u32,
        data,
        size_m: Some(degrees_to_metres(1.0, 1.0, lat)),
        voids_filled,
    })
}

/// Southern edge latitude from a name like `N45E006.hgt` or `s12w077.hgt`.
fn hgt_tile_lat(name: &str) -> Option<f64> {
    let stem = Path::new(name).file_stem()?.to_str()?.to_ascii_uppercase();
    let bytes = stem.as_bytes();
    if bytes.len() < 7 || !matches!(bytes[0], b'N' | b'S') {
        return None;
    }
    let deg: f64 = stem.get(1..3)?.parse().ok()?;
    Some(if bytes[0] == b'S' { -deg } else { deg })
}

/// ESRI ASCII grid (`.asc`).
pub fn read_asc(text: &str) -> anyhow::Result<Dem> {
    let mut lines = text.lines();
    let (mut ncols, mut nrows) = (0usize, 0usize);
    let (mut yll, mut cell) = (0.0f64, 0.0f64);
    let mut nodata = -9999.0f64;
    let mut first_data = None;
    let mut y_is_centre = false;
    for _ in 0..6 {
        let Some(line) = lines.next() else { break };
        let mut it = line.split_whitespace();
        let (Some(key), Some(val)) = (it.next(), it.next()) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "ncols" => ncols = val.parse()?,
            "nrows" => nrows = val.parse()?,
            "yllcorner" => yll = val.parse()?,
            "yllcenter" => {
                yll = val.parse()?;
                y_is_centre = true;
            }
            "xllcorner" | "xllcenter" => {}
            "cellsize" => cell = val.parse()?,
            "nodata_value" => nodata = val.parse()?,
            _ => {
                first_data = Some(line);
                break;
            }
        }
    }
    if ncols < 2 || nrows < 2 || cell <= 0.0 {
        anyhow::bail!("not an ESRI ASCII grid (needs ncols, nrows and cellsize)");
    }
    check_size("grid", (ncols as u64).saturating_mul(nrows as u64))?;
    let mut data = Vec::with_capacity(ncols * nrows);
    for line in first_data.into_iter().chain(lines) {
        for tok in line.split_whitespace() {
            let v: f64 = tok.parse()?;
            data.push(if v == nodata { f32::NAN } else { v as f32 });
        }
    }
    if data.len() != ncols * nrows {
        anyhow::bail!(
            "grid has {} values, header says {}",
            data.len(),
            ncols * nrows
        );
    }
    let voids_filled = fill_voids(ncols, nrows, &mut data)?;
    let (wc, hc) = ((ncols as f64) * cell, (nrows as f64) * cell);
    let size_m = if cell < 0.1 && yll.abs() <= 90.0 {
        let south = if y_is_centre { yll - cell / 2.0 } else { yll };
        degrees_to_metres(wc, hc, south + hc / 2.0)
    } else {
        [wc as f32, hc as f32]
    };
    Ok(Dem {
        w: ncols as u32,
        h: nrows as u32,
        data,
        size_m: Some(size_m),
        voids_filled,
    })
}

/// Single-band GeoTIFF (also reads plain TIFF heightmaps; then the size is unknown).
pub fn read_geotiff(bytes: &[u8]) -> anyhow::Result<Dem> {
    use tiff::decoder::{Decoder, DecodingResult};
    use tiff::tags::Tag;
    let mut dec = Decoder::new(std::io::Cursor::new(bytes))?;
    let (w, h) = dec.dimensions()?;
    let channels = match dec.colortype()? {
        tiff::ColorType::Gray(_) => 1,
        tiff::ColorType::GrayA(_) => 2,
        tiff::ColorType::RGB(_) => 3,
        tiff::ColorType::RGBA(_) | tiff::ColorType::CMYK(_) => 4,
        other => anyhow::bail!("unsupported TIFF layout {other:?}"),
    };
    check_size(
        "GeoTIFF",
        (w as u64)
            .saturating_mul(h as u64)
            .saturating_mul(channels as u64),
    )?;
    let nodata: Option<f64> = dec
        .get_tag_ascii_string(Tag::GdalNodata)
        .ok()
        .and_then(|s| s.trim_end_matches('\0').trim().parse().ok());
    let pixel_scale = dec.get_tag_f64_vec(Tag::ModelPixelScaleTag).ok();
    let tiepoint = dec.get_tag_f64_vec(Tag::ModelTiepointTag).ok();
    let geokeys = dec.get_tag_u16_vec(Tag::GeoKeyDirectoryTag).ok();
    let raw: Vec<f64> = match dec.read_image()? {
        DecodingResult::U8(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::U16(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::U32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I8(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I16(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::F32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::F64(v) => v,
        _ => anyhow::bail!("unsupported TIFF sample type"),
    };
    let (w_us, h_us) = (w as usize, h as usize);
    if raw.len() < w_us * h_us * channels {
        anyhow::bail!("TIFF data is shorter than its header says");
    }
    let mut data: Vec<f32> = raw
        .chunks_exact(channels)
        .take(w_us * h_us)
        .map(|px| {
            let v = px[0];
            let bad = !v.is_finite() || v <= -3.0e38 || nodata.map_or(v == -32768.0, |nd| v == nd);
            if bad { f32::NAN } else { v as f32 }
        })
        .collect();
    let voids_filled = fill_voids(w_us, h_us, &mut data)?;

    // GeoKey 1024 GTModelType: 1 projected, 2 geographic. 2052 ProjLinearUnits: metre 9001,
    // foot 9002, US survey foot 9003.
    let (mut model, mut linear_unit) = (None, 9001u16);
    if let Some(k) = &geokeys {
        for e in k.get(4..).unwrap_or(&[]).as_chunks::<4>().0 {
            match e[0] {
                1024 => model = Some(e[3]),
                2052 => linear_unit = e[3],
                _ => {}
            }
        }
    }
    let size_m = pixel_scale.as_deref().and_then(|s| {
        let (sx, sy) = (*s.first()?, *s.get(1)?);
        let geographic = model == Some(2) || (model.is_none() && sx < 0.1);
        Some(if geographic {
            let north = tiepoint
                .as_deref()
                .and_then(|t| t.get(4).copied())
                .unwrap_or(0.0);
            let lat = north - sy * h as f64 / 2.0;
            degrees_to_metres(sx * w as f64, sy * h as f64, lat)
        } else {
            let unit = match linear_unit {
                9002 => 0.3048,
                9003 => 1200.0 / 3937.0,
                _ => 1.0,
            };
            [(sx * w as f64 * unit) as f32, (sy * h as f64 * unit) as f32]
        })
    });
    Ok(Dem {
        w,
        h,
        data,
        size_m,
        voids_filled,
    })
}

/// Read a DEM file, choosing the reader from the extension.
pub fn read_dem(path: &Path) -> anyhow::Result<Dem> {
    read_dem_sized(path, std::fs::metadata(path)?.len())
}

/// The last DEM decoded, so a cook after a slider change does not parse the file again.
static DEM_CACHE: FileCache<Dem> = FileCache::new();

fn read_dem_sized(path: &Path, bytes: u64) -> anyhow::Result<Dem> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match ext.as_str() {
        // At least two bytes a sample (a compressed GeoTIFF is checked from its header).
        "hgt" => {
            check_size("elevation tile", bytes / 2)?;
            read_hgt(&std::fs::read(path)?, name)
        }
        "tif" | "tiff" | "gtif" => read_geotiff(&std::fs::read(path)?),
        "asc" => {
            check_size("grid", bytes / 2)?;
            read_asc(&std::fs::read_to_string(path)?)
        }
        _ => anyhow::bail!("`{name}` is not a .hgt, .tif or .asc file"),
    }
}

/// Turn a DEM into a field over `extent`, north edge first (row 0, −y).
fn to_field(dem: &Dem, extent: tir_core::Extent) -> Field {
    Field {
        w: dem.w,
        h: dem.h,
        extent,
        data: dem.data.clone(),
    }
}

node!(
    DemIn,
    NodeSchema::new(
        "dem_in",
        "DEM In",
        "Input",
        "Loads a real place from an elevation file (.hgt, GeoTIFF or .asc) in metres, stretched over this project's extent. The log line shows the file's true size so you can set the extent to match."
    )
    .synonyms(&["dem", "srtm", "hgt", "geotiff", "tif", "real world", "elevation", "import", "terrain data", "asc"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::text(
        "path",
        "File",
        "Elevation file (.hgt, .tif or .asc), relative to the project folder.",
        ""
    ).key()),
    |ctx, _inputs, p| {
        let path = p_str(p, "path");
        if path.is_empty() {
            return Err(CookError::Node(
                "DEM In: choose a file (.hgt, .tif or .asc) in the project folder".into(),
            ));
        }
        let full = crate::util::resolve_project_path(ctx.project_dir, path, "DEM In")?;
        let dem = DEM_CACHE
            .get_or_load(&full, |bytes| read_dem_sized(&full, bytes))
            .map_err(|e| CookError::Node(format!("DEM In: {e}")))?;
        Ok(vec![height(fit(ctx, &to_field(&dem, ctx.extent)))])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent};

    fn hgt_bytes(n: usize, f: impl Fn(usize, usize) -> i16) -> Vec<u8> {
        (0..n * n)
            .flat_map(|i| f(i % n, i / n).to_be_bytes())
            .collect()
    }

    #[test]
    fn oversized_grids_are_refused_before_allocating() {
        let e = read_asc("ncols 100000\nnrows 100000\ncellsize 1\n").unwrap_err();
        assert!(e.to_string().contains("too big"), "{e}");
    }

    #[test]
    fn a_changed_file_is_decoded_again_and_an_unchanged_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("N10E010.hgt");
        std::fs::write(&path, hgt_bytes(3, |_, _| 100)).unwrap();
        let cache: FileCache<Dem> = FileCache::new();
        let mut loads = 0;
        let mut get = || {
            cache
                .get_or_load(&path, |b| {
                    loads += 1;
                    read_dem_sized(&path, b)
                })
                .unwrap()
        };
        let a = get();
        let b = get();
        assert!(std::sync::Arc::ptr_eq(&a, &b));
        std::fs::write(&path, hgt_bytes(5, |_, _| 200)).unwrap();
        let c = get();
        let w = c.w;
        assert_eq!((w, loads), (5, 2));
    }

    #[test]
    fn hgt_fills_voids_and_sizes_by_latitude() {
        // 5x5 tile, a ramp east, with a void in the middle.
        let b = hgt_bytes(5, |x, y| {
            if (x, y) == (2, 2) {
                i16::MIN
            } else {
                x as i16 * 10
            }
        });
        let dem = read_hgt(&b, "N60E010.hgt").unwrap();
        assert_eq!(dem.voids_filled, 1);
        assert!((dem.data[12] - 20.0).abs() < 1e-3, "{}", dem.data[12]);
        let [x, y] = dem.size_m.unwrap();
        // 60.5 N: x shrinks by cos(lat) ~ 0.492, y does not.
        assert!((x - 111_320.0 * 0.4924).abs() < 100.0, "{x}");
        assert!((y - 111_132.0).abs() < 1.0);
        assert!(read_hgt(&[0u8; 10], "x.hgt").is_err());
    }

    #[test]
    fn hgt_with_only_voids_is_an_error() {
        let b = hgt_bytes(3, |_, _| i16::MIN);
        assert!(read_hgt(&b, "a.hgt").is_err());
    }

    #[test]
    fn asc_reads_nodata_and_projected_size() {
        let txt = "ncols 3\nnrows 2\nxllcorner 500000\nyllcorner 4000000\ncellsize 30\nNODATA_value -9999\n1 2 3\n4 -9999 6\n";
        let dem = read_asc(txt).unwrap();
        assert_eq!(dem.voids_filled, 1);
        assert_eq!(dem.size_m, Some([90.0, 60.0]));
        assert!(dem.data[4] > 1.0 && dem.data[4] < 6.0);
        assert!(read_asc("ncols 3\n").is_err());
    }

    fn write_tif(w: u32, h: u32, data: &[i16], scale: [f64; 3], geographic: bool) -> Vec<u8> {
        use tiff::encoder::{TiffEncoder, colortype::GrayI16};
        use tiff::tags::Tag;
        let mut buf = Vec::new();
        {
            let mut enc = TiffEncoder::new(std::io::Cursor::new(&mut buf)).unwrap();
            let mut img = enc.new_image::<GrayI16>(w, h).unwrap();
            img.encoder()
                .write_tag(Tag::ModelPixelScaleTag, &scale[..])
                .unwrap();
            img.encoder()
                .write_tag(
                    Tag::ModelTiepointTag,
                    &[0.0f64, 0.0, 0.0, 10.0, 60.0, 0.0][..],
                )
                .unwrap();
            let model: u16 = if geographic { 2 } else { 1 };
            img.encoder()
                .write_tag(
                    Tag::GeoKeyDirectoryTag,
                    &[1u16, 1, 0, 1, 1024, 0, 1, model][..],
                )
                .unwrap();
            img.write_data(data).unwrap();
        }
        buf
    }

    #[test]
    fn geotiff_reads_default_nodata_and_projected_size() {
        let data = [100i16, 200, 300, -32768];
        let dem = read_geotiff(&write_tif(2, 2, &data, [30.0, 30.0, 0.0], false)).unwrap();
        assert_eq!(dem.voids_filled, 1);
        assert_eq!(dem.size_m, Some([60.0, 60.0]));
        assert!((dem.data[3] - 200.0).abs() < 1e-3);
    }

    #[test]
    fn geotiff_geographic_uses_latitude() {
        let data = [1i16, 2, 3, 4];
        // 0.5 degree pixels, 2x2 = 1 degree square, top edge 60 N so centre 59.5 N.
        let dem = read_geotiff(&write_tif(2, 2, &data, [0.5, 0.5, 0.0], true)).unwrap();
        let [x, y] = dem.size_m.unwrap();
        assert!((x - 111_320.0 * 0.5075).abs() < 100.0, "{x}");
        assert!((y - 111_132.0).abs() < 1.0);
    }

    /// A DEM read by DEM In, exported as Export Height writes it and read back by Image In
    /// keeps north at the top: the north edge is row 0 of the field (−y, the top of the map
    /// in the viewport's top view) and the top row of the exported picture.
    #[test]
    fn a_dem_exported_and_read_back_keeps_north_at_the_top() {
        let dir = tempfile::tempdir().unwrap();
        // 4 x 4, north row 900 m, falling 200 m a row southwards, and the east column 50 m
        // higher, so a flip either way shows.
        let b = hgt_bytes(4, |x, y| 900 - 200 * y as i16 + if x == 3 { 50 } else { 0 });
        std::fs::write(dir.path().join("N10E010.hgt"), b).unwrap();
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 4,
            h: 4,
            extent: Extent::square(1000.0),
            cancel: &cancel,
            backend: None,
            project_dir: Some(dir.path()),
        };
        let mut p = DemIn.schema().default_params();
        p.insert(
            "path".into(),
            tir_core::ParamValue::Text("N10E010.hgt".into()),
        );
        let dem = DemIn.cook(&ctx, &[], &p).unwrap();
        let f = dem[0].field().unwrap();
        assert_eq!(
            (f.get(0, 0), f.get(3, 0), f.get(0, 3)),
            (900.0, 950.0, 300.0)
        );
        // Exported: the picture's first row is the north edge, its last column the east.
        let (img, side) = tir_io::export_height(f, "png16", &dir.path().join("out"), &[]).unwrap();
        let raw = image::open(&img).unwrap().to_luma16();
        assert!(raw.get_pixel(0, 0).0[0] > raw.get_pixel(0, 3).0[0]);
        assert!(raw.get_pixel(3, 0).0[0] > raw.get_pixel(0, 0).0[0]);
        // Read back by Image In between the exported heights: the same field, north first.
        let mut q = crate::registry()
            .schema("image_in")
            .unwrap()
            .default_params();
        q.insert(
            "path".into(),
            tir_core::ParamValue::Text(img.file_name().unwrap().to_string_lossy().into()),
        );
        q.insert("low".into(), tir_core::ParamValue::Float(side.height_min_m));
        q.insert(
            "high".into(),
            tir_core::ParamValue::Float(side.height_max_m),
        );
        let back = crate::image_in::ImageIn.cook(&ctx, &[], &q).unwrap();
        let g = back[0].field().unwrap();
        for (a, b) in f.data.iter().zip(&g.data) {
            assert!((a - b).abs() < 0.05, "{a} vs {b}");
        }
    }

    #[test]
    fn node_puts_north_up_and_resamples_over_the_extent() {
        let dir = tempfile::tempdir().unwrap();
        // North row (file row 0) is 900 m, south row is 100 m.
        let b = hgt_bytes(3, |_, y| if y == 0 { 900 } else { 100 });
        std::fs::write(dir.path().join("N10E010.hgt"), b).unwrap();
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 3,
            h: 3,
            extent: Extent::square(1000.0),
            cancel: &cancel,
            backend: None,
            project_dir: Some(dir.path()),
        };
        let mut p = DemIn.schema().default_params();
        p.insert(
            "path".into(),
            tir_core::ParamValue::Text("N10E010.hgt".into()),
        );
        let out = DemIn.cook(&ctx, &[], &p).unwrap();
        let f = out[0].field().unwrap();
        // North is the top of the map (row 0, −y), as in the file.
        assert_eq!(f.get(1, 0), 900.0);
        assert_eq!(f.get(1, 2), 100.0);

        p.insert(
            "path".into(),
            tir_core::ParamValue::Text("../escape.hgt".into()),
        );
        assert!(DemIn.cook(&ctx, &[], &p).is_err());
        p.insert("path".into(), tir_core::ParamValue::Text("".into()));
        let e = DemIn.cook(&ctx, &[], &p).unwrap_err().to_string();
        assert!(e.contains("choose a file"), "{e}");
        let reg = crate::registry();
        let s = reg.schema("dem_in").expect("registered");
        assert!(!s.help.is_empty() && !s.synonyms.is_empty());
    }
}
