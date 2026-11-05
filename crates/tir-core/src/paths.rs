//! Drawn paths, stored as vectors in world metres (ADVANCED-PLAN decision 4).
//!
//! A path is a named list of control points, each with its own width and height in metres.
//! The line through them is a centripetal Catmull–Rom curve (Yuksel, Schaefer and Keyser,
//! "Parameterization and applications of Catmull–Rom curves", 2011): it passes through every
//! point, never loops or cusps between them, and depends only on the points, so it is the
//! same at any resolution. [`Path::curve`] samples it at fixed spacing in metres, with the
//! tangent, the distance along the path and the width and height at each sample: the Path
//! node rasterises from these, and the viewport draws them.
//!
//! Paths live in a node parameter, so they undo, diff in git and cook the same at preview and
//! build size; they are never stored as pixels.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The parameter that holds a Path node's paths.
pub const PATHS_PARAM: &str = "paths";

/// A new point's width and height when there is no point to copy them from, metres.
pub const DEFAULT_WIDTH_M: f32 = 800.0;
pub const DEFAULT_HEIGHT_M: f32 = 500.0;
/// Narrowest and widest a path can be, metres.
pub const MIN_WIDTH_M: f32 = 1.0;
pub const MAX_WIDTH_M: f32 = 20_000.0;
/// The highest ridge (or deepest valley) a point can ask for, metres.
pub const MAX_HEIGHT_M: f32 = 5_000.0;
/// A path's name is cut to this many characters.
pub const MAX_NAME_CHARS: usize = 64;
/// The curve is sampled a tenth of the path's width apart along each span, but never closer
/// than this, metres. Wide paths are smooth on a large scale, so they need fewer samples.
pub const CURVE_STEP_M: f32 = 20.0;
/// Nor farther apart than this, metres.
pub const MAX_CURVE_STEP_M: f32 = 250.0;
/// Most samples one span between two points gets.
const MAX_SPAN_SAMPLES: usize = 1024;

/// One control point: where it is (world x, y in metres), how wide the path is there and how
/// high (or deep) its profile is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathPoint {
    pub pos: [f32; 2],
    pub width_m: f32,
    pub height_m: f32,
}

impl PathPoint {
    pub fn new(pos: [f32; 2], width_m: f32, height_m: f32) -> Self {
        PathPoint {
            pos,
            width_m,
            height_m,
        }
    }
}

fn default_name() -> String {
    "Path".into()
}

/// One named path. Missing fields take their defaults, so a hand-edited path still loads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Path {
    #[serde(default = "default_name")]
    pub name: String,
    /// Saved as one line of text, "x,y,width,height ...", so a path is a few readable lines in
    /// graph.toml. A point written as just "x,y" takes the default width and height.
    #[serde(default, with = "points_text")]
    pub points: Vec<PathPoint>,
}

mod points_text {
    use super::{DEFAULT_HEIGHT_M, DEFAULT_WIDTH_M, PathPoint};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(pts: &[PathPoint], s: S) -> Result<S::Ok, S::Error> {
        let text: Vec<String> = pts
            .iter()
            .map(|p| format!("{},{},{},{}", p.pos[0], p.pos[1], p.width_m, p.height_m))
            .collect();
        s.serialize_str(&text.join(" "))
    }

    /// Text as written, or a list of number lists (hand-written files).
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Points {
        Text(String),
        List(Vec<Vec<f32>>),
    }

