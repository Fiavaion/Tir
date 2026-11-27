//! Thaw Lakes: the lakes of a permafrost plain (thermokarst). Where ground ice melts, the
//! ground above it slumps into a basin and water ponds in it; the basins grow sideways as their
//! banks thaw and slump, merge, and many later drain when a stream or a neighbour taps them,
//! leaving a dry, flat basin floor.
//!
//! The basins sit on a world-anchored jittered grid at several sizes, halving from the largest
//! lakes to the smallest ponds, with more basins the smaller they are (a heavy-tailed size
//! spread, as on the Alaskan and Siberian coastal plains). Each is an ellipse, its long axis
//! near a shared direction (oriented thaw lakes: the wind sets up currents that thaw the ends
//! of a lake fastest), with a scalloped shore, a short steep bank and a flat floor. Overlapping
//! basins merge into one. Every random choice is a hash of the grid cell and the node's seed,
//! so a tile of the map cooks to the same values as the whole map.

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
    r.register(ThawLakes);
}

/// A random value in [0, 1) for grid cell (`ix`, `iy`) of size class `level`, one stream per
/// `salt`.
#[inline]
fn rnd(ix: i32, iy: i32, level: u32, seed: u32, salt: u32) -> f32 {
    hash2(
        ix,
        iy,
        seed ^ level.wrapping_mul(0x85eb_ca6b) ^ salt.wrapping_mul(0x9e37_79b9),
    )
}

/// Grid spacing of a size class, as a multiple of its lakes' length.
const SPACING: f32 = 1.3;
/// How far a shore wanders from the ellipse, as a share of the radius (scallops and bays).
const SCALLOP: f32 = 0.16;
/// How far the whole outline is pushed about, as a share of the half-width.
const WARP: f32 = 0.6;
/// A drained basin's floor lies this share of the basin depth below the plain.
const DRAINED_DEPTH: f32 = 0.15;
/// Each size class down covers this share of the ground the class above it covers.
const SMALLER_SHARE: f32 = 0.8;
/// Most basins the node places; spacing far too small for the map would take minutes.
const MAX_BASINS: f64 = 4.0e6;

struct LakeCfg {
    largest: f32,
    smallest: f32,
    cover: f32,
    depth: f32,
    bank: f32,
    elongation: f32,
    /// Unit vector along the shared long axis.
    axis: [f32; 2],
    drained: f32,
    /// Width (metres) of the shallow shelf inside the shore; 0 for a plain steep bank.
    shelf: f32,
    /// How far (metres) the shelf lies below the plain.
    shelf_depth: f32,
    /// How strongly lakes crowd into swarms and leave stretches of plain bare (0..1).
    clustering: f32,
    seed: u32,
}

/// One basin: centre, half-length and half-width (metres), unit long axis, whether it holds
/// water, and its own noise stream.
#[derive(Clone, Copy, Debug)]
struct Basin {
    c: [f32; 2],
    a: f32,
    b: f32,
    axis: [f32; 2],
    wet: bool,
    seed: u32,
}

impl Basin {
    /// Furthest any part of the basin (bank included) reaches from its centre.
    fn reach(&self, bank: f32) -> f32 {
        self.a * (1.0 + 2.0 * SCALLOP) + WARP * self.b + bank
    }

    /// Metres inside the shore at (x, y): positive inside the basin, negative outside.
    fn inside(&self, x: f32, y: f32) -> f32 {
        // The outline is bent as a whole (a kidney, a bulge on one side) by pushing the point
        // around with noise about the basin's length across.
        let l = self.a * 0.9;
        let (x, y) = (
            x + WARP * self.b * gradient(x / l, y / l, self.seed ^ 0xa1),
            y + WARP * self.b * gradient(x / l, y / l, self.seed ^ 0xa2),
        );
        let (dx, dy) = (x - self.c[0], y - self.c[1]);
        let u = dx * self.axis[0] + dy * self.axis[1];
        let v = -dx * self.axis[1] + dy * self.axis[0];
        let q = ((u / self.a).powi(2) + (v / self.b).powi(2)).sqrt();
        // A scalloped shore: bays a third of the width across and smaller notches.
        let l = self.b * 0.7;
        let wob = SCALLOP
            * (0.7 * gradient(x / l, y / l, self.seed)
                + 0.3 * gradient(x / (l * 0.3), y / (l * 0.3), self.seed ^ 0x51));
        (1.0 + wob - q) * self.b
    }
}

