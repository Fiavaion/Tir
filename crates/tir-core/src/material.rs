//! The landscape material a project sends to Unreal (`materials.toml`): one to eight layers,
//! each with a mask that says where it shows and a texture set that says what it looks like.
//! A project without the file has no material; the surface colours paint it instead.

use crate::graph::NodeId;
use serde::{Deserialize, Serialize};

/// Unreal's landscape material blends at most this many layers comfortably.
pub const MAX_LAYERS: usize = 8;

/// The seven layers of Tír's surface model, which a layer mask can pick from.
pub const SURFACE_LAYERS: [&str; 7] =
    ["Grass", "Soil", "Scree", "Rock", "Riverbed", "Snow", "Sand"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Materials {
    #[serde(default, rename = "layer")]
    pub layers: Vec<MaterialLayer>,
}

/// Where a layer shows: a share of the surface model, or any mask output in the graph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LayerMask {
    Surface { surface: Vec<String> },
    Node { node: NodeId, pin: u16 },
}

impl Default for LayerMask {
    fn default() -> Self {
        LayerMask::Surface { surface: vec![] }
    }
}

/// How a layer meets its neighbours: a plain cross-fade of the weights, or a height blend that
/// lets the bumps of one texture poke through another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blend {
    #[default]
    Weight,
    Height,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialLayer {
    /// The paint layer's name in Unreal.
    pub name: String,
    #[serde(default)]
    pub mask: LayerMask,
    /// Texture files, relative to the project folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub albedo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<String>,
    /// Metres the texture covers before it repeats.
    #[serde(default = "default_tiling")]
    pub tiling_m: f32,
    /// Linear RGB multiplier on the colour.
    #[serde(default = "default_tint")]
    pub tint: [f32; 3],
    #[serde(default = "one")]
    pub roughness_scale: f32,
    #[serde(default)]
    pub blend: Blend,
    /// Height-blend contrast, 0 = soft, 1 = crisp.
    #[serde(default = "half")]
    pub sharpness: f32,
}

fn default_tiling() -> f32 {
    4.0
}
fn default_tint() -> [f32; 3] {
    [1.0; 3]
}
fn one() -> f32 {
    1.0
}
fn half() -> f32 {
    0.5
}

/// Project-relative paths of the starter textures: `(layer, slot, path)`.
pub const STARTER_TEXTURES: [(&str, &str, &str); 9] = [
    ("Grass", "albedo", "materials/starter-grass-albedo.jpg"),
    ("Grass", "normal", "materials/starter-grass-normal.png"),
    (
        "Grass",
        "roughness",
        "materials/starter-grass-roughness.jpg",
    ),
    ("Rock", "albedo", "materials/starter-rock-albedo.jpg"),
    ("Rock", "normal", "materials/starter-rock-normal.png"),
    ("Rock", "roughness", "materials/starter-rock-roughness.jpg"),
    ("Snow", "albedo", "materials/starter-snow-albedo.jpg"),
    ("Snow", "normal", "materials/starter-snow-normal.png"),
    ("Snow", "roughness", "materials/starter-snow-roughness.jpg"),
];

/// The starter texture path for one of the starter sets ("Grass", "Rock", "Snow") and a slot
/// ("albedo", "normal", "roughness").
pub fn starter_texture(set: &str, slot: &str) -> Option<&'static str> {
    STARTER_TEXTURES
        .iter()
        .find(|(s, k, _)| *s == set && *k == slot)
        .map(|(_, _, p)| *p)
}

impl MaterialLayer {
    /// A layer named `name` with no mask and no textures.
    pub fn new(name: &str) -> Self {
        MaterialLayer {
            name: name.into(),
            mask: LayerMask::default(),
            albedo: None,
            normal: None,
            roughness: None,
            tiling_m: default_tiling(),
            tint: default_tint(),
            roughness_scale: 1.0,
            blend: Blend::Weight,
            sharpness: 0.5,
        }
    }

    /// One of the starter layers with its starter textures and surface mask.
    pub fn starter(set: &str, surface: &[&str], tiling_m: f32) -> Self {
        MaterialLayer {
            mask: LayerMask::Surface {
                surface: surface.iter().map(|s| s.to_string()).collect(),
            },
            albedo: starter_texture(set, "albedo").map(String::from),
            normal: starter_texture(set, "normal").map(String::from),
            roughness: starter_texture(set, "roughness").map(String::from),
            tiling_m,
            ..MaterialLayer::new(set)
        }
    }

    /// Which field differs from `other`, in a fixed order; used to merge drags into one step.
    fn changed_fields(&self, other: &MaterialLayer) -> [bool; 10] {
        [
            self.name != other.name,
            self.mask != other.mask,
            self.albedo != other.albedo,
            self.normal != other.normal,
            self.roughness != other.roughness,
            self.tiling_m != other.tiling_m,
            self.tint != other.tint,
            self.roughness_scale != other.roughness_scale,
            self.blend != other.blend,
            self.sharpness != other.sharpness,
        ]
    }
}