    fn point(v: &[f32]) -> Option<PathPoint> {
        match *v {
            [x, y] => Some(PathPoint::new([x, y], DEFAULT_WIDTH_M, DEFAULT_HEIGHT_M)),
            [x, y, w] => Some(PathPoint::new([x, y], w, DEFAULT_HEIGHT_M)),
            [x, y, w, h] => Some(PathPoint::new([x, y], w, h)),
            _ => None,
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathPoint>, D::Error> {
        let bad = |what: &str| D::Error::custom(format!("path point `{what}`"));
        match Points::deserialize(d)? {
            Points::List(v) => v
                .iter()
                .map(|p| point(p).ok_or_else(|| bad(&format!("{p:?}"))))
                .collect(),
            Points::Text(t) => t
                .split_whitespace()
                .map(|tok| {
                    let nums: Result<Vec<f32>, _> = tok.split(',').map(str::parse).collect();
                    nums.ok().as_deref().and_then(point).ok_or_else(|| bad(tok))
                })
                .collect(),
        }
    }
}

impl Path {
    /// An empty path called `name`.
    pub fn named(name: &str) -> Self {
        Path {
            name: name.into(),
            points: vec![],
        }
    }

    /// The path with its numbers made safe: finite points, width and height in range, and a
    /// name that is not blank or overlong. Loading a hand-edited file can never make the
    /// rasteriser misbehave.
    pub fn sanitised(mut self) -> Path {
        let fin = |x: f32, d: f32| if x.is_finite() { x } else { d };
        self.points
            .retain(|p| p.pos[0].is_finite() && p.pos[1].is_finite());
        for p in &mut self.points {
            p.width_m = fin(p.width_m, DEFAULT_WIDTH_M).clamp(MIN_WIDTH_M, MAX_WIDTH_M);
            p.height_m = fin(p.height_m, 0.0).clamp(0.0, MAX_HEIGHT_M);
        }
        let name: String = self.name.trim().chars().take(MAX_NAME_CHARS).collect();
        self.name = if name.is_empty() {
            default_name()
        } else {
            name
        };
        self
    }

    /// The curve through the points, sampled a tenth of the narrower end's width apart (between
    /// [`CURVE_STEP_M`] and [`MAX_CURVE_STEP_M`]): empty for a path
    /// with no points, one sample for a single point (a dot).
    pub fn curve(&self) -> Vec<CurveSample> {
        // Points on top of one another add nothing to the line; their index is kept so the
        // samples can say which span they are on.
        let mut q: Vec<(usize, PathPoint)> = Vec::with_capacity(self.points.len());
        for (i, p) in self.points.iter().enumerate() {
            match q.last() {
                Some((_, l)) if dist(l.pos, p.pos) < 1e-3 => {}
                _ => q.push((i, *p)),
            }
        }
        let mut out: Vec<CurveSample> = Vec::new();
        match q.len() {
            0 => return out,
            1 => {
                let (i, p) = q[0];
                out.push(CurveSample {
                    pos: p.pos,
                    tangent: [1.0, 0.0],
                    s_m: 0.0,
                    width_m: p.width_m,
                    height_m: p.height_m,
                    knot: i as f32,
                });
                return out;
            }
            _ => {}
        }
        let n = q.len();
        for i in 0..n - 1 {
            let (k1, a) = q[i];
            let (k2, b) = q[i + 1];
            let (p1, p2) = (a.pos, b.pos);
            // Beyond the ends, the curve carries straight on: a phantom point mirrored.
            let p0 = if i > 0 {
                q[i - 1].1.pos
            } else {
                [2.0 * p1[0] - p2[0], 2.0 * p1[1] - p2[1]]
            };
            let p3 = if i + 2 < n {
                q[i + 2].1.pos
            } else {
                [2.0 * p2[0] - p1[0], 2.0 * p2[1] - p1[1]]
            };
            let spacing = (0.1 * a.width_m.min(b.width_m)).clamp(CURVE_STEP_M, MAX_CURVE_STEP_M);
            let steps = ((dist(p1, p2) / spacing).ceil() as usize).clamp(1, MAX_SPAN_SAMPLES);
            let last = i == n - 2;
            for j in 0..steps + usize::from(last) {
                let u = j as f32 / steps as f32;
                let e = smooth(u);
                out.push(CurveSample {
                    pos: catmull_rom(p0, p1, p2, p3, u),
                    tangent: [0.0, 0.0],
                    s_m: 0.0,
                    width_m: a.width_m + (b.width_m - a.width_m) * e,
                    height_m: a.height_m + (b.height_m - a.height_m) * e,
                    knot: k1 as f32 + (k2 - k1) as f32 * u,
                });
            }
        }
        measure(&mut out);
        out
    }

    /// The curve with its line strayed sideways by up to about `wander.amount_m` (see
    /// [`Wander`]); exactly [`Path::curve`] when the amount is 0.
    pub fn wandered(&self, wander: Wander) -> Vec<CurveSample> {
        let c = self.curve();
        let Some(wave) = wander_wavelength(&c, wander.amount_m) else {
            return c;
        };
        let a = wander.amount_m;
        let total = c[c.len() - 1].s_m;
        // Fine enough to draw the bends smoothly, never finer than the drawn curve (whose
        // spacing is a tenth of the path's width, and the wavelength at least eight of those),
        // and never so fine that one path has more than WANDER_MAX_SAMPLES samples.
        let step = (wave / 32.0)
            .max(WANDER_MIN_STEP_M)
            .max(drawn_spacing(&c))
            .max(total / WANDER_MAX_SAMPLES as f32);
        let ends = (0.125 * wave).min(0.5 * total);
        let room = room(&c, a);
        let mut out = Vec::with_capacity(c.len() + (total / step) as usize + 1);
        for (i, w) in c.windows(2).enumerate() {
            let (p, q) = (&w[0], &w[1]);
            let n = (((q.s_m - p.s_m) / step).ceil() as usize).max(1);
            let last = i == c.len() - 2;
            for j in 0..n + usize::from(last) {
                let (b, r) = match j {
                    0 => (*p, room[i]),
                    j if j == n => (*q, room[i + 1]),
                    _ => {
                        let t = j as f32 / n as f32;
                        let l = |x: f32, y: f32| x + (y - x) * t;
                        let (u, v) = (room[i], room[i + 1]);
                        (p.lerp(q, t), [l(u[0], v[0]), l(u[1], v[1])])
                    }
                };
                let s = b.s_m;
                let pin =
                    smooth((s / ends).min(1.0)) * smooth(((total - s) / ends).clamp(0.0, 1.0));
                let off = keep_within(a * pin * meander(s / wave, wander.seed), r);
                out.push(CurveSample {
                    pos: [b.pos[0] - b.tangent[1] * off, b.pos[1] + b.tangent[0] * off],
                    ..b
                });
            }
        }
        measure(&mut out);
        out
    }

    /// The length of one full meander when this path wanders by `wander`, metres; `None` when it
    /// does not wander (no amount, or fewer than two distinct points).
    pub fn wander_wavelength(&self, wander: Wander) -> Option<f32> {
        wander_wavelength(&self.curve(), wander.amount_m)
    }

    fn hash_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.name.as_bytes());
        out.push(0);
        self.geometry_bytes(out);
    }

