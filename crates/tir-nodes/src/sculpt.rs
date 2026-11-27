//! The Sculpt node (Phase E): brush strokes that raise, lower, smooth, flatten or push the
//! height wired into it, painted in the 3D view.
//!
//! The strokes are numbers in world metres ([`tir_core::sculpt`]). Each is applied in order to
//! the result so far. Its coverage at a cell is the Paint Mask brush profile at the cell's
//! distance from the nearest segment of the stroke's polyline, the largest any segment gives
//! ([`crate::paint::coverage`]), so it does not depend on how densely the points were
//! recorded:
//!
//! - Raise and Lower add or take `amount × coverage`.
//! - Smooth blends towards a blur of the height as it was before the stroke, by
//!   `strength × coverage`. The blur is three box blurs (close to a Gaussian with sigma a
//!   quarter of the radius) in exact integer arithmetic on heights in steps of 1/4096 m.
//! - Flatten blends towards the stroke's level by `strength × coverage`.
//! - Push resamples the polyline every eighth of the radius along its length and carries the
//!   ground along it: the displacement at a cell is `strength × Σ profile × step`, capped at
//!   the radius, and the cell takes the height from that far back up the drag (bilinear).
//!
//! Every cell is worked out from its world position, its neighbours and the strokes, never
//! from the tile or thread it is in, so a tile cooked with the halo [`halo_m`] gives matches
//! the whole map exactly, and every thread count gives the same bytes. Each stroke only
//! touches the cells within its radius of its points.

use crate::paint::{Brush, MAX_HALF_PX, PxRect, box_blur, coverage, profile, rect_for};
use crate::shapes::node;
use crate::util::*;
use tir_core::sculpt::MAX_RADIUS_M;
use tir_core::{
    CancelToken, CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema,
    ParamValue, Params, PinSchema, Registry, SCULPT_PARAM, SculptStroke, SculptTool, Value,
};

/// The Sculpt node's type id.
pub const SCULPT: &str = "sculpt";

/// Push resamples its polyline at this share of the radius.
pub const PUSH_STEP_SHARE: f32 = 1.0 / 8.0;
/// Smooth's blur has a sigma of this share of the radius (at least one cell).
pub const SMOOTH_SIGMA_SHARE: f32 = 0.25;
/// Smooth blurs with this many box blurs in a row.
const SMOOTH_PASSES: u32 = 3;
/// Heights are blurred as whole numbers of 1/4096 m.
const HEIGHT_QUANT: f64 = 4096.0;

pub fn register(r: &mut Registry) {
    r.register(SculptNode);
}

