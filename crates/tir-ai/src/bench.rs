//! The layout benchmark behind `tir ai-bench`: a fixed set of briefs about WHERE things go and
//! WHAT they are made of, and machine checks on the cooked result.
//!
//! The checks are honest proxies on a coarse cook, not a judge of beauty. Each kind below says
//! what it measures and where it cannot express the brief. Conventions: `u` runs west to east,
//! `v` north to south (row 0 is north: the top of the map and of an exported image, the
//! convention every Tír compass setting follows); heights are normalised to the
//! field's 2nd..98th percentile range, so a threshold of 0.1 means "a tenth of the relief".

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tir_core::{ColourField, Field, Graph, NodeId};

/// The shipped briefs.
pub const LAYOUT_BRIEFS_TOML: &str = include_str!("../bench/layout-briefs.toml");

#[derive(Clone, Debug, Deserialize)]
pub struct Brief {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub checks: Vec<CheckSpec>,
}

/// One machine check. Only the fields its `kind` reads are set.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CheckSpec {
    pub kind: String,
    pub region: Option<String>,
    pub vs: Option<String>,
    pub side: Option<String>,
    pub axis: Option<String>,
    pub stat: Option<String>,
    pub min: Option<f32>,
    pub max: Option<f32>,
    pub ratio: Option<f32>,
    pub continuity: Option<f32>,
    pub slope_min: Option<f32>,
    pub any: Vec<String>,
}

#[derive(Deserialize)]
struct BriefFile {
    brief: Vec<Brief>,
}

pub fn layout_briefs() -> Result<Vec<Brief>> {
    let f: BriefFile =
        toml::from_str(LAYOUT_BRIEFS_TOML).context("layout-briefs.toml does not parse")?;
    Ok(f.brief)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckResult {
    pub kind: String,
    pub pass: bool,
    pub detail: String,
}

/// What the cook of the result node (and the colour node, when there is one) produced.
pub struct Cooked<'a> {
    pub height: &'a Field,
    pub colour: Option<&'a ColourField>,
}

/// Run one brief check. A check that cannot be evaluated fails with the reason as its detail.
pub fn run_check(spec: &CheckSpec, graph: &Graph, result: NodeId, cooked: &Cooked) -> CheckResult {
    let (pass, detail) = match evaluate(spec, graph, result, cooked) {
        Ok(r) => r,
        Err(e) => (false, format!("{e:#}")),
    };
    CheckResult {
        kind: spec.kind.clone(),
        pass,
        detail,
    }
}

/// The node is the result, feeds it, or is a sink hanging off the result's own chain (the
/// colour or the water drawn on top of the terrain).
fn attached(graph: &Graph, id: NodeId, result: NodeId) -> bool {
    id == result
        || graph.reaches(id, result)
        || graph
            .inputs_of(id)
            .any(|w| w.from.node == result || graph.reaches(w.from.node, result))
}

/// Nodes that do not feed the result (the same rule the planner's repair uses).
pub use crate::repair::dangling_nodes;

// ---------------------------------------------------------------------------------------
// Geometry

/// Heights scaled so the 2nd percentile is 0 and the 98th is 1.
struct Norm {
    w: usize,
    h: usize,
    n: Vec<f32>,
}

fn norm(f: &Field) -> Result<Norm> {
    if f.data.is_empty() || f.w == 0 || f.h == 0 {
        bail!("the cooked height is empty");
    }
    if f.data.iter().any(|v| !v.is_finite()) {
        bail!("the cooked height has NaN or infinite values");
    }
    let mut s = f.data.clone();
    s.sort_by(|a, b| a.total_cmp(b));
    let lo = s[s.len() * 2 / 100];
    let hi = s[(s.len() * 98 / 100).min(s.len() - 1)];
    if hi - lo < 1e-3 {
        bail!(
            "the cooked height is flat (2nd to 98th percentile range {:.3} m)",
            hi - lo
        );
    }
    Ok(Norm {
        w: f.w as usize,
        h: f.h as usize,
        n: f.data.iter().map(|v| (v - lo) / (hi - lo)).collect(),
    })
}

impl Norm {
    fn uv(&self, x: usize, y: usize) -> (f32, f32) {
        (
            (x as f32 + 0.5) / self.w as f32,
            (y as f32 + 0.5) / self.h as f32,
        )
    }
    /// Nearest-pixel value at (u, v), clamped.
    fn at(&self, u: f32, v: f32) -> f32 {
        let x = ((u * self.w as f32) as isize).clamp(0, self.w as isize - 1) as usize;
        let y = ((v * self.h as f32) as isize).clamp(0, self.h as isize - 1) as usize;
        self.n[y * self.w + x]
    }
    fn values_in(&self, region: &str) -> Result<Vec<f32>> {
        let mut out = Vec::new();
        for y in 0..self.h {
            for x in 0..self.w {
                let (u, v) = self.uv(x, y);
                if in_region(region, u, v)? {
                    out.push(self.n[y * self.w + x]);
                }
            }
        }
        if out.is_empty() {
            bail!("region {region} has no pixels");
        }
        Ok(out)
    }
    fn mean_in(&self, region: &str) -> Result<f32> {
        let v = self.values_in(region)?;
        Ok(v.iter().sum::<f32>() / v.len() as f32)
    }
}

/// Named regions of the unit square. `core` and `centre` are discs, `ring` an annulus, `frame`
/// the outer 15 %, the compass names are thirds or strips, the corners are 40 % squares.
fn in_region(name: &str, u: f32, v: f32) -> Result<bool> {
    let r = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
    Ok(match name {
        "all" => true,
        "core" => r < 0.07,
        "centre" => r < 0.12,
        "ring" => (0.15..0.30).contains(&r),
        "frame" => (u - 0.5).abs().max((v - 0.5).abs()) > 0.425,
        "east" => u > 0.67,
        "west" => u < 0.33,
        "north" => v < 0.33,
        "south" => v > 0.67,
        "ne" => u > 0.6 && v < 0.4,
        "nw" => u < 0.4 && v < 0.4,
        "se" => u > 0.6 && v > 0.6,
        "sw" => u < 0.4 && v > 0.6,
        _ => bail!("unknown region {name}"),
    })
}