    /// The bytes of what the path makes: its points, not its name.
    fn geometry_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.points.len() as u32).to_le_bytes());
        for p in &self.points {
            for v in [p.pos[0], p.pos[1], p.width_m, p.height_m] {
                out.extend_from_slice(&v.to_bits().to_le_bytes());
            }
        }
    }
}

/// One sample of a path's curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurveSample {
    /// World x, y, metres.
    pub pos: [f32; 2],
    /// Unit direction of travel along the path.
    pub tangent: [f32; 2],
    /// Distance along the path from its first point, metres.
    pub s_m: f32,
    pub width_m: f32,
    pub height_m: f32,
    /// Where the sample is between the control points: the index of the point the span starts
    /// at plus how far along the span it is (0..1).
    pub knot: f32,
}

impl CurveSample {
    /// The sample `t` (0..1) of the way from this one to `b`: position, tangent, distance along
    /// the path, width and height all interpolated, the tangent kept a unit vector.
    pub fn lerp(&self, b: &CurveSample, t: f32) -> CurveSample {
        let l = |x: f32, y: f32| x + (y - x) * t;
        let a = self;
        let tx = l(a.tangent[0], b.tangent[0]);
        let ty = l(a.tangent[1], b.tangent[1]);
        let tl = (tx * tx + ty * ty).sqrt();
        CurveSample {
            pos: [l(a.pos[0], b.pos[0]), l(a.pos[1], b.pos[1])],
            tangent: if tl > 0.0 {
                [tx / tl, ty / tl]
            } else {
                a.tangent
            },
            s_m: l(a.s_m, b.s_m),
            width_m: l(a.width_m, b.width_m),
            height_m: l(a.height_m, b.height_m),
            knot: l(a.knot, b.knot),
        }
    }
}

