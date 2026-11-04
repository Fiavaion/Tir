//! The textured preview of a landscape material (slice M3): each layer's colour, normal and
//! roughness textures, tiled in metres and blended by the same weights the mean-colour preview
//! uses. Textures arrive decoded with their mip chains (decoding runs on the cook worker); the
//! renderer copies them into one texture array per role, keyed by content so a slider edit
//! never uploads them again.

use std::sync::Arc;

/// Layers the preview blends, as many as a material may have.
pub const MAX_LAYERS: usize = 8;

// The Unreal material's distance and macro defaults (`FAR_TILING_FACTOR` and
// `DISTANCE_PARAMS` in tir_import.py; a tir-cli test checks they agree), so the preview shows
// what a fresh push shows.
/// Each layer's far tiling, as a multiple of its tiling.
pub const FAR_TILING_FACTOR: f32 = 8.0;
/// Camera distance (m) where each layer starts fading from its tiling to its far tiling.
pub const FAR_START_M: f32 = 15.0;
/// Camera distance (m) where only the far tiling is left.
pub const FAR_END_M: f32 = 90.0;
/// Size (m) of the lighter and darker patches that break up repeats.
pub const MACRO_SIZE_M: f32 = 120.0;
/// How much lighter or darker those patches are (0.25 = ±25 %).
pub const MACRO_STRENGTH: f32 = 0.25;

/// What a texture is for. Each role has one texture array of a fixed size, so eight layers
/// cost three bindings, not twenty-four.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TexRole {
    Albedo = 0,
    Normal = 1,
    Roughness = 2,
}

impl TexRole {
    pub const ALL: [TexRole; 3] = [TexRole::Albedo, TexRole::Normal, TexRole::Roughness];

    /// Edge length every texture of this role is resized to.
    pub fn size(self) -> u32 {
        match self {
            TexRole::Albedo => 1024,
            TexRole::Normal | TexRole::Roughness => 512,
        }
    }

    /// Bytes per texel on the GPU: sRGB RGBA colour, two-channel normal (x, y), one-channel
    /// roughness.
    pub fn channels(self) -> usize {
        match self {
            TexRole::Albedo => 4,
            TexRole::Normal => 2,
            TexRole::Roughness => 1,
        }
    }

    pub(crate) fn format(self) -> wgpu::TextureFormat {
        match self {
            TexRole::Albedo => wgpu::TextureFormat::Rgba8UnormSrgb,
            TexRole::Normal => wgpu::TextureFormat::Rg8Unorm,
            TexRole::Roughness => wgpu::TextureFormat::R8Unorm,
        }
    }

    pub(crate) fn mip_count(self) -> u32 {
        self.size().ilog2() + 1
    }
}

/// One texture ready for the GPU: `role.size()` square, with every mip level down to 1 × 1.
#[derive(Debug)]
pub struct LayerTexture {
    /// Content key (from the file's hash): equal keys are never uploaded twice.
    pub key: u64,
    pub role: TexRole,
    pub mips: Vec<Vec<u8>>,
}

fn srgb_to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_u8(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

impl LayerTexture {
    /// From tightly packed RGBA8 pixels already `role.size()` square. Colour mips average in
    /// linear light, so the far view keeps the texture's true mean colour; normal mips are
    /// renormalised; the normal's x and y are kept as they are (DirectX convention: green
    /// points along +v, which the viewport maps to +z on flat ground).
    pub fn from_rgba(key: u64, role: TexRole, rgba: &[u8]) -> Self {
        let n = role.size() as usize;
        assert_eq!(rgba.len(), n * n * 4, "texture must be {n}² RGBA8");
        // Level 0 as floats, in the space mips average in.
        let ch = match role {
            TexRole::Albedo => 4,
            TexRole::Normal => 3,
            TexRole::Roughness => 1,
        };
        let lut: Vec<f32> = (0..=255u8).map(srgb_to_linear).collect();
        let mut level: Vec<f32> = Vec::with_capacity(n * n * ch);
        for px in rgba.as_chunks::<4>().0 {
            match role {
                TexRole::Albedo => {
                    level.extend([
                        lut[px[0] as usize],
                        lut[px[1] as usize],
                        lut[px[2] as usize],
                    ]);
                    level.push(f32::from(px[3]) / 255.0);
                }
                TexRole::Normal => {
                    let v = [px[0], px[1], px[2]].map(|c| f32::from(c) / 127.5 - 1.0);
                    level.extend(normalised(v));
                }
                TexRole::Roughness => level.push(f32::from(px[0]) / 255.0),
            }
        }
        let mut mips = vec![];
        let mut size = n;
        loop {
            mips.push(encode(role, &level));
            if size == 1 {
                break;
            }
            let half = size / 2;
            let mut next = vec![0.0f32; half * half * ch];
            for y in 0..half {
                for x in 0..half {
                    let o = (y * half + x) * ch;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let i = ((2 * y + dy) * size + 2 * x + dx) * ch;
                        for k in 0..ch {
                            next[o + k] += level[i + k] * 0.25;
                        }
                    }
                    if role == TexRole::Normal {
                        let v = normalised([next[o], next[o + 1], next[o + 2]]);
                        next[o..o + 3].copy_from_slice(&v);
                    }
                }
            }
            level = next;
            size = half;
        }
        LayerTexture { key, role, mips }
    }
}

