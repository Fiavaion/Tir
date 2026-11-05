//! Foliage in the viewport and in Play here: Foliage Scatter's instances drawn as instanced
//! placeholder plants and rocks (foliage.wgsl), bind group 3.
//!
//! The instances are binned once, off the UI thread ([`PlantBins::new`]): sorted by layer,
//! then by [`TILE_M`] tile row and column (a stable sort, so the same instances always give
//! byte-identical buffers). Each frame only the tiles within a layer's draw distance of the
//! eye are drawn, one draw per layer and tile row; the vertex shader drops what is still too
//! far and the fragment shader dithers plants out over the last quarter of the distance.

use glam::Vec3;
use std::ops::Range;

/// Layer slots with their own placeholder shape: conifer, broadleaf, shrubs, grass, flowers,
/// rocks (the Foliage Scatter slots' default kinds). Later slots draw as rocks.
pub const PLANT_LAYERS: usize = 6;
/// Side of a binning tile, metres.
pub const TILE_M: f32 = 64.0;
/// Per layer: farthest drawn (m), height (m), half width (m), crossed cards (0 = rock mesh).
pub const PLANT_SHAPES: [[f32; 4]; PLANT_LAYERS] = [
    [3000.0, 14.0, 2.6, 3.0],
    [3000.0, 11.0, 4.0, 3.0],
    [500.0, 1.6, 0.9, 3.0],
    [70.0, 0.45, 0.3, 2.0],
    [60.0, 0.4, 0.22, 2.0],
    [300.0, 0.5, 0.45, 0.0],
];
/// The most instances the viewport draws (anything beyond is dropped when binning).
pub const MAX_PLANTS: usize = 4_000_000;

/// One plant or rock, in world metres (as Foliage Scatter places it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlantInstance {
    pub x_m: f32,
    pub y_m: f32,
    pub yaw_deg: f32,
    pub scale: f32,
    /// Layer slot (0-based).
    pub layer: u32,
}

/// Vertices one instance of `layer` draws.
pub fn vertices_per_plant(layer: usize) -> u32 {
    let cards = PLANT_SHAPES[layer.min(PLANT_LAYERS - 1)][3] as u32;
    if cards == 0 { 24 } else { cards * 6 }
}

/// Instances ready for the GPU, binned by layer and tile.
#[derive(Clone, Debug, PartialEq)]
pub struct PlantBins {
    /// vec4(x, z in the viewport frame, yaw + 8 × layer, scale) per instance.
    pub gpu: Vec<[f32; 4]>,
    tiles: (u32, u32),
    /// Per layer, per tile (row-major): the instance range.
    ranges: Vec<Vec<Range<u32>>>,
}

impl PlantBins {
    /// Bin `plants` over the extent at `origin_m` of size `size_m`. Instances outside it are
    /// dropped. Deterministic: the same instances give the same bins and bytes.
    pub fn new(plants: &[PlantInstance], origin_m: [f32; 2], size_m: [f32; 2]) -> Self {
        let tiles = (
            (size_m[0] / TILE_M).ceil().max(1.0) as u32,
            (size_m[1] / TILE_M).ceil().max(1.0) as u32,
        );
        let tile_of = |x: f32, z: f32| {
            let tx = ((x / TILE_M) as u32).min(tiles.0 - 1);
            let tz = ((z / TILE_M) as u32).min(tiles.1 - 1);
            tz * tiles.0 + tx
        };
        let mut keyed: Vec<(u32, u32, [f32; 4])> = plants
            .iter()
            .filter_map(|p| {
                let (x, z) = (p.x_m - origin_m[0], p.y_m - origin_m[1]);
                if !(x >= 0.0 && z >= 0.0 && x <= size_m[0] && z <= size_m[1]) {
                    return None;
                }
                let layer = (p.layer as usize).min(PLANT_LAYERS - 1) as u32;
                let yaw = p.yaw_deg.to_radians().rem_euclid(std::f32::consts::TAU);
                Some((
                    layer,
                    tile_of(x, z),
                    [x, z, yaw + 8.0 * layer as f32, p.scale.max(0.01)],
                ))
            })
            .take(MAX_PLANTS)
            .collect();
        keyed.sort_by_key(|&(l, t, _)| (l, t));
        let per_layer = (tiles.0 * tiles.1) as usize;
        let mut ranges = vec![vec![0..0; per_layer]; PLANT_LAYERS];
        let mut i = 0usize;
        while i < keyed.len() {
            let (l, t) = (keyed[i].0, keyed[i].1);
            let mut j = i;
            while j < keyed.len() && keyed[j].0 == l && keyed[j].1 == t {
                j += 1;
            }
            ranges[l as usize][t as usize] = i as u32..j as u32;
            i = j;
        }
        PlantBins {
            gpu: keyed.into_iter().map(|(_, _, v)| v).collect(),
            tiles,
            ranges,
        }
    }

    pub fn len(&self) -> usize {
        self.gpu.len()
    }

    pub fn is_empty(&self) -> bool {
        self.gpu.is_empty()
    }

