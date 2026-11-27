//! Getting cooked fields ready for the GPU, off the UI thread. [`prepare`] does all the CPU
//! work of a new view (height range, colour encoding, any downsampling, ambient occlusion)
//! and returns finished texel buffers; [`crate::TerrainRenderer::apply`] then only copies
//! bytes. [`ViewLoader`] runs `prepare` on its own thread, so the UI never waits for it.
//!
//! Memory: each field texture is kept within [`ViewBudget`]: no side longer than the device
//! allows (or [`VIEW_MAX_SIDE`]), and no more than a share of [`VIEW_BUDGET_BYTES`]. A field
//! over either is averaged down by a whole factor for display. The full-resolution height
//! stays on the CPU (shared, never copied) for probing and picking.

use rayon::prelude::*;
use std::sync::Arc;
use std::sync::mpsc;
use tir_core::{ColourField, Field};

/// Longest side of a view texture, texels, whatever the device allows.
pub const VIEW_MAX_SIDE: u32 = 8192;
/// GPU memory the viewport's field textures may use together, bytes.
pub const VIEW_BUDGET_BYTES: u64 = 512 << 20;
/// Field textures sharing the budget: height, its slopes, colour, mask, water and the
/// material's layer weights.
const FIELD_TEXTURES: u64 = 6;
/// Longest side, in cells, that ambient occlusion is worked out on.
pub const AO_MAX_SIDE: u32 = 1024;
/// Water levels at or below this are dry ground (the Rivers node writes −1e9).
pub const DRY: f32 = -1.0e8;
/// What a dry water texel holds.
pub(crate) const DRY_TEXEL: f32 = -1.0e9;
/// Radius (m) of the neighbourhood a hollow is measured against, for snow lying in hollows.
pub const HOLLOW_RADIUS_M: f32 = 60.0;
/// Deepest hollow (or highest hump) that counts, metres; also the encoding range.
pub const HOLLOW_RANGE_M: f32 = 30.0;

/// How large the view's textures may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewBudget {
    pub max_side: u32,
    pub max_bytes: u64,
}

impl ViewBudget {
    pub fn for_device(device: &wgpu::Device) -> Self {
        Self::for_limits(&device.limits())
    }

    pub fn for_limits(limits: &wgpu::Limits) -> Self {
        ViewBudget {
            max_side: limits.max_texture_dimension_2d.min(VIEW_MAX_SIDE),
            max_bytes: VIEW_BUDGET_BYTES,
        }
    }

    /// The whole factor a `w` × `h` texture of `texel_bytes` per texel is averaged down by.
    pub fn factor(&self, w: u32, h: u32, texel_bytes: u64) -> u32 {
        let share = (self.max_bytes / FIELD_TEXTURES).max(texel_bytes);
        let side = self.max_side.max(1);
        let mut k = w.max(h).div_ceil(side).max(1);
        while u64::from(w.div_ceil(k)) * u64::from(h.div_ceil(k)) * texel_bytes > share {
            k += 1;
        }
        k
    }
}

/// Texels ready to copy into a texture.
pub(crate) struct Texels {
    pub w: u32,
    pub h: u32,
    pub bytes: TexBytes,
}

pub(crate) enum TexBytes {
    /// A whole field at full resolution, as f32 (shared, not copied).
    Field(Arc<Field>),
    Owned(Vec<u8>),
}

impl Texels {
    pub fn bytes(&self) -> &[u8] {
        match &self.bytes {
            TexBytes::Field(f) => bytemuck::cast_slice(&f.data),
            TexBytes::Owned(v) => v,
        }
    }
}

/// A mask's texels and how they map onto the mask (for brush patches).
pub(crate) struct MaskTexels {
    pub texels: Texels,
    pub factor: u32,
    pub source: (u32, u32),
}

/// The fields of a new view.
#[derive(Clone)]
pub struct ViewInputs {
    pub height: Arc<Field>,
    pub colour: Option<Arc<ColourField>>,
    pub mask: Option<Arc<Field>>,
    pub water: Option<Arc<Field>>,
}

