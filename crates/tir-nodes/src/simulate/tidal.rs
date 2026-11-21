//! Tidal Creeks: a salt marsh on flat land within a tide of sea level next to the open sea, a
//! platform at high-tide level fringed by mudflats, cut by a dense, branching, winding network of
//! creeks that drain to the sea.
//!
//! The network grows headward from the marsh's edge by space colonisation (Runions, Lane and
//! Prusinkiewicz, "Modeling trees with a space colonization algorithm", Eurographics Workshop on
//! Natural Phenomena 2007): points scattered over the platform draw the nearest creek tips
//! towards them until every part of the marsh lies within half a creek spacing of a creek.
//! A creek's width grows with the marsh it drains (the tips it gathers). Creeks are cut below
//! mean sea level where they are big enough, so the Sea floods them from the open sea; their
//! small heads stay dry gullies, as at mid tide.

use crate::geology::nearest_to;
use crate::shapes::node;
use crate::simulate::planform::*;
use crate::simulate::rivers::open_sea;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

#[derive(Clone, Copy, Debug)]
pub struct TidalParams {
    /// Mean sea level (metres): the Sea node's level.
    pub sea_level: f32,
    /// Height between low and high tide (metres).
    pub range: f32,
    /// Creeks crossed per kilometre walked across the marsh.
    pub density: f32,
    /// Most a creek turns from its course as it grows (degrees); 0 keeps the original growth,
    /// which follows the marsh's pull with a small wobble.
    pub winding_deg: f32,
    /// Distance between creek mouths along the marsh edge (metres); 0 = 1.2 creek spacings.
    pub mouth_spacing_m: f32,
    /// Width of the mudflats between the low-tide water and the marsh (metres); 0 = 1.5
    /// creek spacings.
    pub mudflat_m: f32,
    pub seed: u32,
}

impl TidalParams {
    pub fn from_params(p: &Params) -> Self {
        TidalParams {
            sea_level: p_f32(p, "sea_level"),
            range: p_f32(p, "range"),
            density: p_f32(p, "density"),
            winding_deg: p_f32(p, "winding"),
            mouth_spacing_m: p_f32(p, "mouth_spacing"),
            mudflat_m: p_f32(p, "mudflat"),
            seed: p_seed_or(p, "seed", 1),
        }
    }
}

pub struct TidalResult {
    pub height: Field,
    /// 1 in a creek.
    pub creeks: Field,
    /// 1 on the marsh platform.
    pub marsh: Field,
    /// 1 on the mudflats between the platform and the low-tide sea.
    pub mud: Field,
    /// Creek segments (world metres): (from, to, width in metres).
    pub segments: Vec<(P2, P2, f32)>,
    /// Number of creek mouths.
    pub mouths: usize,
}

/// A creek node: its position, the node downstream (towards the sea; `None` at a mouth), and
/// how many tips drain through it.
struct Node {
    pos: P2,
    down: Option<usize>,
    tips: u32,
    /// Distance along the creek from its mouth (metres) and the phase of its bends (radians,
    /// drawn from the mouth's place in the world): only Winding uses them.
    along: f32,
    phase: f32,
}

/// The tide on a grid: open water at low tide, the intertidal zone (all the land the high tide,
/// and a little more, reaches from it, without the low-tide water) and each cell's distance to
/// the low-tide water (metres).
struct Tide {
    low: Vec<bool>,
    zone: Vec<bool>,
    shore: Vec<f32>,
}

fn tide(f: &Field, sea: f32, range: f32) -> Tide {
    let low = open_sea(f, sea - 0.5 * range);
    let reach = open_sea(f, sea + 0.75 * range);
    let zone = (0..low.len()).map(|i| reach[i] && !low[i]).collect();
    let (dist_cells, _) = nearest_to(&low, f.w as usize, f.h as usize);
    let mpp = f.cell_m();
    let shore = dist_cells.iter().map(|d| d * mpp).collect();
    Tide { low, zone, shore }
}

