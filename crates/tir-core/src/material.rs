//! The landscape material a project sends to Unreal (`materials.toml`): one to eight layers,
//! each with a mask that says where it shows and a texture set that says what it looks like.
//! A project without the file has no material; the surface colours paint it instead.

use crate::graph::NodeId;
use serde::{Deserialize, Serialize};

/// Unreal's landscape material blends at most this many layers comfortably.
pub const MAX_LAYERS: usize = 8;

/// The smallest tiling Tír sends, in metres. `tir_import.py` refuses less (`MIN_TILING_M`).
pub const MIN_TILING_M: f32 = 0.05;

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

/// Which channel of the roughness texture holds roughness: red for a plain roughness map,
/// green for an ORM map (occlusion, roughness, metal).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoughnessChannel {
    #[default]
    R,
    G,
}

impl RoughnessChannel {
    pub fn is_default(&self) -> bool {
        *self == RoughnessChannel::R
    }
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
    /// Project the textures from the sides too (triplanar), so cliffs show no stretched
    /// streaks. Absent means automatic: on for a layer whose mask is Rock or Scree (see
    /// [`MaterialLayer::triplanar`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triplanar: Option<bool>,
    /// A height texture (project-relative): the height blend uses it instead of the colour's
    /// brightness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<String>,
    /// Where the roughness texture keeps roughness (see [`RoughnessChannel`]).
    #[serde(default, skip_serializing_if = "RoughnessChannel::is_default")]
    pub roughness_channel: RoughnessChannel,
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

/// The starter Rock's roughness multiplier: its map averages about 0.5, too shiny for rock;
/// 1.6 makes it about 0.8, matte as dry rock is.
pub const STARTER_ROCK_ROUGHNESS: f32 = 1.6;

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
            triplanar: None,
            height: None,
            roughness_channel: RoughnessChannel::R,
        }
    }

    /// Whether Unreal projects this layer's textures from the sides as well as from above:
    /// the layer's own choice, else on when its mask takes Rock or Scree from the surface
    /// model (steep ground, where a top-down projection streaks).
    pub fn triplanar(&self) -> bool {
        self.triplanar.unwrap_or_else(|| match &self.mask {
            LayerMask::Surface { surface } => surface.iter().any(|s| s == "Rock" || s == "Scree"),
            LayerMask::Node { .. } => false,
        })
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
    fn changed_fields(&self, other: &MaterialLayer) -> [bool; 13] {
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
            self.triplanar != other.triplanar,
            self.height != other.height,
            self.roughness_channel != other.roughness_channel,
        ]
    }
}

/// Indices into `changed_fields` of the settings edited by dragging (tiling, tint, roughness,
/// sharpness). Names, masks, textures and the blend type are discrete edits.
const DRAGGED_FIELDS: [usize; 4] = [5, 6, 7, 9];

impl Materials {
    /// Grass on flats, rock on steep ground, snow up high: the seven surface layers split
    /// three ways.
    pub fn starter() -> Self {
        Materials {
            layers: vec![
                MaterialLayer::starter("Grass", &["Grass", "Soil", "Riverbed", "Sand"], 4.0),
                MaterialLayer {
                    roughness_scale: STARTER_ROCK_ROUGHNESS,
                    ..MaterialLayer::starter("Rock", &["Rock", "Scree"], 8.0)
                },
                MaterialLayer::starter("Snow", &["Snow"], 6.0),
            ],
        }
    }

