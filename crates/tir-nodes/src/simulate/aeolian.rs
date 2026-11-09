//! Dunes: a field of sand dunes built from the shapes real dune fields take, as a pure function
//! of world position, then settled so no face stands steeper than the angle of repose.
//!
//! Every dune has the profile wind gives sand (Bagnold 1941; Lancaster 1995, "Geomorphology of
//! Desert Dunes"): a gentle windward back of about 9°, convex near the top, a sharp brink and a
//! lee slip face at the angle of repose. What differs between forms is where the brinks run
//! (Wasson & Hyde 1983; Rubin & Hunter 1987):
//!
//! - Transverse: crest lines across the wind, laid out by a phase field. Low-frequency warps
//!   make them sinuous and vary their spacing, folded segments make them crescentic (cusps
//!   pointing downwind), and pairs of phase dislocations end crests and fork them into the
//!   Y-junctions every real field shows (the pattern defects of Werner & Kocurek 1999,
//!   "Bedform spacing from defect dynamics", Geology 27). Interdunes are smooth and flat.
//! - Barchan: separate crescents on bare ground, horns pointing downwind.
//! - Linear (seif): long sharp ridges along the wind with flat corridors between, the slip face
//!   swapping sides along the crest, and Y-junctions where ridges merge.
//! - Star: pyramidal peaks with three to five sharp radiating arms.
//! - Parabolic: vegetated coastal dunes, U-shaped, with a steep nose downwind and arms trailing
//!   upwind round a blowout hollow (Hesp 2002, "Foredunes and blowouts", Geomorphology 48).
//!
//! The pattern is a function of world coordinates and the seed only, so a preview and a build
//! at any resolution draw the same dunes, neighbouring tiles join, and the result is the same
//! on any number of threads. The shapes are drawn, not simulated, so a cook takes moments.

use crate::noise::{Fractal, gradient};
use crate::shapes::{avalanche, node};
use crate::util::*;
use std::f32::consts::{PI, TAU};
use tir_core::hash::{hash_u32, hash2};
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, ParamValue, Params,
    PinSchema, SliderRename, Unit, Value,
};

/// Angle of repose of dry sand: the slip faces.
pub(crate) const REPOSE_DEG: f32 = 33.0;
/// Mean slope of a windward back (Lancaster 1995: 5–15°).
const BACK_DEG: f32 = 9.0;
/// A seif ridge's flanks (Lancaster 1995: 10–20°), so its base is 6–10 times its height.
const SEIF_FLANK_DEG: f32 = 14.0;
/// A star dune arm's flanks: steep near its crest (the side away from the slip face), then the
/// gentle slope of the dune's mass.
const STAR_FLANK_DEG: f32 = 26.0;
const STAR_MASS_DEG: f32 = 13.0;
/// A parabolic dune's vegetated arms: their flanks.
const ARM_DEG: f32 = 20.0;
const ARM_IN_DEG: f32 = 14.0;
/// Side of the cells (dune spacings) that may each hold one pair of crest-ending defects, for
/// transverse crests and for linear ridges (whose pairs lie further apart).
const DEFECT_CELL: f32 = 3.0;
const DEFECT_CELL_LINEAR: f32 = 4.0;
/// The most of the ground between two seif crests their bases may cover: the rest is flat
/// corridor (real seif fields are a third or more interdune; Lancaster 1995).
const SEIF_BASE_SHARE: f32 = 0.6;

/// A pair of opposite phase dislocations (spacings): cores 1 (upwind or left) and 2, the unit
/// axis from 1 to 2, the sign of the pair, and the radii its phase fades out between.
struct Pair {
    a1: f32,
    c1: f32,
    a2: f32,
    c2: f32,
    axis: (f32, f32),
    sign: f32,
    r0: f32,
    r1: f32,
}

/// The wind regime and sand supply a dune form stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Transverse,
    Barchan,
    Linear,
    Star,
    Parabolic,
}

impl Form {
    fn parse(s: &str) -> Form {
        match s {
            "barchan" => Form::Barchan,
            "linear" => Form::Linear,
            "star" => Form::Star,
            "parabolic" => Form::Parabolic,
            _ => Form::Transverse,
        }
    }

    /// Mean sand depth over the dune height when Sand supply is left at 0: plentiful for
    /// transverse ridges, scarce for barchans.
    fn supply(self) -> f32 {
        match self {
            Form::Transverse => 0.25,
            Form::Barchan => 0.1,
            Form::Linear => 0.2,
            Form::Star => 0.3,
            Form::Parabolic => 0.2,
        }
    }
}

/// What the Dunes node draws, from its params.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DuneParams {
    pub spacing: f32,
    pub height: f32,
    /// Compass direction the wind blows towards, degrees.
    pub direction: f32,
    /// How far the wind swings either way, degrees.
    pub spread: f32,
    pub variation: f32,
    /// Mean depth of loose sand, metres; 0 for the form's own.
    pub supply: f32,
    pub seed: u32,
    /// Mean reach of a star dune's arms, metres; 0 for about the spacing.
    pub arm_length: f32,
    /// Height and spacing of the small dunes riding on the big ones, metres; no small dunes
    /// at 0 height, and a sixth of the big spacing at 0 spacing.
    pub small_height: f32,
    pub small_spacing: f32,
}

/// Uniform cubic Hermite fall from 1 at 0 to 0 at 1, leaving 1 at a slope of `M0` times the
/// mean and arriving flat: a windward back, rising right to a sharp brink and concave at its toe.
#[inline]
fn back(x: f32) -> f32 {
    const M0: f32 = 1.1;
    if x <= 0.0 {
        1.0
    } else if x >= 1.0 {
        0.0
    } else {
        let (x2, x3) = (x * x, x * x * x);
        (2.0 * x3 - 3.0 * x2 + 1.0) - M0 * (x3 - 2.0 * x2 + x)
    }
}

/// The larger of `a` and `b`, rounded over a blend `k` wide (polynomial smooth maximum), so two
/// slopes meet without a crease.
#[inline]
fn smooth_max(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0.0 {
        return a.max(b);
    }
    let h = (0.5 + 0.5 * (a - b) / k).clamp(0.0, 1.0);
    b + (a - b) * h + k * h * (1.0 - h)
}

/// An angle wrapped into −π..π.
#[inline]
fn wrap_pi(t: f32) -> f32 {
    t - TAU * ((t + PI) / TAU).floor()
}

/// The dune field's shape at any world point: the form, its sizes in metres, and the wind's
/// frame. Distances along the wind are `a`, across it `c` (both metres).
struct Sampler {
    form: Form,
    /// Dune spacing and height, metres.
    l: f32,
    h: f32,
    /// Unit wind vector (towards), world axes.
    wa: (f32, f32),
    seed: u32,
    var: f32,
    /// Sand supply over the form's own (1 = usual).
    more: f32,
    /// Wind variability, 0..1 of its 90° range.
    spread: f32,
    tan_r: f32,
    /// Horizontal run of a windward back per metre of its height.
    back_run: f32,
    /// Mean star arm reach, metres.
    arm: f32,
}

impl Sampler {
    fn new(form: Form, p: DuneParams) -> Sampler {
        let dir = p.direction.to_radians();
        let more = if p.supply > 0.0 {
            p.supply / p.height.max(1e-3) / form.supply()
        } else {
            1.0
        };
        Sampler {
            form,
            l: p.spacing.max(1.0),
            h: p.height.max(0.0),
            wa: (dir.sin(), -dir.cos()),
            seed: p.seed,
            var: p.variation.clamp(0.0, 1.0),
            more: more.clamp(0.1, 10.0),
            spread: (p.spread / 90.0).clamp(0.0, 1.0),
            tan_r: REPOSE_DEG.to_radians().tan(),
            back_run: more.sqrt().clamp(0.6, 1.8) / BACK_DEG.to_radians().tan(),
            arm: if p.arm_length > 0.0 {
                p.arm_length.clamp(0.05 * p.spacing, 1.6 * p.spacing)
            } else {
                0.9 * p.spacing
            },
        }
    }

    /// A uniform 0..1 draw for cell (`cx`, `cy`) and `purpose`; nested hashes, so no two
    /// purposes share a sequence.
    #[inline]
    fn rnd(&self, cx: i32, cy: i32, purpose: u32) -> f32 {
        hash2(cx, cy, hash_u32(self.seed ^ hash_u32(purpose)))
    }

