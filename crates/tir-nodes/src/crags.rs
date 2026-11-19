//! Crags: rock detail for steep ground. Erosion leaves walls smooth at the scale a render shows
//! them; real rock faces are cut by gullies (chutes running straight down the fall line) with
//! buttresses between them, stepped by ledges where harder beds stand out, broken into blocky
//! crags along their joints, and fed by the chutes into talus cones at their feet.
//!
//! Everything is a function of world position and the node's seed (gullies and buttresses are
//! ridged and fBm noise stretched down the fall line, without seams, by the fixed-axis blend of
//! [`crate::direction`]; crags are world-anchored Worley cells; ledges follow height), so the
//! pattern does not depend on the grid or on threads. Only steep ground is touched: flats,
//! valley floors and the channels on them stay as they were, so this runs before Rivers.

use crate::direction::stretched;
use crate::gpu::NoiseMode;
use crate::noise::{Fractal, cell_point};
use crate::noise_nodes::pattern_mean;
use crate::shapes::node;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(Crags);
}

/// How many times longer than wide gullies and buttresses run down the fall line.
const STRETCH: f32 = 3.5;

/// How much thicker than the talus height a cone may grow over falling ground before it
/// stops; it thins to nothing over that margin.
const THICK: f32 = 1.25;

/// How far a talus cone runs from its apex, in multiples of the distance it takes to fall
/// its own height at the resting angle; it thins to nothing over the last part of that.
const RUN: f32 = 2.5;

/// The finest detail drawn, in cells: anything narrower turns into speckle.
const MIN_CELLS: f32 = 3.0;

/// Face layout (the `face_angle` setting): the steepness is judged over this many cells, and
/// faces this many degrees under the setting are blended from the plan's layout to the face's.
const FACE_BLUR_CELLS: f32 = 2.0;
const FACE_BLEND_DEG: f32 = 10.0;

/// Fractured rock (see [`Cfg::fracture`]): the deepest usual set-back of a block (m), the
/// joints' mean spacing (m), the beds' mean thickness (m) and the two joint sets' normals.
struct Fracture {
    depth: f32,
    spacing: f32,
    bed: f32,
    set_a: [f32; 2],
    set_b: [f32; 2],
}

impl Fracture {
    /// The joint sets' directions come from the seed: the second set crosses the first at 75
    /// to 105°.
    fn new(depth: f32, spacing: f32, bed: f32, seed: u32) -> Fracture {
        let r = |k: u32| tir_core::hash::hash2(k as i32, 0, seed ^ 0x0f1e_2d3c);
        let a = std::f32::consts::PI * r(1);
        let b = a + (75.0 + 30.0 * r(2)).to_radians();
        Fracture {
            depth,
            spacing: spacing.max(1.0),
            bed: bed.max(1.0),
            set_a: [a.cos(), a.sin()],
            set_b: [b.cos(), b.sin()],
        }
    }
}

/// Face layout's joint sets for a face whose fall line runs along `axis`: one set of joints
/// running straight down the face, spaced along it, and one along it, so the blocks on a face
/// are square to it rather than cut into wedges by joints running obliquely across it. Both are
/// snapped to the nearest of [`crate::direction`]'s fixed axes, so the joints stay put while
/// the wall turns a little; where the wall turns past the next axis the columns of rock break
/// along one more joint.
fn face_joints(axis: [f32; 2]) -> ([f32; 2], [f32; 2]) {
    use crate::direction::{BINS, bin_axis};
    let mut a = axis[1].atan2(axis[0]);
    if a < 0.0 {
        a += std::f32::consts::PI;
    }
    let k = (a * (BINS as f32 / std::f32::consts::PI)).round() as u32 % BINS;
    let (c, s) = bin_axis(k);
    ([-s, c], [c, s])
}

struct Cfg {
    size: f32,
    gully: f32,
    ledge: f32,
    blocks: f32,
    seed: u32,
    /// Octaves of the gully and buttress noise: as many as stay above `MIN_CELLS` wide.
    octaves: u32,
    mpp: f32,
}

impl Cfg {
    fn fractal(&self, salt: u32) -> Fractal {
        Fractal {
            octaves: self.octaves,
            lacunarity: 2.0,
            gain: 0.5,
            seed: self.seed.wrapping_mul(0x9e37_79b1).wrapping_add(salt),
        }
    }

    /// How far a gully lies below, or a buttress stands above, the smooth wall at world
    /// (x, y), with the fall line along `axis` (metres; gullies negative). Also the gully
    /// strength (0..1), which feeds the talus below.
    fn chutes(&self, x: f32, y: f32, axis: [f32; 2]) -> (f32, f32) {
        let d = [axis[0], axis[1], 1.0];
        let (u, v) = (x / self.size, y / self.size);
        // Only the two broadest octaves are stretched: stretched fine octaves comb the face
        // into parallel grooves. The finer ones roughen the face the same way in every
        // direction instead.
        let mut ridged = self.fractal(11);
        ridged.octaves = ridged.octaves.min(2);
        let r = stretched(
            u,
            v,
            d,
            STRETCH,
            pattern_mean(NoiseMode::Ridged),
            (0.0, 1.0),
            |a, b| ridged.ridged(a, b),
        );
        // The crest lines of the ridged pattern, narrow and sharp, are the chutes: V-shaped
        // grooves down the fall line.
        let chute = ((r - 0.55) / 0.45).clamp(0.0, 1.0).powf(1.5);
        let broad = self.fractal(23);
        let rib = stretched(u * 0.5, v * 0.5, d, STRETCH, 0.0, (-1.0, 1.0), |a, b| {
            broad.fbm(a, b)
        });
        let rough = self.fractal(29).fbm(u * 1.7, v * 1.7);
        (self.gully * (0.45 * rib - chute + 0.3 * rough), chute)
    }

    /// Ledges: the wall stepped into steep risers and narrower treads every `ledge` metres of
    /// height, the steps' heights wandering from place to place so the bands dip and break
    /// rather than ring the hill at fixed levels; only in patches, as harder beds come and go.
    fn ledges(&self, x: f32, y: f32, h: f32, gradient: f32) -> f32 {
        if self.ledge <= 0.0 {
            return 0.0;
        }
        // Drawn only where one step spans enough cells, as Terrace does.
        let cells = self.ledge / (gradient.max(1e-3) * self.mpp);
        let aa = smoothstep(1.5, 3.0, cells);
        if aa <= 0.0 {
            return 0.0;
        }
        let f = self.fractal(37);
        let (u, v) = (x / self.size, y / self.size);
        let t = h / self.ledge + 0.8 * f.fbm(u * 0.4, v * 0.4) + 0.25 * f.fbm(u * 1.3, v * 1.3);
        let k = t.floor();
        let s = smoothstep(0.3, 0.7, t - k);
        let patch = smoothstep(-0.1, 0.25, f.fbm(u * 0.3 + 5.1, v * 0.3 - 2.7));
        (s - (t - k)) * self.ledge * patch * aa
    }

