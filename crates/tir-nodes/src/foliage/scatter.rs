//! Foliage Scatter: places each layer's instances from its density, the same way at any
//! resolution and in any tile.
//!
//! Each layer has a world-anchored lattice whose cell is `spacing / (1 − jitter)`; every cell
//! holds one candidate jittered inside the central `jitter` share of the cell, so two
//! candidates of a layer are never closer than `spacing`. A candidate is kept when its hash is
//! below the density there (times an optional low-frequency clumping pattern), then dropped if
//! it stands within the clearance of a kept instance of a higher-priority layer, looked up in
//! that layer's lattice cells around it. Every random draw hashes the candidate's world cell,
//! the layer and the node seed (never a tile or thread index), and each layer is worked out
//! over the region widened by the clearances that can reach into it, so a tile places exactly
//! the instances the whole map places inside that tile. Clumping modulates density with
//! gradient noise, the "density modulated by low-frequency noise" option in the research notes
//! (after Neyman–Scott clustering as used by scatter tools).

use super::{FoliageInstance, LAYER_SLOTS, slot_param, slot_pin};
use crate::noise::gradient;
use crate::shapes::node;
use crate::util::*;
use rayon::prelude::*;
use std::collections::HashMap;

/// A layer's kept instances by lattice cell (one candidate per cell), world position.
type Placed = HashMap<(i32, i32), (f32, f32)>;
use tir_core::hash::{hash_u32, hash2};
use tir_core::{
    CancelToken, CookCtx, CookError, DataKind, Extent, Field, NodeImpl, NodeSchema, ParamSchema,
    Params, PinSchema, Unit, Value,
};

pub const FOLIAGE_SCATTER: &str = "foliage_scatter";

/// Default minimum spacing per slot (metres): conifer, broadleaf, shrubs, grass, flowers, rocks.
const SPACINGS: [f32; LAYER_SLOTS] = [3.0, 4.0, 1.5, 1.0, 1.5, 2.0];
/// Default clearance per slot (metres): room kept clear around a trunk or bush for the layers
/// below it.
const CLEARANCES: [f32; LAYER_SLOTS] = [2.0, 2.0, 0.5, 0.0, 0.0, 0.0];
/// The most lattice cells one layer may visit in one cook (a guard against a tiny spacing on a
/// huge map).
const MAX_CELLS_PER_LAYER: f64 = 4.0e8;