/// A view ready for the GPU: see [`prepare`].
pub struct PreparedView {
    pub(crate) field: Arc<Field>,
    pub(crate) range: (f32, f32),
    pub(crate) height: Texels,
    /// The colours, with the share under tree crowns in alpha when the colour field carries
    /// its cover.
    pub(crate) colour: Option<Texels>,
    /// The cover's crown width (metres), when the colour carries one.
    pub(crate) crown_m: Option<f32>,
    /// The share under lifted crowns (`Cover::lifted`), one byte per texel at the colours'
    /// size, when the cover has any.
    pub(crate) lifted: Option<Texels>,
    pub(crate) mask: Option<MaskTexels>,
    /// Water levels and the highest of them (metres).
    pub(crate) water: Option<(Texels, f32)>,
    /// Two bytes per cell: openness (255 = open sky) and hollow depth.
    pub(crate) ao: Texels,
    pub(crate) edge: EdgeLook,
}

/// What lies along the map's border, for the ground drawn beyond it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeLook {
    /// A low height of the border (its 10th percentile), metres.
    pub ground_m: f32,
    /// The water's level where a quarter or more of the border is under water (its median
    /// there), else −∞.
    pub sea_m: f32,
    /// How deep the water stands over the border's wet cells (their median, metres; 0 when
    /// there is no sea), so the sea beyond the map starts as deep as the map's own edge.
    pub sea_depth_m: f32,
    /// Mean colour (linear) of the border, when the view has a colour field.
    pub colour: Option<[f32; 3]>,
    /// Mean colour (linear) of the border's wet cells: the sea floor the sea beyond continues.
    pub sea_colour: Option<[f32; 3]>,
}

/// Indices (x, y) of the cells along the border of a `w` × `h` grid.
fn border(w: u32, h: u32) -> impl Iterator<Item = (u32, u32)> {
    let top = (0..w).flat_map(move |x| [(x, 0), (x, h - 1)]);
    let sides = (1..h.saturating_sub(1)).flat_map(move |y| [(0, y), (w - 1, y)]);
    top.chain(sides)
}

/// See [`EdgeLook`].
pub fn edge_look(height: &Field, colour: Option<&ColourField>, water: Option<&Field>) -> EdgeLook {
    let mut hs: Vec<f32> = border(height.w, height.h)
        .map(|(x, y)| height.get(x, y))
        .collect();
    hs.sort_by(f32::total_cmp);
    let ground_m = hs.get(hs.len() / 10).copied().unwrap_or(0.0);
    // The border's wet cells, as (level, depth, colour cell): a level standing above the
    // ground there (some fields hold the ground's own level, or 0, where dry).
    let wet: Vec<(f32, f32, (u32, u32))> = water
        .map(|wf| {
            let scale = |v: u32, from: u32, to: u32| {
                ((u64::from(v) * u64::from(to) / u64::from(from.max(1))) as u32).min(to - 1)
            };
            border(wf.w, wf.h)
                .filter_map(|(x, y)| {
                    let v = wf.get(x, y);
                    let g = height.get(scale(x, wf.w, height.w), scale(y, wf.h, height.h));
                    let at = colour.map_or((0, 0), |c| (scale(x, wf.w, c.w), scale(y, wf.h, c.h)));
                    (v > DRY && v > g + 0.05).then_some((v, v - g, at))
                })
                .collect()
        })
        .unwrap_or_default();
    let all = water.map_or(0, |wf| border(wf.w, wf.h).count());
    let sea = !wet.is_empty() && wet.len() * 4 >= all;
    let median = |mut v: Vec<f32>| {
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    };
    let (sea_m, sea_depth_m) = if sea {
        (
            median(wet.iter().map(|w| w.0).collect()),
            median(wet.iter().map(|w| w.1).collect()),
        )
    } else {
        (f32::NEG_INFINITY, 0.0)
    };
    let mean = |cells: &mut dyn Iterator<Item = (u32, u32)>, c: &ColourField| {
        let mut sum = [0.0f64; 3];
        let mut n = 0.0f64;
        for (x, y) in cells {
            let p = c.data[(y * c.w + x) as usize];
            for ch in 0..3 {
                sum[ch] += f64::from(p[ch]);
            }
            n += 1.0;
        }
        sum.map(|s| (s / n.max(1.0)) as f32)
    };
    let sea_colour = colour
        .filter(|_| sea)
        .map(|c| mean(&mut wet.iter().map(|w| w.2), c));
    let colour = colour.map(|c| mean(&mut border(c.w, c.h), c));
    EdgeLook {
        ground_m,
        sea_m,
        sea_depth_m,
        colour,
        sea_colour,
    }
}

impl PreparedView {
    /// Lowest and highest height, metres.
    pub fn height_range(&self) -> (f32, f32) {
        self.range
    }

    /// The full-resolution height field.
    pub fn field(&self) -> &Arc<Field> {
        &self.field
    }

