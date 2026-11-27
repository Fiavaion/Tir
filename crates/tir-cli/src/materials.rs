//! The landscape material (`materials.toml`) at build time: per-layer weights from the surface
//! model or graph masks, the textures written into a push by content hash, and the M1 viewport
//! preview (each layer's mean colour times its tint, blended by the weights) and the M3
//! textured preview (each layer's textures decoded for the viewport, cached by file version).

use crate::layers::LayerImage;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;
use tir_core::{
    CancelToken, ColourField, CookTarget, Engine, Field, Graph, LayerMask, Materials, NodeId, Value,
};
use tir_viewport::{LayerLook, LayerTexture, MaterialLook, PackedWeights, TexRole};

/// Linear colour of a layer that has no colour texture (mid grey).
pub const NO_ALBEDO: [f32; 3] = [0.214, 0.214, 0.214];

/// Graph nodes whose outputs the material's masks read.
pub fn mask_sources(graph: &Graph, m: &Materials) -> Vec<NodeId> {
    let mut v: Vec<NodeId> = m
        .layers
        .iter()
        .filter_map(|l| match l.mask {
            LayerMask::Node { node, .. } if graph.nodes.contains_key(&node) => Some(node),
            _ => None,
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Each material layer's weight per pixel, summing to 1 everywhere: the layer's mask (the sum
/// of its surface-model layers, or a graph mask), divided by the total where masks overlap,
/// with the first layer filling wherever they leave a gap (Splat Mixer's rule). `surface` holds
/// the surface model's weight-blended layers; a missing graph mask counts as empty.
pub fn weights(
    m: &Materials,
    surface: &[LayerImage],
    cooked: &HashMap<NodeId, Vec<Value>>,
    n: usize,
) -> Vec<Vec<f32>> {
    let raw: Vec<Vec<f32>> = m
        .layers
        .iter()
        .map(|l| match &l.mask {
            LayerMask::Surface { surface: names } => {
                let mut w = vec![0.0f32; n];
                for img in surface
                    .iter()
                    .filter(|i| i.weight_blend && names.contains(&i.name))
                {
                    for (a, &b) in w.iter_mut().zip(&img.bytes) {
                        *a += f32::from(b) / 255.0;
                    }
                }
                w
            }
            LayerMask::Node { node, pin } => cooked
                .get(node)
                .and_then(|v| v.get(*pin as usize))
                .and_then(|v| v.field())
                .filter(|f| f.data.len() == n)
                .map(|f| f.data.iter().map(|x| x.clamp(0.0, 1.0)).collect())
                .unwrap_or_else(|| vec![0.0; n]),
        })
        .collect();
    normalise(raw)
}

/// Make per-pixel weights sum to 1: overlaps are divided by the total, gaps go to layer 0.
pub fn normalise(mut w: Vec<Vec<f32>>) -> Vec<Vec<f32>> {
    let Some(n) = w.first().map(|l| l.len()) else {
        return w;
    };
    for i in 0..n {
        let sum: f32 = w.iter().map(|l| l[i].max(0.0)).sum();
        if sum > 1.0 {
            for l in w.iter_mut() {
                l[i] = l[i].max(0.0) / sum;
            }
        } else {
            for l in w.iter_mut() {
                l[i] = l[i].max(0.0);
            }
            w[0][i] += 1.0 - sum;
        }
    }
    w
}

/// 8-bit weightmaps that sum to exactly 255 at every pixel (largest remainders round up).
pub fn quantise(w: &[Vec<f32>]) -> Vec<Vec<u8>> {
    let Some(n) = w.first().map(|l| l.len()) else {
        return vec![];
    };
    let mut out = vec![vec![0u8; n]; w.len()];
    let mut order: Vec<(f32, usize)> = Vec::with_capacity(w.len());
    for i in 0..n {
        let mut total = 0u32;
        order.clear();
        for (k, l) in w.iter().enumerate() {
            let x = l[i].clamp(0.0, 1.0) * 255.0;
            let f = x.floor();
            out[k][i] = f as u8;
            total += f as u32;
            order.push((x - f, k));
        }
        // Stable: equal remainders go to the earlier layer.
        order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for &(_, k) in order.iter().take(255u32.saturating_sub(total) as usize) {
            out[k][i] = out[k][i].saturating_add(1);
        }
    }
    out
}

/// The paint layers for a push with a material: one weight-blended layer per material layer
/// (kept even where it is nowhere, since the material names it), then the surface model's
/// extra masks that do not clash with a layer name.
pub fn paint_layers(m: &Materials, w: &[Vec<f32>], extras: Vec<LayerImage>) -> Vec<LayerImage> {
    let mut out: Vec<LayerImage> = m
        .layers
        .iter()
        .zip(quantise(w))
        .map(|(l, bytes)| LayerImage {
            name: l.name.clone(),
            bytes,
            weight_blend: true,
        })
        .collect();
    for e in extras.into_iter().filter(|e| !e.weight_blend) {
        if !m
            .layers
            .iter()
            .any(|l| l.name.eq_ignore_ascii_case(&e.name))
        {
            out.push(e);
        }
    }
    out
}

/// A texture's bytes: the file inside the project folder, else the built-in starter file of
/// that name. Paths outside the project folder are refused.
pub fn read_texture(dir: Option<&Path>, path: &str) -> Result<Cow<'static, [u8]>> {
    if let Some(d) = dir
        && let Ok(full) = tir_nodes::util::resolve_project_path(Some(d), path, "material")
        && let Ok(b) = std::fs::read(full)
    {
        return Ok(Cow::Owned(b));
    }
    if let Some(b) = tir_project::starter::bytes(path) {
        return Ok(Cow::Borrowed(b));
    }
    anyhow::bail!("the texture `{path}` is missing or outside the project folder")
}

/// A texture file as the caches know it: where it is read from, when it last changed and its
/// size. A changed file gets a new key, so nothing stale is served.
type FileKey = (PathBuf, Option<SystemTime>, u64);

/// The cache key of the texture [`read_texture`] would read, or `None` when there is none.
fn texture_key(dir: Option<&Path>, path: &str) -> Option<FileKey> {
    if let Some(d) = dir
        && let Ok(full) = tir_nodes::util::resolve_project_path(Some(d), path, "material")
        && let Ok(md) = std::fs::metadata(&full)
        && md.is_file()
    {
        return Some((full, md.modified().ok(), md.len()));
    }
    tir_project::starter::bytes(path).map(|b| (PathBuf::from(path), None, b.len() as u64))
}

/// `key`'s entry in `cache`, made by `make` the first time.
fn cached<V: Clone>(
    cache: &'static OnceLock<Mutex<HashMap<FileKey, V>>>,
    key: FileKey,
    make: impl FnOnce() -> V,
) -> V {
    let cache = cache.get_or_init(Default::default);
    if let Some(v) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return v;
    }
    let v = make();
    if let Ok(mut c) = cache.lock() {
        c.insert(key, v.clone());
    }
    v
}

/// First 16 hex digits of the SHA-256 of `bytes`.
pub fn content_hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `tex-<hash>.<ext>`: the name a texture gets in a push, so Unreal imports each once.
pub fn texture_file_name(bytes: &[u8], path: &str) -> String {
    texture_name(&content_hash(bytes), path)
}

fn texture_name(hash: &str, path: &str) -> String {
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()) && !e.is_empty())
        .unwrap_or_else(|| "bin".into());
    format!("tex-{hash}.{ext}")
}

