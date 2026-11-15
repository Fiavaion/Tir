//! The foliage bundle: one 16-bit linear density map per layer, a binary instance file and a
//! `foliage.json` manifest tying them to the terrain. The format is documented for importers
//! in `docs/foliage/format.md`; keep the two in step.

use crate::{check_dims, check_import_size, create, write_atomic, write_atomic_with, write_png};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use tir_core::{Extent, Field};

/// The first eight bytes of an instance file.
pub const INSTANCE_MAGIC: [u8; 8] = *b"TIRFOL01";
/// Bytes per instance record: x, y, z, yaw, scale as f32 and the layer as u32, little-endian.
pub const INSTANCE_RECORD_BYTES: usize = 24;
/// Bytes before the first record: magic, then the record count as u64 little-endian.
pub const INSTANCE_HEADER_BYTES: usize = 16;
/// The manifest's `format_version`; bump it when a reader would misread a newer bundle.
pub const FOLIAGE_FORMAT_VERSION: u32 = 1;

/// One placed plant or rock, in Tír world units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FoliageInstance {
    /// World position, metres (x east, y south; the same frame as the heightmap's extent).
    pub x_m: f32,
    pub y_m: f32,
    /// Ground height under the instance, metres.
    pub z_m: f32,
    /// Turn about the vertical axis, degrees counter-clockwise from east, 0..360.
    pub yaw_deg: f32,
    /// Uniform size multiplier (1 = the mesh as modelled).
    pub scale: f32,
    /// The layer's index in the manifest's `layers` (its input slot on the Scatter node).
    pub layer: u32,
}

/// One foliage layer in the manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoliageLayerInfo {
    /// Input slot on the Scatter node, 0-based; instance records refer to it.
    pub index: u32,
    /// The name the user gave the layer (or its kind's name).
    pub name: String,
    /// The layer's kind: conifer, broadleaf, shrubs, grass, flowers, rocks or custom.
    pub kind: String,
    /// Density map file name, relative to the manifest.
    pub map: String,
    /// Minimum distance between two instances of this layer, metres.
    pub spacing_m: f32,
    /// Lower-priority layers keep at least this far from this layer's instances, metres.
    pub clearance_m: f32,
    /// Instances of this layer in the instance file.
    pub instance_count: u64,
}

/// Where the density maps sit and how they are encoded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DensityMaps {
    pub width: u32,
    pub height: u32,
    /// Always "linear16": raw 0..=65535 maps linearly to density 0..=1 (no sRGB, no mips).
    pub encoding: String,
    pub metres_per_pixel: f32,
}

/// The instance file and its record layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstanceFile {
    pub file: String,
    pub count: u64,
    /// Always "tirfol01-le": see [`INSTANCE_MAGIC`] and [`INSTANCE_RECORD_BYTES`].
    pub encoding: String,
    pub header_bytes: u32,
    pub record_bytes: u32,
}

/// `foliage.json`: everything an importer needs to place the maps and instances on the
/// landscape the heightmap export built.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoliageManifest {
    pub generator: String,
    pub format_version: u32,
    /// The world rectangle the maps cover (origin = lower-left corner, metres).
    pub extent: Extent,
    /// Lowest and highest ground height, metres: the same range the heightmap sidecar records.
    pub height_min_m: f32,
    pub height_max_m: f32,
    /// Cells per side of the height field the instances were placed on (and their `z_m`
    /// sampled from); a heightmap pushed at this size puts every instance on its ground.
    pub height_res: [u32; 2],
    /// The Unreal import plan for this terrain (scale, Z scale, location), as in the heightmap
    /// sidecar's `ue`; `None` when written outside a build.
    pub ue: Option<serde_json::Value>,
    pub density_maps: DensityMaps,
    pub layers: Vec<FoliageLayerInfo>,
    pub instances: InstanceFile,
    /// The Scatter node's seed, so a re-scatter elsewhere can draw the same streams.
    pub seed: u32,
}

/// A 0..1 density field to a 16-bit linear greyscale PNG (row 0 = the extent's lower-y edge,
/// north, as in the heightmap PNG).
pub fn export_density_png16(f: &Field, path: &Path) -> Result<()> {
    check_dims(f.w, f.h, f.data.len())?;
    let bytes: Vec<u8> = f
        .data
        .iter()
        .flat_map(|&v| {
            let v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            };
            ((v * 65535.0).round() as u16).to_be_bytes()
        })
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

