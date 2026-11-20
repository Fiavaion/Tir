//! Landform generators for shapes that erosion of a heightfield does not make on its own:
//! Tower Karst (steep limestone towers and cones on a flat plain) and Hoodoos (fins and
//! capped pillars carved out of an escarpment).
//!
//! Both are functions of world position: towers and pillars sit on a world-anchored jittered
//! grid, every random choice is a hash of the grid cell and the node's seed, so a tile of the
//! map cooks to the same values as the whole map.

use crate::noise::{Fractal, gradient};
use crate::shapes::node;
use crate::util::*;
use rayon::prelude::*;
use tir_core::hash::hash2;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(TowerKarst);
    r.register(Hoodoos);
}

/// Polynomial smooth minimum (Quilez): `min(a, b)` rounded over a band `k` wide.
#[inline]
fn smin(a: f32, b: f32, k: f32) -> f32 {
    if k <= 1e-6 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// Polynomial smooth maximum, the mirror of [`smin`].
#[inline]
fn smax(a: f32, b: f32, k: f32) -> f32 {
    -smin(-a, -b, k)
}

/// A random value in [0, 1) for grid cell (`ix`, `iy`), one stream per `salt`.
#[inline]
fn rnd(ix: i32, iy: i32, seed: u32, salt: u32) -> f32 {
    hash2(ix, iy, seed ^ salt.wrapping_mul(0x9e37_79b9))
}

// --- Tower Karst ----------------------------------------------------------------------------

/// How far a tower's outline wanders from a circle, as a share of its base radius.
const OUTLINE_WOBBLE: f32 = 0.08;
/// Steepest a tower's flank is made, degrees (a heightfield cannot overhang).
const MAX_FLANK_DEG: f32 = 87.0;
/// Most extra degrees one tower's flank may be steeper than the node's flank angle.
const FLANK_SPREAD_DEG: f32 = 6.0;
/// How much steeper the steep side of a tower is than its other sides (share of the slope).
const MAX_LEAN: f32 = 0.35;
/// Width of the solution flutes grooving the towers' walls, metres.
const FLUTE_M: f32 = 14.0;

/// The settings that shape every tower.
struct KarstCfg {
    spacing: f32,
    h_lo: f32,
    h_hi: f32,
    flank_deg: f32,
    crown: f32,
    clustering: f32,
    seed: u32,
}

/// One tower: a dome (a superellipse profile, pointed at `n` near 1, a full sugarloaf at 2.5)
/// whose foot is cut back to a wall no gentler than the flank slope `s`.
#[derive(Clone, Copy, Debug)]
struct Tower {
    c: [f32; 2],
    /// Height above the plain, metres.
    h: f32,
    /// tan(flank angle).
    s: f32,
    /// Superellipse exponent of the profile.
    n: f32,
    /// Base radius, metres.
    rb: f32,
    /// Furthest any part of the tower reaches from its centre, metres.
    reach: f32,
    /// The tower's steep side (unit vector × how much steeper).
    lean: [f32; 2],
    seed: u32,
}

impl Tower {
    /// Height of the tower above the plain at world point (x, y); 0 off its footprint.
    fn at(&self, x: f32, y: f32, rough: f32) -> f32 {
        let (dx, dy) = (x - self.c[0], y - self.c[1]);
        let d2 = dx * dx + dy * dy;
        if d2 >= self.reach * self.reach {
            return 0.0;
        }
        let d = d2.sqrt();
        // Distance counts for more on the steep side, so that side drops faster.
        let side = if d > 1e-6 {
            ((dx * self.lean[0] + dy * self.lean[1]) / d).max(0.0)
        } else {
            0.0
        };
        // An irregular outline: the distance wanders a little with world position.
        let wl = self.rb * 0.7;
        let wob = gradient(x / wl, y / wl, self.seed) * OUTLINE_WOBBLE * self.rb;
        let de = (d * (1.0 + side) + wob).max(0.0);
        if de >= self.rb {
            return 0.0;
        }
        // The dome, and the wall at its foot: the dome's own edge is vertical, so the wall
        // (the flank slope from the foot) is the lower of the two from the plain up to where
        // the crown takes over.
        let r = de / self.rb;
        let dome = self.h * (1.0 - r.powf(self.n)).max(0.0).powf(1.0 / self.n);
        let wall = self.s * (self.rb - de);
        let mut v = dome.min(wall);
        if rough > 0.0 && v > 0.0 {
            let f = v / self.h;
            // Crags and ledges, larger on bigger towers and fading out at the foot.
            let l = (self.rb * 0.22).max(6.0);
            let crag = Fractal {
                octaves: 4,
                lacunarity: 2.1,
                gain: 0.55,
                seed: self.seed ^ 0x00c4_a95e,
            }
            .fbm(x / l, y / l);
            // Solution flutes: grooves running straight down the walls, a noise drawn out
            // along the fall line (away from the centre) and tight across it.
            let (ux, uy) = (dx / d.max(1e-3), dy / d.max(1e-3));
            let along = x * ux + y * uy;
            let across = -x * uy + y * ux;
            let flute = gradient(
                across / FLUTE_M,
                along / (FLUTE_M * 6.0),
                self.seed ^ 0x000f_1a7e,
            );
            let wall = smoothstep(0.0, 0.12, f) * (1.0 - smoothstep(0.55, 0.95, f));
            v += rough * self.h * (0.12 * crag * smoothstep(0.0, 0.25, f) + 0.04 * flute * wall);
            v = v.max(0.0);
        }
        v
    }
}

/// A tower's base radius is between these multiples of its height: base width about 1.1 to
/// 1.8 times the height, as on real tower karst.
const WIDTH: (f32, f32) = (0.55, 0.9);

impl KarstCfg {
    /// Furthest any tower reaches from its centre, metres.
    fn max_reach(&self) -> f32 {
        self.h_hi * WIDTH.1 * (1.0 + 2.0 * OUTLINE_WOBBLE) + 1.0
    }

    /// The tower in grid cell (ix, iy), slot 0 (every cell may have one) or 1 (a second
    /// tower, only inside clusters); `None` where the cell is open plain.
    fn tower(&self, ix: i32, iy: i32, slot: u32, area: Option<&Field>) -> Option<Tower> {
        let seed = self.seed.wrapping_add(slot.wrapping_mul(0x68e3_1da4));
        let r = |salt| rnd(ix, iy, seed, salt);
        let c = [
            (ix as f32 + r(1)) * self.spacing,
            (iy as f32 + r(2)) * self.spacing,
        ];
        // Clusters: a broad pattern several towers across. Inside one every cell has a tower
        // and many a second; between them, open plain.
        let cl = Fractal {
            octaves: 3,
            lacunarity: 2.0,
            gain: 0.5,
            seed: self.seed ^ 0x0c1a_5e7e,
        }
        .fbm(c[0] / (self.spacing * 4.0), c[1] / (self.spacing * 4.0));
        let keep = if slot == 0 {
            1.0 - self.clustering * (1.0 - smoothstep(-0.12, 0.18, cl))
        } else {
            self.clustering * 0.7 * smoothstep(0.08, 0.32, cl)
        };
        let allowed = area.map_or(1.0, |m| m.sample_world(c[0], c[1]).clamp(0.0, 1.0));
        if r(3) >= keep * allowed {
            return None;
        }
        // Height: log-normal, the range covering about ±2 standard deviations.
        let (lo, hi) = (self.h_lo.max(1.0), self.h_hi.max(self.h_lo.max(1.0)));
        let mu = 0.5 * (lo.ln() + hi.ln());
        let sigma = 0.25 * (hi.ln() - lo.ln());
        let z = (-2.0 * r(4).max(1e-6).ln()).sqrt() * (std::f32::consts::TAU * r(5)).cos();
        let h = (mu + z * sigma).exp().clamp(lo, hi);
        let flank = (self.flank_deg + FLANK_SPREAD_DEG * r(6)).min(MAX_FLANK_DEG);
        let s = flank.to_radians().tan();
        let n = 1.1 + 1.5 * self.crown * (0.4 + 0.6 * r(7));
        let rb = h * (WIDTH.0 + (WIDTH.1 - WIDTH.0) * r(10));
        let a = std::f32::consts::TAU * r(8);
        let lean = MAX_LEAN * r(9);
        Some(Tower {
            c,
            h,
            s,
            n,
            rb,
            reach: rb * (1.0 + 2.0 * OUTLINE_WOBBLE) + 1.0,
            lean: [a.cos() * lean, a.sin() * lean],
            seed: hash2(ix, iy, seed ^ 0x51d0).to_bits(),
        })
    }
}

/// Every tower whose footprint may reach the extent, in a fixed order.
fn towers_for(ctx: &CookCtx, cfg: &KarstCfg, area: Option<&Field>) -> Vec<Tower> {
    let e = ctx.extent;
    let reach = cfg.max_reach();
    let cell = |v: f32| (v / cfg.spacing).floor() as i64;
    let (x0, x1) = (
        cell(e.origin_m[0] - reach),
        cell(e.origin_m[0] + e.size_m[0] + reach),
    );
    let (y0, y1) = (
        cell(e.origin_m[1] - reach),
        cell(e.origin_m[1] + e.size_m[1] + reach),
    );
    let mut out = Vec::new();
    for iy in y0..=y1 {
        for ix in x0..=x1 {
            for slot in 0..2 {
                if let Some(t) = cfg.tower(ix as i32, iy as i32, slot, area) {
                    out.push(t);
                }
            }
        }
    }
    out
}

/// Most towers the node places; a spacing far too small for the map would otherwise take
/// minutes and gigabytes to no purpose (the towers would be smaller than a cell).
const MAX_TOWERS: f64 = 4.0e6;

/// The towers' height above the plain at every cell. Each cell keeps its two highest towers
/// and joins them (by `merge`, 0..1) into a saddle, so close towers share their bases: the
/// result does not depend on the order towers are visited in.
fn karst_heights(
    ctx: &CookCtx,
    cfg: &KarstCfg,
    merge: f32,
    rough: f32,
    area: Option<&Field>,
) -> Result<Field, CookError> {
    let (w, h, e) = (ctx.w, ctx.h, ctx.extent);
    let median = (cfg.h_lo.max(1.0) * cfg.h_hi.max(1.0)).sqrt();
    let reach = cfg.max_reach();
    let cells = ((e.size_m[0] + 2.0 * reach) as f64 / cfg.spacing as f64 + 2.0)
        * ((e.size_m[1] + 2.0 * reach) as f64 / cfg.spacing as f64 + 2.0)
        * 2.0;
    if cells > MAX_TOWERS {
        return Err(CookError::Node(format!(
            "Tower spacing {} m is too small for a {} m map; try {} m or more.",
            cfg.spacing,
            e.size_m[0].max(e.size_m[1]),
            ((cfg.spacing as f64) * (cells / MAX_TOWERS).sqrt()).ceil()
        )));
    }
    let towers = towers_for(ctx, cfg, area);
    let mpx = e.size_m[0] / w as f32;
    let mut out = Field::new(w, h, e);
    out.data
        .par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            if ctx.cancel.is_cancelled() {
                return;
            }
            let wy = e.world_at(0, y as u32, w, h)[1];
            let mut best = vec![[0.0f32; 2]; w as usize];
            for t in &towers {
                if (t.c[1] - wy).abs() >= t.reach {
                    continue;
                }
                let lo = ((t.c[0] - t.reach - e.origin_m[0]) / mpx - 0.5)
                    .floor()
                    .max(0.0);
                let hi = ((t.c[0] + t.reach - e.origin_m[0]) / mpx + 0.5)
                    .ceil()
                    .min(w as f32 - 1.0);
                if hi < lo {
                    continue;
                }
                for x in lo as u32..=hi as u32 {
                    let wx = e.world_at(x, y as u32, w, h)[0];
                    let v = t.at(wx, wy, rough);
                    let b = &mut best[x as usize];
                    if v > b[0] {
                        *b = [v, b[0]];
                    } else if v > b[1] {
                        b[1] = v;
                    }
                }
            }
            for (o, [m1, m2]) in row.iter_mut().zip(best) {
                // Where two towers overlap, rock fills between them: a smooth maximum (a
                // saddle that never rises above the lower tower) plus a share of the lower
                // one. Both fade to nothing at the foot of either, so an edge is never a step.
                *o = smax(m1, m2, (merge * 0.8 * median).min(m2)) + merge * 0.35 * m2;
            }
        });
    ctx.cancel.check()?;
    Ok(out)
}

