//! Sculpt strokes (Phase E): brush strokes that raise, lower, smooth, flatten or push the
//! ground, stored as numbers in world metres in a Sculpt node's parameter.
//!
//! A sculpt stroke is a polyline with one brush, like a Paint Mask stroke ([`crate::strokes`]):
//! the same radius, hardness and falloff, and its points saved as one line of text,
//! "x,y x,y ...". It adds what a height brush needs: the tool, how many metres Raise and Lower
//! move the ground, how strongly the other tools blend in, and the level Flatten levels to.
//! Like painted strokes, sculpt strokes live in a node parameter, so they undo, diff in git
//! and cook the same at any resolution.

use crate::strokes::Falloff;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The parameter that holds a Sculpt node's strokes.
pub const SCULPT_PARAM: &str = "strokes";

/// Smallest, largest and new brush radius, metres.
pub const MIN_RADIUS_M: f32 = 5.0;
pub const MAX_RADIUS_M: f32 = 20_000.0;
pub const DEFAULT_RADIUS_M: f32 = 200.0;
/// Most, and new, metres Raise or Lower moves the ground at the brush centre.
pub const MAX_AMOUNT_M: f32 = 2_000.0;
pub const DEFAULT_AMOUNT_M: f32 = 20.0;
/// A new brush's strength (Smooth, Flatten, Push) and hardness.
pub const DEFAULT_STRENGTH: f32 = 0.5;
pub const DEFAULT_HARDNESS: f32 = 0.0;
/// The hardest brush: a little edge is always left, as for Paint Mask.
pub const MAX_HARDNESS: f32 = 0.99;
/// The lowest and highest level Flatten can level to, metres.
pub const MIN_LEVEL_M: f32 = -12_000.0;
pub const MAX_LEVEL_M: f32 = 12_000.0;

/// What a sculpt stroke does to the ground under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SculptTool {
    /// Builds the ground up by the stroke's amount at the brush centre.
    #[default]
    Raise,
    /// Digs the ground down by the stroke's amount at the brush centre.
    Lower,
    /// Blurs the ground as it was before the stroke, blended in by the strength.
    Smooth,
    /// Levels the ground towards the stroke's level.
    Flatten,
    /// Carries the ground along the drag, like liquify.
    Push,
}

impl SculptTool {
    pub const ALL: [SculptTool; 5] = [
        SculptTool::Raise,
        SculptTool::Lower,
        SculptTool::Smooth,
        SculptTool::Flatten,
        SculptTool::Push,
    ];
    /// The id saved in graph.toml: "raise", "lower", "smooth", "flatten", "push".
    pub fn id(self) -> &'static str {
        match self {
            SculptTool::Raise => "raise",
            SculptTool::Lower => "lower",
            SculptTool::Smooth => "smooth",
            SculptTool::Flatten => "flatten",
            SculptTool::Push => "push",
        }
    }
    pub fn from_id(id: &str) -> Option<SculptTool> {
        SculptTool::ALL.into_iter().find(|t| t.id() == id)
    }
    /// The name shown in the UI: "Raise", "Lower", ...
    pub fn label(self) -> &'static str {
        match self {
            SculptTool::Raise => "Raise",
            SculptTool::Lower => "Lower",
            SculptTool::Smooth => "Smooth",
            SculptTool::Flatten => "Flatten",
            SculptTool::Push => "Push",
        }
    }
    /// True when the stroke's amount sets how far it moves the ground (Raise, Lower); the
    /// other tools blend by their strength instead.
    pub fn uses_amount(self) -> bool {
        matches!(self, SculptTool::Raise | SculptTool::Lower)
    }
}

fn d_radius() -> f32 {
    DEFAULT_RADIUS_M
}
fn d_amount() -> f32 {
    DEFAULT_AMOUNT_M
}
fn d_strength() -> f32 {
    DEFAULT_STRENGTH
}
fn d_hardness() -> f32 {
    DEFAULT_HARDNESS
}