impl LakeCfg {
    /// Lake lengths from the largest down to the smallest, halving.
    fn levels(&self) -> Vec<f32> {
        let mut out = vec![self.largest];
        while out.len() < 12 && *out.last().unwrap() * 0.5 >= self.smallest * 0.99 {
            out.push(out.last().unwrap() * 0.5);
        }
        out
    }

    /// The basin in grid cell (ix, iy) of size class `level` (lakes about `len` long), or
    /// `None` where the cell has none.
    fn basin(&self, ix: i32, iy: i32, level: u32, len: f32, keep: f32) -> Option<Basin> {
        let r = |salt| rnd(ix, iy, level, self.seed, salt);
        let g = len * SPACING;
        let c = [(ix as f32 + r(1)) * g, (iy as f32 + r(2)) * g];
        // Lakes gather in some stretches of the plain and are scarce in others, and ponds
        // more so: they crowd into swarms a few dozen ponds across.
        let field = |scale: f32, salt: u32| {
            Fractal {
                octaves: 2,
                lacunarity: 2.0,
                gain: 0.5,
                seed: self.seed ^ salt,
            }
            .fbm(c[0] / scale, c[1] / scale)
        };
        let broad = field(self.largest * 2.0, 0x0c1a_5e7e);
        let small = (len / self.largest).log2().abs().min(4.0) / 4.0;
        let swarm = field(len * 10.0, 0x5a4e) * small;
        let gather = smoothstep(-0.3, 0.3, broad + swarm);
        let contrast = 0.4 + 0.55 * small;
        let contrast = contrast + self.clustering * (0.97 - contrast);
        let k = keep * ((1.0 - contrast) + 2.0 * contrast * gather);
        if r(3) >= k {
            return None;
        }
        let a = 0.5 * len * (0.65 + 0.35 * r(4));
        let b = a * (1.0 - self.elongation * (0.35 + 0.35 * r(5)));
        // Long axes near the shared direction, each a little off it.
        let turn = (r(6) - 0.5) * (0.6 + 2.0 * (1.0 - self.elongation));
        let (s, co) = turn.sin_cos();
        let axis = [
            self.axis[0] * co - self.axis[1] * s,
            self.axis[0] * s + self.axis[1] * co,
        ];
        Some(Basin {
            c,
            a,
            b,
            axis,
            wet: r(7) >= self.drained,
            seed: hash2(ix, iy, self.seed ^ level ^ 0x1a4e).to_bits(),
        })
    }

    /// Share of grid cells that hold a basin in a size class, so the class covers its share of
    /// the lake cover.
    fn keep(&self, len: f32, share: f32) -> f32 {
        let a = 0.5 * len * 0.825;
        let b = a * (1.0 - self.elongation * 0.525);
        let area = std::f32::consts::PI * a * b;
        let g = len * SPACING;
        (share * g * g / area).clamp(0.0, 1.0)
    }

    /// Every basin that may reach the extent, in a fixed order.
    fn basins(&self, ctx: &CookCtx) -> Result<Vec<Basin>, CookError> {
        let e = ctx.extent;
        let levels = self.levels();
        let weights: Vec<f32> = (0..levels.len())
            .map(|k| SMALLER_SHARE.powi(k as i32))
            .collect();
        let total: f32 = weights.iter().sum();
        let cells: f64 = levels
            .iter()
            .map(|&l| {
                let g = (l * SPACING) as f64;
                ((e.size_m[0] as f64 + 2.0 * g) / g + 2.0)
                    * ((e.size_m[1] as f64 + 2.0 * g) / g + 2.0)
            })
            .sum();
        if cells > MAX_BASINS {
            return Err(CookError::Node(format!(
                "Smallest ponds of {} m are too small for a {} m map; try {} m or more.",
                self.smallest,
                e.size_m[0].max(e.size_m[1]),
                (self.smallest as f64 * (cells / MAX_BASINS).sqrt()).ceil()
            )));
        }
        let mut out = Vec::new();
        for (k, &len) in levels.iter().enumerate() {
            let keep = self.keep(len, self.cover * weights[k] / total);
            let g = len * SPACING;
            let reach = g;
            let cell = |v: f32| (v / g).floor() as i32;
            for iy in cell(e.origin_m[1] - reach)..=cell(e.origin_m[1] + e.size_m[1] + reach) {
                for ix in cell(e.origin_m[0] - reach)..=cell(e.origin_m[0] + e.size_m[0] + reach) {
                    if let Some(b) = self.basin(ix, iy, k as u32, len, keep) {
                        out.push(b);
                    }
                }
            }
        }
        Ok(out)
    }
}