    /// Bring hand-edited values into range: 1 to 8 layers, unique plain names (see
    /// [`plain_name`]; an empty one becomes `Layer_N`, a clash `Name_2`), finite numbers in
    /// their ranges. Returns `None` when no layers are left.
    pub fn sanitised(mut self) -> Option<Self> {
        self.layers.truncate(MAX_LAYERS);
        if self.layers.is_empty() {
            return None;
        }
        let mut seen: Vec<String> = vec![];
        for (i, l) in self.layers.iter_mut().enumerate() {
            let mut name = plain_name(&l.name);
            if name.is_empty() {
                name = format!("Layer_{}", i + 1);
            }
            let base = name.clone();
            let mut n = 2;
            while seen.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                name = format!("{base}_{n}");
                n += 1;
            }
            seen.push(name.clone());
            l.name = name;
            l.tiling_m = finite_or(l.tiling_m, default_tiling()).clamp(MIN_TILING_M, 10_000.0);
            l.tint = l.tint.map(|c| finite_or(c, 1.0).clamp(0.0, 4.0));
            l.roughness_scale = finite_or(l.roughness_scale, 1.0).clamp(0.0, 2.0);
            l.sharpness = finite_or(l.sharpness, 0.5).clamp(0.0, 1.0);
            for tex in [
                &mut l.albedo,
                &mut l.normal,
                &mut l.roughness,
                &mut l.height,
            ] {
                if tex.as_deref().is_some_and(|p| !is_project_relative(p)) {
                    *tex = None;
                }
            }
            if let LayerMask::Surface { surface } = &mut l.mask {
                surface.retain(|s| SURFACE_LAYERS.contains(&s.as_str()));
                surface.dedup();
            }
        }
        Some(self)
    }

    /// When `a → b` and `b → c` change the same dragged setting (tiling, tint, roughness or
    /// sharpness) of the same layer and nothing else, the two edits can be one undo step.
    /// Where one drag ends and the next begins is the panel's call (`History::seal`).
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
                    1 if found.is_none() => {
                        let field = f.iter().position(|c| *c)?;
                        if !DRAGGED_FIELDS.contains(&field) {
                            return None;
                        }
                        found = Some((i, field));
                    }
                    _ => return None,
                }
            }
            found
        }
        // A drag that came back to where it started is still the same drag.
        one(b, c).is_some() && (a == b || one(a, b) == one(b, c))
    }
}

/// True when `p` names a file inside the project folder: not empty, not absolute or rooted on
/// any platform (`/x`, `\x`, `C:\x`, `C:x`, `\\server\x`), and no `.` or `..` step. Unreal's
/// push copies texture files from these paths, so a hand-edited materials.toml must never
/// point it outside the project. Either slash separates steps.
pub fn is_project_relative(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with(['/', '\\'])
        && !p.contains(':')
        && p.split(['/', '\\'])
            .all(|s| !s.is_empty() && s != "." && s != "..")
}

fn finite_or(v: f32, d: f32) -> f32 {
    if v.is_finite() { v } else { d }
}

/// The longest layer name Tír makes (Unreal's side accepts up to 64).
pub const MAX_NAME_LEN: usize = 32;

/// A layer name as it is being typed: ASCII letters, digits and `_` only, the same rule as
/// `layer_name_ok` in `tir_import.py` (Unreal names layer assets after it). Spaces and `-`
/// become `_`; anything else is dropped.
pub fn typed_name(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            c if c.is_ascii_alphanumeric() || c == '_' => Some(c),
            ' ' | '-' => Some('_'),
            _ => None,
        })
        .take(MAX_NAME_LEN)
        .collect()
}