    #[inline]
    fn noise(&self, x: f32, y: f32, purpose: u32) -> f32 {
        gradient(x, y, hash_u32(self.seed ^ hash_u32(purpose)))
    }

    #[inline]
    fn fbm(&self, x: f32, y: f32, purpose: u32) -> f32 {
        Fractal {
            octaves: 2,
            lacunarity: 2.0,
            gain: 0.5,
            seed: hash_u32(self.seed ^ hash_u32(purpose)),
        }
        .fbm(x, y)
    }

    /// Brink height of the crest passing through (`a`, `c`): the dune height, varied smoothly
    /// along and between crests by Variation, and rising and falling along each crest into
    /// summits and saddles a spacing or so apart.
    #[inline]
    fn crest(&self, a: f32, c: f32) -> f32 {
        let n = self.fbm(a / (3.0 * self.l), c / (3.0 * self.l), 0x51);
        let m = self.noise(a / (0.9 * self.l), c / (0.9 * self.l), 0x52);
        self.h * (1.0 + self.var * (0.9 * n + 0.5 * m)).clamp(0.25, 1.8)
    }

    /// Spacings (`pa`, `pc`) moved by slow swirls and smaller eddies, so crests bunch up and
    /// spread apart, and no crest runs a clean curve (more with Variation).
    #[inline]
    fn warp(&self, pa: f32, pc: f32) -> (f32, f32) {
        let k = 0.12 + 0.3 * self.var;
        let (u, v) = (pa / 2.7, pc / 2.7);
        let (u2, v2) = (pa / 0.85, pc / 0.85);
        (
            pa + k * (self.noise(u, v, 0x71) + 0.3 * self.noise(u2, v2, 0x73)),
            pc + k * (self.noise(u, v, 0x72) + 0.3 * self.noise(u2, v2, 0x74)),
        )
    }

    /// A dune's height at `d` metres downwind of its brink, `hb` high: the slip face at repose
    /// downwind, the windward back upwind.
    #[inline]
    fn profile(&self, d: f32, hb: f32) -> f32 {
        if d >= 0.0 {
            hb - d * self.tan_r
        } else {
            hb * back(-d / (hb * self.back_run).max(1e-3))
        }
    }

    /// The phase the crest-ending defects add at (`pa`, `pc`) (spacings along and across the
    /// wind), and the distance to the nearest defect core. Each defect cell may hold a pair of
    /// opposite phase dislocations: between them one extra crest runs, ending at both, so the
    /// crests fork there in a Y. The pair's phase is faded out beyond it (whole turns only
    /// inside, so nothing jumps). `along`: the pair lies along the wind (linear ridges), else
    /// across it. For linear ridges the distance is to the nearest core where a crest starts,
    /// and the third value the distance to the nearest Y-junction core (else infinite).
    fn defects(&self, pa: f32, pc: f32, along: bool) -> (f32, f32, f32) {
        let (mut ph, mut near, mut merge) = (0.0f32, f32::INFINITY, f32::INFINITY);
        self.each_pair(pa, pc, along, |p, r| {
            let (pa1, pc1, pa2, pc2) = (p.a1, p.c1, p.a2, p.c2);
            let (da, dc) = p.axis;
            // Angle round a core with its branch cut along the pair's axis, so the two cuts
            // cancel beyond the second core and the jump lies only between them.
            // Linear ridges wind round a core over a stretch along the wind, so a ridge joins
            // its neighbour at a narrow angle in a Y, not in a hook.
            let squeeze = if along { 6.0 } else { 1.0 };
            let angle = |oa: f32, oc: f32| {
                let (va, vc) = (pa - oa, pc - oc);
                (-(da * vc - dc * va)).atan2(-(da * va + dc * vc) / squeeze)
            };
            ph += p.sign * (1.0 - smoothstep(p.r0, p.r1, r)) * (angle(pa1, pc1) - angle(pa2, pc2))
                / TAU;
            // Linear ridges fork only where a crest that set out on its own reaches a
            // neighbour, so their Y-junctions open upwind; the other core is where the new
            // crest starts.
            let (d1, d2) = ((pa - pa1).hypot(pc - pc1), (pa - pa2).hypot(pc - pc2));
            if !along {
                near = near.min(d1.min(d2));
            } else if p.sign > 0.0 {
                near = near.min(d1);
                merge = merge.min(d2);
            } else {
                near = near.min(d2);
                merge = merge.min(d1);
            }
        });
        (ph, near, merge)
    }

    /// Calls `f` with every crest-ending defect pair whose phase reaches (`pa`, `pc`), and the
    /// distance to its middle (spacings).
    fn each_pair(&self, pa: f32, pc: f32, along: bool, mut f: impl FnMut(&Pair, f32)) {
        let chance = (if along { 0.6 } else { 0.35 } + 0.6 * self.spread).min(0.95);
        let cell = if along {
            DEFECT_CELL_LINEAR
        } else {
            DEFECT_CELL
        };
        let (gx, gy) = ((pa / cell).floor() as i32, (pc / cell).floor() as i32);
        for oy in -1..=1 {
            for ox in -1..=1 {
                let (cx, cy) = (gx + ox, gy + oy);
                if self.rnd(cx, cy, 1) >= chance {
                    continue;
                }
                let ma = (cx as f32 + 0.15 + 0.7 * self.rnd(cx, cy, 2)) * cell;
                let mc = (cy as f32 + 0.15 + 0.7 * self.rnd(cx, cy, 3)) * cell;
                let r4 = self.rnd(cx, cy, 4);
                let sep = if along {
                    2.0 + 1.5 * r4
                } else {
                    1.0 + 2.0 * r4
                };
                let r = (pa - ma).hypot(pc - mc);
                // Whole turns inside r0, fading to nothing by r1 (< the cell, so the 3 × 3
                // cells round a point hold every pair that reaches it).
                let r0 = 0.5 * sep + 0.5;
                let r1 = r0 + if along { 1.5 } else { 1.2 };
                if r >= r1 {
                    continue;
                }
                let beta = (self.rnd(cx, cy, 5) - 0.5) * 0.8;
                let (da, dc) = if along {
                    (beta.cos(), beta.sin())
                } else {
                    (beta.sin(), beta.cos())
                };
                let pair = Pair {
                    a1: ma - 0.5 * sep * da,
                    c1: mc - 0.5 * sep * dc,
                    a2: ma + 0.5 * sep * da,
                    c2: mc + 0.5 * sep * dc,
                    axis: (da, dc),
                    sign: if self.rnd(cx, cy, 6) < 0.5 { 1.0 } else { -1.0 },
                    r0,
                    r1,
                };
                f(&pair, r);
            }
        }
    }

    /// Crest phase of transverse dunes (whole numbers on the brinks, rising downwind), and the
    /// distance to the nearest defect core, in spacings.
    fn phase_transverse(&self, a: f32, c: f32) -> (f32, f32, f32) {
        let (pa, pc) = self.warp(a / self.l, c / self.l);
        // Crests wander across the wind...
        let wander = self.fbm(pc / 2.5, pa / 5.0, 0x11);
        // ...fold into crescents whose cusps point downwind (scarce sand folds them more)...
        let lunate = (0.9 + 0.8 * self.spread) * (1.0 / self.more).clamp(0.7, 2.0);
        let f = self.noise(
            pc / 1.2 + 0.35 * self.noise(pa / 3.0, pc / 3.0, 0x13),
            pa / 2.5,
            0x12,
        );
        let fold = (f * f + 0.002).sqrt();
        // ...each crest a chain of smaller crescents, the brinks of the dunes riding on it...
        let g = self.noise(
            pc / 0.4 + 0.4 * self.noise(pa / 1.2, pc / 1.2, 0x16),
            pa / 1.5,
            0x15,
        );
        let crenel = (0.04 + 0.1 * self.var) * (g * g + 0.001).sqrt();
        // ...and close up and spread apart.
        let stretch = self.noise(pa / 4.0, pc / 4.0, 0x14);
        let (d, near, merge) = self.defects(pa, pc, false);
        (
            pa + (0.15 + 0.6 * self.spread) * wander - lunate * fold - crenel + 0.2 * stretch + d,
            near,
            merge,
        )
    }

