//! Water consistency check: does the drawn water agree with the drawn ground?
//!
//! The viewport draws the ground of the result node and the water of the last node with a
//! `water` output. [`water_check`] measures, against those two:
//! - wet: cells where the water stands above the ground,
//! - uphill: wet cells that sit in a hollow of the top surface (the water where wet, else the
//!   ground) more than [`UPHILL_M`] deep: water there would have to climb that far to flow
//!   away to the border or into standing water. Standing water (a lake, the sea; flat to within
//!   [`FLAT_M`]) may lie in a closed hollow: rivers can end in a lake. Climb is the hollow's depth at the cell (its spill height minus the surface), summed
//!   and at most. Water runs over the water, not along the bed, so a steep river's cross-section
//!   is not judged by the bed's sideways fall; a river crossing a rim it has not cut through
//!   leaves the water upstream in such a hollow.
//! - sheet: wet cells off the channel whose water surface slopes more than 5° towards their wet
//!   neighbours (water lying on a hillside rather than in a channel or a flat lake; a cell flat
//!   with the water off the channel around it is standing water, whatever a river mouth beside
//!   it does),
//!
//! and along the courses of the last Rivers node (outside its lakes):
//! - climbs: downstream steps where the drawn ground rises more than [`CLIMB_M`],
//! - cuts: downstream steps where the ground the Rivers node was given rises more than
//!   [`CLIMB_M`]: where a course leaves a hollow through its rim (the cut makes them descend),
//! - deepest cut: how far below the ground the Rivers node was given the drawn ground lies on
//!   a course (a gorge through a rim),
//! - perched: course cells more than [`PERCHED_M`] above the lowest drawn ground within
//!   [`FLOOR_REACH_M`] across the course and lower than the river's own bed comes within
//!   twice that downstream, the river's own course further down left out (a river running
//!   along a valley side, not its floor),
//! - sea above level: when the drawn water is a Sea's, wet cells standing above the Sea's level
//!   that are neither river water nor a pool cut off beside a river (`sea_holes`): the sea
//!   lifted off its own level.

use anyhow::{Context, Result};
use tir_core::{CancelToken, CookTarget, Engine, Field};
use tir_project::Project;

pub const UPHILL_M: f32 = 0.25;
/// Water within this of all its wet neighbours is standing, not flowing.
pub const FLAT_M: f32 = 0.01;
pub const CLIMB_M: f32 = 0.5;
pub const PERCHED_M: f32 = 20.0;
pub const FLOOR_REACH_M: f32 = 150.0;

#[derive(Clone, Debug, Default)]
pub struct WaterReport {
    pub wet: usize,
    pub uphill: usize,
    pub climb_total: f32,
    pub climb_max: f32,
    pub sheet: usize,
    /// Downstream steps along river courses outside lakes.
    pub steps: usize,
    pub climbs: usize,
    pub cuts: usize,
    /// Course cells outside lakes, and those perched above the valley floor.
    pub course: usize,
    pub perched: usize,
    /// Deepest the drawn ground lies below the Rivers node's input along a course (metres).
    pub cut_max: f32,
    /// Sea cells drawn above the Sea's level (see the module notes).
    pub sea_above: usize,
    /// The cells counted in `uphill`, `sheet` and `perched` (row-major indices), so a change can
    /// be compared cell by cell with another cook.
    pub uphill_cells: Vec<usize>,
    pub sheet_cells: Vec<usize>,
    pub perched_cells: Vec<usize>,
}

impl WaterReport {
    pub fn uphill_share(&self) -> f32 {
        self.uphill as f32 / self.wet.max(1) as f32
    }
    pub fn perched_share(&self) -> f32 {
        self.perched as f32 / self.course.max(1) as f32
    }
}

impl std::fmt::Display for WaterReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "wet {:>7}  uphill {:>6} ({:>5.2}%) climb total {:>8.0} m max {:>6.1} m  sheet {:>6}  \
             steps {:>6} climbs {:>5} cuts {:>5}  perched {:>5} ({:>5.2}%)  deepest cut {:>6.1} m  sea above {}",
            self.wet,
            self.uphill,
            100.0 * self.uphill_share(),
            self.climb_total,
            self.climb_max,
            self.sheet,
            self.steps,
            self.climbs,
            self.cuts,
            self.perched,
            100.0 * self.perched_share(),
            self.cut_max,
            self.sea_above,
        )
    }
}