fn normalised(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-6 {
        [0.0, 0.0, 1.0]
    } else {
        v.map(|c| c / l)
    }
}

fn encode(role: TexRole, level: &[f32]) -> Vec<u8> {
    match role {
        TexRole::Albedo => level
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                [
                    linear_to_srgb_u8(p[0]),
                    linear_to_srgb_u8(p[1]),
                    linear_to_srgb_u8(p[2]),
                    (p[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                ]
            })
            .collect(),
        TexRole::Normal => level
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| {
                [p[0], p[1]].map(|c| ((c * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
            })
            .collect(),
        TexRole::Roughness => level
            .iter()
            .map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
            .collect(),
    }
}

/// One layer as the preview draws it.
#[derive(Clone, Debug)]
pub struct LayerLook {
    /// Linear multiplier on the colour.
    pub tint: [f32; 3],
    /// Metres one texture repeat covers.
    pub tiling_m: f32,
    pub roughness_scale: f32,
    /// Height blend (albedo luminance stands in for height) instead of a plain cross-fade.
    pub height_blend: bool,
    /// Height-blend contrast, 0 soft to 1 crisp.
    pub sharpness: f32,
    /// Project from the sides as well as from above (`MaterialLayer::triplanar`); otherwise
    /// from above only, as Unreal does.
    pub triplanar: bool,
    /// Mean colour of the colour texture (linear, untinted): what the layer shows without it.
    pub mean: [f32; 3],
    pub albedo: Option<Arc<LayerTexture>>,
    pub normal: Option<Arc<LayerTexture>>,
    pub roughness: Option<Arc<LayerTexture>>,
}

impl LayerLook {
    pub fn texture(&self, role: TexRole) -> Option<&Arc<LayerTexture>> {
        match role {
            TexRole::Albedo => self.albedo.as_ref(),
            TexRole::Normal => self.normal.as_ref(),
            TexRole::Roughness => self.roughness.as_ref(),
        }
    }
}

/// The whole material for the preview, up to [`MAX_LAYERS`] layers.
#[derive(Clone, Debug, Default)]
pub struct MaterialLook {
    pub layers: Vec<LayerLook>,
}

impl MaterialLook {
    /// True when at least one layer has a texture to show; otherwise the mean colours are the
    /// whole preview.
    pub fn has_textures(&self) -> bool {
        self.layers
            .iter()
            .any(|l| TexRole::ALL.iter().any(|&r| l.texture(r).is_some()))
    }
}

/// Per-pixel layer weights for the GPU: two RGBA8 array slices (layers 0–3, then 4–7).
#[derive(Clone, Debug, PartialEq)]
pub struct PackedWeights {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl PackedWeights {
    /// Pack up to eight weight fields of `w × h` (each 0..1; extra layers are dropped).
    pub fn pack(weights: &[&[f32]], w: u32, h: u32) -> Self {
        let n = w as usize * h as usize;
        let mut data = vec![0u8; n * 8];
        for (k, layer) in weights.iter().take(MAX_LAYERS).enumerate() {
            let (slice, ch) = (k / 4, k % 4);
            for (i, &v) in layer.iter().take(n).enumerate() {
                data[slice * n * 4 + i * 4 + ch] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
        PackedWeights { w, h, data }
    }

    /// These weights averaged down to fit `budget` (8 bytes a pixel), or `None` when they
    /// already fit. Cheap to call where they are cooked, so the UI never has to.
    pub fn fitted(&self, budget: crate::ViewBudget) -> Option<PackedWeights> {
        let k = budget.factor(self.w, self.h, 8);
        if k == 1 {
            return None;
        }
        let (w, h) = (self.w.div_ceil(k), self.h.div_ceil(k));
        let (n_in, n_out) = (self.w as usize * self.h as usize, w as usize * h as usize);
        let mut data = vec![0u8; n_out * 8];
        for slice in 0..2 {
            for y in 0..h {
                for x in 0..w {
                    let (x0, y0) = (x * k, y * k);
                    let (x1, y1) = ((x0 + k).min(self.w), (y0 + k).min(self.h));
                    let mut sum = [0u32; 4];
                    for yy in y0..y1 {
                        for xx in x0..x1 {
                            let i = slice * n_in * 4
                                + (yy as usize * self.w as usize + xx as usize) * 4;
                            for (s, &v) in sum.iter_mut().zip(&self.data[i..i + 4]) {
                                *s += u32::from(v);
                            }
                        }
                    }
                    let n = (x1 - x0) * (y1 - y0);
                    let o = slice * n_out * 4 + (y as usize * w as usize + x as usize) * 4;
                    for (d, s) in data[o..o + 4].iter_mut().zip(sum) {
                        *d = ((s + n / 2) / n) as u8;
                    }
                }
            }
        }
        Some(PackedWeights { w, h, data })
    }

    /// Layer `k`'s weight at pixel `i`, 0..1.
    #[cfg(test)]
    pub(crate) fn get(&self, k: usize, i: usize) -> f32 {
        let n = self.w as usize * self.h as usize;
        f32::from(self.data[(k / 4) * n * 4 + i * 4 + k % 4]) / 255.0
    }
}

/// The final blend weights of one pixel. Weight-blend layers keep their weights. When a
/// height-blend layer is present, each layer's score is its weight raised or lowered by its
/// height (albedo luminance, 0..1; weight-blend layers count as a neutral 0.5), and layers
/// within a band below the top score share the pixel, the band narrowing with sharpness.
/// Layers with no weight never show. The CPU copy of the blend in terrain.wgsl, which the
/// tests check the shader against.
#[cfg(test)]
pub(crate) fn blend_weights(w: &[f32], height: &[f32], looks: &[LayerLook]) -> Vec<f32> {
    let active = |k: usize| w[k] > 1e-3;
    let sharp = (0..w.len())
        .filter(|&k| active(k) && looks[k].height_blend)
        .map(|k| looks[k].sharpness)
        .fold(None, |a: Option<f32>, s| Some(a.map_or(s, |a| a.max(s))));
    let Some(sharp) = sharp else {
        return w.to_vec();
    };
    let score: Vec<f32> = (0..w.len())
        .map(|k| {
            let h = if looks[k].height_blend {
                height[k]
            } else {
                0.5
            };
            w[k] + (h - 0.5) * HEIGHT_INFLUENCE
        })
        .collect();
    let top = (0..w.len())
        .filter(|&k| active(k))
        .map(|k| score[k])
        .fold(f32::MIN, f32::max);
    let band = band_width(sharp);
    let b: Vec<f32> = (0..w.len())
        .map(|k| {
            if active(k) {
                (score[k] - top + band).max(0.0)
            } else {
                0.0
            }
        })
        .collect();
    let sum: f32 = b.iter().sum();
    b.iter().map(|x| x / sum).collect()
}

/// How far a layer's height moves its score.
#[cfg(test)]
const HEIGHT_INFLUENCE: f32 = 0.5;

#[cfg(test)]
fn band_width(sharpness: f32) -> f32 {
    0.5 + (0.04 - 0.5) * sharpness.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(height_blend: bool, sharpness: f32) -> LayerLook {
        LayerLook {
            tint: [1.0; 3],
            tiling_m: 4.0,
            roughness_scale: 1.0,
            height_blend,
            sharpness,
            triplanar: false,
            mean: [0.2; 3],
            albedo: None,
            normal: None,
            roughness: None,
        }
    }

    #[test]
    fn weight_blend_keeps_the_weights() {
        let looks = [look(false, 0.5), look(false, 0.5), look(false, 0.5)];
        let w = [0.2, 0.5, 0.3];
        assert_eq!(blend_weights(&w, &[0.9, 0.1, 0.5], &looks), w.to_vec());
    }

    #[test]
    fn height_blend_lets_the_higher_layer_through_and_sums_to_one() {
        let looks = [look(false, 0.5), look(true, 0.5)];
        let up = blend_weights(&[0.5, 0.5], &[0.5, 0.9], &looks);
        let down = blend_weights(&[0.5, 0.5], &[0.5, 0.1], &looks);
        assert!(up[1] > 0.6 && down[1] < 0.4, "{up:?} {down:?}");
        for b in [&up, &down] {
            assert!((b.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        }
        // Crisper blends give the winner more.
        let crisp = blend_weights(
            &[0.5, 0.5],
            &[0.5, 0.9],
            &[look(false, 0.5), look(true, 1.0)],
        );
        assert!(crisp[1] > up[1], "{crisp:?} {up:?}");
        // A layer with no weight never shows, however high its texture.
        let looks3 = [look(true, 0.5), look(true, 0.5), look(true, 0.5)];
        let b = blend_weights(&[0.6, 0.4, 0.0], &[0.0, 0.0, 1.0], &looks3);
        assert_eq!(b[2], 0.0);
        assert!((b[0] + b[1] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn weights_pack_into_two_slices_of_four() {
        let layers: Vec<Vec<f32>> = (0..8).map(|k| vec![k as f32 / 7.0; 6]).collect();
        let refs: Vec<&[f32]> = layers.iter().map(|l| l.as_slice()).collect();
        let p = PackedWeights::pack(&refs, 3, 2);
        assert_eq!(p.data.len(), 3 * 2 * 8);
        for k in 0..8 {
            for i in 0..6 {
                assert!((p.get(k, i) - k as f32 / 7.0).abs() <= 0.5 / 255.0 + 1e-6);
            }
        }
    }

    #[test]
    fn weights_over_the_budget_are_averaged_down_per_layer() {
        let (w, h) = (6, 4);
        let a: Vec<f32> = (0..w * h).map(|i| (i % 2) as f32).collect();
        let b: Vec<f32> = a.iter().map(|v| 1.0 - v).collect();
        let p = PackedWeights::pack(&[&a, &b, &a, &b, &a], w, h);
        let roomy = crate::ViewBudget {
            max_side: 8192,
            max_bytes: crate::VIEW_BUDGET_BYTES,
        };
        assert!(p.fitted(roomy).is_none());
        let tight = crate::ViewBudget {
            max_side: 3,
            max_bytes: crate::VIEW_BUDGET_BYTES,
        };
        let f = p.fitted(tight).unwrap();
        assert_eq!((f.w, f.h), (3, 2));
        // Columns alternate 0 and 1, so every 2 × 2 block averages to a half, in both slices.
        for k in 0..5 {
            for i in 0..6 {
                assert!((f.get(k, i) - 0.5).abs() < 1.0 / 255.0, "{k} {i}");
            }
        }
    }

    #[test]
    fn colour_mips_keep_the_mean_in_linear_light() {
        // Black and white checker: the 1×1 mip is mid grey in linear light (sRGB ≈ 188), not
        // 128, so far views keep the same brightness as near ones.
        let n = TexRole::Albedo.size() as usize;
        let mut rgba = vec![0u8; n * n * 4];
        for y in 0..n {
            for x in 0..n {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                rgba[(y * n + x) * 4..][..4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let t = LayerTexture::from_rgba(1, TexRole::Albedo, &rgba);
        assert_eq!(t.mips.len() as u32, TexRole::Albedo.mip_count());
        let last = t.mips.last().unwrap();
        assert_eq!(last.len(), 4);
        assert!((i32::from(last[0]) - 188).abs() <= 1, "{last:?}");
    }

    #[test]
    fn normal_mips_stay_unit_length() {
        let n = TexRole::Normal.size() as usize;
        // Two tilted normals side by side average to straight up.
        let mut rgba = vec![0u8; n * n * 4];
        for y in 0..n {
            for x in 0..n {
                let px = if x % 2 == 0 {
                    [218, 128, 218, 255]
                } else {
                    [38, 128, 218, 255]
                };
                rgba[(y * n + x) * 4..][..4].copy_from_slice(&px);
            }
        }
        let t = LayerTexture::from_rgba(2, TexRole::Normal, &rgba);
        assert_eq!(t.mips[0].len(), n * n * 2);
        let m1 = &t.mips[1];
        // x ≈ 0 (128) at mip 1, so z ≈ 1 after renormalising.
        assert!((i32::from(m1[0]) - 128).abs() <= 1, "{:?}", &m1[..2]);
    }
}
