//! Unreal Engine landscape maths: valid sizes, Z scale, 16-bit encoding, naming and import help.
//! Everything is in metres on the Tír side so students never do Z-scale maths.

pub mod bridge;
pub mod splines;
pub use bridge::*;
pub use splines::{
    MAX_SPLINE_POINTS, SPLINE_POINT_SPACING_M, SplinePath, SplinePoint, landscape_m, spline_path,
    spline_point_cm,
};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tir_core::Field;

const QUADS: [u32; 6] = [7, 15, 31, 63, 127, 255];
const MAX_VERTICES: u32 = 8192;
const MAX_COMPONENTS_PER_SIDE: u32 = 32;
/// Raw 16-bit value that represents zero height.
const RAW_ZERO: f32 = 32768.0;
/// Raw steps per metre at Z scale 100.
const STEPS_PER_M: f32 = 128.0;

/// One valid Unreal landscape layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LandscapeLayout {
    pub vertices: u32,
    pub components_per_side: u32,
    pub sections_per_component: u32,
    pub quads_per_section: u32,
}

/// Every valid layout up to 8192 vertices per side, sorted by size, one per size.
pub fn valid_layouts() -> Vec<LandscapeLayout> {
    let mut all = Vec::new();
    for components in 1..=MAX_COMPONENTS_PER_SIDE {
        for sections in [1u32, 2] {
            for quads in QUADS {
                let vertices = components * sections * quads + 1;
                if vertices <= MAX_VERTICES {
                    all.push(LandscapeLayout {
                        vertices,
                        components_per_side: components,
                        sections_per_component: sections,
                        quads_per_section: quads,
                    });
                }
            }
        }
    }
    all.sort_by_key(|l| (l.vertices, l.components_per_side));
    all.dedup_by_key(|l| l.vertices);
    all
}

pub fn is_valid_size(vertices: u32) -> bool {
    valid_layouts().iter().any(|l| l.vertices == vertices)
}

/// Closest of the common sizes by absolute difference; a tie goes to the larger size.
/// Snapping to the common sizes keeps imports on sizes Epic documents and students recognise.
pub fn nearest_valid_size(vertices: u32) -> LandscapeLayout {
    let size = common_sizes()
        .into_iter()
        .min_by_key(|&s| (s.abs_diff(vertices), std::cmp::Reverse(s)))
        .expect("common sizes are never empty");
    valid_layouts()
        .into_iter()
        .find(|l| l.vertices == size)
        .expect("common sizes are valid layouts")
}

pub fn common_sizes() -> [u32; 6] {
    [505, 1009, 2017, 4033, 8129, 8161]
}

/// Z scale that makes the 16-bit range exactly cover `range_m` metres.
pub fn z_scale_for_range(range_m: f32) -> f32 {
    range_m * 100.0 / 512.0
}

/// Everything needed to import a heightmap into Unreal by hand or by script.
///
/// Every number is for the terrain at real size; `scale` ("Size in Unreal") shrinks or grows
/// the landscape evenly, heights included, and Unreal applies it to the transform (see
/// [`UeImport::ue_xy_scale`]). The height image is the same at any scale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UeImport {
    pub layout: LandscapeLayout,
    /// 100 x metres per vertex.
    pub xy_scale: f32,
    pub z_scale: f32,
    /// Landscape actor Z location in cm so raw 32768 maps to the mid height.
    pub location_z_cm: f32,
    /// "Size in Unreal": 1 m in Tír is `scale` m in Unreal, across and up. Sidecars written
    /// before it existed, and every real-size push, leave it out.
    #[serde(default = "real_size", skip_serializing_if = "is_real_size")]
    pub scale: f32,
    pub height_min_m: f32,
    pub height_max_m: f32,
    /// Metres represented by raw 32768 (the mid height).
    pub raw_zero_m: f32,
    /// Default "Tir".
    pub edit_layer: String,
    /// Paint-layer weightmaps written next to the heightmap (none when not exported).
    #[serde(default)]
    pub layers: Vec<PaintLayer>,
    /// The landscape material to build from the paint layers, when the project has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialSpec>,
    /// Drawn paths that shape the result, as Landscape Splines (guides only; see [`splines`]).
    /// A push without any leaves it out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<SplinePath>,
    /// Lay Unreal's basic plane along each spline ("Road meshes"). Only written with paths.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spline_meshes: bool,
}