    /// Fractured rock: how far (m) the face at world (x, y), `h` m high, is set back into the
    /// wall (negative: stands out). The rock is cut by two sets of near-vertical joints, their
    /// spacing uneven and the cross joints offset from one column of rock to the next, and
    /// into beds of uneven thickness that wander in height; every block between them is set
    /// back its own distance, so ledges step and break off, some blocks stand proud and some
    /// are gone, and a few joints are open cracks. `beds` (0..1) is how far the beds are drawn:
    /// at 0 the blocks are whole columns of rock between the joints, for a face too steep to
    /// draw a bed on (each would be a one-cell step); 1 is the full pattern. `sets`, if given,
    /// are the two joint sets' normals in place of the node's own (see [`face_joints`]).
    fn fracture(
        &self,
        f: &Fracture,
        x: f32,
        y: f32,
        h: f32,
        beds: f32,
        sets: Option<([f32; 2], [f32; 2])>,
    ) -> f32 {
        use tir_core::hash::hash2;
        let seed = self.seed ^ 0x7a3d_19c5;
        let r = |a: i32, b: i32, c: i32, k: u32| {
            hash2(
                a.wrapping_mul(7919) ^ c,
                b,
                seed.wrapping_add(k.wrapping_mul(0x9e37_79b9)),
            )
        };
        let wob = self.fractal(41);
        let s = f.spacing;
        // A strip of rock between two joints of one set: which strip a coordinate falls in, and
        // how far it is from the strip's nearer joint (m). Joints sit within ±40 % of a regular
        // spacing, so strips run from a fifth to nearly twice as wide as the spacing.
        let strip = |u: f32, salt: i32| -> (i32, f32) {
            let k = (u / s).floor() as i32;
            let at = |k: i32| (k as f32 + 0.8 * (r(k, salt, 0, 1) - 0.5)) * s;
            let k = if u < at(k) {
                k - 1
            } else if u >= at(k + 1) {
                k + 1
            } else {
                k
            };
            (k, (u - at(k)).min(at(k + 1) - u))
        };
        // The joints bend a little, so no two cracks are ruled parallel lines.
        let bend = s * 0.35 * wob.fbm(x / (4.0 * s), y / (4.0 * s));
        let (set_a, set_b) = sets.unwrap_or((f.set_a, f.set_b));
        let ua = x * set_a[0] + y * set_a[1] + bend;
        let (ia, ea) = strip(ua, 11);
        // The cross joints of each column are offset from the next column's.
        let ub = x * set_b[0] + y * set_b[1] + r(ia, 13, 0, 2) * s - bend;
        let (ib, eb) = strip(ub, 17 + (ia & 1));
        // Beds of uneven thickness, their levels wandering over a few joint spacings.
        let t = f.bed;
        let z = h / t + 0.6 * wob.fbm(x / (6.0 * s) + 3.3, y / (6.0 * s) - 1.9);
        let kb = z.floor() as i32;
        let cut = |k: i32| k as f32 + 0.9 * (r(k, 23, 0, 3) - 0.5);
        let kb = if z < cut(kb) {
            kb - 1
        } else if z >= cut(kb + 1) {
            kb + 1
        } else {
            kb
        };
        // Each block its own set-back: most a little, some a lot, a few standing proud and a
        // few gone, leaving a recess. Whole beds are harder or softer: a soft bed is worn back
        // along the whole face into a band that holds a ledge above it.
        let bed_hard = r(kb, 29, 0, 4);
        let soft = if bed_hard < 0.25 { 0.9 * f.depth } else { 0.0 };
        let q = r(ia, ib, kb, 5);
        let mut back = f.depth * (0.15 + 0.85 * q * q) * (1.3 - 0.6 * bed_hard) + soft;
        if r(ia, ib, kb, 6) < 0.08 {
            back = -0.4 * f.depth;
        } else if r(ia, ib, kb, 7) < 0.1 {
            back = 1.8 * f.depth;
        }
        if beds < 1.0 {
            // A whole column of rock between the joints: one bed of middling hardness.
            const COLUMN: i32 = 0x2b3c_4d5e;
            let q = r(ia, ib, COLUMN, 5);
            let mut column = f.depth * (0.15 + 0.85 * q * q);
            if r(ia, ib, COLUMN, 6) < 0.08 {
                column = -0.4 * f.depth;
            } else if r(ia, ib, COLUMN, 7) < 0.1 {
                column = 1.8 * f.depth;
            }
            back = column + beds.max(0.0) * (back - column);
        }
        // Open joints: some cracks in each set are gaps a few metres wide, cut deep.
        let gap = 0.05 * s;
        let open_a = r(ia, 31, 0, 8) < 0.35;
        let open_b = r(ia, ib, 37, 9) < 0.2;
        let crack = |e: f32, open: bool| {
            if open {
                1.0 - smoothstep(0.4 * gap, gap, e)
            } else {
                0.0
            }
        };
        let open = crack(ea, open_a).max(crack(eb, open_b));
        back + open * 1.5 * f.depth
    }