/// One sculpt stroke. In graph.toml it is a table with every field named; a hand-written one
/// needs only `tool` and `points`, the rest take the new-brush defaults.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SculptStroke {
    pub tool: SculptTool,
    /// Brush radius, metres.
    #[serde(default = "d_radius")]
    pub radius_m: f32,
    /// Raise, Lower: metres added or taken at the brush centre. The others ignore it.
    #[serde(default = "d_amount")]
    pub amount_m: f32,
    /// 0..1: how far Smooth, Flatten and Push blend in. Raise and Lower ignore it.
    #[serde(default = "d_strength")]
    pub strength: f32,
    /// 0..1: the share of the radius that is solid before the edge starts to fade.
    #[serde(default = "d_hardness")]
    pub hardness: f32,
    #[serde(default)]
    pub falloff: Falloff,
    /// Flatten: the level, metres (the ground under the stroke's first point when it was
    /// drawn). The others ignore it.
    #[serde(default)]
    pub level_m: f32,
    /// World x, y in metres, saved as one line of text, "x,y x,y ...". One point is a dab.
    #[serde(with = "crate::strokes::points_text")]
    pub points: Vec<[f32; 2]>,
}

impl Default for SculptStroke {
    /// A Raise stroke with the new-brush defaults and no points.
    fn default() -> Self {
        SculptStroke::new(SculptTool::Raise)
    }
}

impl SculptStroke {
    /// A stroke with `tool` and the new-brush defaults (200 m radius, 20 m amount, strength
    /// 0.5, hardness 0, smooth falloff, level 0) and no points.
    pub fn new(tool: SculptTool) -> Self {
        SculptStroke {
            tool,
            radius_m: DEFAULT_RADIUS_M,
            amount_m: DEFAULT_AMOUNT_M,
            strength: DEFAULT_STRENGTH,
            hardness: DEFAULT_HARDNESS,
            falloff: Falloff::Smooth,
            level_m: 0.0,
            points: vec![],
        }
    }

    /// The stroke with every number in its range and only finite points. A number that is
    /// not finite takes its default. Loading a hand-edited file can never make the node
    /// misbehave.
    pub fn sanitised(mut self) -> SculptStroke {
        let fin = |x: f32, d: f32| if x.is_finite() { x } else { d };
        self.radius_m = fin(self.radius_m, DEFAULT_RADIUS_M).clamp(MIN_RADIUS_M, MAX_RADIUS_M);
        self.amount_m = fin(self.amount_m, DEFAULT_AMOUNT_M).clamp(0.0, MAX_AMOUNT_M);
        self.strength = fin(self.strength, DEFAULT_STRENGTH).clamp(0.0, 1.0);
        self.hardness = fin(self.hardness, DEFAULT_HARDNESS).clamp(0.0, MAX_HARDNESS);
        self.level_m = fin(self.level_m, 0.0).clamp(MIN_LEVEL_M, MAX_LEVEL_M);
        self.points.retain(|p| p[0].is_finite() && p[1].is_finite());
        self
    }

    /// The segments the stroke is drawn from: a dot at its first point, then each pair of
    /// points along it (as [`crate::Stroke::segments`]).
    pub fn segments(&self) -> impl Iterator<Item = ([f32; 2], [f32; 2])> + '_ {
        self.points.iter().enumerate().map(|(i, p)| {
            if i == 0 {
                (*p, *p)
            } else {
                (self.points[i - 1], *p)
            }
        })
    }

    /// World-space bounds (min x, min y, max x, max y) including the radius: outside them the
    /// stroke changes nothing.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let first = self.points.first()?;
        let mut b = [first[0], first[1], first[0], first[1]];
        for p in &self.points {
            b[0] = b[0].min(p[0]);
            b[1] = b[1].min(p[1]);
            b[2] = b[2].max(p[0]);
            b[3] = b[3].max(p[1]);
        }
        let r = self.radius_m;
        Some([b[0] - r, b[1] - r, b[2] + r, b[3] + r])
    }

    fn hash_bytes(&self, out: &mut Vec<u8>) {
        out.push(self.tool as u8);
        out.push(self.falloff as u8);
        for v in [
            self.radius_m,
            self.amount_m,
            self.strength,
            self.hardness,
            self.level_m,
        ] {
            out.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        out.extend_from_slice(&(self.points.len() as u32).to_le_bytes());
        for p in &self.points {
            out.extend_from_slice(&p[0].to_bits().to_le_bytes());
            out.extend_from_slice(&p[1].to_bits().to_le_bytes());
        }
    }
}

/// The strokes of one Sculpt node, oldest first. Shared, so cloning a graph (every cook
/// request, every undo entry) does not copy the points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SculptList(pub Arc<Vec<SculptStroke>>);