/// Read a density map written by [`export_density_png16`] back to 0..1.
pub fn import_density_png16(path: &Path, extent: Extent) -> Result<Field> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info()?;
    check_import_size(reader.info().width, reader.info().height)?;
    let mut buf = vec![0; reader.output_buffer_size().context("image too large")?];
    let info = reader.next_frame(&mut buf)?;
    if info.bit_depth != png::BitDepth::Sixteen || info.color_type != png::ColorType::Grayscale {
        bail!("{} is not a 16-bit greyscale density map", path.display());
    }
    let mut field = Field::new(info.width, info.height, extent);
    let (pairs, _) = buf[..info.buffer_size()].as_chunks::<2>();
    for (v, b) in field.data.iter_mut().zip(pairs) {
        *v = u16::from_be_bytes(*b) as f32 / 65535.0;
    }
    Ok(field)
}

/// Write instances as [`INSTANCE_MAGIC`], a u64 count, then one 24-byte little-endian record
/// each (x, y, z, yaw, scale as f32; layer as u32). Atomic.
pub fn write_instances(path: &Path, instances: &[FoliageInstance]) -> Result<()> {
    write_atomic_with(path, |tmp| {
        let mut out = create(tmp)?;
        out.write_all(&INSTANCE_MAGIC)?;
        out.write_all(&(instances.len() as u64).to_le_bytes())?;
        for i in instances {
            for v in [i.x_m, i.y_m, i.z_m, i.yaw_deg, i.scale] {
                out.write_all(&v.to_le_bytes())?;
            }
            out.write_all(&i.layer.to_le_bytes())?;
        }
        out.flush()?;
        Ok(())
    })
}

/// Read an instance file written by [`write_instances`].
pub fn read_instances(path: &Path) -> Result<Vec<FoliageInstance>> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if bytes.len() < INSTANCE_HEADER_BYTES || bytes[..8] != INSTANCE_MAGIC {
        bail!("{} is not a Tír instance file", path.display());
    }
    let count = u64::from_le_bytes(bytes[8..16].try_into().expect("8 bytes"));
    let body = &bytes[INSTANCE_HEADER_BYTES..];
    if Some(body.len() as u64) != count.checked_mul(INSTANCE_RECORD_BYTES as u64) {
        bail!(
            "{} says {count} instances but holds {} bytes of records",
            path.display(),
            body.len()
        );
    }
    let (records, _) = body.as_chunks::<INSTANCE_RECORD_BYTES>();
    Ok(records
        .iter()
        .map(|r| {
            let f = |i: usize| f32::from_le_bytes(r[i * 4..i * 4 + 4].try_into().expect("4"));
            FoliageInstance {
                x_m: f(0),
                y_m: f(1),
                z_m: f(2),
                yaw_deg: f(3),
                scale: f(4),
                layer: u32::from_le_bytes(r[20..24].try_into().expect("4")),
            }
        })
        .collect())
}

pub fn write_manifest(m: &FoliageManifest, path: &Path) -> Result<()> {
    let text = serde_json::to_string_pretty(m)?;
    write_atomic(path, text.as_bytes()).with_context(|| format!("writing {}", path.display()))
}

pub fn read_manifest(path: &Path) -> Result<FoliageManifest> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_png_round_trips_within_one_step() {
        let dir = tempfile::tempdir().unwrap();
        let e = Extent::square(500.0);
        let f = Field::from_fn(37, 21, e, |x, y| ((x * 7 + y * 3) % 50) as f32 / 49.0);
        let p = dir.path().join("d.png");
        export_density_png16(&f, &p).unwrap();
        let back = import_density_png16(&p, e).unwrap();
        assert_eq!((back.w, back.h), (37, 21));
        for (a, b) in f.data.iter().zip(&back.data) {
            assert!((a - b).abs() <= 0.5 / 65535.0 + 1e-7);
        }
    }

    #[test]
    fn instances_round_trip_bit_exact_and_refuse_a_short_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("instances.bin");
        let list: Vec<FoliageInstance> = (0..5)
            .map(|i| FoliageInstance {
                x_m: i as f32 * 1.25,
                y_m: -3.5 + i as f32,
                z_m: 812.0625,
                yaw_deg: 17.0 * i as f32,
                scale: 0.9,
                layer: i % 3,
            })
            .collect();
        write_instances(&p, &list).unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().len() as usize,
            INSTANCE_HEADER_BYTES + 5 * INSTANCE_RECORD_BYTES
        );
        assert_eq!(read_instances(&p).unwrap(), list);
        let bytes = std::fs::read(&p).unwrap();
        std::fs::write(&p, &bytes[..bytes.len() - 1]).unwrap();
        assert!(read_instances(&p).is_err());
    }
}