    /// Face layout (see the `face_angle` setting): the gullies, buttresses and crags of a face at
    /// world (x, y), `h` m high, with the fall line along `axis`, drawn from solid patterns of
    /// (x, y, h) so they are the same size up a wall as along it and on gentle ground. How far
    /// the rock stands out from the face, square to it (m; gullies negative), and the gully
    /// strength (0..1). The chutes are stretched down the fall line by squeezing the plan along
    /// the fixed axes either side of it ([`crate::direction`]) and the height along with it.
    fn face_relief(&self, x: f32, y: f32, h: f32, axis: [f32; 2]) -> (f32, f32) {
        use crate::direction::{bin_axis, squeeze, weights};
        use crate::solid::{cell_id3, fbm3, ridged3};
        let s = self.size;
        let seed = self.seed.wrapping_mul(0x9e37_79b1);
        let mean = pattern_mean(NoiseMode::Ridged);
        let (_, k0, w0, k1, w1) = weights([axis[0], axis[1], 1.0]);
        let (mut r, mut rib, mut sq) = (0.0, 0.0, 0.0);
        let hz = h / (STRETCH * s);
        for (k, w) in [(k0, w0), (k1, w1)] {
            if w > 0.0 {
                let (c, sn) = bin_axis(k);
                let (qx, qy) = squeeze(x, y, c, sn, 1.0 / STRETCH);
                let (u, v) = (qx / s, qy / s);
                r += w * (ridged3(self.octaves.min(2), u, v, hz, seed.wrapping_add(11)) - mean);
                rib += w * fbm3(
                    self.octaves,
                    0.5 * u,
                    0.5 * v,
                    0.5 * hz,
                    seed.wrapping_add(23),
                );
                sq += w * w;
            }
        }
        let norm = sq.sqrt().max(1e-6);
        let r = (mean + r / norm).clamp(0.0, 1.0);
        let rib = (rib / norm).clamp(-1.0, 1.0);
        let chute = ((r - 0.55) / 0.45).clamp(0.0, 1.0).powf(1.5);
        let k = 1.7 / s;
        let rough = fbm3(self.octaves, x * k, y * k, h * k, seed.wrapping_add(29));
        let blocks = if self.blocks > 0.0 {
            let c = 0.6 * s;
            (cell_id3(x / c, y / c, h / c, self.seed ^ 0x51ed_270b) - 0.5) * self.blocks
        } else {
            0.0
        };
        (
            self.gully * (0.45 * rib - chute + 0.3 * rough) + blocks,
            chute,
        )
    }

    /// Blocky crags: the wall broken along joints into blocks that stand a little proud of or
    /// back from their neighbours, with sheer faces between them.
    fn blocks(&self, x: f32, y: f32) -> f32 {
        if self.blocks <= 0.0 {
            return 0.0;
        }
        let c = 0.6 * self.size;
        let (id, _) = cell_point(x / c, y / c, self.seed ^ 0x51ed_270b, 1.0);
        (id - 0.5) * self.blocks
    }
}

