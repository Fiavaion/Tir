//! Node and parameter schemas. Every parameter is in world units (PRD T8).

use crate::field::DataKind;
use crate::paths::PathList;
use crate::sculpt::SculptList;
use crate::shapes::ShapeList;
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
    /// A rate of rise or wear.
    MetresPerYear,
    /// Rain, as a depth of water a year.
    MillimetresPerYear,
    MetresPerSecond,
    Seconds,
    /// A whole number of things (instances, layers, octaves of a pattern).
    Count,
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
            Unit::MetresPerYear => " m/yr",
            Unit::MillimetresPerYear => " mm/yr",
            Unit::MetresPerSecond => " m/s",
            Unit::Seconds => " s",
            Unit::Count => "",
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
    /// Free text (a note, a layer name).
    Text {
        default: String,
    },
    /// A file, relative to the project folder; shown with a Browse button that offers files
    /// with these extensions (lower case, without the dot). The value is a `ParamValue::Text`.
    File {
        default: String,
        extensions: Vec<String>,
    },
    /// Painted strokes in world metres (Paint Mask); edited in the viewport, not by a widget.
    Strokes,
    /// Drawn paths in world metres (Path); edited in the viewport, not by a widget.
    Paths,
    /// Shapes laid on the ground in world metres (Shapes); edited in the viewport, not by a
    /// widget.
    Shapes,
    /// Sculpt strokes in world metres (Sculpt); edited in the viewport, not by a widget.
    Sculpt,
}

/// How far into the details panel a setting sits. Learning shows the key settings; every mode
/// shows the rest, with the advanced ones in a folded "Advanced" section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Key,
    Standard,
    Advanced,
}

/// A setting that only matters while another one has a given value (for example a width that
/// only applies when carving is on): the details panel dims it otherwise.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub param: String,
    pub equals: ParamValue,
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
    /// One of the two or three settings a student changes first: shown at the top of the
    /// details panel and in Learning mode.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub key: bool,
    /// A setting most people never need: listed in the folded "Advanced" section.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advanced: bool,
    /// The details-panel section the setting is listed under ("Shape", "Water"...); `None`
    /// puts it under "Settings" (seeds go under "Pattern"). See [`NodeSchema::sections`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The span a slider covers when it is narrower than what may be typed (`min`..`max`):
    /// students get a useful slider, professionals can still type a value outside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slider: Option<(f32, f32)>,
    /// When the setting applies; see [`Condition`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Condition>,
}

impl ParamSchema {
    fn base(name: &str, label: &str, help: &str, unit: Unit, kind: ParamKind) -> Self {
        ParamSchema {
            name: name.into(),
            label: label.into(),
            help: help.into(),
            unit,
            kind,
            display_only: false,
            key: false,
            advanced: false,
            group: None,
            slider: None,
            when: None,
        }
    }
    pub fn float(
        name: &str,
        label: &str,
        help: &str,
        unit: Unit,
        min: f32,
        max: f32,
        default: f32,
    ) -> Self {
        let kind = ParamKind::Float {
            min,
            max,
            default,
            log: false,
        };
        Self::base(name, label, help, unit, kind)
    }
    pub fn log(mut self) -> Self {
        if let ParamKind::Float { log, .. } = &mut self.kind {
            *log = true;
        }
        self
    }
    pub fn int(name: &str, label: &str, help: &str, min: i32, max: i32, default: i32) -> Self {
        let kind = ParamKind::Int { min, max, default };
        Self::base(name, label, help, Unit::None, kind)
    }
    pub fn boolean(name: &str, label: &str, help: &str, default: bool) -> Self {
        Self::base(name, label, help, Unit::None, ParamKind::Bool { default })
    }
    /// A choice between named options; `default` must index `options`.
    pub fn enumeration(
        name: &str,
        label: &str,
        help: &str,
        options: &[&str],
        default: usize,
    ) -> Self {
        assert!(
            default < options.len(),
            "{name}: default option {default} of {}",
            options.len()
        );
        let kind = ParamKind::Enum {
            options: options.iter().map(|s| s.to_string()).collect(),
            default,
        };
        Self::base(name, label, help, Unit::None, kind)
    }
    pub fn seed(name: &str) -> Self {
        Self::base(
            name,
            "Seed",
            "Changes the random pattern without changing its character.",
            Unit::None,
            ParamKind::Seed { default: 1 },
        )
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
        let kind = ParamKind::Text {
            default: default.into(),
        };
        Self::base(name, label, help, Unit::None, kind)
    }
    /// A file relative to the project folder, picked from files with these extensions.
    pub fn file(name: &str, label: &str, help: &str, extensions: &[&str]) -> Self {
        let kind = ParamKind::File {
            default: String::new(),
            extensions: extensions.iter().map(|e| e.to_lowercase()).collect(),
        };
        Self::base(name, label, help, Unit::None, kind)
    }
    pub fn strokes(name: &str, label: &str, help: &str) -> Self {
        Self::base(name, label, help, Unit::None, ParamKind::Strokes)
    }
    pub fn paths(name: &str, label: &str, help: &str) -> Self {
        Self::base(name, label, help, Unit::None, ParamKind::Paths)
    }
    pub fn shapes(name: &str, label: &str, help: &str) -> Self {
        Self::base(name, label, help, Unit::None, ParamKind::Shapes)
    }
    pub fn sculpt(name: &str, label: &str, help: &str) -> Self {
        Self::base(name, label, help, Unit::None, ParamKind::Sculpt)
    }
    /// Mark as one of the node's key settings (see `key`).
    pub fn key(mut self) -> Self {
        self.key = true;
        self
    }
    /// Mark as an advanced setting (see `advanced`).
    pub fn advanced(mut self) -> Self {
        self.advanced = true;
        self
    }
    /// List the setting under this details-panel section (see `group`).
    pub fn group(mut self, group: &str) -> Self {
        self.group = Some(group.into());
        self
    }
    /// Let the slider span `lo..hi` inside the typed range (see `slider`).
    pub fn slider(mut self, lo: f32, hi: f32) -> Self {
        self.slider = Some((lo, hi));
        self
    }
    /// Apply the setting only while `param` equals `value` (see [`Condition`]).
    pub fn when(mut self, param: &str, value: ParamValue) -> Self {
        self.when = Some(Condition {
            param: param.into(),
            equals: value,
        });
        self
    }
    /// Mark as a setting that never changes what the node makes (see `display_only`).
    pub fn display_only(mut self) -> Self {
        self.display_only = true;
        self
    }