    /// Crest phase of linear ridges (whole numbers on the crests, rising across the wind).
    fn phase_linear(&self, a: f32, c: f32) -> (f32, f32, f32) {
        let (pa, pc) = self.warp(a / self.l, c / self.l);
        let wander = self.fbm(pa / 3.0, pc / 1.5, 0x21);
        let stretch = self.noise(pa / 6.0, pc / 3.0, 0x22);
        let (d, near, merge) = self.defects(pa, pc, true);
        (
            pc + (0.08 + 0.4 * self.spread) * wander + 0.15 * stretch + d,
            near,
            merge,
        )
    }

    /// A phase field's value at (`a`, `c`), its gradient's length (per metre), and the
    /// distances to the nearest defect cores (spacings) as `defects` gives them.
    fn phase(
        &self,
        a: f32,
        c: f32,
        f: impl Fn(f32, f32) -> (f32, f32, f32),
    ) -> (f32, f32, f32, f32) {
        let (ph, near, merge) = f(a, c);
        let e = 0.04 * self.l;
        // Differences are small; a whole turn is a branch cut, not a step.
        let step = |d: f32| d - d.round();
        let ga = step(f(a + e, c).0 - ph) / e;
        let gc = step(f(a, c + e).0 - ph) / e;
        (ph, ga.hypot(gc).max(0.25 / self.l), near, merge)
    }

    /// Crests that end taper down towards the end.
    #[inline]
    fn core(near: f32) -> f32 {
        smoothstep(0.0, 1.0, near)
    }

    fn transverse(&self, a: f32, c: f32) -> f32 {
        let (ph, g, near, _) = self.phase(a, c, |a, c| self.phase_transverse(a, c));
        let f = ph - ph.floor();
        // Metres downwind of the brink upwind, and upwind of the brink downwind.
        let (up, dn) = (f / g, (1.0 - f) / g);
        let lee = self.profile(up, self.crest(a - up, c));
        let back = self.profile(-dn, self.crest(a + dn, c));
        lee.max(back).max(0.0) * Self::core(near)
    }

    fn linear(&self, a: f32, c: f32) -> f32 {
        let (ph, g, near, merge) = self.phase(a, c, |a, c| self.phase_linear(a, c));
        let f = ph - ph.floor();
        let flank = SEIF_FLANK_DEG.to_radians().tan() / self.more.sqrt().clamp(0.6, 1.8);
        // Each flank's base reaches at most this far from its crest, so flat corridor floor
        // is left between the ridges however tall they grow.
        let reach = 0.5 * SEIF_BASE_SHARE / g;
        let mut h = 0.0f32;
        // The crests on either side: metres from each, positive across the wind.
        for x in [f / g, -(1.0 - f) / g] {
            let cc = c - x;
            let hc = self.crest(a, cc);
            // The sharp crest snakes a little, its slip face on the outside of each bend, so
            // the face swaps sides along the crest.
            let wave = |a: f32| self.noise(a / (1.5 * self.l), cc / (2.0 * self.l), 0x24);
            let e = 0.1 * self.l;
            // Kinks a few hundred metres long ride on the bends.
            let kink = self.noise(a / (0.4 * self.l), cc / (2.0 * self.l), 0x25);
            let xs = x - self.l * (0.14 * wave(a) + 0.035 * kink);
            // The swap is spread smoothly along the bend (no clamp, whose corners drew seams
            // across the flanks where the face changed sides).
            let side = ((wave(a + e) - wave(a - e)) / 0.08).tanh();
            let lee = 0.5 + 0.5 * side * xs.signum();
            let d = xs.abs();
            // Both flanks are concave and rise to one sharp crest. The plain flank is
            // steepest under the crest; the slip face leaves the crest at the angle of repose
            // and eases out onto the floor in one curve, with no shelf below it.
            let wide = (hc / flank).min(reach);
            let plain = hc * (1.0 - d / wide).max(0.0).powf(1.4);
            const SLIP_POW: f32 = 2.2;
            let narrow = (SLIP_POW * hc / (0.97 * self.tan_r)).min(wide);
            let slip = hc * (1.0 - d / narrow).max(0.0).powf(SLIP_POW);
            h = h.max(plain + (slip - plain) * lee);
        }
        // Round a Y-junction the phase winds tightly and overstates the distance to the
        // crests, which would sink a pit where they meet; the ridge's own profile, as a cone
        // round the junction, fills it into one knot.
        if merge.is_finite() {
            let hc = self.crest(a, c);
            let wide = (hc / flank).min(0.5 * SEIF_BASE_SHARE * self.l);
            h = h.max(hc * (1.0 - merge * self.l / wide).max(0.0).powf(1.4));
        }
        // A crest that sets out on its own rises from nothing.
        h * smoothstep(0.2, 1.4, near)
    }

    fn barchan(&self, a: f32, c: f32) -> f32 {
        let l = self.l;
        let (gx, gy) = ((a / l).floor() as i32, (c / l).floor() as i32);
        let chance = (0.45 * self.more).clamp(0.05, 0.95);
        let mut h = 0.0f32;
        for oy in -1..=1 {
            for ox in -1..=1 {
                let (cx, cy) = (gx + ox, gy + oy);
                if self.rnd(cx, cy, 31) >= chance {
                    continue;
                }
                let ma = (cx as f32 + 0.1 + 0.8 * self.rnd(cx, cy, 32)) * l;
                let mc = (cy as f32 + 0.1 + 0.8 * self.rnd(cx, cy, 33)) * l;
                let hc = self.h * (1.0 + self.var * 1.2 * (self.rnd(cx, cy, 34) - 0.5)).max(0.2);
                let w = (12.0 * hc).min(0.8 * l);
                // Each barchan turns a little with the wind's swing.
                let turn = (self.rnd(cx, cy, 36) - 0.5) * self.spread * 0.6;
                let (sn, cs) = turn.sin_cos();
                let (da, dc) = (a - ma, c - mc);
                let (da, dc) = (da * cs - dc * sn, da * sn + dc * cs);
                let u = dc / (0.5 * w);
                if u.abs() >= 1.0 {
                    continue;
                }
                // One horn a little longer than the other.
                let skew = 1.0 + 0.4 * (self.rnd(cx, cy, 35) - 0.5) * u.signum();
                let hb = hc * (1.0 - u * u);
                // The brink bows downwind towards the horns.
                let d = da - 0.45 * w * skew * u * u;
                let v = if d >= 0.0 {
                    hb - d * self.tan_r
                } else {
                    hb * back(-d / (hb * self.back_run).clamp(1e-3, l))
                };
                h = h.max(v);
            }
        }
        h
    }

