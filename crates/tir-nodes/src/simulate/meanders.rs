//! Meanders: a river winding in loops across a flat floodplain, with cut-off oxbow lakes and
//! older oxbow scars beside it.
//!
//! The channel is a sine-generated curve (Langbein and Leopold, "River meanders: theory of
//! minimum variance", USGS Prof. Paper 422-H, 1966) with Kinoshita's skew and flattening terms
//! (Parker, Diplas and Akiyama, "Meander bends of high amplitude", J. Hydraulic Eng. 109(10),
//! 1983), laid along the river's own valley: the down-valley wavelength is about twelve channel
//! widths and the turning angle gives the sinuosity asked for. Where the valley falls more
//! steeply than the meander slope the loops fade out and the river runs nearly straight.
//!
//! This node only shapes the ground: a flat floodplain, a channel cut into it that falls all
//! the way downstream, and the oxbows. Rivers after it routes its water down that channel, and
//! its Water input takes this node's oxbow lakes.

use crate::shapes::node;
use crate::simulate::planform::*;
use crate::simulate::rivers::{Guide, NO_WATER};
use crate::util::*;
use std::f32::consts::{PI, TAU};
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

/// Down-valley wavelength of a meander, in channel widths (real rivers: 10-14).
pub const WAVELENGTH_WIDTHS: f32 = 12.0;
/// Rivers this much narrower than the width asked for near where they start (the width grows
/// with the square root of the area draining through them).
const WIDTH_MIN_SHARE: f32 = 0.35;
/// Even where the valley is steep a channel winds a little: this share of the full angle.
const STEEP_WIND: f32 = 0.12;
/// Of a river reaching the border, only stems at least this many wavelengths long meander.
const MIN_WAVELENGTHS: f32 = 1.0;
/// At most this many rivers meander (biggest first).
const MAX_RIVERS: usize = 4;
/// The floodplain levels ground up to this much more than twice the channel depth above the
/// valley floor (metres); higher ground is the valley side and stands.
const FLOOR_RELIEF_M: f32 = 3.0;
/// ... and up to this rise over its half width more: a floodplain levels a gently rising floor
/// (a glacial trough's U) into a flat one with a sharp foot to the valley sides.
const FLOOR_CUT_SLOPE: f32 = 0.05;
/// Lake surface of an oxbow below the lowest ground around it (metres).
const OXBOW_FREEBOARD_M: f32 = 0.3;

#[derive(Clone, Copy, Debug)]
pub struct MeanderParams {
    /// Drainage area (m²) at which a river starts to count.
    pub min_area_m2: f32,
    /// Channel width (metres) at the river's mouth.
    pub width: f32,
    /// Channel depth below the floodplain (metres).
    pub depth: f32,
    /// Channel length over valley length on gentle ground.
    pub sinuosity: f32,
    /// Valleys falling more steeply than this (degrees) have nearly straight rivers.
    pub max_slope_deg: f32,
    /// Width of the flat floodplain (metres); never narrower than the meander belt.
    pub floodplain: f32,
    /// Oxbows per kilometre of meandering river.
    pub oxbows_per_km: f32,
    pub seed: u32,
}

impl MeanderParams {
    pub fn from_params(p: &Params) -> Self {
        MeanderParams {
            min_area_m2: p_f32(p, "min_area") * 1.0e6,
            width: p_f32(p, "width"),
            depth: p_f32(p, "depth"),
            sinuosity: p_f32(p, "sinuosity"),
            max_slope_deg: p_f32(p, "max_slope"),
            floodplain: p_f32(p, "floodplain"),
            oxbows_per_km: p_f32(p, "oxbows"),
            seed: p_seed_or(p, "seed", 1),
        }
    }
}

pub struct MeanderResult {
    pub height: Field,
    /// Oxbow lakes' water ([`NO_WATER`] elsewhere).
    pub water: Field,
    /// 1 on the flat floodplain, fading out at its edge.
    pub floodplain: Field,
    /// 1 in an oxbow (lake or older scar).
    pub oxbows: Field,
    /// The channels' centrelines (world metres), one per meandering river.
    pub channels: Vec<Vec<P2>>,
    /// The channels' widths at each point (metres).
    pub widths: Vec<Vec<f32>>,
    /// Each river's valley line (world metres), the meander belt's axis.
    pub axes: Vec<Vec<P2>>,
    /// Oxbows cut: (lakes, dry scars).
    pub oxbow_count: (usize, usize),
}

/// A river's valley line with what the channel needs along it, per point.
struct Axis {
    pts: Vec<P2>,
    arc: Vec<f32>,
    nrm: Vec<P2>,
    /// How much the river winds here: 0 straight, 1 the full sinuosity.
    wind: Vec<f32>,
    /// Floodplain level: the valley floor, never rising downstream.
    floor: Vec<f32>,
    width: Vec<f32>,
}