/// Linear 0..1 to sRGB 0..1.
pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The mean colour of an sRGB image, in linear RGB, from about 65 000 evenly spaced pixels.
/// `None` when the bytes are not an image Tír can read.
pub fn mean_albedo(bytes: &[u8]) -> Option<[f32; 3]> {
    let img = image::load_from_memory(bytes).ok()?.to_rgb8();
    let n = img.as_raw().len() / 3;
    let step = (n / 65_536).max(1);
    let mut sum = [0.0f64; 3];
    let mut count = 0.0f64;
    for px in img.as_raw().as_chunks::<3>().0.iter().step_by(step) {
        for k in 0..3 {
            sum[k] += f64::from(srgb_to_linear(px[k]));
        }
        count += 1.0;
    }
    Some(sum.map(|s| (s / count.max(1.0)) as f32))
}

/// The mean colour (linear) of the texture at `path`, read once per file version (path,
/// modified time and size). `None` when it is missing or not an image.
pub fn texture_mean(dir: Option<&Path>, path: &str) -> Option<[f32; 3]> {
    static MEANS: OnceLock<Mutex<HashMap<FileKey, Option<[f32; 3]>>>> = OnceLock::new();
    let key = texture_key(dir, path)?;
    cached(&MEANS, key, || {
        read_texture(dir, path).ok().and_then(|b| mean_albedo(&b))
    })
}