    fn star(&self, a: f32, c: f32) -> f32 {
        let l = self.l;
        // The same swirls as the ridges' bend the arms, so none runs a clean arc.
        let (a, c) = {
            let (pa, pc) = self.warp(a / l, c / l);
            (pa * l, pc * l)
        };
        let (gx, gy) = ((a / l).floor() as i32, (c / l).floor() as i32);
        let chance = (0.9 * self.more).clamp(0.2, 1.0);
        let (flank, mass) = (
            STAR_FLANK_DEG.to_radians().tan(),
            STAR_MASS_DEG.to_radians().tan(),
        );
        let mut h = 0.0f32;
        // Arms reach up to a spacing and a half, so stars two cells away still reach here.
        for oy in -2..=2 {
            for ox in -2..=2 {
                let (cx, cy) = (gx + ox, gy + oy);
                if self.rnd(cx, cy, 41) >= chance {
                    continue;
                }
                let ma = (cx as f32 + 0.15 + 0.7 * self.rnd(cx, cy, 42)) * l;
                let mc = (cy as f32 + 0.15 + 0.7 * self.rnd(cx, cy, 43)) * l;
                let (va, vc) = (a - ma, c - mc);
                let r = va.hypot(vc);
                if r >= 2.0 * l {
                    continue;
                }
                let hs = (self.h * (1.0 + self.var * (self.rnd(cx, cy, 44) - 0.5)).max(0.3))
                    .min(0.25 * l);
                // The mass: a broad pyramid with concave flanks that takes most of the
                // footprint (smaller round a star with short arms)...
                let rm = (0.65 * l).min(0.45 * self.arm + 0.5 * hs / mass).max(1e-3);
                let mut s = hs * (1.0 - r / rm).max(0.0).powf(1.5);
                let theta = vc.atan2(va);
                let arms = 3 + (self.rnd(cx, cy, 45) * 3.0) as u32;
                let turn = self.rnd(cx, cy, 46) * TAU;
                for i in 0..arms {
                    let k = 50 + 4 * i;
                    let even = TAU / arms as f32;
                    let ang = turn + i as f32 * even + (self.rnd(cx, cy, k) - 0.5) * 0.9 * even;
                    // ...and arms of unequal length that reach out to the neighbours: half to
                    // one and a half times Arm length.
                    let la = (self.arm * (0.5 + self.rnd(cx, cy, k + 1))).min(1.9 * l);
                    // Arms curve, more the further out they reach (each wind swings the tip
                    // its own way), and snake.
                    let rb = self.rnd(cx, cy, k + 2);
                    let bend = (rb - 0.5).signum()
                        * (0.15 + 0.45 * (2.0 * rb - 1.0).abs())
                        * (0.6 + 0.7 * self.spread);
                    let row = (cx * 7 + cy * 13 + i as i32) as f32;
                    let wiggle = 0.25 * self.noise(r / (0.35 * l), row, 47)
                        + 0.06 * self.noise(r / (0.1 * l), row, 48);
                    let dt = wrap_pi(theta - ang - bend * (r / la).powf(1.5) - wiggle);
                    // Along the arm and across it; round its root, the peak.
                    let along = r * dt.cos();
                    let (t, x) = if along > 0.0 {
                        (along / la, r * dt.sin())
                    } else {
                        (0.0, r.copysign(dt.sin()))
                    };
                    if t >= 1.0 {
                        continue;
                    }
                    let lee = if self.rnd(cx, cy, k + 3) < 0.5 {
                        1.0
                    } else {
                        -1.0
                    };
                    // A sharp crest with a slip face on one side, on the broad gentle flanks of
                    // the dune's mass. Faces are concave bowls, leaving the crest at their
                    // steepest and easing out below; each arm's faces dish differently.
                    let rv = self.rnd(cx, cy, k + 4);
                    let tan = if x * lee > 0.0 {
                        self.tan_r * 0.97
                    } else {
                        flank * (0.85 + 0.3 * rv)
                    };
                    // `top` high, leaving the crest at `tan` and reaching `wide` times further
                    // out than a plane would.
                    let concave = |top: f32, tan: f32, wide: f32, dish: f32| {
                        let base = (wide * top / tan).max(1e-3);
                        top.max(0.0) * (1.0 - x.abs() / base).max(0.0).powf(dish)
                    };
                    // The crest falls from the peak, with lesser summits and saddles along it.
                    let knots = 1.0 + 0.15 * t * self.noise(along / (0.25 * l), row, 49);
                    let crest = hs * (1.0 - t).powf(1.2) * knots;
                    let du = 1.2 + 0.4 * rv;
                    let upper = concave(crest, tan, du, du);
                    // The mass's flanks keep their footprint and dish under the arm.
                    let lower = concave(0.65 * crest, mass, 1.0, 1.3 + 0.4 * rv);
                    s = s.max(upper.max(lower));
                }
                h = smooth_max(h, s, 0.04 * hs);
            }
        }
        h.max(0.0)
    }

    /// Height, and how bare and active the sand is (0..1): the nose and the blowout are bare,
    /// the trailing arms grassed over, and some whole dunes stabilised.
    fn parabolic(&self, a: f32, c: f32) -> (f32, f32) {
        let l = self.l;
        let (gx, gy) = ((a / l).floor() as i32, (c / l).floor() as i32);
        let chance = (0.6 * self.more).clamp(0.1, 1.0);
        let (arm, arm_in) = (ARM_DEG.to_radians().tan(), ARM_IN_DEG.to_radians().tan());
        let (mut h, mut basin, mut bare) = (0.0f32, 0.0f32, 0.0f32);
        // Turned dunes' arms swing sideways, so dunes up to two cells across reach here.
        for oy in -2..=2 {
            // Arms trail up to three spacings upwind, so dunes up to three cells downwind
            // reach back here.
            for ox in -1..=3 {
                let (cx, cy) = (gx + ox, gy + oy);
                // Up to two dunes a cell, anywhere in it, so some nest inside or overlap
                // others and merge with them.
                for j in 0..2u32 {
                    let rnd = |k: u32| self.rnd(cx, cy, k + 100 * j);
                    if rnd(61) >= chance * if j == 0 { 1.0 } else { 0.5 } {
                        continue;
                    }
                    let (ma, mc) = ((cx as f32 + rnd(62)) * l, (cy as f32 + rnd(63)) * l);
                    // Sizes spread: many small dunes, a few big ones.
                    let size = 0.6 + 0.9 * rnd(72) * rnd(72);
                    let w = l * (0.25 + 0.3 * rnd(65)) * size;
                    // Small dunes are low as well as narrow (no taller than a quarter of
                    // their width), not craters.
                    let hd = (self.h * size * (1.0 + self.var * (rnd(64) - 0.5)).max(0.3))
                        .min(0.14 * l)
                        .min(0.25 * w);
                    let rn = 0.5 * w;
                    // Two to five times longer than wide.
                    let la = (w * (2.0 + 3.0 * rnd(66))).min(2.9 * l);
                    // Each turned its own way by the wind's swings, up to about ±25°.
                    let turn = (rnd(67) - 0.5) * (0.7 + 0.8 * self.spread);
                    let (sn, cs) = turn.sin_cos();
                    let (da, dc) = (a - ma, c - mc);
                    // The U's outline wobbles.
                    let k = 0.1 * w;
                    let (da, dc) = (
                        da * cs - dc * sn + k * self.noise(a / (0.7 * w), c / (0.7 * w), 68),
                        da * sn + dc * cs + k * self.noise(a / (0.7 * w), c / (0.7 * w), 69),
                    );
                    // Distance outside the U's crest line (a half circle downwind, two arms
                    // trailing upwind) and how far along an arm.
                    let (d, t) = if da >= 0.0 {
                        (da.hypot(dc) - rn, 0.0)
                    } else {
                        (dc.abs() - rn, -da / la)
                    };
                    if t >= 1.0 {
                        continue;
                    }
                    let nose = smoothstep(-1.2 * rn, 0.1 * rn, da);
                    // The active nose stands highest; the trailing arms are low grassed ridges.
                    let hr = hd * (1.0 - t).powf(0.5) * (0.4 + 0.6 * nose);
                    let ridge = if d >= 0.0 {
                        // Outside: the nose's slip face at repose, facing downwind (inland);
                        // the arms' rounded grassy flanks.
                        let tan = arm + (0.97 * self.tan_r - arm) * nose;
                        let round = (1.0 - nose) * 0.2 * hr / tan;
                        hr - (d.hypot(round) - round) * tan
                    } else {
                        let round = 0.2 * hr / arm_in;
                        let inner = hr - ((-d).hypot(round) - round) * arm_in;
                        // Inside the nose: a windward back, rounded over the crest and
                        // falling all the way to the blowout floor, so no flat top.
                        let run = (hr * self.back_run).min(rn).max(1e-3);
                        let back_face = hr * back(-d / run);
                        inner + (back_face - inner) * nose
                    };
                    h = h.max(ridge);
                    // A blowout floor inside the U, deepest just upwind of the nose.
                    if d < 0.0 {
                        basin = basin.min(-0.08 * hd * smoothstep(0.0, 0.6 * rn, -d) * (1.0 - t));
                    }
                    if ridge > 0.0 || d < 0.0 {
                        let active = smoothstep(0.25, 1.0, rnd(70) + 0.3 * self.more);
                        // Grass creeps in patchily from the edges of the bare sand.
                        let patch = self.noise(a / (0.12 * l), c / (0.12 * l), 71);
                        let open = active * (1.0 - smoothstep(0.15, 0.4, t));
                        bare = bare.max((1.5 * open - 0.25 + 0.9 * patch).clamp(0.0, 1.0));
                    }
                }
            }
        }
        (h + basin, bare)
    }

    /// Sand height at world (`x`, `y`), metres, and for parabolic dunes how bare it is.
    fn height(&self, x: f32, y: f32) -> (f32, f32) {
        if self.h <= 0.0 {
            return (0.0, 0.0);
        }
        let (wx, wy) = self.wa;
        let a = x * wx + y * wy;
        let c = -x * wy + y * wx;
        let h = match self.form {
            Form::Transverse => self.transverse(a, c),
            Form::Barchan => self.barchan(a, c),
            Form::Linear => self.linear(a, c),
            Form::Star => self.star(a, c),
            Form::Parabolic => return self.parabolic(a, c),
        };
        (h, 1.0)
    }
}

