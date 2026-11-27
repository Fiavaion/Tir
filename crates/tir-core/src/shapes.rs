//! Simple shapes laid on the ground (Phase D): spheres, cones, boxes, cylinders, wedges and
//! rings, stored as numbers in world metres in a Shapes node's parameter.
//!
//! A shape is a centre, a size along and across its length axis, a height and a turn, plus how
//! it meets the ground. The geometry here (the shape's own frame, its profile and the signed
//! distance to its footprint's edge) is shared by the Shapes node, which lays the shapes on a
//! height field, and the viewport, which draws their outlines and picks them. Like paths, the
//! shapes live in a node parameter, so they undo, diff in git and cook the same at any size.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The parameter that holds a Shapes node's shapes.
pub const SHAPES_PARAM: &str = "shapes";

/// Smallest and largest a shape can be across or along, metres.
pub const MIN_SIZE_M: f32 = 10.0;
pub const MAX_SIZE_M: f32 = 50_000.0;
/// Deepest and highest a shape can be, metres (negative digs in).
pub const MIN_HEIGHT_M: f32 = -5_000.0;
pub const MAX_HEIGHT_M: f32 = 9_000.0;
/// The widest soft edge, metres.
pub const MAX_EDGE_M: f32 = 5_000.0;
/// The lowest and highest level a shape can stand on (Raise to, Lower to, Flatten), metres.
pub const MIN_FOOT_M: f32 = -12_000.0;
pub const MAX_FOOT_M: f32 = 12_000.0;

/// A new shape's size, height, edge, form and irregularity (the editor's drop defaults).
pub const DEFAULT_SIZE_M: f32 = 2_000.0;
pub const DEFAULT_HEIGHT_M: f32 = 600.0;
pub const DEFAULT_EDGE_M: f32 = 200.0;
pub const DEFAULT_FORM: f32 = 0.3;
pub const DEFAULT_IRREGULARITY: f32 = 0.2;

/// What a shape is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShapeKind {
    /// The top half of a sphere (a height map holds no overhangs).
    #[default]
    Sphere,
    /// A cone, with a crater cut from its top when its form is above 0.
    Cone,
    /// A block with flat top and sides, its corners rounded by its form.
    Box,
    /// A flat-topped round block.
    Cylinder,
    /// A long ridge with sloping sides and rounded ends; its form rounds the crest.
    Wedge,
    /// A raised ring wall with a flat floor inside; its form thickens the wall.
    Ring,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 6] = [
        ShapeKind::Sphere,
        ShapeKind::Cone,
        ShapeKind::Box,
        ShapeKind::Cylinder,
        ShapeKind::Wedge,
        ShapeKind::Ring,
    ];
    /// The id saved in graph.toml: "sphere", "cone", ...
    pub fn id(self) -> &'static str {
        match self {
            ShapeKind::Sphere => "sphere",
            ShapeKind::Cone => "cone",
            ShapeKind::Box => "box",
            ShapeKind::Cylinder => "cylinder",
            ShapeKind::Wedge => "wedge",
            ShapeKind::Ring => "ring",
        }
    }
    pub fn from_id(id: &str) -> Option<ShapeKind> {
        ShapeKind::ALL.into_iter().find(|k| k.id() == id)
    }
    /// The name shown in the UI: "Sphere", "Cone", ...
    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Sphere => "Sphere",
            ShapeKind::Cone => "Cone",
            ShapeKind::Box => "Box",
            ShapeKind::Cylinder => "Cylinder",
            ShapeKind::Wedge => "Wedge",
            ShapeKind::Ring => "Ring",
        }
    }
    /// What the form slider does for this kind, or `None` when it does nothing.
    pub fn form_label(self) -> Option<&'static str> {
        match self {
            ShapeKind::Cone => Some("Crater size"),
            ShapeKind::Box => Some("Corner rounding"),
            ShapeKind::Wedge => Some("Crest roundness"),
            ShapeKind::Ring => Some("Wall thickness"),
            ShapeKind::Sphere | ShapeKind::Cylinder => None,
        }
    }
    fn plural(self, n: usize) -> String {
        let id = self.id();
        match (n, self) {
            (1, _) => format!("1 {id}"),
            (_, ShapeKind::Box) => format!("{n} boxes"),
            _ => format!("{n} {id}s"),
        }
    }
}