impl Axis {
    fn at(&self, s: f32) -> (P2, P2, f32) {
        let k = index_at(&self.arc, s);
        let i = (k.floor() as usize).min(self.pts.len() - 1);
        let j = (i + 1).min(self.pts.len() - 1);
        let f = k - i as f32;
        let lerp = |a: P2, b: P2| [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f];
        let pt = lerp(self.pts[i], self.pts[j]);
        let nm = lerp(self.nrm[i], self.nrm[j]);
        let l = nm[0].hypot(nm[1]).max(1e-6);
        (pt, [nm[0] / l, nm[1] / l], k)
    }

    /// The same axis run from its mouth up to its start (its left side is the other bank).
    fn reversed(&self) -> Axis {
        let total = *self.arc.last().unwrap_or(&0.0);
        let rev = |v: &[f32]| v.iter().rev().copied().collect::<Vec<_>>();
        Axis {
            pts: self.pts.iter().rev().copied().collect(),
            arc: self.arc.iter().rev().map(|a| total - a).collect(),
            nrm: self.nrm.iter().rev().map(|m| [-m[0], -m[1]]).collect(),
            wind: rev(&self.wind),
            floor: rev(&self.floor),
            width: rev(&self.width),
        }
    }
}

/// A channel centreline generated along an axis.
struct Curve {
    pts: Vec<P2>,
    /// Distance along the axis of each point.
    s: Vec<f32>,
    /// Sideways offset from the axis (metres, + to the axis's left).
    n: Vec<f32>,
    /// Phase of the bend (radians, growing downstream); bends' apexes at whole multiples of π.
    phi: Vec<f32>,
    /// Direction relative to the valley (radians, + turning left).
    theta: Vec<f32>,
}

/// Half the sideways swing of a sine-generated curve turning up to `omega`, as a share of its
/// wavelength along the channel.
fn swing(omega: f32) -> f32 {
    const N: usize = 256;
    let (mut n, mut lo, mut hi) = (0.0f32, 0.0f32, 0.0f32);
    for k in 0..N {
        let phi = (k as f32 + 0.5) / N as f32 * TAU;
        n += (omega * phi.sin()).sin() / N as f32;
        lo = lo.min(n);
        hi = hi.max(n);
    }
    0.5 * (hi - lo)
}

/// Generate a meandering centreline down `axis`: the turning angle follows the bend's phase
/// (`omega` at full winding), the wavelength follows the local width, both wander with noise in
/// world coordinates (`seed`, `salt`), and a gentle pull back towards the axis keeps the loops
/// inside a belt `belt` metres either side of a line `shift` metres to the axis's left (an older
/// channel the river has since moved away from).
///
/// The curve is grown from the river's mouth upstream: where a river starts moves with every
/// small change of the ground upstream (another head becomes the longest), where it ends does
/// not, so the loops stay put at every map size. Its first bend's phase belongs to the mouth's
/// place.
fn sine_curve(
    axis: &Axis,
    omega: f32,
    seed: u32,
    salt: u32,
    belt: f32,
    shift: f32,
    ds: f32,
) -> Curve {
    let up = grow_curve(&axis.reversed(), omega, seed, salt, belt, -shift, ds);
    let total = *axis.arc.last().unwrap_or(&0.0);
    // Turned round: the same points downstream first; sideways offsets to the other bank's
    // side and the phase growing downstream again. The angle to the valley is unchanged (both
    // the channel's and the valley's direction turn round).
    let rev = |v: &[f32], f: &dyn Fn(f32) -> f32| v.iter().rev().map(|&x| f(x)).collect();
    Curve {
        pts: up.pts.iter().rev().copied().collect(),
        s: rev(&up.s, &|s| (total - s).max(0.0)),
        n: rev(&up.n, &|n| -n),
        phi: rev(&up.phi, &|p| -p),
        theta: rev(&up.theta, &|t| t),
    }
}