fn schema() -> NodeSchema {
    let mut s = NodeSchema::new(
        FOLIAGE_SCATTER,
        "Foliage Scatter",
        "Foliage",
        "Places every plant and rock from the layer densities, the same way each time, ready to send to Unreal.",
    )
    .synonyms(&[
        "instances",
        "scatter",
        "place trees",
        "distribute",
        "spawn",
        "plant",
        "populate",
        "foliage export",
    ])
    .input(PinSchema::new("height", DataKind::Height));
    for i in 0..LAYER_SLOTS {
        s = s.input(PinSchema::optional(slot_pin(i), DataKind::Mask));
    }
    s = s.output(PinSchema::new("preview", DataKind::Mask));
    for (i, sp) in SPACINGS.iter().enumerate() {
        let mut p = ParamSchema::float(
            &slot_param("spacing", i),
            &format!("Layer {} spacing", i + 1),
            &format!("The closest two instances of layer {} may stand.", i + 1),
            Unit::Metres,
            0.2,
            200.0,
            *sp,
        )
        .log()
        .slider(0.5, 30.0)
        .group("Spacing");
        if i == 0 {
            p = p.key();
        }
        s = s.param(p);
    }
    for (i, c) in CLEARANCES.iter().enumerate() {
        s = s.param(
            ParamSchema::float(
                &slot_param("clearance", i),
                &format!("Layer {} clearance", i + 1),
                &format!(
                    "Lower layers keep at least this far from each instance of layer {}.",
                    i + 1
                ),
                Unit::Metres,
                0.0,
                50.0,
                *c,
            )
            .slider(0.0, 10.0)
            .group("Clearance"),
        );
    }
    s.param(
        ParamSchema::float(
            "clumping",
            "Clumping",
            "Gathers instances into groves and patches instead of an even spread.",
            Unit::Ratio,
            0.0,
            1.0,
            0.3,
        )
        .key(),
    )
    .param(
        ParamSchema::float(
            "clump_size_m",
            "Clump size",
            "Typical width of the groves and patches.",
            Unit::Metres,
            2.0,
            5000.0,
            80.0,
        )
        .log()
        .slider(5.0, 500.0)
        .group("Variation"),
    )
    .param(
        ParamSchema::float(
            "scale_min",
            "Smallest size",
            "Smallest instance size, as a multiple of the mesh's own size.",
            Unit::Ratio,
            0.1,
            10.0,
            0.8,
        )
        .slider(0.2, 2.0)
        .group("Variation"),
    )
    .param(
        ParamSchema::float(
            "scale_max",
            "Largest size",
            "Largest instance size, as a multiple of the mesh's own size.",
            Unit::Ratio,
            0.1,
            10.0,
            1.2,
        )
        .slider(0.2, 2.0)
        .group("Variation"),
    )
    .param(
        ParamSchema::float(
            "jitter",
            "Irregularity",
            "How far instances wander from an even grid (0 = rows, 0.9 = nearly random).",
            Unit::Ratio,
            0.0,
            0.9,
            0.5,
        )
        .advanced(),
    )
    .param(
        ParamSchema {
            unit: Unit::Count,
            ..ParamSchema::int(
                "max_instances",
                "Most instances",
                "A ceiling on instances in all layers together; above it every layer is thinned evenly.",
                1,
                50_000_000,
                2_000_000,
            )
        }
        .slider(10_000.0, 10_000_000.0)
        .key(),
    )
    .param(ParamSchema::seed("seed"))
}

/// One layer to scatter.
#[derive(Clone, Copy)]
pub struct ScatterLayer<'a> {
    /// 0..1 density, sampled at each candidate's world position.
    pub density: &'a Field,
    /// Minimum distance between two instances of this layer, metres.
    pub spacing_m: f32,
    /// Lower layers keep this far from this layer's instances, metres.
    pub clearance_m: f32,
}

/// Settings shared by every layer.
#[derive(Clone, Copy, Debug)]
pub struct ScatterSettings {
    pub jitter: f32,
    pub scale_min: f32,
    pub scale_max: f32,
    pub clumping: f32,
    pub clump_size_m: f32,
    pub max_instances: usize,
    pub seed: u32,
}

impl ScatterSettings {
    pub fn from_params(p: &Params) -> Self {
        let (a, b) = (p_f32(p, "scale_min"), p_f32(p, "scale_max"));
        ScatterSettings {
            jitter: p_f32(p, "jitter").clamp(0.0, 0.9),
            scale_min: a.min(b),
            scale_max: a.max(b),
            clumping: p_f32(p, "clumping"),
            clump_size_m: p_f32(p, "clump_size_m").max(1.0),
            max_instances: p_i32(p, "max_instances").max(1) as usize,
            seed: p_seed(p, "seed"),
        }
    }
}

/// The spacing and clearance (metres) of each slot.
pub fn slot_settings(p: &Params) -> Vec<(f32, f32)> {
    (0..LAYER_SLOTS)
        .map(|i| {
            (
                p_f32(p, &slot_param("spacing", i)).max(0.01),
                p_f32(p, &slot_param("clearance", i)).max(0.0),
            )
        })
        .collect()
}

/// Random streams per candidate.
const JX: u32 = 0;
const JY: u32 = 1;
const KEEP: u32 = 2;
const YAW: u32 = 3;
const SIZE: u32 = 4;
const THIN: u32 = 5;
const CLUMP: u32 = 6;