/// A layer's colour without textures, linear: its colour texture's mean, or mid grey.
pub fn fallback(l: &tir_core::MaterialLayer, dir: Option<&Path>) -> [f32; 3] {
    l.albedo
        .as_deref()
        .and_then(|p| texture_mean(dir, p))
        .unwrap_or(NO_ALBEDO)
}

/// Copy one texture into `out` as `tex-<hash>.<ext>` (skipped when it is there already) and
/// return that name. The hash is cached per file version, so an unchanged file is not read
/// again for a push that already has it.
fn export_texture(dir: Option<&Path>, p: &str, out: &Path) -> Result<String> {
    static HASHES: OnceLock<Mutex<HashMap<FileKey, String>>> = OnceLock::new();
    let ext = Path::new(p)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    anyhow::ensure!(
        tir_ue::TEXTURE_EXTENSIONS.contains(&ext.as_str()),
        "`{p}` is not a PNG, JPG or TGA image"
    );
    let key = texture_key(dir, p)
        .with_context(|| format!("`{p}` is missing or outside the project folder"))?;
    let mut bytes = None;
    let hash = cached(&HASHES, key, || {
        bytes = read_texture(dir, p).ok();
        bytes.as_deref().map(content_hash).unwrap_or_default()
    });
    anyhow::ensure!(!hash.is_empty(), "`{p}` could not be read");
    let name = texture_name(&hash, p);
    let to = out.join(&name);
    if !to.exists() {
        let bytes = match bytes {
            Some(b) => b,
            None => read_texture(dir, p)?,
        };
        std::fs::write(&to, &bytes).with_context(|| format!("writing {}", to.display()))?;
    }
    Ok(name)
}

/// Write the material's textures into `out` (each file once, named by content) and describe
/// them for Unreal. A texture that cannot be sent (missing, outside the project folder, not an
/// image Unreal's side imports) is left out with a warning: its layer shows its plain colour
/// instead, and the rest of the push goes ahead.
pub fn export(
    m: &Materials,
    dir: Option<&Path>,
    out: &Path,
) -> Result<(tir_ue::MaterialSpec, Vec<String>)> {
    std::fs::create_dir_all(out)?;
    let mut layers = vec![];
    let mut warnings = vec![];
    for l in &m.layers {
        let mut tex = |what: &str, p: &Option<String>| -> Option<String> {
            let p = p.as_deref()?;
            export_texture(dir, p, out)
                .map_err(|e| {
                    warnings.push(format!(
                        "Layer {}: the {what} texture was left out ({e:#}).",
                        l.name
                    ))
                })
                .ok()
        };
        let albedo = tex("colour", &l.albedo);
        let normal = tex("normal", &l.normal);
        let roughness = tex("roughness", &l.roughness);
        let height = tex("height", &l.height);
        let fallback = match albedo {
            Some(_) => fallback(l, dir),
            None => NO_ALBEDO,
        };
        layers.push(tir_ue::MaterialLayerSpec {
            name: l.name.clone(),
            albedo,
            normal,
            roughness,
            tiling_m: l.tiling_m,
            tint: l.tint,
            roughness_scale: l.roughness_scale,
            blend: l.blend,
            sharpness: l.sharpness,
            fallback: fallback.map(linear_to_srgb),
            triplanar: l.triplanar(),
            height,
            roughness_channel: l.roughness_channel,
        });
    }
    Ok((
        tir_ue::MaterialSpec {
            version: tir_ue::MATERIAL_SPEC_VERSION,
            normal_convention: tir_ue::NORMAL_CONVENTION.into(),
            layers,
        },
        warnings,
    ))
}

/// The preview colour: each layer's mean colour times its tint, blended by `w`.
pub fn preview_colour(
    m: &Materials,
    dir: Option<&Path>,
    w: &[Vec<f32>],
    like: &Field,
) -> ColourField {
    let colours: Vec<[f32; 3]> = m
        .layers
        .iter()
        .map(|l| {
            let f = fallback(l, dir);
            [f[0] * l.tint[0], f[1] * l.tint[1], f[2] * l.tint[2]]
        })
        .collect();
    let mut c = ColourField::new(like.w, like.h, like.extent);
    for (i, px) in c.data.iter_mut().enumerate() {
        let mut rgb = [0.0f32; 3];
        for (l, col) in w.iter().zip(&colours) {
            for k in 0..3 {
                rgb[k] += l[i] * col[k];
            }
        }
        *px = [rgb[0], rgb[1], rgb[2], 1.0];
    }
    c
}