/// How far below the plain the ground at metres `s` inside a basin's shore lies: the bank
/// drops over `bank` metres centred on the shore line, then a flat floor that deepens a
/// little towards the middle.
fn carve(s: f32, depth: f32, bank: f32, half_width: f32, shelf: f32, shelf_depth: f32) -> f32 {
    if shelf > 0.0 {
        // A short edge down to a shallow shelf, then the bank down to the floor.
        let edge = bank.min(4.0);
        let top = shelf_depth.min(depth);
        let rim = smoothstep(-0.5 * edge, 0.5 * edge, s);
        let drop = smoothstep(shelf, shelf + bank, s);
        let floor = depth * (0.85 + 0.15 * smoothstep(0.0, 0.6 * half_width, s));
        return top * rim + drop * (floor - top);
    }
    let drop = smoothstep(-0.5 * bank, 0.5 * bank, s);
    drop * depth * (0.85 + 0.15 * smoothstep(0.0, 0.6 * half_width, s))
}

/// The basins' depth below the plain at every cell, and whether the deepest basin there holds
/// water (1) or has drained (0).
fn lake_fields(ctx: &CookCtx, cfg: &LakeCfg) -> Result<(Field, Field, Field), CookError> {
    let (w, h, e) = (ctx.w, ctx.h, ctx.extent);
    let basins = cfg.basins(ctx)?;
    let mpx = e.size_m[0] / w as f32;
    let mut cut = Field::new(w, h, e);
    let mut lakes = Field::new(w, h, e);
    let mut drained = Field::new(w, h, e);
    cut.data
        .par_chunks_mut(w as usize)
        .zip(lakes.data.par_chunks_mut(w as usize))
        .zip(drained.data.par_chunks_mut(w as usize))
        .enumerate()
        .for_each(|(y, ((row, lrow), drow))| {
            if ctx.cancel.is_cancelled() {
                return;
            }
            let wy = e.world_at(0, y as u32, w, h)[1];
            for b in &basins {
                let reach = b.reach(cfg.bank);
                if (b.c[1] - wy).abs() >= reach {
                    continue;
                }
                let lo = ((b.c[0] - reach - e.origin_m[0]) / mpx - 0.5)
                    .floor()
                    .max(0.0);
                let hi = ((b.c[0] + reach - e.origin_m[0]) / mpx + 0.5)
                    .ceil()
                    .min(w as f32 - 1.0);
                if hi < lo {
                    continue;
                }
                let depth = if b.wet {
                    cfg.depth
                } else {
                    cfg.depth * DRAINED_DEPTH
                };
                for x in lo as u32..=hi as u32 {
                    let wx = e.world_at(x, y as u32, w, h)[0];
                    let s = b.inside(wx, wy);
                    if s <= -0.5 * cfg.bank {
                        continue;
                    }
                    let c = carve(s, depth, cfg.bank, b.b, cfg.shelf, cfg.shelf_depth);
                    let i = x as usize;
                    // The deepest basin wins, so merged basins share one floor and the order
                    // basins are visited in does not matter.
                    row[i] = row[i].max(c);
                    let floor = smoothstep(0.0, 0.5 * cfg.bank, s);
                    if b.wet {
                        lrow[i] = lrow[i].max(floor);
                    } else {
                        drow[i] = drow[i].max(floor);
                    }
                }
            }
            for (d, l) in drow.iter_mut().zip(lrow.iter()) {
                *d = (*d - *l).max(0.0);
            }
        });
    ctx.cancel.check()?;
    Ok((cut, lakes, drained))
}

/// The lakes' long-axis bearing, clockwise from north (−y, the top of the map). Projects saved
/// on 14 Nov 2026 kept it under `bearing`, measured from +y.
const BEARING: &str = "direction";
const OLD_BEARING: &str = "bearing";