fn real_size() -> f32 {
    1.0
}

fn is_real_size(s: &f32) -> bool {
    *s == 1.0
}

impl UeImport {
    /// Unreal's landscape Scale X and Y at this push's size.
    pub fn ue_xy_scale(&self) -> f32 {
        self.xy_scale * self.scale
    }

    /// Unreal's landscape Scale Z at this push's size.
    pub fn ue_z_scale(&self) -> f32 {
        self.z_scale * self.scale
    }

    /// Unreal's landscape Location Z (cm) at this push's size.
    pub fn ue_location_z_cm(&self) -> f32 {
        self.location_z_cm * self.scale
    }
}

/// Version of the `material` block; Unreal refuses a newer one with a plain message.
pub const MATERIAL_SPEC_VERSION: u32 = 1;

/// The landscape material in a push (the Tír ⇄ Unreal contract in `docs/build/MATERIALS-PLAN.md`).
/// Every layer name is also a weight-blended paint layer of the same push.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialSpec {
    pub version: u32,
    /// "directx" (green down, Unreal's own) or "opengl" (Unreal flips green).
    #[serde(default = "directx")]
    pub normal_convention: String,
    pub layers: Vec<MaterialLayerSpec>,
}

/// Normal maps Tír sends are in Unreal's own (DirectX) convention.
pub const NORMAL_CONVENTION: &str = "directx";

fn directx() -> String {
    NORMAL_CONVENTION.into()
}

/// Texture files Unreal's side imports.
pub const TEXTURE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "tga"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialLayerSpec {
    pub name: String,
    /// Texture files in the push folder, named `tex-<first 16 hex of sha256>.<ext>`.
    pub albedo: Option<String>,
    /// DirectX convention (green down), as Unreal expects.
    pub normal: Option<String>,
    pub roughness: Option<String>,
    /// Metres one texture repeat covers.
    pub tiling_m: f32,
    /// Linear RGB.
    pub tint: [f32; 3],
    pub roughness_scale: f32,
    pub blend: tir_core::Blend,
    pub sharpness: f32,
    /// Mean albedo colour, sRGB 0..1 (before the tint); the colour to use without textures.
    pub fallback: [f32; 3],
    /// Project the textures from the sides as well as from above (triplanar), so steep walls
    /// do not show stretched streaks. Absent means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub triplanar: bool,
    /// A height texture file in the push folder; absent when the layer has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<String>,
    /// Which channel of `roughness` holds roughness: "r" (default, omitted) or "g" (ORM map).
    #[serde(
        default,
        skip_serializing_if = "tir_core::RoughnessChannel::is_default"
    )]
    pub roughness_channel: tir_core::RoughnessChannel,
}

/// One paint layer (weightmap) for the landscape material: an 8-bit greyscale PNG the size of
/// the heightmap, 255 = fully this layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaintLayer {
    /// Unreal target-layer name, e.g. "Grass"; the landscape material's layer names must match.
    pub name: String,
    /// File name, in the same folder as the heightmap.
    pub file: String,
    /// True for the surface layers, whose weights add up to 1 everywhere. False for extra
    /// masks (water flow, deposits) that a material reads on top.
    pub weight_blend: bool,
}

pub fn plan_import(
    f_w: u32,
    f_h: u32,
    extent_size_m: f32,
    height_min_m: f32,
    height_max_m: f32,
    edit_layer: &str,
) -> UeImport {
    let layout = nearest_valid_size(f_w.max(f_h));
    let range = (height_max_m - height_min_m).max(1.0);
    let mid = (height_min_m + height_max_m) / 2.0;
    UeImport {
        layout,
        xy_scale: extent_size_m / (layout.vertices - 1) as f32 * 100.0,
        // Slightly wider than the range so the exact maximum rounds to 65535, not 65536.
        z_scale: z_scale_for_range(range * 1.0001),
        location_z_cm: mid * 100.0,
        scale: 1.0,
        height_min_m,
        height_max_m,
        raw_zero_m: mid,
        edit_layer: edit_layer.to_string(),
        layers: Vec::new(),
        material: None,
        paths: Vec::new(),
        spline_meshes: false,
    }
}

