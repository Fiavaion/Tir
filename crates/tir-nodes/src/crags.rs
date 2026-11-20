//! Crags: rock detail for steep ground. Erosion leaves walls smooth at the scale a render shows
//! them; real rock faces are cut by gullies (chutes running down the fall line) with buttresses
//! between them, stepped by ledges where harder beds stand out, broken into blocky crags along
//! their joints, and fed by the chutes into talus cones at their feet.
//!
//! Everything is a function of world position and the node's seed, so the pattern does not
//! depend on the grid or on threads. Gullies and buttresses are noise stretched down the fall
//! line without seams by the fixed-axis blend of [`crate::direction`], the space bent first so
//! they wander from it; crags and cracks follow a joint network, the faces of a solid Voronoi
//! tessellation of the bent space ([`joints`]), so cracks run every way and change direction
//! from one joint to the next. Nothing is drawn narrower than the grid can hold
//! ([`BAND_CELLS`]): steps between blocks are ramps a few cells wide, cracks are U-shaped
//! slots that fade out where they would be narrower, gully floors are rounded, and a face set
//! back further above than below gets a tread rather than folding into a trough ([`TREAD`]).
//! Only steep rock is touched ([`ROCK_FADE_DEG`]): flats, valley floors, moderate slopes and
//! the channels on them stay as they were, so this runs before Rivers.

use crate::direction::stretched;
use crate::noise::{Fractal, gradient};
use crate::shapes::node;
use crate::solid::{fbm3, gradient3};
use crate::util::*;
use rayon::prelude::*;
use tir_core::hash::{hash_u32, hash2};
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

/// The narrowest step, slot or crest drawn, in cells: a crack narrower than this fades out and
/// a step between blocks is spread over at least this, so nothing is cut one cell wide and no
/// block edge crossing the grid leaves a sawtooth of single-cell teeth.
const BAND_CELLS: f32 = 2.5;

/// How fast a set-back may grow up the fall line (m a metre of plan): the top of a block set
/// back less than the one above it, and a ledge's tread, keep a quarter of the wall's slope,
/// falling outwards, rather than tilting back into the wall (which would fold it into a trough).
const TREAD: f32 = 0.75;

/// Rock begins at the `rock_slope` setting and is in full this many degrees steeper.
const ROCK_FADE_DEG: f32 = 16.0;

/// The ground's own steepness, for where rock begins, is judged over about this distance (m),
/// or a cell where cells are coarser: a crest or a bump a few metres across starts no rock.
const ROCK_BLUR_M: f32 = 12.0;

/// How wide a gully's floor is rounded, as a share of the gully spacing (or `GULLY_FLOOR_CELLS`
/// where that is wider): a gully is a U or a rounded V, never a one-cell notch.
const GULLY_FLOOR: f32 = 0.2;
const GULLY_FLOOR_CELLS: f32 = 4.0;

/// How far a gully's noise reaches either side of its crest line before the gully ends.
const GULLY_HALF: f32 = 0.26;

/// The bend of the space the gullies are drawn in, as a share of their spacing, and the
/// spacing of its broadest wave, with finer waves on it: the gullies wander about the fall
/// line, and neighbouring gullies bend apart and together.
const GULLY_BEND: f32 = 0.4;
const GULLY_BEND_WAVE: f32 = 3.0;

/// Face layout (the `face_angle` setting): the steepness is judged over this many cells, and
/// faces this many degrees under the setting are blended from the plan's layout to the face's.
const FACE_BLUR_CELLS: f32 = 2.0;
const FACE_BLEND_DEG: f32 = 10.0;

/// The joint cells about a point: every cell of the lattice block around it, with its key, its
/// squared distance (in spacings) and its point (in spacings), and which is nearest.
struct Joints {
    cells: [(u32, f32, [f32; 3]); 27],
    near: usize,
    s: f32,
}

#[inline]
fn cell_key(cx: i32, cy: i32, cz: i32, seed: u32) -> u32 {
    hash_u32(
        (cx as u32).wrapping_mul(0x9e37_79b1)
            ^ (cy as u32).wrapping_mul(0x85eb_ca77)
            ^ (cz as u32).wrapping_mul(0x27d4_eb2f)
            ^ seed.wrapping_mul(0xc2b2_ae3d),
    )
}

