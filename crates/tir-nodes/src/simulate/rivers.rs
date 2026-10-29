//! Rivers: channels carved where enough land drains through a cell, with a water surface that
//! the viewport draws at its own height (not a flat sea plane).

use crate::geology::nearest_to;
use crate::shapes::node;
use crate::simulate::flow::{DRAINAGE_SEED, drainage_surface, fill_sinks};
use crate::simulate::fluvial::{receivers, stack};
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

fn vw_of(half_width: f32, valley: f32) -> f32 {
    half_width * (1.0 + 12.0 * valley)
}

/// Hollows a river runs through, no deeper than `max_depth`: the connected cells the sink fill
/// raised, seeded from river cells. They hold a lake up to the spill level, with the terrain as
/// its shore. Deeper basins are folds in the relief, not lakes; the river runs along their floor.
fn lakes(
    filled: &[f32],
    src: &[f32],
    inside: &[bool],
    max_depth: f32,
    w: usize,
    h: usize,
) -> Vec<bool> {
    let wet = |i: usize| filled[i] - src[i] > 0.5;
    let mut lake = vec![false; w * h];
    let mut seen = vec![false; w * h];
    for seed in 0..w * h {
        if seen[seed] || !inside[seed] || !wet(seed) {
            continue;
        }
        seen[seed] = true;
        let (mut todo, mut cells, mut deepest) = (vec![seed], vec![], 0.0f32);
        while let Some(i) = todo.pop() {
            cells.push(i);
            deepest = deepest.max(filled[i] - src[i]);
            let (x, y) = (i % w, i / w);
            for (ok, j) in [
                (x > 0, i.wrapping_sub(1)),
                (x + 1 < w, i + 1),
                (y > 0, i.wrapping_sub(w)),
                (y + 1 < h, i + w),
            ] {
                if ok && !seen[j] && wet(j) {
                    seen[j] = true;
                    todo.push(j);
                }
            }
        }
        if deepest <= max_depth {
            for i in cells {
                lake[i] = true;
            }
        }
    }
    lake
}

pub struct RiverResult {
    pub height: Field,
    pub water: Field,
    pub rivers: Field,
    pub depth: Field,
}