/// Cook `project` at `res` and measure its water. `None` when nothing in it makes water.
pub fn water_check(engine: &Engine, p: &Project, res: u32) -> Result<Option<WaterReport>> {
    let target = CookTarget::square(res, p.meta.extent);
    let cancel = CancelToken::new();
    let dir = p.dir.as_deref();
    let order = p.graph.topo_order();
    let water_node = order.iter().rev().find_map(|id| {
        let s = engine.registry.schema(&p.graph.nodes[id].type_id)?;
        let pin = s.outputs.iter().position(|o| o.name == "water")?;
        Some((*id, pin))
    });
    let Some((wn, pin)) = water_node else {
        return Ok(None);
    };
    let out = p.graph.result_node().context("no result node")?;
    let cook = |id, pin: usize| -> Result<Field> {
        let (v, _) = engine.cook(&p.graph, id, &target, &cancel, dir)?;
        Ok(v[pin].field().context("not a field")?.as_ref().clone())
    };
    let ground = cook(out, 0)?;
    let water = cook(wn, pin)?;
    let mut sea_above = 0;
    if p.graph.nodes[&wn].type_id == "sea" {
        let schema = engine.registry.schema("sea").context("sea schema")?;
        let params = schema.normalise_params(&p.graph.nodes[&wn].params);
        let level = match params.get("level") {
            Some(tir_core::ParamValue::Float(v)) => *v,
            _ => 0.0,
        };
        let sea_in = |pin: u16| p.graph.inputs_of(wn).find(|wi| wi.to.pin == pin).copied();
        let river = match sea_in(1) {
            Some(wi) => Some(cook(wi.from.node, wi.from.pin as usize)?),
            None => None,
        };
        let sea_ground = match sea_in(0) {
            Some(wi) => cook(wi.from.node, wi.from.pin as usize)?,
            None => water.clone(),
        };
        let holes = river
            .as_ref()
            .map(|r| tir_nodes::simulate::rivers::sea_holes(&sea_ground, r, level));
        for i in 0..water.data.len() {
            let v = water.data[i];
            let from_river = river.as_ref().is_some_and(|r| r.data[i] == v);
            let hole = holes.as_ref().is_some_and(|h| h[i]);
            if v > level && v > ground.data[i] + 0.05 && !from_river && !hole {
                sea_above += 1;
            }
        }
    }
    let rivers_node = order
        .iter()
        .rev()
        .find(|id| p.graph.nodes[id].type_id == "rivers" && !p.graph.is_bypassed(**id))
        .copied();
    let (w, h) = (ground.w as usize, ground.h as usize);
    let mpp = ground.extent.metres_per_px(ground.w);
    let mut rep = WaterReport {
        sea_above,
        ..Default::default()
    };
    let mut channel: Option<Vec<bool>> = None;
    if let Some(id) = rivers_node {
        let wire_in = |pin: u16| p.graph.inputs_of(id).find(|wi| wi.to.pin == pin).copied();
        if let Some(wire) = wire_in(0) {
            let input = cook(wire.from.node, wire.from.pin as usize)?;
            let guide = match wire_in(1) {
                Some(g) => Some(cook(g.from.node, g.from.pin as usize)?),
                None => None,
            };
            let schema = engine.registry.schema("rivers").context("rivers schema")?;
            let params = schema.normalise_params(&p.graph.nodes[&id].params);
            let r = tir_nodes::simulate::rivers::rivers_with(&input, guide.as_ref(), &params);
            courses(&r, &input, &ground, mpp, &mut rep);
            channel = Some(r.channel);
        }
    }
    let top = Field {
        data: ground
            .data
            .iter()
            .zip(&water.data)
            .map(|(&g, &w)| g.max(w))
            .collect(),
        ..ground.clone()
    };
    let wet = |i: usize| water.data[i] > ground.data[i] + 0.05;
    // Standing water (a lake or the sea) is flat: water within FLAT_M of all its wet neighbours.
    let flat = |i: usize| {
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        (-1..=1i64).all(|dy| {
            (-1..=1i64).all(|dx| {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    return true;
                }
                let j = ny as usize * w + nx as usize;
                !wet(j) || (water.data[j] - water.data[i]).abs() < FLAT_M
            })
        })
    };
    let standing: Vec<bool> = (0..w * h).map(|i| wet(i) && flat(i)).collect();
    // Height of the lowest way out from every cell over the top surface, to the border or to
    // standing water (a river may end in a lake).
    let out_level = tir_nodes::simulate::flow::fill_sinks_to(&top, 0.0, &standing);
    let tan5 = 5f32.to_radians().tan();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            if !wet(i) {
                continue;
            }
            rep.wet += 1;
            let c = out_level.data[i] - top.data[i];
            if c > UPHILL_M {
                rep.uphill += 1;
                rep.uphill_cells.push(i);
                rep.climb_total += c;
                rep.climb_max = rep.climb_max.max(c);
            }
            // Slope between wet cells: a dry neighbour's surface lies under the ground, unseen.
            let slope = |a: usize, b: usize| match (wet(a), wet(b)) {
                (true, true) => (water.data[a] - water.data[b]) / (2.0 * mpp),
                (true, false) => (water.data[a] - water.data[i]) / mpp,
                (false, true) => (water.data[i] - water.data[b]) / mpp,
                (false, false) => 0.0,
            };
            let (gx, gy) = (slope(i + 1, i - 1), slope(i + w, i - w));
            let in_chan = channel.as_ref().is_some_and(|m| m[i]);
            // Standing water beside a channel: flat against at least two wet cells off the
            // channel around it (a sea cell in a coastal corner has no more). Where a river drops into the sea or a lake over a step, the
            // sea cell beside its mouth slopes only towards the river's own water (3.8 m above
            // the sea one cell on, on a shield volcano's coast) and is not a sheet.
            let on_chan = |j: usize| channel.as_ref().is_some_and(|m| m[j]);
            let (mut level, mut off) = (true, 0);
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    let j = ((y as i64 + dy) as usize) * w + (x as i64 + dx) as usize;
                    if j != i && wet(j) && !on_chan(j) {
                        off += 1;
                        level &= (water.data[j] - water.data[i]).abs() < FLAT_M;
                    }
                }
            }
            let standing_beside = level && off >= 2;
            if !in_chan && !standing_beside && (gx * gx + gy * gy).sqrt() > tan5 {
                rep.sheet += 1;
                rep.sheet_cells.push(i);
            }
        }
    }
    Ok(Some(rep))
}