/// The sand's height over `ctx`'s extent, metres, inside `area` (white) only, and the bare sand
/// mask: the dunes, less the grassed-over parts of parabolic ones.
fn dune_field(
    ctx: &CookCtx,
    form: Form,
    p: DuneParams,
    area: Option<&Field>,
) -> Result<(Field, Field), CookError> {
    let s = Sampler::new(form, p);
    // Small crescentic dunes riding on the big ones (draa and their superimposed dunes;
    // Lancaster 1995), turned a little off the big crests, as the wind near the ground is.
    let small = (p.small_height > 0.0).then(|| {
        Sampler::new(
            Form::Transverse,
            DuneParams {
                spacing: if p.small_spacing > 0.0 {
                    p.small_spacing
                } else {
                    p.spacing / 6.0
                },
                height: p.small_height,
                direction: p.direction + 12.0,
                spread: (p.spread + 20.0).min(90.0),
                variation: 0.7,
                supply: 0.15 * p.small_height,
                seed: hash_u32(p.seed ^ 0x5d0e),
                arm_length: 0.0,
                small_height: 0.0,
                small_spacing: 0.0,
            },
        )
    });
    let n = (ctx.w * ctx.h) as usize;
    let mut bare = vec![0.0f32; n];
    let mut top = vec![0.0f32; if small.is_some() { n } else { 0 }];
    let mut raw = Field {
        w: ctx.w,
        h: ctx.h,
        extent: ctx.extent,
        data: vec![0.0; n],
    };
    {
        use rayon::prelude::*;
        let w = ctx.w as usize;
        raw.data
            .par_chunks_mut(w)
            .zip(bare.par_chunks_mut(w))
            .enumerate()
            .for_each(|(py, (hs, bs))| {
                for (px, (h, b)) in hs.iter_mut().zip(bs.iter_mut()).enumerate() {
                    let [x, y] = ctx.extent.world_at(px as u32, py as u32, ctx.w, ctx.h);
                    let m = area.map_or(1.0, |f| f.get(px as u32, py as u32).clamp(0.0, 1.0));
                    let (v, act) = s.height(x, y);
                    *h = v * m;
                    *b = act * m;
                }
            });
        if let Some(sm) = &small {
            top.par_chunks_mut(w).enumerate().for_each(|(py, ts)| {
                for (px, t) in ts.iter_mut().enumerate() {
                    let [x, y] = ctx.extent.world_at(px as u32, py as u32, ctx.w, ctx.h);
                    let m = area.map_or(1.0, |f| f.get(px as u32, py as u32).clamp(0.0, 1.0));
                    *t = sm.height(x, y).0 * m;
                }
            });
        }
    }
    ctx.cancel.check()?;
    if small.is_some() {
        // The small dunes climb the big ones' backs and break their crests, but not their
        // slip faces, where any sand avalanches straight down, nor the bare floor between.
        let (w, hh) = (ctx.w as usize, ctx.h as usize);
        let cell = ctx.extent.metres_per_px(ctx.w);
        let at = |x: usize, y: usize| raw.data[y * w + x];
        let add: Vec<f32> = (0..n)
            .map(|k| {
                let (x, y) = (k % w, k / w);
                let (x0, x1) = (x.saturating_sub(1), (x + 1).min(w - 1));
                let (y0, y1) = (y.saturating_sub(1), (y + 1).min(hh - 1));
                let gx = (at(x1, y) - at(x0, y)) / (cell * (x1 - x0).max(1) as f32);
                let gy = (at(x, y1) - at(x, y0)) / (cell * (y1 - y0).max(1) as f32);
                let on = smoothstep(0.0, 0.3 * s.h, raw.data[k])
                    * (1.0 - smoothstep(0.4, 0.6, gx.hypot(gy)));
                top[k] * on
            })
            .collect();
        for (h, a) in raw.data.iter_mut().zip(add) {
            *h += a;
        }
    }
    // Where shapes meet (crest ends, arms crossing) a face can stand steeper than repose; it
    // slides back.
    let mut out = avalanche(&raw, REPOSE_DEG.to_radians().tan());
    // Bare where there is sand to speak of.
    let thin = 0.02 * s.h;
    // Specks where a crest sets out or warps pinch off are too small to be dunes: their tops
    // are levelled into the sand sheet.
    let least = 0.15 * s.l / ctx.extent.metres_per_px(ctx.w);
    level_specks(&mut out, thin.max(0.5), (least * least) as usize);
    let sand = Field {
        data: out
            .data
            .iter()
            .zip(&bare)
            .map(|(&h, &b)| b * smoothstep(thin, 4.0 * thin, h.abs()))
            .collect(),
        w: out.w,
        h: out.h,
        extent: out.extent,
    };
    Ok((out, sand))
}

/// Caps at `top` metres every patch standing above it that covers fewer than `least` cells and
/// does not reach the field's edge (where it may be part of a dune beyond).
fn level_specks(f: &mut Field, top: f32, least: usize) {
    let (w, h) = (f.w as usize, f.h as usize);
    let mut seen = vec![false; f.data.len()];
    let (mut patch, mut stack) = (vec![], vec![]);
    for start in 0..f.data.len() {
        if seen[start] || f.data[start] <= top {
            continue;
        }
        patch.clear();
        stack.push(start);
        seen[start] = true;
        let mut edge = false;
        while let Some(k) = stack.pop() {
            patch.push(k);
            let (x, y) = (k % w, k / w);
            edge |= x == 0 || y == 0 || x == w - 1 || y == h - 1;
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let q = ny as usize * w + nx as usize;
                    if !seen[q] && f.data[q] > top {
                        seen[q] = true;
                        stack.push(q);
                    }
                }
            }
        }
        if !edge && patch.len() < least {
            for &k in &patch {
                f.data[k] = top;
            }
        }
    }
}

/// Projects saved before the wind had a variability kept a 0–1 Sinuosity; the crests' wander
/// now comes from the wind swinging, so it becomes a swing of 5–55°.
const DUNES_SINUOSITY_BASE_DEG: f32 = 5.0;
const DUNES_SINUOSITY_DEG: f32 = 50.0;

fn migrate_dunes(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(s) = p.remove("sinuosity") {
        p.entry("wind_spread".into()).or_insert(ParamValue::Float(
            DUNES_SINUOSITY_BASE_DEG + DUNES_SINUOSITY_DEG * s.as_f32().clamp(0.0, 1.0),
        ));
    }
    p
}

/// A promoted Sinuosity slider (0-1) becomes a Wind variability slider over the same 5-55 degrees
/// the param maps to.
fn migrate_dunes_slider(old: &str) -> Option<SliderRename> {
    (old == "sinuosity").then_some(SliderRename {
        param: "wind_spread",
        scale: DUNES_SINUOSITY_DEG,
        offset: DUNES_SINUOSITY_BASE_DEG,
        unit: None,
    })
}