    pub fn bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.gpu)
    }

    /// The instance ranges to draw for an eye at `eye` (viewport frame): per layer, the
    /// tiles within its draw distance, adjacent tiles of a row joined into one range.
    pub fn draws(&self, eye: Vec3) -> Vec<(usize, Range<u32>)> {
        let mut out = Vec::new();
        let (tw, th) = self.tiles;
        for (layer, ranges) in self.ranges.iter().enumerate() {
            let reach = PLANT_SHAPES[layer][0];
            // Too high above everything: the vertical distance alone is beyond reach.
            let x0 = (((eye.x - reach) / TILE_M).floor().max(0.0) as u32).min(tw);
            let x1 = (((eye.x + reach) / TILE_M).floor().max(-1.0) as i64).min(tw as i64 - 1);
            let z0 = (((eye.z - reach) / TILE_M).floor().max(0.0) as u32).min(th);
            let z1 = (((eye.z + reach) / TILE_M).floor().max(-1.0) as i64).min(th as i64 - 1);
            if x1 < 0 || z1 < 0 || x0 >= tw || z0 >= th {
                continue;
            }
            for tz in z0..=z1 as u32 {
                // Nearest point of the row's band to the eye along z.
                let dz = axis_gap(eye.z, tz as f32 * TILE_M);
                let mut run: Option<Range<u32>> = None;
                for tx in x0..=x1 as u32 {
                    let dx = axis_gap(eye.x, tx as f32 * TILE_M);
                    let near = (dx * dx + dz * dz).sqrt() <= reach;
                    let r = &ranges[(tz * tw + tx) as usize];
                    if near && !r.is_empty() {
                        run = Some(match run {
                            Some(cur) if cur.end == r.start => cur.start..r.end,
                            Some(cur) => {
                                out.push((layer, cur));
                                r.clone()
                            }
                            None => r.clone(),
                        });
                    }
                }
                if let Some(cur) = run {
                    out.push((layer, cur));
                }
            }
        }
        out
    }
}

/// Distance from `v` to the tile span `[start, start + TILE_M]` along one axis.
fn axis_gap(v: f32, start: f32) -> f32 {
    (start - v).max(v - start - TILE_M).max(0.0)
}

/// `Foliage` in foliage.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct FoliageU {
    pub layers: [[f32; 4]; 8],
}

impl FoliageU {
    pub fn new() -> Self {
        let mut layers = [PLANT_SHAPES[PLANT_LAYERS - 1]; 8];
        layers[..PLANT_LAYERS].copy_from_slice(&PLANT_SHAPES);
        FoliageU { layers }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plants(n: usize, seed: u32) -> Vec<PlantInstance> {
        let mut s = seed;
        let mut r = move || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as f32 / (1u32 << 24) as f32
        };
        (0..n)
            .map(|_| PlantInstance {
                x_m: 1000.0 + r() * 2000.0,
                y_m: -500.0 + r() * 1500.0,
                yaw_deg: r() * 360.0,
                scale: 0.8 + r() * 0.4,
                layer: (r() * 6.0) as u32,
            })
            .collect()
    }

    #[test]
    fn binning_is_deterministic_and_keeps_every_instance_once() {
        let p = plants(20_000, 3);
        let a = PlantBins::new(&p, [1000.0, -500.0], [2000.0, 1500.0]);
        let b = PlantBins::new(&p, [1000.0, -500.0], [2000.0, 1500.0]);
        assert_eq!(a.bytes(), b.bytes());
        assert_eq!(a.len(), p.len());
        // Every instance lies in exactly one range, and ranges cover the buffer.
        let mut covered = vec![0u8; a.len()];
        for layer in &a.ranges {
            for r in layer {
                for i in r.clone() {
                    covered[i as usize] += 1;
                }
            }
        }
        assert!(covered.iter().all(|&c| c == 1));
        // Out-of-extent instances are dropped.
        let c = PlantBins::new(&p, [0.0, 0.0], [1000.0, 1000.0]);
        assert!(c.is_empty());
    }

    #[test]
    fn only_tiles_within_reach_are_drawn() {
        let p = plants(50_000, 9);
        let bins = PlantBins::new(&p, [1000.0, -500.0], [2000.0, 1500.0]);
        let eye = Vec3::new(700.0, 5.0, 900.0);
        let draws = bins.draws(eye);
        let drawn: usize = draws.iter().map(|(_, r)| r.len()).sum();
        assert!(drawn > 0 && drawn < bins.len());
        // Everything of a layer within its reach is in some drawn range.
        for (i, g) in bins.gpu.iter().enumerate() {
            let layer = (g[2] / 8.0).floor() as usize;
            let d = ((g[0] - eye.x).powi(2) + (g[1] - eye.z).powi(2)).sqrt();
            if d < PLANT_SHAPES[layer][0] {
                assert!(
                    draws
                        .iter()
                        .any(|(l, r)| *l == layer && r.contains(&(i as u32))),
                    "instance {i} at {d} m missing"
                );
            }
        }
    }
}