impl SculptList {
    pub fn new(strokes: Vec<SculptStroke>) -> Self {
        SculptList(Arc::new(strokes))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn iter(&self) -> std::slice::Iter<'_, SculptStroke> {
        self.0.iter()
    }
    /// A copy with `s` added last.
    pub fn with(&self, s: SculptStroke) -> SculptList {
        let mut v = (*self.0).clone();
        v.push(s);
        SculptList::new(v)
    }
    /// Every stroke sanitised (see [`SculptStroke::sanitised`]); strokes left with no points
    /// are dropped.
    pub fn sanitised(&self) -> SculptList {
        SculptList::new(
            self.0
                .iter()
                .cloned()
                .map(SculptStroke::sanitised)
                .filter(|s| !s.points.is_empty())
                .collect(),
        )
    }
    pub fn hash_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
        for s in self.0.iter() {
            s.hash_bytes(out);
        }
    }
    /// Plain words for the assistant and the node panel, by count and tools, never
    /// coordinates: "3 strokes (2 raise, 1 push)".
    pub fn summary(&self) -> String {
        let n = self.0.len();
        if n == 0 {
            return "no strokes".into();
        }
        let parts: Vec<String> = SculptTool::ALL
            .into_iter()
            .filter_map(|t| {
                let c = self.0.iter().filter(|s| s.tool == t).count();
                (c > 0).then(|| format!("{c} {}", t.id()))
            })
            .collect();
        format!(
            "{n} stroke{} ({})",
            if n == 1 { "" } else { "s" },
            parts.join(", ")
        )
    }
}

/// On disk the list is a table, `{ sculpt = [ ... ] }`: one table per stroke. The `sculpt`
/// key is what tells a saved sculpt list from painted strokes (a bare list), shapes (`shape`)
/// and drawn paths (`path`) when the untagged parameter value is read back.
impl Serialize for SculptList {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Doc<'a> {
            sculpt: &'a [SculptStroke],
        }
        Doc {
            sculpt: self.0.as_slice(),
        }
        .serialize(s)
    }
}

/// One entry of a saved sculpt list: a stroke, or something that cannot be read as one.
#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Stroke(SculptStroke),
    Unreadable(serde::de::IgnoredAny),
}