    /// Texture size of the height, which is the field's size unless it was over budget.
    pub fn height_texels(&self) -> (u32, u32) {
        (self.height.w, self.height.h)
    }
}

/// Do every CPU step of showing `inputs`, within `budget`. Pure: safe on any thread.
pub fn prepare(inputs: ViewInputs, budget: ViewBudget) -> PreparedView {
    let ViewInputs {
        height,
        colour,
        mask,
        water,
    } = inputs;
    let range = height.min_max();
    let k = budget.factor(height.w, height.h, 4);
    let height_tex = if k == 1 {
        Texels {
            w: height.w,
            h: height.h,
            bytes: TexBytes::Field(height.clone()),
        }
    } else {
        // Kept as a field, so the walker can stand on exactly these texels.
        let a = Arc::new(average_down(&height, k));
        Texels {
            w: a.w,
            h: a.h,
            bytes: TexBytes::Field(a),
        }
    };
    let edge = edge_look(&height, colour.as_deref(), water.as_deref());
    let crown_m = colour
        .as_ref()
        .and_then(|c| c.cover.as_ref())
        .filter(|cv| cv.woods.len() == colour.as_ref().map_or(0, |c| c.data.len()))
        .map(|cv| cv.crown_m);
    let lifted = colour
        .as_ref()
        .filter(|_| crown_m.is_some())
        .and_then(|c| lifted_texels(c, budget.factor(c.w, c.h, 4)));
    let colour = colour.map(|c| colour_texels(&c, budget.factor(c.w, c.h, 4)));
    let mask = mask.map(|m| mask_texels(m, budget));
    let water = water.map(|wf| water_texels(&wf, budget.factor(wf.w, wf.h, 4)));
    let ao = {
        let src = ao_source(&height);
        let f = src.as_ref().unwrap_or(&height);
        Texels {
            w: f.w,
            h: f.h,
            bytes: TexBytes::Owned(ao_hollow(f)),
        }
    };
    PreparedView {
        field: height,
        range,
        height: height_tex,
        colour,
        crown_m,
        lifted,
        mask,
        water,
        ao,
        edge,
    }
}

pub(crate) fn mask_texels(m: Arc<Field>, budget: ViewBudget) -> MaskTexels {
    let factor = budget.factor(m.w, m.h, 4);
    let source = (m.w, m.h);
    let texels = if factor == 1 {
        Texels {
            w: m.w,
            h: m.h,
            bytes: TexBytes::Field(m),
        }
    } else {
        f32_texels(&average_down(&m, factor))
    };
    MaskTexels {
        texels,
        factor,
        source,
    }
}

fn f32_texels(f: &Field) -> Texels {
    Texels {
        w: f.w,
        h: f.h,
        bytes: TexBytes::Owned(bytemuck::cast_slice(&f.data).to_vec()),
    }
}

/// Size of `w` cells averaged down by `k` (the last block may be partial).
fn reduced(w: u32, k: u32) -> u32 {
    w.div_ceil(k).max(1)
}

/// The mean of each `k` × `k` block of `f` (partial blocks at the far edges average what they
/// hold).
pub fn average_down(f: &Field, k: u32) -> Field {
    let (w, h) = (reduced(f.w, k), reduced(f.h, k));
    let mut out = Field::new(w, h, f.extent);
    out.data
        .par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let y0 = y as u32 * k;
            let y1 = (y0 + k).min(f.h);
            for (x, o) in row.iter_mut().enumerate() {
                let x0 = x as u32 * k;
                let x1 = (x0 + k).min(f.w);
                let mut sum = 0.0f64;
                for yy in y0..y1 {
                    for xx in x0..x1 {
                        sum += f64::from(f.get(xx, yy));
                    }
                }
                *o = (sum / f64::from((x1 - x0) * (y1 - y0))) as f32;
            }
        });
    out
}

