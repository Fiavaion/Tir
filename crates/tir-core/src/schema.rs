//! Node and parameter schemas. Every parameter is in world units (PRD T8).

use crate::field::DataKind;
use crate::paths::PathList;
use crate::strokes::StrokeList;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Unit {
    #[default]
    None,
    Metres,
    Degrees,
    Years,
    Percent,
    /// Dimensionless 0..1 strength.
    Ratio,
    /// Rainfall, millimetres of water a year.
    MillimetresPerYear,
}

impl Unit {
    pub fn suffix(self) -> &'static str {
        match self {
            Unit::None => "",
            Unit::Metres => " m",
            Unit::Degrees => "°",
            Unit::Years => " yr",
            Unit::Percent => " %",
            Unit::Ratio => "",
            Unit::MillimetresPerYear => " mm/yr",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ParamKind {
    Float {
        min: f32,
        max: f32,
        default: f32,
        log: bool,
    },
    Int {
        min: i32,
        max: i32,
        default: i32,
    },
    Bool {
        default: bool,
    },
    Enum {
        options: Vec<String>,
        default: usize,
    },
    /// A random seed; shown with a "new seed" button.
    Seed {
        default: u32,
    },
    /// A path or free text (used by Image In / Note).
    Text {
        default: String,
    },
    /// Painted strokes in world metres (Paint Mask); edited in the viewport, not by a widget.
    Strokes,
    /// Drawn paths in world metres (Path); edited in the viewport, not by a widget.
    Paths,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParamSchema {
    pub name: String,
    pub label: String,
    pub help: String,
    pub unit: Unit,
    pub kind: ParamKind,
    /// A setting that never changes what the node makes (a brush size, a layer's name or
    /// colour): it is left out of the cache key, so changing it recooks nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub display_only: bool,
    /// One of the two or three settings a student changes first: shown at the top of the node
    /// panel, with the rest behind "More settings".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub key: bool,
}

impl ParamSchema {
    pub fn float(
        name: &str,
        label: &str,
        help: &str,
        unit: Unit,
        min: f32,
        max: f32,
        default: f32,
    ) -> Self {
        ParamSchema {
            name: name.into(),
            label: label.into(),
            help: help.into(),
            unit,
            kind: ParamKind::Float {
                min,
                max,
                default,
                log: false,
            },
            display_only: false,
            key: false,
        }
    }
    pub fn log(mut self) -> Self {
        if let ParamKind::Float { log, .. } = &mut self.kind {
            *log = true;
        }
        self
    }
    pub fn int(name: &str, label: &str, help: &str, min: i32, max: i32, default: i32) -> Self {
        ParamSchema {
            name: name.into(),
            label: label.into(),
            help: help.into(),
            unit: Unit::None,
            kind: ParamKind::Int { min, max, default },
            display_only: false,
            key: false,
        }
    }
    pub fn boolean(name: &str, label: &str, help: &str, default: bool) -> Self {
        ParamSchema {
            name: name.into(),
            label: label.into(),
            help: help.into(),
            unit: Unit::None,
            kind: ParamKind::Bool { default },
            display_only: false,
            key: false,
        }
    }
    pub fn enumeration(
        name: &str,
        label: &str,
        help: &str,
        options: &[&str],
        default: usize,
    ) -> Self {
        ParamSchema {
            name: name.into(),
            label: label.into(),
            help: help.into(),
            unit: Unit::None,
            kind: ParamKind::Enum {
                options: options.iter().map(|s| s.to_string()).collect(),
                default,
            },
            display_only: false,
            key: false,
        }
    }
    pub fn seed(name: &str) -> Self {
        ParamSchema {
            name: name.into(),
            label: "Seed".into(),
            help: "Changes the random pattern without changing its character.".into(),
            unit: Unit::None,
            kind: ParamKind::Seed { default: 1 },
            display_only: false,
            key: false,
        }
    }
    /// A seed with its own help and default (a node whose pattern was fixed before it had a
    /// seed keeps its old default, so saved projects look the same).
    pub fn seed_with(name: &str, help: &str, default: u32) -> Self {
        ParamSchema {
            help: help.into(),
            kind: ParamKind::Seed { default },
            ..Self::seed(name)
        }
    }
    pub fn text(name: &str, label: &str, help: &str, default: &str) -> Self {
        ParamSchema {
            name: name.into(),
            label: label.into(),
            help: help.into(),
            unit: Unit::None,
            kind: ParamKind::Text {
                default: default.into(),
            },
            display_only: false,
            key: false,
        }
    }
    pub fn strokes(name: &str, label: &str, help: &str) -> Self {
        ParamSchema {
            name: name.into(),
            label: label.into(),
            help: help.into(),
            unit: Unit::None,
            kind: ParamKind::Strokes,
            display_only: false,
            key: false,
        }
    }
    pub fn paths(name: &str, label: &str, help: &str) -> Self {
        ParamSchema {
            name: name.into(),
            label: label.into(),
            help: help.into(),
            unit: Unit::None,
            kind: ParamKind::Paths,
            display_only: false,
            key: false,
        }
    }
    /// Mark as one of the node's key settings (see `key`).
    pub fn key(mut self) -> Self {
        self.key = true;
        self
    }
    /// Mark as a setting that never changes what the node makes (see `display_only`).
    pub fn display_only(mut self) -> Self {
        self.display_only = true;
        self
    }

    pub fn default_value(&self) -> ParamValue {
        match &self.kind {
            ParamKind::Float { default, .. } => ParamValue::Float(*default),
            ParamKind::Int { default, .. } => ParamValue::Int(*default),
            ParamKind::Bool { default } => ParamValue::Bool(*default),
            ParamKind::Enum { options, default } => ParamValue::Enum(options[*default].clone()),
            ParamKind::Seed { default } => ParamValue::Int(*default as i32),
            ParamKind::Text { default } => ParamValue::Text(default.clone()),
            ParamKind::Strokes => ParamValue::Strokes(StrokeList::default()),
            ParamKind::Paths => ParamValue::Paths(PathList::default()),
        }
    }

    /// Clamp / validate a value against this schema.
    pub fn clamp(&self, v: ParamValue) -> ParamValue {
        match (&self.kind, v) {
            (ParamKind::Float { min, max, .. }, ParamValue::Float(x)) => {
                ParamValue::Float(if x.is_finite() {
                    x.clamp(*min, *max)
                } else {
                    *min
                })
            }
            (ParamKind::Float { min, max, .. }, ParamValue::Int(x)) => {
                ParamValue::Float((x as f32).clamp(*min, *max))
            }
            (ParamKind::Int { min, max, .. }, ParamValue::Int(x)) => {
                ParamValue::Int(x.clamp(*min, *max))
            }
            (ParamKind::Int { min, max, .. }, ParamValue::Float(x)) => {
                ParamValue::Int((x.round() as i32).clamp(*min, *max))
            }
            (ParamKind::Bool { .. }, ParamValue::Bool(b)) => ParamValue::Bool(b),
            (ParamKind::Enum { options, .. }, ParamValue::Enum(s)) if options.contains(&s) => {
                ParamValue::Enum(s)
            }
            (ParamKind::Seed { .. }, ParamValue::Int(x)) => ParamValue::Int(x),
            (ParamKind::Seed { .. }, ParamValue::Float(x)) => ParamValue::Int(x as i32),
            (ParamKind::Text { .. }, ParamValue::Text(s)) => ParamValue::Text(s),
            // `#[serde(untagged)]` cannot tell Enum from Text on load; accept either spelling.
            (ParamKind::Text { .. }, ParamValue::Enum(s)) => ParamValue::Text(s),
            (ParamKind::Enum { options, .. }, ParamValue::Text(s)) if options.contains(&s) => {
                ParamValue::Enum(s)
            }
            (ParamKind::Strokes, ParamValue::Strokes(l)) => ParamValue::Strokes(l.sanitised()),
            (ParamKind::Paths, ParamValue::Paths(l)) => ParamValue::Paths(l.sanitised()),
            _ => self.default_value(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Bool(bool),
    Int(i32),
    Float(f32),
    Enum(String),
    Text(String),
    /// Painted strokes (a list of tables in graph.toml, so it never reads as another kind).
    Strokes(StrokeList),
    /// Drawn paths (a table holding a list of tables in graph.toml, so it never reads as
    /// strokes or any other kind).
    Paths(PathList),
}

impl ParamValue {
    pub fn as_f32(&self) -> f32 {
        match self {
            ParamValue::Float(x) => *x,
            ParamValue::Int(x) => *x as f32,
            ParamValue::Bool(b) => *b as i32 as f32,
            _ => 0.0,
        }
    }
    pub fn as_i32(&self) -> i32 {
        match self {
            ParamValue::Int(x) => *x,
            ParamValue::Float(x) => x.round() as i32,
            ParamValue::Bool(b) => *b as i32,
            _ => 0,
        }
    }
    pub fn as_bool(&self) -> bool {
        match self {
            ParamValue::Bool(b) => *b,
            ParamValue::Int(x) => *x != 0,
            ParamValue::Float(x) => *x != 0.0,
            _ => false,
        }
    }
    /// The strokes, or none for any other kind of value.
    pub fn strokes(&self) -> Option<&StrokeList> {
        match self {
            ParamValue::Strokes(l) => Some(l),
            _ => None,
        }
    }
    /// The paths, or none for any other kind of value.
    pub fn paths(&self) -> Option<&PathList> {
        match self {
            ParamValue::Paths(l) => Some(l),
            _ => None,
        }
    }
    /// The value in plain words for the assistant and the plan list; strokes and paths are
    /// counted, never listed point by point.
    pub fn describe(&self) -> String {
        match self {
            ParamValue::Float(x) => format!("{x}"),
            ParamValue::Int(x) => format!("{x}"),
            ParamValue::Bool(x) => format!("{x}"),
            ParamValue::Enum(s) | ParamValue::Text(s) => s.clone(),
            ParamValue::Strokes(l) => l.summary(),
            ParamValue::Paths(l) => l.summary(),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            ParamValue::Enum(s) | ParamValue::Text(s) => s,
            _ => "",
        }
    }
    /// Bytes for the cook's cache key: as [`Self::hash_bytes`], except that the names of drawn
    /// paths, which change nothing a cook makes, are left out.
    pub fn cook_bytes(&self, out: &mut Vec<u8>) {
        match self {
            ParamValue::Paths(l) => {
                out.push(6);
                l.geometry_bytes(out)
            }
            v => v.hash_bytes(out),
        }
    }
    /// Bytes for hashing; type-tagged so 1 and 1.0 and true hash differently.
    pub fn hash_bytes(&self, out: &mut Vec<u8>) {
        match self {
            ParamValue::Bool(b) => {
                out.push(0);
                out.push(*b as u8)
            }
            ParamValue::Int(i) => {
                out.push(1);
                out.extend_from_slice(&i.to_le_bytes())
            }
            ParamValue::Float(f) => {
                out.push(2);
                out.extend_from_slice(&f.to_bits().to_le_bytes())
            }
            ParamValue::Enum(s) => {
                out.push(3);
                out.extend_from_slice(s.as_bytes());
                out.push(0)
            }
            ParamValue::Text(s) => {
                out.push(4);
                out.extend_from_slice(s.as_bytes());
                out.push(0)
            }
            ParamValue::Strokes(l) => {
                out.push(5);
                l.hash_bytes(out)
            }
            ParamValue::Paths(l) => {
                out.push(6);
                l.hash_bytes(out)
            }
        }
    }
}

/// A node's parameter values, keyed by schema name. Ordered for deterministic serialisation.
pub type Params = BTreeMap<String, ParamValue>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PinSchema {
    pub name: String,
    pub kind: DataKind,
    /// Optional inputs may be unconnected.
    pub optional: bool,
    /// A Mask input that takes only a Mask: a Height wired in is refused instead of being
    /// scaled to 0–1 (a river guide made from a height would follow the highest land).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mask_only: bool,
    /// The node's Effect mask (see [`NodeSchema::effect_mask`]): the engine, not the node,
    /// reads it, blending the node's Height outputs back towards the land it was given.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub effect_mask: bool,
    /// An output that describes what the node changed (deposits, wear, scree, lakes): with an
    /// Effect mask wired, the engine multiplies it by the mask, so it reports no change where
    /// the mask kept the land as it was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follows_effect_mask: bool,
}

impl PinSchema {
    pub fn new(name: &str, kind: DataKind) -> Self {
        PinSchema {
            name: name.into(),
            kind,
            optional: false,
            mask_only: false,
            effect_mask: false,
            follows_effect_mask: false,
        }
    }
    pub fn optional(name: &str, kind: DataKind) -> Self {
        PinSchema {
            name: name.into(),
            kind,
            optional: true,
            mask_only: false,
            effect_mask: false,
            follows_effect_mask: false,
        }
    }
    /// An optional input that takes a Mask and nothing else (see [`PinSchema::mask_only`]).
    pub fn optional_mask_only(name: &str) -> Self {
        PinSchema {
            mask_only: true,
            ..Self::optional(name, DataKind::Mask)
        }
    }
    /// Marks an output as a description of the node's change (see
    /// [`PinSchema::follows_effect_mask`]).
    pub fn change(mut self) -> Self {
        self.follows_effect_mask = true;
        self
    }
    /// Whether a wire carrying `from` may go into this input.
    pub fn accepts(&self, from: DataKind) -> bool {
        self.kind.accepts(from) && !(self.mask_only && from != DataKind::Mask)
    }
}

/// The name (and label) of a node's Effect mask input.
pub const EFFECT_MASK_PIN: &str = "Effect mask";
/// The line every node with an Effect mask adds to its help.
pub const EFFECT_MASK_HELP: &str = "Effect mask: white = the node acts, black = the land stays as it was. Any extra masks the node makes that show what it changed (deposits, wear, scree, lakes) follow the Effect mask too.";

/// How well the preview resolution predicts the build (PRD FR-S1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Fidelity {
    #[default]
    Exact,
    /// Preview and build are known to differ in detail.
    Approximate,
}

/// A function that maps a node's saved params from an older version onto the current ones.
/// All migrations compare equal: a schema's identity is its data.
#[derive(Clone, Copy)]
pub struct Migration(pub fn(&Params) -> Params);

impl std::fmt::Debug for Migration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Migration")
    }
}

impl PartialEq for Migration {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeSchema {
    /// Stable type id, e.g. "fractal_noise".
    pub type_id: String,
    pub label: String,
    pub family: String,
    /// One plain-language sentence.
    pub help: String,
    /// Plain-language search synonyms.
    pub synonyms: Vec<String>,
    /// In the ★ beginner palette.
    pub beginner: bool,
    pub inputs: Vec<PinSchema>,
    pub outputs: Vec<PinSchema>,
    pub params: Vec<ParamSchema>,
    pub fidelity: Fidelity,
    /// Maximum spatial reach in metres (for tiled-build halos). 0 = pointwise.
    pub reach_m: f32,
    /// Maps the params of a project saved before a param was replaced onto the current ones
    /// (run by [`NodeSchema::normalise_params`] before defaults are filled in).
    #[serde(skip)]
    pub migrate: Option<Migration>,
}

impl NodeSchema {
    pub fn new(type_id: &str, label: &str, family: &str, help: &str) -> Self {
        NodeSchema {
            type_id: type_id.into(),
            label: label.into(),
            family: family.into(),
            help: help.into(),
            synonyms: vec![],
            beginner: false,
            inputs: vec![],
            outputs: vec![],
            params: vec![],
            fidelity: Fidelity::Exact,
            reach_m: 0.0,
            migrate: None,
        }
    }
    /// Set how params saved by an older version of the node are mapped onto this one's.
    pub fn migrate(mut self, f: fn(&Params) -> Params) -> Self {
        self.migrate = Some(Migration(f));
        self
    }
    pub fn beginner(mut self) -> Self {
        self.beginner = true;
        self
    }
    pub fn synonyms(mut self, s: &[&str]) -> Self {
        self.synonyms = s.iter().map(|x| x.to_string()).collect();
        self
    }
    pub fn input(mut self, p: PinSchema) -> Self {
        self.inputs.push(p);
        self
    }
    pub fn output(mut self, p: PinSchema) -> Self {
        self.outputs.push(p);
        self
    }
    pub fn param(mut self, p: ParamSchema) -> Self {
        self.params.push(p);
        self
    }
    pub fn approximate(mut self) -> Self {
        self.fidelity = Fidelity::Approximate;
        self
    }
    pub fn reach(mut self, m: f32) -> Self {
        self.reach_m = m;
        self
    }
    /// Give the node an optional Effect mask input, after all its own inputs (call it after
    /// the last `input`). The engine blends each Height output back towards the node's first
    /// Height input by the mask: white keeps what the node made, black the land it was given.
    /// The node itself never sees the mask, and with nothing wired in it cooks as before.
    pub fn effect_mask(mut self) -> Self {
        self.inputs.push(PinSchema {
            effect_mask: true,
            ..PinSchema::optional(EFFECT_MASK_PIN, DataKind::Mask)
        });
        self.help = format!("{} {EFFECT_MASK_HELP}", self.help);
        self
    }
    /// The index of the Effect mask input, if the node has one.
    pub fn effect_mask_pin(&self) -> Option<usize> {
        self.inputs.iter().position(|p| p.effect_mask)
    }
    /// The node's own inputs: all of them but the Effect mask, which comes last.
    pub fn own_inputs(&self) -> usize {
        self.effect_mask_pin().unwrap_or(self.inputs.len())
    }

    pub fn param_schema(&self, name: &str) -> Option<&ParamSchema> {
        self.params.iter().find(|p| p.name == name)
    }

    /// The key settings, in schema order.
    pub fn key_params(&self) -> impl Iterator<Item = &ParamSchema> {
        self.params.iter().filter(|p| p.key)
    }

    pub fn default_params(&self) -> Params {
        self.params
            .iter()
            .map(|p| (p.name.clone(), p.default_value()))
            .collect()
    }

    /// Fill missing params with defaults and clamp present ones.
    pub fn normalise_params(&self, params: &Params) -> Params {
        let migrated;
        let params = match self.migrate {
            Some(Migration(f)) => {
                migrated = f(params);
                &migrated
            }
            None => params,
        };
        self.params
            .iter()
            .map(|p| {
                let v = params
                    .get(&p.name)
                    .cloned()
                    .map(|v| p.clamp(v))
                    .unwrap_or_else(|| p.default_value());
                (p.name.clone(), v)
            })
            .collect()
    }

    /// Fuzzy search score for the palette (0 = no match).
    pub fn search_score(&self, query: &str) -> u32 {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return 1;
        }
        let label = self.label.to_lowercase();
        if label == q {
            return 100;
        }
        if label.starts_with(&q) {
            return 80;
        }
        if label.contains(&q) {
            return 60;
        }
        if self.synonyms.iter().any(|s| s.to_lowercase().contains(&q)) {
            return 50;
        }
        if self.family.to_lowercase().contains(&q) {
            return 30;
        }
        if self.help.to_lowercase().contains(&q) {
            return 20;
        }
        // subsequence match ("frn" → "fractal noise")
        let mut it = label.chars();
        if q.chars().all(|c| it.any(|l| l == c)) {
            return 10;
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_respects_schema() {
        let p = ParamSchema::float("h", "Height", "", Unit::Metres, 0.0, 100.0, 10.0);
        assert_eq!(p.clamp(ParamValue::Float(500.0)), ParamValue::Float(100.0));
        assert_eq!(p.clamp(ParamValue::Int(5)), ParamValue::Float(5.0));
        assert_eq!(
            p.clamp(ParamValue::Text("x".into())),
            ParamValue::Float(10.0)
        );
        assert_eq!(p.clamp(ParamValue::Float(f32::NAN)), ParamValue::Float(0.0));
    }

    #[test]
    fn text_params_survive_untagged_round_trip() {
        let p = ParamSchema::text("path", "File", "", "");
        let json = serde_json::to_string(&ParamValue::Text("assets/h.png".into())).unwrap();
        let back: ParamValue = serde_json::from_str(&json).unwrap();
        assert_eq!(p.clamp(back), ParamValue::Text("assets/h.png".into()));
        let e = ParamSchema::enumeration("mode", "Mode", "", &["add", "max"], 0);
        assert_eq!(
            e.clamp(ParamValue::Text("max".into())),
            ParamValue::Enum("max".into())
        );
    }

    #[test]
    fn search_matches_synonyms() {
        let s = NodeSchema::new(
            "hydraulic_erode",
            "Hydraulic Erode",
            "Simulate",
            "Lets water carve valleys.",
        )
        .synonyms(&["rain", "river", "water"]);
        assert!(s.search_score("rain") > 0);
        assert!(s.search_score("hyd") > s.search_score("rain"));
        assert_eq!(s.search_score("zzz"), 0);
    }

    #[test]
    fn paths_and_strokes_read_back_as_their_own_kinds() {
        use crate::paths::{Path, PathPoint};
        use crate::strokes::Stroke;
        let paths = ParamValue::Paths(PathList::new(vec![Path {
            name: "Ridge".into(),
            points: vec![PathPoint::new([1.0, 2.0], 300.0, 400.0)],
        }]));
        let strokes = ParamValue::Strokes(StrokeList::new(vec![
            serde_json::from_str::<Stroke>(r#"{"points":"1,2"}"#).unwrap(),
        ]));
        for v in [
            paths,
            strokes,
            ParamValue::Paths(PathList::default()),
            ParamValue::Strokes(StrokeList::default()),
        ] {
            let json = serde_json::to_string(&v).unwrap();
            assert_eq!(
                serde_json::from_str::<ParamValue>(&json).unwrap(),
                v,
                "{json}"
            );
        }
        // A value of the wrong kind for a paths parameter reads as no paths.
        let s = ParamSchema::paths("paths", "Paths", "");
        assert_eq!(
            s.clamp(ParamValue::Strokes(StrokeList::default())),
            ParamValue::Paths(PathList::default())
        );
        assert_eq!(s.clamp(ParamValue::Float(1.0)), s.default_value());
    }

    #[test]
    fn a_schema_saved_before_key_settings_still_loads() {
        let p = ParamSchema::float("h", "Height", "", Unit::Metres, 0.0, 100.0, 10.0);
        let mut json = serde_json::to_value(&p).unwrap();
        assert!(json.get("key").is_none(), "not written when false");
        json.as_object_mut().unwrap().remove("key");
        let back: ParamSchema = serde_json::from_value(json).unwrap();
        assert!(!back.key);
        let k: ParamSchema =
            serde_json::from_value(serde_json::to_value(p.key()).unwrap()).unwrap();
        assert!(k.key);
    }

    #[test]
    fn params_serialise_untagged() {
        let mut p = Params::new();
        p.insert("a".into(), ParamValue::Float(1.5));
        p.insert("b".into(), ParamValue::Enum("add".into()));
        let s = serde_json::to_string(&p).unwrap();
        assert_eq!(s, r#"{"a":1.5,"b":"add"}"#);
    }
}