fn salt(seed: u32, layer: usize, stream: u32) -> u32 {
    hash_u32(seed ^ hash_u32(0x6f6c_6961 ^ (layer as u32 * 16 + stream)))
}

/// A kept candidate: its lattice cell and world position.
#[derive(Clone, Copy)]
struct Cand {
    i: i32,
    j: i32,
    x: f32,
    y: f32,
}

struct Lattice {
    cell: f32,
    jitter: f32,
    sx: u32,
    sy: u32,
}

impl Lattice {
    fn new(spacing: f32, s: &ScatterSettings, layer: usize) -> Self {
        Lattice {
            cell: spacing / (1.0 - s.jitter),
            jitter: s.jitter,
            sx: salt(s.seed, layer, JX),
            sy: salt(s.seed, layer, JY),
        }
    }
    fn cell_of(&self, x: f32, y: f32) -> (i32, i32) {
        (
            (x / self.cell).floor() as i32,
            (y / self.cell).floor() as i32,
        )
    }
    /// The candidate of cell `(i, j)`, inside the cell's central `jitter` share.
    fn point(&self, i: i32, j: i32) -> (f32, f32) {
        let off = |u: f32| 0.5 + self.jitter * (u - 0.5);
        (
            (i as f32 + off(hash2(i, j, self.sx))) * self.cell,
            (j as f32 + off(hash2(i, j, self.sy))) * self.cell,
        )
    }
    /// Cell ranges (inclusive) whose candidates may fall in `[x0, x1) × [y0, y1)`.
    fn cells(&self, r: [f32; 4]) -> ([i32; 2], [i32; 2]) {
        let (i0, j0) = self.cell_of(r[0], r[1]);
        let (i1, j1) = self.cell_of(r[2], r[3]);
        ([i0, i1], [j0, j1])
    }
}

fn inside(r: [f32; 4], x: f32, y: f32) -> bool {
    x >= r[0] && x < r[2] && y >= r[1] && y < r[3]
}

fn rect(e: Extent) -> [f32; 4] {
    [
        e.origin_m[0],
        e.origin_m[1],
        e.origin_m[0] + e.size_m[0],
        e.origin_m[1] + e.size_m[1],
    ]
}