/// The mask texels under a brush patch `[x0, y0, w, h]` of `mask` (in mask pixels), averaged
/// down by `factor`: the texel rectangle and its bytes.
pub(crate) fn mask_patch(mask: &Field, rect: [u32; 4], factor: u32) -> ([u32; 4], Vec<u8>) {
    let [x0, y0, w, h] = rect;
    let (tx0, ty0) = (x0 / factor, y0 / factor);
    let tx1 = (x0 + w).div_ceil(factor).min(reduced(mask.w, factor));
    let ty1 = (y0 + h).div_ceil(factor).min(reduced(mask.h, factor));
    let mut bytes = Vec::with_capacity(((tx1 - tx0) * (ty1 - ty0) * 4) as usize);
    for ty in ty0..ty1 {
        for tx in tx0..tx1 {
            let (sx0, sy0) = (tx * factor, ty * factor);
            let (sx1, sy1) = ((sx0 + factor).min(mask.w), (sy0 + factor).min(mask.h));
            let mut sum = 0.0f64;
            for y in sy0..sy1 {
                for x in sx0..sx1 {
                    sum += f64::from(mask.get(x, y));
                }
            }
            let v = (sum / f64::from((sx1 - sx0) * (sy1 - sy0))) as f32;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
    }
    ([tx0, ty0, tx1 - tx0, ty1 - ty0], bytes)
}

/// Linear colour to 8-bit sRGB with the exact curve.
pub(crate) fn linear_to_srgb_u8(c: f32) -> u8 {
    let c = if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) };
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

/// The colour field as sRGB RGBA8 (the texture decodes it back to linear exactly), averaged
/// down by `k` in linear light. Alpha is the share under tree crowns when the field carries
/// its cover (the shader reads no other alpha).
fn colour_texels(c: &ColourField, k: u32) -> Texels {
    let (w, h) = (reduced(c.w, k), reduced(c.h, k));
    let woods = c
        .cover
        .as_ref()
        .map(|cv| cv.woods.as_slice())
        .filter(|wd| wd.len() == c.data.len());
    let mut bytes = vec![0u8; (w * h * 4) as usize];
    bytes
        .par_chunks_mut((w * 4) as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let y0 = y as u32 * k;
            let y1 = (y0 + k).min(c.h);
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x0 = x as u32 * k;
                let x1 = (x0 + k).min(c.w);
                let mut sum = [0.0f32; 4];
                for yy in y0..y1 {
                    for xx in x0..x1 {
                        let i = (yy * c.w + xx) as usize;
                        let mut p = c.data[i];
                        if let Some(wd) = woods {
                            p[3] = wd[i];
                        }
                        for (s, v) in sum.iter_mut().zip(p) {
                            *s += v;
                        }
                    }
                }
                let n = ((x1 - x0) * (y1 - y0)) as f32;
                for ch in 0..3 {
                    px[ch] = linear_to_srgb_u8(sum[ch] / n);
                }
                px[3] = ((sum[3] / n).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        });
    Texels {
        w,
        h,
        bytes: TexBytes::Owned(bytes),
    }
}

/// The cover's share under lifted crowns as R8 texels, averaged down by `k` like the colours;
/// `None` when the cover has no lifted crowns.
fn lifted_texels(c: &ColourField, k: u32) -> Option<Texels> {
    let lifted = c
        .cover
        .as_ref()
        .map(|cv| cv.lifted.as_slice())
        .filter(|l| l.len() == c.data.len())?;
    let (w, h) = (reduced(c.w, k), reduced(c.h, k));
    let mut bytes = vec![0u8; (w * h) as usize];
    bytes
        .par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let y0 = y as u32 * k;
            let y1 = (y0 + k).min(c.h);
            for (x, px) in row.iter_mut().enumerate() {
                let x0 = x as u32 * k;
                let x1 = (x0 + k).min(c.w);
                let mut sum = 0.0f32;
                for yy in y0..y1 {
                    for xx in x0..x1 {
                        sum += lifted[(yy * c.w + xx) as usize];
                    }
                }
                let n = ((x1 - x0) * (y1 - y0)) as f32;
                *px = ((sum / n).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        });
    Some(Texels {
        w,
        h,
        bytes: TexBytes::Owned(bytes),
    })
}

/// Water levels with every dry cell as [`DRY_TEXEL`]; averaged down by `k` over the wet cells
/// of each block (a block with none is dry). Also the highest level (−∞ when all is dry).
fn water_texels(f: &Field, k: u32) -> (Texels, f32) {
    let (w, h) = (reduced(f.w, k), reduced(f.h, k));
    let mut out = vec![DRY_TEXEL; (w * h) as usize];
    out.par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let y0 = y as u32 * k;
            let y1 = (y0 + k).min(f.h);
            for (x, o) in row.iter_mut().enumerate() {
                let x0 = x as u32 * k;
                let x1 = (x0 + k).min(f.w);
                let (mut sum, mut n) = (0.0f64, 0u32);
                for yy in y0..y1 {
                    for xx in x0..x1 {
                        let v = f.get(xx, yy);
                        if v > DRY {
                            sum += f64::from(v);
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    *o = (sum / f64::from(n)) as f32;
                }
            }
        });
    let top = out
        .par_iter()
        .copied()
        .filter(|&v| v > DRY)
        .reduce(|| f32::NEG_INFINITY, f32::max);
    let texels = Texels {
        w,
        h,
        bytes: TexBytes::Owned(bytemuck::cast_slice(&out).to_vec()),
    };
    (texels, top)
}