/// The edge strip of `side`, without its corners (the middle 60 % along the edge), so a
/// ridge on the neighbouring side does not count for this one.
fn strip(side: &str, u: f32, v: f32, width: f32) -> Result<bool> {
    let mid = |x: f32| (0.2..0.8).contains(&x);
    Ok(match side {
        "north" => v < width && mid(u),
        "south" => v > 1.0 - width && mid(u),
        "west" => u < width && mid(v),
        "east" => u > 1.0 - width && mid(v),
        _ => bail!("unknown side {side}"),
    })
}

fn strip_mean(n: &Norm, side: &str, width: f32) -> Result<f32> {
    let (mut sum, mut count) = (0.0, 0);
    for y in 0..n.h {
        for x in 0..n.w {
            let (u, v) = n.uv(x, y);
            if strip(side, u, v, width)? {
                sum += n.n[y * n.w + x];
                count += 1;
            }
        }
    }
    if count == 0 {
        bail!("strip {side} has no pixels");
    }
    Ok(sum / count as f32)
}

fn opposite(side: &str) -> &'static str {
    match side {
        "north" => "south",
        "south" => "north",
        "east" => "west",
        _ => "east",
    }
}

fn need<T: Copy>(v: Option<T>, what: &str, kind: &str) -> Result<T> {
    v.with_context(|| format!("{kind} needs `{what}`"))
}

fn ge(measured: f32, needed: f32, what: &str) -> (bool, String) {
    (
        measured >= needed,
        format!("{what} {measured:.3} (needs ≥ {needed:.2})"),
    )
}

fn le(measured: f32, needed: f32, what: &str) -> (bool, String) {
    (
        measured <= needed,
        format!("{what} {measured:.3} (needs ≤ {needed:.2})"),
    )
}