/// How a shape meets the ground under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShapeMode {
    /// Adds the shape's height to the ground.
    #[default]
    Add,
    /// Raises the ground to the shape standing on its foot level; never lowers it.
    Raise,
    /// Lowers the ground to the shape standing on its foot level; never raises it.
    Lower,
    /// Sets the ground to the shape standing on its foot level.
    Flatten,
}

impl ShapeMode {
    pub const ALL: [ShapeMode; 4] = [
        ShapeMode::Add,
        ShapeMode::Raise,
        ShapeMode::Lower,
        ShapeMode::Flatten,
    ];
    /// The id saved in graph.toml: "add", "raise", "lower", "flatten".
    pub fn id(self) -> &'static str {
        match self {
            ShapeMode::Add => "add",
            ShapeMode::Raise => "raise",
            ShapeMode::Lower => "lower",
            ShapeMode::Flatten => "flatten",
        }
    }
    pub fn from_id(id: &str) -> Option<ShapeMode> {
        ShapeMode::ALL.into_iter().find(|m| m.id() == id)
    }
    /// The name shown in the UI: "Add", "Raise to", "Lower to", "Flatten".
    pub fn label(self) -> &'static str {
        match self {
            ShapeMode::Add => "Add",
            ShapeMode::Raise => "Raise to",
            ShapeMode::Lower => "Lower to",
            ShapeMode::Flatten => "Flatten",
        }
    }
    /// True when the shape stands on its foot level rather than on the ground.
    pub fn uses_foot(self) -> bool {
        self != ShapeMode::Add
    }
}

fn d_size() -> f32 {
    DEFAULT_SIZE_M
}
fn d_height() -> f32 {
    DEFAULT_HEIGHT_M
}
fn d_edge() -> f32 {
    DEFAULT_EDGE_M
}
fn d_form() -> f32 {
    DEFAULT_FORM
}
fn d_irregularity() -> f32 {
    DEFAULT_IRREGULARITY
}

/// One shape. In graph.toml it is a table with every field named; a hand-written one needs
/// only `kind` and `pos`, the rest take the drop defaults.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub kind: ShapeKind,
    /// Centre, world metres (the frame `PathPoint::pos` uses).
    pub pos: [f32; 2],
    /// Across, before the turn, metres.
    #[serde(default = "d_size")]
    pub width_m: f32,
    /// Along the length axis, metres. Round kinds are an ellipse.
    #[serde(default = "d_size")]
    pub length_m: f32,
    /// Peak height, metres; negative digs in.
    #[serde(default = "d_height")]
    pub height_m: f32,
    /// Compass bearing of the length axis, degrees: 0 = north, clockwise.
    #[serde(default)]
    pub turn_deg: f32,
    /// Soft edge inside the footprint, metres.
    #[serde(default = "d_edge")]
    pub edge_m: f32,
    /// 0..1, per kind: Cone crater size, Box corner rounding, Wedge crest roundness, Ring
    /// wall thickness (Sphere, Cylinder: unused).
    #[serde(default = "d_form")]
    pub form: f32,
    #[serde(default)]
    pub mode: ShapeMode,
    /// Raise to, Lower to, Flatten: the level the shape stands on (absolute metres). Add
    /// ignores it.
    #[serde(default)]
    pub foot_m: f32,
    /// 0..1: how far noise bends the outline and roughens the profile.
    #[serde(default = "d_irregularity")]
    pub irregularity: f32,
    /// This shape's own random stream.
    #[serde(default)]
    pub seed: u32,
}

