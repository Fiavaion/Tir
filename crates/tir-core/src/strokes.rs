//! Painted strokes, stored as vectors in world metres (ADVANCED-PLAN decision 3).
//!
//! A stroke is a polyline with one brush: its mode, radius, strength and edge. Strokes live in
//! a node parameter, so they undo, diff in git and rasterise the same at any resolution; they
//! are never stored as pixels.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// What a stroke does to the mask under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrokeMode {
    #[default]
    Paint,
    Erase,
    /// Blurs the mask as it was before the stroke, blended in by the brush.
    Smooth,
}

impl StrokeMode {
    pub const ALL: [StrokeMode; 3] = [StrokeMode::Paint, StrokeMode::Erase, StrokeMode::Smooth];

    pub fn label(self) -> &'static str {
        match self {
            StrokeMode::Paint => "Paint",
            StrokeMode::Erase => "Erase",
            StrokeMode::Smooth => "Smooth",
        }
    }
}

/// How the brush fades from its solid centre to its rim.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Falloff {
    #[default]
    Smooth,
    Linear,
    Sharp,
}

impl Falloff {
    pub const ALL: [Falloff; 3] = [Falloff::Smooth, Falloff::Linear, Falloff::Sharp];

    pub fn label(self) -> &'static str {
        match self {
            Falloff::Smooth => "Smooth",
            Falloff::Linear => "Linear",
            Falloff::Sharp => "Sharp",
        }
    }

    pub fn from_label(s: &str) -> Falloff {
        Falloff::ALL
            .into_iter()
            .find(|f| f.label().eq_ignore_ascii_case(s))
            .unwrap_or_default()
    }
}

/// One brush stroke: a polyline in world metres with the brush it was drawn with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub mode: StrokeMode,
    /// Brush radius in metres.
    pub radius_m: f32,
    /// 0..1: how far one stroke moves the mask towards white (Paint), black (Erase) or blurred.
    pub strength: f32,
    /// 0..1: the share of the radius that is solid before the edge starts to fade.
    #[serde(default)]
    pub hardness: f32,
    #[serde(default)]
    pub falloff: Falloff,
    /// World x, y in metres. Saved as one line of text, "x,y x,y ...", so a stroke is one
    /// readable line in graph.toml rather than four lines per point.
    #[serde(with = "points_text")]
    pub points: Vec<[f32; 2]>,
}

mod points_text {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(pts: &[[f32; 2]], s: S) -> Result<S::Ok, S::Error> {
        let text: Vec<String> = pts.iter().map(|p| format!("{},{}", p[0], p[1])).collect();
        s.serialize_str(&text.join(" "))
    }

    /// Text as written, or a list of pairs (hand-written files).
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Points {
        Text(String),
        List(Vec<[f32; 2]>),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<[f32; 2]>, D::Error> {
        match Points::deserialize(d)? {
            Points::List(v) => Ok(v),
            Points::Text(t) => t
                .split_whitespace()
                .map(|pair| {
                    let (x, y) = pair
                        .split_once(',')
                        .ok_or_else(|| D::Error::custom(format!("stroke point `{pair}`")))?;
                    let num = |v: &str| {
                        v.parse::<f32>()
                            .map_err(|_| D::Error::custom(format!("stroke point `{pair}`")))
                    };
                    Ok([num(x)?, num(y)?])
                })
                .collect(),
        }
    }
}

/// Smallest and largest brush radius, metres.
pub const MIN_RADIUS_M: f32 = 1.0;
pub const MAX_RADIUS_M: f32 = 5000.0;

impl Stroke {
    /// The stroke with its numbers made safe: finite points, radius, strength and hardness in
    /// range. Loading a hand-edited file can never make the rasteriser misbehave.
    pub fn sanitised(mut self) -> Stroke {
        let fin = |x: f32, d: f32| if x.is_finite() { x } else { d };
        self.radius_m = fin(self.radius_m, MIN_RADIUS_M).clamp(MIN_RADIUS_M, MAX_RADIUS_M);
        self.strength = fin(self.strength, 0.0).clamp(0.0, 1.0);
        self.hardness = fin(self.hardness, 0.0).clamp(0.0, 0.99);
        self.points.retain(|p| p[0].is_finite() && p[1].is_finite());
        self
    }