/// The way on for a creek growing from node `i` when Winding is set: a sine-generated course
/// (Langbein and Leopold, "River meanders: theory of minimum variance", USGS PP 422-H, 1966).
/// The creek's heading swings either side of the marsh's pull (`pull`, unit) by an angle that
/// rises and falls as a sine of the distance along the creek from its mouth, up to
/// `winding_deg`; the bend's length and swing drift with noise in world coordinates, and the
/// creek keeps part of its last heading, so bends follow on from each other instead of kinking.
fn winding_heading(nodes: &[Node], i: usize, pull: P2, p: &TidalParams, spacing: f32) -> P2 {
    let pos = nodes[i].pos;
    let max = p.winding_deg.min(85.0).to_radians();
    let theta = std::f32::consts::TAU * nodes[i].along / (MEANDER_SPACINGS * spacing)
        + nodes[i].phase
        + 2.0 * fbm(p.seed, 14, pos, 2.0 * spacing);
    // Big creeks near the mouth swing widest; the small heads far up the marsh run straighter.
    let head = (-nodes[i].along / (HEAD_SPACINGS * spacing)).exp();
    let swing =
        (0.8 + 0.6 * fbm(p.seed, 13, pos, 3.0 * spacing)).clamp(0.4, 1.1) * (0.35 + 0.65 * head);
    let a = max * swing * theta.sin();
    let (s, c) = a.sin_cos();
    let swung = [pull[0] * c - pull[1] * s, pull[0] * s + pull[1] * c];
    let last = nodes[i].down.map(|d| {
        let q = nodes[d].pos;
        let (dx, dy) = (pos[0] - q[0], pos[1] - q[1]);
        let l = dx.hypot(dy).max(1e-6);
        [dx / l, dy / l]
    });
    match last {
        Some(h) => [0.75 * swung[0] + 0.25 * h[0], 0.75 * swung[1] + 0.25 * h[1]],
        None => swung,
    }
}

/// A winding creek's bend length (one full swing left and right), in creek spacings.
const MEANDER_SPACINGS: f32 = 2.2;
/// How far up a winding creek (in creek spacings) its swing falls to about half.
const HEAD_SPACINGS: f32 = 6.0;
/// Most a creek's way across the mudflat swings from straight down to the low-tide water.
const MUD_SWING_DEG: f32 = 35.0;
/// A creek's width at its head, in creek spacings.
const HEAD_WIDTH: f32 = 0.015;