/// Decoded viewport textures kept at most; past this the cache starts again (each colour
/// texture is about 5.6 MB with its mips).
const MAX_DECODED: usize = 48;

/// Decode `bytes` for the viewport at `role`'s size, keyed by their content hash.
fn decode_texture(bytes: &[u8], role: TexRole) -> Option<LayerTexture> {
    let key = u64::from_str_radix(&content_hash(bytes), 16).ok()?;
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let n = role.size();
    let img = if img.dimensions() == (n, n) {
        img
    } else {
        image::imageops::resize(&img, n, n, image::imageops::FilterType::Triangle)
    };
    Some(LayerTexture::from_rgba(key, role, img.as_raw()))
}

type Decoded = HashMap<(FileKey, TexRole), Option<Arc<LayerTexture>>>;

/// Viewport textures decoded so far, by file version and role.
static DECODED: OnceLock<Mutex<Decoded>> = OnceLock::new();

/// The texture at `path` decoded for the viewport, once per file version and role. `None`
/// when it is missing, outside the project folder or not an image. The cache holds at most
/// [`MAX_DECODED`] entries and starts again when full.
fn viewport_texture(dir: Option<&Path>, path: &str, role: TexRole) -> Option<Arc<LayerTexture>> {
    let key = (texture_key(dir, path)?, role);
    let cache = DECODED.get_or_init(Default::default);
    if let Some(v) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return v;
    }
    let v = read_texture(dir, path)
        .ok()
        .and_then(|b| decode_texture(&b, role))
        .map(Arc::new);
    // Two workers may decode the same file at once: the first one stored wins, so every caller
    // gets the same texture (and the renderer sees one content key, one `Arc`).
    match cache.lock() {
        Ok(mut c) => {
            if c.len() >= MAX_DECODED && !c.contains_key(&key) {
                c.clear();
            }
            c.entry(key).or_insert(v).clone()
        }
        Err(_) => v,
    }
}

/// Entries in the viewport texture cache.
#[cfg(test)]
fn decoded_len() -> usize {
    DECODED
        .get()
        .and_then(|c| c.lock().ok().map(|c| c.len()))
        .unwrap_or(0)
}

/// The material as the textured preview draws it. Textures come from the decode cache, so the
/// same file always gives the same `Arc` and slider edits cost nothing. Without `textured`
/// nothing is decoded and the layers keep only their mean colours.
pub fn look(m: &Materials, dir: Option<&Path>, textured: bool) -> MaterialLook {
    MaterialLook {
        layers: m
            .layers
            .iter()
            .take(tir_viewport::MAX_LAYERS)
            .map(|l| {
                let tex = |p: &Option<String>, role| {
                    p.as_deref()
                        .filter(|_| textured)
                        .and_then(|p| viewport_texture(dir, p, role))
                };
                LayerLook {
                    tint: l.tint,
                    tiling_m: l.tiling_m,
                    roughness_scale: l.roughness_scale,
                    height_blend: l.blend == tir_core::material::Blend::Height,
                    sharpness: l.sharpness,
                    triplanar: l.triplanar(),
                    mean: fallback(l, dir),
                    albedo: tex(&l.albedo, TexRole::Albedo),
                    normal: tex(&l.normal, TexRole::Normal),
                    roughness: tex(&l.roughness, TexRole::Roughness),
                }
            })
            .collect(),
    }
}

/// What the viewport shows for a material: the blended mean colour, each layer's weight, and
/// the textured look with the weights packed for the GPU.
pub struct MaterialPreview {
    pub colour: Arc<ColourField>,
    pub weights: Vec<Arc<Field>>,
    pub look: Arc<MaterialLook>,
    pub packed: Arc<PackedWeights>,
}