fn steps_per_m(imp: &UeImport) -> f32 {
    STEPS_PER_M * 100.0 / imp.z_scale
}

pub fn encode_u16(h_m: f32, imp: &UeImport) -> u16 {
    let raw = RAW_ZERO + (h_m - imp.raw_zero_m) * steps_per_m(imp);
    raw.round().clamp(0.0, 65535.0) as u16
}

pub fn decode_u16(raw: u16, imp: &UeImport) -> f32 {
    imp.raw_zero_m + (raw as f32 - RAW_ZERO) / steps_per_m(imp)
}

/// Resample to the layout size and encode row-major.
pub fn encode_field(f: &Field, imp: &UeImport) -> Vec<u16> {
    let n = imp.layout.vertices;
    let r = if f.w == n && f.h == n {
        f.clone()
    } else {
        f.resampled(n, n)
    };
    r.data.iter().map(|&h| encode_u16(h, imp)).collect()
}

pub fn tile_name(base: &str, x: u32, y: u32) -> String {
    format!("{base}_x{x}_y{y}")
}

/// Markdown step-by-step import instructions with the numbers filled in.
pub fn cheat_sheet(imp: &UeImport, png_path: &str) -> String {
    let l = &imp.layout;
    let s = imp.scale;
    let size = if s == 1.0 {
        "**1 m in Tír = 1 m in Unreal.**".to_string()
    } else {
        format!(
            "**Size in Unreal: {pct} % of real size.** 1 m in Tír is {s} m in Unreal, across and up; \
material tiling stays in real metres.",
            pct = fmt_g(s * 100.0),
            s = fmt_g(s),
        )
    };
    format!(
        "# Importing your terrain into Unreal Engine 5.8\n\n\
{size} Type these numbers exactly and nothing else needs calculating.\n\n\
Heights run from {min:.2} m to {max:.2} m.\n\n\
1. Open your level and switch to **Landscape** mode.\n\
2. Choose **Manage > New**, then **Import from file**.\n\
3. Under Heightmap File, select `{png}`.\n\
4. Set the landscape size to {v} x {v} vertices: {c} x {c} components, {s} section(s) per component, {q} quads per section.\n\
5. Set **Location** Z to **{loc:.2}** (centimetres).\n\
6. Set **Scale** X to **{xy:.2}**, Y to **{xy:.2}**, Z to **{z:.2}**.\n\
7. Tick **Enable Edit Layers**, then click **Import**.\n\
8. In the Layers panel, create an edit layer named **{layer}**.\n\n\
Check: the landscape should span {span:.0} m on each side and rise {range:.2} m from lowest to highest point.\n{layers}",
        min = imp.height_min_m * s,
        max = imp.height_max_m * s,
        png = png_path,
        v = l.vertices,
        c = l.components_per_side,
        s = l.sections_per_component,
        q = l.quads_per_section,
        loc = imp.ue_location_z_cm(),
        xy = imp.ue_xy_scale(),
        z = imp.ue_z_scale(),
        layer = imp.edit_layer,
        span = imp.ue_xy_scale() / 100.0 * (l.vertices - 1) as f32,
        range = (imp.height_max_m - imp.height_min_m) * s,
        layers = layers_section(&imp.layers),
    ) + &material_section(imp.material.as_ref())
        + &splines::splines_section(&imp.paths)
}