impl Shape {
    /// A new shape of `kind` centred on `pos` with the editor's drop defaults: 2000 m wide and
    /// long, 600 m high, a 200 m edge, form 0.3, Add, irregularity 0.2, no turn.
    pub fn default_at(kind: ShapeKind, pos: [f32; 2], foot_m: f32, seed: u32) -> Shape {
        Shape {
            kind,
            pos,
            width_m: DEFAULT_SIZE_M,
            length_m: DEFAULT_SIZE_M,
            height_m: DEFAULT_HEIGHT_M,
            turn_deg: 0.0,
            edge_m: DEFAULT_EDGE_M,
            form: DEFAULT_FORM,
            mode: ShapeMode::Add,
            foot_m,
            irregularity: DEFAULT_IRREGULARITY,
            seed,
        }
    }

    fn is_finite(&self) -> bool {
        [
            self.pos[0],
            self.pos[1],
            self.width_m,
            self.length_m,
            self.height_m,
            self.turn_deg,
            self.edge_m,
            self.form,
            self.foot_m,
            self.irregularity,
        ]
        .iter()
        .all(|x| x.is_finite())
    }

    /// The shape with every number in its range (the turn wrapped into 0..360), or `None`
    /// when any of them is not finite.
    pub fn sanitised(mut self) -> Option<Shape> {
        if !self.is_finite() {
            return None;
        }
        self.width_m = self.width_m.clamp(MIN_SIZE_M, MAX_SIZE_M);
        self.length_m = self.length_m.clamp(MIN_SIZE_M, MAX_SIZE_M);
        self.height_m = self.height_m.clamp(MIN_HEIGHT_M, MAX_HEIGHT_M);
        self.turn_deg = self.turn_deg.rem_euclid(360.0);
        if self.turn_deg >= 360.0 {
            self.turn_deg = 0.0;
        }
        self.edge_m = self.edge_m.clamp(0.0, MAX_EDGE_M);
        self.form = self.form.clamp(0.0, 1.0);
        self.foot_m = self.foot_m.clamp(MIN_FOOT_M, MAX_FOOT_M);
        self.irregularity = self.irregularity.clamp(0.0, 1.0);
        Some(self)
    }

    /// Half the length (along `u`) and half the width (across `v`), metres.
    pub fn half_axes(&self) -> [f32; 2] {
        [0.5 * self.length_m, 0.5 * self.width_m]
    }

    /// Unit vector of the length axis in the world (x east, y north).
    pub fn length_axis(&self) -> [f32; 2] {
        let (s, c) = self.turn_deg.to_radians().sin_cos();
        [s, c]
    }

    /// Unit vector of the width axis in the world: the length axis turned a right angle
    /// clockwise (east when the shape points north).
    pub fn width_axis(&self) -> [f32; 2] {
        let [s, c] = self.length_axis();
        [c, -s]
    }

    /// World point `p` in the shape's own frame: `[u, v]`, metres along the length axis and
    /// across it from the centre.
    pub fn local(&self, p: [f32; 2]) -> [f32; 2] {
        let (dx, dy) = (p[0] - self.pos[0], p[1] - self.pos[1]);
        let l = self.length_axis();
        let w = self.width_axis();
        [dx * l[0] + dy * l[1], dx * w[0] + dy * w[1]]
    }

    /// The world point at `[u, v]` in the shape's own frame.
    pub fn world(&self, uv: [f32; 2]) -> [f32; 2] {
        let l = self.length_axis();
        let w = self.width_axis();
        [
            self.pos[0] + uv[0] * l[0] + uv[1] * w[0],
            self.pos[1] + uv[0] * l[1] + uv[1] * w[1],
        ]
    }

    /// The corner radius of a Box's footprint, metres.
    fn corner_m(&self) -> f32 {
        let [a, b] = self.half_axes();
        self.form.clamp(0.0, 1.0) * a.min(b)
    }