fn evaluate(
    spec: &CheckSpec,
    graph: &Graph,
    result: NodeId,
    cooked: &Cooked,
) -> Result<(bool, String)> {
    let kind = spec.kind.as_str();
    match kind {
        "has_node" => {
            let hit: Vec<&str> = graph
                .nodes
                .iter()
                .filter(|(id, n)| {
                    !n.bypass && spec.any.contains(&n.type_id) && attached(graph, **id, result)
                })
                .map(|(_, n)| n.type_id.as_str())
                .collect();
            return Ok((
                !hit.is_empty(),
                if hit.is_empty() {
                    format!("none of {:?} feeds the result", spec.any)
                } else {
                    format!("{} feeds the result", hit.join(", "))
                },
            ));
        }
        "colour_region_differs" | "colour_warm" | "snow_aspect" | "colour_white" => {
            return colour_check(spec, cooked);
        }
        // Absolute relief in metres (2nd to 98th percentile), for scale words: "massive"
        // asks for a minimum, "small" or "gentle" for a maximum. Says nothing about where.
        "relief_m" => {
            let mut s = cooked.height.data.clone();
            if s.is_empty() || s.iter().any(|v| !v.is_finite()) {
                bail!("the cooked height is empty or has NaN values");
            }
            s.sort_by(|a, b| a.total_cmp(b));
            let r = s[(s.len() * 98 / 100).min(s.len() - 1)] - s[s.len() * 2 / 100];
            let lo = spec.min.unwrap_or(f32::NEG_INFINITY);
            let hi = spec.max.unwrap_or(f32::INFINITY);
            if spec.min.is_none() && spec.max.is_none() {
                bail!("relief_m needs `min` or `max`");
            }
            return Ok((
                r >= lo && r <= hi,
                format!(
                    "relief {r:.0} m (needs {}{}{})",
                    spec.min.map(|m| format!("≥ {m:.0} m")).unwrap_or_default(),
                    if spec.min.is_some() && spec.max.is_some() {
                        " and "
                    } else {
                        ""
                    },
                    spec.max.map(|m| format!("≤ {m:.0} m")).unwrap_or_default()
                ),
            ));
        }
        _ => {}
    }
    let n = norm(cooked.height)?;
    match kind {
        // The weakest of the four edge strips (outer 15 %) against the middle disc. Cannot tell
        // a continuous range from one tall peak per side.
        "edges_higher" => {
            let centre = n.mean_in("centre")?;
            let mut worst = (f32::INFINITY, "");
            for side in ["north", "south", "east", "west"] {
                let d = strip_mean(&n, side, 0.15)? - centre;
                if d < worst.0 {
                    worst = (d, side);
                }
            }
            let (p, d) = ge(
                worst.0,
                need(spec.min, "min", kind)?,
                "weakest edge exceeds centre by",
            );
            Ok((p, format!("{d}, weakest: {}", worst.1)))
        }
        // The ring 0.15..0.30 of the width out from the middle against the middle disc: a bowl
        // with a rim. A basin or a plain valley also passes; it does not see a crater's shape.
        "bowl_centre" => {
            let d = n.mean_in("ring")? - n.mean_in("core")?;
            Ok(ge(d, need(spec.min, "min", kind)?, "ring minus centre"))
        }
        "centre_higher" => {
            let d = n.mean_in("centre")? - n.mean_in("frame")?;
            Ok(ge(
                d,
                need(spec.min, "min", kind)?,
                "centre minus outer frame",
            ))
        }
        // Spread (standard deviation) of the middle disc: a flat top.
        "centre_flat" => {
            let v = n.values_in("core")?;
            let mean = v.iter().sum::<f32>() / v.len() as f32;
            let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt();
            Ok(le(sd, need(spec.max, "max", kind)?, "spread of the middle"))
        }
        // The outer frame sits near the bottom of the range: land surrounded by low ground.
        "frame_low" => Ok(le(
            n.mean_in("frame")?,
            need(spec.max, "max", kind)?,
            "outer frame height",
        )),
        "side_lower" => {
            let side = spec.side.as_deref().context("side_lower needs `side`")?;
            let d = strip_mean(&n, opposite(side), 0.2)? - strip_mean(&n, side, 0.2)?;
            Ok(ge(
                d,
                need(spec.min, "min", kind)?,
                &format!("{side} strip below the opposite strip by"),
            ))
        }
        // The highest smoothed point lies on the named side (and not on the very edge).
        "peak_at" => {
            let side = spec.side.as_deref().context("peak_at needs `side`")?;
            let (u, v) = peak(&n);
            let ok = (0.05..0.95).contains(&u)
                && (0.05..0.95).contains(&v)
                && match side {
                    "east" => u > 0.6,
                    "west" => u < 0.4,
                    "north" => v < 0.4,
                    "south" => v > 0.6,
                    "ne" | "nw" | "se" | "sw" | "centre" => in_region(side, u, v)?,
                    _ => bail!("unknown side {side}"),
                };
            Ok((
                ok,
                format!("highest point at u={u:.2} v={v:.2} (needs the {side} side)"),
            ))
        }
        // The mirror of region_lower: region stands above vs by at least `min`.
        "region_higher" => {
            let region = spec
                .region
                .as_deref()
                .context("region_higher needs `region`")?;
            let vs = spec.vs.as_deref().unwrap_or("all");
            let d = n.mean_in(region)? - n.mean_in(vs)?;
            Ok(ge(
                d,
                need(spec.min, "min", kind)?,
                &format!("{region} above {vs} by"),
            ))
        }
        // Share of the map above half the relief: how much of it the high land covers
        // ("a massive plateau over most of the map" vs "a small hill"). Blind to where.
        "high_fraction" => {
            let f = n.n.iter().filter(|x| **x > 0.5).count() as f32 / n.n.len() as f32;
            if spec.min.is_none() && spec.max.is_none() {
                bail!("high_fraction needs `min` or `max`");
            }
            let ok = f >= spec.min.unwrap_or(f32::NEG_INFINITY)
                && f <= spec.max.unwrap_or(f32::INFINITY);
            Ok((
                ok,
                format!(
                    "share of the map above half the relief {f:.2} (needs {}{})",
                    spec.min.map(|m| format!("≥ {m:.2} ")).unwrap_or_default(),
                    spec.max.map(|m| format!("≤ {m:.2}")).unwrap_or_default()
                ),
            ))
        }
        "region_lower" => {
            let region = spec
                .region
                .as_deref()
                .context("region_lower needs `region`")?;
            let vs = spec.vs.as_deref().unwrap_or("all");
            let d = n.mean_in(vs)? - n.mean_in(region)?;
            Ok(ge(
                d,
                need(spec.min, "min", kind)?,
                &format!("{region} below {vs} by"),
            ))
        }
        "band_lower" | "band_higher" => band(spec, &n),
        "diag_channel" => diag_channel(spec, &n),
        // Concentration of the height histogram (flat treads pile heights into a few bins),
        // region against vs. A region of different mean height changes it too: a weak proxy,
        // so briefs pair it with has_node.
        "terraced" => {
            let a = concentration(&n.values_in(need(spec.region.as_deref(), "region", kind)?)?);
            let b = concentration(&n.values_in(need(spec.vs.as_deref(), "vs", kind)?)?);
            Ok(ge(
                a / b.max(1e-6),
                need(spec.ratio, "ratio", kind)?,
                "step concentration ratio",
            ))
        }
        // Mean |Laplacian| (fine-scale relief) of region against vs.
        "rougher" => {
            let a = roughness(&n, need(spec.region.as_deref(), "region", kind)?)?;
            let b = roughness(&n, need(spec.vs.as_deref(), "vs", kind)?)?;
            Ok(ge(
                a / b.max(1e-6),
                need(spec.ratio, "ratio", kind)?,
                "roughness ratio",
            ))
        }
        _ => bail!("unknown check kind {kind}"),
    }
}

fn peak(n: &Norm) -> (f32, f32) {
    let r = 3isize;
    let mut best = (f32::NEG_INFINITY, 0usize, 0usize);
    for y in 0..n.h {
        for x in 0..n.w {
            let (mut sum, mut c) = (0.0, 0);
            for dy in -r..=r {
                for dx in -r..=r {
                    let (xx, yy) = (x as isize + dx, y as isize + dy);
                    if xx >= 0 && yy >= 0 && (xx as usize) < n.w && (yy as usize) < n.h {
                        sum += n.n[yy as usize * n.w + xx as usize];
                        c += 1;
                    }
                }
            }
            let m = sum / c as f32;
            if m > best.0 {
                best = (m, x, y);
            }
        }
    }
    n.uv(best.1, best.2)
}

fn concentration(v: &[f32]) -> f32 {
    const BINS: usize = 50;
    let mut h = [0usize; BINS];
    for x in v {
        h[((x.clamp(0.0, 1.0) * BINS as f32) as usize).min(BINS - 1)] += 1;
    }
    let total = v.len() as f32;
    BINS as f32 * h.iter().map(|&c| (c as f32 / total).powi(2)).sum::<f32>()
}