node!(
    Crags,
    NodeSchema::new(
        "crags",
        "Crags",
        "Modify",
        "Carves rock detail into steep ground: gullies running down the face, buttresses and ledges between them, blocky crags, and talus cones piled at the foot of the walls."
    )
    .synonyms(&[
        "rock detail",
        "cliff detail",
        "rock face",
        "gullies",
        "chutes",
        "couloirs",
        "ledges",
        "buttresses",
        "talus",
        "scree cones",
        "rockfall",
        "outcrops",
        "rocky"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("rock", DataKind::Mask))
    .output(PinSchema::new("talus", DataKind::Mask))
    .param(
        ParamSchema::float(
            "size",
            "Gully spacing",
            "Distance between neighbouring gullies across a face; buttresses and crags are sized to match.",
            Unit::Metres,
            10.0,
            1000.0,
            120.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "depth",
            "Gully depth",
            "How deep the gullies cut into the face, and how far the buttresses stand out.",
            Unit::Metres,
            0.0,
            200.0,
            25.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "ledge",
        "Ledge height",
        "Height of rock between one ledge and the next (0: no ledges).",
        Unit::Metres,
        0.0,
        300.0,
        35.0
    ))
    .param(ParamSchema::float(
        "blocks",
        "Crag relief",
        "How far blocks of rock stand proud of their neighbours along the joints (0: none).",
        Unit::Metres,
        0.0,
        100.0,
        8.0
    ))
    .param(
        ParamSchema::float(
            "min_slope",
            "Steepness",
            "Ground steeper than this gets rock detail; flatter ground (plateaus, valley floors, channels) is left alone.",
            Unit::Degrees,
            5.0,
            80.0,
            32.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "talus",
        "Talus height",
        "How high the cones of fallen rock pile against the foot of the walls, highest below the gullies (0: none).",
        Unit::Metres,
        0.0,
        300.0,
        25.0
    ))
    .param(ParamSchema::float(
        "talus_angle",
        "Talus angle",
        "The steepest slope the fallen rock rests at.",
        Unit::Degrees,
        20.0,
        45.0,
        34.0
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Where the gullies, ledges and crags fall.",
        1
    ))
    .param(ParamSchema::float(
        "fracture",
        "Fracture",
        "How far blocks of rock are set back into the face. Over 0 the face breaks along two sets of unevenly spaced cracks and into beds of uneven thickness: each block stands out or sits back on its own, so ledges step and break off, some blocks are gone and some cracks gape. 0 = none.",
        Unit::Metres,
        0.0,
        200.0,
        0.0
    ))
    .param(ParamSchema::float(
        "joint_spacing",
        "Crack spacing",
        "With Fracture: the usual distance between neighbouring cracks across the face; the spacing varies from a fifth of this to nearly twice it.",
        Unit::Metres,
        2.0,
        1000.0,
        40.0
    ))
    .param(ParamSchema::float(
        "bed",
        "Bed thickness",
        "With Fracture: the usual thickness of one bed of rock, from one ledge to the next.",
        Unit::Metres,
        1.0,
        500.0,
        20.0
    ))
    .param(ParamSchema::float(
        "face_angle",
        "Face layout",
        "Faces steeper than this have their gullies, buttresses and crags laid out up the face and along it, as big on a wall as on gentle ground and standing out square to the face, and Fracture's beds fade where a face is too steep to show them. 90 = laid out over the ground plan everywhere, which draws every crag out into a streak down a steep wall.",
        Unit::Degrees,
        30.0,
        90.0,
        90.0
    ))
    .param(ParamSchema::float(
        "max_face",
        "Steepest face",
        "No rock face stands steeper than this: the edges of blocks and ledges that would are cut back to it, so every face spans a few cells of the map and has room to show its detail. 90 = as steep as the detail makes it.",
        Unit::Degrees,
        55.0,
        90.0,
        90.0
    ))
    .reach(1500.0),
    |ctx, inputs, p| {
        let land = fit(ctx, input_field(inputs, 0, "height")?);
        let area = opt_field(inputs, 1).map(|m| fit(ctx, m));
        let mpp = ctx.metres_per_px().max(1e-3);
        let size = p_f32(p, "size").max(1.0);
        let octaves = (1.0 + (size / (MIN_CELLS * mpp)).max(1.0).log2()).floor() as u32;
        let cfg = Cfg {
            size,
            gully: p_f32(p, "depth").max(0.0),
            ledge: p_f32(p, "ledge").max(0.0),
            blocks: p_f32(p, "blocks").max(0.0),
            seed: p_seed(p, "seed"),
            octaves: octaves.clamp(1, 5),
            mpp,
        };
        let frac = (p_f32(p, "fracture") > 0.0).then(|| {
            Fracture::new(
                p_f32(p, "fracture"),
                p_f32(p, "joint_spacing"),
                p_f32(p, "bed"),
                cfg.seed,
            )
        });
        let lo = p_f32(p, "min_slope");
        let talus_h = p_f32(p, "talus").max(0.0);
        let talus_tan = p_f32(p, "talus_angle").clamp(5.0, 60.0).to_radians().tan();
        let (w, h, e) = (ctx.w, ctx.h, ctx.extent);
        let n = (w * h) as usize;

        // Steepness and the fall line, judged over half a gully so that small bumps neither
        // start nor stop the rock.
        let smooth = gaussian_blur(&land, 0.5 * size / mpp);
        let grad = |x: u32, y: u32| {
            let (xi, yi) = (x as i64, y as i64);
            (
                (smooth.get_clamped(xi + 1, yi) - smooth.get_clamped(xi - 1, yi)) / (2.0 * mpp),
                (smooth.get_clamped(xi, yi + 1) - smooth.get_clamped(xi, yi - 1)) / (2.0 * mpp),
            )
        };
        let zone = Field::from_fn(w, h, e, |x, y| {
            let (gx, gy) = grad(x, y);
            let slope = (gx * gx + gy * gy).sqrt().atan().to_degrees();
            let i = (y * w + x) as usize;
            smoothstep(lo, lo + 12.0, slope) * area.as_ref().map_or(1.0, |m| m.data[i].clamp(0.0, 1.0))
        });

        // The ground's own steepness here, which on a sheer face is far steeper than the
        // smoothed wall's.
        let steepest = |x: u32, y: u32, gx: f32, gy: f32| {
            let (xi, yi) = (x as i64, y as i64);
            let lx = (land.get_clamped(xi + 1, yi) - land.get_clamped(xi - 1, yi)) / (2.0 * mpp);
            let ly = (land.get_clamped(xi, yi + 1) - land.get_clamped(xi, yi - 1)) / (2.0 * mpp);
            (gx * gx + gy * gy).sqrt().max((lx * lx + ly * ly).sqrt())
        };

        // Face layout: how far into it each cell is, by its steepness over a couple of cells
        // (the smoothed wall's slope, over half a gully, hides a narrow tower's).
        let face_deg = p_f32(p, "face_angle");
        let face_w: Option<Vec<f32>> = (face_deg < 90.0).then(|| {
            let near = gaussian_blur(&land, FACE_BLUR_CELLS);
            (0..n)
                .into_par_iter()
                .map(|i| {
                    let (xi, yi) = ((i % w as usize) as i64, (i / w as usize) as i64);
                    let gx = (near.get_clamped(xi + 1, yi) - near.get_clamped(xi - 1, yi)) / (2.0 * mpp);
                    let gy = (near.get_clamped(xi, yi + 1) - near.get_clamped(xi, yi - 1)) / (2.0 * mpp);
                    let slope = gx.hypot(gy).atan().to_degrees();
                    smoothstep(face_deg - FACE_BLEND_DEG, face_deg, slope)
                })
                .collect()
        });

        // Fractured rock: the face moved back into the wall by each block's set-back, by reading
        // the wall that far up the fall line. The steps between blocks are softened over about
        // a cell, or they alias into combs of single-cell stairs. With face layout the faces'
        // gullies, buttresses and crags move the face the same way, out or back square to it,
        // and their gully strength comes along for the talus.
        let set_back = (frac.is_some() || face_w.is_some()).then(|| {
            let moved: Vec<(f32, f32)> = (0..n)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                    let z = zone.data[i];
                    if z <= 0.0 {
                        return (0.0, 0.0);
                    }
                    let wp = e.world_at(x, y, w, h);
                    let (gx, gy) = grad(x, y);
                    let gl = gx.hypot(gy);
                    if gl <= 1e-6 {
                        return (0.0, 0.0);
                    }
                    let here = land.data[i];
                    let Some(face_w) = &face_w else {
                        let f = frac.as_ref().expect("fracture or face layout");
                        let back = cfg.fracture(f, wp[0], wp[1], here, 1.0, None);
                        let moved = land.sample_world(wp[0] - back * gx / gl, wp[1] - back * gy / gl);
                        return (z * (moved - here), 0.0);
                    };
                    let g = steepest(x, y, gx, gy);
                    // A bed spanning fewer cells than this is not drawn, as ledges are not.
                    let mut back = frac.as_ref().map_or(0.0, |f| {
                        let beds = smoothstep(1.5, 3.0, f.bed / (g.max(1e-3) * mpp));
                        let sets = face_joints(tir_core::axis(gx, gy));
                        cfg.fracture(f, wp[0], wp[1], here, beds, Some(sets))
                    });
                    let wf = face_w[i];
                    let mut gully = 0.0;
                    if wf > 0.0 {
                        let (out, chute) = cfg.face_relief(wp[0], wp[1], here, tir_core::axis(gx, gy));
                        // Standing `out` m out from the face is that far over its sine across it.
                        let sin = (g / (1.0 + g * g).sqrt()).max(0.3);
                        back -= wf * out / sin;
                        gully = wf * chute;
                    }
                    let moved = land.sample_world(wp[0] - back * gx / gl, wp[1] - back * gy / gl);
                    (z * (moved - here), z * gully)
                })
                .collect();
            let (moved, gully): (Vec<f32>, Vec<f32>) = moved.into_iter().unzip();
            (
                gaussian_blur(&Field::from_data(w, h, e, moved).expect("same size"), 0.75),
                gully,
            )
        });
        ctx.cancel.check()?;

        // The rock: gullies, buttresses, ledges and crags on the steep ground.
        let carved: Vec<(f32, f32)> = (0..n)
            .into_par_iter()
            .map(|i| {
                let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                let here = land.data[i];
                let z = zone.data[i];
                if z <= 0.0 {
                    return (here, 0.0);
                }
                let wp = e.world_at(x, y, w, h);
                let (gx, gy) = grad(x, y);
                let base = match &set_back {
                    Some((f, _)) => here + f.data[i],
                    None => here,
                };
                // Ledges are drawn only where a step spans enough cells of the ground as it
                // is here, which on a sheer face is far steeper than the smoothed wall.
                let g = steepest(x, y, gx, gy);
                let ledges = cfg.ledges(wp[0], wp[1], here, g);
                if let (Some(face_w), Some((_, face_gully))) = (&face_w, &set_back) {
                    // Face layout: the plan's gullies and crags only where it is not.
                    let plan = 1.0 - face_w[i];
                    let (mut detail, mut gully) = (ledges, face_gully[i]);
                    if plan > 0.0 {
                        let (chute, g) = cfg.chutes(wp[0], wp[1], tir_core::axis(gx, gy));
                        detail += plan * (chute + cfg.blocks(wp[0], wp[1]));
                        gully += z * plan * g;
                    }
                    return (base + z * detail, gully);
                }
                let axis = tir_core::axis(gx, gy);
                let (chute, gully) = cfg.chutes(wp[0], wp[1], axis);
                let detail = chute + ledges + cfg.blocks(wp[0], wp[1]);
                (base + z * detail, z * gully)
            })
            .collect();
        ctx.cancel.check()?;
        let rock = Field::from_data(w, h, e, carved.iter().map(|c| c.0).collect())
            .expect("same size");
        let gullies =
            Field::from_data(w, h, e, carved.iter().map(|c| c.1).collect()).expect("same size");

        // Talus: the foot of each wall (gentle ground with steep rock just above it) is a
        // source of fallen rock, piled highest below the gullies that feed it; each source
        // spreads into a cone at the resting angle, which ends where it meets the ground.
        let mut out = rock.data.clone();
        let mut talus = vec![0.0f32; n];
        if talus_h > 0.0 {
            // Cells from a foot cell to the wall above it.
            let near = (0.25 * talus_h / talus_tan / mpp).max(2.0);
            let mut cone: Vec<f32> = (0..n)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                    let open = 1.0 - zone.data[i];
                    if open <= 0.0 {
                        return f32::NEG_INFINITY;
                    }
                    let (gx, gy) = grad(x, y);
                    let g = (gx * gx + gy * gy).sqrt();
                    if g <= 1e-6 {
                        return f32::NEG_INFINITY;
                    }
                    // Just uphill: the foot of the wall is the apex of the cones, which spread
                    // out from there at the resting angle.
                    let (ux, uy) = (gx / g, gy / g);
                    let (sx, sy) = (
                        x as f32 + 0.5 + ux * near,
                        y as f32 + 0.5 + uy * near,
                    );
                    let foot = open * zone.sample(sx, sy);
                    if foot < 0.05 {
                        return f32::NEG_INFINITY;
                    }
                    let feed = 0.5 + gullies.sample(sx, sy).min(1.0);
                    rock.data[i] + talus_h * foot * feed.min(1.0)
                })
                .collect();
            ctx.cancel.check()?;
            let (ws, hs) = (w as usize, h as usize);
            // Steps to the cells already visited in a forward sweep, with the knight's moves
            // too: with only the eight neighbours the cones come out as octagonal pyramids,
            // their edges straight lines at 45° down the talus.
            // Each step's length in cells: the cone falls `talus_tan` metres a metre of it.
            let sq5 = 5f32.sqrt();
            let back = [
                (-1i64, 0i64, 1.0f32),
                (-1, -1, std::f32::consts::SQRT_2),
                (0, -1, 1.0),
                (1, -1, std::f32::consts::SQRT_2),
                (-2, -1, sq5),
                (-1, -2, sq5),
                (1, -2, sq5),
                (2, -1, sq5),
            ];
            // How far a cone runs from its apex, in cells: on ground as steep as the resting
            // angle (an apron below a cliff) it would otherwise run on down to the bottom as
            // a long straight streak.
            let mut run = vec![0.0f32; n];
            let max_run = RUN * talus_h / talus_tan / mpp;
            for pass in 0..2 {
                for k in 0..n {
                    let i = if pass == 0 { k } else { n - 1 - k };
                    let (x, y) = ((i % ws) as i64, (i / ws) as i64);
                    let (mut v, mut r) = (f32::NEG_INFINITY, 0.0);
                    for &(dx, dy, len) in &back {
                        let (dx, dy) = if pass == 0 { (dx, dy) } else { (-dx, -dy) };
                        let (nx, ny) = (x + dx, y + dy);
                        if nx >= 0 && ny >= 0 && (nx as usize) < ws && (ny as usize) < hs {
                            let j = ny as usize * ws + nx as usize;
                            let c = cone[j] - len * talus_tan * mpp;
                            if c > v {
                                (v, r) = (c, run[j] + len);
                            }
                        }
                    }
                    // A cone spreading out over a drop (a bench edge, a step down the valley)
                    // would bridge it as a ramp at the resting angle; rock piles no thicker
                    // than the talus is high, so the cone stops there.
                    if v - rock.data[i] > THICK * talus_h || r > max_run {
                        v = f32::NEG_INFINITY;
                    }
                    if v > cone[i] {
                        (cone[i], run[i]) = (v, r);
                    }
                }
            }
            // Piled against the wall it fills the corner at the foot; the wall, steeper than
            // the resting angle, rises out of it. The piles are softened over a cell or so,
            // which rounds the cones' remaining facets.
            let piles: Vec<f32> = (0..n)
                .map(|i| {
                    let pile = (cone[i] - out[i]).max(0.0);
                    pile * (1.0 - smoothstep(talus_h, THICK * talus_h, pile))
                        * (1.0 - smoothstep(0.6 * max_run, max_run, run[i]))
                })
                .collect();
            let piles = gaussian_blur(
                &Field::from_data(w, h, e, piles).expect("same size"),
                1.0,
            );
            for i in 0..n {
                let pile = piles.data[i].max(0.0);
                out[i] += pile;
                talus[i] = (pile / talus_h).clamp(0.0, 1.0);
            }
        }
        let mut out = Field::from_data(w, h, e, out).expect("same size");
        // Last, so neither the rock nor the edge of a talus pile stands steeper.
        let max_face = p_f32(p, "max_face");
        if max_face < 90.0 {
            cap_faces(&mut out, max_face.to_radians().tan() * mpp);
        }
        Ok(vec![
            height(out),
            mask(zone),
            mask(Field::from_data(w, h, e, talus).expect("same size")),
        ])
    }
);

