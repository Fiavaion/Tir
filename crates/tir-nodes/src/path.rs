//! Path: lines drawn on the terrain, rasterised to a height profile, a mask and a direction
//! (ADVANCED-PLAN phase 5).
//!
//! Each path's curve ([`tir_core::Path::curve`]) is cut into short straight pieces. A pixel
//! takes, over every piece within reach, the largest mask and the largest profile that piece
//! gives it at its distance, with the width and height interpolated along the piece. Taking
//! the largest (not the nearest piece's value) keeps both outputs continuous where two pieces
//! or two paths meet, so a bend or a crossing never leaves a step.
//!
//! Noise keeps the result from looking ruled, as the river banks taught: the sample point is
//! warped before its distance is measured (so edges wander), the width swells and narrows, and
//! the profile's height varies along and across the path. All three are smooth noise of world
//! position and the node's seed, so they blend without bands or steps.
//!
//! **Direction** (pin 2) is the way the paths run: the tangent of every piece in reach,
//! weighted by its length and by how near it is (full across the path's width, fading to
//! nothing over the edge plus Direction reach). The tangents are added as axes, not arrows
//! (each as its doubled angle, the structure-tensor trick), so a path drawn east to west steers
//! the same as one drawn west to east, and where paths cross at right angles the preference
//! cancels to none. Strength is the strongest weight in reach times how much the tangents
//! agree, so it is 1 along a single path and falls smoothly away from it and where paths
//! disagree. None of the consumers (noise, Warp, Mountain) needs the direction of travel, so
//! Direction is sign-free.
//!
//! **Wander** strays each line sideways from where it was drawn, as smooth irregular bends
//! ([`tir_core::Path::wandered`]); the height, the mask, the direction and the splines sent to
//! Unreal all come from that one wandered line ([`Style::curve`]). At 0 the line is exactly as
//! drawn.
//!
//! Every pixel is sampled at its centre's world position with fixed arithmetic, so a 505²
//! preview and an 8129² build agree where they overlap and every run gives the same bytes.

use crate::noise::Fractal;
use crate::paint::PAINT_COLOURS;
use crate::shapes::node;
use crate::util::*;
use rayon::prelude::*;
use std::sync::Arc;
use tir_core::{
    CancelToken, CookCtx, CookError, CurveSample, DataKind, DirectionField, Extent, Field,
    NodeImpl, NodeSchema, PATHS_PARAM, ParamSchema, ParamValue, Params, Path, PinSchema, Registry,
    Unit, Value, Wander,
};

pub const PATH: &str = "path";

/// Default Direction reach (`falloff_m`), metres beyond the edge (owner decision 31 Oct 2026).
pub const DEFAULT_REACH_M: f32 = 1500.0;

/// The colours a Path can show its mask and lines in while its paths are edited (sRGB):
/// cyan first, then the Paint Mask layer colours.
pub const PATH_COLOURS: [(&str, [u8; 3]); 7] = [
    ("Cyan", [64, 217, 255]),
    PAINT_COLOURS[0],
    PAINT_COLOURS[1],
    PAINT_COLOURS[2],
    PAINT_COLOURS[3],
    PAINT_COLOURS[4],
    PAINT_COLOURS[5],
];

/// The colour a Path shows in the viewport, from its `colour` parameter (0..1).
pub fn path_colour(params: &Params) -> [f32; 3] {
    let name = params.get("colour").map(ParamValue::as_str).unwrap_or("");
    PATH_COLOURS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(PATH_COLOURS[0].1, |(_, c)| *c)
        .map(|v| v as f32 / 255.0)
}

pub fn register(r: &mut Registry) {
    r.register(PathNode);
}

/// The shape across a path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    /// Highest along the line, falling away to either side.
    #[default]
    Ridge,
    /// Lowest along the line, with a rounded floor.
    Valley,
    /// Flat on top across the path's width, with sloping shoulders.
    Plateau,
    /// Flat-bottomed and cut in across the path's width.
    Channel,
}

impl Profile {
    pub const ALL: [Profile; 4] = [
        Profile::Ridge,
        Profile::Valley,
        Profile::Plateau,
        Profile::Channel,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Profile::Ridge => "Ridge",
            Profile::Valley => "Valley",
            Profile::Plateau => "Plateau",
            Profile::Channel => "Channel",
        }
    }

    /// The profile named `s` (any case); an unknown name (from a newer Tír) is the default.
    pub fn from_label(s: &str) -> Profile {
        Profile::ALL
            .into_iter()
            .find(|p| p.label().eq_ignore_ascii_case(s))
            .unwrap_or_default()
    }

    /// Raised (+1) or cut in (−1).
    fn sign(self) -> f32 {
        match self {
            Profile::Ridge | Profile::Plateau => 1.0,
            Profile::Valley | Profile::Channel => -1.0,
        }
    }

    /// 0..1 at distance `d` from the line, for half-width `hw` and edge `e` (both > 0).
    #[inline]
    fn shape(self, d: f32, hw: f32, e: f32) -> f32 {
        let reach = hw + e;
        if d >= reach {
            return 0.0;
        }
        match self {
            Profile::Ridge => {
                // A crest that comes to a point and feet that meet the ground level.
                let u = d / reach;
                (1.0 - u) * (1.0 - u) * (1.0 + u)
            }
            Profile::Valley => {
                let u = d / reach;
                let v = 1.0 - u * u;
                v * v
            }
            Profile::Plateau | Profile::Channel => edge_fade(d, hw, e),
        }
    }
}

/// The mask across a path: solid across its width, fading smoothly over the edge.
#[inline]
fn edge_fade(d: f32, hw: f32, e: f32) -> f32 {
    1.0 - smoothstep(hw, hw + e, d)
}

/// The edge never fades over less than this share of the half-width (or a metre), so a path
/// never ends in a hard band.
const MIN_EDGE_SHARE: f32 = 0.15;
/// How far the sample point is warped, as a share of the roughness size, at full roughness.
const WARP_SHARE: f32 = 1.0;
/// How much the width swells and narrows at full roughness.
const WIDTH_VARIATION: f32 = 0.8;
/// How much the profile's height varies at full roughness.
const RELIEF_VARIATION: f32 = 0.6;

/// Everything about a Path node except its paths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub profile: Profile,
    /// Metres beyond the width over which the mask and the profile fade out.
    pub edge_m: f32,
    /// 0..1: how much noise breaks up the edges and the profile.
    pub roughness: f32,
    /// Size of the wiggles and bumps, metres.
    pub roughness_size_m: f32,
    pub seed: u32,
    /// How far beyond the edge the Direction still holds, metres.
    pub falloff_m: f32,
    /// How far the line may stray sideways from where it was drawn, metres.
    pub wander_m: f32,
}

impl Style {
    pub fn from_params(p: &Params) -> Style {
        Style {
            profile: Profile::from_label(p_str(p, "profile")),
            edge_m: p_f32(p, "edge_m").max(0.0),
            roughness: p_f32(p, "roughness").clamp(0.0, 1.0),
            roughness_size_m: p_f32(p, "roughness_size_m").max(1.0),
            seed: p_seed_or(p, "seed", 1),
            falloff_m: p_f32(p, "falloff_m").max(0.0),
            wander_m: p_f32(p, "wander_m").max(0.0),
        }
    }

    /// The line `path` makes with this style: its curve, wandered by Wander. Everything a Path
    /// makes (height, mask, direction, the splines sent to Unreal) is built from this.
    pub fn curve(&self, path: &Path) -> Vec<CurveSample> {
        path.wandered(self.wander())
    }

    /// How this style's paths wander.
    pub fn wander(&self) -> Wander {
        Wander {
            amount_m: self.wander_m,
            // Its own stream of the node's Seed, apart from the roughness.
            seed: tir_core::hash::hash_u32(self.seed ^ 0x5741_4e44),
        }
    }