/// `f` averaged down by a whole factor so its longest side is at most [`AO_MAX_SIDE`]; `None`
/// when it already is.
pub fn ao_source(f: &Field) -> Option<Field> {
    let k = f.w.max(f.h).div_ceil(AO_MAX_SIDE);
    if k <= 1 {
        return None;
    }
    let (w, h) = ((f.w / k).max(1), (f.h / k).max(1));
    let mut out = Field::new(w, h, f.extent);
    out.data
        .par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let mut sum = 0.0f32;
                for j in 0..k {
                    for i in 0..k {
                        sum += f.get(x as u32 * k + i, y as u32 * k + j);
                    }
                }
                *o = sum / (k * k) as f32;
            }
        });
    Some(out)
}

/// Metres per cell along x and y.
fn cell_size(f: &Field) -> (f32, f32) {
    (
        (f.extent.size_m[0] / f.w as f32).max(1e-6),
        (f.extent.size_m[1] / f.h as f32).max(1e-6),
    )
}

/// Horizon-based ambient occlusion of a height field (Timonen 2013 style): for 8 azimuths,
/// the maximum elevation angle to the terrain along the ray, sampled at doubling strides.
/// Distances use each axis's own cell size. Returns one byte per cell, 255 = fully open.
pub fn horizon_ao(f: &Field) -> Vec<u8> {
    let (w, h) = (f.w as i64, f.h as i64);
    let (mx, my) = cell_size(f);
    let dirs: [(i64, i64); 8] = [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (-1, 1),
        (1, -1),
        (-1, -1),
    ];
    let max_r = (w.max(h) / 4).max(2);
    let mut out = vec![255u8; (w * h) as usize];
    out.par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let (x, y) = (x as i64, y as i64);
                let h0 = f.get(x as u32, y as u32);
                let mut occ = 0.0f32;
                for (dx, dy) in dirs {
                    // Metres per step along this azimuth.
                    let step = ((dx as f32 * mx).powi(2) + (dy as f32 * my).powi(2)).sqrt();
                    let mut best = 0.0f32;
                    let mut r = 1i64;
                    while r <= max_r {
                        let (sx, sy) = (x + dx * r, y + dy * r);
                        if sx < 0 || sy < 0 || sx >= w || sy >= h {
                            break;
                        }
                        let t = (f.get(sx as u32, sy as u32) - h0) / (r as f32 * step);
                        if t > best {
                            best = t;
                        }
                        r = if r < 4 { r + 1 } else { r * 2 };
                    }
                    // sin of the horizon angle: share of the hemisphere that is blocked.
                    occ += best / (1.0 + best * best).sqrt();
                }
                let open = (1.0 - occ / 8.0).clamp(0.0, 1.0);
                *o = (open.powf(1.5) * 255.0) as u8;
            }
        });
    out
}

/// How far each cell lies below (positive) or above the mean height [`HOLLOW_RADIUS_M`] away
/// along x and y, metres, clamped to ±[`HOLLOW_RANGE_M`].
pub fn hollows(f: &Field) -> Vec<f32> {
    let (mx, my) = cell_size(f);
    let (rx, ry) = (HOLLOW_RADIUS_M / mx, HOLLOW_RADIUS_M / my);
    let mut out = vec![0.0f32; (f.w * f.h) as usize];
    out.par_chunks_mut(f.w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let around = (f.sample(px + rx, py)
                    + f.sample(px - rx, py)
                    + f.sample(px, py + ry)
                    + f.sample(px, py - ry))
                    * 0.25;
                *o = (around - f.get(x as u32, y as u32)).clamp(-HOLLOW_RANGE_M, HOLLOW_RANGE_M);
            }
        });
    out
}

/// Openness and hollow depth, two bytes per cell (the hollow maps ±range onto 0..255).
fn ao_hollow(f: &Field) -> Vec<u8> {
    let ao = horizon_ao(f);
    let hollow = hollows(f);
    let mut out = vec![0u8; ao.len() * 2];
    out.par_chunks_mut(2)
        .zip(ao.par_iter().zip(hollow.par_iter()))
        .for_each(|(o, (&a, &h))| {
            o[0] = a;
            o[1] = ((h / HOLLOW_RANGE_M * 0.5 + 0.5) * 255.0 + 0.5) as u8;
        });
    out
}