node!(
    Dunes,
    NodeSchema::new(
        "dunes",
        "Dunes",
        "Generate",
        "A field of sand dunes shaped by the wind: gentle windward backs, sharp crests and steep slip faces, with crests that wander, fork and end. Wire a mask into Area to grow dunes only there; the Sand output marks the bare sand."
    )
    .beginner()
    .approximate()
    .synonyms(&[
        "sand", "desert", "erg", "dune sea", "barchan", "seif", "star dune", "parabolic dune",
        "blowout", "coastal dunes", "aeolian", "wind", "draa", "megadune", "superimposed dunes",
        "star dune arms",
    ])
    .input(PinSchema::optional("area", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("sand", DataKind::Mask))
    .param(
        ParamSchema::float(
            "wavelength",
            "Dune spacing",
            "About how far apart the crests grow.",
            Unit::Metres,
            10.0,
            5000.0,
            300.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "height",
            "Dune height",
            "About how high the dunes grow above the ground between them; sets how much sand there is.",
            Unit::Metres,
            0.5,
            500.0,
            30.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "direction",
        "Wind direction",
        "Compass direction the wind blows towards; the steep slip faces are on that side.",
        Unit::Degrees,
        0.0,
        360.0,
        90.0
    ))
    .param(ParamSchema::float(
        "wind_spread",
        "Wind variability",
        "How far the wind swings either side of its direction. A steady wind gives straighter crests; a swinging one makes them wander, fork and break up.",
        Unit::Degrees,
        0.0,
        90.0,
        25.0
    ))
    .param(
        ParamSchema::enumeration(
            "form",
            "Dune form",
            "Transverse: plenty of sand and one wind, linked ridges across it. Barchan: little sand, crescents with horns pointing downwind. Linear: two winds from either side, long ridges along their mean. Star: winds from all round, peaks with arms. Parabolic: coasts where plants hold the sand, U-shaped dunes whose arms trail upwind round a blowout.",
            &["transverse", "barchan", "linear", "star", "parabolic"],
            0
        )
        .key()
    )
    .param(ParamSchema::seed_with("seed", "Which pattern of dunes.", 1))
    .param(ParamSchema::float(
        "variation",
        "Variation",
        "How unevenly the sand is spread over the field, so some dunes grow bigger than others. 0 = the same supply everywhere.",
        Unit::Ratio,
        0.0,
        1.0,
        0.2
    ))
    .param(ParamSchema::float(
        "supply",
        "Sand supply",
        &format!(
            "How much loose sand there is, as its mean depth over the whole field. Little sand makes crescents on bare ground, plenty makes linked ridges. 0 = what the dune form usually has (about {} of the dune height for transverse ridges, {} for barchans).",
            Form::Transverse.supply(),
            Form::Barchan.supply()
        ),
        Unit::Metres,
        0.0,
        500.0,
        0.0
    ))
    .param(ParamSchema::float(
        "arm_length",
        "Arm length",
        "Star dunes: how far the arms reach out from each peak, on average; each arm is half to one and a half times this. Shorter arms make compact pyramids. 0 = about the dune spacing.",
        Unit::Metres,
        0.0,
        5000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "small_height",
        "Small dunes",
        "Height of the smaller crescent dunes that ride on the big ones' backs and break their crests into a chain of brinks. 0 = none.",
        Unit::Metres,
        0.0,
        100.0,
        0.0
    ))
    .param(ParamSchema::float(
        "small_spacing",
        "Small dune spacing",
        "About how far apart the small dunes on the big ones grow. 0 = a sixth of the dune spacing.",
        Unit::Metres,
        0.0,
        1000.0,
        0.0
    ))
    .migrate(migrate_dunes)
    .migrate_slider(migrate_dunes_slider),
    |ctx, inputs, p| {
        let form = Form::parse(p_str(p, "form"));
        let params = DuneParams {
            spacing: p_f32(p, "wavelength").max(1.0),
            height: p_f32(p, "height"),
            direction: p_f32(p, "direction"),
            spread: p_f32(p, "wind_spread"),
            variation: p_f32(p, "variation").clamp(0.0, 1.0),
            supply: p_f32(p, "supply").max(0.0),
            seed: p_seed(p, "seed"),
            arm_length: p_f32(p, "arm_length").max(0.0),
            small_height: p_f32(p, "small_height").max(0.0),
            small_spacing: p_f32(p, "small_spacing").max(0.0),
        };
        let area = opt_field(inputs, 0).map(|f| &**f);
        let (land, sand) = dune_field(ctx, form, params, area)?;
        Ok(vec![height(land), mask(sand)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent};

    fn f(v: f32) -> ParamValue {
        ParamValue::Float(v)
    }

    fn cook(n: u32, size_m: f32, set: &[(&str, ParamValue)]) -> Field {
        cook_both(n, size_m, set, None).0
    }

    /// The land and the Sand mask, with `area` wired in if given.
    fn cook_both(
        n: u32,
        size_m: f32,
        set: &[(&str, ParamValue)],
        area: Option<Field>,
    ) -> (Field, Field) {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent: Extent::square(size_m),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = Dunes.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        let inputs = [area.map(|f| Value::Mask(std::sync::Arc::new(f)))];
        let out = Dunes.cook(&ctx, &inputs, &p).unwrap();
        (
            (**out[0].field().unwrap()).clone(),
            (**out[1].field().unwrap()).clone(),
        )
    }

    /// Transverse dunes 150 m apart and 12 m high with the wind towards `direction`, over
    /// 1.2 km: eight spacings, a 320-cell grid.
    fn transverse(n: u32, direction: f32) -> Field {
        cook(
            n,
            1200.0,
            &[
                ("wavelength", f(150.0)),
                ("height", f(12.0)),
                ("direction", f(direction)),
            ],
        )
    }

    /// The steepest step to any of a cell's eight neighbours, as a slope.
    fn steepest(fl: &Field) -> f32 {
        let cell = fl.extent.metres_per_px(fl.w);
        let mut worst = 0.0f32;
        for y in 0..fl.h - 1 {
            for x in 0..fl.w - 1 {
                let c = fl.get(x, y);
                let s = (fl.get(x + 1, y) - c)
                    .abs()
                    .max((fl.get(x, y + 1) - c).abs())
                    .max((fl.get(x + 1, y + 1) - c).abs() / std::f32::consts::SQRT_2)
                    .max((fl.get(x + 1, y) - fl.get(x, y + 1)).abs() / std::f32::consts::SQRT_2);
                worst = worst.max(s / cell);
            }
        }
        worst
    }

    /// No slope, in any form, stands steeper than the angle of repose (33°), give or take the
    /// 3% the final repose limit measures distance by.
    #[test]
    fn slip_faces_never_pass_the_angle_of_repose() {
        let limit = (REPOSE_DEG + 1.5).to_radians().tan();
        let e = |s: &str| ParamValue::Enum(s.into());
        for (form, wl, hgt) in [
            ("transverse", 150.0, 12.0),
            ("barchan", 300.0, 15.0),
            ("linear", 150.0, 15.0),
            ("star", 200.0, 30.0),
            ("parabolic", 200.0, 14.0),
        ] {
            let fl = cook(
                384,
                1200.0,
                &[
                    ("wavelength", f(wl)),
                    ("height", f(hgt)),
                    ("direction", f(35.0)),
                    ("form", e(form)),
                ],
            );
            let s = steepest(&fl);
            assert!(s <= limit, "{form}: a {:.1}° face", s.atan().to_degrees());
            // Flanks bend; no flat facets (the audit found 9.9% on the old star dunes; real
            // sand seas about 1%).
            let planar = crate::relief_metrics::planar_pct(&fl);
            assert!(planar < 3.0, "{form}: {planar}% flat facets");
            assert!(
                s >= 28f32.to_radians().tan(),
                "{form}: no slip face ({:.1}°)",
                s.atan().to_degrees()
            );
        }
    }

    /// With the wind towards the east, the slip faces (steeper than 28°) face east, the lee,
    /// many times more often than west, and the windward backs average a gentle 3–15°.
    #[test]
    fn crests_are_gentle_upwind_and_steep_downwind() {
        let fl = transverse(400, 90.0);
        let cell = fl.extent.metres_per_px(fl.w);
        let steep = 28f32.to_radians().tan();
        let (mut lee, mut stoss, mut back, mut backs) = (0usize, 0usize, 0.0f64, 0usize);
        for y in 0..fl.h {
            for x in 1..fl.w - 1 {
                let dhdx = (fl.get(x + 1, y) - fl.get(x - 1, y)) / (2.0 * cell);
                if dhdx < -steep {
                    lee += 1;
                } else if dhdx > steep {
                    stoss += 1;
                } else if dhdx > 0.02 {
                    back += f64::from(dhdx.atan().to_degrees());
                    backs += 1;
                }
            }
        }
        let back = back / backs.max(1) as f64;
        let msg = format!(
            "{lee} steep lee cells, {stoss} steep windward, backs {back:.1}°, range {:?}",
            fl.min_max()
        );
        assert!(lee > 3 * stoss.max(1), "{msg}");
        assert!(back > 3.0 && back < 15.0, "{msg}");
    }

    /// The same land at any resolution: a preview and a build sample one simulation, so they
    /// agree wherever they are both sampled.
    #[test]
    fn resolutions_agree() {
        let coarse = transverse(160, 70.0);
        let fine = transverse(320, 70.0);
        let (mut diff, mut size) = (0.0f64, 0.0f64);
        for y in 0..coarse.h {
            for x in 0..coarse.w {
                let [wx, wy] = coarse.extent.world_at(x, y, coarse.w, coarse.h);
                diff += f64::from((fine.sample_world(wx, wy) - coarse.get(x, y)).abs());
                size += f64::from(coarse.get(x, y).abs());
            }
        }
        assert!(diff < 0.08 * size, "differ by {:.1}%", 100.0 * diff / size);
    }

    /// Byte-identical on one thread and on many, and the seed changes the dunes.
    #[test]
    fn deterministic_on_any_number_of_threads() {
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| transverse(128, 50.0));
        let many = transverse(128, 50.0);
        assert!(
            one.data
                .iter()
                .zip(&many.data)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        let other = cook(
            128,
            1200.0,
            &[
                ("wavelength", f(150.0)),
                ("height", f(12.0)),
                ("direction", f(50.0)),
                ("seed", ParamValue::Int(7)),
            ],
        );
        assert!(other.data != many.data);
    }

    /// No trace of a grid: with the wind at an angle to both the field and the simulation's
    /// grid axes, gradient energy within 3° of the field's axes is no more than a uniform
    /// spread puts there (the audit's gate, 1.15).
    #[test]
    fn no_grid_alignment() {
        let fl = transverse(400, 30.0);
        let lock = crate::relief_metrics::axis_lock(&fl, 60.0);
        assert!(lock <= 1.15, "axis lock {lock}");
        // Nor combed: crest directions spread, though transverse ridges do run across the wind,
        // more continuous since grains fall at the brink (the audit found 0.85 on the old erg).
        let aniso = crate::relief_metrics::aniso(&fl, 150.0);
        assert!(aniso <= 0.75, "anisotropy {aniso}");
    }

    /// Crest lines lie across the wind for transverse dunes and along it for linear ones: the
    /// gradients (across the crests) point along the wind for one and across it for the other.
    #[test]
    fn transverse_ridges_cross_the_wind_and_linear_ones_follow_it() {
        let along = |fl: &Field, deg: f32| -> f32 {
            // Mean of cos 2(θ − wind) over gradients, weighted by their squared length.
            let w = deg.to_radians();
            let (wx, wy) = (w.sin(), -w.cos());
            let (mut s, mut t) = (0.0f64, 0.0f64);
            for y in 1..fl.h - 1 {
                for x in 1..fl.w - 1 {
                    let gx = f64::from(fl.get(x + 1, y) - fl.get(x - 1, y));
                    let gy = f64::from(fl.get(x, y + 1) - fl.get(x, y - 1));
                    let g2 = gx * gx + gy * gy;
                    if g2 == 0.0 {
                        continue;
                    }
                    let c = (gx * f64::from(wx) + gy * f64::from(wy)).powi(2) / g2;
                    s += g2 * (2.0 * c - 1.0);
                    t += g2;
                }
            }
            (s / t.max(1e-30)) as f32
        };
        let tr = transverse(256, 40.0);
        let lin = cook(
            256,
            1200.0,
            &[
                ("wavelength", f(150.0)),
                ("height", f(15.0)),
                ("direction", f(40.0)),
                ("form", ParamValue::Enum("linear".into())),
            ],
        );
        let (a, b) = (along(&tr, 40.0), along(&lin, 40.0));
        assert!(a > 0.2, "transverse {a}");
        assert!(b < -0.1, "linear {b}");
    }

    /// Scarce sand leaves bare ground between the dunes: a barchan field is mostly bare, a
    /// transverse one much less so.
    #[test]
    fn barchans_stand_on_bare_ground() {
        let bare = |fl: &Field| {
            let (_, hi) = fl.min_max();
            fl.data.iter().filter(|&&v| v < 0.03 * hi).count() as f32 / fl.data.len() as f32
        };
        let b = cook(
            192,
            1200.0,
            &[
                ("wavelength", f(300.0)),
                ("height", f(15.0)),
                ("form", ParamValue::Enum("barchan".into())),
            ],
        );
        let t = transverse(192, 90.0);
        assert!(bare(&b) > 0.6, "barchans: {:.0}% bare", 100.0 * bare(&b));
        assert!(bare(&b) > bare(&t) + 0.2);
    }

    /// Brinks are razor edges at the output's resolution, not the simulation's: going downwind
    /// from a crest's summit, the slip face (steeper than 25°) starts within two output cells,
    /// though a simulation cell here is more than three output cells across.
    #[test]
    fn brinks_are_sharp_at_output_resolution() {
        let fl = transverse(1024, 90.0);
        let cell = fl.extent.metres_per_px(fl.w);
        let face = 25f32.to_radians().tan() * cell;
        let mut widths = vec![];
        for y in (0..fl.h).step_by(8) {
            for x in 1..fl.w - 16 {
                let c = fl.get(x, y);
                // A summit with a slip face more than 3 m deep below it.
                if !(c >= fl.get(x - 1, y) && c > fl.get(x + 1, y)) || c - fl.get(x + 15, y) < 3.0 {
                    continue;
                }
                if let Some(w) = (x..x + 15).position(|i| fl.get(i, y) - fl.get(i + 1, y) > face) {
                    widths.push(w);
                }
            }
        }
        assert!(widths.len() > 50, "only {} crests", widths.len());
        widths.sort_unstable();
        let median = widths[widths.len() / 2];
        assert!(median <= 2, "median brink {median} cells wide");
    }

    /// No piles too small to be dunes: every patch of sand more than half a metre high covers
    /// at least (0.15 × spacing)², here on transverse ridges and on linear ones.
    #[test]
    fn no_isolated_tiny_piles() {
        let lin = cook(
            256,
            1200.0,
            &[
                ("wavelength", f(150.0)),
                ("height", f(15.0)),
                ("form", ParamValue::Enum("linear".into())),
            ],
        );
        for (form, fl) in [("transverse", transverse(256, 90.0)), ("linear", lin)] {
            let cell = fl.extent.metres_per_px(fl.w);
            let least = ((0.15 * 150.0 / cell).powi(2)) as usize;
            let (w, h) = (fl.w as i64, fl.h as i64);
            let mut seen = vec![false; fl.data.len()];
            for start in 0..fl.data.len() {
                if seen[start] || fl.data[start] <= 0.5 {
                    continue;
                }
                let (mut size, mut edge, mut stack) = (0usize, false, vec![start]);
                seen[start] = true;
                while let Some(k) = stack.pop() {
                    size += 1;
                    let (x, y) = (k as i64 % w, k as i64 / w);
                    edge |= x == 0 || y == 0 || x == w - 1 || y == h - 1;
                    for (dx, dy) in [
                        (1, 0),
                        (-1, 0),
                        (0, 1),
                        (0, -1),
                        (1, 1),
                        (-1, -1),
                        (1, -1),
                        (-1, 1),
                    ] {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx < 0 || ny < 0 || nx >= w || ny >= h {
                            continue;
                        }
                        let q = (ny * w + nx) as usize;
                        if !seen[q] && fl.data[q] > 0.5 {
                            seen[q] = true;
                            stack.push(q);
                        }
                    }
                }
                // A patch the field's edge cuts may be a dune's corner.
                assert!(
                    edge || size >= least,
                    "{form}: a pile of {size} cells (least {least})"
                );
            }
        }
    }
    /// Projects saved with Sinuosity open with the wind swinging 5° plus 50° per unit of it.
    #[test]
    fn sinuosity_migrates_to_wind_variability() {
        let mut old = Params::new();
        old.insert("sinuosity".into(), f(0.5));
        let p = Dunes.schema().migrate_params(&old);
        assert!(!p.contains_key("sinuosity"));
        assert_eq!(p["wind_spread"].as_f32(), 30.0);
        // A project that already has the new param keeps it.
        old.insert("wind_spread".into(), f(12.0));
        assert_eq!(
            Dunes.schema().migrate_params(&old)["wind_spread"].as_f32(),
            12.0
        );
    }

    /// A fictional old project: a Dunes node with a promoted Sinuosity slider (0-1) opens with a
    /// Wind variability slider over the 5-55 degrees the saved value maps to.
    #[test]
    fn a_promoted_sinuosity_slider_becomes_a_wind_variability_slider() {
        let reg = crate::registry();
        let mut g = tir_core::Graph::new();
        let mut old = Params::new();
        old.insert("sinuosity".into(), f(0.5));
        let id = g.add_node("dunes", old, [0.0, 0.0]);
        let mut sliders = vec![tir_core::Promoted {
            node: id,
            param: "sinuosity".into(),
            label: "Sinuosity".into(),
            min: 0.0,
            max: 1.0,
            unit: Unit::Ratio,
            help: String::new(),
            section: None,
        }];
        tir_core::migrate::project(&mut g, &mut sliders, &reg);
        assert_eq!(sliders[0].param, "wind_spread");
        assert_eq!((sliders[0].min, sliders[0].max), (5.0, 55.0));
        assert_eq!(g.nodes[&id].params["wind_spread"].as_f32(), 30.0);
        assert!(!g.nodes[&id].params.contains_key("sinuosity"));
    }

    /// The Sand supply help quotes the numbers the code uses.
    #[test]
    fn sand_supply_help_quotes_the_forms_supply() {
        let schema = Dunes.schema();
        let help = &schema.param_schema("supply").unwrap().help;
        assert!(help.contains("about 0.25 of the dune height"), "{help}");
        assert!(help.contains("0.1 for barchans"), "{help}");
    }

    /// Parabolic dunes: their steep faces (the noses' slip faces) face downwind, their trailing
    /// arms are grassed over, so part of the sand is not bare, and the blowouts dip below the
    /// ground round them.
    #[test]
    fn parabolic_noses_face_downwind_with_grassed_arms() {
        let (fl, sand) = cook_both(
            400,
            1200.0,
            &[
                ("wavelength", f(200.0)),
                ("height", f(14.0)),
                ("direction", f(90.0)),
                ("form", ParamValue::Enum("parabolic".into())),
            ],
            None,
        );
        let cell = fl.extent.metres_per_px(fl.w);
        let steep = 28f32.to_radians().tan();
        let (mut lee, mut stoss) = (0usize, 0usize);
        for y in 0..fl.h {
            for x in 1..fl.w - 1 {
                let dhdx = (fl.get(x + 1, y) - fl.get(x - 1, y)) / (2.0 * cell);
                if dhdx < -steep {
                    lee += 1;
                } else if dhdx > steep {
                    stoss += 1;
                }
            }
        }
        assert!(
            lee > 3 * stoss.max(1),
            "{lee} steep lee cells, {stoss} windward"
        );
        let dune: Vec<usize> = (0..fl.data.len()).filter(|&k| fl.data[k] > 1.0).collect();
        let grassed = dune.iter().filter(|&&k| sand.data[k] < 0.5).count();
        let share = grassed as f32 / dune.len().max(1) as f32;
        assert!(
            share > 0.2 && share < 0.9,
            "{:.0}% of the dunes grassed",
            100.0 * share
        );
        assert!(fl.min_max().0 < -0.5, "no blowout hollows");
    }

    /// Dunes grow only inside the Area mask, and the Sand mask follows it.
    #[test]
    fn dunes_grow_only_inside_the_area() {
        let n = 128;
        let area = Field::from_fn(n, n, Extent::square(1200.0), |x, _| f32::from(x < n / 2));
        let set = [("wavelength", f(150.0)), ("height", f(12.0))];
        let (fl, sand) = cook_both(n, 1200.0, &set, Some(area));
        for y in 0..n {
            for x in n / 2 + 2..n {
                assert_eq!(fl.get(x, y), 0.0);
                assert_eq!(sand.get(x, y), 0.0);
            }
        }
        let left: f32 = (0..n).map(|y| fl.get(n / 4, y)).sum();
        assert!(left > 0.0, "no dunes inside the area");
        // Without a mask the sand covers the dunes.
        let (whole, bare) = cook_both(n, 1200.0, &set, None);
        let k = whole.data.iter().position(|&v| v > 6.0).unwrap();
        assert!(bare.data[k] > 0.99);
    }

    /// Neighbouring tiles join: a tile matches the same ground cooked as part of a larger
    /// field, since the pattern is a function of world position.
    #[test]
    fn tiles_join() {
        let cancel = CancelToken::new();
        let mut p = Dunes.schema().default_params();
        p.insert("wavelength".into(), f(150.0));
        p.insert("height".into(), f(12.0));
        let at = |extent: Extent, n: u32| {
            let ctx = CookCtx {
                w: n,
                h: n,
                extent,
                cancel: &cancel,
                backend: None,
                project_dir: None,
            };
            (**Dunes.cook(&ctx, &[], &p).unwrap()[0].field().unwrap()).clone()
        };
        let whole = at(Extent::square(1200.0), 257);
        let tile = at(
            Extent {
                origin_m: [600.0, 600.0],
                size_m: [600.0, 600.0],
            },
            129,
        );
        let (mut diff, mut size) = (0.0f64, 0.0f64);
        for y in 8..121 {
            for x in 8..121 {
                let [wx, wy] = tile.extent.world_at(x, y, tile.w, tile.h);
                diff += f64::from((whole.sample_world(wx, wy) - tile.get(x, y)).abs());
                size += f64::from(tile.get(x, y).abs());
            }
        }
        assert!(
            diff < 0.03 * size,
            "tiles differ by {:.2}%",
            100.0 * diff / size
        );
    }

    /// Seif ridges' bases cover at most `SEIF_BASE_SHARE` of the ground between crests, so with
    /// 1300 m between 100 m ridges a third or more of the ground is flat corridor floor.
    #[test]
    fn linear_ridges_leave_flat_corridors() {
        let fl = cook(
            256,
            9000.0,
            &[
                ("wavelength", f(1300.0)),
                ("height", f(100.0)),
                ("variation", f(0.25)),
                ("form", ParamValue::Enum("linear".into())),
            ],
        );
        let floor = fl.data.iter().filter(|&&v| v < 0.5).count() as f32 / fl.data.len() as f32;
        assert!(
            floor > 0.33 && floor < 0.7,
            "{:.0}% corridor floor",
            100.0 * floor
        );
    }

    /// Arm length scales the star dunes' arms: with short arms less of the ground is dune.
    #[test]
    fn arm_length_shrinks_star_arms() {
        let star = |arm: f32| {
            let fl = cook(
                256,
                3000.0,
                &[
                    ("wavelength", f(600.0)),
                    ("height", f(60.0)),
                    ("arm_length", f(arm)),
                    ("form", ParamValue::Enum("star".into())),
                ],
            );
            fl.data.iter().filter(|&&v| v > 6.0).count() as f32 / fl.data.len() as f32
        };
        let (short, long) = (star(150.0), star(800.0));
        assert!(short < 0.8 * long, "short arms {short}, long {long}");
    }

    /// Small dunes ride on the big ones: they roughen the surface, leave the bare floor between
    /// the dunes bare, and no face stands steeper than repose.
    #[test]
    fn small_dunes_ride_on_the_big_ones() {
        let set = |small: f32| {
            cook(
                320,
                3000.0,
                &[
                    ("wavelength", f(700.0)),
                    ("height", f(40.0)),
                    ("supply", f(6.0)),
                    ("small_height", f(small)),
                    ("small_spacing", f(120.0)),
                ],
            )
        };
        let (plain, rough) = (set(0.0), set(8.0));
        // Mean bending (the height's departure from its four neighbours' mean), metres.
        let bending = |fl: &Field| {
            let mut s = 0.0f64;
            for y in 1..fl.h - 1 {
                for x in 1..fl.w - 1 {
                    let around =
                        fl.get(x - 1, y) + fl.get(x + 1, y) + fl.get(x, y - 1) + fl.get(x, y + 1);
                    s += f64::from((fl.get(x, y) - 0.25 * around).abs());
                }
            }
            s / f64::from((fl.w - 2) * (fl.h - 2))
        };
        let (a, b) = (bending(&plain), bending(&rough));
        assert!(
            b > 1.3 * a,
            "bending {a:.4} m plain, {b:.4} m with small dunes"
        );
        let floor = |fl: &Field| fl.data.iter().filter(|&&v| v < 0.01).count();
        // Only the toes of the big dunes reach a little further out where they carry more sand.
        let (fa, fb) = (floor(&plain), floor(&rough));
        assert!(
            fa > 0 && fb as f32 > 0.95 * fa as f32,
            "bare floor {fa} cells plain, {fb} with small dunes"
        );
        let s = steepest(&rough);
        assert!(
            s <= (REPOSE_DEG + 1.5).to_radians().tan(),
            "a {:.1}° face",
            s.atan().to_degrees()
        );
    }
}