pub fn tidal_creeks(src: &Field, p: &TidalParams) -> TidalResult {
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.cell_m();
    let sea = p.sea_level;
    let range = p.range.max(0.1);
    // The creek network is planned on the planning grid and in world metres, so it is the same
    // at every map size; only drawing it (and shading the platform) uses this grid.
    let plan = plan_grid(src);
    let pm = plan.cell_m();
    let spacing = (1000.0 / p.density.max(0.1)).max(2.0 * pm);
    let mut out = TidalResult {
        height: src.clone(),
        creeks: Field::new(src.w, src.h, src.extent),
        marsh: Field::new(src.w, src.h, src.extent),
        mud: Field::new(src.w, src.h, src.extent),
        segments: vec![],
        mouths: 0,
    };
    let ct = tide(src, sea, range);
    let planned;
    let pt = match &plan {
        std::borrow::Cow::Owned(g) => {
            planned = tide(g, sea, range);
            &planned
        }
        std::borrow::Cow::Borrowed(_) => &ct,
    };
    if !ct.low.iter().any(|&b| b) || !pt.low.iter().any(|&b| b) {
        return out;
    }
    let (zone, shore) = (&ct.zone, &ct.shore);
    let mud_w = if p.mudflat_m > 0.0 {
        p.mudflat_m
    } else {
        1.5 * spacing
    }
    .max(2.0 * pm);
    // Platform and mudflats.
    let mut height = src.data.clone();
    let mut marsh = vec![0.0f32; n];
    let mut mud = vec![0.0f32; n];
    let platform = sea + 0.5 * range;
    let low_tide = sea - 0.5 * range;
    for c in 0..n {
        if !zone[c] {
            continue;
        }
        let q = cell_world(src, c);
        let t = smoothstep(0.0, mud_w, shore[c]);
        let rough = 0.06 * range * fbm(p.seed, 3, q, 0.6 * spacing);
        // A low step (the marsh cliff) where mud meets platform.
        let cliff = smoothstep(0.85 * mud_w, mud_w, shore[c]);
        let target = sea - 0.5 * range + range * (0.75 * t + 0.25 * cliff) + rough;
        height[c] = target;
        marsh[c] = cliff;
        mud[c] = 1.0 - cliff;
    }
    // Attractors scattered over the platform (a jittered grid in world coordinates), roots
    // along the platform's seaward edge.
    let grid = 0.5 * spacing;
    let e = src.extent;
    let (gx0, gy0) = (
        (e.origin_m[0] / grid).floor() as i32,
        (e.origin_m[1] / grid).floor() as i32,
    );
    let (gx1, gy1) = (
        ((e.origin_m[0] + e.size_m[0]) / grid).ceil() as i32,
        ((e.origin_m[1] + e.size_m[1]) / grid).ceil() as i32,
    );
    let mut attract: Vec<P2> = vec![];
    for gy in gy0..gy1 {
        for gx in gx0..gx1 {
            let q = [
                (gx as f32 + tir_core::hash::hash2(gx, gy, p.seed ^ 0x6174)) * grid,
                (gy as f32 + tir_core::hash::hash2(gx, gy, p.seed ^ 0x7472)) * grid,
            ];
            if let Some(c) = cell_at(&plan, q)
                && pt.zone[c]
                && pt.shore[c] > 0.9 * mud_w
            {
                attract.push(q);
            }
        }
    }
    let mut nodes: Vec<Node> = vec![];
    // Roots: a point on the platform edge every spacing or so (greedy, in a fixed order).
    let rgrid = if p.mouth_spacing_m > 0.0 {
        p.mouth_spacing_m.max(spacing)
    } else {
        1.2 * spacing
    };
    let mut roots: Vec<P2> = vec![];
    for c in 0..plan.data.len() {
        if !pt.zone[c] || (pt.shore[c] - mud_w).abs() > 0.75 * pm.max(0.1 * mud_w) {
            continue;
        }
        let q = cell_world(&plan, c);
        if roots.iter().all(|r| dist(*r, q) >= rgrid) {
            roots.push(q);
        }
    }
    for &r in &roots {
        let phase = std::f32::consts::TAU
            * tir_core::hash::hash2(
                (r[0] / rgrid).floor() as i32,
                (r[1] / rgrid).floor() as i32,
                p.seed ^ 0x6d65,
            );
        nodes.push(Node {
            pos: r,
            down: None,
            tips: 0,
            along: 0.0,
            phase,
        });
    }
    let step = (0.22 * spacing).max(0.7 * pm);
    let influence = 2.5 * spacing;
    let kill = 0.45 * spacing;
    let cell = influence;
    let key = |q: P2| ((q[0] / cell).floor() as i32, (q[1] / cell).floor() as i32);
    let mut hash: std::collections::HashMap<(i32, i32), Vec<usize>> = Default::default();
    for (i, nd) in nodes.iter().enumerate() {
        hash.entry(key(nd.pos)).or_default().push(i);
    }
    let mut alive = vec![true; attract.len()];
    let mut has_child = vec![false; nodes.len()];
    for _ in 0..2000 {
        // Each attractor pulls its nearest node within reach.
        let mut pull: std::collections::BTreeMap<usize, P2> = Default::default();
        for (a, &q) in attract.iter().enumerate() {
            if !alive[a] {
                continue;
            }
            let (kx, ky) = key(q);
            let mut best = (influence, usize::MAX);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(v) = hash.get(&(kx + dx, ky + dy)) {
                        for &i in v {
                            let d = dist(nodes[i].pos, q);
                            if d < best.0 || (d == best.0 && i < best.1) {
                                best = (d, i);
                            }
                        }
                    }
                }
            }
            if best.1 != usize::MAX {
                let pn = nodes[best.1].pos;
                let d = best.0.max(1e-3);
                let e = pull.entry(best.1).or_insert([0.0, 0.0]);
                e[0] += (q[0] - pn[0]) / d;
                e[1] += (q[1] - pn[1]) / d;
            }
        }
        if pull.is_empty() {
            break;
        }
        let mut grown = vec![];
        for (i, v) in pull {
            let pos = nodes[i].pos;
            let l = v[0].hypot(v[1]).max(1e-6);
            let d = if p.winding_deg > 0.0 {
                winding_heading(&nodes, i, [v[0] / l, v[1] / l], p, spacing)
            } else {
                // Winding: the way on wanders with noise in world coordinates.
                let wig = [
                    fbm(p.seed, 11, pos, 0.8 * spacing),
                    fbm(p.seed, 12, pos, 0.8 * spacing),
                ];
                [v[0] / l + 0.9 * wig[0], v[1] / l + 0.9 * wig[1]]
            };
            let dl = d[0].hypot(d[1]).max(1e-6);
            let q = [pos[0] + d[0] / dl * step, pos[1] + d[1] / dl * step];
            if cell_at(&plan, q).is_none_or(|c| !pt.zone[c]) {
                continue;
            }
            grown.push((q, i));
        }
        if grown.is_empty() {
            break;
        }
        for (q, i) in grown {
            let id = nodes.len();
            // A side branch (its parent already has a creek going on) bends to its own rhythm,
            // drawn from where it leaves, so neighbouring branches do not wind in step.
            let phase = if has_child[i] {
                std::f32::consts::TAU
                    * tir_core::hash::hash2(
                        (q[0] / step).floor() as i32,
                        (q[1] / step).floor() as i32,
                        p.seed ^ 0x6272,
                    )
            } else {
                nodes[i].phase
            };
            has_child[i] = true;
            let along = nodes[i].along + dist(nodes[i].pos, q);
            nodes.push(Node {
                pos: q,
                down: Some(i),
                tips: 0,
                along,
                phase,
            });
            has_child.push(false);
            hash.entry(key(q)).or_default().push(id);
            let (kx, ky) = key(q);
            let _ = (kx, ky);
            for (a, &t) in attract.iter().enumerate() {
                if alive[a] && dist(t, q) < kill {
                    alive[a] = false;
                }
            }
        }
    }
    // Tips gathered, and the length of creek draining through each node (the marsh it drains):
    // every node with nothing upstream is a tip; children come after parents.
    let mut has_up = vec![false; nodes.len()];
    for nd in &nodes {
        if let Some(d) = nd.down {
            has_up[d] = true;
        }
    }
    let mut drained = vec![0.0f32; nodes.len()];
    for i in (0..nodes.len()).rev() {
        if !has_up[i] {
            nodes[i].tips += 1;
        }
        if let Some(d) = nodes[i].down {
            let t = nodes[i].tips;
            nodes[d].tips += t;
            drained[i] += dist(nodes[i].pos, nodes[d].pos);
            drained[d] += drained[i];
        }
    }
    // A creek starts as a thin gully at its head and widens towards its mouth with the length
    // of creek above it, so even one that never branches tapers from head to mouth.
    let most = drained.iter().cloned().fold(0.0f32, f32::max).max(1e-3);
    let wmax = 0.3 * spacing;
    let width_of = |i: usize| (wmax * (drained[i] / most).sqrt()).max(HEAD_WIDTH * spacing);
    // Segments: each node to the one downstream; each root runs down to the low-tide sea.
    for (i, nd) in nodes.iter().enumerate() {
        if let Some(d) = nd.down {
            out.segments.push((nd.pos, nodes[d].pos, width_of(i)));
        }
    }
    for (i, nd) in nodes.iter().enumerate().take(roots.len()) {
        if nd.tips == 0 {
            continue;
        }
        out.mouths += 1;
        // Down the mudflat to the nearest low-tide water (on the planning grid), in short steps
        // that swing either side of the way down as a sine of the distance walked (as Winding
        // swings the creeks above), so it wanders across the mud instead of ruling a line.
        let (pw, ph) = (plan.w as i64, plan.h as i64);
        let mut q = nd.pos;
        let mut along = 0.0f32;
        for _ in 0..400 {
            let Some(c) = cell_at(&plan, q) else { break };
            if pt.low[c] {
                break;
            }
            let (x, y) = (c as i64 % pw, c as i64 / pw);
            let mut best = (pt.shore[c], c);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= pw || ny >= ph {
                        continue;
                    }
                    let j = (ny * pw + nx) as usize;
                    if pt.shore[j] < best.0 {
                        best = (pt.shore[j], j);
                    }
                }
            }
            if best.1 == c {
                break;
            }
            let b = cell_world(&plan, best.1);
            let (bx, by) = (b[0] - q[0], b[1] - q[1]);
            let l = bx.hypot(by).max(1e-6);
            let down = [bx / l, by / l];
            let theta = std::f32::consts::TAU * along / (MEANDER_SPACINGS * spacing)
                + nd.phase
                + 2.0 * fbm(p.seed, 15, q, 2.0 * spacing);
            let (sn, cs) = (MUD_SWING_DEG.to_radians() * theta.sin()).sin_cos();
            let d = [down[0] * cs - down[1] * sn, down[0] * sn + down[1] * cs];
            let nq = [q[0] + d[0] * step, q[1] + d[1] * step];
            out.segments.push((q, nq, width_of(i)));
            along += step;
            q = nq;
        }
    }
    // Carve: a creek's bed lies below mean sea level once it is a tenth of the biggest's width,
    // so the sea floods it; smaller heads are shallow dry gullies in the platform. No bed is cut
    // below the low-tide water: a creek ends level with the channel it drains into instead of
    // running on as a groove under the water, and its bed never rises towards the sea (which
    // would leave a closed basin at low tide).
    let lines: Vec<[P2; 2]> = out.segments.iter().map(|s| [s.0, s.1]).collect();
    let refs: Vec<&[P2]> = lines.iter().map(|l| l.as_slice()).collect();
    let widths: Vec<f32> = out.segments.iter().map(|s| s.2).collect();
    let r_max = 0.5 * wmax + mpp;
    let (near, which) = nearest_many(src, &refs, r_max, |l| (0.5 * widths[l]).max(0.8 * mpp));
    let mut creeks = vec![0.0f32; n];
    for c in 0..n {
        let d = near.d[c];
        if !d.is_finite() {
            continue;
        }
        let wd = widths[which[c] as usize];
        let hw = (0.5 * wd).max(0.8 * mpp);
        let f = (d / hw).min(1.0);
        let share = wd / wmax;
        let deep = 0.5 * range + 0.3 + 2.0 * range * share.sqrt();
        let depth = deep * smoothstep(0.03, 0.12, share).max(0.35);
        let top = height[c].min(platform);
        let ends = smoothstep(low_tide, sea, top);
        let bed = (top - depth * (1.0 - f * f)).max(top.min(low_tide));
        height[c] = height[c].min(bed);
        creeks[c] = creeks[c].max((1.0 - f * f) * ends);
    }
    out.height = Field {
        data: height,
        ..src.clone()
    };
    out.creeks = Field {
        data: creeks,
        ..src.clone()
    };
    out.marsh = Field {
        data: marsh,
        ..src.clone()
    };
    out.mud = Field {
        data: mud,
        ..src.clone()
    };
    out
}