node!(
    TowerKarst,
    NodeSchema::new(
        "tower_karst",
        "Tower Karst",
        "Generate",
        "Steep limestone towers and cones rising from a flat plain, each its own height and width, scattered in clusters with open plain between."
    )
    .synonyms(&[
        "karst",
        "limestone",
        "towers",
        "pinnacles",
        "fenglin",
        "fengcong",
        "cone karst",
        "mogotes",
        "sugarloaf",
        "pillars"
    ])
    .input(PinSchema::optional("ground", DataKind::Height))
    .input(PinSchema::optional("area", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("towers", DataKind::Mask))
    .param(
        ParamSchema::float(
            "spacing",
            "Tower spacing",
            "Average distance between neighbouring towers.",
            Unit::Metres,
            20.0,
            5000.0,
            300.0
        )
        .key()
        .log()
    )
    .param(ParamSchema::float(
        "min_height",
        "Lowest towers",
        "Height of the smallest towers above the plain.",
        Unit::Metres,
        1.0,
        3000.0,
        80.0
    ))
    .param(
        ParamSchema::float(
            "max_height",
            "Tallest towers",
            "Height of the tallest towers above the plain. Most towers fall between the two.",
            Unit::Metres,
            1.0,
            3000.0,
            260.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "flank",
            "Flank angle",
            "Steepness of the walls at the foot of the towers, below the rounded crowns; each tower is up to 6° steeper, and steeper still on one side.",
            Unit::Degrees,
            30.0,
            MAX_FLANK_DEG,
            72.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "crown",
        "Crown rounding",
        "Shape of the tops: 0 sharp peaks, 1 rounded sugarloaf domes.",
        Unit::Ratio,
        0.0,
        1.0,
        0.55
    ))
    .param(ParamSchema::float(
        "clustering",
        "Clustering",
        "0 spreads the towers evenly; 1 gathers them into tight clusters with open plain between.",
        Unit::Ratio,
        0.0,
        1.0,
        0.6
    ))
    .param(ParamSchema::float(
        "merging",
        "Base merging",
        "How far close towers join at their feet into one massif of cones (cone karst) instead of standing apart.",
        Unit::Ratio,
        0.0,
        1.0,
        0.4
    ))
    .param(ParamSchema::float(
        "roughness",
        "Crags",
        "Ledges and crags on the towers' sides.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Where the towers stand and how tall each one is.",
        1
    )),
    |ctx, inputs, p| {
        let (lo, hi) = (p_f32(p, "min_height"), p_f32(p, "max_height"));
        let cfg = KarstCfg {
            spacing: p_f32(p, "spacing").max(1.0),
            h_lo: lo.min(hi),
            h_hi: lo.max(hi),
            flank_deg: p_f32(p, "flank").clamp(1.0, MAX_FLANK_DEG),
            crown: p_f32(p, "crown").clamp(0.0, 1.0),
            clustering: p_f32(p, "clustering").clamp(0.0, 1.0),
            seed: p_seed(p, "seed"),
        };
        let area = opt_field(inputs, 1).map(|m| fit(ctx, m));
        let merge = p_f32(p, "merging").clamp(0.0, 1.0);
        let rough = p_f32(p, "roughness").clamp(0.0, 1.0);
        let towers = karst_heights(ctx, &cfg, merge, rough, area.as_ref())?;
        let mask_f = towers.map(|v| smoothstep(0.5, 6.0, v));
        let out = match opt_field(inputs, 0) {
            Some(g) => zip(&fit(ctx, g), &towers, |a, b| a + b),
            None => towers,
        };
        Ok(vec![height(out), mask(mask_f)])
    }
);

// --- Hoodoos --------------------------------------------------------------------------------

/// Share of pillar sites left empty, so the rows have gaps.
const PILLAR_GAPS: f32 = 0.12;
/// Fin rows are this many times the pillar spacing apart.
const ROW_SPACING: f32 = 1.4;
/// The rows wander up to this many pillar spacings to either side...
const BEND: f32 = 0.6;
/// ...over about this many pillar spacings.
const BEND_SCALE: f32 = 7.0;
/// Patches of hoodoos and of plain gullied slope are about this many pillar spacings across.
const PATCH_SCALE: f32 = 9.0;
/// The Hoodoos node's layouts (saved by name): pillars on bent rows, or fins and pillars
/// between joint cracks ([`HoodooCfg::jointed`]).
const HOODOO_LAYOUTS: [&str; 2] = ["rows", "cracks"];

/// Half-width, in cells, over which a jointed column's top eases from one hard bed to the next.
const BED_EASE_CELLS: f32 = 1.25;

/// The mean of `floor` over `q ± a`: `floor(q)` away from a whole number, a straight ramp
/// across one (`a` 0 or not finite: `floor(q)`).
fn box_floor(q: f32, a: f32) -> f32 {
    if !(a > 0.0 && a.is_finite() && q.is_finite()) {
        return q.floor();
    }
    // Over a span of many whole numbers the mean is half a step below the middle.
    if a > 32.0 {
        return q - 0.5;
    }
    let (lo, hi) = (q - a, q + a);
    let mut s = lo.floor();
    let mut m = s + 1.0;
    while m <= hi {
        s += (hi - m) / (hi - lo);
        m += 1.0;
    }
    s
}

/// The settings that shape every pillar.
struct HoodooCfg {
    /// Unit vector along the fins, and across them.
    along: [f32; 2],
    across: [f32; 2],
    su: f32,
    sv: f32,
    depth: f32,
    cap: f32,
    taper: f32,
    fins: f32,
    seed: u32,
}

/// One pillar site: centre, cap radius, top height.
#[derive(Clone, Copy)]
struct Pillar {
    u: f32,
    v: f32,
    r: f32,
    top: f32,
}

impl HoodooCfg {
    /// Horizontal run of a shaft from its cap edge to its foot, for cap radius `r`.
    fn run(&self, r: f32) -> f32 {
        r * (0.12 + 2.2 * self.taper)
    }

    /// Depth below a shape's top at distance `d` from its axis (cap radius `r`): flat on the
    /// cap, a sheer drop through the caprock, then the shaft widening down to the foot.
    fn depth_at(&self, d: f32, r: f32, cap: f32) -> f32 {
        if d <= r {
            return 0.0;
        }
        let edge = (0.15 * r).max(1e-3);
        let run = self.run(r).max(1e-3);
        let step = cap * ((d - r) / edge).min(1.0);
        step + ((d - r - edge).max(0.0) / run) * (self.depth - cap).max(0.0)
    }

    fn row_offset(&self, j: i32) -> f32 {
        rnd(j, 0, self.seed, 11) * self.su
    }

    /// The pillar at site `i` of fin row `j`, its top on the land `land`; `None` for a gap.
    fn pillar(&self, i: i32, j: i32, land: &Field) -> Option<Pillar> {
        let r = |salt| rnd(i, j, self.seed, salt);
        if r(1) < PILLAR_GAPS {
            return None;
        }
        let u = self.row_offset(j) + (i as f32 + 0.5 + (r(2) - 0.5) * 0.4) * self.su;
        let v = (j as f32 + 0.5 + (r(3) - 0.5) * 0.3) * self.sv;
        // Most pillars slender, a few broad ones (castles left by a wider cap).
        let rad = self.su * (0.15 + 0.27 * r(4) * r(4));
        // Back from the bent rows to the ground (near enough: the bend is gentle).
        let (wu, wv) = self.bend(u, v);
        let (gu, gv) = (u - wu, v - wv);
        let (x, y) = (
            gu * self.along[0] + gv * self.across[0],
            gu * self.along[1] + gv * self.across[1],
        );
        // Some pillars have lost more of their height than others.
        let short = self.depth * 0.5 * r(7) * r(7);
        Some(Pillar {
            u,
            v,
            r: rad,
            top: land.sample_world(x, y) - short,
        })
    }

    /// How far the rows bend at (u, v): a gentle wander, so they are never ruled lines.
    fn bend(&self, u: f32, v: f32) -> (f32, f32) {
        let s = self.su * BEND_SCALE;
        (
            gradient(u / s, v / s, self.seed ^ 0xbe0d) * BEND * self.su,
            gradient(u / s, v / s, self.seed ^ 0xbe1d) * BEND * self.su,
        )
    }

    /// How much of the ground at (u, v) is broken into hoodoos (0..1): they stand in
    /// patches, the slope between them only gullied.
    fn patch(&self, u: f32, v: f32) -> f32 {
        let s = self.su * PATCH_SCALE;
        let n = Fractal {
            octaves: 2,
            lacunarity: 2.0,
            gain: 0.5,
            seed: self.seed ^ 0x9a7c,
        }
        .fbm(u / s, v / (s * 0.6));
        smoothstep(-0.15, 0.15, n)
    }

    /// A strip of rock between two joints of one set, `s` m apart on average with each joint
    /// within ±40 % of its regular place: which strip coordinate `c` falls in, and how far it is
    /// from the strip's nearer joint (m).
    fn strip(&self, c: f32, s: f32, salt: u32) -> (i32, f32) {
        let k = (c / s).floor() as i32;
        let at = |k: i32| (k as f32 + 0.8 * (rnd(k, 0, self.seed, salt) - 0.5)) * s;
        let k = if c < at(k) {
            k - 1
        } else if c >= at(k + 1) {
            k + 1
        } else {
            k
        };
        (k, (c - at(k)).min(at(k + 1) - c))
    }

    /// The jointed layout at (u, v) on ground `here` m high: the height the rock is carved down
    /// to, and how much of a cap is there (0..1). Rain widens the cracks of two joint sets into
    /// slots: the set along the fins splits the escarpment into fins, the cross set (each fin's
    /// cracks offset from the next fin's, and only `1 - fins` of them opened) breaks the fins
    /// into pillars. The cracks are unevenly spaced and each slot its own width. A column's top
    /// is held at the top of the hard bed nearest under the ground, so its cap is flat, with a
    /// sheer edge the caprock's thickness deep; below, the soft shaft flares (Taper) down to
    /// the slot's floor. A heightfield cannot overhang, so a cap is never wider than its shaft.
    ///
    /// `rise` is how much the ground rises over one cell here: the hard bed a column's top is
    /// held at changes over about two and a half cells across the line where the ground
    /// crosses a bed's top (see [`box_floor`]), so that step is a smooth line at any angle to
    /// the grid instead of a staircase of one-cell cliffs.
    fn jointed(&self, u: f32, v: f32, here: f32, rise: f32) -> (f32, f32) {
        let (fin, ea) = self.strip(v, self.sv, 21);
        let wa = self.sv * (0.14 + 0.16 * rnd(fin, 1, self.seed, 22));
        // The cross joints run a little oblique to the fins.
        let uc = u + 0.3 * v + rnd(fin, 2, self.seed, 23) * self.su;
        let (col, eb) = self.strip(uc, self.su, 24 + (fin & 1) as u32);
        let opened = rnd(fin, col, self.seed, 25) >= self.fins;
        let wb = self.su * (0.1 + 0.18 * rnd(fin, col, self.seed, 26));
        // How far inside its column the point is (negative: out in a slot), and that slot's
        // half-width.
        let (inside, slot) = if opened && eb - wb < ea - wa {
            (eb - wb, wb)
        } else {
            (ea - wa, wa)
        };
        // Hard beds every half a pillar's height, their levels wandering; some columns have
        // lost more of their height than others.
        let bed = (0.5 * self.depth).max(0.5);
        let jit = 0.35 * gradient(u / (8.0 * self.su), v / (8.0 * self.su), self.seed ^ 0xbed5);
        let short = self.depth * 0.4 * rnd(fin, col, self.seed, 27).powi(2);
        let q = here / bed + jit;
        let top = (box_floor(q, BED_EASE_CELLS * rise / bed) - jit) * bed - short;
        if inside >= 0.0 {
            let ce = (0.12 * self.su).max(1e-3);
            let cap = (inside / ce).min(1.0);
            return (top - self.cap * (1.0 - cap), cap);
        }
        let t = (-inside / slot.max(1e-3)).min(1.0);
        let fall = t.powf(0.3 + 1.2 * self.taper);
        (
            top - self.cap - (self.depth - self.cap).max(0.0) * fall,
            0.0,
        )
    }

    /// Whether the pillars at sites `i` and `i + 1` of row `j` are still joined by a fin.
    fn joined(&self, i: i32, j: i32) -> bool {
        rnd(i, j, self.seed, 5) < self.fins
    }

    /// The highest any pillar or fin stands at (u, v), and how much of a cap is there (0..1).
    fn carved(&self, u: f32, v: f32, land: &Field) -> (f32, f32) {
        let j0 = (v / self.sv).floor() as i32;
        let mut best = f32::NEG_INFINITY;
        let mut cap = 0.0f32;
        for j in j0 - 2..=j0 + 2 {
            let i0 = ((u - self.row_offset(j)) / self.su).floor() as i32;
            let row: [Option<Pillar>; 6] =
                std::array::from_fn(|k| self.pillar(i0 - 2 + k as i32, j, land));
            for (k, p) in row.iter().enumerate() {
                let Some(p) = p else { continue };
                let d = ((u - p.u).powi(2) + (v - p.v).powi(2)).sqrt();
                if d > p.r + 0.15 * p.r + self.run(p.r) {
                    // Too far for this pillar's foot to reach, but a fin may.
                } else {
                    best = best.max(p.top - self.depth_at(d, p.r, self.cap));
                    cap = cap.max(1.0 - smoothstep(p.r, p.r * 1.15, d));
                }
                // A fin to the next pillar in the row, lower than both caps.
                if k + 1 < row.len()
                    && let Some(q) = row[k + 1]
                    && self.joined(i0 - 2 + k as i32, j)
                {
                    let (bu, bv) = (q.u - p.u, q.v - p.v);
                    let len2 = (bu * bu + bv * bv).max(1e-6);
                    let t = (((u - p.u) * bu + (v - p.v) * bv) / len2).clamp(0.0, 1.0);
                    let d = ((u - p.u - bu * t).powi(2) + (v - p.v - bv * t).powi(2)).sqrt();
                    let rw = 0.7 * p.r.min(q.r);
                    // Fins stand nearly as tall as their pillars: walls notched between them.
                    let notch =
                        self.cap + 0.15 * self.depth * rnd(i0 - 2 + k as i32, j, self.seed, 6);
                    let top = p.top + (q.top - p.top) * t - notch;
                    best = best.max(top - self.depth_at(d, rw, 0.0));
                }
            }
        }
        (best, cap)
    }
}

/// The fins' compass bearing, clockwise from north (−y, the top of the map). Projects saved
/// before 15 Nov 2026 kept it under `direction`, measured from +y.
const FIN_BEARING: &str = "fin_bearing";
const OLD_FIN: &str = "direction";

fn migrate_hoodoos(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(d) = p.remove(OLD_FIN) {
        p.entry(FIN_BEARING.into())
            .or_insert(tir_core::ParamValue::Float(
                tir_core::migrate::flip_bearing(d.as_f32(), 360.0),
            ));
    }
    p
}

fn migrate_hoodoos_slider(old: &str) -> Option<tir_core::SliderRename> {
    (old == OLD_FIN).then_some(tir_core::migrate::bearing_slider(FIN_BEARING, 360.0))
}

node!(
    Hoodoos,
    NodeSchema::new(
        "hoodoos",
        "Hoodoos",
        "Modify",
        "Carves the steep ground of an escarpment into rows of thin rock fins that break up into capped pillars and spires, leaving flat ground above and below alone."
    )
    .synonyms(&[
        "hoodoo",
        "spires",
        "pillars",
        "fairy chimneys",
        "tent rocks",
        "fins",
        "badlands",
        "earth pyramids",
        "caprock",
        "amphitheatre"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("pillars", DataKind::Mask))
    .output(PinSchema::new("caps", DataKind::Mask))
    .migrate(migrate_hoodoos)
    .migrate_slider(migrate_hoodoos_slider)
    .param(
        ParamSchema::float(
            "spacing",
            "Pillar spacing",
            "Distance between neighbouring pillars along a fin; the fins are a little further apart.",
            Unit::Metres,
            1.0,
            500.0,
            14.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "height",
            "Pillar height",
            "How far the ground between the pillars is cut down below their caps.",
            Unit::Metres,
            1.0,
            300.0,
            25.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "caprock",
        "Caprock thickness",
        "Thickness of the hard cap on each pillar: a sheer step at its edge before the softer shaft.",
        Unit::Metres,
        0.0,
        100.0,
        3.0
    ))
    .param(ParamSchema::float(
        "taper",
        "Taper",
        "0 straight columns; 1 pillars that widen into broad cones at their foot.",
        Unit::Ratio,
        0.0,
        1.0,
        0.45
    ))
    .param(ParamSchema::float(
        "fins",
        "Fin joining",
        "How many neighbouring pillars stay joined into fins: 0 all free-standing, 1 unbroken fins.",
        Unit::Ratio,
        0.0,
        1.0,
        0.4
    ))
    .param(
        ParamSchema::float(
            FIN_BEARING,
            "Fin direction",
            "Compass bearing the fins run in, clockwise from north at the top of the map (0 or 180 north–south, 90 east–west): usually straight down the escarpment.",
            Unit::Degrees,
            0.0,
            360.0,
            180.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "min_slope",
        "Steepness",
        "Ground steeper than this is carved into hoodoos; flatter ground (the plateau top, the valley floor) is left whole.",
        Unit::Degrees,
        0.0,
        80.0,
        14.0
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Where the pillars stand and which fins break.",
        1
    ))
    .param(ParamSchema::enumeration(
        "layout",
        "Layout",
        "Rows: pillars along gently bent rows. Cracks: fins and pillars left standing between unevenly spaced cracks in the rock, widened by rain into slots, their flat caps at the top of a hard bed.",
        &HOODOO_LAYOUTS,
        0
    ))
    .reach(600.0),
    |ctx, inputs, p| {
        let land = fit(ctx, input_field(inputs, 0, "height")?);
        let area = opt_field(inputs, 1).map(|m| fit(ctx, m));
        let su = p_f32(p, "spacing").max(0.1);
        // Worked through the bearing from +y the node once saved, so projects cook exactly as
        // before: along (sin d, cos d).
        let dir = tir_core::migrate::unflip_bearing(p_f32(p, FIN_BEARING), 360.0).to_radians();
        let cfg = HoodooCfg {
            along: [dir.sin(), dir.cos()],
            across: [dir.cos(), -dir.sin()],
            su,
            sv: su * ROW_SPACING,
            depth: p_f32(p, "height").max(0.0),
            cap: p_f32(p, "caprock").clamp(0.0, p_f32(p, "height").max(0.0)),
            taper: p_f32(p, "taper").clamp(0.0, 1.0),
            fins: p_f32(p, "fins").clamp(0.0, 1.0),
            seed: p_seed(p, "seed"),
        };
        // The escarpment: steep ground, judged over a few pillars so that small bumps
        // neither start nor stop a field of hoodoos.
        let smooth = gaussian_blur(&land, 1.5 * su * ctx.px_per_metre());
        let lo = p_f32(p, "min_slope");
        let cracks = p_str(p, "layout") == HOODOO_LAYOUTS[1];
        let e = ctx.extent;
        let (w, h) = (ctx.w, ctx.h);
        let n = (w * h) as usize;
        let rise = if cracks {
            crate::geology::rise_per_cell(&land.data, w as usize, h as usize)
        } else {
            Vec::new()
        };
        let res: Vec<(f32, f32, f32)> = (0..n)
            .into_par_iter()
            .map(|i| {
                let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                let here = land.data[i];
                let zone = smoothstep(lo, lo + 12.0, smooth.slope_deg(x, y))
                    * area.as_ref().map_or(1.0, |m| m.data[i].clamp(0.0, 1.0));
                if zone <= 0.0 || cfg.depth <= 0.0 {
                    return (here, 0.0, 0.0);
                }
                let wp = e.world_at(x, y, w, h);
                let u = wp[0] * cfg.along[0] + wp[1] * cfg.along[1];
                let v = wp[0] * cfg.across[0] + wp[1] * cfg.across[1];
                let zone = zone * cfg.patch(u, v);
                if zone <= 0.0 {
                    return (here, 0.0, 0.0);
                }
                let (wu, wv) = cfg.bend(u, v);
                let (top, cap) = if cracks {
                    cfg.jointed(u + wu, v + wv, here, rise[i])
                } else {
                    cfg.carved(u + wu, v + wv, &land)
                };
                let depth = (here - top).clamp(0.0, cfg.depth);
                // A jointed column's cap is at a bed's top, below the ground it was cut from.
                let caps = if cracks {
                    zone * cap
                } else {
                    zone * cap * (1.0 - smoothstep(0.0, cfg.cap.max(0.5), depth))
                };
                (here - zone * depth, zone * (1.0 - depth / cfg.depth), caps)
            })
            .collect();
        ctx.cancel.check()?;
        let mut out = Field::new(w, h, e);
        let mut pillars = Field::new(w, h, e);
        let mut caps = Field::new(w, h, e);
        for (i, (a, b, c)) in res.into_iter().enumerate() {
            out.data[i] = a;
            pillars.data[i] = b;
            caps.data[i] = c;
        }
        Ok(vec![height(out), mask(pillars), mask(caps)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent, ParamValue};

    fn cook(
        imp: &dyn NodeImpl,
        w: u32,
        extent: Extent,
        inputs: &[Option<Value>],
        set: &[(&str, f32)],
    ) -> Vec<Value> {
        let mut params = imp.schema().default_params();
        for (k, v) in set {
            params.insert((*k).into(), ParamValue::Float(*v));
        }
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w,
            h: w,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        imp.cook(&ctx, inputs, &params).unwrap()
    }

    fn karst(w: u32, extent: Extent, set: &[(&str, f32)]) -> Field {
        let v = cook(&TowerKarst, w, extent, &[None, None], set);
        v[0].field().unwrap().as_ref().clone()
    }

    /// Summits: cells higher than everything within `r` cells.
    fn peaks(f: &Field, r: i64, above: f32) -> Vec<f32> {
        let mut out = vec![];
        for y in r..f.h as i64 - r {
            for x in r..f.w as i64 - r {
                let v = f.get(x as u32, y as u32);
                if v < above {
                    continue;
                }
                let top = (-r..=r).all(|dy| {
                    (-r..=r).all(|dx| (dx, dy) == (0, 0) || f.get_clamped(x + dx, y + dy) < v)
                });
                if top {
                    out.push(v);
                }
            }
        }
        out.sort_by(f32::total_cmp);
        out
    }

    const PLAIN: [(&str, f32); 4] = [
        ("clustering", 0.0),
        ("merging", 0.0),
        ("roughness", 0.0),
        ("crown", 0.4),
    ];

    #[test]
    fn tower_heights_spread_across_the_range_and_stay_inside_it() {
        let mut set = PLAIN.to_vec();
        set.extend([("min_height", 60.0), ("max_height", 300.0)]);
        let f = karst(600, Extent::square(9000.0), &set);
        let p = peaks(&f, 6, 20.0);
        assert!(p.len() > 300, "{} summits", p.len());
        assert!(p.iter().all(|&v| v <= 300.5), "highest {:?}", p.last());
        // A summit falls between cells, so the lowest towers read a little low.
        assert!(p[0] >= 30.0, "lowest {}", p[0]);
        let pct = |q: f32| p[((p.len() - 1) as f32 * q) as usize];
        // About a third of the range between the 10th and 90th percentiles, at least, and
        // the median near the geometric mean of the range (log-normal).
        assert!(
            pct(0.9) - pct(0.1) > 0.35 * 240.0,
            "{} {}",
            pct(0.1),
            pct(0.9)
        );
        let gm = (60.0f32 * 300.0).sqrt();
        assert!((pct(0.5) - gm).abs() < 0.2 * gm, "median {}", pct(0.5));
    }

    #[test]
    fn flanks_are_as_steep_as_the_flank_angle() {
        let mut set = PLAIN.to_vec();
        set.extend([("min_height", 80.0), ("max_height", 200.0), ("flank", 70.0)]);
        let f = karst(800, Extent::square(1600.0), &set);
        // The wall at the foot of every tower, below the rounded crown (which starts no lower
        // than about a third of the way up).
        let mut slopes: Vec<f32> = (1..f.h - 1)
            .flat_map(|y| (1..f.w - 1).map(move |x| (x, y)))
            .filter(|&(x, y)| (5.0..24.0).contains(&f.get(x, y)))
            .map(|(x, y)| f.slope_deg(x, y))
            .collect();
        assert!(slopes.len() > 2000, "{} flank cells", slopes.len());
        slopes.sort_by(f32::total_cmp);
        let median = slopes[slopes.len() / 2];
        let p10 = slopes[slopes.len() / 10];
        assert!(median > 67.0, "median flank {median}°");
        assert!(p10 > 58.0, "10th percentile {p10}°");
        // And the plain between them is dead flat.
        let flat = f.data.iter().filter(|&&v| v == 0.0).count();
        assert!(flat > f.data.len() / 10, "{flat} plain cells");
    }

    #[test]
    fn tiles_of_the_map_cook_to_the_same_towers_as_the_whole_map() {
        let whole = Extent {
            origin_m: [-1000.0, 500.0],
            size_m: [2000.0, 2000.0],
        };
        let all = karst(200, whole, &[]);
        for (ox, oy) in [(0, 0), (100, 0), (0, 100), (100, 100)] {
            let tile = Extent {
                origin_m: [-1000.0 + ox as f32 * 10.0, 500.0 + oy as f32 * 10.0],
                size_m: [1000.0, 1000.0],
            };
            let t = karst(100, tile, &[]);
            for y in 0..100 {
                for x in 0..100 {
                    let a = all.get(x + ox, y + oy);
                    let b = t.get(x, y);
                    assert!(
                        (a - b).abs() < 0.05,
                        "({x},{y}) of tile ({ox},{oy}): {a} {b}"
                    );
                }
            }
        }
    }

    #[test]
    fn clustering_opens_up_the_plain_and_merging_fills_the_saddles() {
        let e = Extent::square(6000.0);
        let plain = |f: &Field| f.data.iter().filter(|&&v| v < 1.0).count() as f32 / 1e4 / 4.0;
        let even = karst(200, e, &[("clustering", 0.0)]);
        let clustered = karst(200, e, &[("clustering", 1.0)]);
        assert!(
            plain(&clustered) > plain(&even) + 0.1,
            "{} {}",
            plain(&clustered),
            plain(&even)
        );
        let apart = karst(200, e, &[("merging", 0.0)]);
        let joined = karst(200, e, &[("merging", 1.0)]);
        let mean = |f: &Field| f.data.iter().sum::<f32>() / f.data.len() as f32;
        assert!(mean(&joined) > mean(&apart) * 1.02);
        assert!(joined.data.iter().zip(&apart.data).all(|(a, b)| a >= b));
    }

    #[test]
    fn the_area_mask_keeps_towers_off_and_the_ground_lifts_them() {
        let e = Extent::square(3000.0);
        let none = tir_core::Field::from_fn(64, 64, e, |_, _| 0.0);
        let ground = tir_core::Field::from_fn(64, 64, e, |_, _| 50.0);
        let v = cook(
            &TowerKarst,
            64,
            e,
            &[
                Some(Value::Height(std::sync::Arc::new(ground))),
                Some(Value::Mask(std::sync::Arc::new(none))),
            ],
            &[],
        );
        let f = v[0].field().unwrap();
        assert!(f.data.iter().all(|&x| x == 50.0));
        assert!(v[1].field().unwrap().data.iter().all(|&x| x == 0.0));
    }

    /// A 30° escarpment face between a plateau and a floor, 400 m across at `w` cells.
    fn escarpment(w: u32) -> (Extent, Field) {
        let e = Extent::square(400.0);
        let t = 30f32.to_radians().tan();
        let f = Field::from_fn(w, w, e, |x, y| {
            let p = e.world_at(x, y, w, w);
            let _ = p[0];
            (p[1] - 100.0).clamp(0.0, 200.0) * t
        });
        (e, f)
    }

    fn hoodoos(w: u32, land: &Field, set: &[(&str, f32)]) -> Vec<Value> {
        cook(
            &Hoodoos,
            w,
            land.extent,
            &[Some(Value::Height(std::sync::Arc::new(land.clone()))), None],
            set,
        )
    }

    /// A Hoodoos saved before 15 Nov 2026 (Fin direction from +y under `direction`) carves
    /// byte for byte the same, converts once, and a promoted slider follows.
    #[test]
    fn hoodoos_saved_with_the_old_fin_direction_carve_the_same_and_convert_once() {
        let (_, land) = escarpment(96);
        let schema = Hoodoos.schema();
        for d in [
            None,
            Some(0.0),
            Some(30.0),
            Some(90.0),
            Some(200.5),
            Some(350.0),
        ] {
            let mut old = Params::new();
            old.insert("spacing".into(), ParamValue::Float(14.0));
            if let Some(d) = d {
                old.insert(OLD_FIN.into(), ParamValue::Float(d));
            }
            let once = schema.migrate_params(&old);
            assert_eq!(schema.migrate_params(&once), once);
            assert!(!once.contains_key(OLD_FIN));
            let back = tir_core::migrate::unflip_bearing(
                schema.normalise_params(&old)[FIN_BEARING].as_f32(),
                360.0,
            );
            assert_eq!(back.to_bits(), d.unwrap_or(0.0).to_bits(), "{d:?}");
        }
        // Fins north–south (bearing 0 or 180) run along y on this face, which rises north to
        // south; east–west ones (90) across it, so the two carve differently.
        let a = hoodoos(96, &land, &[(FIN_BEARING, 180.0)]);
        let b = hoodoos(96, &land, &[(FIN_BEARING, 90.0)]);
        assert_ne!(a[0].field().unwrap().data, b[0].field().unwrap().data);
        let r = schema.migrate_slider_for(OLD_FIN).unwrap();
        assert_eq!((r.param, r.range(0.0, 360.0)), (FIN_BEARING, (0.0, 360.0)));
    }

    #[test]
    fn hoodoos_stand_their_height_above_cut_ground_on_the_face_only() {
        let (_, land) = escarpment(400);
        let v = hoodoos(400, &land, &[("height", 25.0), ("spacing", 14.0)]);
        let out = v[0].field().unwrap();
        let pillars = v[1].field().unwrap();
        // On the face (rows 160..240, metres 160..240, well inside the 100..300 m slope):
        // some cells keep the land's height (caps), many are cut the full depth.
        let face: Vec<f32> = (160..240)
            .flat_map(|y| (0..400).map(move |x| (x, y)))
            .map(|(x, y)| land.get(x, y) - out.get(x, y))
            .collect();
        let capped = face.iter().filter(|&&d| d < 0.5).count() as f32 / face.len() as f32;
        let cut = face.iter().filter(|&&d| d > 20.0).count() as f32 / face.len() as f32;
        // (Uncut ground between the patches of hoodoos counts as capped here.)
        assert!((0.03..0.6).contains(&capped), "capped {capped}");
        assert!(cut > 0.15, "cut {cut}");
        assert!(face.iter().all(|&d| (-1e-3..=25.001).contains(&d)));
        // The plateau and the floor are left alone.
        for y in (0..60).chain(340..400) {
            for x in 0..400 {
                assert_eq!(out.get(x, y), land.get(x, y), "({x},{y})");
                assert_eq!(pillars.get(x, y), 0.0);
            }
        }
        // Fins and pillars are separate: along rows across the fins (19.6 m apart), the
        // land rises out of a cut gully onto a fin or a cap again and again (in the patches
        // that are broken into hoodoos).
        let rises: usize = [170, 190, 210, 230]
            .into_iter()
            .map(|row| {
                let d = |x| land.get(x, row) - out.get(x, row);
                (1..400).filter(|&x| d(x) < 8.0 && d(x - 1) >= 8.0).count()
            })
            .sum();
        assert!(rises >= 20, "{rises} fins along four rows");
    }

    /// The Cracks layout: fins and pillars between slots opened along two sets of unevenly
    /// spaced cracks, their caps flat at a bed's top; the rock is only ever cut down, never by
    /// more than the pillar height, the plateau and floor untouched; and it moves with the seed.
    #[test]
    fn the_cracks_layout_leaves_capped_fins_and_pillars_between_slots() {
        let (_, land) = escarpment(400);
        let run = |seed: i32| {
            let mut params = Hoodoos.schema().default_params();
            for (k, v) in [
                ("height", 25.0),
                ("spacing", 16.0),
                ("fins", 0.3),
                ("caprock", 3.0),
            ] {
                params.insert(k.into(), ParamValue::Float(v));
            }
            params.insert("layout".into(), ParamValue::Enum("cracks".into()));
            params.insert("seed".into(), ParamValue::Int(seed));
            let cancel = CancelToken::new();
            let ctx = CookCtx {
                w: 400,
                h: 400,
                extent: land.extent,
                cancel: &cancel,
                backend: None,
                project_dir: None,
            };
            let input = [Some(Value::Height(std::sync::Arc::new(land.clone()))), None];
            Hoodoos.cook(&ctx, &input, &params).unwrap()
        };
        let v = run(1);
        let (out, caps) = (v[0].field().unwrap(), v[2].field().unwrap());
        let face: Vec<(u32, u32)> = (160..240)
            .flat_map(|y| (0..400).map(move |x| (x, y)))
            .collect();
        let cut = |&(x, y): &(u32, u32)| land.get(x, y) - out.get(x, y);
        assert!(face.iter().all(|p| (-1e-3..=25.001).contains(&cut(p))));
        let deep = face.iter().filter(|p| cut(p) > 15.0).count() as f32 / face.len() as f32;
        let capped =
            face.iter().filter(|&&(x, y)| caps.get(x, y) > 0.5).count() as f32 / face.len() as f32;
        assert!(deep > 0.15, "slots cover {deep}");
        assert!(capped > 0.05, "caps cover {capped}");
        // A cap is level: up the slope (which rises 0.58 m a cell) a cap cell's neighbour on
        // the same cap is at nearly the same height.
        let level = face
            .iter()
            .filter(|&&(x, y)| caps.get(x, y) > 0.99 && caps.get(x, y + 1) > 0.99)
            .filter(|&&(x, y)| (out.get(x, y) - out.get(x, y + 1)).abs() < 0.1)
            .count();
        assert!(level > 100, "{level} level cap cells");
        for y in (0..60).chain(340..400) {
            for x in 0..400 {
                assert_eq!(out.get(x, y), land.get(x, y), "({x},{y})");
            }
        }
        let other = run(2);
        let moved = out
            .data
            .iter()
            .zip(&other[0].field().unwrap().data)
            .filter(|(a, b)| (*a - *b).abs() > 1.0)
            .count();
        assert!(moved > 5000, "the seed moved {moved} cells");
    }

    /// Where the ground crosses a hard bed's top at 27° or 45° to the grid, the jointed
    /// columns' tops step from one bed to the next along a straight line: the step's half-way
    /// contour runs within a third of a cell of the true line and no cell along it stands out
    /// as a tooth. Each cell took its own bed (a floor of its height), so the step was a
    /// one-cell cliff on a staircase. Joints far apart: no slot in the way.
    #[test]
    fn a_column_top_steps_between_beds_along_a_straight_line() {
        let cfg = HoodooCfg {
            along: [0.0, 1.0],
            across: [1.0, 0.0],
            su: 1.0e5,
            sv: 1.0e5 * ROW_SPACING,
            depth: 20.0,
            cap: 2.0,
            taper: 0.35,
            fins: 1.0,
            seed: 7,
        };
        let n = 120u32;
        let bed = 10.0;
        // The window sits mid-column, far from any joint, where the jitter is all but constant.
        let (u0, v0) = (3.3e5, 4.1e5);
        let jit = 0.35 * gradient(u0 / 8.0e5, v0 / 8.0e5, cfg.seed ^ 0xbed5);
        for deg in [27.0f32, 45.0] {
            let nrm = [deg.to_radians().cos(), deg.to_radians().sin()];
            let o = [60.0f32, 60.0];
            // Ground rising 0.5 m a cell along `nrm` (a bed every 20 cells); a bed's top crosses
            // it on the line through o.
            let rise = 0.5;
            let ground = |x: f32, y: f32| {
                (3.0 - jit) * bed + rise * ((x - o[0]) * nrm[0] + (y - o[1]) * nrm[1])
            };
            let f = Field::from_fn(n, n, Extent::square(n as f32), |x, y| {
                let (x, y) = (x as f32, y as f32);
                cfg.jointed(u0 + x, v0 + y, ground(x, y), rise).0
            });
            let near = |d: f32| {
                (0..n * n).map(|i| (i % n, i / n)).find(|&(x, y)| {
                    ((x as f32 - o[0]) * nrm[0] + (y as f32 - o[1]) * nrm[1] - d).abs() < 0.5
                })
            };
            // The tops either side of the step, and their half-way height.
            let (lo, hi) = (near(-8.0).unwrap(), near(8.0).unwrap());
            let (lo, hi) = (f.get(lo.0, lo.1), f.get(hi.0, hi.1));
            assert!((hi - lo - bed).abs() < 0.5, "{deg}°: a step of {}", hi - lo);
            let offs = crate::relief_metrics::edge_offsets(&f, 0.5 * (lo + hi), o, nrm, 4.0);
            assert!(offs.len() > 40, "{deg}°: only {} crossings", offs.len());
            let worst = offs.iter().fold(0.0f32, |m, d| m.max(d.abs()));
            assert!(worst < 1.0 / 3.0, "{deg}°: the step wanders {worst} cells");
            let tooth = crate::relief_metrics::edge_tooth(&f, o, nrm, 3.0);
            assert!(
                tooth < 0.2 * bed,
                "{deg}°: teeth {tooth} m high on the step"
            );
        }
    }

    #[test]
    fn taper_widens_the_pillars_and_flat_ground_is_never_carved() {
        let (_, land) = escarpment(200);
        let removed = |taper: f32| {
            let v = hoodoos(200, &land, &[("taper", taper)]);
            let out = v[0].field().unwrap();
            land.data
                .iter()
                .zip(&out.data)
                .map(|(a, b)| a - b)
                .sum::<f32>()
        };
        assert!(removed(1.0) < 0.8 * removed(0.0));
        let flat = Field::from_fn(100, 100, Extent::square(400.0), |_, _| 120.0);
        let v = hoodoos(100, &flat, &[]);
        assert_eq!(v[0].field().unwrap().data, flat.data);
    }
}