node!(
    SculptNode,
    NodeSchema::new(
        SCULPT,
        "Sculpt",
        "Modify",
        "Shapes the ground by hand with brush strokes: raise, lower, smooth, flatten or push the terrain about. Paint them in the 3D view."
    )
    .synonyms(&[
        "sculpt",
        "brush",
        "paint height",
        "hand edit",
        "raise",
        "lower",
        "smooth",
        "flatten",
        "push",
        "pull",
        "liquify",
        "smudge",
        "dig",
        "build up"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::sculpt(
            SCULPT_PARAM,
            "Strokes",
            "What you have sculpted, kept as brush paths in metres so it stays sharp at any size."
        )
        .key()
    )
    // One stroke reaches at most about its radius past its points (Push, the widest); several
    // strokes can add up, so a tiled build asks `halo_m` for the halo its strokes need.
    .reach(2.0 * MAX_RADIUS_M),
    |ctx, inputs, p| {
        let strokes = p
            .get(SCULPT_PARAM)
            .and_then(ParamValue::sculpt)
            .map_or(&[][..], |l| l.0.as_slice());
        let ground = input_field(inputs, 0, "height")?;
        let start = Field {
            extent: ctx.extent,
            ..fit(ctx, ground)
        };
        Ok(vec![height(sculpt_over(start, strokes, ctx.cancel)?)])
    }
);

/// Apply `strokes` in order over `f` (the height wired in), checking `cancel` between
/// strokes, as the node does.
pub fn sculpt_over(
    mut f: Field,
    strokes: &[SculptStroke],
    cancel: &CancelToken,
) -> Result<Field, CookError> {
    for s in strokes {
        cancel.check()?;
        apply_stroke(&mut f, s);
    }
    Ok(f)
}

/// Apply one stroke to `f` (the height the strokes before it made). Only the cells within the
/// stroke's bounds are worked out.
pub fn apply_stroke(f: &mut Field, s: &SculptStroke) {
    // Strokes reach the node sanitised; one handed in directly is made safe the same way.
    let s = &s.clone().sanitised();
    let Some(area) = s.bounds().and_then(|b| rect_for(f, b)) else {
        return;
    };
    let new = match s.tool {
        SculptTool::Push => push(f, area, s),
        tool => {
            let brush = Brush {
                radius_m: s.radius_m,
                strength: 1.0,
                hardness: s.hardness,
                falloff: s.falloff,
            };
            let cov = coverage(f, area, s.segments(), &brush);
            let blur = (tool == SculptTool::Smooth).then(|| smooth_blur(f, area, s));
            let aw = area.width() as usize;
            cov.iter()
                .enumerate()
                .map(|(k, &c)| {
                    let (x, y) = (area.x0 + (k % aw) as u32, area.y0 + (k / aw) as u32);
                    let h = f.get(x, y);
                    // Blends are written so that no coverage gives the height exactly and full
                    // coverage the target exactly.
                    let lerp = |to: f32, w: f32| h * (1.0 - w) + to * w;
                    match tool {
                        SculptTool::Raise => h + s.amount_m * c,
                        SculptTool::Lower => h - s.amount_m * c,
                        SculptTool::Flatten => lerp(s.level_m, s.strength * c),
                        SculptTool::Smooth => {
                            lerp(blur.as_ref().map_or(h, |b| b[k]), s.strength * c)
                        }
                        SculptTool::Push => unreachable!("handled above"),
                    }
                })
                .collect()
        }
    };
    let aw = area.width() as usize;
    for (row, line) in new.chunks(aw).enumerate() {
        let start = (area.y0 as usize + row) * f.w as usize + area.x0 as usize;
        f.data[start..start + aw].copy_from_slice(line);
    }
}

/// Half-width in cells of each of Smooth's box blurs for a stroke of radius `radius_m` on
/// cells of `cell_m`: three boxes of half-width `h` spread like a Gaussian with
/// `sigma² = h (h + 1)` cells².
fn smooth_half_px(radius_m: f32, cell_m: f32) -> u32 {
    let sigma = (SMOOTH_SIGMA_SHARE * radius_m / cell_m).max(1.0);
    let h = (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) / 2.0).round();
    (h as u32).clamp(1, MAX_HALF_PX)
}

/// Smooth's blur of `f` over `area`, from the height as it is before the stroke.
fn smooth_blur(f: &Field, area: PxRect, s: &SculptStroke) -> Vec<f32> {
    let h = smooth_half_px(s.radius_m, f.cell_m());
    box_blur(f.w, f.h, area, h, SMOOTH_PASSES, |x, y| {
        (f64::from(f.get(x, y)) * HEIGHT_QUANT).round() as i64
    })
    .into_iter()
    .map(|v| (v as f64 / HEIGHT_QUANT) as f32)
    .collect()
}

/// `points` resampled every `step` metres along the polyline they make, from its first point,
/// with its last point at the end. The result depends only on the polyline's shape, not on
/// how many points it was recorded with.
pub fn resample(points: &[[f32; 2]], step: f32) -> Vec<[f32; 2]> {
    resample_within(points, step, None)
        .into_iter()
        .map(|(_, p)| p)
        .collect()
}

/// The `t` range (0..1) of segment `a`→`b` that lies inside `rect` (min x, min y, max x,
/// max y), or `None` when none of it does.
fn clip_segment(a: [f64; 2], b: [f64; 2], rect: [f64; 4]) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for axis in 0..2 {
        let (lo, hi) = (rect[axis], rect[axis + 2]);
        let d = b[axis] - a[axis];
        if d == 0.0 {
            if a[axis] < lo || a[axis] > hi {
                return None;
            }
            continue;
        }
        let (mut u, mut v) = ((lo - a[axis]) / d, (hi - a[axis]) / d);
        if u > v {
            std::mem::swap(&mut u, &mut v);
        }
        t0 = t0.max(u);
        t1 = t1.min(v);
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, t1))
}