/// Place the instances of `layers` (slot order = priority; `None` slots place nothing) that
/// fall inside `region`, with heights from `height`. The same inputs give the same list, and
/// the lists of tiles that cover a region add up to the region's list (unless the
/// `max_instances` ceiling thins them, which depends on the region's total).
pub fn scatter(
    height: &Field,
    layers: &[Option<ScatterLayer>],
    region: Extent,
    s: &ScatterSettings,
    cancel: &CancelToken,
) -> Result<Vec<FoliageInstance>, CookError> {
    let lattices: Vec<Option<Lattice>> = layers
        .iter()
        .enumerate()
        .map(|(k, l)| l.map(|l| Lattice::new(l.spacing_m, s, k)))
        .collect();
    let out_rect = rect(region);
    // Layer k must be final over the region widened by the clearance of itself and every
    // layer below it, so the layers below see every instance that can prune them.
    let margins: Vec<f32> = (0..layers.len())
        .map(|k| {
            layers[k..]
                .iter()
                .flatten()
                .map(|l| l.clearance_m)
                .sum::<f32>()
        })
        .collect();
    let work: Vec<Option<[f32; 4]>> = layers
        .iter()
        .zip(&margins)
        .map(|(l, m)| {
            l.map(|l| {
                let field = rect(l.density.extent);
                [
                    (out_rect[0] - m).max(field[0]),
                    (out_rect[1] - m).max(field[1]),
                    (out_rect[2] + m).min(field[2]),
                    (out_rect[3] + m).min(field[3]),
                ]
            })
        })
        .collect();
    for (k, (lat, w)) in lattices.iter().zip(&work).enumerate() {
        if let (Some(lat), Some(w)) = (lat, w) {
            let ([i0, i1], [j0, j1]) = lat.cells(*w);
            let n = (i1 as f64 - i0 as f64 + 1.0) * (j1 as f64 - j0 as f64 + 1.0);
            if n > MAX_CELLS_PER_LAYER {
                return Err(CookError::Node(format!(
                    "Layer {} spacing is too small for a map this size: raise its spacing",
                    k + 1
                )));
            }
        }
    }
    let density_at = |k: usize, l: &ScatterLayer, x: f32, y: f32| -> f32 {
        let mut d = l.density.sample_world(x, y).clamp(0.0, 1.0);
        if s.clumping > 0.0 {
            let g = gradient(
                x / s.clump_size_m,
                y / s.clump_size_m,
                salt(s.seed, k, CLUMP),
            );
            d *= (1.0 + 1.5 * s.clumping * g).max(0.0);
        }
        d
    };
    // Thin every layer evenly when the candidates kept would pass the ceiling.
    let mut keep_share = 1.0f64;
    let cells_total: f64 = lattices
        .iter()
        .zip(&work)
        .filter_map(|(lat, w)| {
            let (lat, w) = (lat.as_ref()?, (*w)?);
            let ([i0, i1], [j0, j1]) = lat.cells(w);
            Some((i1 - i0 + 1).max(0) as f64 * (j1 - j0 + 1).max(0) as f64)
        })
        .sum();
    if cells_total > s.max_instances as f64 {
        let mut kept = 0u64;
        for (k, l) in layers.iter().enumerate() {
            cancel.check()?;
            let (Some(l), Some(lat), Some(w)) = (l, &lattices[k], work[k]) else {
                continue;
            };
            let ([i0, i1], [j0, j1]) = lat.cells(w);
            let keep_salt = salt(s.seed, k, KEEP);
            kept += (j0..=j1)
                .into_par_iter()
                .map(|j| {
                    (i0..=i1)
                        .filter(|&i| {
                            let (x, y) = lat.point(i, j);
                            inside(w, x, y) && hash2(i, j, keep_salt) < density_at(k, l, x, y)
                        })
                        .count() as u64
                })
                .sum::<u64>();
        }
        if kept > s.max_instances as u64 {
            keep_share = s.max_instances as f64 / kept as f64;
        }
    }
    // Kept instances of each layer that has a clearance, by lattice cell, for the layers below.
    let mut placed: Vec<Option<Placed>> = Vec::new();
    let mut kept_per_layer: Vec<Vec<Cand>> = Vec::new();
    for (k, l) in layers.iter().enumerate() {
        cancel.check()?;
        let (Some(l), Some(lat), Some(w)) = (l, &lattices[k], work[k]) else {
            placed.push(None);
            kept_per_layer.push(Vec::new());
            continue;
        };
        let ([i0, i1], [j0, j1]) = lat.cells(w);
        let keep_salt = salt(s.seed, k, KEEP);
        let thin_salt = salt(s.seed, k, THIN);
        let higher: Vec<(&Lattice, f32, &Placed)> = (0..k)
            .filter_map(|h| {
                let c = layers[h]?.clearance_m;
                Some((lattices[h].as_ref()?, c, placed[h].as_ref()?))
            })
            .filter(|(_, c, _)| *c > 0.0)
            .collect();
        let rows: Vec<Vec<Cand>> = (j0..=j1)
            .into_par_iter()
            .map(|j| {
                (i0..=i1)
                    .filter_map(|i| {
                        let (x, y) = lat.point(i, j);
                        if !inside(w, x, y)
                            || hash2(i, j, keep_salt) >= density_at(k, l, x, y)
                            || (keep_share < 1.0 && hash2(i, j, thin_salt) as f64 >= keep_share)
                        {
                            return None;
                        }
                        let crowded = higher.iter().any(|(hl, c, map)| {
                            let (ci, cj) = hl.cell_of(x, y);
                            let r = (c / hl.cell).ceil() as i32;
                            (-r..=r).any(|dj| {
                                (-r..=r).any(|di| {
                                    map.get(&(ci + di, cj + dj)).is_some_and(|&(qx, qy)| {
                                        (qx - x).powi(2) + (qy - y).powi(2) < c * c
                                    })
                                })
                            })
                        });
                        (!crowded).then_some(Cand { i, j, x, y })
                    })
                    .collect()
            })
            .collect();
        let cands: Vec<Cand> = rows.into_iter().flatten().collect();
        placed.push(
            (l.clearance_m > 0.0).then(|| cands.iter().map(|c| ((c.i, c.j), (c.x, c.y))).collect()),
        );
        kept_per_layer.push(cands);
    }
    let mut out: Vec<FoliageInstance> = Vec::new();
    for (k, cands) in kept_per_layer.iter().enumerate() {
        let (yaw_salt, size_salt) = (salt(s.seed, k, YAW), salt(s.seed, k, SIZE));
        out.extend(
            cands
                .iter()
                .filter(|c| inside(out_rect, c.x, c.y))
                .map(|c| FoliageInstance {
                    x_m: c.x,
                    y_m: c.y,
                    z_m: height.sample_world(c.x, c.y),
                    yaw_deg: hash2(c.i, c.j, yaw_salt) * 360.0,
                    scale: s.scale_min + (s.scale_max - s.scale_min) * hash2(c.i, c.j, size_salt),
                    layer: k as u32,
                }),
        );
    }
    out.truncate(s.max_instances);
    Ok(out)
}