#[allow(clippy::too_many_arguments)]
fn grow_curve(
    axis: &Axis,
    omega: f32,
    seed: u32,
    salt: u32,
    belt: f32,
    shift: f32,
    ds: f32,
) -> Curve {
    let total = *axis.arc.last().unwrap_or(&0.0);
    let mut c = Curve {
        pts: vec![],
        s: vec![],
        n: vec![],
        phi: vec![],
        theta: vec![],
    };
    let (start, _, _) = axis.at(0.0);
    let (mut s, mut n) = (0.0f32, 0.0f32);
    let lam_start = WAVELENGTH_WIDTHS * axis.width.first().copied().unwrap_or(1.0);
    let mut phi = TAU * (draw(seed, salt, 0) + fbm(seed, salt + 4, start, 4.0 * lam_start));
    let max_steps = ((total / ds) * 6.0) as usize + 16;
    for _ in 0..max_steps {
        if s >= total {
            break;
        }
        let (a, nm, k) = axis.at(s);
        let wind = at_index(&axis.wind, k);
        let wid = at_index(&axis.width, k);
        let lam0 = WAVELENGTH_WIDTHS * wid;
        let lam = lam0 * (1.0 + 0.25 * fbm(seed, salt + 1, a, 3.0 * lam0));
        let om = (omega * wind * (1.0 + 0.2 * fbm(seed, salt + 2, a, 4.0 * lam0))).max(0.0);
        let skew = 0.06 * fbm(seed, salt + 3, a, 2.0 * lam0);
        let flat = 0.02;
        let pull = 0.8 * (n / belt.max(1.0)).clamp(-1.5, 1.5).powi(3);
        let theta = om * phi.sin()
            + om.powi(3) * (skew * (3.0 * phi).cos() - flat * (3.0 * phi).sin())
            - pull;
        let lc = lam / bessel_j0(om).max(0.25);
        c.pts
            .push([a[0] + nm[0] * (n + shift), a[1] + nm[1] * (n + shift)]);
        c.s.push(s);
        c.n.push(n);
        c.phi.push(phi);
        c.theta.push(theta);
        s += theta.cos() * ds;
        n += theta.sin() * ds;
        s = s.max(0.0);
        phi += TAU * ds / lc;
    }
    let (end, nm, _) = axis.at(total);
    c.pts
        .push([end[0] + nm[0] * (n + shift), end[1] + nm[1] * (n + shift)]);
    c.s.push(total);
    c.n.push(n);
    c.phi.push(phi);
    c.theta.push(0.0);
    c
}