/// [`resample`]'s samples, each with its index along the line, keeping only those inside
/// `rect` when one is given. Sample `i` sits `i × step` metres along the line (the last point
/// takes the index after the last whole step), worked out from that distance alone, so a
/// sample is the same number whatever `rect` is, and a long line far outside `rect` costs
/// nothing.
fn resample_within(points: &[[f32; 2]], step: f32, rect: Option<[f32; 4]>) -> Vec<(u64, [f32; 2])> {
    let Some(&first) = points.first() else {
        return vec![];
    };
    let step = f64::from(step.max(1e-3));
    let rect = rect.map(|r| r.map(f64::from));
    let inside = |p: [f32; 2]| {
        rect.is_none_or(|r| {
            let (x, y) = (f64::from(p[0]), f64::from(p[1]));
            x >= r[0] && x <= r[2] && y >= r[1] && y <= r[3]
        })
    };
    let mut out = Vec::new();
    if inside(first) {
        out.push((0, first));
    }
    // Distance along the line to the start of the current segment.
    let mut s0 = 0.0f64;
    for w in points.windows(2) {
        let a = [f64::from(w[0][0]), f64::from(w[0][1])];
        let b = [f64::from(w[1][0]), f64::from(w[1][1])];
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len > 0.0 {
            let (t0, t1) = match rect {
                Some(r) => clip_segment(a, b, r).unwrap_or((1.0, 0.0)),
                None => (0.0, 1.0),
            };
            if t0 <= t1 {
                // Samples in (s0, s0 + len] within the clipped part.
                let lo = ((s0 + t0 * len) / step)
                    .ceil()
                    .max((s0 / step).floor() + 1.0);
                let hi = ((s0 + t1 * len) / step).floor();
                let mut i = lo;
                while i <= hi {
                    let t = ((i * step - s0) / len).clamp(0.0, 1.0);
                    let p = [
                        (a[0] + (b[0] - a[0]) * t) as f32,
                        (a[1] + (b[1] - a[1]) * t) as f32,
                    ];
                    if inside(p) {
                        out.push((i as u64, p));
                    }
                    i += 1.0;
                }
            }
        }
        s0 += len;
    }
    // The end of the drag, unless the last whole step already sits on it.
    let whole = (s0 / step).floor();
    if s0 - whole * step > 1e-3 * step {
        let last = points[points.len() - 1];
        if inside(last) {
            out.push((whole as u64 + 1, last));
        }
    }
    out
}

/// Push over `area`: each cell takes the height from up the drag by its displacement.
fn push(f: &Field, area: PxRect, s: &SculptStroke) -> Vec<f32> {
    use rayon::prelude::*;
    if area.area() == 0 {
        return vec![];
    }
    let r = s.radius_m;
    let step = r * PUSH_STEP_SHARE;
    // Only the moves within a radius of the area's cells can reach them; a sample a step
    // further out is kept too, as the far end of the last move that can.
    let (lo, hi) = (
        f.extent.world_at(area.x0, area.y0, f.w, f.h),
        f.extent.world_at(
            area.x0 + area.width() - 1,
            area.y0 + area.height() - 1,
            f.w,
            f.h,
        ),
    );
    let pad = r + 2.0 * step;
    let near = [lo[0] - pad, lo[1] - pad, hi[0] + pad, hi[1] + pad];
    let q = resample_within(&s.points, step, Some(near));
    let moves: Vec<([f32; 2], [f32; 2])> = q
        .windows(2)
        .filter(|w| w[1].0 == w[0].0 + 1)
        .map(|w| (w[0].1, [w[1].1[0] - w[0].1[0], w[1].1[1] - w[0].1[1]]))
        .collect();
    let grid = Buckets::new(&moves, r);
    let (sx, sy) = (
        f.extent.size_m[0] / f.w as f32,
        f.extent.size_m[1] / f.h as f32,
    );
    let aw = area.width() as usize;
    let mut out = vec![0.0f32; area.area()];
    out.par_chunks_mut(aw).enumerate().for_each(|(row, line)| {
        let y = area.y0 + row as u32;
        for (i, v) in line.iter_mut().enumerate() {
            let x = area.x0 + i as u32;
            let p = f.extent.world_at(x, y, f.w, f.h);
            let mut d = [0.0f32; 2];
            grid.each_near(p, |k| {
                let (at, step) = moves[k];
                let dist = (p[0] - at[0]).hypot(p[1] - at[1]);
                let w = profile(dist / r, s.hardness, s.falloff);
                d[0] += w * step[0];
                d[1] += w * step[1];
            });
            d = [s.strength * d[0], s.strength * d[1]];
            let len = d[0].hypot(d[1]);
            if len > r {
                d = [d[0] * r / len, d[1] * r / len];
            }
            *v = if d == [0.0, 0.0] {
                f.get(x, y)
            } else {
                sample_back(f, x, y, -d[0] / sx, -d[1] / sy)
            };
        }
    });
    out
}