/// A saved list loads even when some strokes in it cannot be read: those are dropped with a
/// warning, and the project opens with the rest. The `sculpt` key itself must be there.
impl<'de> Deserialize<'de> for SculptList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Doc {
            sculpt: Vec<Entry>,
        }
        let entries = Doc::deserialize(d)?.sculpt;
        let total = entries.len();
        let strokes: Vec<SculptStroke> = entries
            .into_iter()
            .filter_map(|e| match e {
                Entry::Stroke(s) => Some(s),
                Entry::Unreadable(_) => None,
            })
            .collect();
        if strokes.len() < total {
            eprintln!(
                "warning: {} sculpt stroke(s) could not be read and were left out",
                total - strokes.len()
            );
        }
        Ok(SculptList::new(strokes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(tool: SculptTool) -> SculptStroke {
        SculptStroke {
            points: vec![[10.0, 20.0], [30.5, 40.25]],
            ..SculptStroke::new(tool)
        }
    }

    #[test]
    fn sculpt_strokes_round_trip_through_json_under_their_own_key() {
        let mut flat = stroke(SculptTool::Flatten);
        flat.level_m = 123.5;
        flat.falloff = Falloff::Sharp;
        let l = SculptList::new(vec![
            stroke(SculptTool::Raise),
            flat,
            stroke(SculptTool::Push),
        ]);
        let s = serde_json::to_string(&l).unwrap();
        assert!(s.starts_with(r#"{"sculpt":[{"tool":"raise""#), "{s}");
        assert!(s.contains(r#""points":"10,20 30.5,40.25""#), "{s}");
        assert!(s.contains(r#""tool":"flatten""#) && s.contains(r#""level_m":123.5"#));
        assert!(s.contains(r#""falloff":"sharp""#), "{s}");
        let back: SculptList = serde_json::from_str(&s).unwrap();
        assert_eq!(back, l);
        // An empty list keeps its key, so it is never read back as something else.
        assert_eq!(
            serde_json::to_string(&SculptList::default()).unwrap(),
            r#"{"sculpt":[]}"#
        );
        // A table without the key, or a bare list, is not a sculpt list.
        assert!(serde_json::from_str::<SculptList>("{}").is_err());
        assert!(serde_json::from_str::<SculptList>(r#"{"shape":[]}"#).is_err());
        assert!(serde_json::from_str::<SculptList>(r#"{"path":[]}"#).is_err());
    }

    #[test]
    fn a_hand_written_stroke_needs_only_tool_and_points_and_unreadable_ones_are_dropped() {
        let text = r#"{"sculpt":[
            {"tool":"smooth","points":"1,2 3,4"},
            {"tool":"twist","points":"1,2"},
            {"points":"1,2"},
            {"tool":"raise","points":"1;2"},
            "not a stroke",
            {"tool":"push","points":[[5,6]],"strength":1}
        ]}"#;
        let l: SculptList = serde_json::from_str(text).unwrap();
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(
            l.0[0],
            SculptStroke {
                points: vec![[1.0, 2.0], [3.0, 4.0]],
                ..SculptStroke::new(SculptTool::Smooth)
            }
        );
        assert_eq!(l.0[1].tool, SculptTool::Push);
        assert_eq!(l.0[1].strength, 1.0);
        assert_eq!(l.0[1].points, vec![[5.0, 6.0]]);
    }

    #[test]
    fn sanitising_clamps_every_field_and_drops_bad_points_and_empty_strokes() {
        let mut s = stroke(SculptTool::Raise);
        s.radius_m = 1.0;
        s.amount_m = 1e6;
        s.strength = -2.0;
        s.hardness = 5.0;
        s.level_m = -1e7;
        s.points.push([f32::NAN, 0.0]);
        let mut nan = stroke(SculptTool::Lower);
        nan.radius_m = f32::INFINITY;
        nan.amount_m = f32::NAN;
        nan.strength = f32::NAN;
        nan.hardness = f32::NAN;
        nan.level_m = f32::NAN;
        let empty = SculptStroke {
            points: vec![[f32::INFINITY, 1.0]],
            ..stroke(SculptTool::Push)
        };
        let l = SculptList::new(vec![s, nan, empty]).sanitised();
        assert_eq!(l.len(), 2, "the stroke with no finite point is dropped");
        let s = &l.0[0];
        assert_eq!(s.radius_m, MIN_RADIUS_M);
        assert_eq!(s.amount_m, MAX_AMOUNT_M);
        assert_eq!(s.strength, 0.0);
        assert_eq!(s.hardness, MAX_HARDNESS);
        assert_eq!(s.level_m, MIN_LEVEL_M);
        assert_eq!(s.points.len(), 2);
        let n = &l.0[1];
        assert_eq!(
            (n.radius_m, n.amount_m, n.strength, n.hardness, n.level_m),
            (
                DEFAULT_RADIUS_M,
                DEFAULT_AMOUNT_M,
                DEFAULT_STRENGTH,
                DEFAULT_HARDNESS,
                0.0
            )
        );
        let mut big = stroke(SculptTool::Push);
        big.radius_m = 1e9;
        assert_eq!(big.sanitised().radius_m, MAX_RADIUS_M);
        // A sane stroke is unchanged.
        assert_eq!(
            stroke(SculptTool::Push).sanitised(),
            stroke(SculptTool::Push)
        );
    }

    #[test]
    fn summary_counts_tools_without_coordinates() {
        let l = SculptList::new(vec![
            stroke(SculptTool::Raise),
            stroke(SculptTool::Push),
            stroke(SculptTool::Raise),
        ]);
        assert_eq!(l.summary(), "3 strokes (2 raise, 1 push)");
        assert!(!l.summary().contains("30.5"));
        assert_eq!(
            SculptList::new(vec![stroke(SculptTool::Smooth)]).summary(),
            "1 stroke (1 smooth)"
        );
        assert_eq!(SculptList::default().summary(), "no strokes");
        let more = l.with(stroke(SculptTool::Flatten));
        assert_eq!((l.len(), more.len()), (3, 4));
        assert_eq!(more.0[3].tool, SculptTool::Flatten);
    }

    #[test]
    fn segments_start_with_a_dab_and_bounds_include_the_radius() {
        let s = stroke(SculptTool::Raise);
        let segs: Vec<_> = s.segments().collect();
        assert_eq!(
            segs,
            vec![([10.0, 20.0], [10.0, 20.0]), ([10.0, 20.0], [30.5, 40.25])]
        );
        assert_eq!(s.bounds(), Some([-190.0, -180.0, 230.5, 240.25]));
        assert_eq!(SculptStroke::default().bounds(), None);
        for t in SculptTool::ALL {
            assert_eq!(SculptTool::from_id(t.id()), Some(t));
        }
    }
}