/// Prepares views on a thread of its own. Requests that arrive while one is being prepared
/// replace each other; only the newest is prepared and handed back.
pub struct ViewLoader {
    jobs: Option<mpsc::Sender<(u64, ViewInputs, ViewBudget)>>,
    done: mpsc::Receiver<(u64, Result<PreparedView, String>)>,
    requested: u64,
    received: u64,
    /// Why the newest view could not be prepared (it panicked), until a later one succeeds.
    failure: Option<String>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ViewLoader {
    /// `on_ready` runs on the worker each time a view is finished (to wake the UI).
    pub fn new(on_ready: impl Fn() + Send + 'static) -> Self {
        let (jobs, rx) = mpsc::channel::<(u64, ViewInputs, ViewBudget)>();
        let (tx, done) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("tir-view-prepare".into())
            .spawn(move || {
                while let Ok(mut job) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        job = newer;
                    }
                    let (generation, inputs, budget) = job;
                    let view = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        prepare(inputs, budget)
                    }));
                    let view = view.map_err(|p| {
                        p.downcast_ref::<&str>()
                            .map(|s| s.to_string())
                            .or_else(|| p.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "an internal error".into())
                            .chars()
                            .take(160)
                            .collect()
                    });
                    if tx.send((generation, view)).is_err() {
                        break;
                    }
                    on_ready();
                }
            })
            .expect("spawn the view worker");
        ViewLoader {
            jobs: Some(jobs),
            done,
            requested: 0,
            received: 0,
            failure: None,
            thread: Some(thread),
        }
    }

    /// Prepare `inputs` in the background; any older request still waiting is dropped.
    pub fn request(&mut self, inputs: ViewInputs, budget: ViewBudget) {
        self.requested += 1;
        if let Some(j) = &self.jobs {
            // The worker only stops when this loader is dropped.
            let _ = j.send((self.requested, inputs, budget));
        }
    }

    /// True while the newest request is not finished.
    pub fn pending(&self) -> bool {
        self.received < self.requested
    }

    /// The newest finished view, if one arrived since the last call (older ones are dropped).
    pub fn poll(&mut self) -> Option<PreparedView> {
        let mut newest = None;
        while let Ok((generation, view)) = self.done.try_recv() {
            self.received = self.received.max(generation);
            if generation == self.requested {
                newest = self.settle(view);
            }
        }
        newest
    }

    /// Why the newest view could not be prepared, if it could not: the last one shown stays.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    fn settle(&mut self, view: Result<PreparedView, String>) -> Option<PreparedView> {
        self.failure = view.as_ref().err().cloned();
        view.ok()
    }

    /// Block until the newest request is finished and return it (tests and tools).
    pub fn wait(&mut self) -> Option<PreparedView> {
        while self.pending() {
            let (generation, view) = self.done.recv().ok()?;
            self.received = self.received.max(generation);
            if generation == self.requested {
                return self.settle(view);
            }
        }
        None
    }
}

impl Drop for ViewLoader {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    fn budget(max_side: u32, max_bytes: u64) -> ViewBudget {
        ViewBudget {
            max_side,
            max_bytes,
        }
    }

    #[test]
    fn view_textures_stay_within_the_device_and_the_budget() {
        let b = ViewBudget::for_limits(&wgpu::Limits::default());
        assert_eq!(b.max_side, 8192);
        // 4096² f32 fits whole; 8192² is averaged down to 4096².
        assert_eq!(b.factor(4096, 4096, 4), 1);
        assert_eq!(b.factor(8192, 8192, 4), 2);
        // 8 bytes a texel (layer weights) halves sooner.
        assert_eq!(b.factor(4096, 4096, 8), 2);
        // A device that allows only 2048 texels a side.
        let small = budget(2048, VIEW_BUDGET_BYTES);
        assert_eq!(small.factor(4097, 100, 4), 3);
        for (w, h, bpt) in [(16384, 16384, 4), (8193, 3, 4), (5000, 7000, 8), (1, 1, 4)] {
            for b in [b, small] {
                let k = b.factor(w, h, bpt);
                let (tw, th) = (w.div_ceil(k), h.div_ceil(k));
                assert!(tw <= b.max_side && th <= b.max_side, "{w}x{h}: {tw}x{th}");
                assert!(
                    u64::from(tw) * u64::from(th) * bpt <= b.max_bytes / FIELD_TEXTURES,
                    "{w}x{h}"
                );
            }
        }
    }