/// The height `ox`, `oy` cells from cell (`x`, `y`), bilinear, clamped to the field. The offset
/// is split into whole cells and a fraction before it is added, so the result depends only on
/// the offset and the cells around it, never on where the cell sits in the field: a tile
/// samples the same as the whole map.
fn sample_back(f: &Field, x: u32, y: u32, ox: f32, oy: f32) -> f32 {
    let (ix, iy) = (ox.floor(), oy.floor());
    let (tx, ty) = (ox - ix, oy - iy);
    let cx = |c: i64| c.clamp(0, f.w as i64 - 1);
    let cy = |c: i64| c.clamp(0, f.h as i64 - 1);
    let x0 = i64::from(x) + ix as i64;
    let y0 = i64::from(y) + iy as i64;
    let at = |a: i64, b: i64| f.get(cx(a) as u32, cy(b) as u32);
    let a = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
    let b = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
    a * (1.0 - ty) + b * ty
}

/// Push's resampled moves bucketed on a world-anchored grid of the brush radius, so each cell
/// looks only at the moves within reach, always in the same order (bucket by bucket, each in
/// stroke order) wherever the cell is cooked. Only buckets holding moves are kept, so a long
/// drag costs memory for its moves, not for the square it spans.
struct Buckets {
    r: f32,
    cells: std::collections::HashMap<[i64; 2], Vec<u32>>,
}

impl Buckets {
    fn new(moves: &[([f32; 2], [f32; 2])], r: f32) -> Self {
        let mut cells: std::collections::HashMap<[i64; 2], Vec<u32>> =
            std::collections::HashMap::new();
        for (k, (p, _)) in moves.iter().enumerate() {
            let b = [(p[0] / r).floor() as i64, (p[1] / r).floor() as i64];
            cells.entry(b).or_default().push(k as u32);
        }
        Buckets { r, cells }
    }

    /// Call `visit` with every move in the buckets around world point `p` (all that can lie
    /// within one radius of it).
    fn each_near(&self, p: [f32; 2], mut visit: impl FnMut(usize)) {
        if self.cells.is_empty() {
            return;
        }
        let bx = (p[0] / self.r).floor() as i64;
        let by = (p[1] / self.r).floor() as i64;
        for j in by - 1..=by + 1 {
            for i in bx - 1..=bx + 1 {
                if let Some(items) = self.cells.get(&[i, j]) {
                    for &k in items {
                        visit(k as usize);
                    }
                }
            }
        }
    }
}

/// How far, in metres, a stroke reads the height round the cells it changes, on cells of
/// `cell_m`: Raise, Lower and Flatten only read each cell itself; Smooth reads its blur's
/// width; Push reads up to a radius back along the drag, plus the cell bilinear sampling
/// reaches.
pub fn stroke_reach_m(s: &SculptStroke, cell_m: f32) -> f32 {
    match s.tool {
        SculptTool::Raise | SculptTool::Lower | SculptTool::Flatten => 0.0,
        SculptTool::Smooth => {
            (SMOOTH_PASSES * smooth_half_px(s.radius_m, cell_m) + 1) as f32 * cell_m
        }
        SculptTool::Push => s.radius_m + 2.0 * cell_m,
    }
}

/// The halo, in metres, a tiled build must cook round the world rectangle `rect` (min x,
/// min y, max x, max y) for `strokes` to give exactly what the whole map gives there, on cells
/// of `cell_m`. Working back from the last stroke, each stroke that changes anything in the
/// region needed so far widens it by its reach; strokes elsewhere add nothing.
pub fn halo_m(strokes: &[SculptStroke], rect: [f32; 4], cell_m: f32) -> f32 {
    let mut grow = 0.0f32;
    for s in strokes.iter().rev() {
        let Some(b) = s.bounds() else { continue };
        let needed = [
            rect[0] - grow,
            rect[1] - grow,
            rect[2] + grow,
            rect[3] + grow,
        ];
        let touches =
            b[0] <= needed[2] && b[2] >= needed[0] && b[1] <= needed[3] && b[3] >= needed[1];
        if touches {
            grow += stroke_reach_m(s, cell_m);
        }
    }
    grow
}

#[cfg(test)]
mod tests;