/// `min_area_m2`: drainage area at which a stream counts as a river. `width`/`depth` apply at
/// that area and grow with the square root of the area. `valley` widens a gentle valley floor.
pub fn rivers(
    src: &Field,
    min_area_m2: f32,
    width: f32,
    depth: f32,
    valley: f32,
    fill: f32,
    lake_depth: f32,
) -> RiverResult {
    let (w, hh) = (src.w as usize, src.h as usize);
    let n = w * hh;
    let mpp = src.extent.metres_per_px(src.w).max(1e-6);
    // Water levels come from the plainly filled surface (lakes stay flat); routing runs over the
    // drainage surface, which carries courses across hollows and flats in meanders, not grid lines.
    let filled = fill_sinks(src, 0.0);
    let route = drainage_surface(src, DRAINAGE_SEED);
    let (rcv, _) = receivers(&route.data, w, hh, mpp);
    let order = stack(&rcv);
    let mut area = vec![mpp * mpp; n];
    for &i in order.iter().rev() {
        let r = rcv[i as usize] as usize;
        if r != i as usize {
            area[r] += area[i as usize];
        }
    }
    let a0 = min_area_m2.max(mpp * mpp);
    let inside: Vec<bool> = area.iter().map(|&a| a >= a0).collect();
    let none = Field {
        w: src.w,
        h: src.h,
        extent: src.extent,
        data: vec![-1.0e9; n],
    };
    if !inside.iter().any(|&b| b) {
        return RiverResult {
            height: src.clone(),
            water: none,
            rivers: Field::new(src.w, src.h, src.extent),
            depth: Field::new(src.w, src.h, src.extent),
        };
    }
    // Per river cell: half width, channel depth, water level (monotone downstream).
    let mut half = vec![0.0f32; n];
    let mut dep = vec![0.0f32; n];
    let mut level = vec![0.0f32; n];
    for i in 0..n {
        if inside[i] {
            let s = (area[i] / a0).powf(0.35);
            half[i] = (width * 0.5 * s).max(mpp * 0.75);
            dep[i] = (depth * s.sqrt()).min(depth * 4.0);
            level[i] = filled.data[i] - dep[i] * (1.0 - fill);
        }
    }
    for &i in &order {
        let (i, r) = (i as usize, rcv[i as usize] as usize);
        if inside[i] && inside[r] && r != i {
            level[i] = level[i].max(level[r]);
        }
    }
    // Outside lakes the surface keeps to the ground: filling a deep basin to its spill level
    // would leave a river hanging hundreds of metres above the basin floor.
    let lake = lakes(&filled.data, &src.data, &inside, lake_depth, w, hh);
    for i in 0..n {
        if inside[i] && !lake[i] {
            level[i] = level[i].min(src.data[i] - dep[i] * (1.0 - fill));
        }
    }
    // Parameters come from the nearest true river cell; the distance comes from a smoothed
    // outline of the channel, so the 45° steps of steepest-descent routing round off.
    let (_, idx) = nearest_to(&inside, w, hh);
    let outline = gaussian_blur(
        &Field {
            w: src.w,
            h: src.h,
            extent: src.extent,
            data: inside.iter().map(|&b| if b { 1.0 } else { 0.0 }).collect(),
        },
        1.6,
    );
    // Union with the true cells so one-cell streams survive the blur.
    let rounded: Vec<bool> = outline
        .data
        .iter()
        .zip(&inside)
        .map(|(&v, &b)| b || v >= 0.42)
        .collect();
    let (dist, _) = nearest_to(&rounded, w, hh);
    let hmin = src.min_max().0;
    let bank = 20.0f32.to_radians().tan();
    let mut height = src.data.clone();
    let mut water = vec![0.0f32; n];
    let mut outside = vec![0.0f32; n];
    let mut rmask = vec![0.0f32; n];
    for c in 0..n {
        let s = idx[c] as usize;
        let d = dist[c] * mpp;
        let hw = half[s];
        let lv = level[s];
        let bed = lv - dep[s] * fill;
        if d <= hw {
            let t = d / hw;
            height[c] = height[c].min(bed + dep[s] * t * t);
            rmask[c] = 1.0;
        } else {
            let vw = vw_of(hw, valley);
            if d < vw {
                height[c] = height[c].min(lv + 0.3 + (d - hw) * bank);
            }
            rmask[c] = (1.0 - (d - hw) / hw.max(1.0)).clamp(0.0, 1.0);
        }
        // The water surface is extrapolated away from the channel, sloping down so it stays
        // hidden under the banks instead of flooding the next valley.
        let out = (d - hw).max(0.0);
        outside[c] = out;
        let far = (d - vw_of(hw, valley) * 2.0).max(0.0);
        // Never far below the terrain: the viewport draws the water as a grid, and vertices
        // kilometres underground make triangles that cover the screen.
        water[c] = (lv - out * 0.12 - far * far * 0.05).max(hmin - 50.0);
        if lake[c] {
            water[c] = water[c].max(filled.data[c] - depth * (1.0 - fill));
            outside[c] = 0.0;
        }
    }
    let mk = |data: Vec<f32>| Field {
        w: src.w,
        h: src.h,
        extent: src.extent,
        data,
    };
    // Steepest-descent paths turn in 45° steps; a one-cell blur inside the channel takes the
    // staircase off the banks and the water surface.
    let rmask = mk(rmask);
    let carved = gaussian_blur(&mk(height), 1.0);
    let height = zip3(&mk(src.data.clone()), &carved, &rmask, |s, c, m| {
        s + (c - s) * m
    });
    let height = zip(&height, &carved, |h, c| h.min(c.max(h - 1.0)));
    let water = gaussian_blur(&mk(water), 1.0);
    // Off the channel and its lakes the ground decides: where the land beside a river is lower
    // than the river, the extrapolated surface would stand above it as a slab with sheer sides.
    let water = zip3(&water, &height, &mk(outside), |w, h, out| {
        if out > 0.0 {
            w.min(h - 2.0 - out * 0.5).max(hmin - 50.0)
        } else {
            w
        }
    });
    let depth = zip(&water, &height, |w, h| (w - h).max(0.0));
    let dmax = depth.data.iter().cloned().fold(0.0f32, f32::max).max(1e-6);
    RiverResult {
        height,
        water,
        rivers: rmask,
        depth: depth.map(|v| v / dmax),
    }
}