/// How far a path's line may stray sideways from where it was drawn: about `amount_m` metres
/// at the farthest bends, as a meander whose bends swing from side to side, each its own length
/// and swing, and whose length grows with the amount, so it looks like a meander at any setting.
/// The ends stay where they were drawn. The bends are a function of distance along the line in
/// metres and `seed` only, so the line is the same at every resolution, tile and thread count.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wander {
    pub amount_m: f32,
    pub seed: u32,
}

/// A full meander (a bend to each side) is on average this many times the amount long, so on a
/// straight drawn line it runs at most about 45° off it...
pub const WANDER_WAVELENGTH_PER_M: f32 = 10.0;
/// ...and never shorter than this, metres, so a small wander is a gentle drift, not a ripple...
pub const WANDER_MIN_WAVELENGTH_M: f32 = 200.0;
/// ...nor than this many of the drawn curve's sample spacings (a tenth of the path's width), so
/// a wide path meanders on the scale of its width and is never sampled finer than drawn.
const WANDER_MIN_WAVELENGTH_SAMPLES: f32 = 8.0;
/// To either side the line strays at most this share of the way to the drawn line's medial axis
/// on that side (see [`room`]), so it never loops round a tight bend or crosses another stretch.
const WANDER_ROOM_SHARE: f32 = 0.9;
/// A wandered line is sampled a thirty-second of a meander apart, but never closer than this,
/// metres.
const WANDER_MIN_STEP_M: f32 = 10.0;
/// Most samples one wandered path gets.
const WANDER_MAX_SAMPLES: usize = 100_000;
/// How much the bends' lengths vary: the meander runs up to this much faster or slower than
/// its average.
const WANDER_PACE: f32 = 0.45;
/// How much the bends' swings vary: from this share of the amount up to all of it.
const WANDER_LEAST_SWING: f32 = 0.55;

/// Where the line is, sideways, `x` average meanders along, for `seed`: -1..1. A sine whose
/// pace and swing are each changed smoothly by noise, so the bends always alternate (as a
/// river's do) but no two are the same length or size.
fn meander(x: f32, seed: u32) -> f32 {
    // The pace noise's cells are a meander and a half long and its slope is at most about 1.5 a
    // cell, so the phase moves on at no less than 1 - PACE of its average pace: it never stops
    // or runs back.
    let phase = x + WANDER_PACE * smooth_noise(x / 1.5, seed);
    let swing = WANDER_LEAST_SWING
        + (1.0 - WANDER_LEAST_SWING)
            * 0.5
            * (1.0 + smooth_noise(x / 1.3 + 0.41, crate::hash::hash_u32(seed ^ 0x5357_4e47)));
    swing.clamp(0.0, 1.0) * (std::f32::consts::TAU * phase).sin()
}

/// Smooth noise of `x` (in cells) for `seed`, about -1..1: random values at whole cells joined
/// by a Catmull-Rom spline, so it never stalls at a cell the way eased noise does.
fn smooth_noise(x: f32, seed: u32) -> f32 {
    let i = x.floor();
    let f = x - i;
    let i = i as i32;
    let v = |k: i32| {
        let h = crate::hash::hash_u32(
            (i.wrapping_add(k) as u32).wrapping_mul(0x9e37_79b1) ^ seed.wrapping_mul(0xc2b2_ae3d),
        );
        (h >> 8) as f32 / 8_388_608.0 - 1.0
    };
    let (p0, p1, p2, p3) = (v(-1), v(0), v(1), v(2));
    p1 + 0.5
        * f
        * (p2 - p0 + f * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + f * (3.0 * (p1 - p2) + p3 - p0)))
}

/// The full meander's length for a curve wandering by `amount_m`, or `None` when it does not.
fn wander_wavelength(c: &[CurveSample], amount_m: f32) -> Option<f32> {
    if amount_m.is_nan() || amount_m <= 0.0 || c.len() < 2 {
        return None;
    }
    Some(
        (WANDER_WAVELENGTH_PER_M * amount_m)
            .max(WANDER_MIN_WAVELENGTH_M)
            .max(WANDER_MIN_WAVELENGTH_SAMPLES * drawn_spacing(c)),
    )
}