    pub fn level(&self) -> Level {
        if self.key {
            Level::Key
        } else if self.advanced {
            Level::Advanced
        } else {
            Level::Standard
        }
    }

    /// The title of the details-panel section this setting is listed under (see
    /// [`NodeSchema::sections`]).
    pub fn section(&self) -> &str {
        match (&self.group, self.level()) {
            (_, Level::Key) => SECTION_MAIN,
            (_, Level::Advanced) => SECTION_ADVANCED,
            (Some(g), _) => g,
            (None, _) if matches!(self.kind, ParamKind::Seed { .. }) => SECTION_PATTERN,
            (None, _) => SECTION_SETTINGS,
        }
    }

    /// The range a slider for this setting spans: [`Self::slider`] if set, else the typed
    /// range. `None` for settings that are not numbers.
    pub fn slider_range(&self) -> Option<(f32, f32)> {
        let hard = match self.kind {
            ParamKind::Float { min, max, .. } => (min, max),
            ParamKind::Int { min, max, .. } => (min as f32, max as f32),
            _ => return None,
        };
        Some(self.slider.unwrap_or(hard))
    }

    /// Why this setting's definition is inconsistent, if it is: a default outside its range,
    /// an empty choice, a slider outside the typed range, a key setting that is also advanced.
    pub fn problems(&self) -> Vec<String> {
        let mut out = vec![];
        let n = &self.name;
        let hard = match &self.kind {
            ParamKind::Float {
                min, max, default, ..
            } => {
                if !(min <= default && default <= max) {
                    out.push(format!("{n}: default {default} outside {min}..{max}"));
                }
                Some((*min, *max))
            }
            ParamKind::Int { min, max, default } => {
                if !(min <= default && default <= max) {
                    out.push(format!("{n}: default {default} outside {min}..{max}"));
                }
                Some((*min as f32, *max as f32))
            }
            ParamKind::Enum { options, default } => {
                if *default >= options.len() {
                    out.push(format!(
                        "{n}: default option {default} of {}",
                        options.len()
                    ));
                }
                None
            }
            _ => None,
        };
        match (self.slider, hard) {
            (Some((lo, hi)), Some((min, max))) if !(min <= lo && lo < hi && hi <= max) => {
                out.push(format!("{n}: slider {lo}..{hi} not inside {min}..{max}"))
            }
            (Some(_), None) => out.push(format!("{n}: slider on a setting that is not a number")),
            _ => {}
        }
        if self.key && self.advanced {
            out.push(format!("{n}: both key and advanced"));
        }
        out
    }