    /// Signed distance from `uv` (the shape's own frame) to its footprint's edge, metres:
    /// negative inside. Exact for a circle, a rounded rectangle and a stadium; for an ellipse,
    /// a first-order estimate that is exact on the edge.
    pub fn edge_distance_m(&self, uv: [f32; 2]) -> f32 {
        let [a, b] = self.half_axes();
        let [u, v] = uv;
        match self.kind {
            ShapeKind::Box => {
                let rc = self.corner_m();
                let qx = u.abs() - a + rc;
                let qy = v.abs() - b + rc;
                qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rc
            }
            ShapeKind::Wedge if a >= b => (u.abs() - (a - b)).max(0.0).hypot(v) - b,
            _ => ellipse_distance(u, v, a, b),
        }
    }

    /// True when the world point `p` is on the footprint.
    pub fn contains(&self, p: [f32; 2]) -> bool {
        self.edge_distance_m(self.local(p)) <= 0.0
    }

    /// The profile at `uv` (the shape's own frame): 0..1 of the shape's height, before the
    /// soft edge; 0 off the footprint.
    pub fn profile(&self, uv: [f32; 2]) -> f32 {
        let [a, b] = self.half_axes();
        let [u, v] = uv;
        let r = ((u / a).powi(2) + (v / b).powi(2)).sqrt();
        let form = self.form.clamp(0.0, 1.0);
        match self.kind {
            ShapeKind::Sphere => (1.0 - r * r).max(0.0).sqrt(),
            ShapeKind::Cone => {
                if r >= 1.0 {
                    0.0
                } else if form > 0.0 && r < form {
                    // The crater: the rim at 1 - form, the bowl falling smoothly to 60 % of
                    // the rim's height at the centre.
                    let q = r / form;
                    (1.0 - form) * (0.6 + 0.4 * q * q)
                } else {
                    1.0 - r
                }
            }
            ShapeKind::Cylinder => f32::from(r <= 1.0),
            ShapeKind::Box => f32::from(self.edge_distance_m(uv) <= 0.0),
            ShapeKind::Wedge => {
                // Distance from the crest line, as a share of the half width; a footprint
                // shorter than it is wide is an ellipse with a crest point.
                let s = if a >= b {
                    (u.abs() - (a - b)).max(0.0).hypot(v) / b
                } else {
                    r
                };
                if s >= 1.0 {
                    0.0
                } else {
                    let flat = 1.0 - s;
                    let round = (1.0 - s * s).sqrt();
                    flat + (round - flat) * form
                }
            }
            ShapeKind::Ring => {
                let t = 0.05 + 0.9 * form;
                let centre = 1.0 - 0.5 * t;
                let x = (r - centre) / t;
                if x.abs() >= 0.5 {
                    0.0
                } else {
                    (std::f32::consts::PI * x).cos().powi(2)
                }
            }
        }
    }

    /// The footprint's outline as world points, in order round the shape (the first point is
    /// not repeated at the end), about `n` of them (at least 16). Noise from the shape's
    /// irregularity is not included: it bends the outline by at most about
    /// `irregularity × 0.15 × min(width, length) / 2`.
    pub fn outline(&self, n: usize) -> Vec<[f32; 2]> {
        let n = n.max(16);
        let [a, b] = self.half_axes();
        let tau = std::f32::consts::TAU;
        let local: Vec<[f32; 2]> = match self.kind {
            ShapeKind::Box => {
                let rc = self.corner_m();
                let k = if rc > 1e-3 { (n / 4).max(2) } else { 1 };
                let corners = [
                    (a - rc, b - rc, 0.0),
                    (-(a - rc), b - rc, 0.25),
                    (-(a - rc), -(b - rc), 0.5),
                    (a - rc, -(b - rc), 0.75),
                ];
                let mut out = Vec::with_capacity(4 * k);
                for (cu, cv, start) in corners {
                    for j in 0..k {
                        let t = if k == 1 {
                            0.0
                        } else {
                            j as f32 / (k - 1) as f32
                        };
                        let ang = tau * (start + 0.25 * t);
                        out.push([cu + rc * ang.cos(), cv + rc * ang.sin()]);
                    }
                }
                out
            }
            ShapeKind::Wedge if a >= b => {
                let k = (n / 2).max(8);
                let l = a - b;
                let mut out = Vec::with_capacity(2 * k);
                for (cu, start) in [(l, -0.25), (-l, 0.25)] {
                    for j in 0..k {
                        let ang = tau * (start + 0.5 * j as f32 / (k - 1) as f32);
                        out.push([cu + b * ang.cos(), b * ang.sin()]);
                    }
                }
                out
            }
            _ => (0..n)
                .map(|i| {
                    let ang = tau * i as f32 / n as f32;
                    [a * ang.cos(), b * ang.sin()]
                })
                .collect(),
        };
        // The straight sides of a box or wedge get points along them; the curves are
        // sampled finely enough already.
        let local = match self.kind {
            ShapeKind::Box | ShapeKind::Wedge => densify(&local, n),
            _ => local,
        };
        local.into_iter().map(|uv| self.world(uv)).collect()
    }