    /// World-space bounds (min x, min y, max x, max y) including the radius.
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
        out.push(self.mode as u8);
        out.push(self.falloff as u8);
        for v in [self.radius_m, self.strength, self.hardness] {
            out.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        out.extend_from_slice(&(self.points.len() as u32).to_le_bytes());
        for p in &self.points {
            out.extend_from_slice(&p[0].to_bits().to_le_bytes());
            out.extend_from_slice(&p[1].to_bits().to_le_bytes());
        }
    }
}

/// The strokes of one painted mask, oldest first. Shared, so cloning a graph (every cook
/// request, every undo entry) does not copy the points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrokeList(pub Arc<Vec<Stroke>>);

impl StrokeList {
    pub fn new(strokes: Vec<Stroke>) -> Self {
        StrokeList(Arc::new(strokes))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn iter(&self) -> std::slice::Iter<'_, Stroke> {
        self.0.iter()
    }
    /// A copy with `s` added last.
    pub fn with(&self, s: Stroke) -> StrokeList {
        let mut v = (*self.0).clone();
        v.push(s);
        StrokeList::new(v)
    }
    /// Every stroke sanitised (see [`Stroke::sanitised`]); empty polylines dropped.
    pub fn sanitised(&self) -> StrokeList {
        StrokeList::new(
            self.0
                .iter()
                .cloned()
                .map(Stroke::sanitised)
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
    /// Plain words for the assistant and the node panel: "3 strokes (2 paint, 1 erase)".
    pub fn summary(&self) -> String {
        let n = self.0.len();
        if n == 0 {
            return "no strokes".into();
        }
        let parts: Vec<String> = StrokeMode::ALL
            .iter()
            .filter_map(|m| {
                let c = self.0.iter().filter(|s| s.mode == *m).count();
                (c > 0).then(|| format!("{c} {}", m.label().to_lowercase()))
            })
            .collect();
        format!(
            "{n} stroke{} ({})",
            if n == 1 { "" } else { "s" },
            parts.join(", ")
        )
    }
}

impl Serialize for StrokeList {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.as_slice().serialize(s)
    }
}

impl<'de> Deserialize<'de> for StrokeList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Vec::<Stroke>::deserialize(d).map(StrokeList::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(mode: StrokeMode) -> Stroke {
        Stroke {
            mode,
            radius_m: 50.0,
            strength: 1.0,
            hardness: 0.2,
            falloff: Falloff::Smooth,
            points: vec![[10.0, 20.0], [30.5, 40.25]],
        }
    }

    #[test]
    fn strokes_round_trip_through_json() {
        let l = StrokeList::new(vec![stroke(StrokeMode::Paint), stroke(StrokeMode::Erase)]);
        let s = serde_json::to_string(&l).unwrap();
        assert!(s.contains(r#""mode":"erase""#), "{s}");
        assert!(s.contains(r#""points":"10,20 30.5,40.25""#), "{s}");
        let back: StrokeList = serde_json::from_str(&s).unwrap();
        assert_eq!(back, l);
        // Points written by hand as pairs load too; a malformed point is an error.
        let pairs = r#"[{"mode":"paint","radius_m":5,"strength":1,"points":[[1,2],[3.5,4]]}]"#;
        let back: StrokeList = serde_json::from_str(pairs).unwrap();
        assert_eq!(back.0[0].points, vec![[1.0, 2.0], [3.5, 4.0]]);
        let bad = r#"[{"mode":"paint","radius_m":5,"strength":1,"points":"1;2"}]"#;
        assert!(serde_json::from_str::<StrokeList>(bad).is_err());
    }

    #[test]
    fn sanitising_fixes_bad_numbers_and_drops_empty_strokes() {
        let mut bad = stroke(StrokeMode::Paint);
        bad.radius_m = f32::NAN;
        bad.strength = 4.0;
        bad.points.push([f32::INFINITY, 0.0]);
        let empty = Stroke {
            points: vec![],
            ..stroke(StrokeMode::Paint)
        };
        let l = StrokeList::new(vec![bad, empty]).sanitised();
        assert_eq!(l.len(), 1);
        let s = &l.0[0];
        assert_eq!(
            (s.radius_m, s.strength, s.points.len()),
            (MIN_RADIUS_M, 1.0, 2)
        );
    }

    #[test]
    fn summary_counts_modes() {
        let l = StrokeList::new(vec![
            stroke(StrokeMode::Paint),
            stroke(StrokeMode::Paint),
            stroke(StrokeMode::Smooth),
        ]);
        assert_eq!(l.summary(), "3 strokes (2 paint, 1 smooth)");
        assert_eq!(StrokeList::default().summary(), "no strokes");
    }
}