    #[test]
    fn averaging_down_keeps_the_mean_and_covers_the_edges() {
        let f = Field::from_fn(5, 3, Extent::square(10.0), |x, y| (x + 10 * y) as f32);
        let a = average_down(&f, 2);
        assert_eq!((a.w, a.h), (3, 2));
        assert_eq!(a.get(0, 0), (0.0 + 1.0 + 10.0 + 11.0) / 4.0);
        // The partial last column and row.
        assert_eq!(a.get(2, 0), (4.0 + 14.0) / 2.0);
        assert_eq!(a.get(2, 1), 24.0);
    }

    #[test]
    fn a_big_view_is_averaged_down_and_the_height_is_shared_not_copied() {
        let f = Arc::new(Field::from_fn(300, 200, Extent::square(1000.0), |x, y| {
            (x * y) as f32
        }));
        let inputs = ViewInputs {
            height: f.clone(),
            colour: None,
            mask: Some(f.clone()),
            water: None,
        };
        let p = prepare(inputs.clone(), budget(128, VIEW_BUDGET_BYTES));
        assert!(Arc::ptr_eq(p.field(), &f));
        assert_eq!(p.height_texels(), (100, 67));
        let m = p.mask.as_ref().unwrap();
        assert_eq!((m.factor, m.texels.w, m.source), (3, 100, (300, 200)));
        assert_eq!(p.height_range(), f.min_max());
        // Within budget: the height texels are the field itself.
        let whole = prepare(inputs, budget(8192, VIEW_BUDGET_BYTES));
        assert!(matches!(&whole.height.bytes, TexBytes::Field(a) if Arc::ptr_eq(a, &f)));
    }

    #[test]
    fn a_brush_patch_maps_onto_the_averaged_mask() {
        let mut m = Field::new(10, 10, Extent::square(10.0));
        for y in 3..5 {
            for x in 3..6 {
                m.set(x, y, 1.0);
            }
        }
        let (rect, bytes) = mask_patch(&m, [3, 3, 3, 2], 2);
        assert_eq!(rect, [1, 1, 2, 2]);
        let v: Vec<f32> = bytemuck::cast_slice::<u8, f32>(&bytes).to_vec();
        // Texel (1,1) covers pixels 2..4 × 2..4, of which (3,3) is set → 0.25; (2,1) covers
        // 4..6 × 2..4 → (4,3) and (5,3) → 0.5; the row below likewise.
        assert_eq!(v, vec![0.25, 0.5, 0.25, 0.5]);
        // The whole patch agrees with averaging the whole mask down.
        let a = average_down(&m, 2);
        assert_eq!(v[3], a.get(2, 2));
    }

    #[test]
    fn the_border_tells_sea_from_land_beyond_the_map() {
        let ext = Extent::square(1000.0);
        // Land rising from 0 m on the left to 90 m on the right.
        let ground = Field::from_fn(10, 10, ext, |x, _| x as f32 * 10.0);
        let look = |water: &Field| edge_look(&ground, None, Some(water));
        // A sea at 25 m covers the left third of the border and more: sea beyond.
        let sea = Field::from_fn(10, 10, ext, |x, _| if x < 3 { 25.0 } else { -1.0e9 });
        assert_eq!(look(&sea).sea_m, 25.0);
        // Most of the wet border is the left column, on 0 m ground: 25 m deep at the median.
        assert_eq!(look(&sea).sea_depth_m, 25.0);
        // A field holding the ground's own height where dry is not a sea.
        let held = Field::from_fn(10, 10, ext, |x, _| x as f32 * 10.0);
        assert_eq!(look(&held).sea_m, f32::NEG_INFINITY);
        assert_eq!(look(&held).sea_depth_m, 0.0);
        // One river mouth is not a sea either.
        let river = Field::from_fn(
            10,
            10,
            ext,
            |x, y| {
                if y == 0 && x == 5 { 52.0 } else { -1.0e9 }
            },
        );
        let l = look(&river);
        assert_eq!(l.sea_m, f32::NEG_INFINITY);
        // The low ground: the border's 10th percentile.
        assert_eq!(l.ground_m, 0.0);
        assert_eq!(l.colour, None);
    }