    fn hash_bytes(&self, out: &mut Vec<u8>) {
        out.push(
            ShapeKind::ALL
                .iter()
                .position(|k| *k == self.kind)
                .unwrap_or(0) as u8,
        );
        out.push(
            ShapeMode::ALL
                .iter()
                .position(|m| *m == self.mode)
                .unwrap_or(0) as u8,
        );
        for v in [
            self.pos[0],
            self.pos[1],
            self.width_m,
            self.length_m,
            self.height_m,
            self.turn_deg,
            self.edge_m,
            self.form,
            self.foot_m,
            self.irregularity,
        ] {
            out.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        out.extend_from_slice(&self.seed.to_le_bytes());
    }
}

/// The closed polygon `pts` with points added along every side longer than an `n`-th of the
/// perimeter: its corners are kept, and a line drawn over the terrain through the points
/// follows the ground.
fn densify(pts: &[[f32; 2]], n: usize) -> Vec<[f32; 2]> {
    let m = pts.len();
    let side = |i: usize| {
        let (p, q) = (pts[i], pts[(i + 1) % m]);
        (q[0] - p[0]).hypot(q[1] - p[1])
    };
    let perimeter: f32 = (0..m).map(side).sum();
    let step = perimeter / n as f32;
    let mut out = Vec::with_capacity(m + n);
    for i in 0..m {
        let (p, q) = (pts[i], pts[(i + 1) % m]);
        let len = side(i);
        if len < 1e-3 {
            continue;
        }
        let k = if step > 0.0 {
            ((len / step).ceil() as usize).max(1)
        } else {
            1
        };
        for j in 0..k {
            let t = j as f32 / k as f32;
            out.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]);
        }
    }
    out
}

/// Signed distance to the ellipse with half axes `a` (along `u`) and `b` (across), metres:
/// exact for a circle, otherwise the first-order estimate `f / |∇f|` of the implicit form,
/// which is exact on the edge and never zero inside.
fn ellipse_distance(u: f32, v: f32, a: f32, b: f32) -> f32 {
    if (a - b).abs() <= 1e-3 * a.max(b) {
        return u.hypot(v) - a;
    }
    let k0 = ((u / a).powi(2) + (v / b).powi(2)).sqrt();
    let k1 = ((u / (a * a)).powi(2) + (v / (b * b)).powi(2)).sqrt();
    if k1 <= 0.0 {
        return -a.min(b);
    }
    k0 * (k0 - 1.0) / k1
}

/// The shapes of one Shapes node, in the order they are laid. Shared, so cloning a graph
/// (every cook request, every undo entry) does not copy them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeList(pub Arc<Vec<Shape>>);