/// Cook what the material reads (surface model and graph masks) at `target` and blend the
/// preview colour over `height`, the result being shown. Runs on the cook worker.
#[allow(clippy::too_many_arguments)]
pub fn preview(
    graph: &Graph,
    engine: &Engine,
    m: &Materials,
    colour_node: Option<NodeId>,
    height: &Field,
    target: &CookTarget,
    cancel: &CancelToken,
    dir: Option<&Path>,
    textured: bool,
) -> Result<MaterialPreview> {
    let mut nodes = crate::layers::layer_sources(graph, colour_node);
    nodes.extend(mask_sources(graph, m));
    let cooked = if nodes.is_empty() {
        HashMap::new()
    } else {
        engine.cook_nodes(graph, &nodes, target, cancel, dir)?.0
    };
    let surface = crate::layers::surface_layers(graph, engine, &cooked, colour_node, height)?;
    let w = weights(m, &surface, &cooked, height.data.len());
    let colour = Arc::new(preview_colour(m, dir, &w, height));
    let refs: Vec<&[f32]> = w.iter().map(|l| l.as_slice()).collect();
    let packed = Arc::new(PackedWeights::pack(&refs, height.w, height.h));
    let look = Arc::new(look(m, dir, textured));
    let weights = w
        .into_iter()
        .map(|data| {
            Arc::new(Field {
                data,
                ..Field::new(height.w, height.h, height.extent)
            })
        })
        .collect();
    Ok(MaterialPreview {
        colour,
        weights,
        look,
        packed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{Extent, MaterialLayer};

    fn img(name: &str, v: u8, n: usize) -> LayerImage {
        LayerImage {
            name: name.into(),
            bytes: vec![v; n],
            weight_blend: true,
        }
    }

    fn assert_sums_to_one(w: &[Vec<f32>]) {
        for i in 0..w[0].len() {
            let s: f32 = w.iter().map(|l| l[i]).sum();
            assert!((s - 1.0).abs() < 1e-5, "pixel {i}: {s}");
        }
        for q in quantise(w)
            .iter()
            .fold(vec![0u32; w[0].len()], |mut acc, l| {
                for (a, &b) in acc.iter_mut().zip(l) {
                    *a += u32::from(b);
                }
                acc
            })
        {
            assert_eq!(q, 255);
        }
    }

    #[test]
    fn surface_layer_names_match_the_surface_model() {
        assert_eq!(
            tir_core::material::SURFACE_LAYERS,
            tir_nodes::colour::SURFACE_LAYERS
        );
    }

    #[test]
    fn surface_groups_split_and_normalise() {
        let n = 4;
        let surface = vec![
            img("Grass", 100, n),
            img("Soil", 50, n),
            img("Rock", 60, n),
            img("Snow", 45, n),
        ];
        let w = weights(&Materials::starter(), &surface, &HashMap::new(), n);
        assert_eq!(w.len(), 3);
        assert!((w[0][0] - 150.0 / 255.0).abs() < 1e-5);
        assert!((w[1][0] - 60.0 / 255.0).abs() < 1e-5);
        assert!((w[2][0] - 45.0 / 255.0).abs() < 1e-5);
        assert_sums_to_one(&w);
    }

    #[test]
    fn graph_masks_mixed_with_surface_groups_and_gaps_go_to_the_first_layer() {
        let n = 3;
        let e = Extent::square(10.0);
        let mut mask = Field::new(3, 1, e);
        mask.data = vec![0.0, 0.5, 1.0];
        let cooked = HashMap::from([(
            NodeId(7),
            vec![
                Value::Height(Arc::new(Field::new(3, 1, e))),
                Value::Mask(Arc::new(mask)),
            ],
        )]);
        let mut m = Materials::starter();
        m.layers[2].mask = LayerMask::Node {
            node: NodeId(7),
            pin: 1,
        };
        // Only rock from the surface model, 0.4 everywhere.
        let surface = vec![img("Rock", 102, n)];
        let w = weights(&m, &surface, &cooked, n);
        // Pixel 0: rock 0.4, snow 0, the gap of 0.6 is grass.
        assert!((w[0][0] - 0.6).abs() < 1e-5 && (w[1][0] - 0.4).abs() < 1e-5);
        // Pixel 2: rock 0.4 + snow 1.0 overlap and are divided by 1.4.
        assert!(w[0][2].abs() < 1e-6 && (w[2][2] - 1.0 / 1.4).abs() < 1e-5);
        assert_sums_to_one(&w);
        // A mask whose node is gone is empty, so the first layer fills.
        let w = weights(&m, &[], &HashMap::new(), n);
        assert!(w[0].iter().all(|&x| (x - 1.0).abs() < 1e-6));
    }

    #[test]
    fn one_and_eight_layers() {
        let n = 5;
        let one = Materials {
            layers: vec![MaterialLayer::new("Only")],
        };
        let w = weights(&one, &[], &HashMap::new(), n);
        assert_eq!(w, vec![vec![1.0; n]]);
        assert_sums_to_one(&w);
        let surface: Vec<LayerImage> = tir_core::material::SURFACE_LAYERS
            .iter()
            .enumerate()
            .map(|(i, s)| img(s, (i * 13) as u8, n))
            .collect();
        let eight = Materials {
            layers: (0..8)
                .map(|i| {
                    let mut l = MaterialLayer::new(&format!("L{i}"));
                    l.mask = LayerMask::Surface {
                        surface: vec![tir_core::material::SURFACE_LAYERS[i % 7].into()],
                    };
                    l
                })
                .collect(),
        };
        let w = weights(&eight, &surface, &HashMap::new(), n);
        assert_eq!(w.len(), 8);
        assert_sums_to_one(&w);
        let p = paint_layers(&eight, &w, vec![]);
        assert_eq!(p.len(), 8);
        assert!(p.iter().all(|l| l.weight_blend));
    }

    #[test]
    fn quantised_weights_sum_to_255_even_when_thirds() {
        let w = normalise(vec![
            vec![1.0 / 3.0; 2],
            vec![1.0 / 3.0; 2],
            vec![1.0 / 3.0; 2],
        ]);
        let q = quantise(&w);
        assert_eq!(
            u32::from(q[0][0]) + u32::from(q[1][0]) + u32::from(q[2][0]),
            255
        );
    }

    #[test]
    fn textures_are_hashed_deduplicated_and_confined() {
        let proj = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(proj.path().join("materials")).unwrap();
        std::fs::write(proj.path().join("materials/mine.PNG"), b"same bytes").unwrap();
        std::fs::write(proj.path().join("materials/copy.png"), b"same bytes").unwrap();
        let mut m = Materials::starter();
        m.layers[0].roughness = Some("materials/mine.PNG".into());
        m.layers[1].roughness = Some("materials/copy.png".into());
        let (spec, warnings) = export(&m, Some(proj.path()), out.path()).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let r0 = spec.layers[0].roughness.clone().unwrap();
        assert_eq!(spec.layers[1].roughness.as_ref(), Some(&r0));
        assert_eq!(r0, format!("tex-{}.png", content_hash(b"same bytes")));
        assert_eq!(content_hash(b"abc"), "ba7816bf8f01cfea");
        // Starter textures come from the app when the project folder has none yet.
        let a = spec.layers[0].albedo.as_ref().unwrap();
        assert!(
            a.starts_with("tex-") && a.ends_with(".jpg") && a.len() == 24,
            "{a}"
        );
        // 3 albedo + 3 normal + 3 starter roughness (grass and rock replaced) - 2 + 1 shared.
        let files = std::fs::read_dir(out.path()).unwrap().count();
        assert_eq!(files, 8);
        // Grass is olive (more green than blue), snow is bright, rock is grey.
        let [g, r, s] = [0, 1, 2].map(|i| spec.layers[i].fallback);
        // sRGB, as the contract says.
        let lin = fallback(&m.layers[2], None);
        assert!((s[0] - linear_to_srgb(lin[0])).abs() < 1e-6 && s[0] > lin[0]);
        assert_eq!(spec.normal_convention, "directx");
        assert!(g[1] > 1.2 * g[2] && g[0] < 1.5 * g[1], "{g:?}");
        assert!(
            s.iter().zip(r).all(|(&c, d)| c > 0.3 && c > d),
            "{s:?} {r:?}"
        );
        assert!((r[0] - r[2]).abs() < 0.1, "{r:?}");
    }

    /// A real PNG of one colour.
    fn png(rgb: [u8; 3]) -> Vec<u8> {
        let mut b = std::io::Cursor::new(vec![]);
        image::RgbImage::from_pixel(4, 4, image::Rgb(rgb))
            .write_to(&mut b, image::ImageFormat::Png)
            .unwrap();
        b.into_inner()
    }

    #[test]
    fn textures_outside_the_project_are_left_out_not_read() {
        // root/proj.tir is the project; root/secret.png sits beside it, outside.
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("proj.tir");
        std::fs::create_dir_all(proj.join("materials")).unwrap();
        let secret = root.path().join("secret.png");
        std::fs::write(&secret, png([200, 0, 0])).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, proj.join("materials/link.png")).unwrap();
        let mut outside = vec!["../secret.png".to_string(), secret.display().to_string()];
        if cfg!(unix) {
            outside.push("materials/link.png".into());
        }
        // Missing, and not a format Unreal's side imports.
        std::fs::write(proj.join("materials/a.tif"), b"x").unwrap();
        let refused = outside
            .iter()
            .cloned()
            .chain(["materials/gone.png".into(), "materials/a.tif".into()]);
        for p in refused {
            let out = tempfile::tempdir().unwrap();
            let mut m = Materials::starter();
            m.layers[0].albedo = Some(p.clone());
            let (spec, warnings) = export(&m, Some(&proj), out.path()).unwrap();
            assert_eq!(spec.layers[0].albedo, None, "{p}");
            assert_eq!(
                spec.layers[0].fallback,
                NO_ALBEDO.map(linear_to_srgb),
                "{p}"
            );
            assert!(
                warnings.len() == 1 && warnings[0].contains("Layer Grass: the colour texture"),
                "{p}: {warnings:?}"
            );
            // The rest of the material still goes.
            assert!(spec.layers[0].normal.is_some() && spec.layers[1].albedo.is_some());
            for e in std::fs::read_dir(out.path()).unwrap() {
                let b = std::fs::read(e.unwrap().path()).unwrap();
                assert_ne!(b, png([200, 0, 0]), "{p}: the outside file was copied");
            }
        }
    }

    #[test]
    fn texture_colours_are_cached_per_file_version() {
        let proj = tempfile::tempdir().unwrap();
        let f = proj.path().join("materials/c.png");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        let (red, blue) = (png([255, 0, 0]), png([0, 0, 255]));
        assert_eq!(red.len(), blue.len());
        std::fs::write(&f, &red).unwrap();
        let when = std::fs::metadata(&f).unwrap().modified().unwrap();
        let mean = || texture_mean(Some(proj.path()), "materials/c.png").unwrap();
        assert!(mean()[0] > 0.9);
        // Same path, size and time: the cached colour, without reading the file.
        std::fs::write(&f, &blue).unwrap();
        let file = std::fs::File::options().write(true).open(&f).unwrap();
        file.set_modified(when).unwrap();
        assert!(mean()[0] > 0.9);
        // A newer file is read again.
        file.set_modified(when + std::time::Duration::from_secs(5))
            .unwrap();
        assert!(mean()[2] > 0.9 && mean()[0] < 0.1);
    }

    #[test]
    fn starter_pack_decodes_at_its_sizes() {
        for (_, slot, path) in tir_core::material::STARTER_TEXTURES {
            let b = tir_project::starter::bytes(path).unwrap();
            let img = image::load_from_memory(b).unwrap();
            let want = if slot == "normal" { 512 } else { 1024 };
            assert_eq!((img.width(), img.height()), (want, want), "{path}");
            if slot == "normal" {
                // Mostly facing up: blue high, red and green around the middle.
                let rgb = img.to_rgb8();
                let px = rgb.get_pixel(256, 256);
                assert!(px[2] > 128, "{path}: {px:?}");
            }
        }
    }

    /// Held by tests that use the process-wide viewport texture cache ([`DECODED`]): the
    /// bounded-cache test fills it past [`MAX_DECODED`], which clears it, and a test running
    /// beside it would see its own textures decoded again (a new `Arc`).
    fn decode_cache_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn viewport_textures_are_decoded_once_and_keyed_by_content() {
        let _cache = decode_cache_lock();
        let proj = tempfile::tempdir().unwrap();
        let dir = proj.path().join("materials");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), png([10, 200, 30])).unwrap();
        std::fs::write(dir.join("b.png"), png([10, 200, 30])).unwrap();
        let mut m = Materials::starter();
        m.layers[0].albedo = Some("materials/a.png".into());
        m.layers[1].albedo = Some("materials/b.png".into());
        m.layers[2].albedo = Some("materials/gone.png".into());
        let d = Some(proj.path());
        let first = look(&m, d, true);
        let (a, b) = (
            first.layers[0].albedo.clone().unwrap(),
            first.layers[1].albedo.clone().unwrap(),
        );
        // Resized to the colour size, with a full mip chain.
        assert_eq!(a.mips[0].len(), 1024 * 1024 * 4);
        assert_eq!(a.mips.len(), 11);
        // Same bytes under two names: one content key, so the GPU gets one copy's worth.
        assert_eq!(a.key, b.key);
        // A missing texture leaves that slot to the mean colour (mid grey here).
        assert!(first.layers[2].albedo.is_none());
        assert_eq!(first.layers[2].mean, NO_ALBEDO);
        // Starter normals and roughness come from the app.
        assert_eq!(
            first.layers[0].normal.as_ref().unwrap().mips[0].len(),
            512 * 512 * 2
        );
        // Slider edits reuse the decoded textures.
        m.layers[0].tiling_m = 9.0;
        m.layers[0].tint = [0.5, 1.0, 1.0];
        let second = look(&m, d, true);
        assert!(Arc::ptr_eq(&a, second.layers[0].albedo.as_ref().unwrap()));
        assert_eq!(second.layers[0].tiling_m, 9.0);
        // A changed file is decoded again under a new key.
        let f = dir.join("a.png");
        let when = std::fs::metadata(&f).unwrap().modified().unwrap();
        std::fs::write(&f, png([200, 10, 30])).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(when + std::time::Duration::from_secs(5))
            .unwrap();
        let third = look(&m, d, true);
        assert_ne!(third.layers[0].albedo.as_ref().unwrap().key, a.key);
        // No material textures at all: nothing for the textured preview to draw.
        let mut bare = Materials::starter();
        for l in &mut bare.layers {
            (l.albedo, l.normal, l.roughness) = (None, None, None);
        }
        assert!(!look(&bare, d, true).has_textures());
        // With the textured preview off nothing is decoded; the mean colours stay.
        let off = look(&m, d, false);
        assert!(!off.has_textures());
        assert_eq!(off.layers[2].mean, NO_ALBEDO);
    }

    #[test]
    fn the_viewport_texture_cache_stays_bounded() {
        let _cache = decode_cache_lock();
        let proj = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(proj.path().join("materials")).unwrap();
        for i in 0..=MAX_DECODED {
            let name = format!("materials/r{i}.png");
            std::fs::write(proj.path().join(&name), png([i as u8, 7, 9])).unwrap();
            assert!(viewport_texture(Some(proj.path()), &name, TexRole::Roughness).is_some());
            assert!(decoded_len() <= MAX_DECODED, "{} entries", decoded_len());
        }
    }

    #[test]
    fn parallel_decodes_share_one_texture() {
        let _cache = decode_cache_lock();
        let proj = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(proj.path().join("materials")).unwrap();
        std::fs::write(proj.path().join("materials/p.png"), png([1, 2, 3])).unwrap();
        let d = proj.path().to_path_buf();
        let got: Vec<Arc<LayerTexture>> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8)
                .map(|_| {
                    let d = d.clone();
                    s.spawn(move || {
                        viewport_texture(Some(&d), "materials/p.png", TexRole::Albedo).unwrap()
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(got.iter().all(|t| Arc::ptr_eq(t, &got[0])));
    }

    #[test]
    fn the_preview_uses_the_unreal_materials_distance_settings() {
        // tir_import.py: FAR_TILING_FACTOR and DISTANCE_PARAMS.
        let py = tir_ue::PYTHON_FALLBACK;
        let num = |after: &str| -> f32 {
            let at = py
                .find(after)
                .unwrap_or_else(|| panic!("{after} not in tir_import.py"))
                + after.len();
            py[at..]
                .trim_start_matches([' ', '=', ',', '"'])
                .split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .next()
                .unwrap()
                .parse()
                .unwrap()
        };
        assert_eq!(num("\nFAR_TILING_FACTOR"), tir_viewport::FAR_TILING_FACTOR);
        assert_eq!(num("(\"Far Start (m)\""), tir_viewport::FAR_START_M);
        assert_eq!(num("(\"Far End (m)\""), tir_viewport::FAR_END_M);
        assert_eq!(num("(\"Macro Size (m)\""), tir_viewport::MACRO_SIZE_M);
        assert_eq!(num("(\"Macro Strength\""), tir_viewport::MACRO_STRENGTH);
        // Triplanar follows the layer, as Unreal's does: the starter rock wraps, grass does not.
        let l = look(&Materials::starter(), None, false);
        assert_eq!(
            l.layers.iter().map(|l| l.triplanar).collect::<Vec<_>>(),
            [false, true, false]
        );
    }
}