/// The farthest apart two neighbouring samples of the drawn curve are, metres.
fn drawn_spacing(c: &[CurveSample]) -> f32 {
    c.windows(2)
        .map(|w| w[1].s_m - w[0].s_m)
        .fold(0.0, f32::max)
}

/// How far the line may stray to the left and to the right at each sample of the drawn curve
/// `c`, metres (infinite where nothing is in the way): a share of the radius of the largest
/// circle that touches the drawn line at the sample on that side and holds no other part of
/// it. That is the distance to the line's medial axis, so it is the bend's radius on the inside
/// of a bend and half the gap where another stretch of the path lies across from it. Moved
/// along their own sideways directions by less than this, no two samples can meet, so the line
/// never loops back or crosses itself. Only parts of the path near enough to hold back a wander
/// of `amount_m` are looked at, through a grid.
fn room(c: &[CurveSample], amount_m: f32) -> Vec<[f32; 2]> {
    let reach = 5.0 * amount_m;
    let cell = |p: [f32; 2]| ((p[0] / reach).floor() as i64, (p[1] / reach).floor() as i64);
    let mut grid: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
    for (i, s) in c.iter().enumerate() {
        grid.entry(cell(s.pos)).or_default().push(i);
    }
    let mut room = vec![[f32::INFINITY; 2]; c.len()];
    for (i, r) in room.iter_mut().enumerate() {
        let (p, t) = (c[i].pos, c[i].tangent);
        let (cx, cy) = cell(p);
        for gx in cx - 1..=cx + 1 {
            for gy in cy - 1..=cy + 1 {
                for &j in grid.get(&(gx, gy)).map_or(&[][..], Vec::as_slice) {
                    let d = [c[j].pos[0] - p[0], c[j].pos[1] - p[1]];
                    let d2 = d[0] * d[0] + d[1] * d[1];
                    // How far `j` lies to the left: the circle touching the line at `i` that
                    // passes through `j` has radius |d|² / (2 × that).
                    let left = t[0] * d[1] - t[1] * d[0];
                    if j == i || d2 >= reach * reach || left == 0.0 {
                        continue;
                    }
                    let side = usize::from(left < 0.0);
                    r[side] = r[side].min(WANDER_ROOM_SHARE * d2 / (2.0 * left.abs()));
                }
            }
        }
    }
    room
}

/// `off` (left positive) kept within `room` (left, right): unchanged up to half the room, then
/// eased towards all of it, never reaching it.
fn keep_within(off: f32, room: [f32; 2]) -> f32 {
    let r = if off > 0.0 { room[0] } else { room[1] };
    let x = off.abs();
    if x <= 0.5 * r {
        return off;
    }
    if r <= 0.0 {
        return 0.0;
    }
    let h = 0.5 * r;
    off.signum() * (h + h * ((x - h) / h).tanh())
}

/// Fill in each sample's distance along the path and its direction of travel, from its
/// neighbours.
fn measure(out: &mut [CurveSample]) {
    let m = out.len();
    for i in 1..m {
        out[i].s_m = out[i - 1].s_m + dist(out[i - 1].pos, out[i].pos);
    }
    for i in 0..m {
        let (a, b) = (out[i.saturating_sub(1)].pos, out[(i + 1).min(m - 1)].pos);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt();
        out[i].tangent = if len > 0.0 {
            [dx / len, dy / len]
        } else {
            [1.0, 0.0]
        };
    }
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// Smoothstep, so width and height ease in and out of each control point.
fn smooth(u: f32) -> f32 {
    u * u * (3.0 - 2.0 * u)
}

/// The centripetal Catmull–Rom curve from `p1` (u = 0) to `p2` (u = 1), by the Barry and
/// Goldman pyramid with knot spacing |Δp|^½.
fn catmull_rom(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], u: f32) -> [f32; 2] {
    let knot = |a: [f32; 2], b: [f32; 2]| dist(a, b).sqrt().max(1e-4);
    let t0 = 0.0;
    let t1 = t0 + knot(p0, p1);
    let t2 = t1 + knot(p1, p2);
    let t3 = t2 + knot(p2, p3);
    let t = t1 + (t2 - t1) * u;
    let mix = |a: [f32; 2], b: [f32; 2], ta: f32, tb: f32| {
        let w = (t - ta) / (tb - ta);
        [a[0] + (b[0] - a[0]) * w, a[1] + (b[1] - a[1]) * w]
    };
    let a1 = mix(p0, p1, t0, t1);
    let a2 = mix(p1, p2, t1, t2);
    let a3 = mix(p2, p3, t2, t3);
    let b1 = mix(a1, a2, t0, t2);
    let b2 = mix(a2, a3, t1, t3);
    mix(b1, b2, t1, t2)
}