node!(
    Rivers,
    NodeSchema::new(
        "rivers",
        "Rivers",
        "Simulate",
        "Carves river channels where enough land drains through, and gives them a water surface the viewport can draw."
    )
    .beginner()
    .synonyms(&["river", "stream", "creek", "water", "channel", "lake", "flow"])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("water", DataKind::Height))
    .output(PinSchema::new("rivers", DataKind::Mask))
    .output(PinSchema::new("depth", DataKind::Mask))
    .param(
        ParamSchema::float(
            "min_area",
            "Catchment to start a river",
            "How much land (in square kilometres) must drain through a point before it becomes a river.",
            Unit::Ratio,
            0.01,
            200.0,
            1.0
        )
        .log()
    )
    .param(ParamSchema::float(
        "width",
        "Width",
        "Width of a river at the starting catchment; bigger rivers are wider.",
        Unit::Metres,
        2.0,
        500.0,
        25.0
    ))
    .param(ParamSchema::float(
        "depth",
        "Depth",
        "Depth of the channel at the starting catchment.",
        Unit::Metres,
        0.5,
        100.0,
        5.0
    ))
    .param(ParamSchema::float(
        "valley",
        "Valley floor",
        "0 = just the channel, 1 = a wide flat floodplain either side.",
        Unit::Ratio,
        0.0,
        1.0,
        0.3
    ))
    .param(ParamSchema::float(
        "fill",
        "How full",
        "How much of the channel depth is water: 1 = brim full, 0.1 = a stream at the bottom of a gorge.",
        Unit::Ratio,
        0.05,
        1.0,
        0.85
    ))
    .param(ParamSchema::float(
        "lake_depth",
        "Lakes up to",
        "Hollows a river runs through fill as lakes when they are no deeper than this; deeper basins keep just the river.",
        Unit::Metres,
        0.0,
        500.0,
        30.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let r = rivers(
            src,
            p_f32(p, "min_area") * 1.0e6,
            p_f32(p, "width"),
            p_f32(p, "depth"),
            p_f32(p, "valley"),
            p_f32(p, "fill"),
            p_f32(p, "lake_depth"),
        );
        let _ = ctx;
        Ok(vec![height(r.height), height(r.water), mask(r.rivers), mask(r.depth)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn river_runs_down_a_tilted_valley() {
        // A V-shaped valley sloping towards x = 0: every column drains to the trough, which
        // drains out at the left edge.
        let (w, h) = (96u32, 64u32);
        let f = Field::from_fn(w, h, Extent::square(960.0), |x, y| {
            let dy = (y as f32 - 32.0).abs();
            x as f32 * 0.5 + dy * 2.0 + 100.0
        });
        let r = rivers(&f, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 30.0);
        let mid = |x: u32| (32 * w + x) as usize;
        // Channel carved and wet along the trough, with a water surface above the bed.
        assert!(r.height.data[mid(10)] < f.data[mid(10)]);
        assert!(r.water.data[mid(10)] > r.height.data[mid(10)]);
        assert!(r.rivers.data[mid(10)] > 0.9);
        // Water flows downhill: surface lower towards the outlet.
        assert!(r.water.data[mid(5)] <= r.water.data[mid(60)]);
        // Hillside stays dry: water level below ground away from the valley.
        let hill = (4 * w + 60) as usize;
        assert!(r.water.data[hill] < r.height.data[hill]);
    }

    #[test]
    fn no_water_stands_above_lower_land_beside_the_river() {
        // A river trough at y = 20 next to a basin 40 m lower: the basin must stay dry instead
        // of carrying the river's surface across as a slab with sheer sides.
        let (w, h) = (96u32, 64u32);
        let f = Field::from_fn(w, h, Extent::square(960.0), |x, y| {
            if y < 36 {
                x as f32 * 0.5 + (y as f32 - 20.0).abs() * 2.0 + 100.0
            } else {
                x as f32 * 0.1 + 60.0
            }
        });
        let r = rivers(&f, 300.0 * 300.0, 20.0, 4.0, 0.3, 0.85, 30.0);
        let trough = (20 * w + 10) as usize;
        assert!(
            r.water.data[trough] > r.height.data[trough],
            "the river is wet"
        );
        for i in 0..r.water.data.len() {
            if r.rivers.data[i] < 0.99 {
                assert!(
                    r.water.data[i] < r.height.data[i],
                    "water above ground off the channel at cell {i}"
                );
            }
        }
    }

    #[test]
    fn a_river_meanders_across_a_flat_floor() {
        // The river used to cross this floor as one straight line up from the outlet.
        let f = crate::simulate::flow::tests::flat_basin();
        let r = rivers(&f, 200.0 * 200.0, 2.0, 1.0, 0.0, 0.85, 0.0);
        let chan: Vec<bool> = r.rivers.data.iter().map(|&v| v >= 0.99).collect();
        assert!(chan.iter().filter(|&&c| c).count() > 100, "a river forms");
        let run = crate::simulate::flow::tests::longest_grid_line(&chan, 200, 200);
        assert!(run < 30, "straight run of {run} cells across the flat");
    }

    #[test]
    fn shallow_hollows_become_lakes_and_deep_basins_keep_the_river() {
        // The tilted valley with a round hollow of the given depth on the trough at x = 48.
        let valley = |pit: f32| {
            Field::from_fn(96, 64, Extent::square(960.0), move |x, y| {
                let r = ((x as f32 - 48.0).powi(2) + (y as f32 - 32.0).powi(2)).sqrt();
                let v = x as f32 * 0.5 + (y as f32 - 32.0).abs() * 2.0 + 100.0;
                v - pit * (1.0 - r / 8.0).max(0.0)
            })
        };
        let centre = (32 * 96 + 48) as usize;
        let shallow = valley(15.0);
        let r = rivers(&shallow, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 30.0);
        assert!(
            r.water.data[centre] - r.height.data[centre] > 5.0,
            "hollow fills"
        );
        let deep = valley(200.0);
        let r = rivers(&deep, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 30.0);
        let d = r.water.data[centre] - r.height.data[centre];
        assert!(d > 0.0 && d < 20.0, "river on the basin floor, {d} m deep");
        let r = rivers(&deep, 50.0 * 50.0, 20.0, 4.0, 0.3, 0.85, 500.0);
        assert!(
            r.water.data[centre] - r.height.data[centre] > 100.0,
            "allowed: a deep lake"
        );
    }
}

node!(
    Sea,
    NodeSchema::new(
        "sea",
        "Sea",
        "Simulate",
        "Floods everything below a chosen level with a sea the viewport draws, and gives a shore mask for beaches."
    )
    .beginner()
    .synonyms(&["ocean", "lake", "sea level", "coast", "shore", "beach", "flood", "water"])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("water", DataKind::Height))
    .output(PinSchema::new("water", DataKind::Height))
    .output(PinSchema::new("shore", DataKind::Mask))
    .output(PinSchema::new("depth", DataKind::Mask))
    .param(ParamSchema::float(
        "level",
        "Sea level",
        "Height of the water surface.",
        Unit::Metres,
        -1000.0,
        9000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "shore",
        "Shore width",
        "How far above the water the shore mask reaches.",
        Unit::Metres,
        0.0,
        500.0,
        20.0
    )),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let level = p_f32(p, "level");
        let shore = p_f32(p, "shore").max(0.01);
        let water = match opt_field(inputs, 1) {
            Some(w) => w.map(|v| v.max(level)),
            None => src.map(|_| level),
        };
        let shore = src.map(|h| 1.0 - smoothstep(level, level + shore, h));
        let depth = src.map(|h| ((level - h) / 100.0).clamp(0.0, 1.0));
        let _ = ctx;
        Ok(vec![height(water), mask(shore), mask(depth)])
    }
);