impl ShapeList {
    pub fn new(shapes: Vec<Shape>) -> Self {
        ShapeList(Arc::new(shapes))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn iter(&self) -> std::slice::Iter<'_, Shape> {
        self.0.iter()
    }
    /// Every shape sanitised (see [`Shape::sanitised`]); shapes with a number that is not
    /// finite are dropped.
    pub fn sanitised(&self) -> ShapeList {
        ShapeList::new(self.0.iter().filter_map(|s| s.sanitised()).collect())
    }
    pub fn hash_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
        for s in self.0.iter() {
            s.hash_bytes(out);
        }
    }
    /// A seed for a new shape: one more than the largest here (1 for the first).
    pub fn fresh_seed(&self) -> u32 {
        self.0
            .iter()
            .map(|s| s.seed)
            .max()
            .map_or(1, |s| s.wrapping_add(1))
    }
    /// Plain words for the assistant and the node panel, by count and kinds, never
    /// coordinates: "3 shapes (2 spheres, 1 box)".
    pub fn summary(&self) -> String {
        let n = self.0.len();
        if n == 0 {
            return "no shapes".into();
        }
        let parts: Vec<String> = ShapeKind::ALL
            .into_iter()
            .filter_map(|k| {
                let c = self.0.iter().filter(|s| s.kind == k).count();
                (c > 0).then(|| k.plural(c))
            })
            .collect();
        format!(
            "{n} shape{} ({})",
            if n == 1 { "" } else { "s" },
            parts.join(", ")
        )
    }
}

/// On disk the list is a table, `{ shape = [ ... ] }`: one table per shape, every field
/// named. The `shape` key is what tells a saved list of shapes from drawn paths when the
/// untagged parameter value is read back.
impl Serialize for ShapeList {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Doc<'a> {
            shape: &'a [Shape],
        }
        Doc {
            shape: self.0.as_slice(),
        }
        .serialize(s)
    }
}

/// One entry of a saved shape list: a shape, or something that cannot be read as one.
#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Shape(Shape),
    Unreadable(serde::de::IgnoredAny),
}

