//! Channel splitting: Braided River (several shallow channels weaving between gravel bars down
//! a steep, wide valley floor) and Delta (a river splitting again and again into distributaries
//! across a low lobe of its own deposits where it meets the sea).
//!
//! Like Meanders, these nodes only shape the ground and go before Rivers. A delta's channels are
//! cut below sea level all the way from its apex, so the Sea floods them from the open sea: flat
//! water at its level, as a real delta's channels are near the coast. A braided river's side
//! channels carry their own water (the Water output, for Rivers' Water input), falling with the
//! valley floor so it never runs uphill.

use crate::shapes::node;
use crate::simulate::planform::*;
use crate::simulate::rivers::{Guide, NO_WATER, open_sea};
use crate::util::*;
use std::f32::consts::TAU;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

/// A river's valley line from a stem's cells: points every `step` metres smoothed over `sigma`
/// metres, the floor under it (the filled ground, never rising downstream), distance along it
/// and the area draining at each point.
struct Valley {
    pts: Vec<P2>,
    arc: Vec<f32>,
    nrm: Vec<P2>,
    floor: Vec<f32>,
}

fn valley(filled: &Field, raw: &[P2], step: f32, sigma: f32) -> Valley {
    let (pts, _) = resample(raw, step);
    let mut floor: Vec<f32> = pts
        .iter()
        .map(|&q| filled.sample_world(q[0], q[1]))
        .collect();
    running_min(&mut floor);
    let pts = smooth(&pts, &vec![(sigma / step).max(1.0); pts.len()]);
    let tan = tangents(&pts);
    Valley {
        arc: arc(&pts),
        nrm: tan.iter().map(|t| [-t[1], t[0]]).collect(),
        pts,
        floor,
    }
}

// ---------------------------------------------------------------------------------------------
// Braided River

#[derive(Clone, Copy, Debug)]
pub struct BraidParams {
    pub min_area_m2: f32,
    /// Width of the gravel floor the channels weave across (metres).
    pub width: f32,
    /// Number of channels side by side.
    pub channels: u32,
    /// Valley floors falling more steeply than this braid (degrees).
    pub min_slope_deg: f32,
    /// Depth of the channels below the bars (metres).
    pub depth: f32,
    pub seed: u32,
}

impl BraidParams {
    pub fn from_params(p: &Params) -> Self {
        BraidParams {
            min_area_m2: p_f32(p, "min_area") * 1.0e6,
            width: p_f32(p, "width"),
            channels: p_i32(p, "channels").clamp(1, 12) as u32,
            min_slope_deg: p_f32(p, "min_slope"),
            depth: p_f32(p, "depth"),
            seed: p_seed_or(p, "seed", 1),
        }
    }
}

pub struct BraidResult {
    pub height: Field,
    /// The channels' water ([`NO_WATER`] elsewhere).
    pub water: Field,
    /// 1 on the gravel floor (bars and channels).
    pub gravel: Field,
    /// Valley lines that braid (world metres).
    pub axes: Vec<Vec<P2>>,
}

/// Share of the channel depth the water fills.
const BRAID_FILL: f32 = 0.6;

pub fn braided(src: &Field, guide: Option<&Guide>, p: &BraidParams) -> BraidResult {
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.cell_m();
    let mut height = src.data.clone();
    let mut water = vec![NO_WATER; n];
    let mut gravel = vec![0.0f32; n];
    let mut axes = vec![];
    // The plan (the rivers, their valley lines and the channel lines) is laid out on the planning
    // grid and in world metres, so it is the same at every map size.
    let pm = plan_cell_m(src);
    let bw = p.width.max(4.0 * pm);
    let a0 = p.min_area_m2.max(pm * pm);
    let (stems, filled) = trunks(src, a0, guide);
    for (raw, _) in stems.into_iter().take(2) {
        let step = pm.min(bw / 8.0).max(0.5);
        let v = valley(&filled, &raw, step, 0.5 * bw);
        let np = v.pts.len();
        if np < 3 || v.arc[np - 1] < bw {
            continue;
        }
        // Where it braids: a steep enough floor, fading in from the stem's start.
        let win = ((2.0 * bw) / step).round().max(1.0) as usize;
        let act: Vec<f32> = (0..np)
            .map(|k| {
                let (i, j) = (k.saturating_sub(win), (k + win).min(np - 1));
                let run = (v.arc[j] - v.arc[i]).max(1e-3);
                let deg = ((v.floor[i] - v.floor[j]) / run).atan().to_degrees();
                smoothstep(
                    0.75 * p.min_slope_deg,
                    1.25 * p.min_slope_deg.max(1e-3),
                    deg,
                ) * smoothstep(0.0, bw, v.arc[k])
            })
            .collect();
        let act: Vec<f32> = smooth(
            &act.iter().map(|&a| [a, 0.0]).collect::<Vec<_>>(),
            &vec![win as f32; np],
        )
        .iter()
        .map(|q| q[0])
        .collect();
        if act.iter().all(|&a| a < 0.05) {
            continue;
        }
        axes.push(v.pts.clone());
        // Channel lines: each swings across the floor with its own wavelength and phase, so
        // they cross and part again; all fall with the floor. Their swings are measured from
        // the river's mouth (where a river starts moves with every small change upstream, where
        // it ends does not) and belong to the channel's number and the mouth's place.
        let k_n = p.channels.max(1);
        let (mouth, total) = (v.pts[np - 1], v.arc[np - 1]);
        let lines: Vec<Vec<P2>> = (0..k_n)
            .map(|k| {
                let salt = 10 + k;
                let lam = bw
                    * (2.5 + 3.0 * draw(p.seed, salt, k))
                    * (1.0 + 0.15 * fbm(p.seed, salt, mouth, 4.0 * bw));
                let ph =
                    TAU * (draw(p.seed, salt + 50, k) + fbm(p.seed, salt + 50, mouth, 4.0 * bw));
                (0..np)
                    .map(|j| {
                        let s = total - v.arc[j];
                        let wob = 0.8 * fbm(p.seed, salt + 100, v.pts[j], 1.5 * bw);
                        // They gather into one at the mouth, so their water runs on off the
                        // map down the channel along the axis.
                        let off = 0.42
                            * bw
                            * act[j]
                            * smoothstep(0.0, bw, s)
                            * ((TAU * s / lam + ph + wob).sin() * 0.9);
                        [
                            v.pts[j][0] + v.nrm[j][0] * off,
                            v.pts[j][1] + v.nrm[j][1] * off,
                        ]
                    })
                    .collect()
            })
            .collect();
        let hw_c = (bw / (k_n as f32 * 4.0)).max(0.8 * mpp);
        let (coarse, back) = resample(&v.pts, (0.05 * bw).max(step));
        let mut near_axis = nearest(src, &coarse, 0.5 * bw + bw);
        for t in near_axis.t.iter_mut() {
            *t = at_index(&back, *t);
        }
        let refs: Vec<&[P2]> = lines.iter().map(|l| l.as_slice()).collect();
        let (near_ch, _) = nearest_many(src, &refs, hw_c, |_| hw_c);
        for c in 0..n {
            let d = near_axis.d[c];
            if !d.is_finite() {
                continue;
            }
            let k = near_axis.t[c];
            let a = at_index(&act, k);
            let fl = at_index(&v.floor, k);
            // A single channel runs on along the axis below the braids, so their water always
            // has lower ground to run on to.
            let hw_axis = hw_c.max(0.8 * mpp);
            let trench_fade = smoothstep(0.0, bw, at_index(&v.arc, k));
            if d < hw_axis {
                let f = d / hw_axis;
                let bed = fl - p.depth * trench_fade * (1.0 - f * f);
                height[c] = height[c].min(bed);
            }
            let hb = 0.5 * bw * a;
            if hb < mpp {
                continue;
            }
            // Gravel floor: flat across at the valley floor with low bars, fading into the land.
            let edge = 0.3 * bw;
            let t = 1.0 - smoothstep(hb, hb + edge, d);
            if t <= 0.0 {
                continue;
            }
            let wc = cell_world(src, c);
            let bars = 0.35 * p.depth * (0.5 + 0.5 * fbm(p.seed, 200, wc, 0.4 * bw));
            let target = fl + bars.max(0.0);
            let above = height[c] - target;
            if above > 0.0 {
                let keep = 1.0 - smoothstep(3.0 * p.depth + 4.0, 9.0 * p.depth + 12.0, above);
                height[c] -= t * keep * above;
            }
            gravel[c] = gravel[c].max(t);
            let dc = near_ch.d[c];
            if dc.is_finite() && t > 0.5 {
                let f = dc / hw_c;
                let bed = fl - p.depth * (1.0 - f * f) * a;
                height[c] = height[c].min(bed);
                let level = fl - p.depth * (1.0 - BRAID_FILL) * a;
                if a > 0.05 && height[c] < level - 0.02 {
                    water[c] = water[c].max(level);
                }
            }
        }
    }
    BraidResult {
        height: Field {
            data: height,
            ..src.clone()
        },
        water: Field {
            data: water,
            ..src.clone()
        },
        gravel: Field {
            data: gravel,
            ..src.clone()
        },
        axes,
    }
}