/// A finished layer name: [`typed_name`] without leading or trailing `_`. May be empty.
pub fn plain_name(s: &str) -> String {
    typed_name(s).trim_matches('_').to_string()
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
    fn rock_wraps_round_cliffs_and_is_matte_by_default() {
        let m = Materials::starter();
        let wrap: Vec<bool> = m.layers.iter().map(|l| l.triplanar()).collect();
        assert_eq!(wrap, [false, true, false]);
        assert_eq!(m.layers[1].roughness_scale, STARTER_ROCK_ROUGHNESS);
        assert_eq!(m.layers[0].roughness_scale, 1.0, "grass is unchanged");
        // Automatic, so a materials.toml written before the setting existed gets it too.
        let old: Materials = serde_json::from_str(
            r#"{"layer": [{"name": "Cliff", "mask": {"surface": ["Scree"]}}]}"#,
        )
        .unwrap();
        assert!(old.layers[0].triplanar.is_none() && old.layers[0].triplanar());
        // An explicit choice wins either way, and the automatic one is not written out.
        let mut l = m.layers[1].clone();
        l.triplanar = Some(false);
        assert!(!l.triplanar());
        let mut g = m.layers[0].clone();
        g.triplanar = Some(true);
        assert!(g.triplanar());
        assert!(!serde_json::to_string(&m).unwrap().contains("triplanar"));
        let mut graph_mask = MaterialLayer::new("Moss");
        graph_mask.mask = LayerMask::Node {
            node: NodeId(3),
            pin: 0,
        };
        assert!(!graph_mask.triplanar());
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
        assert_eq!(s.layers[1].name, "Grass_2");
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
    fn texture_paths_outside_the_project_are_dropped() {
        for ok in ["materials/a.png", "a.jpg", r"materials\b.png"] {
            assert!(is_project_relative(ok), "{ok}");
        }
        for bad in [
            "",
            "/etc/x.png",
            r"\x.png",
            r"C:\x.png",
            "C:x.png",
            r"\\server\share\x.png",
            "../x.png",
            "materials/../../x.png",
            "./x.png",
            "a//b.png",
        ] {
            assert!(!is_project_relative(bad), "{bad}");
        }
        let mut m = Materials::starter();
        m.layers[0].albedo = Some("../../secret.png".into());
        m.layers[1].normal = Some("/abs/n.png".into());
        let s = m.sanitised().unwrap();
        assert_eq!(s.layers[0].albedo, None);
        assert_eq!(s.layers[1].normal, None);
        assert_eq!(
            s.layers[0].normal.as_deref(),
            starter_texture("Grass", "normal")
        );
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

    #[test]
    fn discrete_edits_are_never_the_same_edit() {
        let a = Materials::starter();
        let edits: [fn(&mut MaterialLayer, usize); 4] = [
            |l, k| l.albedo = Some(format!("materials/{k}.png")),
            |l, k| {
                l.blend = if k % 2 == 0 {
                    Blend::Height
                } else {
                    Blend::Weight
                }
            },
            |l, k| {
                l.mask = LayerMask::Surface {
                    surface: SURFACE_LAYERS[..k].iter().map(|s| s.to_string()).collect(),
                }
            },
            |l, k| l.name = format!("Name{k}"),
        ];
        for edit in edits {
            let mut b = a.clone();
            edit(&mut b.layers[0], 2);
            let mut c = b.clone();
            edit(&mut c.layers[0], 3);
            assert!(!Materials::same_edit(&a, &b, &c), "{:?}", c.layers[0]);
        }
    }

    #[test]
    fn names_follow_unreals_plain_name_rule() {
        // tir_import.py's layer_name_ok: ASCII letters, digits and _, 1 to 64 characters.
        let ok = |s: &str| {
            !s.is_empty()
                && s.len() <= 64
                && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        assert_eq!(plain_name(" Wet mud-bank! "), "Wet_mud_bank");
        assert_eq!(typed_name("Wet mud "), "Wet_mud_");
        assert_eq!(plain_name("Éire/ß"), "ire");
        let long = "x".repeat(80);
        let m = Materials {
            layers: ["", "Grass", "grass", "a b", "a-b", "a_b", "--", &long]
                .iter()
                .map(|n| MaterialLayer::new(n))
                .collect(),
        }
        .sanitised()
        .unwrap();
        let names: Vec<&str> = m.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names[..7],
            [
                "Layer_1", "Grass", "grass_2", "a_b", "a_b_2", "a_b_3", "Layer_7"
            ]
        );
        assert!(names.iter().all(|n| ok(n)), "{names:?}");
    }

    #[test]
    fn the_smallest_tiling_survives_the_trip_to_python() {
        let mut l = MaterialLayer::new("A");
        l.tiling_m = 0.0;
        let m = Materials { layers: vec![l] }.sanitised().unwrap();
        assert_eq!(m.layers[0].tiling_m, MIN_TILING_M);
        // f32 widened to f64 in the JSON must not fall below tir_import.py's MIN_TILING_M.
        let json: f64 = serde_json::to_string(&m.layers[0].tiling_m)
            .unwrap()
            .parse()
            .unwrap();
        assert!(json >= 0.05, "{json}");
    }
}