    pub fn default_value(&self) -> ParamValue {
        match &self.kind {
            ParamKind::Float { default, .. } => ParamValue::Float(*default),
            ParamKind::Int { default, .. } => ParamValue::Int(*default),
            ParamKind::Bool { default } => ParamValue::Bool(*default),
            ParamKind::Enum { options, default } => ParamValue::Enum(options[*default].clone()),
            ParamKind::Seed { default } => ParamValue::Int(*default as i32),
            ParamKind::Text { default } | ParamKind::File { default, .. } => {
                ParamValue::Text(default.clone())
            }
            ParamKind::Strokes => ParamValue::Strokes(StrokeList::default()),
            ParamKind::Paths => ParamValue::Paths(PathList::default()),
            ParamKind::Shapes => ParamValue::Shapes(ShapeList::default()),
            ParamKind::Sculpt => ParamValue::Sculpt(SculptList::default()),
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
            (ParamKind::File { .. }, ParamValue::Text(s) | ParamValue::Enum(s)) => {
                ParamValue::Text(s)
            }
            (ParamKind::Enum { options, .. }, ParamValue::Text(s)) if options.contains(&s) => {
                ParamValue::Enum(s)
            }
            (ParamKind::Strokes, ParamValue::Strokes(l)) => ParamValue::Strokes(l.sanitised()),
            (ParamKind::Paths, ParamValue::Paths(l)) => ParamValue::Paths(l.sanitised()),
            (ParamKind::Shapes, ParamValue::Shapes(l)) => ParamValue::Shapes(l.sanitised()),
            (ParamKind::Sculpt, ParamValue::Sculpt(l)) => ParamValue::Sculpt(l.sanitised()),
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
    /// Shapes (a table holding a list of tables under `shape` in graph.toml). Before Paths:
    /// a path list reads any table, but a shape list only one with its `shape` key.
    Shapes(ShapeList),
    /// Sculpt strokes (a table holding a list of tables under `sculpt` in graph.toml). Before
    /// Paths, for the same reason as Shapes; its key differs from theirs, so neither reads as
    /// the other.
    Sculpt(SculptList),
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
    /// The shapes, or none for any other kind of value.
    pub fn shapes(&self) -> Option<&ShapeList> {
        match self {
            ParamValue::Shapes(l) => Some(l),
            _ => None,
        }
    }
    /// The sculpt strokes, or none for any other kind of value.
    pub fn sculpt(&self) -> Option<&SculptList> {
        match self {
            ParamValue::Sculpt(l) => Some(l),
            _ => None,
        }
    }
    /// The value in plain words for the assistant and the plan list; strokes, paths, shapes
    /// and sculpt strokes are counted, never listed point by point.
    pub fn describe(&self) -> String {
        match self {
            ParamValue::Float(x) => format!("{x}"),
            ParamValue::Int(x) => format!("{x}"),
            ParamValue::Bool(x) => format!("{x}"),
            ParamValue::Enum(s) | ParamValue::Text(s) => s.clone(),
            ParamValue::Strokes(l) => l.summary(),
            ParamValue::Paths(l) => l.summary(),
            ParamValue::Shapes(l) => l.summary(),
            ParamValue::Sculpt(l) => l.summary(),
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
            ParamValue::Shapes(l) => {
                out.push(7);
                l.hash_bytes(out)
            }
            ParamValue::Sculpt(l) => {
                out.push(8);
                l.hash_bytes(out)
            }
        }
    }
}

/// A node's parameter values, keyed by schema name. Ordered for deterministic serialisation.
pub type Params = BTreeMap<String, ParamValue>;

/// The seed a "New seed" button gives after `seed`: another in 1..=9999, the range new
/// sliders use, so a student's seeds stay short numbers.
pub fn next_seed(seed: i32) -> i32 {
    let x = (seed as u32)
        .wrapping_mul(1_103_515_245)
        .wrapping_add(12_345);
    ((x >> 16) % 9999) as i32 + 1
}

pub const SECTION_MAIN: &str = "Main";
pub const SECTION_SETTINGS: &str = "Settings";
pub const SECTION_PATTERN: &str = "Pattern";
pub const SECTION_ADVANCED: &str = "Advanced";

fn is_trailing_section(title: &str) -> bool {
    [SECTION_SETTINGS, SECTION_PATTERN, SECTION_ADVANCED].contains(&title)
}

/// One folding section of the details panel (see [`NodeSchema::sections`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ParamSection<'a> {
    pub title: &'a str,
    /// Shown folded until opened.
    pub folded: bool,
    pub params: Vec<&'a ParamSchema>,
}

impl<'a> ParamSection<'a> {
    fn new(title: &'a str, folded: bool) -> Self {
        ParamSection {
            title,
            folded,
            params: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PinSchema {
    pub name: String,
    pub kind: DataKind,
    /// Optional inputs may be unconnected.
    pub optional: bool,
    /// A Mask input that takes only a Mask: a Height wired in is refused instead of being
    /// clamped to 0–1 (a river guide made from a height would cover all land above 1 m).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mask_only: bool,
    /// A Height input that takes a Mask as well, as it is (a mask of 0.5 is 0.5): Uplift's
    /// guide, which reads a height as a shape and a mask as an absolute share of its rate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub takes_mask: bool,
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
            takes_mask: false,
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
            takes_mask: false,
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
    /// Lets a Height input take a Mask as well (see [`PinSchema::takes_mask`]).
    pub fn and_mask(mut self) -> Self {
        self.takes_mask = true;
        self
    }
    /// Marks an output as a description of the node's change (see
    /// [`PinSchema::follows_effect_mask`]).
    pub fn change(mut self) -> Self {
        self.follows_effect_mask = true;
        self
    }
    /// Whether a wire carrying `from` may go into this input.
    pub fn accepts(&self, from: DataKind) -> bool {
        (self.kind.accepts(from) || (self.takes_mask && from == DataKind::Mask))
            && !(self.mask_only && from != DataKind::Mask)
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

/// A function that, when the setting it is told of has just changed, returns other settings to
/// change with it (a preset filling in its values), or `None` to leave the rest alone. It sees
/// the params with the new value already in. All hooks compare equal, as [`Migration`]s do.
#[derive(Clone, Copy)]
pub struct OnChange(pub fn(&str, &Params) -> Option<Params>);

impl std::fmt::Debug for OnChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnChange")
    }
}

impl PartialEq for OnChange {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Where a promoted slider (or a lesson) that named a replaced param goes: the new param, and
/// how old values map onto the new (`new = offset + scale * old`; a negative scale flips the
/// range, whose ends are then swapped). `wrap` is the period of a compass param (360°): a
/// mapped value below 0 or above the period comes round by one period. `unit` replaces the
/// slider's unit when the meaning changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderRename {
    pub param: &'static str,
    pub scale: f32,
    pub offset: f32,
    pub unit: Option<Unit>,
    pub wrap: Option<f32>,
}

impl SliderRename {
    /// The same range under a new name.
    pub const fn renamed(param: &'static str) -> Self {
        Self {
            param,
            scale: 1.0,
            offset: 0.0,
            unit: None,
            wrap: None,
        }
    }

    /// One old value in the new param's terms.
    pub fn value(&self, old: f32) -> f32 {
        let v = self.offset + self.scale * old;
        match self.wrap {
            Some(period) if v < 0.0 => v + period,
            Some(period) if v > period => v - period,
            _ => v,
        }
    }

    /// An old range (`min` ≤ `max`) in the new param's terms, low end first. A compass range
    /// that the mapping carries across 0 (or the period) has no single span left and becomes the
    /// whole circle.
    pub fn range(&self, min: f32, max: f32) -> (f32, f32) {
        let (a, b) = (
            self.offset + self.scale * min,
            self.offset + self.scale * max,
        );
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        match self.wrap {
            Some(period) if hi <= 0.0 && lo < 0.0 => (lo + period, hi + period),
            Some(period) if lo < 0.0 => (0.0, period),
            Some(period) if lo >= period && hi > period => (lo - period, hi - period),
            Some(period) if hi > period => (0.0, period),
            _ => (lo, hi),
        }
    }
}

/// A function that says, for the name of a param this node used to have, where a promoted
/// slider on it goes now (see [`SliderRename`]); `None` for any other name. Pairs with the
/// node's [`Migration`]. All hooks compare equal, as [`Migration`]s do.
#[derive(Clone, Copy)]
pub struct SliderMigration(pub fn(&str) -> Option<SliderRename>);

impl std::fmt::Debug for SliderMigration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SliderMigration")
    }
}

impl PartialEq for SliderMigration {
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
    /// Where promoted sliders on params the `migrate` hook replaced go now.
    #[serde(skip)]
    pub migrate_slider: Option<SliderMigration>,
    /// Settings that follow another when it changes (see [`NodeSchema::params_after_change`]).
    #[serde(skip)]
    pub on_change: Option<OnChange>,
}

/// Words of a spoken search ("make a lake") that say nothing about which node is wanted.
const FILLER: [&str; 14] = [
    "make", "add", "an", "the", "to", "of", "with", "my", "some", "for", "and", "in", "on", "me",
];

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
            migrate_slider: None,
            on_change: None,
        }
    }
    /// Set how params saved by an older version of the node are mapped onto this one's.
    pub fn migrate(mut self, f: fn(&Params) -> Params) -> Self {
        self.migrate = Some(Migration(f));
        self
    }
    /// Set where a promoted slider on a param the migration replaced goes (see [`SliderRename`]).
    pub fn migrate_slider(mut self, f: fn(&str) -> Option<SliderRename>) -> Self {
        self.migrate_slider = Some(SliderMigration(f));
        self
    }
    /// Set which settings follow another when it changes (see [`OnChange`]).
    pub fn on_change(mut self, f: fn(&str, &Params) -> Option<Params>) -> Self {
        self.on_change = Some(OnChange(f));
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

    /// The details panel's sections, in order: "Main" (the key settings), each named group in
    /// the order it first appears, "Settings" (the rest), "Pattern" (seeds) and "Advanced"
    /// (folded). Sections with no settings are left out.
    pub fn sections(&self) -> Vec<ParamSection<'_>> {
        let mut out: Vec<ParamSection> = vec![ParamSection::new(SECTION_MAIN, false)];
        for p in &self.params {
            let title = p.section();
            if !out.iter().any(|s| s.title == title) && !is_trailing_section(title) {
                out.push(ParamSection::new(title, false));
            }
        }
        for title in [SECTION_SETTINGS, SECTION_PATTERN, SECTION_ADVANCED] {
            out.push(ParamSection::new(title, title == SECTION_ADVANCED));
        }
        for p in &self.params {
            let title = p.section();
            if let Some(s) = out.iter_mut().find(|s| s.title == title) {
                s.params.push(p);
            }
        }
        out.retain(|s| !s.params.is_empty());
        out
    }

    /// Whether `param` applies with these values (see [`Condition`]); settings without a
    /// condition always apply.
    pub fn is_enabled(&self, param: &ParamSchema, params: &Params) -> bool {
        let Some(c) = &param.when else {
            return true;
        };
        let current = params
            .get(&c.param)
            .cloned()
            .or_else(|| self.param_schema(&c.param).map(|p| p.default_value()));
        current.as_ref() == Some(&c.equals)
    }

    /// Why this node's definition is inconsistent, if it is (see [`ParamSchema::problems`]),
    /// plus duplicate setting names and conditions on settings that do not exist.
    pub fn problems(&self) -> Vec<String> {
        let mut out: Vec<String> = self.params.iter().flat_map(|p| p.problems()).collect();
        for (i, p) in self.params.iter().enumerate() {
            if self.params[..i].iter().any(|q| q.name == p.name) {
                out.push(format!("{}: duplicate setting name", p.name));
            }
            if let Some(c) = &p.when
                && (c.param == p.name || self.param_schema(&c.param).is_none())
            {
                out.push(format!(
                    "{}: condition on unknown setting {}",
                    p.name, c.param
                ));
            }
        }
        out.into_iter()
            .map(|e| format!("{}.{e}", self.type_id))
            .collect()
    }

    pub fn default_params(&self) -> Params {
        self.params
            .iter()
            .map(|p| (p.name.clone(), p.default_value()))
            .collect()
    }

    /// Params saved by an older version, mapped onto the current names and kinds by the node's
    /// `migrate` hook; the same params when it has none. Nothing is filled in or clamped.
    pub fn migrate_params(&self, params: &Params) -> Params {
        match self.migrate {
            Some(Migration(f)) => f(params),
            None => params.clone(),
        }
    }

    /// Where a promoted slider on `old_param` goes now, when the node's migration replaced it.
    pub fn migrate_slider_for(&self, old_param: &str) -> Option<SliderRename> {
        let SliderMigration(f) = self.migrate_slider?;
        f(old_param)
    }

    /// The node's whole params after `changed` was set to the value already in `params`: the
    /// node's `on_change` hook's settings laid over `params`, each clamped to its schema (names
    /// the node does not have are dropped). `None` when the node has no hook or the hook leaves
    /// the rest alone. The caller stores each value that differs from `params` (as one undo step).
    pub fn params_after_change(&self, changed: &str, params: &Params) -> Option<Params> {
        let OnChange(f) = self.on_change?;
        let updates = f(changed, params)?;
        let mut out = params.clone();
        for (k, v) in updates {
            if let Some(p) = self.param_schema(&k) {
                out.insert(k, p.clamp(v));
            }
        }
        Some(out)
    }

    /// Fill missing params with defaults and clamp present ones.
    pub fn normalise_params(&self, params: &Params) -> Params {
        let params = &self.migrate_params(params);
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

    /// Fuzzy search score for the palette (0 = no match). The whole query is tried first; a
    /// query of several words that matches nowhere as a phrase still matches when every
    /// word is found in the label, synonyms, family or help text, ranked below any phrase hit.
    pub fn search_score(&self, query: &str) -> u32 {
        let q = query.trim().to_lowercase();
        let whole = self.phrase_score(&q, true);
        if whole > 0 {
            return whole;
        }
        let words: Vec<&str> = q
            .split_whitespace()
            .filter(|w| w.len() > 1 && !FILLER.contains(w))
            .collect();
        if words.is_empty() || q.split_whitespace().count() < 2 {
            return 0;
        }
        let worst = words
            .iter()
            .map(|w| self.phrase_score(w, false))
            .min()
            .unwrap_or(0);
        if worst == 0 { 0 } else { 1 + worst * 8 / 100 }
    }

    fn phrase_score(&self, q: &str, subsequence: bool) -> u32 {
        if q.is_empty() {
            return 1;
        }
        let label = self.label.to_lowercase();
        if label == q {
            return 100;
        }
        if label.starts_with(q) {
            return 80;
        }
        if label.contains(q) {
            return 60;
        }
        if self.synonyms.iter().any(|s| s.to_lowercase().contains(q)) {
            return 50;
        }
        if self.family.to_lowercase().contains(q) {
            return 30;
        }
        if self.help.to_lowercase().contains(q) {
            return 20;
        }
        if !subsequence {
            return 0;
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
    fn new_seeds_stay_short_and_change() {
        let mut s = 1;
        for _ in 0..1000 {
            s = next_seed(s);
            assert!((1..=9999).contains(&s), "{s}");
        }
        assert_ne!(next_seed(1), next_seed(2));
    }

    #[test]
    fn a_change_hook_lays_its_settings_over_the_params_clamped() {
        fn preset(changed: &str, p: &Params) -> Option<Params> {
            if changed != "kind" {
                return None;
            }
            let size = if p["kind"].as_str() == "big" {
                500.0
            } else {
                5.0
            };
            Some(Params::from([
                ("size".into(), ParamValue::Float(size)),
                ("unknown".into(), ParamValue::Float(1.0)),
            ]))
        }
        let s = NodeSchema::new("t", "T", "Test", "A test.")
            .param(ParamSchema::enumeration(
                "kind",
                "Kind",
                "",
                &["small", "big"],
                0,
            ))
            .param(ParamSchema::float(
                "size",
                "Size",
                "",
                Unit::Metres,
                0.0,
                100.0,
                5.0,
            ))
            .param(ParamSchema::float(
                "other",
                "Other",
                "",
                Unit::Metres,
                0.0,
                9.0,
                1.0,
            ))
            .on_change(preset);
        let mut p = s.default_params();
        p.insert("other".into(), ParamValue::Float(3.0));
        assert_eq!(s.params_after_change("kind", &p).unwrap(), {
            let mut q = p.clone();
            q.insert("size".into(), ParamValue::Float(5.0));
            q
        });
        p.insert("kind".into(), ParamValue::Enum("big".into()));
        let after = s.params_after_change("kind", &p).unwrap();
        // Clamped to the setting's range; names the node lacks are dropped; the rest kept.
        assert_eq!(after["size"], ParamValue::Float(100.0));
        assert!(!after.contains_key("unknown"));
        assert_eq!(after["other"], ParamValue::Float(3.0));
        assert_eq!(after["kind"], ParamValue::Enum("big".into()));
        // Another setting, or a node without a hook, changes nothing else.
        assert!(s.params_after_change("other", &p).is_none());
        let plain = NodeSchema::new("u", "U", "Test", "A test.");
        assert!(plain.params_after_change("kind", &p).is_none());
        // The hook is not data: two schemas that differ only in it compare equal.
        assert_eq!(s.clone().on_change(|_, _| None), s);
    }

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
    fn search_matches_several_words_across_label_synonyms_and_help() {
        let s = NodeSchema::new(
            "hydraulic_erode",
            "Hydraulic Erode",
            "Simulate",
            "Lets water carve valleys.",
        )
        .synonyms(&["rain"]);
        assert!(
            s.search_score("water valleys") > 0,
            "both words in the help"
        );
        assert!(s.search_score("rain erode") > 0, "synonym and label");
        assert!(
            s.search_score("make a valleys") > 0,
            "filler words are ignored"
        );
        assert_eq!(s.search_score("rain zzz"), 0, "every word must be found");
        assert!(s.search_score("hydraulic erode") > s.search_score("rain erode"));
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
    fn shapes_read_back_as_their_own_kind_and_never_as_paths() {
        use crate::shapes::{Shape, ShapeKind};
        let shapes = ParamValue::Shapes(ShapeList::new(vec![Shape::default_at(
            ShapeKind::Wedge,
            [1.0, 2.0],
            3.0,
            4,
        )]));
        for v in [
            shapes.clone(),
            ParamValue::Shapes(ShapeList::default()),
            ParamValue::Paths(PathList::default()),
        ] {
            let json = serde_json::to_string(&v).unwrap();
            assert_eq!(
                serde_json::from_str::<ParamValue>(&json).unwrap(),
                v,
                "{json}"
            );
        }
        // A wrong kind for a shapes parameter reads as no shapes, and the cook key differs
        // from an empty path list's.
        let s = ParamSchema::shapes("shapes", "Shapes", "");
        assert_eq!(
            s.clamp(ParamValue::Paths(PathList::default())),
            ParamValue::Shapes(ShapeList::default())
        );
        assert_eq!(s.clamp(shapes.clone()), shapes);
        let (mut a, mut b) = (vec![], vec![]);
        ParamValue::Shapes(ShapeList::default()).cook_bytes(&mut a);
        ParamValue::Paths(PathList::default()).cook_bytes(&mut b);
        assert_ne!(a, b);
        assert_eq!(shapes.describe(), "1 shape (1 wedge)");
    }

    #[test]
    fn every_list_kind_reads_back_as_itself_empty_or_not() {
        use crate::paths::{Path, PathPoint};
        use crate::sculpt::{SculptStroke, SculptTool};
        use crate::shapes::{Shape, ShapeKind};
        use crate::strokes::Stroke;
        let sculpt = ParamValue::Sculpt(SculptList::new(vec![SculptStroke {
            points: vec![[1.0, 2.0], [3.0, 4.0]],
            ..SculptStroke::new(SculptTool::Push)
        }]));
        let values = [
            ParamValue::Strokes(StrokeList::new(vec![
                serde_json::from_str::<Stroke>(r#"{"points":"1,2"}"#).unwrap(),
            ])),
            ParamValue::Strokes(StrokeList::default()),
            ParamValue::Paths(PathList::new(vec![Path {
                name: "Ridge".into(),
                points: vec![PathPoint::new([1.0, 2.0], 300.0, 400.0)],
            }])),
            ParamValue::Paths(PathList::default()),
            ParamValue::Shapes(ShapeList::new(vec![Shape::default_at(
                ShapeKind::Cone,
                [1.0, 2.0],
                0.0,
                1,
            )])),
            ParamValue::Shapes(ShapeList::default()),
            sculpt.clone(),
            ParamValue::Sculpt(SculptList::default()),
        ];
        for v in &values {
            let json = serde_json::to_string(v).unwrap();
            assert_eq!(
                &serde_json::from_str::<ParamValue>(&json).unwrap(),
                v,
                "{json}"
            );
        }
        // A wrong kind for a sculpt parameter reads as no strokes; every empty list has its
        // own cook key.
        let s = ParamSchema::sculpt("strokes", "Strokes", "");
        for other in &values[..6] {
            assert_eq!(
                s.clamp(other.clone()),
                ParamValue::Sculpt(SculptList::default())
            );
        }
        assert_eq!(s.clamp(sculpt.clone()), sculpt);
        let key = |v: &ParamValue| {
            let mut b = vec![];
            v.cook_bytes(&mut b);
            b
        };
        let empty = key(&ParamValue::Sculpt(SculptList::default()));
        for other in [&values[1], &values[3], &values[5]] {
            assert_ne!(key(other), empty);
        }
        assert_eq!(sculpt.describe(), "1 stroke (1 push)");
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

    fn panel_node() -> NodeSchema {
        let f = |n: &str| ParamSchema::float(n, n, "", Unit::Metres, 0.0, 10.0, 1.0);
        NodeSchema::new("t", "T", "Shapes", "")
            .param(f("plain"))
            .param(f("depth").group("Water"))
            .param(ParamSchema::seed("seed"))
            .param(f("size").key())
            .param(f("fine").advanced())
            .param(f("shape").group("Shape"))
            .param(f("width").group("Water"))
    }

    #[test]
    fn sections_list_key_then_groups_then_the_rest() {
        let s = panel_node();
        let got: Vec<(&str, bool, Vec<&str>)> = s
            .sections()
            .iter()
            .map(|sec| {
                let names = sec.params.iter().map(|p| p.name.as_str()).collect();
                (sec.title, sec.folded, names)
            })
            .collect();
        assert_eq!(
            got,
            vec![
                ("Main", false, vec!["size"]),
                ("Water", false, vec!["depth", "width"]),
                ("Shape", false, vec!["shape"]),
                ("Settings", false, vec!["plain"]),
                ("Pattern", false, vec!["seed"]),
                ("Advanced", true, vec!["fine"]),
            ]
        );
        // Every setting is listed exactly once.
        let listed: usize = s.sections().iter().map(|x| x.params.len()).sum();
        assert_eq!(listed, s.params.len());
        // A node with no settings has no sections.
        assert!(
            NodeSchema::new("e", "E", "Shapes", "")
                .sections()
                .is_empty()
        );
    }

    #[test]
    fn a_condition_enables_a_setting_only_at_its_value() {
        let s = NodeSchema::new("t", "T", "Shapes", "")
            .param(ParamSchema::boolean("carve", "Carve", "", false))
            .param(
                ParamSchema::float("width", "Width", "", Unit::Metres, 0.0, 9.0, 1.0)
                    .when("carve", ParamValue::Bool(true)),
            );
        let width = s.param_schema("width").unwrap();
        let mut p = Params::new();
        assert!(!s.is_enabled(width, &p), "falls back to the default (off)");
        p.insert("carve".into(), ParamValue::Bool(true));
        assert!(s.is_enabled(width, &p));
        assert!(s.is_enabled(s.param_schema("carve").unwrap(), &p));
    }

    #[test]
    fn problems_catch_inconsistent_definitions() {
        assert!(
            panel_node().problems().is_empty(),
            "{:?}",
            panel_node().problems()
        );
        let bad = NodeSchema::new("b", "B", "Shapes", "")
            .param(ParamSchema::float(
                "a",
                "A",
                "",
                Unit::Metres,
                0.0,
                1.0,
                2.0,
            ))
            .param(ParamSchema::float("s", "S", "", Unit::Metres, 0.0, 1.0, 0.5).slider(0.5, 3.0))
            .param(ParamSchema::boolean("k", "K", "", true).key().advanced())
            .param(ParamSchema::boolean("k", "K", "", true))
            .param(ParamSchema::boolean("w", "W", "", true).when("nope", ParamValue::Bool(true)))
            .param(ParamSchema::boolean("x", "X", "", true).slider(0.0, 1.0));
        let p = bad.problems();
        for want in [
            "b.a: default 2 outside",
            "b.s: slider 0.5..3 not inside",
            "b.k: both key and advanced",
            "b.k: duplicate setting name",
            "b.w: condition on unknown setting nope",
            "b.x: slider on a setting that is not a number",
        ] {
            assert!(p.iter().any(|e| e.starts_with(want)), "{want} in {p:?}");
        }
    }

    #[test]
    #[should_panic(expected = "default option 2 of 2")]
    fn an_enumeration_default_must_be_one_of_its_options() {
        ParamSchema::enumeration("m", "M", "", &["a", "b"], 2);
    }

    #[test]
    fn slider_range_prefers_the_soft_range() {
        let p = ParamSchema::float("h", "H", "", Unit::Metres, 0.0, 9000.0, 10.0);
        assert_eq!(p.slider_range(), Some((0.0, 9000.0)));
        assert_eq!(p.slider(0.0, 3000.0).slider_range(), Some((0.0, 3000.0)));
        let i = ParamSchema::int("n", "N", "", 1, 8, 4);
        assert_eq!(i.slider_range(), Some((1.0, 8.0)));
        assert_eq!(
            ParamSchema::boolean("b", "B", "", true).slider_range(),
            None
        );
    }

    #[test]
    fn a_file_setting_holds_text_and_keeps_its_extensions() {
        let f = ParamSchema::file("path", "File", "", &["PNG", "tif"]);
        assert_eq!(f.default_value(), ParamValue::Text(String::new()));
        assert_eq!(
            f.clamp(ParamValue::Text("assets/h.png".into())),
            ParamValue::Text("assets/h.png".into())
        );
        assert_eq!(f.clamp(ParamValue::Float(1.0)), f.default_value());
        match &f.kind {
            ParamKind::File { extensions, .. } => assert_eq!(extensions, &["png", "tif"]),
            k => panic!("{k:?}"),
        }
        // New fields are left out when unset, so older schema files read the same.
        let json = serde_json::to_value(ParamSchema::boolean("b", "B", "", true)).unwrap();
        for k in ["advanced", "group", "slider", "when"] {
            assert!(json.get(k).is_none(), "{k}");
        }
    }
}