/// The course metrics of [`WaterReport`].
fn courses(
    r: &tir_nodes::simulate::rivers::RiverResult,
    input: &Field,
    ground: &Field,
    mpp: f32,
    rep: &mut WaterReport,
) {
    let w = ground.w as usize;
    let n = r.course.len();
    let reach = (FLOOR_REACH_M / mpp).ceil().max(1.0) as i32;
    for i in 0..n {
        if !r.course[i] || r.lake[i] {
            continue;
        }
        rep.cut_max = rep.cut_max.max(input.data[i] - ground.data[i]);
        let k = r.receiver[i] as usize;
        if k != i && r.course[k] && !r.lake[k] {
            rep.steps += 1;
            if ground.data[k] > ground.data[i] + CLIMB_M {
                rep.climbs += 1;
            }
            if input.data[k] > input.data[i] + CLIMB_M {
                rep.cuts += 1;
            }
        }
        // Across the course: perpendicular to the direction a few cells downstream.
        let mut d = i;
        for _ in 0..3 {
            d = r.receiver[d] as usize;
        }
        let (dx, dy) = (
            (d % w) as f32 - (i % w) as f32,
            (d / w) as f32 - (i / w) as f32,
        );
        let len = (dx * dx + dy * dy).sqrt();
        if len == 0.0 {
            continue;
        }
        rep.course += 1;
        let (px, py) = (-dy / len, dx / len);
        let (x, y) = ((i % w) as f32, (i / w) as f32);
        // The river's own course further down, and the cells beside it, are not a floor
        // beside it: a bend that turns back within reach runs lower by its own fall (a cell
        // above a hairpin read 30 m perched over its own course 11 steps on).
        // And the lowest bed the river itself reaches within twice the reach downstream.
        let mut own = std::collections::HashSet::new();
        let (mut c, mut along, mut bed_ahead) = (i, 0.0f32, ground.data[i]);
        for _ in 0..4 * reach {
            own.insert(c);
            if along <= 2.0 * reach as f32 {
                bed_ahead = bed_ahead.min(ground.data[c]);
            }
            let next = r.receiver[c] as usize;
            if next == c {
                break;
            }
            let (ddx, ddy) = (
                (next % w) as f32 - (c % w) as f32,
                (next / w) as f32 - (c / w) as f32,
            );
            along += ddx.hypot(ddy);
            c = next;
        }
        let beside_own = |sx: u32, sy: u32| {
            (-1i64..=1).any(|dy| {
                (-1i64..=1).any(|dx| {
                    let (nx, ny) = (sx as i64 + dx, sy as i64 + dy);
                    nx >= 0
                        && ny >= 0
                        && (nx as u32) < ground.w
                        && (ny as u32) < ground.h
                        && own.contains(&(ny as usize * w + nx as usize))
                })
            })
        };
        let mut floor = ground.data[i];
        for t in 1..=reach {
            for side in [-1.0f32, 1.0] {
                let s = t as f32 * side;
                let sx = (x + px * s).round().clamp(0.0, ground.w as f32 - 1.0) as u32;
                let sy = (y + py * s).round().clamp(0.0, ground.h as f32 - 1.0) as u32;
                if !beside_own(sx, sy) {
                    floor = floor.min(ground.get(sx, sy));
                }
            }
        }
        // Perched: the ground beside lies well below the river and below anything the river
        // reaches on its own way down within twice the reach. A stream crossing a steep slope
        // obliquely, or dropping down a valley side towards the floor, falls to that level
        // soon and is not held up on the side; one running along a valley side at a gentle
        // grade stays above it. (On a 60 % slope a river 17° off the fall line saw the ground
        // 150 m across fall 27 m; a side stream 25 m over the main river fell to its level
        // within 250 m.)
        if ground.data[i] - floor > PERCHED_M && floor < bed_ahead {
            rep.perched += 1;
            rep.perched_cells.push(i);
        }
    }
}