/// A saved list loads even when some shapes in it cannot be read: those are dropped with a
/// warning, and the project opens with the rest. The `shape` key itself must be there.
impl<'de> Deserialize<'de> for ShapeList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Doc {
            shape: Vec<Entry>,
        }
        let entries = Doc::deserialize(d)?.shape;
        let total = entries.len();
        let shapes: Vec<Shape> = entries
            .into_iter()
            .filter_map(|e| match e {
                Entry::Shape(s) => Some(s),
                Entry::Unreadable(_) => None,
            })
            .collect();
        if shapes.len() < total {
            eprintln!(
                "warning: {} shape(s) could not be read and were left out",
                total - shapes.len()
            );
        }
        Ok(ShapeList::new(shapes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sphere() -> Shape {
        Shape::default_at(ShapeKind::Sphere, [4000.0, 4000.0], 120.0, 7)
    }

    #[test]
    fn shapes_round_trip_through_json_as_a_table_of_named_fields() {
        let mut b = Shape::default_at(ShapeKind::Box, [10.5, -20.25], 0.0, 2);
        b.mode = ShapeMode::Flatten;
        b.turn_deg = 30.0;
        let l = ShapeList::new(vec![sphere(), b]);
        let s = serde_json::to_string(&l).unwrap();
        assert!(
            s.starts_with(r#"{"shape":[{"kind":"sphere","pos":[4000.0,4000.0]"#),
            "{s}"
        );
        assert!(s.contains(r#""mode":"flatten""#), "{s}");
        assert!(s.contains(r#""width_m":2000.0"#), "{s}");
        let back: ShapeList = serde_json::from_str(&s).unwrap();
        assert_eq!(back, l);
        // An empty list keeps its key, so it is never read back as something else.
        assert_eq!(
            serde_json::to_string(&ShapeList::default()).unwrap(),
            r#"{"shape":[]}"#
        );
        // A table without the key is not a shape list.
        assert!(serde_json::from_str::<ShapeList>("{}").is_err());
        assert!(serde_json::from_str::<ShapeList>(r#"{"path":[]}"#).is_err());
    }

    #[test]
    fn a_hand_written_shape_needs_only_kind_and_pos_and_unreadable_ones_are_dropped() {
        let text = r#"{"shape":[
            {"kind":"cone","pos":[1,2]},
            {"kind":"pyramid","pos":[1,2]},
            {"pos":[1,2]},
            5,
            {"kind":"ring","pos":[3,4],"height_m":-100,"mode":"lower"}
        ]}"#;
        let l: ShapeList = serde_json::from_str(text).unwrap();
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(
            l.0[0],
            Shape::default_at(ShapeKind::Cone, [1.0, 2.0], 0.0, 0)
        );
        assert_eq!(l.0[1].kind, ShapeKind::Ring);
        assert_eq!(l.0[1].height_m, -100.0);
        assert_eq!(l.0[1].mode, ShapeMode::Lower);
    }

    #[test]
    fn sanitising_clamps_every_field_and_drops_shapes_that_are_not_finite() {
        let mut s = sphere();
        s.width_m = 1.0;
        s.length_m = 1e9;
        s.height_m = -1e6;
        s.turn_deg = -30.0;
        s.edge_m = -5.0;
        s.form = 3.0;
        s.foot_m = 1e7;
        s.irregularity = -1.0;
        let mut bad = sphere();
        bad.edge_m = f32::NAN;
        let mut far = sphere();
        far.pos[0] = f32::INFINITY;
        let l = ShapeList::new(vec![s, bad, far]).sanitised();
        assert_eq!(l.len(), 1);
        let s = l.0[0];
        assert_eq!(s.width_m, MIN_SIZE_M);
        assert_eq!(s.length_m, MAX_SIZE_M);
        assert_eq!(s.height_m, MIN_HEIGHT_M);
        assert_eq!(s.turn_deg, 330.0);
        assert_eq!(s.edge_m, 0.0);
        assert_eq!(s.form, 1.0);
        assert_eq!(s.foot_m, MAX_FOOT_M);
        assert_eq!(s.irregularity, 0.0);
        // A sane shape is unchanged.
        assert_eq!(sphere().sanitised(), Some(sphere()));
    }

    #[test]
    fn summary_counts_kinds_without_coordinates() {
        let l = ShapeList::new(vec![
            sphere(),
            Shape::default_at(ShapeKind::Box, [1234.5, 0.0], 0.0, 1),
            sphere(),
        ]);
        assert_eq!(l.summary(), "3 shapes (2 spheres, 1 box)");
        assert!(!l.summary().contains("1234") && !l.summary().contains("4000"));
        assert_eq!(
            ShapeList::new(vec![sphere()]).summary(),
            "1 shape (1 sphere)"
        );
        assert_eq!(ShapeList::default().summary(), "no shapes");
        assert_eq!(l.fresh_seed(), 8);
        assert_eq!(ShapeList::default().fresh_seed(), 1);
    }

    #[test]
    fn the_frame_turns_clockwise_from_north_and_the_outline_is_on_the_edge() {
        let mut s = Shape::default_at(ShapeKind::Box, [100.0, 200.0], 0.0, 0);
        s.length_m = 4000.0;
        s.turn_deg = 90.0;
        // Turned to the east, the length axis points along +x.
        let uv = s.local([2100.0, 200.0]);
        assert!(
            (uv[0] - 2000.0).abs() < 1e-2 && uv[1].abs() < 1e-2,
            "{uv:?}"
        );
        let p = s.world([500.0, -300.0]);
        let back = s.local(p);
        assert!((back[0] - 500.0).abs() < 1e-2 && (back[1] + 300.0).abs() < 1e-2);
        for kind in ShapeKind::ALL {
            for form in [0.0, 0.3, 1.0] {
                let s = Shape { kind, form, ..s };
                let pts = s.outline(64);
                assert!(pts.len() >= 16, "{kind:?}");
                for q in pts {
                    let d = s.edge_distance_m(s.local(q));
                    assert!(d.abs() < 1.0, "{kind:?} form {form}: {d}");
                }
                assert!(s.contains(s.pos) && !s.contains([s.pos[0], s.pos[1] + 1500.0]));
            }
        }
    }
}