fn migrate_thaw_lakes(old: &Params) -> Params {
    let mut p = old.clone();
    tir_core::migrate::move_bearing(&mut p, OLD_BEARING, BEARING, 180.0);
    p
}

fn migrate_thaw_lakes_slider(old: &str) -> Option<tir_core::SliderRename> {
    (old == OLD_BEARING).then_some(tir_core::migrate::bearing_slider(BEARING, 180.0))
}

node!(
    ThawLakes,
    NodeSchema::new(
        "thaw_lakes",
        "Thaw Lakes",
        "Modify",
        "Sinks the lakes of a frozen plain into the ground: hundreds of shallow basins from big lakes to small ponds, oval and lined up with the wind, with low steep banks and flat floors, some of them drained dry. Follow it with a Sea set to fill hollows just below the plain."
    )
    .synonyms(&[
        "thermokarst",
        "thaw lakes",
        "oriented lakes",
        "permafrost",
        "tundra",
        "ponds",
        "lakes",
        "drained basins",
        "alas",
        "lake plain"
    ])
    .input(PinSchema::new("ground", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("lakes", DataKind::Mask))
    .output(PinSchema::new("drained", DataKind::Mask))
    .migrate(migrate_thaw_lakes)
    .migrate_slider(migrate_thaw_lakes_slider)
    .param(
        ParamSchema::float(
            "largest",
            "Largest lakes",
            "Length of the biggest lakes.",
            Unit::Metres,
            20.0,
            10000.0,
            1200.0
        )
        .key()
        .log()
    )
    .param(
        ParamSchema::float(
            "smallest",
            "Smallest ponds",
            "Length of the smallest ponds; there are many more small ponds than big lakes.",
            Unit::Metres,
            5.0,
            5000.0,
            40.0
        )
        .log()
    )
    .param(
        ParamSchema::float(
            "cover",
            "Lake cover",
            "How much of the plain the basins take up.",
            Unit::Ratio,
            0.0,
            0.9,
            0.35
        )
        .key()
    )
    .param(ParamSchema::float(
        "depth",
        "Basin depth",
        "How far a lake's floor lies below the plain around it.",
        Unit::Metres,
        0.1,
        50.0,
        4.0
    ))
    .param(ParamSchema::float(
        "bank",
        "Bank width",
        "Width of the bank from the plain down to a basin's floor: narrow for steep, fresh banks.",
        Unit::Metres,
        0.5,
        500.0,
        10.0
    ))
    .param(
        ParamSchema::float(
            "elongation",
            "Elongation",
            "0 round basins; 1 long ovals all lined up with the Direction.",
            Unit::Ratio,
            0.0,
            1.0,
            0.45
        )
        .key()
    )
    .param(ParamSchema::float(
        BEARING,
        "Direction",
        "Compass bearing of the lakes' long axes, clockwise from north (the top of the map): 0 north–south, 45 north-east to south-west, 90 east–west.",
        Unit::Degrees,
        0.0,
        180.0,
        20.0
    ))
    .param(ParamSchema::float(
        "drained",
        "Drained basins",
        "Share of the basins that have drained, leaving a dry, flat floor a little below the plain.",
        Unit::Ratio,
        0.0,
        1.0,
        0.2
    ))
    .param(ParamSchema::float(
        "shelf",
        "Shelf width",
        "Width of the shallow shelf inside each shore, a pale, shallow rim before the bank drops to the deep floor. 0 for no shelf.",
        Unit::Metres,
        0.0,
        300.0,
        0.0
    ))
    .param(ParamSchema::float(
        "shelf_depth",
        "Shelf depth",
        "How far the shelf lies below the plain. Used while Shelf width is above 0.",
        Unit::Metres,
        0.05,
        10.0,
        0.8
    ))
    .param(ParamSchema::float(
        "clustering",
        "Clustering",
        "How strongly the lakes gather into swarms with bare plain between them; 0 keeps the usual gentle gathering.",
        Unit::Ratio,
        0.0,
        1.0,
        0.0
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Where the lakes lie and how big each one is.",
        1
    )),
    |ctx, inputs, p| {
        let (lo, hi) = (p_f32(p, "smallest"), p_f32(p, "largest"));
        // A bearing from north (−y) turning east (+x): [sin b, −cos b].
        let bearing = p_f32(p, BEARING).to_radians();
        let cfg = LakeCfg {
            largest: hi.max(lo).max(1.0),
            smallest: lo.min(hi).max(1.0),
            cover: p_f32(p, "cover").clamp(0.0, 0.9),
            depth: p_f32(p, "depth").max(0.0),
            bank: p_f32(p, "bank").max(0.1),
            elongation: p_f32(p, "elongation").clamp(0.0, 1.0),
            axis: [bearing.sin(), -bearing.cos()],
            drained: p_f32(p, "drained").clamp(0.0, 1.0),
            shelf: p_f32(p, "shelf").max(0.0),
            shelf_depth: p_f32(p, "shelf_depth").max(0.0),
            clustering: p_f32(p, "clustering").clamp(0.0, 1.0),
            seed: p_seed(p, "seed"),
        };
        let (cut, lakes, drained) = lake_fields(ctx, &cfg)?;
        let ground = fit(ctx, input_field(inputs, 0, "ground")?);
        let out = zip(&ground, &cut, |a, b| a - b);
        Ok(vec![height(out), mask(lakes), mask(drained)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent, ParamValue};

    fn cook(size: f32, res: u32, set: &[(&str, f32)]) -> Vec<Field> {
        cook_at(Extent::square(size), res, set)
    }

    fn ctx_for(cancel: &CancelToken, res: u32, extent: Extent) -> CookCtx<'_> {
        CookCtx {
            w: res,
            h: res,
            extent,
            cancel,
            backend: None,
            project_dir: None,
        }
    }

    fn cook_at(extent: Extent, res: u32, set: &[(&str, f32)]) -> Vec<Field> {
        let node = ThawLakes;
        let mut p = node.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), ParamValue::Float(*v));
        }
        let cancel = CancelToken::new();
        let flat = Field::new(res, res, extent);
        let ground = [Some(Value::Height(std::sync::Arc::new(flat)))];
        node.cook(&ctx_for(&cancel, res, extent), &ground, &p)
            .unwrap()
            .into_iter()
            .map(|v| match v {
                Value::Height(f) | Value::Mask(f) => (*f).clone(),
                _ => panic!("field expected"),
            })
            .collect()
    }

    #[test]
    fn basins_have_flat_floors_steep_low_banks_and_cover_about_the_share_asked() {
        let set = [
            ("cover", 0.35),
            ("depth", 4.0),
            ("bank", 12.0),
            ("drained", 0.0),
        ];
        let out = cook(4000.0, 512, &set);
        let (hgt, lakes) = (&out[0], &out[1]);
        let wet = lakes.data.iter().filter(|&&v| v > 0.5).count() as f32;
        let share = wet / lakes.data.len() as f32;
        // Overlaps and drained basins take some of the cover.
        assert!((0.12..0.4).contains(&share), "lake share {share}");
        // The plain is untouched and floors are about the depth asked, never deeper.
        let min = hgt.data.iter().cloned().fold(f32::INFINITY, f32::min);
        assert!((-4.01..-3.3).contains(&min), "deepest floor {min}");
        let plain = hgt.data.iter().filter(|&&v| v == 0.0).count() as f32;
        assert!(plain / hgt.data.len() as f32 > 0.4);
        // Banks are steep: little ground lies between the plain and the floor.
        let bank = hgt.data.iter().filter(|&&v| v < -0.4 && v > -3.0).count() as f32;
        assert!(
            bank < 0.2 * wet,
            "bank cells {bank} against {wet} lake cells"
        );
    }

    #[test]
    fn a_shelf_is_shallow_inside_the_shore_and_no_shelf_changes_nothing() {
        // No shelf: the bank drops straight to the floor.
        let plain = carve(6.0, 6.0, 10.0, 200.0, 0.0, 0.8);
        assert!(plain > 3.0, "{plain}");
        // A 60 m shelf 0.8 m deep: shallow 30 m in, the full depth beyond the bank.
        let on_shelf = carve(30.0, 6.0, 10.0, 200.0, 60.0, 0.8);
        assert!((on_shelf - 0.8).abs() < 1e-3, "{on_shelf}");
        let floor = carve(120.0, 6.0, 10.0, 200.0, 60.0, 0.8);
        assert!(floor > 5.0, "{floor}");
        assert_eq!(carve(-20.0, 6.0, 10.0, 200.0, 60.0, 0.8), 0.0);
    }

    #[test]
    fn there_are_many_more_ponds_than_big_lakes() {
        let cfg = LakeCfg {
            largest: 1200.0,
            smallest: 40.0,
            cover: 0.35,
            depth: 4.0,
            bank: 10.0,
            elongation: 0.45,
            axis: [0.0, -1.0],
            drained: 0.2,
            shelf: 0.0,
            shelf_depth: 0.8,
            clustering: 0.0,
            seed: 1,
        };
        let cancel = CancelToken::new();
        let basins = cfg
            .basins(&ctx_for(&cancel, 64, Extent::square(8000.0)))
            .unwrap();
        let big = basins.iter().filter(|b| b.a > 300.0).count();
        let small = basins.iter().filter(|b| b.a < 40.0).count();
        assert!(big >= 3 && small > 20 * big, "big {big}, small {small}");
        let drained = basins.iter().filter(|b| !b.wet).count() as f32;
        let share = drained / basins.len() as f32;
        assert!((0.15..0.25).contains(&share), "drained share {share}");
    }

    /// How often a lake cell has lake again `d` cells along (dx, dy), over the Lakes mask.
    fn runs_along(m: &Field, dx: i32, dy: i32) -> f32 {
        let mut same = 0usize;
        for y in 8..248i32 {
            for x in 8..248i32 {
                let a = m.get(x as u32, y as u32) > 0.5;
                let b = m.get((x + dx) as u32, (y + dy) as u32) > 0.5;
                same += usize::from(a && b);
            }
        }
        same as f32
    }

    fn lakes_at(bearing: f32) -> Field {
        let set = [("elongation", 1.0), (BEARING, bearing), ("drained", 0.0)];
        cook(4000.0, 256, &set).swap_remove(1)
    }

    #[test]
    fn lakes_line_up_with_the_direction() {
        // Long axes north–south: the lake mask runs on further along y than along x; turned
        // east–west, the other way round.
        let m = lakes_at(0.0);
        let (ns, ew) = (runs_along(&m, 0, 8), runs_along(&m, 8, 0));
        assert!(ns > 1.2 * ew, "north-south {ns}, east-west {ew}");
        let m = lakes_at(90.0);
        let (ns, ew) = (runs_along(&m, 0, 8), runs_along(&m, 8, 0));
        assert!(ew > 1.2 * ns, "north-south {ns}, east-west {ew}");
    }

    #[test]
    fn a_bearing_turns_clockwise_from_north_at_the_top_of_the_map() {
        // North is −y (row 0, the top of the map) and east +x: 45° runs north-east to
        // south-west, along (1, −1); 135° along (1, 1).
        let m = lakes_at(45.0);
        let (ne, nw) = (runs_along(&m, 6, -6), runs_along(&m, 6, 6));
        assert!(ne > 1.2 * nw, "north-east {ne}, north-west {nw}");
        let m = lakes_at(135.0);
        let (ne, nw) = (runs_along(&m, 6, -6), runs_along(&m, 6, 6));
        assert!(nw > 1.2 * ne, "north-east {ne}, north-west {nw}");
    }

    /// The node as it cooked before 14 Nov 2026, its Direction `b` a bearing from −y.
    fn cook_old_formula(old: &Params, b: f32) -> Vec<Field> {
        let p = ThawLakes.schema().normalise_params(old);
        let b = b.to_radians();
        let cfg = LakeCfg {
            largest: p_f32(&p, "largest").max(p_f32(&p, "smallest")).max(1.0),
            smallest: p_f32(&p, "smallest").min(p_f32(&p, "largest")).max(1.0),
            cover: p_f32(&p, "cover").clamp(0.0, 0.9),
            depth: p_f32(&p, "depth").max(0.0),
            bank: p_f32(&p, "bank").max(0.1),
            elongation: p_f32(&p, "elongation").clamp(0.0, 1.0),
            axis: [b.sin(), -b.cos()],
            drained: p_f32(&p, "drained").clamp(0.0, 1.0),
            shelf: p_f32(&p, "shelf").max(0.0),
            shelf_depth: p_f32(&p, "shelf_depth").max(0.0),
            clustering: p_f32(&p, "clustering").clamp(0.0, 1.0),
            seed: p_seed(&p, "seed"),
        };
        let cancel = CancelToken::new();
        let (cut, lakes, drained) =
            lake_fields(&ctx_for(&cancel, 128, Extent::square(4000.0)), &cfg).unwrap();
        vec![cut, lakes, drained]
    }

    #[test]
    fn projects_saved_by_each_older_tir_cook_the_same_and_convert_once() {
        // Before 14 Nov 2026 the bearing was saved from −y under `direction` (as now); on
        // 14 Nov from +y under `bearing`. Both cook as the first did, and convert once.
        for b in [
            None,
            Some(0.0),
            Some(20.0),
            Some(25.0),
            Some(37.25),
            Some(90.0),
            Some(141.5),
            Some(180.0),
        ] {
            for key in [BEARING, OLD_BEARING] {
                let mut old = Params::new();
                old.insert("elongation".into(), ParamValue::Float(0.8));
                if let Some(b) = b {
                    let v = if key == OLD_BEARING {
                        tir_core::migrate::flip_bearing(b, 180.0)
                    } else {
                        b
                    };
                    old.insert(key.into(), ParamValue::Float(v));
                }
                let once = ThawLakes.schema().migrate_params(&old);
                assert_eq!(ThawLakes.schema().migrate_params(&once), once, "{b:?}");
                assert!(!once.contains_key(OLD_BEARING));
                let p = ThawLakes.schema().normalise_params(&old);
                let cancel = CancelToken::new();
                let flat = Field::new(128, 128, Extent::square(4000.0));
                let out = ThawLakes
                    .cook(
                        &ctx_for(&cancel, 128, Extent::square(4000.0)),
                        &[Some(Value::Height(std::sync::Arc::new(flat)))],
                        &p,
                    )
                    .unwrap();
                let want = cook_old_formula(&old, b.unwrap_or(20.0));
                let got: Vec<&Field> = out.iter().map(|v| &**v.field().unwrap()).collect();
                // Height is the flat ground less the cut.
                let cut: Vec<f32> = want[0].data.iter().map(|c| 0.0 - c).collect();
                assert!(
                    got[0]
                        .data
                        .iter()
                        .zip(&cut)
                        .all(|(a, b)| a.to_bits() == b.to_bits()),
                    "height differs for {key} {b:?}"
                );
                assert_eq!(got[1].data, want[1].data, "lakes differ for {key} {b:?}");
                assert_eq!(got[2].data, want[2].data, "drained differ for {key} {b:?}");
            }
        }
    }

    #[test]
    fn a_promoted_bearing_slider_follows_back_to_the_direction() {
        let r = ThawLakes.schema().migrate_slider_for(OLD_BEARING).unwrap();
        assert_eq!(r.param, BEARING);
        assert_eq!(r.range(0.0, 180.0), (0.0, 180.0));
        assert_eq!(r.range(140.0, 170.0), (10.0, 40.0));
        assert!(ThawLakes.schema().migrate_slider_for(BEARING).is_none());
    }

    #[test]
    fn drained_basins_are_shallow_and_dry() {
        let out = cook(4000.0, 256, &[("drained", 1.0), ("depth", 4.0)]);
        assert!(out[1].data.iter().all(|&v| v == 0.0));
        assert!(out[2].data.iter().any(|&v| v > 0.9));
        let min = out[0].data.iter().cloned().fold(f32::INFINITY, f32::min);
        assert!(min > -4.0 * DRAINED_DEPTH - 0.01, "drained floor {min}");
    }

    #[test]
    fn a_tile_cooks_the_same_as_the_whole_map() {
        let whole = cook(4000.0, 256, &[]);
        let tile = cook_at(
            Extent {
                origin_m: [1000.0, 2000.0],
                size_m: [1000.0, 1000.0],
            },
            64,
            &[],
        );
        for y in 0..64u32 {
            for x in 0..64u32 {
                let a = whole[0].get(64 + x, 128 + y);
                let b = tile[0].get(x, y);
                assert!((a - b).abs() < 1e-4, "({x}, {y}): {a} vs {b}");
            }
        }
    }
}