    #[test]
    fn dry_water_stays_dry_when_averaged() {
        let f = Field::from_fn(4, 2, Extent::square(4.0), |x, _| {
            if x == 0 { 12.0 } else { DRY_TEXEL }
        });
        let (t, top) = water_texels(&f, 2);
        let v: &[f32] = bytemuck::cast_slice(t.bytes());
        assert_eq!(v, &[12.0, DRY_TEXEL]);
        assert_eq!(top, 12.0);
        // Infinitely dry cells (as some nodes write) are dry too.
        let g = Field::from_fn(2, 1, Extent::square(2.0), |x, _| {
            if x == 0 { f32::NEG_INFINITY } else { 3.0 }
        });
        let (t, _) = water_texels(&g, 1);
        assert_eq!(
            bytemuck::cast_slice::<u8, f32>(t.bytes()),
            &[DRY_TEXEL, 3.0]
        );
    }

    #[test]
    fn occlusion_reads_each_axis_at_its_own_cell_size() {
        // A trench on cells 4 m along x and 1 m along y, and the same ground turned a quarter
        // turn (cells 1 m along x and 4 m along y). Both must be equally open; reading x's cell
        // size for both axes (the old way) made the first 4× gentler across the trench.
        let trench = |across: u32| {
            if (45..55).contains(&across) {
                0.0
            } else {
                30.0
            }
        };
        let a = Field::from_fn(
            100,
            100,
            Extent {
                origin_m: [0.0, 0.0],
                size_m: [400.0, 100.0],
            },
            |_, y| trench(y),
        );
        let b = Field::from_fn(
            100,
            100,
            Extent {
                origin_m: [0.0, 0.0],
                size_m: [100.0, 400.0],
            },
            |x, _| trench(x),
        );
        let (oa, ob) = (horizon_ao(&a), horizon_ao(&b));
        for (x, y) in [(50, 50), (20, 47), (70, 53)] {
            let (va, vb) = (oa[y * 100 + x], ob[x * 100 + y]);
            assert!((i32::from(va) - i32::from(vb)).abs() <= 1, "{va} vs {vb}");
        }
        assert!(oa[50 * 100 + 50] < 200, "the trench floor is sheltered");
    }

    #[test]
    fn occlusion_is_worked_out_on_at_most_1024_cells_a_side() {
        let small = Field::new(1024, 1024, Extent::square(100.0));
        assert!(ao_source(&small).is_none());
        let mut big = Field::new(4096, 4096, Extent::square(100.0));
        big.data
            .iter_mut()
            .enumerate()
            .for_each(|(i, v)| *v = (i % 4) as f32);
        let a = ao_source(&big).unwrap();
        assert_eq!((a.w, a.h), (1024, 1024));
        assert!((a.get(3, 3) - 1.5).abs() < 1e-5);
        let odd = Field::new(3000, 3000, Extent::square(100.0));
        let o = ao_source(&odd).unwrap();
        assert!(o.w <= 1024 && o.w >= 750, "{}", o.w);
    }

    #[test]
    fn hollows_are_measured_in_metres_on_each_axis() {
        // A bowl 4 m deep at the centre of a flat plain, on 2 m × 8 m cells.
        let extent = Extent {
            origin_m: [0.0, 0.0],
            size_m: [400.0, 1600.0],
        };
        let f = Field::from_fn(200, 200, extent, |x, y| {
            let dx = (x as f32 - 100.0) * 2.0;
            let dy = (y as f32 - 100.0) * 8.0;
            if dx * dx + dy * dy < 30.0 * 30.0 {
                -4.0
            } else {
                0.0
            }
        });
        let h = hollows(&f);
        assert!((h[(100 * 200 + 100) as usize] - 4.0).abs() < 1e-4);
        assert_eq!(h[(10 * 200 + 10) as usize], 0.0);
    }

    #[test]
    fn the_loader_hands_back_only_the_newest_view() {
        let (tx, rx) = mpsc::channel();
        let mut l = ViewLoader::new(move || {
            let _ = tx.send(());
        });
        assert!(!l.pending() && l.poll().is_none());
        let b = ViewBudget::for_limits(&wgpu::Limits::default());
        let field = |v: f32| Arc::new(Field::from_fn(64, 64, Extent::square(100.0), move |_, _| v));
        for v in [1.0, 2.0, 3.0] {
            l.request(
                ViewInputs {
                    height: field(v),
                    colour: None,
                    mask: None,
                    water: None,
                },
                b,
            );
        }
        assert!(l.pending());
        let p = l.wait().expect("a view");
        assert_eq!(p.height_range(), (3.0, 3.0));
        assert!(!l.pending());
        rx.recv().unwrap();
        assert!(l.poll().is_none());
    }
}