    /// The edge actually used for half-width `hw`.
    #[inline]
    fn edge(&self, hw: f32) -> f32 {
        self.edge_m.max(MIN_EDGE_SHARE * hw).max(1.0)
    }

    /// The farthest the warp can move a point, metres.
    fn warp_reach(&self) -> f32 {
        WARP_SHARE * self.roughness * self.roughness_size_m * std::f32::consts::SQRT_2
    }

    fn fractal(&self, octaves: u32, stream: u32) -> Fractal {
        Fractal {
            octaves,
            lacunarity: 2.0,
            gain: 0.5,
            seed: tir_core::hash::hash_u32(
                self.seed
                    .wrapping_mul(0x9e37_79b9)
                    .wrapping_add(stream.wrapping_mul(0x85eb_ca77))
                    ^ 0x5041_5448,
            ),
        }
    }
}

/// The noise at one world position: where the point is measured from, and how much the width
/// and the height are scaled there. Smooth functions of world position and the seed.
#[derive(Clone, Copy, Debug)]
pub struct Rough {
    pub at: [f32; 2],
    pub width: f32,
    pub relief: f32,
}

struct Noise {
    on: bool,
    freq: f32,
    warp: f32,
    width: f32,
    relief: f32,
    wx: Fractal,
    wy: Fractal,
    ww: Fractal,
    wr: Fractal,
}

impl Noise {
    fn new(s: &Style) -> Noise {
        Noise {
            on: s.roughness > 0.0,
            freq: 1.0 / s.roughness_size_m,
            warp: WARP_SHARE * s.roughness * s.roughness_size_m,
            width: WIDTH_VARIATION * s.roughness,
            relief: RELIEF_VARIATION * s.roughness,
            wx: s.fractal(3, 1),
            wy: s.fractal(3, 2),
            ww: s.fractal(2, 3),
            wr: s.fractal(4, 4),
        }
    }

    #[inline]
    fn at(&self, p: [f32; 2]) -> Rough {
        if !self.on {
            return Rough {
                at: p,
                width: 1.0,
                relief: 1.0,
            };
        }
        let (x, y) = (p[0] * self.freq, p[1] * self.freq);
        let at = [
            p[0] + self.warp * self.wx.fbm(x, y).clamp(-1.0, 1.0),
            p[1] + self.warp * self.wy.fbm(x + 17.31, y - 9.12).clamp(-1.0, 1.0),
        ];
        let (u, v) = (at[0] * self.freq, at[1] * self.freq);
        Rough {
            at,
            width: (1.0 + self.width * self.ww.fbm(u * 0.7, v * 0.7).clamp(-1.0, 1.0)).max(0.05),
            relief: (1.0 + self.relief * self.wr.fbm(u * 2.0, v * 2.0)).max(0.0),
        }
    }
}

/// One straight piece of a path's curve, from sample `a` to sample `b`.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    pub a: CurveSample,
    pub b: CurveSample,
}

impl Piece {
    /// The closest point of the piece to `p`: its distance, and how far along (0..1).
    #[inline]
    pub fn closest(&self, p: [f32; 2]) -> (f32, f32) {
        let (a, b) = (self.a.pos, self.b.pos);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (cx, cy) = (a[0] + t * dx, a[1] + t * dy);
        (
            ((p[0] - cx) * (p[0] - cx) + (p[1] - cy) * (p[1] - cy)).sqrt(),
            t,
        )
    }
}

/// Every path cut into pieces, each with the world box (min x, min y, max x, max y) outside
/// which it cannot reach any pixel.
pub struct Pieces {
    pub pieces: Vec<Piece>,
    pub bounds: Vec<[f32; 4]>,
}

impl Pieces {
    /// Every piece with no bounds at all: each pixel looks at every piece. Slow; the
    /// rasteriser's culling is tested against it.
    #[cfg(test)]
    fn unbounded(paths: &[Path], style: &Style) -> Pieces {
        let mut p = Pieces::new(paths, style);
        p.bounds.fill([
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::INFINITY,
        ]);
        p
    }

    pub fn new(paths: &[Path], style: &Style) -> Pieces {
        let mut pieces = Vec::new();
        for p in paths {
            let c = style.curve(p);
            match c.len() {
                0 => {}
                1 => pieces.push(Piece { a: c[0], b: c[0] }),
                _ => pieces.extend(c.windows(2).map(|w| Piece { a: w[0], b: w[1] })),
            }
        }
        let grow = 1.0 + WIDTH_VARIATION * style.roughness;
        let warp = style.warp_reach();
        let bounds = pieces
            .iter()
            .map(|s| {
                let hw = 0.5 * s.a.width_m.max(s.b.width_m) * grow;
                let r = hw + style.edge(hw) + style.falloff_m + warp + 1.0;
                [
                    s.a.pos[0].min(s.b.pos[0]) - r,
                    s.a.pos[1].min(s.b.pos[1]) - r,
                    s.a.pos[0].max(s.b.pos[0]) + r,
                    s.a.pos[1].max(s.b.pos[1]) + r,
                ]
            })
            .collect();
        Pieces { pieces, bounds }
    }
}

node!(
    PathNode,
    NodeSchema::new(
        PATH,
        "Path",
        "Generate",
        "Lines you draw on the terrain that become a ridge, valley, plateau or channel, with a mask along them: select this node, then click points in the viewport."
    )
    .synonyms(&[
        "line",
        "spline",
        "curve",
        "road",
        "ridge line",
        "river line",
        "range",
        "track",
        "trail",
        "route",
        "draw",
        "polyline",
        "meander",
        "wiggle",
        "deviation",
        "wobble",
        "bends"
    ])
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("mask", DataKind::Mask))
    .output(PinSchema::new("direction", DataKind::Direction))
    .param(ParamSchema::paths(
        PATHS_PARAM,
        "Paths",
        "The lines you have drawn, kept as points in metres so they stay sharp at any size."
    ))
    .param(ParamSchema::enumeration(
        "profile",
        "Profile",
        "The shape across the path: a ridge, a valley, a flat-topped plateau or a flat-bottomed channel.",
        &Profile::ALL.map(Profile::label),
        0
    ).key())
    .param(ParamSchema::float(
        "edge_m",
        "Edge softness",
        "How far beyond the path's width its shape and its mask fade out.",
        Unit::Metres,
        0.0,
        3000.0,
        250.0
    ).key())
    .param(ParamSchema::float(
        "roughness",
        "Roughness",
        "How much noise breaks up the edges and the shape, so the path never looks ruled.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(
        ParamSchema::float(
            "roughness_size_m",
            "Roughness size",
            "How big the wiggles along the edges and the bumps along the shape are.",
            Unit::Metres,
            20.0,
            5000.0,
            400.0
        )
        .log()
    )
    .param(ParamSchema::float(
        "wander_m",
        "Wander",
        "How far the line may stray to either side of where you drew it, in natural bends; 0 keeps it exactly as drawn.",
        Unit::Metres,
        0.0,
        500.0,
        0.0
    ))
    .param(ParamSchema::seed("seed"))
    .param(ParamSchema::float(
        "falloff_m",
        "Direction reach",
        "How far beyond the path's edge its Direction output still steers the land; it fades out over this distance.",
        Unit::Metres,
        0.0,
        10000.0,
        DEFAULT_REACH_M
    ))
    .param(
        ParamSchema::enumeration(
            "colour",
            "Colour",
            "The colour these paths are drawn in while you edit them, and their swatch in the Outliner. Their mask shows in grey.",
            &PATH_COLOURS.map(|(n, _)| n),
            0
        )
        .display_only()
    ),
    |ctx, inputs, p| {
        let paths = p
            .get(PATHS_PARAM)
            .and_then(ParamValue::paths)
            .map_or(&[][..], |l| l.0.as_slice());
        let (h, m, d) = rasterise_cancellable(
            paths,
            &Style::from_params(p),
            ctx.w,
            ctx.h,
            ctx.extent,
            ctx.cancel,
        )?;
        Ok(vec![height(h), mask(m), Value::Direction(Arc::new(d))])
    }
);