/// Cuts back every face of `f` steeper than `drop` m a cell: the highest ground under `f` with
/// no slope steeper than that, the lower envelope of cones of that slope stood on every cell.
/// Two sweeps with the knight's moves, as the talus cones, keep the cones round.
fn cap_faces(f: &mut Field, drop: f32) {
    let (ws, hs) = (f.w as usize, f.h as usize);
    let n = ws * hs;
    let sq5 = 5f32.sqrt();
    let back = [
        (-1i64, 0i64, 1.0f32),
        (-1, -1, std::f32::consts::SQRT_2),
        (0, -1, 1.0),
        (1, -1, std::f32::consts::SQRT_2),
        (-2, -1, sq5),
        (-1, -2, sq5),
        (1, -2, sq5),
        (2, -1, sq5),
    ];
    let g = &mut f.data;
    for pass in 0..2 {
        for k in 0..n {
            let i = if pass == 0 { k } else { n - 1 - k };
            let (x, y) = ((i % ws) as i64, (i / ws) as i64);
            for &(dx, dy, len) in &back {
                let (dx, dy) = if pass == 0 { (dx, dy) } else { (-dx, -dy) };
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < ws && (ny as usize) < hs {
                    let c = g[ny as usize * ws + nx as usize] + len * drop;
                    if c < g[i] {
                        g[i] = c;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tir_core::{CancelToken, Extent, ParamValue};

    fn cook(land: &Field, set: &[(&str, f32)]) -> (Field, Field, Field) {
        let mut params = Crags.schema().default_params();
        for (k, v) in set {
            let v = if *k == "seed" {
                ParamValue::Int(*v as i32)
            } else {
                ParamValue::Float(*v)
            };
            params.insert((*k).into(), v);
        }
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: land.w,
            h: land.h,
            extent: land.extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let v = Crags
            .cook(
                &ctx,
                &[Some(Value::Height(Arc::new(land.clone()))), None],
                &params,
            )
            .unwrap();
        let f = |i: usize| v[i].field().unwrap().as_ref().clone();
        (f(0), f(1), f(2))
    }

    /// A wall rising southwards (+y) at 55° from 200 m to 900 m, a flat floor north of it and
    /// a flat top south of it: 4 m cells over 2 km.
    fn wall() -> Field {
        let e = Extent::square(2000.0);
        Field::from_fn(500, 500, e, |_, y| {
            let wy = (y as f32 + 0.5) * 4.0;
            let rise = 55f32.to_radians().tan();
            (200.0 + (wy - 700.0) * rise).clamp(200.0, 900.0)
        })
    }

    #[test]
    fn flat_ground_is_left_exactly_as_it_was() {
        let flat = Field::from_fn(120, 120, Extent::square(1200.0), |x, y| {
            300.0 + 0.02 * (x as f32 + y as f32)
        });
        let (out, rock, talus) = cook(&flat, &[]);
        assert_eq!(out.data, flat.data);
        assert!(rock.data.iter().all(|&v| v == 0.0));
        assert!(talus.data.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn the_wall_is_cut_by_gullies_running_down_the_fall_line() {
        let land = wall();
        let (out, rock, _) = cook(&land, &[("ledge", 0.0), ("blocks", 0.0), ("talus", 0.0)]);
        // Mid-face: rows 220..260 (880..1040 m, the wall spans 700..1190 m).
        let d = |x: u32, y: u32| out.get(x, y) - land.get(x, y);
        let rows = 220..260u32;
        let cut: Vec<f32> = rows
            .clone()
            .flat_map(|y| (0..500).map(move |x| d(x, y)))
            .collect();
        let deepest = cut.iter().cloned().fold(0.0, f32::min);
        assert!(deepest < -12.0, "gullies {deepest} m deep");
        assert!(cut.iter().all(|&c| c > -60.0 && c < 40.0));
        assert!(rock.get(250, 240) > 0.99);
        // Gullies run down the face (along y): the relief changes far less from one row to
        // the next than from one column to the next.
        let mean_step = |dx: i64, dy: i64| {
            let mut s = 0.0;
            let mut k = 0.0;
            for y in rows.clone() {
                for x in 10..490u32 {
                    let (x2, y2) = ((x as i64 + dx) as u32, (y as i64 + dy) as u32);
                    s += (d(x, y) - d(x2, y2)).abs();
                    k += 1.0;
                }
            }
            s / k
        };
        let (along, across) = (mean_step(0, 3), mean_step(3, 0));
        assert!(along < 0.6 * across, "along {along}, across {across}");
        // The floor and the top far from the wall are untouched.
        for x in 0..500 {
            assert_eq!(out.get(x, 20), land.get(x, 20));
            assert_eq!(out.get(x, 480), land.get(x, 480));
        }
    }

    #[test]
    fn ledges_step_the_face_and_crags_break_it() {
        let land = wall();
        let (plain, _, _) = cook(&land, &[("ledge", 0.0), ("blocks", 0.0), ("talus", 0.0)]);
        let (stepped, _, _) = cook(&land, &[("ledge", 40.0), ("blocks", 0.0), ("talus", 0.0)]);
        let (blocky, _, _) = cook(&land, &[("ledge", 0.0), ("blocks", 20.0), ("talus", 0.0)]);
        let differs = |a: &Field| {
            (220..260u32)
                .flat_map(|y| (0..500u32).map(move |x| (x, y)))
                .filter(|&(x, y)| (a.get(x, y) - plain.get(x, y)).abs() > 2.0)
                .count()
        };
        assert!(
            differs(&stepped) > 2000,
            "ledges changed {}",
            differs(&stepped)
        );
        assert!(
            differs(&blocky) > 2000,
            "crags changed {}",
            differs(&blocky)
        );
    }

    #[test]
    fn talus_piles_at_the_foot_below_the_resting_angle_and_nowhere_else() {
        let land = wall();
        let (out, _, talus) = cook(&land, &[("talus", 40.0)]);
        // Some of the foot (just north of 700 m: rows 160..175) is buried.
        let piled = (160..175u32)
            .flat_map(|y| (0..500u32).map(move |x| (x, y)))
            .filter(|&(x, y)| out.get(x, y) - land.get(x, y) > 5.0)
            .count();
        assert!(piled > 500, "{piled} cells of talus at the foot");
        assert!(talus.data.iter().any(|&t| t > 0.3));
        // The talus never stands steeper than its angle (plus a cell's rounding) and never
        // reaches far out over the floor.
        let tan = 34f32.to_radians().tan();
        for y in 100..175u32 {
            for x in 0..500u32 {
                let (a, b) = (out.get(x, y), out.get(x, y + 1));
                if talus.get(x, y) > 0.0 && talus.get(x, y + 1) > 0.0 {
                    assert!((b - a).abs() <= tan * 4.0 * 1.5 + 1e-3, "({x},{y}) {a} {b}");
                }
            }
        }
        for x in 0..500 {
            assert_eq!(out.get(x, 60), land.get(x, 60));
        }
    }

    #[test]
    fn talus_does_not_bridge_a_drop_below_a_narrow_bench() {
        // A 70° wall rising south from 710 m, a bench 60 m wide at its foot, then a 70° drop
        // of 300 m to a lower floor north of 541 m (whose own foot gets its own talus): the
        // cones fill the bench, and stop just over its edge rather than run on down over the
        // drop as a ramp at the resting angle.
        let e = Extent::square(2000.0);
        let steep = 70f32.to_radians().tan();
        let land = Field::from_fn(500, 500, e, |_, y| {
            let wy = (y as f32 + 0.5) * 4.0;
            if wy >= 710.0 {
                (200.0 + (wy - 710.0) * steep).min(900.0)
            } else if wy >= 650.0 {
                200.0
            } else {
                (200.0 - (650.0 - wy) * steep).max(-100.0)
            }
        });
        let set = [("talus", 40.0), ("size", 40.0), ("min_slope", 45.0)];
        let (out, _, talus) = cook(&land, &set);
        let t = &talus;
        let bench = (162..178u32).flat_map(|y| (0..500u32).map(move |x| t.get(x, y)));
        assert!(bench.fold(0.0, f32::max) > 0.3, "the bench holds talus");
        // The middle of the drop (584..624 m south) is bare rock but for the odd gully the
        // lower foot's talus climbs, and the lower floor beyond the reach of that talus
        // (north of 400 m) is untouched: a ramp bridging the drop would cover both.
        let drop = (146..156u32).flat_map(|y| (0..500u32).map(move |x| t.get(x, y)));
        let covered = drop.filter(|&v| v > 0.05).count();
        assert!(covered < 500, "{covered} cells of the drop under talus");
        for y in 0..100u32 {
            for x in 0..500u32 {
                assert_eq!(talus.get(x, y), 0.0, "({x},{y}) past the drop");
            }
        }
        for (a, b) in out.data.iter().zip(&land.data) {
            assert!(a - b <= 40.0 + 40.0 + 1e-3, "{a} over {b}");
        }
    }

    #[test]
    fn talus_does_not_stream_down_an_apron_as_steep_as_itself() {
        // A 70° wall above 700 m south, and below it a 30° apron 500 m long, a little gentler
        // than the 34° talus: a cone would thin by only 0.1 m a metre and run 400 m down it.
        // It stops within RUN times the 59 m a 40 m pile takes to fall its height.
        let e = Extent::square(2000.0);
        let land = Field::from_fn(500, 500, e, |_, y| {
            let wy = (y as f32 + 0.5) * 4.0;
            if wy >= 700.0 {
                (500.0 + (wy - 700.0) * 70f32.to_radians().tan()).min(1200.0)
            } else {
                (500.0 - (700.0 - wy) * 30f32.to_radians().tan()).max(211.0)
            }
        });
        let set = [("talus", 40.0), ("size", 40.0), ("min_slope", 45.0)];
        let (_, _, talus) = cook(&land, &set);
        let foot = (165..175u32).flat_map(|y| (0..500u32).map(move |x| (x, y)));
        assert!(foot.map(|(x, y)| talus.get(x, y)).fold(0.0, f32::max) > 0.3);
        for y in 80..125u32 {
            for x in 0..500u32 {
                assert_eq!(talus.get(x, y), 0.0, "({x},{y}) far down the apron");
            }
        }
    }

    /// Fracture sets blocks of the face back into the wall by their own amounts: the face is
    /// moved only back or out along the fall line by up to about twice the setting, the step
    /// changes from block to block across the face and from bed to bed up it (not along fine
    /// grooves), and the floor and top far from the wall are untouched. Off by default.
    #[test]
    fn fracture_breaks_the_face_into_set_back_blocks() {
        let land = wall();
        let base = [
            ("ledge", 0.0),
            ("blocks", 0.0),
            ("talus", 0.0),
            ("depth", 0.0),
        ];
        let (plain, _, _) = cook(&land, &base);
        let mut set = base.to_vec();
        set.extend([("fracture", 20.0), ("joint_spacing", 60.0), ("bed", 30.0)]);
        let (broken, _, _) = cook(&land, &set);
        let d = |x: u32, y: u32| broken.get(x, y) - plain.get(x, y);
        // The wall rises 1.43 m a metre: a set-back of up to 1.8 × 20 m (or a crack 1.5 ×
        // 20 m deeper) drops it by at most about 75 m, a block standing out lifts it 12 m.
        let rows = 220..260u32;
        let cells: Vec<f32> = rows
            .clone()
            .flat_map(|y| (0..500).map(move |x| d(x, y)))
            .collect();
        assert!(
            cells.iter().all(|&c| (-110.0..20.0).contains(&c)),
            "out of range"
        );
        let moved = cells.iter().filter(|c| c.abs() > 3.0).count();
        assert!(moved > cells.len() / 2, "only {moved} cells moved");
        // Blocks: the set-back is nearly the same within a block and changes at its joints, so
        // neighbouring cells mostly agree while cells a block apart often do not.
        let step = |dx: u32, dy: u32| {
            let n = rows.clone().flat_map(|y| (0..480u32).map(move |x| (x, y)));
            let v: Vec<f32> = n
                .map(|(x, y)| (d(x, y) - d(x + dx, y + dy)).abs())
                .collect();
            v.iter().sum::<f32>() / v.len() as f32
        };
        assert!(
            step(1, 0) < 0.35 * step(15, 0),
            "{} vs {}",
            step(1, 0),
            step(15, 0)
        );
        assert!(
            step(0, 1) < 0.35 * step(0, 12),
            "{} vs {}",
            step(0, 1),
            step(0, 12)
        );
        for x in 0..500 {
            assert_eq!(broken.get(x, 20), land.get(x, 20));
            assert_eq!(broken.get(x, 480), land.get(x, 480));
        }
        let (zero, _, _) = cook(&land, &[("ledge", 0.0), ("fracture", 0.0)]);
        let (unset, _, _) = cook(&land, &[("ledge", 0.0)]);
        assert_eq!(zero.data, unset.data);
    }

    /// A wall rising southwards (+y) at `deg` from 200 m to 900 m between flat ground: 4 m
    /// cells over 2 km.
    fn steep_wall(deg: f32) -> Field {
        let e = Extent::square(2000.0);
        let rise = deg.to_radians().tan();
        Field::from_fn(500, 500, e, |_, y| {
            let wy = (y as f32 + 0.5) * 4.0;
            (200.0 + (wy - 700.0) * rise).clamp(200.0, 900.0)
        })
    }

    /// How fast the relief `d` changes up a face rising `rise` m a metre (per metre of the face)
    /// over how fast it changes along it, over rows `rows`.
    fn up_over_along(d: &dyn Fn(u32, u32) -> f32, rows: std::ops::Range<u32>, rise: f32) -> f32 {
        let (mut up, mut along, mut k) = (0.0, 0.0, 0.0);
        for y in rows {
            for x in 10..490u32 {
                up += (d(x, y + 1) - d(x, y)).abs();
                along += (d(x + 1, y) - d(x, y)).abs();
                k += 1.0;
            }
        }
        // One row up the face is 4 m of plan and 4 m × √(1 + rise²) of face.
        let row = 4.0 * (1.0 + rise * rise).sqrt();
        (up / k / row) / (along / k / 4.0)
    }

    /// The new settings left at their defaults (face layout 90°, steepest face 90°) cook exactly
    /// as Crags did before them, with and without fracture.
    #[test]
    fn face_layout_and_steepest_face_at_their_defaults_change_nothing() {
        let land = wall();
        for extra in [vec![], vec![("fracture", 20.0), ("bed", 30.0)]] {
            let (a, ra, ta) = cook(&land, &extra);
            let mut set = extra.clone();
            set.extend([("face_angle", 90.0), ("max_face", 90.0)]);
            let (b, rb, tb) = cook(&land, &set);
            assert_eq!(a.data, b.data);
            assert_eq!((ra.data, ta.data), (rb.data, tb.data));
        }
    }

    /// Crags on a 75° wall. Laid out over the plan, a crag a plan metre across spans almost four
    /// metres of face up the wall, so the blocks change far more slowly up the face than along
    /// it; laid out on the face they are about as big either way. Flat ground stays untouched.
    #[test]
    fn face_layout_makes_crags_as_big_up_a_wall_as_along_it() {
        let land = steep_wall(75.0);
        let rise = 75f32.to_radians().tan();
        let base = [
            ("depth", 0.0),
            ("ledge", 0.0),
            ("talus", 0.0),
            ("blocks", 20.0),
            ("size", 80.0),
        ];
        let (plain, _, _) = cook(
            &land,
            &[
                ("depth", 0.0),
                ("ledge", 0.0),
                ("talus", 0.0),
                ("blocks", 0.0),
            ],
        );
        let (plan, _, _) = cook(&land, &base);
        let mut set = base.to_vec();
        set.push(("face_angle", 50.0));
        let (face, rock, _) = cook(&land, &set);
        // Mid-face: the wall spans 700..888 m (rows 175..222).
        let rows = 190..208u32;
        let r_plan = up_over_along(&|x, y| plan.get(x, y) - plain.get(x, y), rows.clone(), rise);
        let r_face = up_over_along(&|x, y| face.get(x, y) - plain.get(x, y), rows.clone(), rise);
        assert!(r_plan < 0.45, "plan layout: {r_plan}");
        assert!(r_face > 0.6 && r_face < 1.6, "face layout: {r_face}");
        assert!(rock.get(250, 200) > 0.99);
        let moved = rows
            .flat_map(|y| (0..500u32).map(move |x| (x, y)))
            .filter(|&(x, y)| (face.get(x, y) - plain.get(x, y)).abs() > 3.0)
            .count();
        assert!(moved > 2000, "only {moved} cells moved");
        for x in 0..500 {
            assert_eq!(face.get(x, 20), land.get(x, 20));
            assert_eq!(face.get(x, 480), land.get(x, 480));
        }
    }

    /// Fracture's beds fade where a face is too steep to draw them: with no beds the set-back
    /// is the same all the way up a column of rock, and in full it changes from bed to bed.
    #[test]
    fn beds_too_thin_for_a_face_fade_to_whole_columns() {
        let cfg = Cfg {
            size: 120.0,
            gully: 0.0,
            ledge: 0.0,
            blocks: 0.0,
            seed: 3,
            octaves: 3,
            mpp: 4.0,
        };
        let f = Fracture::new(20.0, 60.0, 30.0, 3);
        let sets = Some(face_joints([0.0, 1.0]));
        let column = |beds: f32| -> Vec<f32> {
            (0..60)
                .map(|k| cfg.fracture(&f, 333.0, 1000.0, 200.0 + 10.0 * k as f32, beds, sets))
                .collect()
        };
        let none = column(0.0);
        assert!(none.iter().all(|&b| b == none[0]), "{none:?}");
        let full = column(1.0);
        let changes = full.windows(2).filter(|w| w[0] != w[1]).count();
        assert!(changes >= 5, "{changes} bed changes up 600 m of 30 m beds");
        // Half way, half way between.
        let half = column(0.5);
        for ((h, a), b) in half.iter().zip(&none).zip(&full) {
            assert!((h - 0.5 * (a + b)).abs() < 1e-3);
        }
        // The face's joints run down the fall line and along the contour.
        let (a, b) = face_joints([0.0, 1.0]);
        assert!(
            a[1].abs() < 1e-6 && (a[0].abs() - 1.0).abs() < 1e-6,
            "{a:?}"
        );
        assert!(
            b[0].abs() < 1e-6 && (b[1].abs() - 1.0).abs() < 1e-6,
            "{b:?}"
        );
    }

    /// Steepest face cuts back every face steeper than it, so no step between neighbours is
    /// steeper, never raises the ground and leaves gentle ground alone.
    #[test]
    fn steepest_face_cuts_back_faces_steeper_than_it() {
        let land = steep_wall(80.0);
        let set = [("fracture", 25.0), ("bed", 40.0), ("talus", 30.0)];
        let (sheer, _, _) = cook(&land, &set);
        let mut capped_set = set.to_vec();
        capped_set.push(("max_face", 70.0));
        let (capped, _, _) = cook(&land, &capped_set);
        let limit = 70f32.to_radians().tan() * 4.0 * 1.0001;
        let mut worst = 0.0f32;
        for y in 0..499u32 {
            for x in 0..499u32 {
                worst = worst
                    .max((capped.get(x + 1, y) - capped.get(x, y)).abs())
                    .max((capped.get(x, y + 1) - capped.get(x, y)).abs());
            }
        }
        assert!(worst <= limit, "a {worst} m step over a 4 m cell");
        let steep = |f: &Field| {
            f.data
                .windows(2)
                .filter(|w| (w[1] - w[0]).abs() > limit)
                .count()
        };
        assert!(steep(&sheer) > 0);
        assert!(capped.data.iter().zip(&sheer.data).all(|(c, s)| c <= s));
        for x in 0..500 {
            assert_eq!(capped.get(x, 20), sheer.get(x, 20));
            assert_eq!(capped.get(x, 480), sheer.get(x, 480));
        }
    }

    #[test]
    fn the_seed_moves_the_gullies() {
        let land = wall();
        let (a, _, _) = cook(&land, &[("seed", 1.0)]);
        let (b, _, _) = cook(&land, &[("seed", 2.0)]);
        let changed = a
            .data
            .iter()
            .zip(&b.data)
            .filter(|(p, q)| (*p - *q).abs() > 1.0);
        assert!(changed.count() > 5000);
    }
}