impl Materials {
    /// Grass on flats, rock on steep ground, snow up high: the seven surface layers split
    /// three ways.
    pub fn starter() -> Self {
        Materials {
            layers: vec![
                MaterialLayer::starter("Grass", &["Grass", "Soil", "Riverbed", "Sand"], 4.0),
                MaterialLayer::starter("Rock", &["Rock", "Scree"], 8.0),
                MaterialLayer::starter("Snow", &["Snow"], 6.0),
            ],
        }
    }

    /// Bring hand-edited values into range: 1 to 8 layers, unique plain names, finite numbers
    /// in their ranges. Returns `None` when no layers are left.
    pub fn sanitised(mut self) -> Option<Self> {
        self.layers.truncate(MAX_LAYERS);
        if self.layers.is_empty() {
            return None;
        }
        let mut seen: Vec<String> = vec![];
        for (i, l) in self.layers.iter_mut().enumerate() {
            let mut name = plain_name(&l.name);
            if name.is_empty() {
                name = format!("Layer {}", i + 1);
            }
            let base = name.clone();
            let mut n = 2;
            while seen.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                name = format!("{base} {n}");
                n += 1;
            }
            seen.push(name.clone());
            l.name = name;
            l.tiling_m = finite_or(l.tiling_m, default_tiling()).clamp(0.01, 10_000.0);
            l.tint = l.tint.map(|c| finite_or(c, 1.0).clamp(0.0, 4.0));
            l.roughness_scale = finite_or(l.roughness_scale, 1.0).clamp(0.0, 2.0);
            l.sharpness = finite_or(l.sharpness, 0.5).clamp(0.0, 1.0);
            if let LayerMask::Surface { surface } = &mut l.mask {
                surface.retain(|s| SURFACE_LAYERS.contains(&s.as_str()));
                surface.dedup();
            }
        }
        Some(self)
    }

    /// When `a → b` and `b → c` change the same field of the same layer and nothing else
    /// (a slider drag), the two edits are one undo step.
    pub fn same_edit(a: &Materials, b: &Materials, c: &Materials) -> bool {
        fn one(x: &Materials, y: &Materials) -> Option<(usize, usize)> {
            if x.layers.len() != y.layers.len() {
                return None;
            }
            let mut found = None;
            for (i, (l, m)) in x.layers.iter().zip(&y.layers).enumerate() {
                let f = l.changed_fields(m);
                match f.iter().filter(|c| **c).count() {
                    0 => {}
                    1 if found.is_none() => found = Some((i, f.iter().position(|c| *c)?)),
                    _ => return None,
                }
            }
            found
        }
        // A drag that came back to where it started is still the same drag.
        one(b, c).is_some() && (a == b || one(a, b) == one(b, c))
    }
}

fn finite_or(v: f32, d: f32) -> f32 {
    if v.is_finite() { v } else { d }
}

/// Letters, digits, spaces, `-` and `_` only: Unreal names layer assets after it.
pub fn plain_name(s: &str) -> String {
    let s: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(32)
        .collect();
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_splits_all_seven_surface_layers_once() {
        let m = Materials::starter();
        let mut all: Vec<&str> = m
            .layers
            .iter()
            .flat_map(|l| match &l.mask {
                LayerMask::Surface { surface } => surface.iter().map(|s| s.as_str()).collect(),
                LayerMask::Node { .. } => vec![],
            })
            .collect();
        all.sort();
        let mut want = SURFACE_LAYERS.to_vec();
        want.sort();
        assert_eq!(all, want);
        assert_eq!(m.clone().sanitised(), Some(m));
    }

    #[test]
    fn sanitising_fixes_names_counts_and_ranges() {
        let mut m = Materials::starter();
        m.layers[1].name = "Gr/ass".into();
        m.layers[0].name = "grass".into();
        m.layers[2].tiling_m = f32::NAN;
        m.layers[2].sharpness = 7.0;
        m.layers[2].mask = LayerMask::Surface {
            surface: vec!["Snow".into(), "Lava".into()],
        };
        for i in 0..10 {
            m.layers.push(MaterialLayer::new(&format!("L{i}")));
        }
        let s = m.sanitised().unwrap();
        assert_eq!(s.layers.len(), MAX_LAYERS);
        assert_eq!(s.layers[0].name, "grass");
        assert_eq!(s.layers[1].name, "Grass 2");
        assert_eq!(s.layers[2].tiling_m, 4.0);
        assert_eq!(s.layers[2].sharpness, 1.0);
        assert_eq!(
            s.layers[2].mask,
            LayerMask::Surface {
                surface: vec!["Snow".into()]
            }
        );
        assert_eq!(Materials::default().sanitised(), None);
    }

    #[test]
    fn drags_of_one_field_are_the_same_edit() {
        let a = Materials::starter();
        let mut b = a.clone();
        b.layers[0].tiling_m = 5.0;
        let mut c = b.clone();
        c.layers[0].tiling_m = 6.0;
        assert!(Materials::same_edit(&a, &b, &c));
        let mut d = b.clone();
        d.layers[1].tiling_m = 6.0;
        assert!(!Materials::same_edit(&a, &b, &d));
        let mut e = b.clone();
        e.layers[0].sharpness = 0.9;
        assert!(!Materials::same_edit(&a, &b, &e));
        // Back where it started, then on: still one drag.
        assert!(Materials::same_edit(&a, &a, &b));
        assert!(!Materials::same_edit(&a, &b, &b));
    }
}