/// `0.25` as "0.25", `25.0` as "25": up to four decimals, no trailing zeros.
fn fmt_g(v: f32) -> String {
    let t = format!("{v:.4}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The material part of the cheat sheet; empty when the push has no material.
fn material_section(m: Option<&MaterialSpec>) -> String {
    let Some(m) = m else {
        return String::new();
    };
    let rows: String = m
        .layers
        .iter()
        .map(|l| {
            let tex = |t: &Option<String>| t.as_deref().map_or("none".into(), |f| format!("`{f}`"));
            format!(
                "- **{}**: colour {}, normal {}, roughness {}; repeats every {:.2} m\n",
                l.name,
                tex(&l.albedo),
                tex(&l.normal),
                tex(&l.roughness),
                l.tiling_m
            )
        })
        .collect();
    format!(
        "\n## Landscape material\n\n\
This push carries a landscape material with {n} layer(s), one per paint layer above:\n\n{rows}\n\
**With the Tír bridge** a base material `M_TirLandscape_…` and an instance `MI_Tir_<landscape>` are \
built in `/Game/Tir/Materials/` and given to the landscape. Change tiling, tint, roughness or \
sharpness on the instance in Unreal: Tír keeps your values when it sends again.\n\n\
**By hand:** import the textures (normal maps are DirectX style; set roughness maps to linear, not \
sRGB), then in your landscape material give each layer a Landscape Layer Blend input with the same \
name, sampling its textures with Landscape Layer Coords at the tiling above.\n",
        n = m.layers.len(),
    )
}

/// The material-layers part of the cheat sheet; empty when no weightmaps were written.
fn layers_section(layers: &[PaintLayer]) -> String {
    if layers.is_empty() {
        return String::new();
    }
    let list = |blend: bool| {
        layers
            .iter()
            .filter(|l| l.weight_blend == blend)
            .map(|l| format!("- **{}**: `{}`\n", l.name, l.file))
            .collect::<String>()
    };
    let extras = list(false);
    let extras = if extras.is_empty() {
        extras
    } else {
        format!(
            "\nExtra masks, not weight-blended (read them in the material with a \
**Landscape Layer Sample** node, for example to darken wet ground):\n\n{extras}"
        )
    };
    format!(
        "\n## Material layers\n\n\
These weightmaps paint the landscape: white is fully that layer. The layers below add up to 1 \
everywhere, so a material with these layers shows what Tír's colour preview shows.\n\n{blended}{extras}\n\
**With the Tír bridge** (`tir_bridge.py`) they are applied for you on the Tír edit layer, with a \
simple material (`/Game/Tir/M_TirLayers`, one colour per layer) when the landscape has none.\n\n\
**By hand:**\n\n\
1. Your landscape material needs a **Landscape Layer Blend** node with one *Weight Blend* layer per \
name above, spelled exactly the same.\n\
2. In **Landscape** mode, open **Paint**. Under **Target Layers**, click **+** next to each layer and \
create a *Weight-Blended Layer (normal)* layer info.\n\
3. Right-click each layer, choose **Import**, and pick its PNG.\n\
4. Or, when you make a new landscape with **Import from file**, pick each layer's PNG in the \
Layers list before clicking **Import**.\n",
        blended = list(true),
    )
}

/// Zero-install import script, run inside the Unreal editor.
pub const PYTHON_FALLBACK: &str = include_str!("tir_import.py");

pub fn write_python_fallback(dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join("tir_import.py");
    std::fs::write(&path, PYTHON_FALLBACK)
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// For tests that check `tir_import.py` with plain Python (no editor).
#[doc(hidden)]
pub mod testing {
    use std::ffi::OsStr;
    use std::process::Command;

    /// The Python 3 interpreter to run. On a developer's machine it is required: a missing one
    /// fails the test, so the check cannot silently stop running. On a build machine (`CI` set)
    /// without one, the test is skipped with a note.
    pub fn python3() -> Option<&'static str> {
        for p in [
            "python3",
            "/opt/homebrew/bin/python3",
            "/usr/local/bin/python3",
            // Windows: the py launcher and python.org's `python`.
            "py",
            "python",
        ] {
            if Command::new(p)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return Some(p);
            }
        }
        if std::env::var_os("CI").is_some() {
            eprintln!(
                "note: python3 not found; skipping the tir_import.py check on this CI machine"
            );
            return None;
        }
        panic!(
            "python3 is needed to check tir_import.py; install it (or set CI=1 on a build machine without it)"
        );
    }

    /// Run `script` with `python3 -B -c` and `args`, panicking with its error output when it
    /// fails. Returns its standard output, or `None` when skipped (see [`python3`]).
    pub fn run_python<S: AsRef<OsStr>>(script: &str, args: &[S]) -> Option<String> {
        let py = python3()?;
        let out = Command::new(py)
            .args(["-B", "-c", script])
            .args(args)
            .output()
            .expect("running python3");
        assert!(
            out.status.success(),
            "python failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    fn imp() -> UeImport {
        plan_import(1024, 1024, 4096.0, 0.0, 4207.0, "Tir")
    }

    #[test]
    fn epic_worked_example() {
        assert!((z_scale_for_range(4207.0) - 821.68).abs() < 0.01);
    }

    #[test]
    fn sizes() {
        for s in common_sizes() {
            assert!(is_valid_size(s), "{s}");
        }
        assert!(!is_valid_size(1000));
        assert_eq!(nearest_valid_size(2000).vertices, 2017);
        assert_eq!(nearest_valid_size(1024).vertices, 1009);
        let l = valid_layouts();
        assert!(l.windows(2).all(|w| w[0].vertices < w[1].vertices));
        for x in &l {
            assert_eq!(
                x.vertices,
                x.components_per_side * x.sections_per_component * x.quads_per_section + 1
            );
        }
    }

    #[test]
    fn round_trip() {
        let i = imp();
        let tol = i.z_scale / 100.0 / 128.0;
        for h in [0.0, 1.5, 100.25, 2000.0, 4200.0] {
            let d = decode_u16(encode_u16(h, &i), &i);
            assert!((d - h).abs() <= tol, "{h} -> {d}");
        }
    }

    #[test]
    fn plan_values() {
        let i = imp();
        assert_eq!(i.layout.vertices, 1009);
        assert!((i.xy_scale - 4096.0 / 1008.0 * 100.0).abs() < 1e-3);
        assert!((i.location_z_cm - 210350.0).abs() < 1e-2);
    }

    #[test]
    fn size_in_unreal_scales_the_transform_evenly() {
        let real = imp();
        let json = serde_json::to_string(&real).unwrap();
        assert!(
            !json.contains("\"scale\""),
            "real size writes no scale: {json}"
        );
        assert!(
            !json.contains("\"paths\""),
            "a push without paths writes none: {json}"
        );
        let mut small = imp();
        small.scale = 0.25;
        // X, Y and Z shrink together; the actor's Z moves with the heights.
        assert!((small.ue_xy_scale() - real.xy_scale * 0.25).abs() < 1e-4);
        assert!((small.ue_z_scale() - real.z_scale * 0.25).abs() < 1e-4);
        assert!((small.ue_location_z_cm() - real.location_z_cm * 0.25).abs() < 1e-2);
        let span_m = small.ue_xy_scale() / 100.0 * (small.layout.vertices - 1) as f32;
        assert!((span_m - 1024.0).abs() < 0.01, "{span_m}");
        // The height image is the same at any size: only the transform changes.
        for h in [0.0, 1234.5, 4207.0] {
            assert_eq!(encode_u16(h, &real), encode_u16(h, &small));
        }
        let back: UeImport = serde_json::from_str(&serde_json::to_string(&small).unwrap()).unwrap();
        assert_eq!(back.scale, 0.25);
        // Sidecars written before the setting read as real size.
        let old: UeImport = serde_json::from_str(&json).unwrap();
        assert_eq!(old.scale, 1.0);
        let sheet = cheat_sheet(&small, "t.png");
        assert!(sheet.contains("25 % of real size"), "{sheet}");
        assert!(
            sheet.contains(&format!("{:.2}", small.ue_z_scale())),
            "{sheet}"
        );
        assert!(sheet.contains("span 1024 m"), "{sheet}");
        assert!(!cheat_sheet(&real, "t.png").contains("of real size"));
    }

    #[test]
    fn field_encoding() {
        let i = plan_import(64, 64, 100.0, 0.0, 10.0, "Tir");
        let f = Field::from_fn(64, 64, Extent::square(100.0), |x, _| x as f32 / 8.0);
        let v = encode_field(&f, &i);
        assert_eq!(v.len(), (i.layout.vertices * i.layout.vertices) as usize);
    }

    #[test]
    fn names_and_docs() {
        assert_eq!(tile_name("a", 2, 3), "a_x2_y3");
        let i = imp();
        let s = cheat_sheet(&i, "t.png");
        assert!(s.contains(&format!("{:.2}", i.z_scale)));
        assert!(s.contains("Tir"));
        assert!(s.contains("1 m in Tír = 1 m in Unreal"));
        assert!(!s.contains("Material layers"));
        let mut i = imp();
        i.layers = vec![
            PaintLayer {
                name: "Grass".into(),
                file: "t.layer-Grass.png".into(),
                weight_blend: true,
            },
            PaintLayer {
                name: "Flow".into(),
                file: "t.layer-Flow.png".into(),
                weight_blend: false,
            },
        ];
        let s = cheat_sheet(&i, "t.png");
        assert!(s.contains("## Material layers") && s.contains("`t.layer-Grass.png`"));
        assert!(s.contains("Extra masks") && s.contains("**Flow**"));
        assert!(!s.contains("Landscape material"));
        i.material = Some(MaterialSpec {
            version: MATERIAL_SPEC_VERSION,
            normal_convention: NORMAL_CONVENTION.into(),
            layers: vec![MaterialLayerSpec {
                name: "Grass".into(),
                albedo: Some("tex-0123456789abcdef.jpg".into()),
                normal: None,
                roughness: None,
                tiling_m: 4.0,
                tint: [1.0; 3],
                roughness_scale: 1.0,
                blend: tir_core::Blend::Weight,
                sharpness: 0.5,
                fallback: [0.2, 0.3, 0.1],
                triplanar: false,
                height: None,
                roughness_channel: tir_core::RoughnessChannel::R,
            }],
        });
        let s = cheat_sheet(&i, "t.png");
        assert!(s.contains("## Landscape material") && s.contains("`tex-0123456789abcdef.jpg`"));
        assert!(s.contains("every 4.00 m"), "{s}");
        // Sidecars written before paint layers existed still read.
        let mut old = serde_json::to_value(imp()).unwrap();
        old.as_object_mut().unwrap().remove("layers");
        assert!(
            serde_json::from_value::<UeImport>(old)
                .unwrap()
                .layers
                .is_empty()
        );
    }

    #[test]
    fn python_fallback() {
        assert!(PYTHON_FALLBACK.contains("landscape_import_heightmap_from_render_target"));
        // Material layers go in as weight patches on named target layers.
        assert!(PYTHON_FALLBACK.contains("create_weight_patch"));
        assert!(PYTHON_FALLBACK.contains("LevelFactory"));
        // The sidecar's textured material: base per structure, instance that keeps the student's values.
        assert!(PYTHON_FALLBACK.contains("M_TirLandscape_"));
        assert!(PYTHON_FALLBACK.contains("MI_Tir_"));
        assert!(PYTHON_FALLBACK.contains("set_metadata_tag"));
        assert!(PYTHON_FALLBACK.contains("TC_NORMALMAP"));
        let d = std::env::temp_dir().join(format!("tir_ue_test_{}", std::process::id()));
        let p = write_python_fallback(&d).unwrap();
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.starts_with('#') || s.starts_with("import"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The material block is untrusted input: check its validation with plain Python (no editor),
    /// on Tír's own golden sample and on hand-made bad blocks. Needs python3 (see
    /// [`testing::python3`]).
    #[test]
    fn python_material_validation() {
        let d = std::env::temp_dir().join(format!("tir_ue_mat_{}", std::process::id()));
        write_python_fallback(&d).unwrap();
        std::fs::write(d.join("tex-0123456789abcdef.png"), b"png").unwrap();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/tex-0123456789abcdef.png"), b"png").unwrap();
        let sample = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/spikes/ue-headless/material_sidecar_sample.json"
        );
        let script = r#"
import json, os, sys
sys.path.insert(0, sys.argv[1])
import tir_import as t
d = sys.argv[1]
# Tir's golden sample (written by the build, see tir-cli/tests/materials.rs) parses, paint layers included.
side = json.load(open(sys.argv[2]))
gold = side["ue"]["material"]
for l in gold["layers"]:
    for role in ("albedo", "normal", "roughness"):
        if l.get(role):
            open(os.path.join(d, l[role]), "wb").write(b"x")
g = t.parse_material(gold, d)
assert [l["name"] for l in g["layers"]] == [l["name"] for l in gold["layers"]]
assert all(t.layer_name_ok(l["name"]) for l in side["ue"]["layers"])
def layer(**kw):
    l = {"name": "Grass", "albedo": "tex-0123456789abcdef.png", "normal": None, "roughness": None,
         "tiling_m": 4.0, "tint": [1, 1, 1], "roughness_scale": 1.0, "blend": "weight", "sharpness": 0.5,
         "fallback": [0.22, 0.36, 0.12]}
    l.update(kw)
    return l
ok = t.parse_material({"version": 1, "layers": [layer(), layer(name="Rock", albedo=None, blend="height")]}, d)
assert ok["normal_convention"] == "directx"
assert ok["layers"][0]["albedo"][1] == "T_tex_0123456789abcdef_C", ok
# One file as colour and as roughness: two assets, each imported with its own settings.
both = t.parse_material({"version": 1, "layers": [layer(roughness="tex-0123456789abcdef.png")]}, d)
assert both["layers"][0]["albedo"][1] != both["layers"][0]["roughness"][1], both
# Tir's smallest tiling, a float32 0.05 widened to double, is accepted.
t.parse_material({"version": 1, "layers": [layer(tiling_m=0.05000000074505806)]}, d)
same = t.material_sig(ok) == t.material_sig(t.parse_material(
    {"version": 1, "layers": [layer(tiling_m=9.0), layer(name="Rock", albedo=None, blend="height")]}, d))
assert same, "tiling is not structure"
assert t.material_sig(ok) != t.material_sig(t.parse_material({"version": 1, "layers": [layer()]}, d))
# Triplanar is structure: a rock layer projected from the sides is another base.
tri = t.parse_material({"version": 1, "layers": [layer(triplanar=True), layer(name="Rock", albedo=None, blend="height")]}, d)
assert tri["layers"][0]["triplanar"] and not ok["layers"][0]["triplanar"]
assert t.material_sig(tri) != t.material_sig(ok)
bad = [
    {"version": 2, "layers": [layer()]},
    {"version": 1, "layers": []},
    {"version": 1, "layers": [layer(name="L%d" % i) for i in range(9)]},
    {"version": 1, "layers": [layer(name="Gr/ass")]},
    {"version": 1, "layers": [layer(), layer()]},
    {"version": 1, "layers": [layer(albedo="../escape.png")]},
    {"version": 1, "layers": [layer(albedo="/etc/passwd")]},
    {"version": 1, "layers": [layer(albedo="missing.png")]},
    {"version": 1, "layers": [layer(tiling_m=float("nan"))]},
    {"version": 1, "layers": [layer(tiling_m=0.0)]},
    {"version": 1, "layers": [layer(tint=[1, 1])]},
    {"version": 1, "layers": [layer(roughness_scale=True)]},
    {"version": 1, "layers": [layer(blend="alpha")]},
    {"version": 1, "normal_convention": "metal", "layers": [layer()]},
    # The version is the integer 1, nothing that merely compares equal to it.
    {"version": True, "layers": [layer()]},
    {"version": 1.0, "layers": [layer()]},
    {"version": "1", "layers": [layer()]},
    {"layers": [layer()]},
    # Texture paths are plain file names in the push folder.
    {"version": 1, "layers": [layer(albedo="sub/tex-0123456789abcdef.png")]},
    {"version": 1, "layers": [layer(albedo="./tex-0123456789abcdef.png")]},
    # Below Tir's smallest tiling.
    {"version": 1, "layers": [layer(tiling_m=0.049)]},
    # Names Tir used to make, which Unreal's layer assets cannot take.
    {"version": 1, "layers": [layer(name="Layer 4")]},
    {"version": 1, "layers": [layer(name="Wet-mud")]},
    # Triplanar is true or false, nothing that merely looks like it.
    {"version": 1, "layers": [layer(triplanar=1)]},
    {"version": 1, "layers": [layer(triplanar="yes")]},
]
for b in bad:
    try:
        t.parse_material(b, d)
    except ValueError:
        continue
    raise AssertionError("accepted %r" % b)
print("ok")
"#;
        let ran = testing::run_python(script, &[d.as_os_str(), std::ffi::OsStr::new(sample)]);
        let _ = std::fs::remove_dir_all(&d);
        if let Some(out) = ran {
            assert_eq!(out.trim(), "ok");
        }
    }
}