fn roughness(n: &Norm, region: &str) -> Result<f32> {
    let (mut sum, mut count) = (0.0, 0);
    for y in 1..n.h - 1 {
        for x in 1..n.w - 1 {
            let (u, v) = n.uv(x, y);
            if in_region(region, u, v)? {
                let c = n.n[y * n.w + x];
                let lap = n.n[y * n.w + x - 1]
                    + n.n[y * n.w + x + 1]
                    + n.n[(y - 1) * n.w + x]
                    + n.n[(y + 1) * n.w + x]
                    - 4.0 * c;
                sum += lap.abs();
                count += 1;
            }
        }
    }
    if count == 0 {
        bail!("region {region} has no pixels");
    }
    Ok(sum / count as f32)
}

/// A strip across the middle (0.45..0.55 of the way across) against the two flanks (0.2..0.3
/// and 0.7..0.8), line by line along the strip. `stat` picks min (a narrow cut) or mean (a
/// wide valley) for `band_lower`, max or mean for `band_higher`. `continuity` is the share of
/// lines where the band is on the right side of both flanks.
fn band(spec: &CheckSpec, n: &Norm) -> Result<(bool, String)> {
    let lower = spec.kind == "band_lower";
    let axis = spec.axis.as_deref().context("band check needs `axis`")?;
    let stat = spec.stat.as_deref().unwrap_or("mean");
    // Lines run along `line` pixels, across `across` pixels.
    let (lines, across) = match axis {
        "x" => (n.h, n.w), // bands in u: vertical strips, one line per row
        "y" => (n.w, n.h), // bands in v: horizontal strips, one line per column
        _ => bail!("axis must be x or y"),
    };
    let px = |line: usize, k: usize| -> f32 {
        if axis == "x" {
            n.n[line * n.w + k]
        } else {
            n.n[k * n.w + line]
        }
    };
    let range = |a: f32, b: f32| (a * across as f32) as usize..(b * across as f32) as usize;
    let (mut depth, mut good) = (0.0, 0);
    for line in 0..lines {
        let mid: Vec<f32> = range(0.45, 0.55).map(|k| px(line, k)).collect();
        let flank: Vec<f32> = range(0.2, 0.3)
            .chain(range(0.7, 0.8))
            .map(|k| px(line, k))
            .collect();
        let flank_mean = flank.iter().sum::<f32>() / flank.len() as f32;
        let m = match (lower, stat) {
            (true, "min") => mid.iter().copied().fold(f32::INFINITY, f32::min),
            (false, "max") => mid.iter().copied().fold(f32::NEG_INFINITY, f32::max),
            (_, "mean") => mid.iter().sum::<f32>() / mid.len() as f32,
            _ => bail!("stat {stat} does not fit {}", spec.kind),
        };
        let d = if lower {
            flank_mean - m
        } else {
            m - flank_mean
        };
        depth += d;
        if d > 0.02 {
            good += 1;
        }
    }
    depth /= lines as f32;
    let share = good as f32 / lines as f32;
    let (p1, d1) = ge(
        depth,
        need(spec.min, "min", &spec.kind)?,
        if lower {
            "flanks minus middle"
        } else {
            "middle minus flanks"
        },
    );
    match spec.continuity {
        Some(c) => {
            let (p2, d2) = ge(share, c, "share of lines that hold");
            Ok((p1 && p2, format!("{d1}; {d2}")))
        }
        None => Ok((p1, d1)),
    }
}

/// A channel along the north-west to south-east diagonal: the lowest point within 0.05 across
/// the diagonal is below the points 0.15 either side, and the channel is higher at its
/// north-west end than at its south-east end. Water itself is not seen, only the valley.
fn diag_channel(spec: &CheckSpec, n: &Norm) -> Result<(bool, String)> {
    let s = std::f32::consts::FRAC_1_SQRT_2;
    let path = |t: f32| -> f32 {
        (-5..=5)
            .map(|k| {
                let o = k as f32 * 0.01;
                n.at(t + o * s, t - o * s)
            })
            .fold(f32::INFINITY, f32::min)
    };
    let steps: Vec<f32> = (0..=20).map(|i| 0.25 + i as f32 * 0.025).collect();
    let mut depth = 0.0;
    for &t in &steps {
        let flank = (n.at(t + 0.15 * s, t - 0.15 * s) + n.at(t - 0.15 * s, t + 0.15 * s)) / 2.0;
        depth += flank - path(t);
    }
    depth /= steps.len() as f32;
    let mean_path = |a: f32, b: f32| -> f32 {
        let ts: Vec<f32> = (0..=8).map(|i| a + (b - a) * i as f32 / 8.0).collect();
        ts.iter().map(|&t| path(t)).sum::<f32>() / ts.len() as f32
    };
    let fall = mean_path(0.1, 0.3) - mean_path(0.7, 0.9);
    let (p1, d1) = ge(
        depth,
        need(spec.min, "min", &spec.kind)?,
        "flanks minus channel",
    );
    let (p2, d2) = ge(fall, spec.slope_min.unwrap_or(0.0), "channel fall NW to SE");
    Ok((p1 && p2, format!("{d1}; {d2}")))
}

// ---------------------------------------------------------------------------------------
// Colour

fn colour_values(c: &ColourField, region: &str) -> Result<Vec<[f32; 3]>> {
    let mut out = Vec::new();
    for y in 0..c.h as usize {
        for x in 0..c.w as usize {
            let (u, v) = ((x as f32 + 0.5) / c.w as f32, (y as f32 + 0.5) / c.h as f32);
            if in_region(region, u, v)? {
                let p = c.data[y * c.w as usize + x];
                out.push([p[0], p[1], p[2]]);
            }
        }
    }
    if out.is_empty() {
        bail!("region {region} has no pixels");
    }
    Ok(out)
}

fn mean_rgb(v: &[[f32; 3]]) -> [f32; 3] {
    let k = v.len() as f32;
    [0, 1, 2].map(|i| v.iter().map(|p| p[i]).sum::<f32>() / k)
}