/// The paths of one Path node. Shared, so cloning a graph (every cook request, every undo
/// entry) does not copy the points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PathList(pub Arc<Vec<Path>>);

impl PathList {
    pub fn new(paths: Vec<Path>) -> Self {
        PathList(Arc::new(paths))
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn iter(&self) -> std::slice::Iter<'_, Path> {
        self.0.iter()
    }
    /// Every path sanitised (see [`Path::sanitised`]). Empty paths are kept: a path is named
    /// before its first point is placed.
    pub fn sanitised(&self) -> PathList {
        PathList::new(self.0.iter().cloned().map(Path::sanitised).collect())
    }
    pub fn hash_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
        for p in self.0.iter() {
            p.hash_bytes(out);
        }
    }
    /// The bytes of what the paths make, for the cook's cache key: names are left out, so
    /// renaming a path recooks nothing.
    pub fn geometry_bytes(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
        for p in self.0.iter() {
            p.geometry_bytes(out);
        }
    }
    /// True when the two lists make the same terrain (they differ at most in names).
    pub fn same_geometry(&self, other: &PathList) -> bool {
        let (mut a, mut b) = (vec![], vec![]);
        self.geometry_bytes(&mut a);
        other.geometry_bytes(&mut b);
        a == b
    }
    /// Plain words for the assistant and the node panel, never coordinates:
    /// "2 paths (Main ridge: 5 points, Spur: 1 point)".
    pub fn summary(&self) -> String {
        let n = self.0.len();
        if n == 0 {
            return "no paths".into();
        }
        let parts: Vec<String> = self
            .0
            .iter()
            .map(|p| {
                let k = p.points.len();
                format!("{}: {k} point{}", p.name, if k == 1 { "" } else { "s" })
            })
            .collect();
        format!(
            "{n} path{} ({})",
            if n == 1 { "" } else { "s" },
            parts.join(", ")
        )
    }
    /// A name no path here has yet: "Path 1", "Path 2", ...
    pub fn fresh_name(&self) -> String {
        // n paths take at most n of the numbers 1..=n+1, so the last is free if none before is.
        let n = self.0.len() + 1;
        (1..n)
            .map(|i| format!("Path {i}"))
            .find(|name| !self.0.iter().any(|p| p.name == *name))
            .unwrap_or_else(|| format!("Path {n}"))
    }
}

/// On disk the list is a table, `{ path = [ ... ] }`, so a saved value can never be mistaken
/// for painted strokes (a bare list) when the untagged parameter value is read back.
impl Serialize for PathList {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Doc<'a> {
            path: &'a [Path],
        }
        Doc {
            path: self.0.as_slice(),
        }
        .serialize(s)
    }
}

/// One entry of a saved path list: a path, or something that cannot be read as one.
#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Path(Path),
    Unreadable(serde::de::IgnoredAny),
}