node!(
    BraidedRiver,
    NodeSchema::new(
        "braided_river",
        "Braided River",
        "Simulate",
        "Spreads rivers on steep, wide valley floors into several shallow channels weaving between gravel bars. Put it before Rivers, and wire its Water into Rivers' Water."
    )
    .synonyms(&[
        "braided",
        "braid",
        "gravel bars",
        "outwash",
        "sandur",
        "shingle",
        "channels",
        "glacial river",
        "anabranch",
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional_mask_only("guide"))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("water", DataKind::Height))
    .output(PinSchema::new("gravel", DataKind::Mask))
    .param(ParamSchema::float(
        "width",
        "Gravel floor width",
        "Width of the flat gravel floor the channels weave across.",
        Unit::Metres,
        20.0,
        5000.0,
        600.0
    ).key())
    .param(ParamSchema::int(
        "channels",
        "Channels",
        "How many channels run side by side, crossing and parting between the bars.",
        1,
        12,
        4
    ).key())
    .param(ParamSchema::float(
        "min_slope",
        "Braids above",
        "Rivers braid where their valley floor falls more steeply than this angle; gentler reaches keep one channel.",
        Unit::Degrees,
        0.0,
        10.0,
        0.3
    ))
    .param(ParamSchema::float(
        "depth",
        "Channel depth",
        "How deep the channels are cut below the gravel bars.",
        Unit::Metres,
        0.3,
        10.0,
        1.5
    ))
    .param(
        ParamSchema::float(
            "min_area",
            "Catchment to braid",
            "How much land (in square kilometres) must drain into a river before it braids.",
            Unit::Ratio,
            0.1,
            1000.0,
            1.0
        )
        .log()
    )
    .param(ParamSchema::float(
        "guide_width",
        "Guide width",
        "With a Guide wired, how far either side of it a river is found along it, as Rivers' Guide width.",
        Unit::Metres,
        20.0,
        3000.0,
        400.0
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Changes where the channels cross and where the bars lie.",
        1
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let guide = opt_field(inputs, 1).map(|mask| Guide {
            mask,
            width: p_f32(p, "guide_width"),
            strength: 1.0,
        });
        let r = braided(src, guide.as_ref(), &BraidParams::from_params(p));
        let _ = ctx;
        Ok(vec![height(r.height), height(r.water), mask(r.gravel)])
    }
);

// ---------------------------------------------------------------------------------------------
// Delta

#[derive(Clone, Copy, Debug)]
pub struct DeltaParams {
    pub min_area_m2: f32,
    /// Sea level the delta builds to (metres): the Sea node's level.
    pub sea_level: f32,
    /// How far the lobe reaches from its apex (metres).
    pub lobe: f32,
    /// Distance between neighbouring channel mouths along the delta's front (metres).
    pub spacing: f32,
    /// Angle between two branches where a channel splits (degrees).
    pub split_angle: f32,
    /// Width of the channel at the apex (metres).
    pub width: f32,
    /// Depth of the channels below sea level at the apex (metres).
    pub depth: f32,
    /// Height of the lobe above sea level at its apex (metres).
    pub top: f32,
    pub seed: u32,
}

impl DeltaParams {
    pub fn from_params(p: &Params) -> Self {
        DeltaParams {
            min_area_m2: p_f32(p, "min_area") * 1.0e6,
            sea_level: p_f32(p, "sea_level"),
            lobe: p_f32(p, "lobe"),
            spacing: p_f32(p, "spacing"),
            split_angle: p_f32(p, "split_angle"),
            width: p_f32(p, "width"),
            depth: p_f32(p, "depth"),
            top: p_f32(p, "top"),
            seed: p_seed_or(p, "seed", 1),
        }
    }
}

pub struct DeltaResult {
    pub height: Field,
    /// 1 in a distributary channel.
    pub channels: Field,
    /// 1 on the delta's land, fading to 0 off its front.
    pub lobe: Field,
    /// Each channel segment's line (world metres) and its generation (0 at the apex).
    pub segments: Vec<(Vec<P2>, u32)>,
    /// Each segment's width at each of its points (metres).
    pub widths: Vec<Vec<f32>>,
    pub apex: Option<P2>,
}

/// A distributary: from `from` heading `dir`. A crevasse splay (`splay`) is a short side channel
/// broken out of a bank: it splits once into small fingers and then ends on the plain.
struct Branch {
    from: P2,
    dir: P2,
    len: f32,
    width: f32,
    level: u32,
    splay: u8,
    /// Its place in the tree (from its parent's and which child it is): its random draws
    /// belong to it, so a delta whose apex moves a little moves whole instead of reshuffling.
    id: u32,
}

impl Branch {
    /// The id of this branch's child number `k`.
    fn child(&self, k: u32) -> u32 {
        tir_core::hash::hash_u32(self.id.wrapping_mul(0x2c1b_3c6d) ^ k.wrapping_add(0x9e37))
    }
}

fn rot(d: P2, a: f32) -> P2 {
    let (s, c) = a.sin_cos();
    [d[0] * c - d[1] * s, d[0] * s + d[1] * c]
}

fn norm(d: P2) -> P2 {
    let l = d[0].hypot(d[1]).max(1e-6);
    [d[0] / l, d[1] / l]
}

/// The delta plain at its apex stands up to this much above Delta height where the land the
/// river comes across is that high (metres).
const APEX_RISE_M: f32 = 6.0;
/// Fall of the delta plain towards its nearest channel (rise over run).
const PLAIN_FALL: f32 = 0.006;
/// Natural levee: the plain rises this much more steeply over the first couple of channel widths
/// from the bank (metres). It only ever rises away from the channel, so the plain still drains
/// into it.
const LEVEE_M: f32 = 0.35;
/// How much a channel's width wanders along it (share of its width).
const WIDTH_WANDER: f32 = 0.45;
/// Ponds lie only where the plain stands less than this above the sea (metres).
const POND_LAND_M: f32 = 2.0;
/// Highest a mid-channel island stands above the sea (metres).
const ISLE_M: f32 = 0.6;
/// How far a bank's edge is ragged in or out (share of the half-width).
const BANK_RAGGED: f32 = 0.3;
/// The length of a bank's bays and points, in channel widths, and at least (metres).
const BANK_RAG_WIDTHS: f32 = 3.0;
const BANK_RAG_MIN_M: f32 = 90.0;
/// Where a channel splits, its branches set off between its own heading and the line out from
/// the apex by this share, so the tree fans out the way a delta's front grows instead of
/// running on side by side (a comb).
const FAN_PULL: f32 = 0.35;
/// No branch heads further than this from the river's course into the sea (radians), so none
/// turns back up the coast.
const MAX_TURN: f32 = 1.35;
/// Share of the outermost branches that silt up and end on the plain short of the front.
const SILTED: f32 = 0.2;
/// How far the front bulges out and in along its length (share of the delta's size).
const FRONT_LOBES: f32 = 0.12;
/// How much narrower the land along each channel is at the front than inland (share), so bays
/// open between the mouths.
const FRONT_NARROW: f32 = 0.5;

/// How much of a Delta channel's cut a cell takes, `de` m from the channel's centre line where
/// its bank is `hw` m out, on cells `mpp` m across: 1 in the channel, 0 on the plain, eased
/// over about two cells across the bank's true line, so a channel running at any angle to the
/// grid has a smooth edge, not a staircase of one-cell drops. A channel only a few cells wide
/// is eased over less, so it keeps its full depth.
fn bank_cut(de: f32, hw: f32, mpp: f32) -> f32 {
    let ease = mpp.min(0.5 * hw);
    1.0 - smoothstep(hw - ease, hw + ease, de)
}

pub fn delta(src: &Field, p: &DeltaParams) -> DeltaResult {
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.cell_m();
    let mut out = DeltaResult {
        height: src.clone(),
        channels: Field::new(src.w, src.h, src.extent),
        lobe: Field::new(src.w, src.h, src.extent),
        segments: vec![],
        widths: vec![],
        apex: None,
    };
    let sea = p.sea_level;
    // The plan (the river, its mouth and the channel tree) is laid out on the planning grid and
    // in world metres, so it is the same at every map size; only drawing it uses this grid.
    let plan = plan_grid(src);
    let pm = plan.cell_m();
    let r_lobe = p.lobe.max(4.0 * pm);
    let a0 = p.min_area_m2.max(pm * pm);
    let (stems, _) = trunks(&plan, a0, None);
    let open = open_sea(&plan, sea);
    // The biggest river that reaches the open sea: its mouth is its first cell there.
    let Some((cells, mouth)) = stems.iter().find_map(|(line, _)| {
        let k = line
            .iter()
            .position(|&q| cell_at(&plan, q).is_some_and(|c| open[c]))?;
        Some((line, k))
    }) else {
        return out;
    };
    let m_pt = cells[mouth];
    // The river's direction coming into the sea, over about half the lobe.
    let back = cells[..=mouth]
        .iter()
        .rev()
        .copied()
        .find(|&q| dist(q, m_pt) >= 0.5 * r_lobe)
        .unwrap_or(cells[0]);
    let dir = norm([m_pt[0] - back[0], m_pt[1] - back[1]]);
    // The apex lies a little inland of the old mouth; the lobe builds out from it.
    let apex = [
        m_pt[0] - dir[0] * 0.3 * r_lobe,
        m_pt[1] - dir[1] * 0.3 * r_lobe,
    ];
    out.apex = Some(apex);
    // The plain starts at the height of the land the river brings it across, so the river does
    // not stand above its own delta there (Rivers would cut its banks below the sea beside its
    // water), and falls to just above the sea at the front.
    let top = (src.sample_world(apex[0], apex[1]) - sea).clamp(p.top, p.top + APEX_RISE_M);
    // Distributaries: a tree, each branch splitting unevenly into two (the one taking less water
    // narrower and turning further from the old course), after irregular runs, wandering in long
    // bends with small wiggles, until its mouths are about `spacing` apart along the front, the
    // last ones running out past the front into the open sea. Here and there a bank breaks and
    // a crevasse splay (a short channel splitting into small fingers) runs out onto the plain.
    let front = r_lobe * 2.2;
    let gens = ((front / p.spacing.max(10.0)).log2().ceil().max(0.0) as u32).min(9);
    let half = 0.5 * p.split_angle.to_radians();
    let mut todo = vec![Branch {
        from: apex,
        dir,
        len: 0.35 * r_lobe,
        width: p.width,
        level: 0,
        splay: 0,
        id: 1,
    }];
    let reach = |q: P2| dist(q, apex);
    // The front's distance from the apex in the direction of `q`: it bulges out and in along
    // its length, so the coast is lobed, not an arc.
    let front_r = |q: P2| {
        let a = (q[1] - apex[1]).atan2(q[0] - apex[0]);
        r_lobe * (1.0 + FRONT_LOBES * 2.0 * fbm(p.seed, 1250, [a * r_lobe, 0.0], 0.6 * r_lobe))
    };
    // Heading out from the apex at `q`.
    let outward = |q: P2| {
        let rel = [q[0] - apex[0], q[1] - apex[1]];
        if rel[0].hypot(rel[1]) > 1.0 {
            norm(rel)
        } else {
            dir
        }
    };
    // `d` turned back to within MAX_TURN of the river's course into the sea.
    let bounded = |d: P2| {
        let a = (dir[0] * d[1] - dir[1] * d[0]).atan2(dir[0] * d[0] + dir[1] * d[1]);
        rot(dir, a.clamp(-MAX_TURN, MAX_TURN))
    };
    // Each segment's step between points (metres).
    let mut seg_ds: Vec<f32> = vec![];
    while let Some(b) = todo.pop() {
        let last = b.splay == 0 && b.level >= gens;
        let len = if last {
            // Run out a little past the front into the sea; here and there an outer branch
            // silts up and ends on the plain instead.
            let run = (1.08 * front_r(b.from) - reach(b.from)).max(3.0 * b.width);
            if b.level >= 2 && draw(p.seed, 1260, b.id) < SILTED {
                run * (0.35 + 0.35 * draw(p.seed, 1270, b.id))
            } else {
                run
            }
        } else {
            b.len
        };
        let bw = b.width.max(pm);
        let steps = ((len / (0.5 * bw)).ceil() as usize).clamp(4, 600);
        let ds = len / steps as f32;
        let salt = b.level + 16 * b.splay as u32;
        // The heading swings either side of the branch's own (never doubling back) as a noise of
        // distance along it: bends several channel widths apart, small wiggles on top. The
        // noise is read along a track that starts at the branch's place, so each branch differs.
        let bend = (5.0 * bw).min(0.4 * len).max(4.0 * pm);
        let wiggle = (1.5 * bw).max(3.0 * pm);
        let track = 1.0e-3 * (0.37 * b.from[0] + 0.61 * b.from[1]);
        // Long channels also drift in wide sweeps, so neighbours do not run side by side.
        let sweep = (0.3 * r_lobe).max(bend);
        let swing = |s: f32| {
            0.9 * fbm(p.seed, 250 + salt, [s / sweep, track], 1.0)
                + 1.4 * fbm(p.seed, 300 + salt, [s / bend, track], 1.0)
                + 0.45 * fbm(p.seed, 350 + salt, [s / wiggle, track], 1.0)
        };
        let width_at = |q: P2, s: f32| {
            let wander =
                1.0 + WIDTH_WANDER * 2.0 * fbm(p.seed, 900 + salt, [s / (3.0 * bw), track], 1.0);
            // Mouths flare where the channel meets the sea.
            let rf = front_r(q);
            let flare = 1.0 + 0.5 * smoothstep(0.85 * rf, 1.2 * rf, reach(q));
            b.width * wander.max(0.4) * flare
        };
        let mut line = vec![b.from];
        let mut wl = vec![width_at(b.from, 0.0)];
        let mut pos = b.from;
        let mut d = b.dir;
        for k in 0..steps {
            let s = (k as f32 + 0.5) * ds;
            d = rot(b.dir, swing(s));
            pos = [pos[0] + d[0] * ds, pos[1] + d[1] * ds];
            line.push(pos);
            wl.push(width_at(pos, s + 0.5 * ds));
        }
        // Crevasse splays off the banks of the inner distributaries.
        if b.splay == 0 && !last && b.level >= 1 {
            let count = (2.4 * draw(p.seed, 1200, b.id)) as u32;
            for j in 0..count {
                let h = |s: u32| draw(p.seed, s + 10 * j, b.id);
                let at = ((0.25 + 0.5 * h(1300)) * steps as f32) as usize;
                let (a, z) = (line[at.saturating_sub(1)], line[(at + 1).min(steps)]);
                let side = if h(1400) > 0.5 { 1.0 } else { -1.0 };
                todo.push(Branch {
                    from: line[at],
                    dir: rot(
                        norm([z[0] - a[0], z[1] - a[1]]),
                        side * (0.9 + 0.5 * h(1500)),
                    ),
                    len: (0.05 + 0.07 * h(1600)) * r_lobe,
                    width: 0.35 * b.width,
                    level: b.level + 1,
                    splay: 1,
                    id: b.child(10 + j),
                });
            }
        }
        out.segments.push((line, b.level));
        out.widths.push(wl);
        seg_ds.push(ds);
        if last || b.splay == 2 {
            continue;
        }
        let jit = |s: u32| 1.0 + 0.35 * (2.0 * draw(p.seed, s, b.id) - 1.0);
        if b.splay == 1 {
            // A splay frays into two or three small fingers and ends on the plain.
            let fingers = 2 + u32::from(draw(p.seed, 1700, b.id) > 0.5);
            for k in 0..fingers {
                let spread = (k as f32 - 0.5 * (fingers - 1) as f32) * 0.6 * jit(1800 + k);
                todo.push(Branch {
                    from: pos,
                    dir: rot(d, spread),
                    len: b.len * 0.6 * jit(1900 + k),
                    width: b.width * 0.6,
                    level: b.level,
                    splay: 2,
                    id: b.child(20 + k),
                });
            }
            continue;
        }
        // The branches set off between this channel's heading and the line out from the apex,
        // so the tree fans out across the lobe.
        let out = outward(pos);
        let base = norm([
            b.dir[0] * (1.0 - FAN_PULL) + out[0] * FAN_PULL,
            b.dir[1] * (1.0 - FAN_PULL) + out[1] * FAN_PULL,
        ]);
        // Now and then a branch runs on unsplit.
        let split = b.level == 0 || draw(p.seed, 400, b.id) > 0.15;
        if split {
            // Share of the water the left branch takes: often uneven, one branch the main
            // course and the other a smaller side channel.
            let share = 0.22 + 0.56 * draw(p.seed, 450, b.id);
            for (k, sd, s, sh) in [(1u32, 1.0f32, 500u32, share), (2, -1.0, 600, 1.0 - share)] {
                todo.push(Branch {
                    from: pos,
                    dir: bounded(rot(
                        base,
                        sd * half * 0.9f32.powi(b.level as i32) * (2.0 * (1.0 - sh)) * jit(s),
                    )),
                    // Irregular runs before the next split.
                    len: b.len * (0.45 + 0.6 * draw(p.seed, s + 7, b.id)),
                    width: b.width * 0.72 * (2.0 * sh).sqrt(),
                    level: b.level + 1,
                    splay: 0,
                    id: b.child(k),
                });
            }
        } else {
            todo.push(Branch {
                from: pos,
                dir: bounded(base),
                len: b.len * 0.8,
                width: b.width * 0.9,
                level: b.level + 1,
                splay: 0,
                id: b.child(3),
            });
        }
    }
    // Distance to the nearest channel, where along it and its width there.
    let lines: Vec<&[P2]> = out.segments.iter().map(|(l, _)| l.as_slice()).collect();
    let max_w = out.widths.iter().flatten().fold(p.width, |a, &b| a.max(b));
    let land_reach = 0.9 * p.spacing.max(2.0 * p.width);
    let reach_all = land_reach.max(max_w);
    let (near, which) = nearest_many(src, &lines, reach_all, |_| reach_all);
    let mut height = src.data.clone();
    let mut chan = vec![0.0f32; n];
    let mut lobe = vec![0.0f32; n];
    for c in 0..n {
        let q = cell_world(src, c);
        let r = reach(q);
        let along = (q[0] - apex[0]) * dir[0] + (q[1] - apex[1]) * dir[1];
        // The fan: ahead of the apex, out to a little past the lobe's reach.
        let ahead = smoothstep(-0.25 * r_lobe, 0.05 * r_lobe, along);
        // The lobed front here.
        let rf = front_r(q);
        let within = 1.0 - smoothstep(1.0 * rf, 1.3 * rf, r);
        let fan = ahead * within;
        if fan <= 0.0 {
            continue;
        }
        let d = near.d[c];
        // The nearest channel's width here.
        let wd = if d.is_finite() {
            at_index(&out.widths[which[c] as usize], near.t[c])
        } else {
            p.width
        };
        let hw = (0.5 * wd).max(0.8 * mpp);
        let wobble = 0.25 * land_reach * fbm(p.seed, 700, q, 0.6 * land_reach);
        // Land grows along the channels (levees and mouth bars), so the front is lobed. Towards
        // the front it is only the channels' levees, so open bays reach in between the mouths.
        let lr = land_reach * (1.0 - FRONT_NARROW * smoothstep(0.5 * rf, rf, r));
        let land = if d.is_finite() {
            1.0 - smoothstep(0.45 * lr, lr, d + wobble)
        } else {
            0.0
        }
        // The inner fan is all delta plain: open water there, cut off from the sea beside the
        // river, would be filled by the Sea in steps.
        .max(1.0 - smoothstep(0.45 * rf, 0.7 * rf, r))
            * (1.0 - smoothstep(0.9 * rf, 1.15 * rf, r));
        let plain = sea + top * (1.0 - r / r_lobe).clamp(0.12, 1.0);
        // Off the land: a shallow front just below the sea, deepening offshore.
        let front_z = sea - 0.6 - 3.0 * smoothstep(0.9 * rf, 1.3 * rf, r);
        // The plain falls gently to its nearest channel (as a backswamp drains to the levees'
        // gaps), so water on the lobe runs a short way into a channel the sea floods instead
        // of gathering into a river across the plain.
        let plain = plain
            + PLAIN_FALL * d.min(land_reach)
            + LEVEE_M * (1.0 - (-(d - hw).max(0.0) / (1.5 * wd).max(mpp)).exp());
        let mut target = front_z + (plain - front_z) * land;
        // Ponds between the channels: shallow hollows just below sea level on the low land
        // (where the plain stands high near the apex, a pond would be a deep pit).
        let pond = fbm(p.seed, 800, q, 0.5 * p.spacing.max(mpp));
        if land > 0.8 && d > 0.6 * land_reach && pond > 0.35 && plain < sea + POND_LAND_M {
            target = target.min(sea - 0.3 - 2.0 * (pond - 0.35));
        }
        let h0 = height[c];
        // Deposits raise the sea floor; on land the delta plain replaces what was there.
        let new = if target > h0 {
            h0 + (target - h0) * fan
        } else {
            // Land is lowered only into the delta plain, never drowned beside it.
            h0 + (target - h0) * fan * land
        };
        height[c] = new;
        lobe[c] = (land * fan).clamp(0.0, 1.0);
        // Channels, cut below sea level all the way, so the sea fills them.
        // Banks are ragged, not smooth curves: bays and points a few channel widths long, in
        // two octaves. With a third octave at under a channel width, each bank was edged with
        // little points a few cells apart that, seen from low down, stood in a row like teeth.
        // The noise is read where the cell's nearest point on the channel's line lies (a value
        // per side), so it moves the bank in and out along the channel, never across it.
        let rag = if d.is_finite() {
            let l = lines[which[c] as usize];
            let t = near.t[c].clamp(0.0, (l.len() - 1) as f32);
            let k = (t.floor() as usize).min(l.len() - 1);
            let (a, b) = (l[k], l[(k + 1).min(l.len() - 1)]);
            let f = t - k as f32;
            let on = [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f];
            let salt: u32 = if near.side[c] > 0.0 { 1000 } else { 1001 };
            let rag_m = (BANK_RAG_WIDTHS * wd).max(BANK_RAG_MIN_M).max(12.0 * mpp);
            let noise = crate::noise::Fractal {
                octaves: 2,
                lacunarity: 2.0,
                gain: 0.5,
                seed: tir_core::hash::hash_u32(p.seed ^ salt.wrapping_mul(0x9e37_79b9)),
            };
            BANK_RAGGED * hw * 2.0 * noise.fbm(on[0] / rag_m, on[1] / rag_m)
        } else {
            0.0
        };
        let de = d + rag;
        if de < hw + mpp {
            let cut = bank_cut(de, hw, mpp);
            let f = (de / hw).clamp(0.0, 1.0);
            let deep = (p.depth * (wd / p.width).sqrt()).max(0.8);
            // A flat-floored channel with steep banks, so it reads as water bank to bank.
            let bed = sea - deep * (1.0 - f * f * f * f) - 0.3;
            // Bars and islands in the wider channels: sand and mud the river left mid-stream,
            // the higher ones grown over, always with water on both sides. They are drawn out
            // along the channel: noise read along and across it.
            let bar = if wd >= 5.0 * pm {
                let seg = which[c] as usize;
                let s = near.t[c] * seg_ds[seg];
                let x = near.side[c] * d;
                fbm(
                    p.seed,
                    1100 + (seg % 64) as u32,
                    [s / (2.0 * wd), x / (0.7 * wd)],
                    1.0,
                ) - 0.9 * f * f
            } else {
                -1.0
            };
            // Submerged bars shallow the bed towards them; past that the bar rises gently out of
            // the water into a low island (never more than ISLE_M above the sea, so water on it
            // runs off without a step).
            let shoal = smoothstep(-0.1, 0.12, bar);
            let mut z = bed + (sea - 0.35 - bed).max(0.0) * shoal;
            if bar > 0.12 {
                z = (sea - 0.1 + 3.0 * (bar - 0.12)).min(sea + ISLE_M);
            }
            let h = height[c];
            height[c] = h + (h.min(z) - h) * cut;
            if de < hw && z < sea {
                chan[c] = 1.0 - f * f;
            }
        }
    }
    out.height = Field {
        data: height,
        ..src.clone()
    };
    out.channels = Field {
        data: chan,
        ..src.clone()
    };
    out.lobe = Field {
        data: lobe,
        ..src.clone()
    };
    out
}

node!(
    Delta,
    NodeSchema::new(
        "delta",
        "Delta",
        "Simulate",
        "Where a river meets the sea, splits it again and again into channels fanning out across a low lobe of its own mud and sand. Put it before Rivers, with the Sea after Rivers at the same sea level."
    )
    .synonyms(&[
        "delta",
        "distributary",
        "distributaries",
        "river mouth",
        "fan",
        "lobe",
        "bird's foot",
        "estuary",
        "mouth bar",
        "split",
        "crevasse splay",
        "levee",
        "channel bar",
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("channels", DataKind::Mask))
    .output(PinSchema::new("lobe", DataKind::Mask))
    .param(ParamSchema::float(
        "lobe",
        "Delta size",
        "How far the delta reaches from where the river splits to its front in the sea.",
        Unit::Metres,
        100.0,
        20000.0,
        3000.0
    ).key())
    .param(ParamSchema::float(
        "spacing",
        "Channel spacing",
        "Distance between neighbouring channel mouths along the delta's front: smaller makes more channels.",
        Unit::Metres,
        20.0,
        5000.0,
        500.0
    ).key())
    .param(ParamSchema::float(
        "sea_level",
        "Sea level",
        "Sea level the delta builds up to. Set it to the Sea node's level.",
        Unit::Metres,
        -1000.0,
        9000.0,
        0.0
    ).key())
    .param(ParamSchema::float(
        "split_angle",
        "Split angle",
        "Angle between the two branches where a channel splits.",
        Unit::Degrees,
        5.0,
        120.0,
        40.0
    ))
    .param(ParamSchema::float(
        "width",
        "Channel width",
        "Width of the river where it starts to split; each branch is narrower.",
        Unit::Metres,
        5.0,
        2000.0,
        120.0
    ))
    .param(ParamSchema::float(
        "depth",
        "Channel depth",
        "How far below sea level the main channel is cut; branches are shallower.",
        Unit::Metres,
        0.5,
        50.0,
        4.0
    ))
    .param(ParamSchema::float(
        "top",
        "Delta height",
        "How high the delta's land stands above the sea where it starts; it falls to just above the sea at its front.",
        Unit::Metres,
        0.2,
        30.0,
        2.5
    ))
    .param(
        ParamSchema::float(
            "min_area",
            "Catchment of the river",
            "How much land (in square kilometres) must drain into a river for it to build a delta. The biggest such river reaching the sea builds one.",
            Unit::Ratio,
            0.1,
            10000.0,
            1.0
        )
        .log()
    )
    .param(ParamSchema::seed_with(
        "seed",
        "Changes how the channels wander and where the delta's front bulges, without changing its size.",
        1
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let r = delta(src, &DeltaParams::from_params(p));
        let _ = ctx;
        Ok(vec![height(r.height), mask(r.channels), mask(r.lobe)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    /// A plain falling 0.4% towards y = 0, the sea below 0 m over the lowest kilometre, a
    /// shallow valley down its middle.
    fn coast(res: u32) -> Field {
        let size = 10000.0;
        Field::from_fn(res, res, Extent::square(size), move |x, y| {
            let c = size / res as f32;
            let (wx, wy) = ((x as f32 + 0.5) * c, (y as f32 + 0.5) * c);
            -4.0 + 0.004 * (wy - 1000.0) + 0.002 * (wx - 5000.0).abs()
        })
    }

    /// Along a delta's first channel (from the apex), every metre: how far out from its line
    /// its bank stands on each side. Then the turns in that offset (a bay to a point and back)
    /// per kilometre, for turns of at least `min_m`.
    fn bank_turns_per_km(r: &DeltaResult, mpp: f32, min_m: f32) -> f32 {
        let (line, _) = &r.segments[0];
        let f = &r.channels;
        let at = |q: P2| {
            let (x, y) = (q[0] / mpp, q[1] / mpp);
            if x < 0.0 || y < 0.0 || x >= f.w as f32 - 1.0 || y >= f.h as f32 - 1.0 {
                return 0.0;
            }
            f.data[y as usize * f.w as usize + x as usize]
        };
        let (mut turns, mut len) = (0usize, 0.0f32);
        for side in [-1.0f32, 1.0] {
            let mut offs = vec![];
            for wv in line.windows(2) {
                let (a, b) = (wv[0], wv[1]);
                let l = dist(a, b);
                let (tx, ty) = ((b[0] - a[0]) / l.max(1e-6), (b[1] - a[1]) / l.max(1e-6));
                let nrm = [-ty * side, tx * side];
                let mut s = 0.0;
                while s < l {
                    let o = [a[0] + tx * s, a[1] + ty * s];
                    if at(o) >= 0.5 {
                        let mut d = 0.0;
                        while d < 400.0 && at([o[0] + nrm[0] * d, o[1] + nrm[1] * d]) >= 0.5 {
                            d += 0.25 * mpp;
                        }
                        offs.push(d);
                    }
                    s += mpp;
                }
                len += l;
            }
            // Turns of the offset by at least `min_m` (a hysteresis walk).
            let (mut lo, mut hi, mut up) = (f32::INFINITY, f32::NEG_INFINITY, None::<bool>);
            for &o in &offs {
                lo = lo.min(o);
                hi = hi.max(o);
                match up {
                    None if hi - lo >= min_m => up = Some(o >= hi),
                    Some(true) if hi - o >= min_m => {
                        turns += 1;
                        up = Some(false);
                        lo = o;
                    }
                    Some(false) if o - lo >= min_m => {
                        turns += 1;
                        up = Some(true);
                        hi = o;
                    }
                    _ => {}
                }
                if up == Some(true) {
                    hi = hi.max(o);
                } else if up == Some(false) {
                    lo = lo.min(o);
                }
            }
        }
        turns as f32 / (len / 1000.0).max(1e-3)
    }

    /// A delta's banks wander in bays and points a few channel widths long, not in a fringe of
    /// little points: along its first channel, the bank turns in or out by 10 m or more about 9
    /// times a kilometre (with the noise read at each cell in three octaves, 19).
    #[test]
    fn delta_banks_run_in_bays_and_points_not_teeth() {
        let r = delta(&coast(1024), &dparams());
        let turns = bank_turns_per_km(&r, 10000.0 / 1024.0, 10.0);
        assert!(
            turns > 2.0,
            "the banks barely wander: {turns:.1} turns a km"
        );
        assert!(turns < 13.0, "the banks are toothed: {turns:.1} turns a km");
    }

    fn dparams() -> DeltaParams {
        DeltaParams {
            min_area_m2: 2.0e6,
            sea_level: 0.0,
            lobe: 3000.0,
            spacing: 400.0,
            split_angle: 40.0,
            width: 150.0,
            depth: 4.0,
            top: 2.5,
            seed: 2,
        }
    }

    /// A Delta channel's bank crossing the grid at 27° or 45°, cut from a plain 6 m above its
    /// bed as the node cuts it: the bank's half-height contour runs within a third of a cell of
    /// the true bank line, and no cell along it stands out as a tooth. Cut by whether each
    /// cell's centre fell inside, the bank was a 6 m drop in one cell on a staircase.
    #[test]
    fn a_delta_bank_at_any_angle_to_the_grid_is_a_straight_line() {
        let (n, mpp) = (120u32, 4.0f32);
        let extent = Extent::square(n as f32 * mpp);
        let (plain, bed, hw) = (9.0f32, 3.0f32, 40.0f32);
        for deg in [27.0f32, 45.0] {
            let nrm = [deg.to_radians().cos(), deg.to_radians().sin()];
            // The channel's centre line through (30, 30) cells; its bank `hw` m out along `nrm`.
            let o = [30.0f32, 30.0];
            let f = Field::from_fn(n, n, extent, |x, y| {
                let de = ((x as f32 - o[0]) * nrm[0] + (y as f32 - o[1]) * nrm[1]).abs() * mpp;
                plain + (plain.min(bed) - plain) * bank_cut(de, hw, mpp)
            });
            let bank = [o[0] + hw / mpp * nrm[0], o[1] + hw / mpp * nrm[1]];
            let offs = crate::relief_metrics::edge_offsets(&f, 0.5 * (plain + bed), bank, nrm, 4.0);
            assert!(offs.len() > 40, "{deg}°: only {} crossings", offs.len());
            let worst = offs.iter().fold(0.0f32, |m, d| m.max(d.abs()));
            assert!(worst < 1.0 / 3.0, "{deg}°: the bank wanders {worst} cells");
            let tooth = crate::relief_metrics::edge_tooth(&f, bank, nrm, 3.0);
            assert!(
                tooth < 0.2 * (plain - bed),
                "{deg}°: teeth {tooth} m high on the bank"
            );
        }
        // A channel two cells wide still reaches its full depth on its centre line.
        assert_eq!(bank_cut(0.0, mpp, mpp), 1.0);
    }

    /// Channels crossing a circle of `r` metres about the apex.
    fn crossings(d: &DeltaResult, r: f32) -> usize {
        let apex = d.apex.unwrap();
        let mut runs = 0;
        let mut was = false;
        for k in 0..2000 {
            let a = k as f32 / 2000.0 * TAU;
            let q = [apex[0] + r * a.cos(), apex[1] + r * a.sin()];
            let on = cell_at(&d.channels, q).is_some_and(|c| d.channels.data[c] > 0.0);
            if on && !was {
                runs += 1;
            }
            was = on;
        }
        runs
    }

    #[test]
    fn a_delta_splits_into_more_channels_towards_the_sea_and_all_reach_it() {
        let f = coast(400);
        let d = delta(&f, &dparams());
        assert!(d.apex.is_some(), "a river reaches the sea");
        let (near, far) = (crossings(&d, 600.0), crossings(&d, 2600.0));
        assert!(
            near >= 1 && far >= 2 * near.max(2),
            "{near} channels near the apex, {far} near the front"
        );
        // Every channel cell is below sea level and joined to the open sea: the Sea floods them.
        let open = open_sea(&d.height, 0.0);
        let chan: Vec<usize> = (0..d.channels.data.len())
            .filter(|&c| d.channels.data[c] > 0.5)
            .collect();
        assert!(!chan.is_empty());
        let reached = chan.iter().filter(|&&c| open[c]).count();
        assert!(
            reached as f32 >= 0.97 * chan.len() as f32,
            "{reached} of {} channel cells reach the sea",
            chan.len()
        );
        // The lobe's land stands just above the sea.
        let land: Vec<f32> = (0..d.lobe.data.len())
            .filter(|&c| d.lobe.data[c] > 0.9 && d.channels.data[c] == 0.0)
            .map(|c| d.height.data[c])
            .collect();
        assert!(!land.is_empty());
        let mean = land.iter().sum::<f32>() / land.len() as f32;
        assert!(mean > 0.0 && mean < 4.0, "lobe land at {mean} m");
        // Deterministic, and the seed moves it.
        assert_eq!(d.height.data, delta(&f, &dparams()).height.data);
        assert_ne!(
            d.height.data,
            delta(
                &f,
                &DeltaParams {
                    seed: 3,
                    ..dparams()
                }
            )
            .height
            .data
        );
    }

    /// The plain never stands below the land the river brings in at the apex (Rivers would
    /// cut the river's banks below the sea beside its water, and the Sea fill the cut in a
    /// step: a sheet), and it falls towards its channels so the lobe drains into them.
    #[test]
    fn the_delta_plain_meets_the_river_at_the_apex_and_drains_to_its_channels() {
        let f = coast(400);
        let p = dparams();
        let d = delta(&f, &p);
        let apex = d.apex.unwrap();
        let at = |q: P2| d.height.sample_world(q[0], q[1]);
        let land = f.sample_world(apex[0], apex[1]).max(p.sea_level + p.top);
        // Just beside the apex, off the channel, the plain is no lower than that land.
        let beside = [apex[0] + 3.0 * p.width, apex[1]];
        assert!(
            at(beside) >= land - 0.3,
            "{} at the apex, land {land}",
            at(beside)
        );
        // On the land of the lobe, cells further from a channel stand higher.
        let lines: Vec<&[P2]> = d.segments.iter().map(|(l, _)| l.as_slice()).collect();
        let (near, _) = nearest_many(&d.height, &lines, 400.0, |_| 400.0);
        let (mut close, mut far) = ((0.0f64, 0usize), (0.0f64, 0usize));
        for c in 0..near.d.len() {
            if d.lobe.data[c] < 0.95 || d.channels.data[c] > 0.0 || !near.d[c].is_finite() {
                continue;
            }
            let side = if near.d[c] < 120.0 {
                &mut close
            } else {
                &mut far
            };
            side.0 += d.height.data[c] as f64;
            side.1 += 1;
        }
        assert!(close.1 > 0 && far.1 > 0);
        let (c, f) = (close.0 / close.1 as f64, far.0 / far.1 as f64);
        assert!(f > c + 0.2, "plain near channels {c:.2} m, away {f:.2} m");
    }

    /// Not a drawn stroke: channels bend, change width along their length and differ from one
    /// another, and the wider channels hold islands.
    #[test]
    fn delta_channels_wander_vary_in_width_and_hold_islands() {
        let f = coast(400);
        let p = dparams();
        let d = delta(&f, &p);
        // Bends: the longer segments stray from the straight line between their ends.
        let long: Vec<&Vec<P2>> = d
            .segments
            .iter()
            .map(|(l, _)| l)
            .filter(|l| dist(l[0], *l.last().unwrap()) > 500.0)
            .collect();
        assert!(!long.is_empty());
        let bent = long
            .iter()
            .filter(|l| {
                let (a, b) = (l[0], *l.last().unwrap());
                let u = norm([b[0] - a[0], b[1] - a[1]]);
                let off = l
                    .iter()
                    .map(|q| ((q[0] - a[0]) * u[1] - (q[1] - a[1]) * u[0]).abs())
                    .fold(0.0f32, f32::max);
                off > 0.03 * dist(a, b)
            })
            .count();
        assert!(
            2 * bent >= long.len(),
            "{bent} of {} long channels bend",
            long.len()
        );
        // Width changes along a channel and between channels of one generation.
        let trunk = &d.widths[0];
        let (lo, hi) = trunk
            .iter()
            .fold((f32::MAX, 0.0f32), |(a, b), &w| (a.min(w), b.max(w)));
        assert!(hi > 1.3 * lo, "trunk width {lo:.0}-{hi:.0} m");
        let firsts: Vec<f32> = d
            .segments
            .iter()
            .zip(&d.widths)
            .filter(|((_, g), _)| *g == 1)
            .map(|(_, w)| w[0])
            .collect();
        assert!(firsts.len() >= 2);
        let spread = firsts.iter().fold(0.0f32, |a, &w| a.max(w))
            / firsts.iter().fold(f32::MAX, |a, &w| a.min(w));
        assert!(spread > 1.05, "first branches {firsts:?}");
        // Islands: land above the sea inside a channel's banks, off the channel mask.
        let lines: Vec<&[P2]> = d.segments.iter().map(|(l, _)| l.as_slice()).collect();
        let (near, which) = nearest_many(&d.height, &lines, 200.0, |_| 200.0);
        let isles = (0..near.d.len())
            .filter(|&c| {
                near.d[c].is_finite()
                    && near.d[c] < 0.3 * at_index(&d.widths[which[c] as usize], near.t[c])
                    && d.channels.data[c] == 0.0
                    && d.height.data[c] > p.sea_level
            })
            .count();
        assert!(isles > 0, "no islands in the channels");
    }

    /// The same coast at two map sizes builds the same delta: its channels, reduced to the
    /// coarser grid, agree to within a cell (rasterising a channel a few cells wide differs by
    /// up to a cell at its banks; a moved channel does not come near), and the channel lines lie
    /// within two coarse cells of each other.
    #[test]
    fn a_delta_lands_in_the_same_place_at_every_map_size() {
        let (lo, hi) = (
            delta(&coast(512), &dparams()),
            delta(&coast(1024), &dparams()),
        );
        let mask =
            |d: &DeltaResult| agree::reduce(&d.channels, 512, 512, |c| d.channels.data[c] > 0.0);
        let m = agree::overlap(&mask(&lo), &mask(&hi), 512, 1);
        let lines = |d: &DeltaResult| {
            d.segments
                .iter()
                .map(|(l, _)| l.clone())
                .collect::<Vec<_>>()
        };
        let cell = 10000.0 / 512.0;
        let l = agree::lines_within(&lines(&lo), &lines(&hi), 2.0 * cell);
        eprintln!("delta 512 vs 1024: channel overlap {m:.3}, lines within 2 cells {l:.3}");
        assert!(m > 0.8 && l > 0.9, "channel overlap {m:.3}, lines {l:.3}");
    }

    /// As for the delta: the braided floor and its wet channels at two map sizes agree.
    #[test]
    fn a_braided_river_lands_in_the_same_place_at_every_map_size() {
        let (fl, fh) = (valley_floor(512), valley_floor(1024));
        let (lo, hi) = (
            braided(&fl, None, &bparams()),
            braided(&fh, None, &bparams()),
        );
        let wet = |r: &BraidResult| {
            agree::reduce(&r.water, 512, 512, |c| r.water.data[c] > r.height.data[c])
        };
        let gravel =
            |r: &BraidResult| agree::reduce(&r.gravel, 512, 512, |c| r.gravel.data[c] > 0.5);
        let m = agree::overlap(&wet(&lo), &wet(&hi), 512, 1);
        let g = agree::overlap(&gravel(&lo), &gravel(&hi), 512, 1);
        let cell = 10000.0 / 512.0;
        let l = agree::lines_within(&lo.axes, &hi.axes, 2.0 * cell);
        eprintln!(
            "braided 512 vs 1024: wet overlap {m:.3}, gravel {g:.3}, axes within 2 cells {l:.3}"
        );
        assert!(
            m > 0.8 && g > 0.8 && l > 0.9,
            "wet {m:.3}, gravel {g:.3}, axes {l:.3}"
        );
    }

    fn valley_floor(res: u32) -> Field {
        // A valley 10 km long falling 1% towards x = 0, its floor 1.5 km wide.
        let size = 10000.0;
        Field::from_fn(res, res, Extent::square(size), move |x, y| {
            let c = size / res as f32;
            let (wx, wy) = ((x as f32 + 0.5) * c, (y as f32 + 0.5) * c);
            let across = (wy - 5000.0).abs();
            100.0 + 0.01 * wx + (across - 750.0).max(0.0) * 0.15 + 0.001 * across
        })
    }

    fn bparams() -> BraidParams {
        BraidParams {
            min_area_m2: 2.0e6,
            width: 1000.0,
            channels: 4,
            min_slope_deg: 0.3,
            depth: 1.5,
            seed: 5,
        }
    }

    #[test]
    fn a_braided_river_has_several_channels_and_its_water_runs_downhill() {
        let f = valley_floor(400);
        let r = braided(&f, None, &bparams());
        assert_eq!(r.axes.len().min(1), 1, "a river braids");
        // Across the floor half way down, several separate wet channels.
        let w = 400usize;
        let x = 200usize;
        let mut runs = 0;
        let mut was = false;
        for y in 0..w {
            let i = y * w + x;
            let wet = r.water.data[i] > r.height.data[i];
            if wet && !was {
                runs += 1;
            }
            was = wet;
        }
        assert!(runs >= 2, "{runs} wet channels across the floor");
        // Water never stands in a hollow: every wet cell has a way down over the top surface
        // to the border.
        let top = zip(&r.height, &r.water, f32::max);
        let out = crate::simulate::flow::fill_sinks_to(&top, 0.0, &vec![false; w * w]);
        for i in 0..w * w {
            if r.water.data[i] > r.height.data[i] {
                assert!(out.data[i] - top.data[i] < 0.05, "water in a hollow at {i}");
            }
        }
        assert_eq!(r.height.data, braided(&f, None, &bparams()).height.data);
        assert_ne!(
            r.height.data,
            braided(
                &f,
                None,
                &BraidParams {
                    seed: 6,
                    ..bparams()
                }
            )
            .height
            .data
        );
        // A gentler floor than the braid slope keeps one channel.
        let gentle = braided(
            &f,
            None,
            &BraidParams {
                min_slope_deg: 3.0,
                ..bparams()
            },
        );
        assert!(gentle.water.data.iter().all(|&v| v == NO_WATER));
    }
}