/// What a Path makes: height, mask and direction.
pub type Raster = (Field, Field, DirectionField);

/// Rasterise `paths` over `extent` at `w` × `h`, as the node does.
pub fn rasterise(paths: &[Path], style: &Style, w: u32, h: u32, extent: Extent) -> Raster {
    rasterise_cancellable(paths, style, w, h, extent, &CancelToken::new())
        .expect("a fresh token is never cancelled")
}

/// [`rasterise`], giving up between rows once `cancel` is set.
pub fn rasterise_cancellable(
    paths: &[Path],
    style: &Style,
    w: u32,
    h: u32,
    extent: Extent,
    cancel: &CancelToken,
) -> Result<Raster, CookError> {
    let pieces = Pieces::new(paths, style);
    rasterise_pieces(&pieces, style, w, h, extent, cancel)
}

/// Rasterise `pieces`; each pixel looks only at the pieces whose bounds hold it.
fn rasterise_pieces(
    pieces: &Pieces,
    style: &Style,
    w: u32,
    h: u32,
    extent: Extent,
    cancel: &CancelToken,
) -> Result<Raster, CookError> {
    let mut relief = Field::new(w, h, extent);
    let mut mask = Field::new(w, h, extent);
    let mut dir = DirectionField::new(w, h, extent);
    if pieces.pieces.is_empty() || w == 0 || h == 0 {
        return Ok((relief, mask, dir));
    }
    let noise = Noise::new(style);
    let sign = style.profile.sign();
    let row_y = |y: u32| extent.world_at(0, y, w, h)[1];
    relief
        .data
        .par_chunks_mut(w as usize)
        .zip(mask.data.par_chunks_mut(w as usize))
        .zip(dir.data.par_chunks_mut(w as usize))
        .enumerate()
        .for_each(|(row, ((hl, ml), dl))| {
            if cancel.is_cancelled() {
                return;
            }
            let y = row as u32;
            let wy = row_y(y);
            let near: Vec<usize> = (0..pieces.pieces.len())
                .filter(|&i| {
                    let b = &pieces.bounds[i];
                    wy >= b[1] && wy <= b[3]
                })
                .collect();
            if near.is_empty() {
                return;
            }
            let (lo, hi) = near
                .iter()
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), &i| {
                    (l.min(pieces.bounds[i][0]), h.max(pieces.bounds[i][2]))
                });
            for x in 0..w {
                let p = extent.world_at(x, y, w, h);
                if p[0] < lo || p[0] > hi {
                    continue;
                }
                let mut rough: Option<Rough> = None;
                let (mut m, mut r) = (0.0f32, 0.0f32);
                let mut axes = Axes::default();
                for &i in &near {
                    let b = &pieces.bounds[i];
                    if p[0] < b[0] || p[0] > b[2] {
                        continue;
                    }
                    let n = *rough.get_or_insert_with(|| noise.at(p));
                    let s = &pieces.pieces[i];
                    let (d, t) = s.closest(n.at);
                    let hw = 0.5 * (s.a.width_m + (s.b.width_m - s.a.width_m) * t) * n.width;
                    let e = style.edge(hw);
                    let reach = e + style.falloff_m;
                    if d >= hw + reach {
                        continue;
                    }
                    axes.add(s, t, d, hw, edge_fade(d, hw, reach));
                    if d >= hw + e {
                        continue;
                    }
                    m = m.max(edge_fade(d, hw, e));
                    let ht = s.a.height_m + (s.b.height_m - s.a.height_m) * t;
                    r = r.max(ht * style.profile.shape(d, hw, e));
                }
                if let Some(n) = rough {
                    ml[x as usize] = m;
                    hl[x as usize] = sign * r * n.relief;
                    dl[x as usize] = axes.direction();
                }
            }
        });
    cancel.check()?;
    // -0.0 from a cut with nothing to cut reads as 0.
    for v in &mut relief.data {
        if *v == 0.0 {
            *v = 0.0;
        }
    }
    Ok((relief, mask, dir))
}

/// The tangents of the pieces in reach of one pixel, added as axes: each piece's doubled angle
/// (cos 2θ, sin 2θ), weighted by its length, by its nearness and by 1 / (1 + (2d / half-width)²)²,
/// so the axis is that of the stretch of path within about half a half-width of the closest point
/// and a bend farther along does not dilute it.
#[derive(Default)]
struct Axes {
    c: f32,
    s: f32,
    weight: f32,
    strongest: f32,
}

impl Axes {
    /// Piece `p`, whose closest point is `t` along it and `d` away, `hw` the half-width there,
    /// at nearness `near` (0..1).
    #[inline]
    fn add(&mut self, p: &Piece, t: f32, d: f32, hw: f32, near: f32) {
        let len = (p.b.pos[0] - p.a.pos[0]).hypot(p.b.pos[1] - p.a.pos[1]);
        // A dot (a one-point path) has no direction.
        if len <= 0.0 || near <= 0.0 {
            return;
        }
        let tx = p.a.tangent[0] + (p.b.tangent[0] - p.a.tangent[0]) * t;
        let ty = p.a.tangent[1] + (p.b.tangent[1] - p.a.tangent[1]) * t;
        let l2 = tx * tx + ty * ty;
        if l2 <= 0.0 {
            return;
        }
        let r = d / (0.5 * hw).max(10.0);
        let q = 1.0 + r * r;
        let k = near * len / (q * q);
        self.c += k * (tx * tx - ty * ty) / l2;
        self.s += k * 2.0 * tx * ty / l2;
        self.weight += k;
        self.strongest = self.strongest.max(near);
    }