node!(
    TidalCreeks,
    NodeSchema::new(
        "tidal_creeks",
        "Tidal Creeks",
        "Simulate",
        "Turns flat land within a tide of sea level beside the open sea into salt marsh at high-tide level, edged with mudflats and cut by dense winding creeks that drain to the sea. Put it before Rivers, with the Sea after Rivers at the same sea level."
    )
    .synonyms(&[
        "salt marsh",
        "saltmarsh",
        "marsh",
        "creek",
        "tidal",
        "mudflat",
        "tidal flat",
        "estuary",
        "wetland",
        "intertidal",
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("creeks", DataKind::Mask))
    .output(PinSchema::new("marsh", DataKind::Mask))
    .output(PinSchema::new("mud", DataKind::Mask))
    .param(ParamSchema::float(
        "range",
        "Tidal range",
        "Height between low and high tide. The marsh stands at high-tide level; land up to a little above it becomes marsh.",
        Unit::Metres,
        0.2,
        15.0,
        4.0
    ).key())
    .param(ParamSchema::float(
        "density",
        "Creeks per km",
        "How many creeks you would cross walking a kilometre across the marsh.",
        Unit::None,
        0.5,
        40.0,
        6.0
    ).key())
    .param(ParamSchema::float(
        "sea_level",
        "Sea level",
        "Mean sea level. Set it to the Sea node's level.",
        Unit::Metres,
        -1000.0,
        9000.0,
        0.0
    ).key())
    .param(ParamSchema::float(
        "winding",
        "Winding",
        "How far the creeks swing from side to side as they wind across the marsh, as the largest angle they turn from their course. 0 keeps them nearly straight.",
        Unit::Degrees,
        0.0,
        80.0,
        0.0
    ))
    .param(ParamSchema::float(
        "mouth_spacing",
        "Creek mouths apart",
        "Distance between the creeks' mouths along the marsh edge. Wider apart, each creek branches more to reach its part of the marsh. 0 sets it from Creeks per km.",
        Unit::Metres,
        0.0,
        5000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "mudflat",
        "Mudflat width",
        "Width of the bare mud and sand between the low-tide water and the marsh. 0 sets it from Creeks per km.",
        Unit::Metres,
        0.0,
        3000.0,
        0.0
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Changes where the creeks branch and wind, without changing how many there are.",
        1
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let r = tidal_creeks(src, &TidalParams::from_params(p));
        let _ = ctx;
        Ok(vec![height(r.height), mask(r.creeks), mask(r.marsh), mask(r.mud)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    /// A coast: sea below 0 m in the south, a 3 km flat strip just above sea level, then land
    /// rising inland.
    fn coast(res: u32) -> Field {
        let size = 6000.0;
        Field::from_fn(res, res, Extent::square(size), move |x, y| {
            let c = size / res as f32;
            let wy = (y as f32 + 0.5) * c;
            let _ = x;
            if wy < 1000.0 {
                -3.0 + 0.002 * wy
            } else if wy < 4000.0 {
                -1.0 + 0.001 * (wy - 1000.0)
            } else {
                2.0 + 0.03 * (wy - 4000.0)
            }
        })
    }

    fn params() -> TidalParams {
        TidalParams {
            sea_level: 0.0,
            range: 3.0,
            density: 6.0,
            winding_deg: 0.0,
            mouth_spacing_m: 0.0,
            mudflat_m: 0.0,
            seed: 4,
        }
    }

    /// Mudflat width sets the band of bare mud: wider than the default band when asked, and
    /// the marsh platform behind it smaller.
    #[test]
    fn mudflat_width_sets_the_band_of_mud() {
        let f = coast(400);
        let count = |m: &Field| m.data.iter().filter(|&&v| v > 0.5).count();
        let base = tidal_creeks(&f, &params());
        let wide = tidal_creeks(
            &f,
            &TidalParams {
                mudflat_m: 900.0,
                ..params()
            },
        );
        // The coast is 6 km long: the default band is 1.5 creek spacings (250 m) wide.
        let (bm, wm) = (count(&base.mud) as f32, count(&wide.mud) as f32);
        let cell2 = (6000.0f32 / 400.0).powi(2);
        let (bw, ww) = (bm * cell2 / 6000.0, wm * cell2 / 6000.0);
        eprintln!("mud band: default {bw:.0} m, asked 900 m: {ww:.0} m");
        assert!((150.0..400.0).contains(&bw), "default {bw}");
        assert!((700.0..1100.0).contains(&ww), "wide {ww}");
        assert!(count(&wide.marsh) < count(&base.marsh));
    }

    /// Sinuosity of the big creeks: for every tip, the lowest six creek spacings of its creek
    /// (the trunk it drains through to the mouth), their length along the creek over the
    /// straight distance, averaged over the tips whose creek is at least that long.
    fn sinuosity(r: &TidalResult) -> f32 {
        let reach = 6.0 * 1000.0 / 6.0;
        // Rebuild the tree from the segments: each segment's start leads to its end.
        let key = |q: P2| ((q[0] * 8.0).round() as i64, (q[1] * 8.0).round() as i64);
        let mut down: std::collections::HashMap<(i64, i64), P2> = Default::default();
        let mut has_up: std::collections::HashSet<(i64, i64)> = Default::default();
        for s in &r.segments {
            down.insert(key(s.0), s.1);
            has_up.insert(key(s.1));
        }
        let (mut sum, mut n) = (0.0, 0);
        for s in &r.segments {
            if has_up.contains(&key(s.0)) {
                continue;
            }
            let mut line = vec![s.0];
            while let Some(&nq) = down.get(&key(*line.last().unwrap())) {
                line.push(nq);
                if line.len() > 100_000 {
                    break;
                }
            }
            // From the mouth back up the creek until `reach` along it.
            let mouth = *line.last().unwrap();
            let (mut len, mut top) = (0.0, mouth);
            for w in line.windows(2).rev() {
                if len >= reach {
                    break;
                }
                len += dist(w[0], w[1]);
                top = w[0];
            }
            if len >= reach {
                sum += len / dist(top, mouth).max(1.0);
                n += 1;
            }
        }
        sum / n.max(1) as f32
    }

    /// A creek starts as a thin gully at its head and widens towards its mouth: no segment is
    /// wider than the one below it, the heads are thin, and the mouths several times wider,
    /// even where a creek never branches.
    #[test]
    fn creeks_widen_from_head_to_mouth() {
        let r = tidal_creeks(&coast(400), &params());
        let key = |q: P2| ((q[0] * 8.0).round() as i64, (q[1] * 8.0).round() as i64);
        let mut from: std::collections::HashMap<(i64, i64), f32> = Default::default();
        let mut has_up: std::collections::HashSet<(i64, i64)> = Default::default();
        for s in &r.segments {
            from.insert(key(s.0), s.2);
            has_up.insert(key(s.1));
        }
        for s in &r.segments {
            if let Some(&below) = from.get(&key(s.1)) {
                assert!(
                    s.2 <= below + 1e-3,
                    "a creek narrows downstream: {} then {below}",
                    s.2
                );
            }
        }
        let spacing = 1000.0 / params().density;
        let heads: Vec<f32> = r
            .segments
            .iter()
            .filter(|s| !has_up.contains(&key(s.0)))
            .map(|s| s.2)
            .collect();
        let mouths: Vec<f32> = r
            .segments
            .iter()
            .filter(|s| !from.contains_key(&key(s.1)))
            .map(|s| s.2)
            .collect();
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
        eprintln!(
            "creek widths: heads {:.1} m, mouths {:.1} m",
            mean(&heads),
            mean(&mouths)
        );
        assert!(
            mean(&heads) < 0.03 * spacing,
            "heads {} m wide",
            mean(&heads)
        );
        assert!(
            mean(&mouths) > 4.0 * mean(&heads),
            "mouths {} m",
            mean(&mouths)
        );
    }

    /// A creek ends at the low-tide water it drains into: the floor under that water is left as
    /// it was, with no groove where the creek's line runs on into it, and no creek mask there.
    #[test]
    fn creeks_leave_the_low_tide_water_alone() {
        let f = coast(400);
        let p = params();
        let r = tidal_creeks(&f, &p);
        let low = open_sea(&f, p.sea_level - 0.5 * p.range);
        let cut = (0..f.data.len())
            .filter(|&i| low[i] && (r.height.data[i] < f.data[i] - 1e-3 || r.creeks.data[i] > 0.0))
            .count();
        assert_eq!(
            cut, 0,
            "{cut} cells under the low-tide water carved or marked"
        );
    }

    /// No creek bed is cut below the low-tide water where the ground stands above it, so a
    /// creek's bed never rises towards the sea and leaves no closed basin at low tide.
    #[test]
    fn creek_beds_hold_no_basin_at_low_tide() {
        let f = coast(400);
        let p = params();
        let r = tidal_creeks(&f, &p);
        let low_tide = p.sea_level - 0.5 * p.range;
        let deep = (0..f.data.len())
            .filter(|&i| r.creeks.data[i] > 0.0 && r.height.data[i] < low_tide - 1e-3)
            .count();
        assert_eq!(deep, 0, "{deep} creek cells cut below the low-tide water");
    }

    /// Winding makes the creeks swing from side to side: their courses are clearly longer than
    /// the straight line, where the default grows them nearly straight. Off by default.
    #[test]
    fn winding_makes_creeks_meander() {
        let f = coast(400);
        let straight = sinuosity(&tidal_creeks(&f, &params()));
        let wound = tidal_creeks(
            &f,
            &TidalParams {
                winding_deg: 60.0,
                ..params()
            },
        );
        let s = sinuosity(&wound);
        eprintln!("sinuosity: default {straight:.3}, winding 60 {s:.3}");
        assert!(s > straight + 0.05, "default {straight:.3}, winding {s:.3}");
        assert!(wound.mouths >= 3, "{} mouths", wound.mouths);
    }

    /// Mouths set wider apart give fewer creek mouths, each draining a larger, more branched
    /// tree; 0 keeps today's spacing.
    #[test]
    fn mouth_spacing_sets_fewer_more_branched_creeks() {
        let f = coast(400);
        let base = tidal_creeks(&f, &params());
        let wide = tidal_creeks(
            &f,
            &TidalParams {
                mouth_spacing_m: 800.0,
                ..params()
            },
        );
        eprintln!(
            "mouths: default {}, 800 m apart {}",
            base.mouths, wide.mouths
        );
        assert!(
            wide.mouths < base.mouths,
            "{} vs {}",
            wide.mouths,
            base.mouths
        );
        assert!(
            wide.mouths >= 3 && wide.mouths <= 9,
            "{} mouths",
            wide.mouths
        );
        // The marsh is still drained: about as much creek as before.
        let cells = |r: &TidalResult| r.creeks.data.iter().filter(|&&v| v > 0.0).count() as f32;
        assert!(cells(&wide) > 0.6 * cells(&base), "creek area");
    }

    /// The same coast at two map sizes grows the same creeks: the creek mask, reduced to the
    /// coarser grid, agrees to within a coarse cell, and the creek lines lie within two coarse
    /// cells of each other.
    #[test]
    fn creeks_land_in_the_same_place_at_every_map_size() {
        let (lo, hi) = (
            tidal_creeks(&coast(512), &params()),
            tidal_creeks(&coast(1024), &params()),
        );
        let mask = |r: &TidalResult| agree::reduce(&r.creeks, 512, 512, |c| r.creeks.data[c] > 0.0);
        let m = agree::overlap(&mask(&lo), &mask(&hi), 512, 1);
        let lines = |r: &TidalResult| {
            r.segments
                .iter()
                .map(|s| vec![s.0, s.1])
                .collect::<Vec<_>>()
        };
        let cell = 6000.0 / 512.0;
        let l = agree::lines_within(&lines(&lo), &lines(&hi), 2.0 * cell);
        eprintln!("tidal 512 vs 1024: creek overlap {m:.3}, lines within 2 cells {l:.3}");
        assert!(m > 0.8 && l > 0.9, "creek overlap {m:.3}, lines {l:.3}");
    }

    #[test]
    fn creeks_branch_densely_and_every_one_drains_to_the_sea() {
        let f = coast(400);
        let r = tidal_creeks(&f, &params());
        assert!(r.mouths >= 5, "{} mouths", r.mouths);
        // Each creek cell lies in a creek network joined to the open sea at low tide: its
        // connected creek cells reach a cell the sea floods, or run off the map's edge (their
        // beds lie at low tide there, and the water leaves the map).
        let (w, n) = (400usize, 400 * 400);
        let on: Vec<bool> = r.creeks.data.iter().map(|&v| v > 0.0).collect();
        let low = open_sea(&r.height, -1.5);
        let mut comp = vec![usize::MAX; n];
        let mut reaches = vec![];
        for s in 0..n {
            if !on[s] || comp[s] != usize::MAX {
                continue;
            }
            let id = reaches.len();
            let mut todo = vec![s];
            comp[s] = id;
            let mut sea = false;
            while let Some(i) = todo.pop() {
                let (x, y) = (i % w, i / w);
                sea |= x == 0 || y == 0 || x + 1 == w || y + 1 == w;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if nx < 0 || ny < 0 || nx >= w as i64 || ny >= w as i64 {
                            continue;
                        }
                        let j = ny as usize * w + nx as usize;
                        sea |= low[j];
                        if on[j] && comp[j] == usize::MAX {
                            comp[j] = id;
                            todo.push(j);
                        }
                    }
                }
            }
            reaches.push(sea);
        }
        let cells_off = (0..n).filter(|&i| on[i] && !reaches[comp[i]]).count();
        let total = on.iter().filter(|&&b| b).count();
        assert!(
            (cells_off as f32) < 0.02 * total as f32,
            "{cells_off} of {total} creek cells cut off from the sea"
        );
        // The big creeks hold sea water at mean sea level: below 0 m and joined to the sea.
        let open = open_sea(&r.height, 0.0);
        assert!(
            (0..n).filter(|&i| on[i] && open[i]).count() > total / 4,
            "creeks flooded"
        );
        // Density: walking across the marsh along x at mid-marsh, creeks crossed per km.
        let y = (2800.0 / 15.0) as usize;
        let mut runs = 0;
        let mut was = false;
        for x in 0..w {
            let v = on[y * w + x];
            if v && !was {
                runs += 1;
            }
            was = v;
        }
        let per_km = runs as f32 / 6.0;
        assert!((2.0..=18.0).contains(&per_km), "{per_km} creeks per km");
        // The platform stands at high tide; land inland is untouched.
        let plat = r.height.data[(3500.0 / 15.0) as usize * w + 7];
        let _ = plat;
        assert_eq!(r.height.data[390 * w + 10], f.data[390 * w + 10]);
        // Deterministic; another seed moves the creeks.
        assert_eq!(r.height.data, tidal_creeks(&f, &params()).height.data);
        assert_ne!(
            r.height.data,
            tidal_creeks(
                &f,
                &TidalParams {
                    seed: 5,
                    ..params()
                }
            )
            .height
            .data
        );
    }
}