/// See the module notes. `guide`: rivers near this mask are found along it, as Rivers' Guide
/// leads them.
pub fn meanders(src: &Field, guide: Option<&Guide>, p: &MeanderParams) -> MeanderResult {
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.cell_m();
    let mut height = src.data.clone();
    let mut plain = vec![0.0f32; n];
    let mut ox_mask = vec![0.0f32; n];
    let mut lake_cell = vec![false; n];
    let mut out = MeanderResult {
        height: src.clone(),
        water: src.map(|_| NO_WATER),
        floodplain: Field::new(src.w, src.h, src.extent),
        oxbows: Field::new(src.w, src.h, src.extent),
        channels: vec![],
        widths: vec![],
        axes: vec![],
        oxbow_count: (0, 0),
    };
    let width = p.width.max(1.0);
    let lam_full = WAVELENGTH_WIDTHS * width;
    let omega = meander_angle(p.sinuosity.clamp(1.0, 4.0));
    // The plan (the rivers, their belts and channel lines, which old loops are left) is laid out
    // on the planning grid and in world metres, so it is the same at every map size; only
    // carving it uses this grid.
    let plan = plan_grid(src);
    let pm = plan.cell_m();
    let a0 = p.min_area_m2.max(pm * pm);
    let (stems, filled) = trunks(src, a0, guide);
    let mut done = 0;
    for (raw, area) in stems {
        if done >= MAX_RIVERS {
            break;
        }
        if length(&raw) < MIN_WAVELENGTHS * lam_full {
            continue;
        }
        // A stem running down another's floodplain (several outlets of one wide floor) joins
        // that river's belt instead of winding beside it.
        let shared = raw
            .iter()
            .filter(|&&q| cell_at(src, q).is_some_and(|c| plain[c] > 0.5))
            .count();
        if shared * 4 > raw.len() {
            continue;
        }
        done += 1;
        let step = pm.min(lam_full / 24.0).max(0.5);
        let (pts, from) = resample(&raw, step);
        let np = pts.len();
        let a_mouth = *area.last().unwrap();
        let wid: Vec<f32> = from
            .iter()
            .map(|&t| {
                let a = at_index(&area, t);
                width * (a / a_mouth).sqrt().clamp(WIDTH_MIN_SHARE, 1.0)
            })
            .collect();
        // The valley floor under the river, never rising downstream: across a lake its surface,
        // so a deep basin on the way does not drag the floor below it down to its bed.
        let mut floor: Vec<f32> = pts
            .iter()
            .map(|&q| filled.sample_world(q[0], q[1]))
            .collect();
        running_min(&mut floor);
        // Valley slope over about a wavelength either side.
        let arc0 = arc(&pts);
        let total0 = *arc0.last().unwrap();
        let win = (lam_full / step).round().max(1.0) as usize;
        let mut wind: Vec<f32> = (0..np)
            .map(|k| {
                let (i, j) = (k.saturating_sub(win), (k + win).min(np - 1));
                let run = (arc0[j] - arc0[i]).max(1e-3);
                let deg = ((floor[i] - floor[j]) / run).atan().to_degrees();
                let gentle = 1.0
                    - smoothstep(
                        0.75 * p.max_slope_deg,
                        1.25 * p.max_slope_deg.max(1e-3),
                        deg,
                    );
                let start = smoothstep(0.0, 2.0 * lam_full, arc0[k]);
                (STEEP_WIND + (1.0 - STEEP_WIND) * gentle) * start
            })
            .collect();
        // Smooth the winding along the river so loops fade in and out over a wavelength.
        let wsig = vec![win as f32 * 0.5; np];
        let ws: Vec<P2> = wind.iter().map(|&v| [v, 0.0]).collect();
        wind = smooth(&ws, &wsig).iter().map(|v| v[0]).collect();
        // The belt's axis: the river's line smoothed over about half a wavelength where it
        // winds (so loops swing about the valley, not about each kink of the grid course), and
        // hardly at all where it runs straight down a steep valley.
        let sig: Vec<f32> = (0..np)
            .map(|k| 1.0 + wind[k] * 0.5 * lam_full / step)
            .collect();
        let axis_pts = smooth(&pts, &sig);
        let tan = tangents(&axis_pts);
        let mut axis = Axis {
            arc: arc(&axis_pts),
            nrm: tan.iter().map(|t| [-t[1], t[0]]).collect(),
            pts: axis_pts,
            wind,
            floor,
            width: wid,
        };
        let _ = total0;
        let amp = swing(omega) * lam_full / bessel_j0(omega).max(0.25);
        let belt = 1.15 * amp + 0.5 * width;
        let ds = step.min(lam_full / 48.0).max(0.25);
        // Floodplain: flat across at the valley floor, as wide as asked and never narrower than
        // the belt, where the river winds; it fades into the land beyond.
        let half_plain = (0.5 * p.floodplain).max(belt + width);
        let edge = 0.8 * half_plain + 2.0 * mpp;
        // Ground up to this far above the valley floor is floodplain; higher is valley side.
        let cap = 2.0 * p.depth + FLOOR_RELIEF_M + FLOOR_CUT_SLOPE * half_plain;
        // Where the floor between the valley sides is narrower than the belt, the loops swing
        // less: the room either side is how far the ground stays within `cap` of the floor.
        let room: Vec<f32> = (0..axis.pts.len())
            .map(|k| {
                let (a, nm) = (axis.pts[k], axis.nrm[k]);
                let lim = axis.floor[k] + cap;
                [-1.0f32, 1.0]
                    .iter()
                    .map(|&sd| {
                        let mut t = 0.0;
                        while t < half_plain {
                            t += pm;
                            let q = [a[0] + nm[0] * sd * t, a[1] + nm[1] * sd * t];
                            if cell_at(src, q).is_none() || filled.sample_world(q[0], q[1]) > lim {
                                break;
                            }
                        }
                        t
                    })
                    .fold(f32::INFINITY, f32::min)
            })
            .collect();
        let fit: Vec<P2> = (0..axis.pts.len())
            .map(|k| [smoothstep(0.2, 1.0, (room[k] - 0.5 * width) / belt), 0.0])
            .collect();
        let fit = smooth(&fit, &vec![win as f32 * 0.5; fit.len()]);
        for (wd, f) in axis.wind.iter_mut().zip(&fit) {
            *wd = STEEP_WIND + (*wd - STEEP_WIND).max(0.0) * f[0];
        }
        let chan = sine_curve(&axis, omega, p.seed, 0, belt, 0.0, ds);
        // The floodplain is wide: its distance is measured to a coarser copy of the axis (a few
        // metres off on its bends), indexed back onto the axis's own points.
        let (coarse, back) = resample(&axis.pts, (0.05 * half_plain).max(step));
        let mut near_axis = nearest(src, &coarse, half_plain + edge);
        for t in near_axis.t.iter_mut() {
            *t = at_index(&back, *t);
        }
        for c in 0..n {
            let d = near_axis.d[c];
            if !d.is_finite() {
                continue;
            }
            let k = near_axis.t[c];
            let wnd = ((at_index(&axis.wind, k) - STEEP_WIND) / (1.0 - STEEP_WIND)).max(0.0);
            // The edge wanders, so the foot of the valley side is no ruled line.
            let wobble = 1.0 + 0.3 * fbm(p.seed, 50, cell_world(src, c), 0.8 * half_plain);
            let hp = half_plain * wnd * wobble;
            if hp <= 0.0 {
                continue;
            }
            let t = 1.0 - smoothstep(hp, hp + edge * wnd.max(0.2) * wobble, d);
            let target = at_index(&axis.floor, k);
            if height[c] > target {
                // Only ground already near the floor is levelled; valley sides stand.
                let above = height[c] - target;
                let near_floor = 1.0 - smoothstep(cap, 3.0 * cap, above);
                height[c] -= t * near_floor * above;
                plain[c] = plain[c].max(t * near_floor);
            } else {
                plain[c] = plain[c].max(t);
            }
        }
        // Channel: its bed falls all the way downstream; the cut bank on the outside of a bend
        // is steep and the deepest water lies beside it, the inside rises gently (a point bar).
        let nc = chan.pts.len();
        let mut bed = vec![0.0f32; nc];
        let mut cw = vec![0.0f32; nc];
        for j in 0..nc {
            let (_, _, k) = axis.at(chan.s[j]);
            let wnd = at_index(&axis.wind, k);
            let fade = smoothstep(0.0, lam_full, chan.s[j]);
            cw[j] = at_index(&axis.width, k);
            bed[j] = at_index(&axis.floor, k) - p.depth * (0.35 + 0.65 * wnd) * fade;
        }
        running_min(&mut bed);
        let kappa: Vec<f32> = (0..nc)
            .map(|j| {
                let (a, b) = (j.saturating_sub(2), (j + 2).min(nc - 1));
                let len = (chan.s[b] - chan.s[a]).abs().max(ds);
                (chan.theta[b] - chan.theta[a]) / len
            })
            .collect();
        let kref = 2.0 * TAU * omega.max(0.2) / (lam_full / bessel_j0(omega).max(0.25));
        let near_ch = nearest(src, &chan.pts, 1.7 * width + 2.0 * mpp);
        #[allow(clippy::needless_range_loop)]
        for c in 0..n {
            let d = near_ch.d[c];
            if !d.is_finite() {
                continue;
            }
            let j = near_ch.t[c];
            let hw = (0.5 * at_index(&cw, j)).max(0.75 * mpp);
            let kap = at_index(&kappa, j);
            let bend = smoothstep(0.0, kref, kap.abs());
            // + on the inside of the bend.
            let inside = near_ch.side[c] * kap.signum();
            let v = d * inside;
            let x0 = -0.35 * bend * hw;
            let reach_in = hw * (1.0 + 0.7 * bend);
            let b = at_index(&bed, j);
            let top = at_index(&axis.floor, axis.at(at_index(&chan.s, j)).2).max(b);
            let deep = top - b;
            let lowered = if v >= x0 {
                let f = ((v - x0) / (reach_in - x0)).clamp(0.0, 1.0);
                deep * (1.0 - f * f)
            } else {
                let f = ((x0 - v) / (hw + x0).max(0.5 * mpp)).clamp(0.0, 1.0);
                deep * (1.0 - f.powi(4))
            };
            if lowered > 0.0 && height[c] > top - lowered {
                // Never a slot through a valley side.
                let g = 1.0 - smoothstep(cap, 2.0 * cap, height[c] - top);
                height[c] -= g * (height[c] - (top - lowered));
            }
        }
        // Oxbows: loops of older channels, cut off and left on the floodplain away from the
        // river. Young ones hold a lake; older ones are shallow dry scars.
        // Which old loops fit is judged on the planning grid.
        let near_check = nearest(&plan, &chan.pts, 2.5 * width + 2.0 * pm);
        let plan_axis = nearest(&plan, &coarse, half_plain + edge);
        let meander_km = axis
            .arc
            .windows(2)
            .zip(&axis.wind)
            .map(|(s, &wd)| (s[1] - s[0]) * ((wd - STEEP_WIND) / (1.0 - STEEP_WIND)).max(0.0))
            .sum::<f32>()
            / 1000.0;
        let wanted = (p.oxbows_per_km.max(0.0) * meander_km).round() as usize;
        let mut cands: Vec<(f32, Vec<P2>, Vec<f32>, f32)> = Vec::new();
        // Older belts lie to either side of today's, further out the older they are.
        for old in 1..=6u32 {
            let side = if old % 2 == 0 { -1.0 } else { 1.0 };
            let shift = side * belt * (0.9 + 0.55 * ((old - 1) / 2) as f32);
            let oc = sine_curve(&axis, omega * 1.05, p.seed, 100 * old, belt, shift, ds);
            let m = oc.pts.len();
            for j in 1..m {
                // An apex: the old channel's direction crosses the valley's.
                if (oc.theta[j - 1] < 0.0) == (oc.theta[j] < 0.0) {
                    continue;
                }
                let (pa, s_ap) = (oc.phi[j], oc.s[j]);
                let (_, _, ka) = axis.at(s_ap);
                if at_index(&axis.wind, ka) < 0.6 {
                    continue;
                }
                let mut lo = j;
                while lo > 0 && pa - oc.phi[lo - 1] < 0.62 * PI {
                    lo -= 1;
                }
                let mut hi = j;
                while hi + 1 < m && oc.phi[hi + 1] - pa < 0.62 * PI {
                    hi += 1;
                }
                if hi - lo < 4 {
                    continue;
                }
                let arcpts: Vec<P2> = oc.pts[lo..=hi].to_vec();
                let ok = arcpts.iter().enumerate().all(|(q, &pt)| {
                    let Some(cell) = cell_at(&plan, pt) else {
                        return false;
                    };
                    let (_, _, kk) = axis.at(oc.s[lo + q]);
                    near_check.d[cell] > 2.0 * at_index(&axis.width, kk)
                        && plan_axis.d[cell] < half_plain - 0.5 * width
                });
                if !ok {
                    continue;
                }
                let wds: Vec<f32> = (lo..=hi)
                    .map(|q| at_index(&axis.width, axis.at(oc.s[q]).2))
                    .collect();
                // Which loops are left, and how old each is, belongs to the bend (counted from
                // the mouth), not to a point a cell might move.
                let bend = (pa / PI).round() as i32 as u32;
                let key = draw(p.seed, 7 + old, bend);
                cands.push((key, arcpts, wds, draw(p.seed, 31 + old, bend)));
            }
        }
        cands.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut taken: Vec<bool> = vec![false; plan.data.len()];
        let mut accepted = 0;
        for (_, arcpts, wds, age) in cands {
            if accepted >= wanted {
                break;
            }
            let young = age < 0.6;
            let maxw = wds.iter().cloned().fold(0.0f32, f32::max);
            // Keep clear of the oxbows already cut.
            let near_p = nearest(&plan, &arcpts, 0.6 * maxw + 2.0 * pm);
            let cells_p: Vec<usize> = (0..taken.len())
                .filter(|&c| near_p.d[c].is_finite())
                .collect();
            if cells_p.iter().any(|&c| taken[c]) {
                continue;
            }
            for &c in &cells_p {
                taken[c] = true;
            }
            let near_o = nearest(src, &arcpts, 0.6 * maxw + 2.0 * mpp);
            let cells: Vec<usize> = (0..n).filter(|&c| near_o.d[c].is_finite()).collect();
            accepted += 1;
            if young {
                out.oxbow_count.0 += 1;
            } else {
                out.oxbow_count.1 += 1;
            }
            let m = arcpts.len() as f32 - 1.0;
            for &c in &cells {
                let t = near_o.t[c];
                // Crescent: full width in the middle, tapering to points at the ends.
                let taper = (PI * (t / m.max(1.0))).sin().max(0.0).sqrt();
                let hw = 0.5 * at_index(&wds, t) * if young { 0.9 } else { 1.1 } * taper;
                let d = near_o.d[c];
                if d >= hw || hw <= 0.0 {
                    continue;
                }
                let dep = p.depth * if young { 0.9 } else { 0.3 };
                let f = d / hw;
                height[c] -= dep * (1.0 - f * f);
                ox_mask[c] = ox_mask[c].max(1.0 - f * f);
                if young {
                    lake_cell[c] = true;
                }
            }
        }
        out.channels.push(chan.pts.clone());
        out.widths.push(cw);
        out.axes.push(axis.pts.clone());
    }
    // Oxbow lakes: each connected oxbow holds flat water just below the lowest ground around
    // it, so it is a closed lake that never spills.
    let mut water = vec![NO_WATER; n];
    let mut seen = vec![false; n];
    for s in 0..n {
        if !lake_cell[s] || seen[s] {
            continue;
        }
        seen[s] = true;
        let (mut todo, mut comp, mut rim) = (vec![s], vec![], f32::INFINITY);
        while let Some(i) = todo.pop() {
            comp.push(i);
            let (x, y) = (i % w, i / w);
            for (ok, j) in [
                (x > 0, i.wrapping_sub(1)),
                (x + 1 < w, i + 1),
                (y > 0, i.wrapping_sub(w)),
                (y + 1 < hh, i + w),
            ] {
                if !ok {
                    // An oxbow at the border would drain off the map.
                    rim = f32::NEG_INFINITY;
                    continue;
                }
                if lake_cell[j] {
                    if !seen[j] {
                        seen[j] = true;
                        todo.push(j);
                    }
                } else {
                    rim = rim.min(height[j]);
                }
            }
        }
        let level = rim - OXBOW_FREEBOARD_M;
        for &i in &comp {
            if height[i] < level {
                water[i] = level;
            }
        }
    }
    out.height = Field {
        data: height,
        ..src.clone()
    };
    out.water = Field {
        data: water,
        ..src.clone()
    };
    out.floodplain = Field {
        data: plain,
        ..src.clone()
    };
    out.oxbows = Field {
        data: ox_mask,
        ..src.clone()
    };
    out
}