/// Colour checks need a colour node in the graph. Material layers set by the plan are not
/// evaluated here (they paint at render time), so a plan that only sets materials fails.
fn colour_check(spec: &CheckSpec, cooked: &Cooked) -> Result<(bool, String)> {
    let c = cooked
        .colour
        .context("no colour node: the result has no colour to check")?;
    let kind = spec.kind.as_str();
    match kind {
        // Euclidean distance between the mean colours (0..1 per channel) of region and vs: the
        // region looks different from the rest. Says nothing about WHAT it looks like.
        "colour_region_differs" => {
            let a = mean_rgb(&colour_values(
                c,
                need(spec.region.as_deref(), "region", kind)?,
            )?);
            let b = mean_rgb(&colour_values(c, need(spec.vs.as_deref(), "vs", kind)?)?);
            let d = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
            Ok(ge(d, need(spec.min, "min", kind)?, "colour distance"))
        }
        // Mean redness (red minus the larger of green and blue) in the region: lava, but brown
        // rock and red sand pass too.
        "colour_warm" => {
            let a = mean_rgb(&colour_values(
                c,
                need(spec.region.as_deref(), "region", kind)?,
            )?);
            Ok(ge(
                a[0] - a[1].max(a[2]),
                need(spec.min, "min", kind)?,
                "redness",
            ))
        }
        // Share of white (snow-like: every channel over 0.75) pixels in region at least `min`,
        // and, with `vs` and `max`, at most `max` in vs. White sand or salt pass too.
        "colour_white" => {
            let white = |region: &str| -> Result<f32> {
                let v = colour_values(c, region)?;
                Ok(
                    v.iter().filter(|p| p[0].min(p[1]).min(p[2]) > 0.75).count() as f32
                        / v.len() as f32,
                )
            };
            let region = need(spec.region.as_deref(), "region", kind)?;
            let a = white(region)?;
            let (p1, d1) = ge(
                a,
                need(spec.min, "min", kind)?,
                &format!("white share in {region}"),
            );
            match (spec.vs.as_deref(), spec.max) {
                (Some(vs), Some(max)) => {
                    let b = white(vs)?;
                    let (p2, d2) = le(b, max, &format!("white share in {vs}"));
                    Ok((p1 && p2, format!("{d1}; {d2}")))
                }
                _ => Ok((p1, d1)),
            }
        }
        // Among steep cells (over 15 degrees) the white share on north-facing ones minus that
        // on south-facing ones, and snow must exist (at least 5 % of north-facing cells).
        "snow_aspect" => {
            let (w, h) = (c.w as usize, c.h as usize);
            if cooked.height.w as usize != w || cooked.height.h as usize != h {
                bail!("colour and height cooks differ in size");
            }
            let cell = cooked.height.extent.size_m[0] / w as f32;
            let at = |x: isize, y: isize| cooked.height.get_clamped(x as i64, y as i64);
            let (mut north, mut south) = ((0usize, 0usize), (0usize, 0usize));
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    let (xi, yi) = (x as isize, y as isize);
                    let gx = (at(xi + 1, yi) - at(xi - 1, yi)) / (2.0 * cell);
                    let gy = (at(xi, yi + 1) - at(xi, yi - 1)) / (2.0 * cell);
                    let g = (gx * gx + gy * gy).sqrt();
                    if g < 0.27 {
                        continue;
                    }
                    let p = c.data[y * w + x];
                    let white = p[0].min(p[1]).min(p[2]) > 0.75;
                    // Height rising towards +y (south) means the face looks north.
                    let facing = gy / g;
                    let bucket = if facing > 0.5 {
                        &mut north
                    } else if facing < -0.5 {
                        &mut south
                    } else {
                        continue;
                    };
                    bucket.0 += 1;
                    bucket.1 += white as usize;
                }
            }
            if north.0 == 0 || south.0 == 0 {
                bail!("no steep north or south facing slopes to judge");
            }
            let (nf, sf) = (
                north.1 as f32 / north.0 as f32,
                south.1 as f32 / south.0 as f32,
            );
            let min = need(spec.min, "min", kind)?;
            Ok((
                nf - sf >= min && nf >= 0.05,
                format!(
                    "snow on steep north faces {nf:.2}, on south faces {sf:.2} (needs gap ≥ {min:.2} and north ≥ 0.05)"
                ),
            ))
        }
        _ => bail!("unknown check kind {kind}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    const N: u32 = 129;

    fn ext() -> Extent {
        Extent::square(4096.0)
    }

    /// A height field from a function of (u, v), in metres.
    fn field(f: impl Fn(f32, f32) -> f32 + Sync) -> Field {
        Field::from_fn(N, N, ext(), |x, y| {
            f((x as f32 + 0.5) / N as f32, (y as f32 + 0.5) / N as f32)
        })
    }

    fn colour(f: impl Fn(f32, f32) -> [f32; 3]) -> ColourField {
        let mut c = ColourField::new(N, N, ext());
        for y in 0..N {
            for x in 0..N {
                let p = f((x as f32 + 0.5) / N as f32, (y as f32 + 0.5) / N as f32);
                c.data[(y * N + x) as usize] = [p[0], p[1], p[2], 1.0];
            }
        }
        c
    }

    fn spec(kind: &str) -> CheckSpec {
        CheckSpec {
            kind: kind.into(),
            ..Default::default()
        }
    }

    fn run(s: &CheckSpec, h: &Field, c: Option<&ColourField>) -> CheckResult {
        let g = Graph::new();
        run_check(
            s,
            &g,
            NodeId(1),
            &Cooked {
                height: h,
                colour: c,
            },
        )
    }

    fn dist_centre(u: f32, v: f32) -> f32 {
        ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt()
    }

    /// Tall edges, a crater bowl with a rim in the middle.
    fn crater_with_ranges(u: f32, v: f32) -> f32 {
        let edge = (u - 0.5).abs().max((v - 0.5).abs());
        let range = ((edge - 0.3).max(0.0) / 0.2).min(1.0) * 1000.0;
        let r = dist_centre(u, v);
        let bowl = if r < 0.1 {
            -300.0
        } else if r < 0.25 {
            200.0
        } else {
            0.0
        };
        range + bowl
    }

    #[test]
    fn the_shipped_briefs_parse_and_every_check_kind_is_known() {
        let briefs = layout_briefs().unwrap();
        assert_eq!(briefs.len(), 30);
        assert!(
            briefs
                .iter()
                .any(|b| b.id == "crater-centre" && b.text.contains("massive crater"))
        );
        let known = [
            "has_node",
            "colour_region_differs",
            "colour_warm",
            "snow_aspect",
            "edges_higher",
            "bowl_centre",
            "centre_higher",
            "centre_flat",
            "frame_low",
            "side_lower",
            "peak_at",
            "region_lower",
            "band_lower",
            "band_higher",
            "diag_channel",
            "terraced",
            "rougher",
            "region_higher",
            "relief_m",
            "high_fraction",
            "colour_white",
        ];
        let mut ids = std::collections::BTreeSet::new();
        for b in &briefs {
            assert!(ids.insert(b.id.clone()), "duplicate id {}", b.id);
            assert!(!b.checks.is_empty(), "{} has no checks", b.id);
            for c in &b.checks {
                assert!(known.contains(&c.kind.as_str()), "{}: {}", b.id, c.kind);
            }
        }
    }

    #[test]
    fn edges_higher_and_bowl_centre_pass_on_a_crater_ringed_by_ranges_and_fail_on_a_plain() {
        let good = field(crater_with_ranges);
        let flat_plain = field(|u, v| 30.0 * (u * 7.0).sin() * (v * 5.0).cos());
        let mut e = spec("edges_higher");
        e.min = Some(0.1);
        assert!(run(&e, &good, None).pass, "{:?}", run(&e, &good, None));
        assert!(!run(&e, &flat_plain, None).pass);
        let mut b = spec("bowl_centre");
        b.min = Some(0.1);
        assert!(run(&b, &good, None).pass, "{:?}", run(&b, &good, None));
        // A single mountain in the middle is the opposite of a bowl.
        let mountain = field(|u, v| 1000.0 * (1.0 - dist_centre(u, v) * 2.0).max(0.0));
        assert!(!run(&b, &mountain, None).pass);
    }

    #[test]
    fn edges_higher_reports_the_weakest_side() {
        // Ranges on three sides only: the west edge is flat.
        let f = field(|u, v| {
            let side = (v < 0.15) || (v > 0.85) || (u > 0.85);
            if side { 1000.0 } else { 0.0 }
        });
        let mut e = spec("edges_higher");
        e.min = Some(0.1);
        let r = run(&e, &f, None);
        assert!(!r.pass && r.detail.contains("west"), "{r:?}");
    }

    #[test]
    fn centre_higher_flat_and_frame_checks() {
        let mesa = field(|u, v| if dist_centre(u, v) < 0.2 { 500.0 } else { 0.0 });
        let cone = field(|u, v| 500.0 * (1.0 - dist_centre(u, v) * 4.0).max(0.0));
        let mut h = spec("centre_higher");
        h.min = Some(0.3);
        assert!(run(&h, &mesa, None).pass);
        let mut flat = spec("centre_flat");
        flat.max = Some(0.06);
        assert!(run(&flat, &mesa, None).pass);
        assert!(!run(&flat, &cone, None).pass);
        let mut low = spec("frame_low");
        low.max = Some(0.25);
        assert!(run(&low, &mesa, None).pass);
        let hills = field(|u, v| 400.0 + 300.0 * (u * 9.0).sin() * (v * 9.0).sin());
        assert!(!run(&low, &hills, None).pass);
    }

    #[test]
    fn a_flat_cook_fails_every_height_check_with_a_reason() {
        let f = field(|_, _| 100.0);
        let mut b = spec("bowl_centre");
        b.min = Some(0.1);
        let r = run(&b, &f, None);
        assert!(!r.pass && r.detail.contains("flat"), "{r:?}");
    }

    #[test]
    fn side_and_peak_checks_follow_compass_directions() {
        // Sea along the north edge, land rising to the south.
        let coast = field(|_, v| v * 800.0);
        let mut s = spec("side_lower");
        s.side = Some("north".into());
        s.min = Some(0.3);
        assert!(run(&s, &coast, None).pass);
        s.side = Some("south".into());
        assert!(!run(&s, &coast, None).pass);
        // A volcano at the east end of an island.
        let island = field(|u, v| {
            let r = dist_centre(u, v);
            let land = if r < 0.3 { 200.0 } else { 0.0 };
            let cone =
                900.0 * (1.0 - ((u - 0.72).powi(2) + (v - 0.5).powi(2)).sqrt() * 8.0).max(0.0);
            land + cone
        });
        let mut p = spec("peak_at");
        p.side = Some("east".into());
        assert!(run(&p, &island, None).pass, "{:?}", run(&p, &island, None));
        p.side = Some("west".into());
        assert!(!run(&p, &island, None).pass);
    }

    #[test]
    fn region_lower_finds_the_south_west_lake() {
        let lake = field(|u, v| {
            if (u - 0.2).powi(2) + (v - 0.8).powi(2) < 0.01 {
                0.0
            } else {
                300.0 + 50.0 * u
            }
        });
        let mut r = spec("region_lower");
        r.region = Some("sw".into());
        r.min = Some(0.1);
        assert!(run(&r, &lake, None).pass, "{:?}", run(&r, &lake, None));
        r.region = Some("ne".into());
        assert!(!run(&r, &lake, None).pass);
    }

    #[test]
    fn bands_find_a_canyon_across_the_middle_and_two_ridges_with_a_valley() {
        let canyon = field(|u, v| {
            if (v - 0.5).abs() < 0.03 {
                0.0
            } else {
                600.0 + 20.0 * u
            }
        });
        let mut b = spec("band_lower");
        b.axis = Some("y".into());
        b.stat = Some("min".into());
        b.min = Some(0.15);
        b.continuity = Some(0.8);
        assert!(run(&b, &canyon, None).pass, "{:?}", run(&b, &canyon, None));
        // The same canyon turned north to south is not an east-west one.
        let turned = field(|u, v| {
            if (u - 0.5).abs() < 0.03 {
                0.0
            } else {
                600.0 + 20.0 * v
            }
        });
        assert!(!run(&b, &turned, None).pass);
        // A pit in one place is not a canyon: continuity catches it.
        let pit = field(|u, v| {
            if (v - 0.5).abs() < 0.03 && u < 0.2 {
                0.0
            } else {
                600.0
            }
        });
        assert!(!run(&b, &pit, None).pass, "{:?}", run(&b, &pit, None));
        let twin = field(|u, _| {
            if (u - 0.2).abs() < 0.08 || (u - 0.8).abs() < 0.08 {
                1000.0
            } else {
                100.0
            }
        });
        let mut t = spec("band_lower");
        t.axis = Some("x".into());
        t.min = Some(0.15);
        assert!(run(&t, &twin, None).pass, "{:?}", run(&t, &twin, None));
        // A single central ridge is the opposite: band_higher passes, band_lower fails.
        let ridge = field(|u, _| {
            if (u - 0.5).abs() < 0.08 {
                1000.0
            } else {
                100.0
            }
        });
        assert!(!run(&t, &ridge, None).pass);
        let mut hi = spec("band_higher");
        hi.axis = Some("x".into());
        hi.min = Some(0.1);
        assert!(run(&hi, &ridge, None).pass);
    }

    #[test]
    fn a_river_valley_must_run_the_right_diagonal_and_downhill() {
        let valley = |flip: bool| {
            field(move |u, v| {
                let (a, b) = if flip { (u, 1.0 - v) } else { (u, v) };
                let across = (a - b).abs() / std::f32::consts::SQRT_2;
                let along = 400.0 * (1.0 - (a + b) / 2.0); // high in the north-west
                along + if across < 0.04 { 0.0 } else { 300.0 }
            })
        };
        let mut c = spec("diag_channel");
        c.min = Some(0.04);
        c.slope_min = Some(0.02);
        assert!(
            run(&c, &valley(false), None).pass,
            "{:?}",
            run(&c, &valley(false), None)
        );
        // North-east to south-west is the wrong diagonal.
        assert!(!run(&c, &valley(true), None).pass);
        // Right diagonal, but flowing uphill (low in the north-west).
        let uphill = field(|u, v| {
            let across = (u - v).abs() / std::f32::consts::SQRT_2;
            400.0 * (u + v) / 2.0 + if across < 0.04 { 0.0 } else { 300.0 }
        });
        assert!(!run(&c, &uphill, None).pass);
    }

    #[test]
    fn terraces_and_dunes_are_judged_against_the_other_side() {
        let stepped = field(|u, v| {
            let base = 600.0 * (u * 0.7 + v * 0.3);
            if u > 0.5 {
                (base / 80.0).floor() * 80.0
            } else {
                base
            }
        });
        let mut t = spec("terraced");
        t.region = Some("east".into());
        t.vs = Some("west".into());
        t.ratio = Some(1.3);
        assert!(
            run(&t, &stepped, None).pass,
            "{:?}",
            run(&t, &stepped, None)
        );
        let smooth = field(|u, v| 600.0 * (u * 0.7 + v * 0.3));
        assert!(!run(&t, &smooth, None).pass);
        let dunes = field(|u, v| {
            let ridge = 800.0 * (1.0 - ((u - 0.5) * 8.0).abs()).max(0.0);
            ridge
                + if u > 0.6 {
                    40.0 * (u * 90.0 + v * 20.0).sin()
                } else {
                    0.0
                }
        });
        let mut r = spec("rougher");
        r.region = Some("east".into());
        r.vs = Some("west".into());
        r.ratio = Some(1.5);
        assert!(run(&r, &dunes, None).pass, "{:?}", run(&r, &dunes, None));
        let both = field(|u, v| 40.0 * (u * 90.0 + v * 20.0).sin() + 800.0 * u);
        assert!(!run(&r, &both, None).pass);
    }

    #[test]
    fn colour_checks_need_a_colour_and_tell_lava_from_green() {
        let h = field(crater_with_ranges);
        let lava = colour(|u, v| {
            if dist_centre(u, v) < 0.12 {
                [0.8, 0.2, 0.05]
            } else {
                [0.2, 0.5, 0.2]
            }
        });
        let all_volcanic = colour(|_, _| [0.8, 0.2, 0.05]);
        let green = colour(|_, _| [0.2, 0.5, 0.2]);
        let mut d = spec("colour_region_differs");
        d.region = Some("centre".into());
        d.vs = Some("frame".into());
        d.min = Some(0.15);
        let mut w = spec("colour_warm");
        w.region = Some("centre".into());
        w.min = Some(0.08);
        assert!(run(&d, &h, Some(&lava)).pass && run(&w, &h, Some(&lava)).pass);
        // A global volcanic biome is warm everywhere: warm passes, "differs" catches it.
        assert!(run(&w, &h, Some(&all_volcanic)).pass);
        assert!(!run(&d, &h, Some(&all_volcanic)).pass);
        assert!(!run(&w, &h, Some(&green)).pass);
        let none = run(&d, &h, None);
        assert!(!none.pass && none.detail.contains("no colour"), "{none:?}");
    }

    #[test]
    fn snow_must_sit_on_the_north_faces_only() {
        // Ridges running east-west: the north face rises towards the south (height grows
        // with v on the first half of each wave).
        let h = field(|_, v| 900.0 * (v * 12.0 * std::f32::consts::PI).sin());
        let snow_on = |north: bool| {
            colour(move |_, v| {
                let slope = (v * 12.0 * std::f32::consts::PI).cos(); // d height / d v
                let white = if north { slope > 0.0 } else { slope < 0.0 };
                if white {
                    [0.95, 0.95, 0.95]
                } else {
                    [0.4, 0.35, 0.3]
                }
            })
        };
        let mut s = spec("snow_aspect");
        s.min = Some(0.15);
        assert!(
            run(&s, &h, Some(&snow_on(true))).pass,
            "{:?}",
            run(&s, &h, Some(&snow_on(true)))
        );
        assert!(!run(&s, &h, Some(&snow_on(false))).pass);
        let everywhere = colour(|_, _| [0.95, 0.95, 0.95]);
        assert!(!run(&s, &h, Some(&everywhere)).pass);
    }

    #[test]
    fn region_higher_and_quadrant_peaks_place_features_by_corner() {
        // A peak in the north-east, a second in the south-west.
        let twin = field(|u, v| {
            let p = |cu: f32, cv: f32| {
                1000.0 * (1.0 - ((u - cu).powi(2) + (v - cv).powi(2)).sqrt() * 5.0).max(0.0)
            };
            p(0.8, 0.2) + 0.9 * p(0.2, 0.8)
        });
        let mut r = spec("region_higher");
        r.region = Some("ne".into());
        r.vs = Some("se".into());
        r.min = Some(0.2);
        assert!(run(&r, &twin, None).pass, "{:?}", run(&r, &twin, None));
        r.region = Some("nw".into());
        assert!(!run(&r, &twin, None).pass);
        let mut p = spec("peak_at");
        p.side = Some("ne".into());
        assert!(run(&p, &twin, None).pass, "{:?}", run(&p, &twin, None));
        p.side = Some("sw".into());
        assert!(
            !run(&p, &twin, None).pass,
            "the north-east peak is the taller"
        );
        p.side = Some("middle".into());
        assert!(!run(&p, &twin, None).pass);
    }

    #[test]
    fn relief_and_high_fraction_judge_scale_words() {
        let massive = field(|u, _| 2500.0 * u);
        let small = field(|u, v| 80.0 * (u * 20.0).sin() * (v * 17.0).cos());
        let mut big = spec("relief_m");
        big.min = Some(2000.0);
        assert!(run(&big, &massive, None).pass);
        assert!(!run(&big, &small, None).pass);
        let mut low = spec("relief_m");
        low.max = Some(250.0);
        assert!(run(&low, &small, None).pass && !run(&low, &massive, None).pass);
        assert!(
            !run(&spec("relief_m"), &small, None).pass,
            "needs min or max"
        );
        // A plateau over most of the map against a small central hill.
        let plateau = field(|u, v| if dist_centre(u, v) < 0.45 { 800.0 } else { 0.0 });
        let hill = field(|u, v| 300.0 * (1.0 - dist_centre(u, v) * 8.0).max(0.0));
        let mut wide = spec("high_fraction");
        wide.min = Some(0.45);
        assert!(run(&wide, &plateau, None).pass && !run(&wide, &hill, None).pass);
        let mut narrow = spec("high_fraction");
        narrow.max = Some(0.15);
        assert!(run(&narrow, &hill, None).pass && !run(&narrow, &plateau, None).pass);
    }

    #[test]
    fn colour_white_finds_snow_in_the_north_only() {
        let h = field(|u, v| 500.0 * (u * 9.0).sin() * (v * 7.0).cos());
        let north_snow = colour(|_, v| {
            if v < 0.33 {
                [0.95, 0.95, 0.97]
            } else {
                [0.45, 0.4, 0.35]
            }
        });
        let everywhere = colour(|_, _| [0.95, 0.95, 0.97]);
        let mut s = spec("colour_white");
        s.region = Some("north".into());
        s.min = Some(0.10);
        s.vs = Some("south".into());
        s.max = Some(0.05);
        assert!(run(&s, &h, Some(&north_snow)).pass);
        assert!(
            !run(&s, &h, Some(&everywhere)).pass,
            "snow in the south too"
        );
        assert!(!run(&s, &h, None).pass, "no colour node");
    }

    #[test]
    fn has_node_counts_only_nodes_that_feed_the_result() {
        let mut g = Graph::new();
        let a = g.add_node("terrace", Default::default(), [0.0; 2]);
        let b = g.add_node("plane", Default::default(), [0.0; 2]);
        let c = g.add_node("dunes", Default::default(), [0.0; 2]);
        g.connect(
            tir_core::PinRef { node: b, pin: 0 },
            tir_core::PinRef { node: a, pin: 0 },
        )
        .unwrap();
        let f = field(|_, _| 0.0);
        let cooked = Cooked {
            height: &f,
            colour: None,
        };
        let mut s = spec("has_node");
        s.any = vec!["terrace".into()];
        assert!(run_check(&s, &g, a, &cooked).pass);
        // dunes exists but is not wired to the result.
        s.any = vec!["dunes".into()];
        assert!(!run_check(&s, &g, a, &cooked).pass);
        assert_eq!(dangling_nodes(&g, a, |_| false), vec![c]);
        // A colour node that takes the terrain as input is a legitimate second sink.
        let paint = g.add_node("surface_colour", Default::default(), [0.0; 2]);
        g.connect(
            tir_core::PinRef { node: a, pin: 0 },
            tir_core::PinRef {
                node: paint,
                pin: 0,
            },
        )
        .unwrap();
        assert_eq!(dangling_nodes(&g, a, |t| t == "surface_colour"), vec![c]);
        assert_eq!(dangling_nodes(&g, a, |_| false), vec![c, paint]);
    }
}