#[inline]
fn unit(k: u32) -> f32 {
    (k >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// The joint network at world (x, y, z) (m), cells about `s` m apart: the faces of the Voronoi
/// tessellation of points jittered about a lattice, the space bent first by solid fBm so the
/// faces curve. The joints run every way, turn at every junction and bend between, so no two
/// are ruled parallel lines and none follows a fixed axis. Pass the height as `z` for joints
/// that cut a face into blocks as tall as they are wide, or 0 for joints laid out on the plan.
fn joints(x: f32, y: f32, z: f32, s: f32, seed: u32) -> Joints {
    let k = 1.0 / (2.5 * s);
    let bend = 0.3 * s;
    let (bx, by, bz) = (x * k, y * k, z * k);
    let wx = x + bend * fbm3(2, bx, by, bz, seed.wrapping_add(101));
    let wy = y + bend * fbm3(2, bx + 7.3, by, bz, seed.wrapping_add(211));
    let wz = z + bend * fbm3(2, bx, by - 5.1, bz, seed.wrapping_add(307));
    let (u, v, w) = (wx / s, wy / s, wz / s);
    let (iu, iv, iw) = (u.floor() as i32, v.floor() as i32, w.floor() as i32);
    let mut cells = [(0u32, 0.0f32, [0.0f32; 3]); 27];
    let mut near = 0;
    for (i, cell) in cells.iter_mut().enumerate() {
        let (ox, oy, oz) = (i as i32 % 3 - 1, i as i32 / 3 % 3 - 1, i as i32 / 9 - 1);
        let (cx, cy, cz) = (iu + ox, iv + oy, iw + oz);
        let key = cell_key(cx, cy, cz, seed);
        let p = [
            cx as f32 + unit(hash_u32(key ^ 0x5bd1_e995)),
            cy as f32 + unit(hash_u32(key ^ 0x7f4a_7c15)),
            cz as f32 + unit(hash_u32(key ^ 0x2545_f491)),
        ];
        let d = (p[0] - u).powi(2) + (p[1] - v).powi(2) + (p[2] - w).powi(2);
        *cell = (key, d, p);
    }
    for i in 1..27 {
        if cells[i].1 < cells[near].1 {
            near = i;
        }
    }
    Joints { cells, near, s }
}

/// Neighbouring joint points are about this many spacings apart, for reading a distance to the
/// joint between two cells off their squared distances alone.
const JOINT_GAP: f32 = 1.3;

impl Joints {
    /// The nearest cell's key.
    fn key(&self) -> i32 {
        self.cells[self.near].0 as i32
    }

    /// The unit normal of the joint between the nearest cell and cell `i`, and how far the
    /// point is from that joint (m).
    fn joint(&self, i: usize) -> ([f32; 3], f32) {
        let (_, d0, p) = self.cells[self.near];
        let (_, d, q) = self.cells[i];
        let m = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
        let len = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt().max(1e-6);
        (
            [m[0] / len, m[1] / len, m[2] / len],
            (d - d0) / (2.0 * len) * self.s,
        )
    }

    /// How fast the distance from a joint with normal `n` changes per metre of the plan on
    /// ground sloping by `slope` (m a metre, x and y) when the joints were drawn with the
    /// height as `z`, or with `slope` zero when drawn on the plan: a joint crossing a steep
    /// face along the contour is far narrower on the plan than in the rock.
    #[inline]
    fn plan_rate(n: [f32; 3], slope: [f32; 2]) -> f32 {
        (n[0] + n[2] * slope[0])
            .hypot(n[1] + n[2] * slope[1])
            .max(1e-3)
    }

    /// The blocks that show here and their shares, for blending a value of each block with its
    /// neighbours' across the joints: each step from block to block is a smooth ramp at least
    /// `ramp` m wide in the rock and `band` m on the plan, half way at the joint. The shares
    /// are read off the squared distances, so they change smoothly where the nearest cell
    /// changes.
    fn shares(&self, ramp: f32, band: f32, slope: [f32; 2]) -> Shares {
        let d0 = self.cells[self.near].1;
        let mut out = Shares {
            cells: [(0, 0.0); 27],
            len: 0,
        };
        // The ramp's width from the position and the slope alone: the steepest any joint can
        // cross the plan (`plan_rate` of a unit normal is at most this). Taken from the joint
        // with the nearest cell, it jumped where the nearest cell changed, and with it a third
        // block's share: a step along joints near where three blocks meet.
        let tw = 0.5 * ramp.max(band * (1.0 + slope[0] * slope[0] + slope[1] * slope[1]).sqrt());
        for (i, &(key, d, _)) in self.cells.iter().enumerate() {
            let w = if i == self.near {
                1.0
            } else {
                let gap = (d - d0) / (2.0 * JOINT_GAP) * self.s;
                if gap >= tw {
                    continue;
                }
                1.0 - smoothstep(0.0, tw, gap)
            };
            if w > 0.0 {
                out.cells[out.len] = (key as i32, w);
                out.len += 1;
            }
        }
        out
    }
}

/// Blocks and their shares (see [`Joints::shares`]).
struct Shares {
    cells: [(i32, f32); 27],
    len: usize,
}

impl Shares {
    /// `value` of each block, blended by the shares.
    fn blend(&self, value: impl Fn(i32) -> f32) -> f32 {
        let (mut sum, mut total) = (0.0, 0.0);
        for &(key, w) in &self.cells[..self.len] {
            sum += w * value(key);
            total += w;
        }
        sum / total
    }
}

/// Fractured rock (see [`Cfg::fracture`]): the deepest usual set-back of a block (m), the
/// joints' mean spacing (m) and the beds' mean thickness (m).
struct Fracture {
    depth: f32,
    spacing: f32,
    bed: f32,
}

impl Fracture {
    fn new(depth: f32, spacing: f32, bed: f32) -> Fracture {
        Fracture {
            depth,
            spacing: spacing.max(1.0),
            bed: bed.max(1.0),
        }
    }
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

    /// How far the soft crest of a gully's noise is rounded, in the noise's own units (it
    /// rises about 1.2 a gully spacing across its crest).
    fn gully_floor(&self) -> f32 {
        1.2 * GULLY_FLOOR.max(GULLY_FLOOR_CELLS * self.mpp / self.size)
    }

    /// The gully at noise value `n` (signed; its zero line is the gully's floor): 0 outside,
    /// 1 at the floor. |n| is rounded off over the floor's width, so the floor is a U.
    fn gully_at(&self, n: f32) -> f32 {
        let r = self.gully_floor();
        let an = (n * n + r * r).sqrt() - r;
        (1.0 - an / GULLY_HALF).clamp(0.0, 1.0).powf(1.5)
    }

    /// fBm of gradient noise at (u, v) (noise units, `unit` m to one), each octave faded out as
    /// it comes within a few cells of the grid, so it roughens without speckle; `squash` is
    /// how many times finer than on the plan the pattern is drawn (1 on the plan).
    fn fbm_band(&self, u: f32, v: f32, unit: f32, squash: f32, salt: u32) -> f32 {
        let seed = self.seed.wrapping_mul(0x9e37_79b1).wrapping_add(salt);
        let (mut sum, mut amp, mut norm, mut k) = (0.0, 1.0, 0.0, 1.0);
        for o in 0..6u32 {
            let cells = unit / (k * squash * self.mpp);
            let w = smoothstep(4.0, 6.0, cells);
            if w > 0.0 {
                sum += w * amp * gradient(u * k, v * k, seed.wrapping_add(o * 1013));
            }
            norm += amp;
            amp *= 0.5;
            k *= 2.0;
        }
        sum / norm
    }

    /// [`Cfg::fbm_band`] of solid noise at (x, y, z) (noise units, `unit` m to one).
    fn fbm3_band(&self, x: f32, y: f32, z: f32, unit: f32, squash: f32, salt: u32) -> f32 {
        let seed = self.seed.wrapping_mul(0x9e37_79b1).wrapping_add(salt);
        let (mut sum, mut amp, mut norm, mut k) = (0.0, 1.0, 0.0, 1.0);
        for o in 0..6u32 {
            let cells = unit / (k * squash * self.mpp);
            let w = smoothstep(4.0, 6.0, cells);
            if w > 0.0 {
                sum += w * amp * gradient3(x * k, y * k, z * k, seed.wrapping_add(o * 1013));
            }
            norm += amp;
            amp *= 0.5;
            k *= 2.0;
        }
        sum / norm
    }

    /// The bent space the gullies are drawn in: (u, v) (gully spacings) moved by up to about
    /// `GULLY_BEND` of a spacing, by a wave a few spacings long with finer ones on it, so the
    /// gullies wander about the fall line and neighbours do not run parallel.
    fn bend(&self, u: f32, v: f32) -> (f32, f32) {
        let f = Fractal {
            octaves: 3,
            lacunarity: 2.0,
            gain: 0.5,
            seed: self.seed.wrapping_mul(0x9e37_79b1).wrapping_add(53),
        };
        let k = 1.0 / GULLY_BEND_WAVE;
        (
            u + GULLY_BEND * f.fbm(u * k + 1.7, v * k - 4.1),
            v + GULLY_BEND * f.fbm(u * k - 6.3, v * k + 2.9),
        )
    }

    /// How far a gully lies below, or a buttress stands above, the smooth wall at world
    /// (x, y), with the fall line along `axis` (metres; gullies negative). Also the gully
    /// strength (0..1), which feeds the talus below.
    fn chutes(&self, x: f32, y: f32, axis: [f32; 2]) -> (f32, f32) {
        let d = [axis[0], axis[1], 1.0];
        let (u, v) = self.bend(x / self.size, y / self.size);
        // Only the two broadest octaves are stretched: stretched fine octaves comb the face
        // into parallel grooves. The finer ones roughen the face the same way in every
        // direction instead.
        let mut line = self.fractal(11);
        line.octaves = line.octaves.min(2);
        let n = stretched(u, v, d, STRETCH, 0.0, (-1.0, 1.0), |a, b| line.fbm(a, b));
        // The zero lines of the stretched noise, wandering down the fall line, are the
        // chutes: grooves with rounded floors.
        let chute = self.gully_at(n);
        let broad = self.fractal(23);
        let rib = stretched(u * 0.5, v * 0.5, d, STRETCH, 0.0, (-1.0, 1.0), |a, b| {
            broad.fbm(a, b)
        });
        let k = 1.7 / self.size;
        let rough = self.fbm_band(x * k, y * k, 1.0 / k, 1.0, 29);
        (self.gully * (0.45 * rib - chute + 0.3 * rough), chute)
    }

    /// Ledges: the wall stepped into steep risers and narrower treads every `ledge` metres of
    /// height, the steps' heights wandering from place to place so the bands dip and break
    /// rather than ring the hill at fixed levels; only in patches, as harder beds come and go.
    fn ledges(&self, x: f32, y: f32, h: f32, gradient: f32) -> f32 {
        if self.ledge <= 0.0 {
            return 0.0;
        }
        // Drawn only where one step spans enough cells, as Terrace does, and each riser
        // spans at least `BAND_CELLS`: where a step spans few cells it is a gentle swell.
        let cells = self.ledge / (gradient.max(1e-3) * self.mpp);
        let aa = smoothstep(1.5, 3.0, cells);
        if aa <= 0.0 {
            return 0.0;
        }
        let riser = (BAND_CELLS / cells).clamp(0.4, 1.0);
        let f = self.fractal(37);
        let (u, v) = (x / self.size, y / self.size);
        let t = h / self.ledge + 0.8 * f.fbm(u * 0.4, v * 0.4) + 0.25 * f.fbm(u * 1.3, v * 1.3);
        let k = t.floor();
        let s = smoothstep(0.5 - 0.5 * riser, 0.5 + 0.5 * riser, t - k);
        let patch = smoothstep(-0.1, 0.25, f.fbm(u * 0.3 + 5.1, v * 0.3 - 2.7));
        // Treads keep some of the wall's slope, falling outwards (see `TREAD`): a dead-level
        // tread where the steps' levels wander would tilt back into the wall, holding a trough.
        TREAD * (s - (t - k)) * self.ledge * patch * aa
    }

    /// Fractured rock: how far (m) the face at world (x, y), `h` m high, is set back into the
    /// wall (negative: stands out). The rock is cut along the joint network ([`joints`], drawn
    /// with the height, so blocks are as tall as they are wide on any face) and into beds of
    /// uneven thickness that wander in height; every block between them is set back its own
    /// distance, so ledges step and break off, some blocks stand proud and some are gone, and
    /// some joints are open cracks: U-shaped slots of their own width, most of them running
    /// down the face, some along the beds. `beds` (0..1) is how far the beds are drawn: at 0
    /// the blocks are whole columns of rock between the joints, for a face too steep to draw
    /// a bed on (each would be a one-cell step); 1 is the full pattern. `axis` is the fall
    /// line and `slope` the ground's slope (m a metre, x and y), which say how wide a joint or
    /// a bed is on the plan: every step is spread over a few cells of it, and a crack too
    /// narrow for the grid fades out.
    #[allow(clippy::too_many_arguments)]
    fn fracture(
        &self,
        f: &Fracture,
        x: f32,
        y: f32,
        h: f32,
        beds: f32,
        axis: [f32; 2],
        slope: [f32; 2],
    ) -> f32 {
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
        let j = joints(x, y, h, s, seed);
        let band = BAND_CELLS * self.mpp;
        // Beds of uneven thickness, their levels wandering over a few joint spacings: which
        // bed this is and how far (m of height) it is to the bed joints below and above.
        let t = f.bed;
        let z = h / t + 0.6 * wob.fbm(x / (6.0 * s) + 3.3, y / (6.0 * s) - 1.9);
        let kb = z.floor() as i32;
        let cut = |k: i32| k as f32 + 0.6 * (r(k, 23, 0, 3) - 0.5);
        let kb = if z < cut(kb) {
            kb - 1
        } else if z >= cut(kb + 1) {
            kb + 1
        } else {
            kb
        };
        // The step from bed to bed is a ramp at least a few cells of the face wide: each bed
        // near enough shows by how far (m of height) it is from here.
        let fall = slope[0].hypot(slope[1]);
        let tb = 0.5 * (0.1 * t).max(band * fall);
        let mut near_beds = [(kb, 1.0f32); 7];
        let mut n_beds = 1;
        for k in 1..=3 {
            let lo = (z - cut(kb - k + 1)) * t;
            let hi = (cut(kb + k) - z) * t;
            for (bed, gap) in [(kb - k, lo), (kb + k, hi)] {
                let w = 1.0 - smoothstep(0.0, tb, gap);
                if w > 0.0 {
                    near_beds[n_beds] = (bed, w);
                    n_beds += 1;
                }
            }
        }
        // Each block its own set-back: most a little, some a lot, a few standing proud and a
        // few gone, leaving a recess. Whole beds are harder or softer: a soft bed is worn back
        // along the whole face into a band that holds a ledge above it.
        let block = |cell: i32, bed: i32| {
            let bed_hard = r(bed, 29, 0, 4);
            let soft = if bed_hard < 0.25 { 0.9 * f.depth } else { 0.0 };
            let q = r(cell, bed, 0, 5);
            if r(cell, bed, 0, 6) < 0.08 {
                -0.4 * f.depth
            } else if r(cell, bed, 0, 7) < 0.1 {
                1.8 * f.depth
            } else {
                f.depth * (0.15 + 0.85 * q * q) * (1.3 - 0.6 * bed_hard) + soft
            }
        };
        let shares = j.shares(0.12 * s, band, slope);
        let (mut back, mut total) = (0.0, 0.0);
        for &(bed, w) in &near_beds[..n_beds] {
            back += w * shares.blend(|cell| block(cell, bed));
            total += w;
        }
        back /= total;
        if beds < 1.0 {
            // A whole column of rock between the joints: one bed of middling hardness.
            const COLUMN: i32 = 0x2b3c_4d5e;
            let column = shares.blend(|cell| {
                let q = r(cell, COLUMN, 0, 5);
                if r(cell, COLUMN, 0, 6) < 0.08 {
                    -0.4 * f.depth
                } else if r(cell, COLUMN, 0, 7) < 0.1 {
                    1.8 * f.depth
                } else {
                    f.depth * (0.15 + 0.85 * q * q)
                }
            });
            back = column + beds.max(0.0) * (back - column);
        }
        // Open joints: the joints running down the face open most often, those along the beds
        // now and then. Each crack has its own width, a few percent of the spacing, and is a
        // slot with a rounded floor, deepest on the joint; one too narrow for the grid fades.
        let me = j.key();
        let mut crack = 0.0f32;
        for i in 0..27 {
            if i == j.near {
                continue;
            }
            let other = j.cells[i].0 as i32;
            let (lo, hi) = (me.min(other), me.max(other));
            let width = s * (0.025 + 0.05 * r(lo, hi, 37, 9));
            let (n, e) = j.joint(i);
            if e >= 0.5 * width {
                continue;
            }
            let down = (n[0] * -axis[1] + n[1] * axis[0]).abs();
            let along = n[2].abs();
            if r(lo, hi, 31, 8) >= 0.5 * down.powi(3) + 0.2 * along.powi(3) {
                continue;
            }
            let shown = smoothstep(2.0, 3.5, width / (Joints::plan_rate(n, slope) * self.mpp));
            let floor = 0.5 * (1.0 + (std::f32::consts::PI * e / (0.5 * width)).cos());
            crack = crack.max(shown * floor * (1.5 * f.depth).min(3.0 * width));
        }
        back + crack
    }

    /// Face layout (see the `face_angle` setting): the gullies, buttresses and crags of a face at
    /// world (x, y), `h` m high, with the fall line along `axis` and the ground sloping by
    /// `slope` (m a metre, x and y), drawn from solid patterns of (x, y, h) so they are the same
    /// size up a wall as along it and on gentle ground. How far the rock stands out from the
    /// face, square to it (m; gullies negative), and the gully strength (0..1). The chutes are
    /// stretched down the fall line by squeezing the plan along the fixed axes either side of
    /// it ([`crate::direction`]) and the height along with it, the plan bent first.
    fn face_relief(&self, x: f32, y: f32, h: f32, axis: [f32; 2], slope: [f32; 2]) -> (f32, f32) {
        use crate::direction::{bin_axis, squeeze, weights};
        let s = self.size;
        let seed = self.seed.wrapping_mul(0x9e37_79b1);
        let (bu, bv) = self.bend(x / s, y / s);
        let (bx, by) = (bu * s, bv * s);
        let (_, k0, w0, k1, w1) = weights([axis[0], axis[1], 1.0]);
        let (mut n, mut rib, mut sq) = (0.0, 0.0, 0.0);
        let hz = h / (STRETCH * s);
        let line = self.octaves.min(2);
        for (k, w) in [(k0, w0), (k1, w1)] {
            if w > 0.0 {
                let (c, sn) = bin_axis(k);
                let (qx, qy) = squeeze(bx, by, c, sn, 1.0 / STRETCH);
                let (u, v) = (qx / s, qy / s);
                n += w * fbm3(line, u, v, hz, seed.wrapping_add(11));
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
        let chute = self.gully_at((n / norm).clamp(-1.0, 1.0));
        let rib = (rib / norm).clamp(-1.0, 1.0);
        // On a face, a metre of the pattern up it is a fraction of a metre of the plan.
        let fall = slope[0].hypot(slope[1]);
        let squash = (1.0 + fall * fall).sqrt();
        let k = 1.7 / s;
        let rough = self.fbm3_band(x * k, y * k, h * k, 1.0 / k, squash, 29);
        let blocks = if self.blocks > 0.0 {
            self.joint_blocks(x, y, h, slope)
        } else {
            0.0
        };
        (
            self.gully * (0.45 * rib - chute + 0.3 * rough) + blocks,
            chute,
        )
    }

    /// Blocky crags along the joint network at world (x, y, z) (z the height and `slope` the
    /// ground's slope for face layout, both 0 on the plan): each block stands a little proud of
    /// or back from its neighbours, the step between them a ramp a few cells wide. The taller
    /// the steps, the wider the ramps on the grid (√(3 × relief in metres) cells at least), so
    /// the foot and the lip of a step are rounded over several cells rather than creased into
    /// a line one cell wide.
    fn joint_blocks(&self, x: f32, y: f32, z: f32, slope: [f32; 2]) -> f32 {
        let c = 0.6 * self.size;
        let seed = self.seed ^ 0x51ed_270b;
        let j = joints(x, y, z, c, seed);
        let band = self.mpp * BAND_CELLS.max((3.0 * self.blocks).sqrt());
        let shares = j.shares(0.16 * c, band, slope);
        shares.blend(|k| hash2(k, 0, seed) - 0.5) * self.blocks
    }

    /// Blocky crags laid out on the plan.
    fn blocks(&self, x: f32, y: f32) -> f32 {
        if self.blocks <= 0.0 {
            return 0.0;
        }
        self.joint_blocks(x, y, 0.0, [0.0, 0.0])
    }
}

node!(
    Crags,
    NodeSchema::new(
        "crags",
        "Crags",
        "Modify",
        "Carves rock detail into steep ground: gullies running down the face, buttresses and ledges between them, blocky crags, cracks, and talus cones piled at the foot of the walls."
    )
    .synonyms(&[
        "rock detail",
        "cliff detail",
        "rock face",
        "gullies",
        "chutes",
        "cracks",
        "joints",
        "fractured rock",
        "fissures",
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
            "Ground steeper than this counts as rock: the rock mask covers it and it sheds talus. Flatter ground (plateaus, valley floors, channels) is left alone; the rock is carved from Rock from up.",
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
        "How far blocks of rock are set back into the face. Over 0 the face breaks along a network of cracks that bend and run every way, most down the face, and into beds of uneven thickness: each block stands out or sits back on its own, so ledges step and break off, some blocks are gone and some cracks gape. 0 = none.",
        Unit::Metres,
        0.0,
        200.0,
        0.0
    ))
    .param(ParamSchema::float(
        "joint_spacing",
        "Crack spacing",
        "With Fracture: the usual distance between neighbouring cracks; open cracks are a few percent of this wide, and those too narrow for the map fade out.",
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
    .param(ParamSchema::float(
        "rock_slope",
        "Rock from",
        "Only ground at least this steep, judged over a few metres, is broken into rock; it is in full 16° steeper, and gentler slopes keep their smooth ground.",
        Unit::Degrees,
        5.0,
        80.0,
        40.0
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

        // Rock: the ground's own steepness, judged over a few metres, past `rock_slope`. The
        // detail is drawn only there, weighted by the zone; gentler ground keeps its shape.
        let local = gaussian_blur(&land, (ROCK_BLUR_M / mpp).max(1.0));
        let slope_at = |x: u32, y: u32| {
            let (xi, yi) = (x as i64, y as i64);
            [
                (local.get_clamped(xi + 1, yi) - local.get_clamped(xi - 1, yi)) / (2.0 * mpp),
                (local.get_clamped(xi, yi + 1) - local.get_clamped(xi, yi - 1)) / (2.0 * mpp),
            ]
        };
        let rock_from = p_f32(p, "rock_slope");
        let weight: Vec<f32> = (0..n)
            .into_par_iter()
            .map(|i| {
                let z = zone.data[i];
                if z <= 0.0 {
                    return 0.0;
                }
                let [sx, sy] = slope_at((i % w as usize) as u32, (i / w as usize) as u32);
                let deg = sx.hypot(sy).atan().to_degrees();
                z * smoothstep(rock_from, rock_from + ROCK_FADE_DEG, deg)
            })
            .collect();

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

        // The plan's gullies, buttresses and crags, cut into or raised on the ground (with face
        // layout, only where it is not): the ground the faces are then set back into.
        let planned: Vec<(f32, f32)> = (0..n)
            .into_par_iter()
            .map(|i| {
                let here = land.data[i];
                let z = weight[i];
                let plan = face_w.as_ref().map_or(1.0, |f| 1.0 - f[i]);
                if z <= 0.0 || plan <= 0.0 {
                    return (here, 0.0);
                }
                let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                let wp = e.world_at(x, y, w, h);
                let (gx, gy) = grad(x, y);
                let (chute, g) = cfg.chutes(wp[0], wp[1], tir_core::axis(gx, gy));
                (
                    here + z * plan * (chute + cfg.blocks(wp[0], wp[1])),
                    z * plan * g,
                )
            })
            .collect();
        let (planned, mut gully): (Vec<f32>, Vec<f32>) = planned.into_iter().unzip();
        let planned = Field::from_data(w, h, e, planned).expect("same size");
        ctx.cancel.check()?;

        // Fractured rock: the face moved back into the wall by each block's set-back, by reading
        // the wall that far up the fall line. The steps between blocks are ramps a few cells
        // wide (see [`Cfg::fracture`]), softened over about a cell more. With face layout the
        // faces' gullies, buttresses and crags move the face the same way, out or back square to
        // it, and their gully strength comes along for the talus.
        let mut base = planned.data.clone();
        if frac.is_some() || face_w.is_some() {
            // The set-back of each cell (m, weighted by how far into the rock it is) and the
            // gully strength.
            let backs: Vec<(f32, f32)> = (0..n)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                    let z = weight[i];
                    if z <= 0.0 {
                        return (0.0, 0.0);
                    }
                    let wp = e.world_at(x, y, w, h);
                    let (gx, gy) = grad(x, y);
                    if gx.hypot(gy) <= 1e-6 {
                        return (0.0, 0.0);
                    }
                    let here = land.data[i];
                    let axis = tir_core::axis(gx, gy);
                    let slope = slope_at(x, y);
                    // A bed spanning fewer cells than this is not drawn, as ledges are not.
                    let g = steepest(x, y, gx, gy);
                    let beds = |f: &Fracture| smoothstep(1.5, 3.0, f.bed / (g.max(1e-3) * mpp));
                    let mut back = frac
                        .as_ref()
                        .map_or(0.0, |f| cfg.fracture(f, wp[0], wp[1], here, beds(f), axis, slope));
                    let mut gully = 0.0;
                    if let Some(face_w) = &face_w {
                        let wf = face_w[i];
                        if wf > 0.0 {
                            let (out, chute) = cfg.face_relief(wp[0], wp[1], here, axis, slope);
                            // Standing `out` m out from the face is that far over its sine
                            // across it.
                            let sin = (g / (1.0 + g * g).sqrt()).max(0.3);
                            back -= wf * out / sin;
                            gully = wf * chute;
                        }
                    }
                    (z * back, z * gully)
                })
                .collect();
            let (mut back, face_gully): (Vec<f32>, Vec<f32>) = backs.into_iter().unzip();
            ctx.cancel.check()?;
            // A heightfield cannot hold an overhang: where the set-back grows up the fall line
            // faster than the face rises, reading the wall that far back would fold the face
            // over into a trough. The set-back grows no faster than `TREAD`, so the top of a
            // block set back less than the one above it is a tread falling gently outwards.
            let uphill: Vec<[f32; 2]> = (0..n)
                .into_par_iter()
                .map(|i| {
                    let (gx, gy) = grad((i % w as usize) as u32, (i / w as usize) as u32);
                    let gl = gx.hypot(gy);
                    if gl <= 1e-6 { [0.0, 0.0] } else { [gx / gl, gy / gl] }
                })
                .collect();
            limit_rise(&mut back, &uphill, w as usize, TREAD * mpp);
            let moved: Vec<f32> = (0..n)
                .into_par_iter()
                .map(|i| {
                    let b = back[i];
                    if b == 0.0 {
                        return 0.0;
                    }
                    let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                    let wp = e.world_at(x, y, w, h);
                    let u = uphill[i];
                    planned.sample_world(wp[0] - b * u[0], wp[1] - b * u[1]) - planned.data[i]
                })
                .collect();
            let moved = gaussian_blur(&Field::from_data(w, h, e, moved).expect("same size"), 0.75);
            for i in 0..n {
                base[i] += moved.data[i];
                gully[i] += face_gully[i];
            }
        }
        ctx.cancel.check()?;

        // Ledges, drawn only where a step spans enough cells of the ground as it is here, which
        // on a sheer face is far steeper than the smoothed wall. They step the face as the rest
        // of the detail left it, so a tread never tilts back into it.
        let carved: Vec<f32> = (0..n)
            .into_par_iter()
            .map(|i| {
                let z = weight[i];
                if z <= 0.0 || cfg.ledge <= 0.0 {
                    return base[i];
                }
                let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
                let wp = e.world_at(x, y, w, h);
                let (gx, gy) = grad(x, y);
                let g = steepest(x, y, gx, gy);
                base[i] + z * cfg.ledges(wp[0], wp[1], base[i], g)
            })
            .collect();
        ctx.cancel.check()?;
        let rock = Field::from_data(w, h, e, carved).expect("same size");
        let gullies = Field::from_data(w, h, e, gully).expect("same size");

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

/// Lowers the set-backs `back` (m, on a grid `w` cells wide) until none grows by more than
/// `rise` m a cell going up the fall line (`uphill`, a unit vector per cell, zero on the flat):
/// the least set-back over the cells downhill of each plus `rise` a cell of the way from them.
/// Two sweeps with the knight's moves, as in [`cap_faces`].
fn limit_rise(back: &mut [f32], uphill: &[[f32; 2]], w: usize, rise: f32) {
    let n = back.len();
    let hs = n / w;
    let sq5 = 5f32.sqrt();
    let steps = [
        (-1i64, 0i64, 1.0f32),
        (-1, -1, std::f32::consts::SQRT_2),
        (0, -1, 1.0),
        (1, -1, std::f32::consts::SQRT_2),
        (-2, -1, sq5),
        (-1, -2, sq5),
        (1, -2, sq5),
        (2, -1, sq5),
    ];
    for pass in 0..2 {
        for k in 0..n {
            let i = if pass == 0 { k } else { n - 1 - k };
            let u = uphill[i];
            if u == [0.0, 0.0] {
                continue;
            }
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            for &(dx, dy, len) in &steps {
                let (dx, dy) = if pass == 0 { (dx, dy) } else { (-dx, -dy) };
                // Only cells downhill of this one: the way from them to here runs uphill.
                if -(dx as f32 * u[0] + dy as f32 * u[1]) < 0.3 * len {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < hs {
                    let c = back[ny as usize * w + nx as usize] + len * rise;
                    if c < back[i] {
                        back[i] = c;
                    }
                }
            }
        }
    }
}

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
    /// changes only from block to block of the joints, and in full also from bed to bed.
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
        // A plan column (fixed x, y) up 600 m of height: with the joints drawn in the height
        // too, it crosses blocks above one another; columns of rock between joints are the
        // same all the way up only within one block, so compare the column fade by bed alone.
        let f = Fracture::new(20.0, 60.0, 30.0);
        let (axis, slope) = ([0.0, 1.0], [0.0, 0.0]);
        let column = |beds: f32| -> Vec<f32> {
            (0..60)
                .map(|k| {
                    cfg.fracture(
                        &f,
                        333.0,
                        1000.0,
                        200.0 + 10.0 * k as f32,
                        beds,
                        axis,
                        slope,
                    )
                })
                .collect()
        };
        let (none, full) = (column(0.0), column(1.0));
        // Without beds the set-back changes only where the column crosses a joint; with them
        // it also changes from bed to bed, so it changes far more often up the column.
        let changes = |v: &[f32]| v.windows(2).filter(|w| (w[0] - w[1]).abs() > 0.5).count();
        assert!(
            changes(&full) >= changes(&none) + 5,
            "{} bed changes with beds, {} without, up 600 m of 30 m beds",
            changes(&full),
            changes(&none)
        );
        // Half way, half way between.
        let half = column(0.5);
        for ((h, a), b) in half.iter().zip(&none).zip(&full) {
            assert!((h - 0.5 * (a + b)).abs() < 1e-3);
        }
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

    /// Mid-face rows of [`wall`] (the face spans rows 175..297).
    const FACE_ROWS: std::ops::Range<u32> = 190..285;

    /// Share of cells in `rows` lower than both neighbours along one of the four axes by over
    /// 1 m: grooves, of any width. With `narrow`, only those whose walls are one cell: the
    /// neighbours either side are not themselves below the cells beyond them, so the groove
    /// is a one-cell notch rather than the floor of a wider slot.
    fn grooves(f: &Field, rows: std::ops::Range<u32>, narrow: bool) -> f64 {
        let (mut hit, mut k) = (0usize, 0usize);
        for y in rows {
            for x in 2..f.w - 2 {
                let z = |dx: i32, dy: i32| f.get((x as i32 + dx) as u32, (y as i32 + dy) as u32);
                let c = z(0, 0);
                let found = [(1, 0), (0, 1), (1, 1), (1, -1)].iter().any(|&(dx, dy)| {
                    let (a, b) = (z(-dx, -dy), z(dx, dy));
                    if a.min(b) - c <= 1.0 {
                        return false;
                    }
                    !narrow || !(a < z(-2 * dx, -2 * dy) - 1.0 && b < z(2 * dx, 2 * dy) - 1.0)
                });
                hit += found as usize;
                k += 1;
            }
        }
        hit as f64 / k as f64
    }

    /// No one-cell grooves. Next to no cell of the face lies in a groove of any width (the
    /// plain wall has none) with the default gullies and crags, or with fracture alone, its
    /// cracks narrower than the 4 m cells (which fade out) or up to 30 m wide (U-shaped slots
    /// whose rounded floors are wider than a cell). With everything on, ledges and fracture
    /// included, the feet of their steps are creases this measure counts too, but next to none
    /// is a one-cell notch.
    #[test]
    fn nothing_is_cut_one_cell_wide() {
        let land = wall();
        assert_eq!(grooves(&land, FACE_ROWS, false), 0.0);
        let off = [
            ("depth", 0.0),
            ("ledge", 0.0),
            ("blocks", 0.0),
            ("talus", 0.0),
        ];
        let fracture = |spacing: f32| [("fracture", 20.0), ("joint_spacing", spacing)];
        // (what, settings, most grooves of any width, most one-cell notches), as shares.
        type Case<'a> = (&'a str, Vec<(&'a str, f32)>, f64, f64);
        for layout in [90.0, 50.0] {
            let mut cases: Vec<Case> = vec![
                ("gullies and crags", vec![("ledge", 0.0)], 0.002, 0.0005),
                ("everything", vec![], 0.005, 0.0005),
                (
                    "everything, wide cracks",
                    fracture(400.0).to_vec(),
                    0.01,
                    0.002,
                ),
            ];
            for spacing in [60.0, 400.0] {
                let mut set = off.to_vec();
                set.extend(fracture(spacing));
                cases.push(("fracture alone", set, 0.002, 0.0005));
            }
            for (name, mut set, any_max, one_max) in cases {
                set.push(("face_angle", layout));
                let (out, _, _) = cook(&land, &set);
                let (any, one) = (
                    grooves(&out, FACE_ROWS, false),
                    grooves(&out, FACE_ROWS, true),
                );
                assert!(
                    any < any_max && one < one_max,
                    "layout {layout}, {name} {set:?}: {:.3} % grooves, {:.3} % one-cell",
                    100.0 * any,
                    100.0 * one
                );
            }
        }
    }

    /// The cracks and block edges of fractured rock run every way: the directions the relief
    /// changes fastest in, over the face, are spread over the half turn rather than held on
    /// a few fixed axes, in both layouts.
    #[test]
    fn cracks_run_every_way_not_along_fixed_axes() {
        let land = wall();
        let base = [
            ("ledge", 0.0),
            ("blocks", 0.0),
            ("talus", 0.0),
            ("depth", 0.0),
        ];
        let (plain, _, _) = cook(&land, &base);
        for layout in [90.0, 50.0] {
            let mut set = base.to_vec();
            set.extend([
                ("face_angle", layout),
                ("fracture", 20.0),
                ("joint_spacing", 80.0),
                ("bed", 200.0),
            ]);
            let (broken, _, _) = cook(&land, &set);
            let d = |x: u32, y: u32| broken.get(x, y) - plain.get(x, y);
            const BINS: usize = 12;
            let mut hist = [0.0f64; BINS];
            for y in FACE_ROWS {
                for x in 1..499u32 {
                    let (gx, gy) = (d(x + 1, y) - d(x - 1, y), d(x, y + 1) - d(x, y - 1));
                    let m = gx.hypot(gy);
                    if m > 2.0 {
                        let mut a = gy.atan2(gx);
                        if a < 0.0 {
                            a += std::f32::consts::PI;
                        }
                        let k = ((a / std::f32::consts::PI * BINS as f32) as usize).min(BINS - 1);
                        hist[k] += m as f64;
                    }
                }
            }
            let total: f64 = hist.iter().sum();
            let share: Vec<f64> = hist.iter().map(|h| h / total).collect();
            let top = share.iter().cloned().fold(0.0, f64::max);
            let used = share.iter().filter(|&&s| s > 0.03).count();
            assert!(total > 0.0);
            assert!(top < 0.3 && used >= 8, "layout {layout}: {share:.3?}");
        }
    }

    /// Only steep rock is touched: walls of 20° and 30° (and the ground about them) are left
    /// exactly as they were though the zone takes them in, while a 60° wall is broken.
    #[test]
    fn gentle_slopes_are_left_alone() {
        let set = [
            ("min_slope", 5.0),
            ("talus", 0.0),
            ("fracture", 20.0),
            ("face_angle", 50.0),
        ];
        for deg in [20.0, 30.0] {
            let land = steep_wall(deg);
            let (out, rock, _) = cook(&land, &set);
            assert!(rock.get(250, 200) > 0.99, "{deg}°: the zone takes it in");
            assert_eq!(out.data, land.data, "{deg}° changed");
        }
        let land = steep_wall(60.0);
        let (out, _, _) = cook(&land, &set);
        let moved = out
            .data
            .iter()
            .zip(&land.data)
            .filter(|(a, b)| (*a - *b).abs() > 2.0)
            .count();
        assert!(moved > 5000, "60°: only {moved} cells moved");
    }

    /// The same graph cooks to the same bytes, and a preview at half the resolution shows the
    /// same rock in the same places: its relief matches the full one's averaged to its cells.
    #[test]
    fn deterministic_and_the_same_at_preview_resolution() {
        let set = [
            ("fracture", 20.0),
            ("joint_spacing", 120.0),
            ("bed", 40.0),
            ("talus", 0.0),
        ];
        let fine_land = wall();
        let (a, _, _) = cook(&fine_land, &set);
        let (b, _, _) = cook(&fine_land, &set);
        assert!(
            a.data
                .iter()
                .zip(&b.data)
                .all(|(p, q)| p.to_bits() == q.to_bits())
        );
        let coarse_land = Field::from_fn(250, 250, fine_land.extent, |_, y| {
            let wy = (y as f32 + 0.5) * 8.0;
            (200.0 + (wy - 700.0) * 55f32.to_radians().tan()).clamp(200.0, 900.0)
        });
        let (c, _, _) = cook(&coarse_land, &set);
        let (mut xs, mut ys) = (vec![], vec![]);
        for y in 100..140u32 {
            for x in 5..245u32 {
                let fine = (0..4)
                    .map(|k| {
                        let (fx, fy) = (2 * x + k % 2, 2 * y + k / 2);
                        (a.get(fx, fy) - fine_land.get(fx, fy)) as f64
                    })
                    .sum::<f64>()
                    / 4.0;
                xs.push(fine);
                ys.push((c.get(x, y) - coarse_land.get(x, y)) as f64);
            }
        }
        let m = xs.len() as f64;
        let (mx, my) = (xs.iter().sum::<f64>() / m, ys.iter().sum::<f64>() / m);
        let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
        for (p, q) in xs.iter().zip(&ys) {
            sab += (p - mx) * (q - my);
            saa += (p - mx) * (p - mx);
            sbb += (q - my) * (q - my);
        }
        let r = sab / (saa * sbb).sqrt();
        assert!(r > 0.7, "preview and build relief correlate {r:.3}");
    }
}