node!(
    Meanders,
    NodeSchema::new(
        "meanders",
        "Meanders",
        "Simulate",
        "Makes rivers on gentle ground wind in loops across a flat floodplain, leaving cut-off oxbow lakes beside them. Put it before Rivers, and wire its Water into Rivers' Water to keep the oxbow lakes."
    )
    .synonyms(&[
        "meander",
        "oxbow",
        "oxbow lake",
        "floodplain",
        "winding river",
        "bends",
        "loops",
        "sinuous",
        "lowland river",
        "point bar",
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional_mask_only("guide"))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("water", DataKind::Height))
    .output(PinSchema::new("floodplain", DataKind::Mask))
    .output(PinSchema::new("oxbows", DataKind::Mask))
    .param(ParamSchema::float(
        "sinuosity",
        "Winding",
        "How much longer the river is than its valley where the ground is gentle: 1 = straight, 1.5 = gentle bends, 2.5 = tight loops.",
        Unit::Ratio,
        1.0,
        3.5,
        1.8
    ).key())
    .param(ParamSchema::float(
        "width",
        "Channel width",
        "Width of the river at its mouth. Each loop is about twelve channel widths long down the valley.",
        Unit::Metres,
        5.0,
        500.0,
        60.0
    ).key())
    .param(ParamSchema::float(
        "floodplain",
        "Floodplain width",
        "Width of the flat valley floor the river winds across. It is never narrower than the loops themselves.",
        Unit::Metres,
        0.0,
        8000.0,
        1500.0
    ).key())
    .param(ParamSchema::float(
        "max_slope",
        "Meanders below",
        "Rivers wind where their valley falls more gently than this angle, and run nearly straight down steeper valleys.",
        Unit::Degrees,
        0.05,
        10.0,
        1.0
    ))
    .param(ParamSchema::float(
        "depth",
        "Channel depth",
        "How deep the channel is cut into the floodplain.",
        Unit::Metres,
        0.5,
        30.0,
        3.0
    ))
    .param(ParamSchema::float(
        "oxbows",
        "Oxbows per km",
        "How many old cut-off loops lie on the floodplain for each kilometre of winding river. Young ones hold a lake, older ones are dry scars.",
        Unit::None,
        0.0,
        3.0,
        0.4
    ))
    .param(
        ParamSchema::float(
            "min_area",
            "Catchment to wind",
            "How much land (in square kilometres) must drain into a river before it winds. Smaller streams are left to Rivers.",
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
        "Changes where the loops swing and which old loops are left, without changing how much the river winds.",
        1
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let guide = opt_field(inputs, 1).map(|mask| Guide {
            mask,
            width: p_f32(p, "guide_width"),
            strength: 1.0,
        });
        let r = meanders(src, guide.as_ref(), &MeanderParams::from_params(p));
        let _ = ctx;
        Ok(vec![height(r.height), height(r.water), mask(r.floodplain), mask(r.oxbows)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    /// A gently tilted valley 12 km long (falling 0.06% towards x = 0) between hills, a river
    /// along its floor.
    pub(crate) fn lowland(res: u32) -> Field {
        let size = 12000.0;
        Field::from_fn(res, res, Extent::square(size), move |x, y| {
            let c = size / res as f32;
            let (wx, wy) = ((x as f32 + 0.5) * c, (y as f32 + 0.5) * c);
            let across = (wy - 6000.0).abs();
            20.0 + 0.0006 * wx + (across - 2500.0).max(0.0) * 0.06 + 0.0004 * across
        })
    }

    fn params() -> MeanderParams {
        MeanderParams {
            min_area_m2: 5.0e6,
            width: 80.0,
            depth: 3.0,
            sinuosity: 1.8,
            max_slope_deg: 1.0,
            floodplain: 2500.0,
            oxbows_per_km: 0.5,
            seed: 3,
        }
    }

    /// Sinuosity of a channel over its middle, where it winds fully: its length over the
    /// straight distance between its ends.
    fn sinuosity(line: &[P2]) -> f32 {
        let (a, b) = (line.len() / 5, 4 * line.len() / 5);
        length(&line[a..b]) / dist(line[a], line[b])
    }

    #[test]
    fn a_lowland_river_winds_as_asked_and_is_deterministic() {
        let f = lowland(240);
        let r = meanders(&f, None, &params());
        assert!(!r.channels.is_empty(), "a river winds");
        let s = sinuosity(&r.channels[0]);
        assert!((s - 1.8).abs() < 0.35, "sinuosity {s}");
        let again = meanders(&f, None, &params());
        assert_eq!(r.height.data, again.height.data);
        assert_eq!(r.water.data, again.water.data);
        let other = meanders(
            &f,
            None,
            &MeanderParams {
                seed: 4,
                ..params()
            },
        );
        assert_ne!(r.height.data, other.height.data, "the seed moves the loops");
        // A straighter setting is straighter.
        let low = meanders(
            &f,
            None,
            &MeanderParams {
                sinuosity: 1.2,
                ..params()
            },
        );
        assert!(sinuosity(&low.channels[0]) < s - 0.3);
    }

    /// The same valley at two map sizes winds the same river: its channel (drawn at its width
    /// on the coarser grid), oxbows and floodplain agree to within a coarse cell, and the
    /// channel lines lie within two coarse cells of each other.
    #[test]
    fn meanders_land_in_the_same_place_at_every_map_size() {
        let (lo, hi) = (
            meanders(&lowland(512), None, &params()),
            meanders(&lowland(1024), None, &params()),
        );
        let grid = Field::new(512, 512, Extent::square(12000.0));
        let chan = |r: &MeanderResult| {
            let lines: Vec<&[P2]> = r.channels.iter().map(|l| l.as_slice()).collect();
            let (near, _) = nearest_many(&grid, &lines, 0.5 * params().width, |_| {
                0.5 * params().width
            });
            near.d.iter().map(|d| d.is_finite()).collect::<Vec<_>>()
        };
        let ox = |r: &MeanderResult| agree::reduce(&r.oxbows, 512, 512, |c| r.oxbows.data[c] > 0.3);
        let plain = |r: &MeanderResult| {
            agree::reduce(&r.floodplain, 512, 512, |c| r.floodplain.data[c] > 0.5)
        };
        let m = agree::overlap(&chan(&lo), &chan(&hi), 512, 1);
        let o = agree::overlap(&ox(&lo), &ox(&hi), 512, 1);
        let f = agree::overlap(&plain(&lo), &plain(&hi), 512, 1);
        let cell = 12000.0 / 512.0;
        let l = agree::lines_within(&lo.channels, &hi.channels, 2.0 * cell);
        eprintln!(
            "meanders 512 vs 1024: channel overlap {m:.3}, oxbows {o:.3}, floodplain {f:.3}, lines within 2 cells {l:.3}"
        );
        assert!(
            m > 0.8 && o > 0.8 && f > 0.8 && l > 0.9,
            "channel {m:.3}, oxbows {o:.3}, floodplain {f:.3}, lines {l:.3}"
        );
    }

    #[test]
    fn a_steep_valley_keeps_a_nearly_straight_river() {
        // The same valley falling 3% (1.7°): above the 1° meander slope.
        let size = 12000.0;
        let f = Field::from_fn(240, 240, Extent::square(size), move |x, y| {
            let c = size / 240.0;
            let (wx, wy) = ((x as f32 + 0.5) * c, (y as f32 + 0.5) * c);
            let across = (wy - 6000.0).abs();
            20.0 + 0.03 * wx + (across - 2500.0).max(0.0) * 0.06 + 0.0004 * across
        });
        let r = meanders(&f, None, &params());
        let s = sinuosity(&r.channels[0]);
        assert!(s < 1.1, "sinuosity {s}");
    }

    #[test]
    fn the_channel_falls_downstream_and_oxbows_hold_flat_lakes_off_the_river() {
        // Cells of 25 m: the 80 m channel spans a few, so the lowest ground near the line is its
        // bed, not wherever the cell centres happen to fall across it.
        let f = lowland(480);
        let r = meanders(&f, None, &params());
        // Never raised.
        assert!(r.height.data.iter().zip(&f.data).all(|(a, b)| a <= b));
        // Along the channel the lowest ground falls (or stays level) downstream.
        let line = &r.channels[0];
        // (The lowest ground within a cell of the line.)
        let low = |pt: P2| {
            let c = to_cell(&r.height, pt);
            let (x, y) = (c[0].round() as i64, c[1].round() as i64);
            let mut m = f32::INFINITY;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    m = m.min(r.height.get_clamped(x + dx, y + dy));
                }
            }
            m
        };
        let mut last = f32::INFINITY;
        for pt in line.iter().step_by(4) {
            let z = low(*pt);
            assert!(z <= last + 0.3, "bed rises {:.2} m at {pt:?}", z - last);
            last = last.min(z);
        }
        let (lakes, scars) = r.oxbow_count;
        assert!(lakes + scars >= 2, "{lakes} lakes, {scars} scars");
        // Lake water is flat in each lake, stands below every dry cell around it, and lies
        // off the river.
        let w = 480usize;
        let wet: Vec<bool> = (0..w * w)
            .map(|i| r.water.data[i] > r.height.data[i])
            .collect();
        assert!(wet.iter().any(|&b| b), "an oxbow lake");
        let near = nearest(&r.height, line, 80.0);
        for i in 0..w * w {
            if !wet[i] {
                continue;
            }
            assert!(near.d[i].is_infinite(), "a lake on the river at {i}");
            for j in [i - 1, i + 1, i - w, i + w] {
                if wet[j] {
                    assert_eq!(r.water.data[j], r.water.data[i]);
                } else {
                    assert!(r.height.data[j] >= r.water.data[i], "a lake spills at {j}");
                }
            }
        }
    }
}