/// A saved list loads even when some paths in it cannot be read: those are dropped with a
/// warning, and the project opens with the rest.
impl<'de> Deserialize<'de> for PathList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Doc {
            #[serde(default)]
            path: Vec<Entry>,
        }
        let entries = Doc::deserialize(d)?.path;
        let total = entries.len();
        let paths: Vec<Path> = entries
            .into_iter()
            .filter_map(|e| match e {
                Entry::Path(p) => Some(p),
                Entry::Unreadable(_) => None,
            })
            .collect();
        if paths.len() < total {
            eprintln!(
                "warning: {} drawn path(s) could not be read and were left out",
                total - paths.len()
            );
        }
        Ok(PathList::new(paths))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str, pts: &[[f32; 2]]) -> Path {
        Path {
            name: name.into(),
            points: pts
                .iter()
                .map(|p| PathPoint::new(*p, 300.0, 200.0))
                .collect(),
        }
    }

    #[test]
    fn paths_round_trip_through_json_as_a_table() {
        let l = PathList::new(vec![
            path("Main ridge", &[[10.0, 20.0], [300.5, 40.25]]),
            Path::named("Empty"),
        ]);
        let s = serde_json::to_string(&l).unwrap();
        assert!(s.starts_with(r#"{"path":["#), "{s}");
        assert!(
            s.contains(r#""points":"10,20,300,200 300.5,40.25,300,200""#),
            "{s}"
        );
        let back: PathList = serde_json::from_str(&s).unwrap();
        assert_eq!(back, l);
        // Points written by hand as lists, some without width or height, load too.
        let hand = r#"{"path":[{"name":"A","points":[[1,2],[3,4,50],[5,6,70,80]]}]}"#;
        let back: PathList = serde_json::from_str(hand).unwrap();
        let p = &back.0[0].points;
        assert_eq!(
            p[0],
            PathPoint::new([1.0, 2.0], DEFAULT_WIDTH_M, DEFAULT_HEIGHT_M)
        );
        assert_eq!(p[1], PathPoint::new([3.0, 4.0], 50.0, DEFAULT_HEIGHT_M));
        assert_eq!(p[2], PathPoint::new([5.0, 6.0], 70.0, 80.0));
    }

    #[test]
    fn an_unreadable_path_is_dropped_and_missing_fields_take_defaults() {
        let text = r#"{"path":[
            {"points":"1,2 3,4"},
            {"name":"Bad","points":"1;2"},
            {"name":"Too many","points":"1,2,3,4,5"},
            "not a path",
            {"name":"Fine","points":"5,6,100,50"}
        ]}"#;
        let l: PathList = serde_json::from_str(text).unwrap();
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(l.0[0].name, "Path");
        assert_eq!(l.0[0].points[1].width_m, DEFAULT_WIDTH_M);
        assert_eq!(l.0[1].name, "Fine");
        // A table with no paths in it, or none at all, is an empty list.
        assert!(serde_json::from_str::<PathList>("{}").unwrap().is_empty());
    }

    #[test]
    fn sanitising_fixes_bad_numbers_and_names_but_keeps_empty_paths() {
        let mut p = path("   ", &[[0.0, 0.0], [10.0, 0.0]]);
        p.points[0].width_m = f32::NAN;
        p.points[1].height_m = -50.0;
        p.points
            .push(PathPoint::new([f32::INFINITY, 0.0], 1.0, 1.0));
        let l = PathList::new(vec![p, Path::named(&"x".repeat(100))]).sanitised();
        assert_eq!(l.len(), 2);
        let a = &l.0[0];
        assert_eq!(a.name, "Path");
        assert_eq!(a.points.len(), 2);
        assert_eq!(a.points[0].width_m, DEFAULT_WIDTH_M);
        assert_eq!(a.points[1].height_m, 0.0);
        assert_eq!(l.0[1].name.chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn the_curve_passes_through_every_point_and_is_dense_and_smooth() {
        let p = path(
            "S",
            &[[0.0, 0.0], [1000.0, 800.0], [2000.0, -800.0], [3000.0, 0.0]],
        );
        let c = p.curve();
        for (i, q) in p.points.iter().enumerate() {
            let hit = c
                .iter()
                .find(|s| (s.knot - i as f32).abs() < 1e-6)
                .expect("a sample at every control point");
            assert!(dist(hit.pos, q.pos) < 1e-2, "{:?} vs {:?}", hit.pos, q.pos);
        }
        for w in c.windows(2) {
            let d = dist(w[0].pos, w[1].pos);
            // A tenth of the 300 m width, give or take the curve's bulge.
            assert!(d <= 30.0 * 1.6, "samples {d} m apart");
            assert!(w[1].s_m > w[0].s_m);
            // The direction turns gradually: no corners at the control points.
            let dot = w[0].tangent[0] * w[1].tangent[0] + w[0].tangent[1] * w[1].tangent[1];
            assert!(dot > 0.95, "turns sharply: {dot}");
        }
        let len = c.last().unwrap().s_m;
        assert!(len > 3000.0 && len < 6000.0, "{len}");
        // A single point is a dot; none is nothing; a repeated point is ignored.
        assert_eq!(path("dot", &[[5.0, 5.0]]).curve().len(), 1);
        assert!(Path::named("none").curve().is_empty());
        let twice = path("twice", &[[0.0, 0.0], [0.0, 0.0], [100.0, 0.0]]).curve();
        assert!(twice.iter().all(|s| s.pos[1].abs() < 1e-3));
    }

    #[test]
    fn width_and_height_ease_between_points() {
        let mut p = path("w", &[[0.0, 0.0], [1000.0, 0.0]]);
        p.points[1].width_m = 900.0;
        p.points[1].height_m = 800.0;
        let c = p.curve();
        assert_eq!(c[0].width_m, 300.0);
        assert_eq!(c.last().unwrap().width_m, 900.0);
        let mid = c.iter().find(|s| (s.knot - 0.5).abs() < 1e-6).unwrap();
        assert!((mid.width_m - 600.0).abs() < 1e-3);
        assert!((mid.height_m - 500.0).abs() < 1e-3);
        assert!(c.windows(2).all(|w| w[1].width_m >= w[0].width_m));
    }

    #[test]
    fn wide_paths_are_sampled_more_sparsely_and_names_are_not_geometry() {
        let narrow = path("n", &[[0.0, 0.0], [3000.0, 0.0]]).curve();
        let mut wide = path("w", &[[0.0, 0.0], [3000.0, 0.0]]);
        for p in &mut wide.points {
            p.width_m = 5000.0;
        }
        let wide = wide.curve();
        assert_eq!(narrow.len(), 101, "30 m apart");
        assert_eq!(wide.len(), 13, "250 m apart at most");
        // A span from narrow to wide is sampled for its narrow end: 20 m apart, the closest,
        // for a 100 m end, though the other end is 5000 m wide.
        let mut taper = path("t", &[[0.0, 0.0], [3000.0, 0.0]]);
        taper.points[0].width_m = 100.0;
        taper.points[1].width_m = 5000.0;
        let taper = taper.curve();
        assert_eq!(taper.len(), 151, "20 m apart");
        assert!(
            taper
                .windows(2)
                .all(|w| dist(w[0].pos, w[1].pos) <= CURVE_STEP_M + 1e-3)
        );
        let a = PathList::new(vec![path("A", &[[1.0, 2.0]])]);
        let b = PathList::new(vec![path("B", &[[1.0, 2.0]])]);
        let c = PathList::new(vec![path("A", &[[1.0, 3.0]])]);
        assert!(a.same_geometry(&b) && !a.same_geometry(&c));
        assert_ne!(a, b);
    }

    #[test]
    fn summary_names_paths_and_counts_points_without_coordinates() {
        let l = PathList::new(vec![
            path("Main ridge", &[[1234.5, 1.0], [2.0, 3.0]]),
            path("Spur", &[[1.0, 1.0]]),
        ]);
        assert_eq!(l.summary(), "2 paths (Main ridge: 2 points, Spur: 1 point)");
        assert!(!l.summary().contains("1234"));
        assert_eq!(PathList::default().summary(), "no paths");
        assert_eq!(l.fresh_name(), "Path 1");
        let l = PathList::new(vec![Path::named("Path 1")]);
        assert_eq!(l.fresh_name(), "Path 2");
        let l = PathList::new(vec![Path::named("Path 2"), Path::named("Path 1")]);
        assert_eq!(l.fresh_name(), "Path 3");
        let l = PathList::new(vec![Path::named("Path 2"), Path::named("x")]);
        assert_eq!(l.fresh_name(), "Path 1");
    }
}