    /// (axis x, axis y, strength), the axis with x >= 0.
    fn direction(&self) -> [f32; 3] {
        if self.weight <= 0.0 {
            return [1.0, 0.0, 0.0];
        }
        let agree = (self.c.hypot(self.s) / self.weight).min(1.0);
        let a = 0.5 * self.s.atan2(self.c);
        let [x, y] = tir_core::axis(a.cos(), a.sin());
        [x, y, (self.strongest * agree).clamp(0.0, 1.0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{PathList, PathPoint};

    /// A test style with an 800 m Direction reach (shorter than the 1500 m default, so the fade
    /// fits inside the 4096 m test maps with room to spare).
    fn style(profile: Profile, roughness: f32) -> Style {
        Style {
            profile,
            edge_m: 200.0,
            roughness,
            roughness_size_m: 400.0,
            seed: 1,
            falloff_m: 800.0,
            wander_m: 0.0,
        }
    }

    fn path(pts: &[[f32; 2]], width: f32, height: f32) -> Path {
        Path {
            name: "P".into(),
            points: pts
                .iter()
                .map(|p| PathPoint::new(*p, width, height))
                .collect(),
        }
    }

    /// An S across a 4096 m map, and a straight dab elsewhere.
    fn s_paths() -> Vec<Path> {
        let pts: Vec<[f32; 2]> = (0..7)
            .map(|i| {
                let t = i as f32 / 6.0;
                [
                    500.0 + 3000.0 * t,
                    2048.0 + 900.0 * (t * std::f32::consts::TAU).sin(),
                ]
            })
            .collect();
        let mut s = path(&pts, 500.0, 600.0);
        s.points[3].width_m = 900.0;
        s.points[5].height_m = 300.0;
        vec![s, path(&[[3600.0, 600.0]], 400.0, 300.0)]
    }

    fn bits(f: &Field) -> Vec<u32> {
        f.data.iter().map(|v| v.to_bits()).collect()
    }

    fn dbits(d: &DirectionField) -> Vec<u32> {
        d.data.iter().flatten().map(|v| v.to_bits()).collect()
    }

    /// `n` long wavy paths across a map `size` metres wide, each `width` wide.
    fn long_paths(n: usize, size: f32, width: f32) -> Vec<Path> {
        (0..n)
            .map(|k| {
                let pts: Vec<[f32; 2]> = (0..15)
                    .map(|i| {
                        let t = i as f32 / 14.0;
                        [
                            size * (0.05 + 0.9 * t),
                            size * (0.1 + 0.8 * k as f32 / n.max(1) as f32)
                                + size * 0.08 * (t * 9.0 + k as f32).sin(),
                        ]
                    })
                    .collect();
                path(&pts, width, 600.0)
            })
            .collect()
    }

    #[test]
    fn culling_never_clips_what_every_piece_would_give() {
        // Full roughness with the largest wiggles: the warp moves points up to 7 km, so a box
        // that left the warp out would clip the edges.
        let e = Extent::square(20000.0);
        // Tiny wiggles on a wide path: the warp is small, so a box that left out the width's
        // swell (`grow`) would clip the edges.
        for (rough, size, width, edge, falloff) in [
            (1.0, 5000.0, 50.0, 0.0, 0.0),
            (1.0, 5000.0, 3000.0, 0.0, 0.0),
            (1.0, 20.0, 50.0, 0.0, 0.0),
            (1.0, 20.0, 3000.0, 0.0, 0.0),
            (0.7, 1500.0, 800.0, 3000.0, 0.0),
            (0.5, 400.0, 800.0, 200.0, 2500.0),
        ] {
            let st = Style {
                profile: Profile::Ridge,
                edge_m: edge,
                roughness: rough,
                roughness_size_m: size,
                seed: 7,
                falloff_m: falloff,
                wander_m: 0.0,
            };
            let paths = long_paths(3, 20000.0, width);
            let cancel = CancelToken::new();
            let (h1, m1, d1) = rasterise(&paths, &st, 129, 129, e);
            let (h2, m2, d2) =
                rasterise_pieces(&Pieces::unbounded(&paths, &st), &st, 129, 129, e, &cancel)
                    .unwrap();
            assert_eq!(bits(&h1), bits(&h2), "height, {st:?}");
            assert_eq!(bits(&m1), bits(&m2), "mask, {st:?}");
            assert_eq!(dbits(&d1), dbits(&d2), "direction, {st:?}");
            assert!(m1.data.iter().any(|v| *v > 0.0));
        }
    }

    /// Wide, rough paths at the 1009² preview. Run with
    /// `cargo test --release -p tir-nodes wide_paths_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn wide_paths_cost_at_1009() {
        let size = 16384.0;
        let e = Extent::square(size);
        for (n, width, rough, rsize) in [
            (1usize, 800.0, 0.5, 400.0),
            (5, 800.0, 0.5, 400.0),
            (5, 3000.0, 1.0, 2000.0),
            (5, 20000.0, 1.0, 5000.0),
        ] {
            let paths = long_paths(n, size, width);
            let samples: usize = paths.iter().map(|p| p.curve().len()).sum();
            let st = Style {
                profile: Profile::Ridge,
                edge_m: 250.0,
                roughness: rough,
                roughness_size_m: rsize,
                seed: 1,
                falloff_m: 800.0,
                wander_m: 0.0,
            };
            let _ = rasterise(&paths, &st, 1009, 1009, e);
            let t = std::time::Instant::now();
            let _ = rasterise(&paths, &st, 1009, 1009, e);
            eprintln!(
                "{n} paths, {samples} samples, {width} m wide, roughness {rough} at {rsize} m: {:.0} ms at 1009²",
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    #[test]
    fn the_same_paths_give_the_same_bytes_every_time() {
        let e = Extent::square(4096.0);
        let st = style(Profile::Ridge, 0.6);
        let (h, m, _) = rasterise(&s_paths(), &st, 300, 300, e);
        for _ in 0..3 {
            let (h2, m2, _) = rasterise(&s_paths(), &st, 300, 300, e);
            assert_eq!(bits(&h2), bits(&h));
            assert_eq!(bits(&m2), bits(&m));
        }
        assert!(m.data.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(m.data.contains(&1.0) && m.data.contains(&0.0));
        assert!(h.data.iter().all(|v| v.is_finite() && *v >= 0.0));
        // Another seed gives another pattern; no roughness, no seed matters.
        let other = Style { seed: 2, ..st };
        assert_ne!(
            bits(&rasterise(&s_paths(), &other, 300, 300, e).0),
            bits(&h)
        );
        let smooth = style(Profile::Ridge, 0.0);
        assert_eq!(
            bits(&rasterise(&s_paths(), &smooth, 300, 300, e).0),
            bits(&rasterise(&s_paths(), &Style { seed: 9, ..smooth }, 300, 300, e).0)
        );
    }

    /// Mean and worst difference of `lo` from `hi` sampled at `lo`'s pixel centres, over a
    /// range of `scale`.
    fn compare(lo: &Field, hi: &Field, scale: f32) -> (f32, f32) {
        let (mut sum, mut worst) = (0.0f32, 0.0f32);
        for y in 0..lo.h {
            for x in 0..lo.w {
                let p = lo.extent.world_at(x, y, lo.w, lo.h);
                let d = (lo.get(x, y) - hi.sample_world(p[0], p[1])).abs() / scale;
                sum += d;
                worst = worst.max(d);
            }
        }
        (sum / (lo.w * lo.h) as f32, worst)
    }

    #[test]
    fn a_505_preview_matches_a_2017_build_where_they_overlap() {
        let e = Extent::square(4096.0);
        for profile in Profile::ALL {
            let st = style(profile, 0.5);
            let (lh, lm, _) = rasterise(&s_paths(), &st, 505, 505, e);
            let (hh, hm, _) = rasterise(&s_paths(), &st, 2017, 2017, e);
            let (mean, worst) = compare(&lm, &hm, 1.0);
            assert!(
                mean < 0.002 && worst < 0.08,
                "{profile:?} mask {mean} {worst}"
            );
            let (mean, worst) = compare(&lh, &hh, 600.0);
            assert!(
                mean < 0.002 && worst < 0.08,
                "{profile:?} height {mean} {worst}"
            );
        }
        // Where two grids share a pixel centre (coarse x, fine 3x + 1) the numbers agree to
        // the rounding of the centre's position.
        let st = style(Profile::Ridge, 0.5);
        let (c, cm, _) = rasterise(&s_paths(), &st, 100, 100, e);
        let (f, fm, _) = rasterise(&s_paths(), &st, 300, 300, e);
        for y in 0..100 {
            for x in 0..100 {
                let dh = (c.get(x, y) - f.get(3 * x + 1, 3 * y + 1)).abs();
                let dm = (cm.get(x, y) - fm.get(3 * x + 1, 3 * y + 1)).abs();
                assert!(dh < 0.05 && dm < 1e-4, "({x}, {y}) differs by {dh} m, {dm}");
            }
        }
    }

    #[test]
    fn a_tile_of_the_world_matches_the_whole_where_they_overlap() {
        let st = style(Profile::Plateau, 0.7);
        let (whole, _, _) = rasterise(&s_paths(), &st, 512, 512, Extent::square(4096.0));
        let tile = Extent {
            origin_m: [1024.0, 1024.0],
            size_m: [2048.0, 2048.0],
        };
        let (part, _, _) = rasterise(&s_paths(), &st, 256, 256, tile);
        for y in 0..256 {
            for x in 0..256 {
                assert_eq!(part.get(x, y), whole.get(x + 128, y + 128), "({x}, {y})");
            }
        }
    }

    /// The profile across a straight east–west path at x = 2048, from y = 2048 north, without
    /// roughness: (distance from the line, height, mask).
    fn section(profile: Profile) -> Vec<(f32, f32, f32)> {
        let e = Extent::square(4096.0);
        let p = path(&[[500.0, 2048.0], [3600.0, 2048.0]], 1000.0, 400.0);
        let (h, m, _) = rasterise(&[p], &style(profile, 0.0), 512, 512, e);
        (256..512)
            .map(|y| {
                let w = e.world_at(256, y, 512, 512);
                (w[1] - 2048.0, h.get(256, y), m.get(256, y))
            })
            .collect()
    }

    #[test]
    fn each_profile_has_its_shape_across_the_path() {
        // Half-width 500 m, edge 200 m: nothing beyond 700 m.
        for profile in Profile::ALL {
            let s = section(profile);
            for (d, h, m) in &s {
                if *d >= 700.0 {
                    assert_eq!((*h, *m), (0.0, 0.0), "{profile:?} at {d}");
                }
                if *d <= 500.0 {
                    assert_eq!(*m, 1.0, "{profile:?} mask solid across the width at {d}");
                }
                assert!(h.abs() <= 400.0 + 1e-3);
            }
            // Smooth: no neighbouring pixels (8 m apart) differ by a step.
            for w in s.windows(2) {
                assert!((w[0].1 - w[1].1).abs() < 40.0, "{profile:?} step {w:?}");
                assert!((w[0].2 - w[1].2).abs() < 0.2, "{profile:?} mask step {w:?}");
            }
            let at = |d: f32| s.iter().find(|x| x.0 >= d).unwrap().1;
            match profile {
                Profile::Ridge => {
                    assert!(at(0.0) > 390.0, "crest {}", at(0.0));
                    assert!(at(0.0) > at(150.0) && at(150.0) > at(350.0) && at(350.0) > at(600.0));
                    // A crest, not a dome: it falls fastest near the line.
                    assert!(at(0.0) - at(100.0) > at(500.0) - at(600.0));
                }
                Profile::Valley => {
                    assert!(at(0.0) < -390.0);
                    assert!(at(0.0) < at(300.0) && at(300.0) < at(600.0) && at(600.0) < 0.0);
                    // A rounded floor: nearly level at the bottom.
                    assert!(at(50.0) - at(0.0) < 10.0);
                }
                Profile::Plateau => {
                    assert!(s.iter().filter(|x| x.0 <= 500.0).all(|x| x.1 == 400.0));
                    assert!(at(600.0) > 0.0 && at(600.0) < 400.0);
                }
                Profile::Channel => {
                    assert!(s.iter().filter(|x| x.0 <= 500.0).all(|x| x.1 == -400.0));
                    assert!(at(600.0) < 0.0 && at(600.0) > -400.0);
                }
            }
        }
    }

    /// Where the mask crosses one half on the north side of a straight east–west path, for
    /// each column the path covers, metres from the line.
    fn iso_line(roughness: f32) -> Vec<f32> {
        let e = Extent::square(4096.0);
        let p = path(&[[300.0, 2048.0], [3800.0, 2048.0]], 600.0, 400.0);
        let (_, m, _) = rasterise(&[p], &style(Profile::Ridge, roughness), 512, 512, e);
        (100..412)
            .map(|x| {
                let y = (256..512).find(|y| m.get(x, *y) < 0.5).unwrap();
                e.world_at(x, y, 512, 512)[1] - 2048.0
            })
            .collect()
    }

    #[test]
    fn roughness_breaks_up_a_straight_edge_without_hard_steps() {
        let ruled = iso_line(0.0);
        assert!(
            ruled.iter().all(|y| *y == ruled[0]),
            "no roughness: a straight edge"
        );
        let rough = iso_line(0.5);
        let mean = rough.iter().sum::<f32>() / rough.len() as f32;
        let spread = rough
            .iter()
            .map(|y| (y - mean).abs())
            .fold(0.0f32, f32::max);
        assert!(spread > 60.0, "the edge wanders: {spread} m");
        // No long straight run: no stretch of 800 m (100 columns) stays within one pixel.
        for w in rough.windows(100) {
            let (lo, hi) = w
                .iter()
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), y| {
                    (l.min(*y), h.max(*y))
                });
            assert!(hi - lo > 8.0, "a straight run: {lo}..{hi}");
        }
        // It wanders smoothly: next to each other, columns differ by a few pixels at most.
        for w in rough.windows(2) {
            assert!((w[0] - w[1]).abs() <= 40.0, "{w:?}");
        }
        // The profile varies along the crest too.
        let e = Extent::square(4096.0);
        let p = path(&[[300.0, 2048.0], [3800.0, 2048.0]], 600.0, 400.0);
        let (h, _, _) = rasterise(&[p], &style(Profile::Plateau, 0.5), 512, 512, e);
        let crest: Vec<f32> = (100..412).map(|x| h.get(x, 256)).collect();
        let (lo, hi) = crest
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), y| {
                (l.min(*y), h.max(*y))
            });
        assert!(
            hi - lo > 60.0,
            "a flat top that is not ruled flat: {lo}..{hi}"
        );
    }

    #[test]
    fn two_paths_and_a_bend_meet_without_a_step() {
        // A sharp V and a second path crossing it: the max of continuous shapes is continuous.
        let e = Extent::square(4096.0);
        let v = path(
            &[[600.0, 600.0], [2048.0, 3200.0], [3500.0, 600.0]],
            700.0,
            500.0,
        );
        let cross = path(&[[400.0, 2000.0], [3700.0, 2100.0]], 300.0, 800.0);
        let (h, m, _) = rasterise(&[v, cross], &style(Profile::Ridge, 0.0), 400, 400, e);
        let mpp = 4096.0 / 400.0;
        for y in 0..399 {
            for x in 0..399 {
                let dx = (h.get(x + 1, y) - h.get(x, y)).abs();
                let dy = (h.get(x, y + 1) - h.get(x, y)).abs();
                // The ridge's steepest side falls 800 m over 150 + 200 m.
                assert!(
                    dx.max(dy) < 800.0 / 350.0 * mpp * 2.5,
                    "({x}, {y}): {dx} {dy}"
                );
                let mx = (m.get(x + 1, y) - m.get(x, y)).abs();
                assert!(mx < 0.2, "mask ({x}, {y}): {mx}");
            }
        }
    }

    /// |cos| of the angle between an axis and a direction of travel.
    fn along(d: [f32; 3], t: [f32; 2]) -> f32 {
        (d[0] * t[0] + d[1] * t[1]).abs()
    }

    #[test]
    fn direction_follows_an_s_and_fades_away_from_it() {
        let e = Extent::square(4096.0);
        let st = style(Profile::Ridge, 0.0);
        let s = &s_paths()[0];
        let (_, _, d) = rasterise(std::slice::from_ref(s), &st, 512, 512, e);
        let curve = s.curve();
        let (mut checked, mut sure) = (0, 0.0f32);
        for c in curve.iter().filter(|c| c.s_m > 200.0) {
            if c.s_m > curve.last().unwrap().s_m - 200.0 {
                break;
            }
            // On the line the axis is the tangent and holds fully; the S bends as tightly as
            // 250 m in radius, half its width, and is a little less sure there.
            let on = d.at_world(c.pos[0], c.pos[1]);
            assert!(
                along(on, c.tangent) > 0.98,
                "at {:?}: {on:?} vs {:?}",
                c.pos,
                c.tangent
            );
            assert!(on[2] > 0.88, "strength on the line {on:?}");
            sure += on[2];
            // Nothing beyond the reach (half-width up to 450 m, edge 200 m, test reach 800 m).
            let n = [-c.tangent[1], c.tangent[0]];
            let at = |k: f32| d.at_world(c.pos[0] + n[0] * k, c.pos[1] + n[1] * k);
            for k in [-2000.0, 2000.0] {
                let q = [c.pos[0] + n[0] * k, c.pos[1] + n[1] * k];
                let gap = curve
                    .iter()
                    .map(|c| (c.pos[0] - q[0]).hypot(c.pos[1] - q[1]))
                    .fold(f32::INFINITY, f32::min);
                let inside = q.iter().all(|v| (0.0..4096.0).contains(v));
                if inside && gap > 450.0 + 200.0 + 800.0 + 20.0 {
                    assert_eq!(at(k)[2], 0.0, "{gap} m from the S");
                }
            }
            checked += 1;
        }
        assert!(checked > 50, "{checked}");
        assert!(sure / checked as f32 > 0.95, "{}", sure / checked as f32);
        // Within the reach the axis still follows the stretch of the S it is beside, where no
        // other stretch (more than 800 m along the S) comes within twice as near.
        let mut far = 0;
        for c in curve.iter().step_by(3).skip(4).take(curve.len() / 3 - 8) {
            let n = [-c.tangent[1], c.tangent[0]];
            for k in [-500.0, 500.0] {
                let q = [c.pos[0] + n[0] * k, c.pos[1] + n[1] * k];
                let other = curve
                    .iter()
                    .filter(|o| (o.s_m - c.s_m).abs() > 800.0)
                    .map(|o| (o.pos[0] - q[0]).hypot(o.pos[1] - q[1]))
                    .fold(f32::INFINITY, f32::min);
                let p = d.at_world(q[0], q[1]);
                if other > 1000.0 && p[2] > 0.3 {
                    assert!(along(p, c.tangent) > 0.95, "{p:?} vs {:?}", c.tangent);
                    far += 1;
                }
            }
        }
        assert!(far > 10, "{far}");
        // Everything is a unit axis with x ≥ 0 and a strength in 0..1.
        for v in &d.data {
            assert!(
                (v[0].hypot(v[1]) - 1.0).abs() < 1e-4 && v[0] >= 0.0,
                "{v:?}"
            );
            assert!((0.0..=1.0).contains(&v[2]));
        }
        // Across a straight path the strength is full over the width, then falls smoothly
        // and steadily to nothing over the edge plus the test reach (300 + 200 + 800 m).
        let line = path(&[[300.0, 2048.0], [3800.0, 2048.0]], 600.0, 300.0);
        let (_, _, d) = rasterise(&[line], &st, 512, 512, e);
        let across: Vec<(f32, f32)> = (256..512)
            .map(|y| (e.world_at(256, y, 512, 512)[1] - 2048.0, d.get(256, y)[2]))
            .collect();
        for (k, v) in &across {
            match *k {
                k if k <= 300.0 => assert_eq!(*v, 1.0, "{k}"),
                k if k >= 1300.0 => assert_eq!(*v, 0.0, "{k}"),
                k => assert!(*v > 0.0 && *v < 1.0, "{k}: {v}"),
            }
        }
        for w in across.windows(2) {
            assert!(w[1].1 <= w[0].1 && w[0].1 - w[1].1 < 0.03, "{w:?}");
        }
        // A dot has no direction.
        let dot = path(&[[2000.0, 2000.0]], 600.0, 300.0);
        let (_, m, d) = rasterise(&[dot], &st, 128, 128, e);
        assert!(m.data.iter().any(|v| *v > 0.0));
        assert!(d.data.iter().all(|v| v[2] == 0.0));
    }

    #[test]
    fn direction_is_an_axis_and_crossing_paths_cancel() {
        let e = Extent::square(4096.0);
        let st = style(Profile::Ridge, 0.4);
        // Drawn the other way round, a path steers the same.
        let s = s_paths()[0].clone();
        let mut back = s.clone();
        back.points.reverse();
        let (_, _, a) = rasterise(&[s], &st, 256, 256, e);
        let (_, _, b) = rasterise(&[back], &st, 256, 256, e);
        for (p, q) in a.data.iter().zip(&b.data) {
            assert!((p[2] - q[2]).abs() < 2e-3, "{p:?} vs {q:?}");
            if p[2] > 0.05 {
                assert!(along(*p, [q[0], q[1]]) > 0.999, "{p:?} vs {q:?}");
            }
        }
        // Two straight paths crossing at right angles: no preference where they cross, full
        // along each arm away from it.
        let ew = path(&[[500.0, 2048.0], [3600.0, 2048.0]], 400.0, 300.0);
        let ns = path(&[[2048.0, 500.0], [2048.0, 3600.0]], 400.0, 300.0);
        let (_, _, d) = rasterise(&[ew, ns], &style(Profile::Ridge, 0.0), 256, 256, e);
        assert!(
            d.at_world(2048.0, 2048.0)[2] < 0.1,
            "{:?}",
            d.at_world(2048.0, 2048.0)
        );
        let arm = d.at_world(900.0, 2048.0);
        assert!(arm[2] > 0.95 && along(arm, [1.0, 0.0]) > 0.999, "{arm:?}");
        let arm = d.at_world(2048.0, 3300.0);
        assert!(arm[2] > 0.95 && along(arm, [0.0, 1.0]) > 0.999, "{arm:?}");
        // Smooth on the way in: no neighbouring cells jump in strength.
        for y in 0..256 {
            for x in 0..255 {
                let (p, q) = (d.get(x, y), d.get(x + 1, y));
                assert!((p[2] - q[2]).abs() < 0.15, "({x}, {y}): {p:?} {q:?}");
            }
        }
    }

    #[test]
    fn direction_at_505_matches_2017_where_they_overlap() {
        let e = Extent::square(4096.0);
        let st = style(Profile::Ridge, 0.5);
        let (_, _, lo) = rasterise(&s_paths(), &st, 505, 505, e);
        let (_, _, hi) = rasterise(&s_paths(), &st, 2017, 2017, e);
        let (mut ds, mut da, mut n) = (0.0f32, 0.0f32, 0usize);
        for y in 0..505 {
            for x in 0..505 {
                let p = e.world_at(x, y, 505, 505);
                let (a, b) = (lo.get(x, y), hi.at_world(p[0], p[1]));
                ds += (a[2] - b[2]).abs();
                da += a[2].min(b[2]) * (1.0 - along(a, [b[0], b[1]]));
                n += 1;
            }
        }
        let (ds, da) = (ds / n as f32, da / n as f32);
        assert!(ds < 0.01 && da < 0.002, "strength {ds}, angle {da}");
        // Where the grids share a pixel centre the numbers agree to rounding.
        let (_, _, c) = rasterise(&s_paths(), &st, 100, 100, e);
        let (_, _, f) = rasterise(&s_paths(), &st, 300, 300, e);
        for y in 0..100 {
            for x in 0..100 {
                let (a, b) = (c.get(x, y), f.get(3 * x + 1, 3 * y + 1));
                assert!((a[2] - b[2]).abs() < 1e-3, "({x}, {y}): {a:?} {b:?}");
                if a[2] > 0.01 {
                    assert!(along(a, [b[0], b[1]]) > 0.9999, "({x}, {y}): {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn direction_reach_defaults_to_1500_m_beyond_the_edge() {
        let reg = crate::registry();
        let p = reg.schema(PATH).unwrap().default_params();
        assert_eq!(p["falloff_m"].as_f32(), 1500.0);
        let st = Style::from_params(&p);
        assert_eq!(st.falloff_m, 1500.0);
        // Across a straight path 600 m wide: full over the half-width, fading over the edge
        // plus the default reach (300 + edge + 1500 m), nothing beyond.
        let e = Extent::square(8192.0);
        let edge = st.edge(300.0);
        let line = path(&[[300.0, 4096.0], [7900.0, 4096.0]], 600.0, 300.0);
        let (_, _, d) = rasterise(&[line], &st, 1024, 1024, e);
        let at = |k: f32| d.at_world(4096.0, 4096.0 + k)[2];
        assert_eq!(at(0.0), 1.0);
        assert!(
            at(300.0 + edge + 1400.0) > 0.0,
            "still steering inside the reach"
        );
        assert_eq!(
            at(300.0 + edge + 1500.0 + 20.0),
            0.0,
            "nothing past the reach"
        );
    }

    #[test]
    fn a_path_name_or_colour_is_not_in_the_cache_key_but_its_points_are() {
        let engine = tir_core::Engine::new(std::sync::Arc::new(crate::registry()));
        let reg = crate::registry();
        let mut g = tir_core::Graph::new();
        let mut p = reg.schema(PATH).unwrap().default_params();
        p.insert(
            PATHS_PARAM.into(),
            ParamValue::Paths(PathList::new(s_paths())),
        );
        let id = g.add_node(PATH, p, [0.0, 0.0]);
        let target = tir_core::CookTarget::square(64, Extent::square(4096.0));
        let key = |g: &tir_core::Graph| engine.keys(g, id, &target, None)[&id];
        let k0 = key(&g);
        let set = |g: &mut tir_core::Graph, name: &str, v: ParamValue| {
            g.node_mut(id).unwrap().params.insert(name.into(), v);
        };
        let mut renamed = s_paths();
        renamed[0].name = "Main ridge".into();
        set(
            &mut g,
            PATHS_PARAM,
            ParamValue::Paths(PathList::new(renamed)),
        );
        assert_eq!(key(&g), k0, "a rename");
        set(&mut g, "colour", ParamValue::Enum("Red".into()));
        assert_eq!(key(&g), k0, "a colour");
        let mut moved = s_paths();
        moved[0].points[0].pos[0] += 1.0;
        set(&mut g, PATHS_PARAM, ParamValue::Paths(PathList::new(moved)));
        assert_ne!(key(&g), k0, "a point moved");
        assert_eq!(
            path_colour(&g.nodes[&id].params),
            PAINT_COLOURS[1].1.map(|v| v as f32 / 255.0)
        );
    }

    #[test]
    fn the_node_cooks_its_paths_and_reads_an_unknown_profile_as_ridge() {
        let reg = crate::registry();
        let imp = reg.get(PATH).unwrap();
        let schema = imp.schema();
        assert_eq!(
            schema.outputs.iter().map(|o| o.kind).collect::<Vec<_>>(),
            [DataKind::Height, DataKind::Mask, DataKind::Direction]
        );
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 128,
            h: 128,
            extent: Extent::square(4096.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = schema.default_params();
        let empty = imp.cook(&ctx, &[], &p).unwrap();
        assert!(
            empty[..2]
                .iter()
                .all(|v| v.field().unwrap().data.iter().all(|x| *x == 0.0))
        );
        assert!(
            empty[2]
                .direction()
                .unwrap()
                .data
                .iter()
                .all(|d| d[2] == 0.0)
        );
        p.insert(
            PATHS_PARAM.into(),
            ParamValue::Paths(PathList::new(s_paths())),
        );
        let a = imp.cook(&ctx, &[], &p).unwrap();
        let (h, m, d) = rasterise(&s_paths(), &Style::from_params(&p), 128, 128, ctx.extent);
        assert_eq!(bits(a[0].field().unwrap()), bits(&h));
        assert_eq!(bits(a[1].field().unwrap()), bits(&m));
        assert_eq!(dbits(a[2].direction().unwrap()), dbits(&d));
        // A profile from a newer Tír is clamped to the default by the schema, and reads as
        // Ridge here too.
        let mut newer = p.clone();
        newer.insert("profile".into(), ParamValue::Enum("Canyon".into()));
        let newer = schema.normalise_params(&newer);
        assert_eq!(newer["profile"], ParamValue::Enum("Ridge".into()));
        assert_eq!(Profile::from_label("canyon"), Profile::Ridge);
        assert_eq!(Profile::from_label("channel"), Profile::Channel);
        // A cancelled cook stops.
        cancel.cancel();
        assert!(imp.cook(&ctx, &[], &p).is_err());
    }

    fn wandered(wander_m: f32, seed: u32) -> Style {
        Style {
            wander_m,
            seed,
            ..style(Profile::Channel, 0.0)
        }
    }

    /// A straight line 10 km long, drawn west to east along y = 5000.
    fn straight() -> Path {
        path(&[[0.0, 5000.0], [10_000.0, 5000.0]], 80.0, 5.0)
    }

    /// How far each sample of `line` lies north of y = 5000.
    fn offsets(line: &[CurveSample]) -> Vec<f32> {
        line.iter().map(|c| c.pos[1] - 5000.0).collect()
    }

    #[test]
    fn wander_0_is_the_line_as_drawn() {
        let reg = crate::registry();
        let mut p = reg.schema(PATH).unwrap().default_params();
        assert_eq!(p["wander_m"].as_f32(), 0.0);
        assert_eq!(Style::from_params(&p).wander_m, 0.0);
        for seed in [1, 2, 77] {
            for path in s_paths().iter().chain([&straight()]) {
                assert_eq!(wandered(0.0, seed).curve(path), path.curve());
            }
        }
        // A negative wander from a hand-edited file is none.
        p.insert("wander_m".into(), ParamValue::Float(-50.0));
        assert_eq!(Style::from_params(&p).wander_m, 0.0);
    }

    #[test]
    fn a_wandered_line_keeps_its_ends_where_they_were_drawn() {
        for (w, seed) in [(10.0, 1), (150.0, 2), (500.0, 3), (500.0, 99)] {
            for path in s_paths().iter().take(1).chain([&straight()]) {
                let (drawn, line) = (path.curve(), wandered(w, seed).curve(path));
                assert_eq!(line[0].pos, drawn[0].pos, "{w} {seed}");
                assert_eq!(line.last().unwrap().pos, drawn.last().unwrap().pos);
                // It does stray in between.
                let strays = line.iter().any(|a| {
                    drawn
                        .iter()
                        .all(|b| (a.pos[0] - b.pos[0]).hypot(a.pos[1] - b.pos[1]) > 0.1 * w)
                });
                assert!(strays, "{w} {seed}");
            }
        }
    }

    #[test]
    fn the_line_strays_about_as_far_as_wander_says() {
        let mut share = Vec::new();
        for w in [25.0, 50.0, 100.0, 200.0, 400.0] {
            // Over many seeds the farthest the line strays is close to Wander, never far over.
            let far: Vec<f32> = (1..=12)
                .map(|seed| {
                    offsets(&wandered(w, seed).curve(&straight()))
                        .iter()
                        .fold(0.0f32, |m, v| m.max(v.abs()))
                })
                .collect();
            let most = far.iter().cloned().fold(0.0f32, f32::max);
            let mean = far.iter().sum::<f32>() / far.len() as f32;
            eprintln!("{w} m: farthest {most:.0} m, mean farthest {mean:.0} m");
            assert!(most <= 1.25 * w, "{w} m: strays {most} m");
            assert!(mean >= 0.6 * w, "{w} m: strays only {mean} m on average");
            share.push(mean / w);
        }
        // In proportion: about the same share of Wander at every setting.
        let (lo, hi) = share
            .iter()
            .fold((f32::INFINITY, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(hi - lo < 0.25, "{share:?}");
    }

    #[test]
    fn wander_bends_are_smooth_and_irregular() {
        for (w, seed) in [(50.0, 1), (150.0, 5), (400.0, 9)] {
            // 40 km long, so even the largest wander has a dozen bends to compare.
            let long = path(&[[0.0, 5000.0], [40_000.0, 5000.0]], 80.0, 5.0);
            let line = wandered(w, seed).curve(&long);
            let off = offsets(&line);
            // Never more than 50° off the drawn line, and no kinks: nowhere does it turn on a
            // radius tighter than a third of its Wander.
            let steepest = line.iter().map(|c| c.tangent[0]).fold(1.0f32, f32::min);
            let tightest = line
                .windows(2)
                .map(|p| {
                    let dot = p[0].tangent[0] * p[1].tangent[0] + p[0].tangent[1] * p[1].tangent[1];
                    (p[1].s_m - p[0].s_m) / dot.clamp(-1.0, 1.0).acos().max(1e-9)
                })
                .fold(f32::INFINITY, f32::min);
            eprintln!(
                "{w} m: steepest {:.0}°, tightest radius {tightest:.0} m",
                steepest.acos().to_degrees()
            );
            assert!(steepest > 50f32.to_radians().cos(), "{w}: {steepest}");
            assert!(tightest > 0.3 * w, "{w}: turns on a {tightest} m radius");
            // Bends of different lengths: the distances between crossings of the drawn line
            // vary, unlike a sine wave's.
            let cross: Vec<f32> = off
                .windows(2)
                .enumerate()
                .filter(|(_, p)| (p[0] < 0.0) != (p[1] < 0.0))
                .map(|(i, _)| line[i].pos[0])
                .filter(|x| (500.0..39_500.0).contains(x))
                .collect();
            let gaps: Vec<f32> = cross.windows(2).map(|c| c[1] - c[0]).collect();
            assert!(gaps.len() >= 3, "{w}: only {} bends", gaps.len() + 1);
            let (lo, hi) = gaps
                .iter()
                .fold((f32::INFINITY, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
            assert!(hi > 1.5 * lo, "{w}: bends {gaps:?}");
            // And of different sizes: the farthest each bend strays varies too.
            let apex: Vec<f32> = cross
                .windows(2)
                .map(|c| {
                    line.iter()
                        .zip(&off)
                        .filter(|(p, _)| p.pos[0] > c[0] && p.pos[0] < c[1])
                        .fold(0.0f32, |m, (_, o)| m.max(o.abs()))
                })
                .collect();
            let (small, big) = apex
                .iter()
                .fold((f32::INFINITY, 0.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
            assert!(big > 1.25 * small, "{w}: swings {apex:?}");
            // Longer bends for a larger wander: several times as long as they are wide.
            let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
            eprintln!(
                "{w} m: {} bends, mean {mean:.0} m, {lo:.0}..{hi:.0} m",
                gaps.len()
            );
            assert!(mean > 2.0 * w && mean < 12.0 * w, "{w}: mean bend {mean} m");
        }
    }

    #[test]
    fn the_same_seed_wanders_the_same_way_and_another_seed_another() {
        let a = wandered(200.0, 4).curve(&straight());
        assert_eq!(wandered(200.0, 4).curve(&straight()), a);
        let b = wandered(200.0, 5).curve(&straight());
        let apart = a
            .iter()
            .zip(&b)
            .map(|(p, q)| (p.pos[1] - q.pos[1]).abs())
            .fold(0.0f32, f32::max);
        assert!(apart > 100.0, "{apart}");
    }

    #[test]
    fn a_wandered_path_is_the_same_at_any_tile_size_or_thread_count() {
        let st = Style {
            wander_m: 300.0,
            ..style(Profile::Plateau, 0.5)
        };
        let e = Extent::square(4096.0);
        let (whole, wm, wd) = rasterise(&s_paths(), &st, 512, 512, e);
        assert_ne!(
            bits(&whole),
            bits(
                &rasterise(
                    &s_paths(),
                    &Style {
                        wander_m: 0.0,
                        ..st
                    },
                    512,
                    512,
                    e
                )
                .0
            )
        );
        let tile = Extent {
            origin_m: [1024.0, 1024.0],
            size_m: [2048.0, 2048.0],
        };
        let (part, pm, _) = rasterise(&s_paths(), &st, 256, 256, tile);
        for y in 0..256 {
            for x in 0..256 {
                assert_eq!(part.get(x, y), whole.get(x + 128, y + 128), "({x}, {y})");
                assert_eq!(pm.get(x, y), wm.get(x + 128, y + 128), "({x}, {y})");
            }
        }
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| rasterise(&s_paths(), &st, 512, 512, e));
        assert_eq!(bits(&one.0), bits(&whole));
        assert_eq!(bits(&one.1), bits(&wm));
        assert_eq!(dbits(&one.2), dbits(&wd));
    }

    #[test]
    fn the_mask_and_the_shape_follow_the_wandered_line() {
        let e = Extent::square(10_000.0);
        // The seed whose line strays farthest, so the drawn line is outside the mask somewhere.
        let far = |st: &Style| {
            offsets(&st.curve(&straight()))
                .iter()
                .fold(0.0f32, |m, v| m.max(v.abs()))
        };
        let st = (1..=8)
            .map(|seed| wandered(400.0, seed))
            .max_by(|a, b| far(a).total_cmp(&far(b)))
            .unwrap();
        let line = st.curve(&straight());
        let (h, m, d) = rasterise(&[straight()], &st, 1000, 1000, e);
        let (mut on, mut off_drawn) = (0, 0);
        for c in line
            .iter()
            .filter(|c| c.pos[0] > 500.0 && c.pos[0] < 9500.0)
        {
            // On the wandered line: the mask is solid and the channel is cut its full depth.
            assert!(m.sample_world(c.pos[0], c.pos[1]) > 0.99, "{:?}", c.pos);
            assert!(h.sample_world(c.pos[0], c.pos[1]) < -4.9, "{:?}", c.pos);
            on += 1;
            // Where the line has strayed far, the drawn line itself is outside the mask.
            if (c.pos[1] - 5000.0).abs() > 300.0 {
                assert_eq!(m.sample_world(c.pos[0], 5000.0), 0.0, "{:?}", c.pos);
                off_drawn += 1;
            }
            // Direction runs along the wandered line.
            let a = d.at_world(c.pos[0], c.pos[1]);
            assert!(along(a, c.tangent) > 0.95, "{a:?} vs {:?}", c.tangent);
        }
        assert!(on > 100 && off_drawn > 10, "{on} {off_drawn}");
    }

    /// A hairpin: 1.5 km out along y = 0, round a half circle of radius `r`, and 1.5 km back.
    fn hairpin(r: f32) -> Path {
        let mut pts = vec![[0.0, 0.0], [750.0, 0.0], [1500.0, 0.0]];
        for k in 1..8 {
            let a = std::f32::consts::PI * (k as f32 / 8.0 - 0.5);
            pts.push([1500.0 + r * a.cos(), r + r * a.sin()]);
        }
        pts.extend([[1500.0, 2.0 * r], [750.0, 2.0 * r], [0.0, 2.0 * r]]);
        path(&pts, 80.0, 5.0)
    }

    /// Whether segments `a`–`b` and `c`–`d` cross.
    fn crosses(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
        let side = |p: [f32; 2], q: [f32; 2], r: [f32; 2]| {
            (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
        };
        let (d1, d2) = (side(c, d, a), side(c, d, b));
        let (d3, d4) = (side(a, b, c), side(a, b, d));
        (d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0)
    }

    #[test]
    fn a_wandered_line_never_crosses_itself_round_a_tight_bend() {
        for (r, w) in [(150.0, 250.0), (300.0, 500.0)] {
            let drawn = hairpin(r);
            for seed in 1..=16 {
                let line = wandered(w, seed).curve(&drawn);
                for i in 0..line.len() - 1 {
                    for j in i + 2..line.len() - 1 {
                        let (a, b) = (line[i].pos, line[i + 1].pos);
                        let (c, d) = (line[j].pos, line[j + 1].pos);
                        assert!(
                            !crosses(a, b, c, d),
                            "radius {r} m, Wander {w} m, seed {seed}: crosses itself at {a:?}"
                        );
                    }
                }
                // It still wanders on the open legs, and the legs stay apart.
                let leg = line.iter().filter(|c| c.pos[0] < 1000.0 && c.pos[1] < r);
                let most = leg.fold(0.0f32, |m, c| m.max(c.pos[1].abs()));
                assert!(
                    most > 0.2 * r,
                    "radius {r}, seed {seed}: strays only {most} m"
                );
            }
        }
    }
}