/// [`scatter`] with a Foliage Scatter node's params; `densities[i]` is slot `i`'s input.
pub fn scatter_from_params(
    height: &Field,
    densities: &[Option<&Field>],
    p: &Params,
    region: Extent,
    cancel: &CancelToken,
) -> Result<Vec<FoliageInstance>, CookError> {
    let slots = slot_settings(p);
    let layers: Vec<Option<ScatterLayer>> = densities
        .iter()
        .zip(&slots)
        .map(|(d, &(spacing_m, clearance_m))| {
            d.map(|density| ScatterLayer {
                density,
                spacing_m,
                clearance_m,
            })
        })
        .collect();
    scatter(
        height,
        &layers,
        region,
        &ScatterSettings::from_params(p),
        cancel,
    )
}

/// Where the instances stand, as a mask: each pixel shows the instances in it against the
/// most its layers could hold there (so it reads like the density they were placed from).
pub fn preview(
    w: u32,
    h: u32,
    extent: Extent,
    instances: &[FoliageInstance],
    cells_m: &[f32],
) -> Field {
    let mut f = Field::new(w, h, extent);
    let pixel_area = extent.size_m[0] / w as f32 * extent.size_m[1] / h as f32;
    for i in instances {
        let px = ((i.x_m - extent.origin_m[0]) / extent.size_m[0] * w as f32).floor();
        let py = ((i.y_m - extent.origin_m[1]) / extent.size_m[1] * h as f32).floor();
        if px < 0.0 || py < 0.0 || px >= w as f32 || py >= h as f32 {
            continue;
        }
        let cell = cells_m[i.layer as usize];
        let v = &mut f.data[py as usize * w as usize + px as usize];
        *v = (*v + cell * cell / pixel_area).min(1.0);
    }
    f
}

node!(FoliageScatter, schema(), |ctx, inputs, p| {
    let height = input_field(inputs, 0, "height")?;
    let densities: Vec<Option<&Field>> = (0..LAYER_SLOTS)
        .map(|i| opt_field(inputs, i + 1).map(|f| &**f))
        .collect();
    let instances = scatter_from_params(height, &densities, p, ctx.extent, ctx.cancel)?;
    let jitter = ScatterSettings::from_params(p).jitter;
    let cells: Vec<f32> = slot_settings(p)
        .iter()
        .map(|(sp, _)| sp / (1.0 - jitter))
        .collect();
    Ok(vec![mask(preview(
        ctx.w, ctx.h, ctx.extent, &instances, &cells,
    ))])
});
