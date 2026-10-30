//! Paint Mask: brush strokes in world metres, rasterised to a mask (ADVANCED-PLAN phase 4).
//!
//! The mask is a function of world space. Each stroke is applied in order to the mask the
//! strokes before it made; within a stroke, a pixel's coverage is the largest any segment of
//! the polyline gives it (its distance to the segment through the brush profile), so it does
//! not depend on how densely the points were recorded. Every pixel is sampled at its centre's
//! world position, so a 505² preview and an 8129² build agree where they overlap, and the
//! arithmetic per pixel is fixed, so the same strokes give the same bytes on every run.
//!
//! [`StrokeSession`] applies a stroke one segment at a time while the brush moves, touching
//! only the patch under the new segment. It runs exactly the per-pixel arithmetic the node
//! does, so the mask it ends with is the node's, byte for byte.

use crate::shapes::node;
use crate::util::*;
use std::sync::Arc;
use tir_core::{
    CookCtx, CookError, DataKind, Extent, Falloff, Field, NodeImpl, NodeSchema, ParamSchema,
    ParamValue, Params, PinSchema, Registry, Stroke, StrokeMode, Unit, Value,
};

pub const PAINT_MASK: &str = "paint_mask";

/// The layer colours a Paint Mask can show in the viewport's Mask view (sRGB).
pub const PAINT_COLOURS: [(&str, [u8; 3]); 6] = [
    ("Yellow", [255, 217, 26]),
    ("Red", [235, 64, 52]),
    ("Green", [70, 200, 90]),
    ("Blue", [60, 140, 240]),
    ("Purple", [170, 90, 220]),
    ("Orange", [245, 140, 30]),
];

/// The Smooth brush blurs over this share of its radius.
pub const SMOOTH_SHARE: f32 = 0.35;

pub fn register(r: &mut Registry) {
    r.register(PaintMask);
}

/// The sRGB colour of a Paint Mask layer from its `colour` parameter.
pub fn layer_colour(params: &Params) -> [u8; 3] {
    let name = params.get("colour").map(ParamValue::as_str).unwrap_or("");
    PAINT_COLOURS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(PAINT_COLOURS[0].1, |(_, c)| *c)
}

node!(
    PaintMask,
    NodeSchema::new(
        PAINT_MASK,
        "Paint Mask",
        "Masks",
        "A mask you paint onto the terrain with a brush: select this node, then paint in the viewport."
    )
    .synonyms(&[
        "paint",
        "brush",
        "draw",
        "hand painted",
        "stencil",
        "selection",
        "layer"
    ])
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(ParamSchema::strokes(
        tir_core::action::STROKES_PARAM,
        "Strokes",
        "What you have painted, kept as brush paths in metres so it stays sharp at any size."
    ))
    .param(
        ParamSchema::text(
            "name",
            "Layer name",
            "A name for this painted layer, so several Paint Masks are easy to tell apart.",
            "Painted area"
        )
        .display_only()
    )
    .param(
        ParamSchema::enumeration(
            "colour",
            "Layer colour",
            "The colour this layer shows in the viewport while you paint it.",
            &PAINT_COLOURS.map(|(n, _)| n),
            0
        )
        .display_only()
    )
    .param(
        ParamSchema::float(
            "radius_m",
            "Brush radius",
            "How wide the brush is.",
            Unit::Metres,
            tir_core::strokes::MIN_RADIUS_M,
            2000.0,
            150.0
        )
        .log()
        .display_only()
    )
    .param(
        ParamSchema::float(
            "strength",
            "Brush strength",
            "How much one stroke paints, erases or smooths.",
            Unit::Ratio,
            0.0,
            1.0,
            1.0
        )
        .display_only()
    )
    .param(
        ParamSchema::enumeration(
            "falloff",
            "Brush edge",
            "How the brush fades towards its rim.",
            &Falloff::ALL.map(Falloff::label),
            0
        )
        .display_only()
    )
    .param(
        ParamSchema::float(
            "hardness",
            "Brush hardness",
            "How much of the brush is solid before its edge starts to fade.",
            Unit::Ratio,
            0.0,
            0.99,
            0.3
        )
        .display_only()
    ),
    |ctx, inputs, p| {
        let mut f = Field::new(ctx.w, ctx.h, ctx.extent);
        if let Some(list) = p
            .get(tir_core::action::STROKES_PARAM)
            .and_then(ParamValue::strokes)
        {
            for s in list.iter() {
                ctx.cancel.check()?;
                apply_stroke(&mut f, s);
            }
        }
        Ok(vec![mask(f)])
    }
);

/// Rasterise `strokes` over `extent` at `w` × `h`, as the node does.
pub fn rasterise(strokes: &[Stroke], w: u32, h: u32, extent: Extent) -> Field {
    let mut f = Field::new(w, h, extent);
    for s in strokes {
        apply_stroke(&mut f, s);
    }
    f
}

/// A pixel rectangle, `x0..x1` × `y0..y1` (ends exclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PxRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl PxRect {
    pub fn width(&self) -> u32 {
        self.x1 - self.x0
    }
    pub fn height(&self) -> u32 {
        self.y1 - self.y0
    }
    pub fn area(&self) -> usize {
        self.width() as usize * self.height() as usize
    }
    pub fn union(self, o: PxRect) -> PxRect {
        PxRect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
}

/// The pixels whose centres can lie inside the world box `b` (min x, min y, max x, max y),
/// clipped to the field; `None` when it misses the field.
pub fn rect_for(f: &Field, b: [f32; 4]) -> Option<PxRect> {
    let e = f.extent;
    let (sx, sy) = (e.size_m[0] / f.w as f32, e.size_m[1] / f.h as f32);
    let lo = |v: f32, o: f32, s: f32| ((v - o) / s - 0.5).floor();
    let hi = |v: f32, o: f32, s: f32| ((v - o) / s - 0.5).ceil() + 1.0;
    let x0 = lo(b[0], e.origin_m[0], sx).max(0.0);
    let y0 = lo(b[1], e.origin_m[1], sy).max(0.0);
    let x1 = hi(b[2], e.origin_m[0], sx).min(f.w as f32);
    let y1 = hi(b[3], e.origin_m[1], sy).min(f.h as f32);
    (x0 < x1 && y0 < y1).then_some(PxRect {
        x0: x0 as u32,
        y0: y0 as u32,
        x1: x1 as u32,
        y1: y1 as u32,
    })
}

/// The brush's weight at `t` = distance / radius (0 at and beyond the rim).
#[inline]
pub fn profile(t: f32, hardness: f32, falloff: Falloff) -> f32 {
    if t >= 1.0 {
        return 0.0;
    }
    if t <= hardness {
        return 1.0;
    }
    let u = (t - hardness) / (1.0 - hardness);
    match falloff {
        Falloff::Smooth => 1.0 - u * u * (3.0 - 2.0 * u),
        Falloff::Linear => 1.0 - u,
        Falloff::Sharp => (1.0 - u) * (1.0 - u),
    }
}

/// The segments a stroke is drawn from: a dot at its first point, then each pair in turn.
fn segments(points: &[[f32; 2]]) -> impl Iterator<Item = ([f32; 2], [f32; 2])> + '_ {
    points
        .first()
        .map(|p| (*p, *p))
        .into_iter()
        .chain(points.windows(2).map(|w| (w[0], w[1])))
}

/// World bounds of one segment drawn with radius `r`.
fn segment_bounds(a: [f32; 2], b: [f32; 2], r: f32) -> [f32; 4] {
    [
        a[0].min(b[0]) - r,
        a[1].min(b[1]) - r,
        a[0].max(b[0]) + r,
        a[1].max(b[1]) + r,
    ]
}

/// Coverage of segment `a`–`b` at the pixel centre `p`: the brush profile at its distance.
#[inline]
fn segment_coverage(p: [f32; 2], a: [f32; 2], b: [f32; 2], s: &Stroke) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (cx, cy) = (a[0] + t * dx, a[1] + t * dy);
    let d = ((p[0] - cx) * (p[0] - cx) + (p[1] - cy) * (p[1] - cy)).sqrt();
    s.strength * profile(d / s.radius_m, s.hardness, s.falloff)
}

/// Raise `cov` (laid over `area` of field `f`) to segment `a`–`b`'s coverage within `r`, the
/// segment's own pixels clipped to `area`.
fn cover_segment(
    f: &Field,
    cov: &mut [f32],
    area: PxRect,
    r: PxRect,
    a: [f32; 2],
    b: [f32; 2],
    s: &Stroke,
) {
    use rayon::prelude::*;
    let x0 = r.x0.max(area.x0);
    let x1 = r.x1.min(area.x1);
    let y0 = r.y0.max(area.y0);
    let y1 = r.y1.min(area.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let aw = area.width() as usize;
    let row = |(y, line): (usize, &mut [f32])| {
        let y = y as u32 + area.y0;
        if y < y0 || y >= y1 {
            return;
        }
        for x in x0..x1 {
            let p = f.extent.world_at(x, y, f.w, f.h);
            let c = segment_coverage(p, a, b, s);
            let v = &mut line[(x - area.x0) as usize];
            if c > *v {
                *v = c;
            }
        }
    };
    if (x1 - x0) as usize * (y1 - y0) as usize > 1 << 15 {
        cov.par_chunks_mut(aw).enumerate().for_each(row);
    } else {
        cov.chunks_mut(aw).enumerate().for_each(row);
    }
}

/// The Smooth brush's blur radius in pixels on field `f`.
fn blur_px(f: &Field, s: &Stroke) -> u32 {
    let mpp = f.extent.size_m[0] / f.w as f32;
    ((s.radius_m * SMOOTH_SHARE / mpp).round() as u32).clamp(1, 256)
}

/// A tent blur of `f` with radius `k` pixels over `r`, edges clamped. Each value is a direct,
/// fixed-order sum over its own neighbourhood, so it is the same whichever rectangle asked
/// for it (the patch path and the node agree to the bit).
pub fn blur_rect(f: &Field, r: PxRect, k: u32) -> Vec<f32> {
    use rayon::prelude::*;
    let k = k as i64;
    let norm = 1.0 / ((k + 1) * (k + 1)) as f32;
    let ry0 = (r.y0 as i64 - k).max(0) as u32;
    let ry1 = ((r.y1 as i64 + k) as u32).min(f.h);
    let rw = r.width() as usize;
    // Horizontal pass over the rows the vertical pass reads.
    let mut hrows = vec![0.0f32; rw * (ry1 - ry0) as usize];
    // Rows are independent and each value is summed in the same order, so running them in
    // parallel gives the same bytes.
    hrows
        .par_chunks_mut(rw)
        .enumerate()
        .for_each(|(row, line)| {
            let y = ry0 as i64 + row as i64;
            for (i, v) in line.iter_mut().enumerate() {
                let x = r.x0 as i64 + i as i64;
                let mut sum = 0.0f32;
                for d in -k..=k {
                    sum += (k + 1 - d.abs()) as f32 * f.get_clamped(x + d, y);
                }
                *v = sum * norm;
            }
        });
    let mut out = vec![0.0f32; r.area()];
    out.par_chunks_mut(rw).enumerate().for_each(|(row, line)| {
        let y = r.y0 as i64 + row as i64;
        for (i, v) in line.iter_mut().enumerate() {
            let mut sum = 0.0f32;
            for d in -k..=k {
                let yy = (y + d).clamp(ry0 as i64, ry1 as i64 - 1) - ry0 as i64;
                sum += (k + 1 - d.abs()) as f32 * hrows[yy as usize * rw + i];
            }
            *v = sum * norm;
        }
    });
    out
}

/// One pixel of a stroke: the mask before it (`base`), its coverage and, for Smooth, the
/// blurred mask before it.
#[inline]
fn compose(mode: StrokeMode, base: f32, cov: f32, blur: f32) -> f32 {
    match mode {
        StrokeMode::Paint => base + (1.0 - base) * cov,
        StrokeMode::Erase => base * (1.0 - cov),
        StrokeMode::Smooth => base + (blur - base) * cov,
    }
    .clamp(0.0, 1.0)
}

/// The stroke's result over `r`, row by row: `compose(base, cov, blur)` with `cov` laid over
/// `area`, and whether any pixel differs from `base`.
fn stroke_values(
    base: &Field,
    cov: &[f32],
    area: PxRect,
    r: PxRect,
    mode: StrokeMode,
    k: u32,
) -> (Vec<f32>, bool) {
    let blur = (mode == StrokeMode::Smooth).then(|| blur_rect(base, r, k));
    let mut out = Vec::with_capacity(r.area());
    let mut changed = false;
    let aw = area.width() as usize;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let b = base.get(x, y);
            let c = cov[(y - area.y0) as usize * aw + (x - area.x0) as usize];
            let bl = blur.as_ref().map_or(0.0, |v| v[out.len()]);
            let v = compose(mode, b, c, bl);
            changed |= v.to_bits() != b.to_bits();
            out.push(v);
        }
    }
    (out, changed)
}

/// Copy `values` (laid over `r`, row by row) into `f`.
fn write_rect(f: &mut Field, r: PxRect, values: &[f32]) {
    let rw = r.width() as usize;
    for (row, y) in (r.y0..r.y1).enumerate() {
        let i = (y * f.w + r.x0) as usize;
        f.data[i..i + rw].copy_from_slice(&values[row * rw..(row + 1) * rw]);
    }
}

/// Apply one stroke to `f` (the mask the strokes before it made).
pub fn apply_stroke(f: &mut Field, s: &Stroke) {
    let Some(area) = s.bounds().and_then(|b| rect_for(f, b)) else {
        return;
    };
    let mut cov = vec![0.0f32; area.area()];
    for (a, b) in segments(&s.points) {
        if let Some(r) = rect_for(f, segment_bounds(a, b, s.radius_m)) {
            cover_segment(f, &mut cov, area, r, a, b, s);
        }
    }
    let (values, _) = stroke_values(f, &cov, area, area, s.mode, blur_px(f, s));
    write_rect(f, area, &values);
}

/// A stroke being painted: applied segment by segment over the mask before it, touching only
/// the patch each new segment covers.
pub struct StrokeSession {
    stroke: Stroke,
    base: Arc<Field>,
    out: Arc<Field>,
    /// Coverage over the whole field.
    cov: Vec<f32>,
    changed: bool,
}

impl StrokeSession {
    /// Start painting with `brush` (its points are ignored) over `base`, the mask before it.
    pub fn new(base: Arc<Field>, brush: Stroke) -> Self {
        let n = base.data.len();
        StrokeSession {
            stroke: Stroke {
                points: vec![],
                ..brush
            }
            .sanitised(),
            out: base.clone(),
            base,
            cov: vec![0.0; n],
            changed: false,
        }
    }

    /// Add a point (world metres). Returns the pixels that were recomputed, if any.
    pub fn push(&mut self, p: [f32; 2]) -> Option<PxRect> {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return None;
        }
        let a = *self.stroke.points.last().unwrap_or(&p);
        self.stroke.points.push(p);
        let full = PxRect {
            x0: 0,
            y0: 0,
            x1: self.base.w,
            y1: self.base.h,
        };
        let r = rect_for(&self.base, segment_bounds(a, p, self.stroke.radius_m))?;
        let s = &self.stroke;
        // The first point is the dot that starts the stroke, as in `segments`.
        cover_segment(&self.base, &mut self.cov, full, r, a, p, s);
        let k = blur_px(&self.base, s);
        let (values, changed) = stroke_values(&self.base, &self.cov, full, r, s.mode, k);
        write_rect(Arc::make_mut(&mut self.out), r, &values);
        self.changed |= changed;
        Some(r)
    }

    /// The mask with the stroke so far.
    pub fn field(&self) -> &Arc<Field> {
        &self.out
    }

    pub fn stroke(&self) -> &Stroke {
        &self.stroke
    }

    /// True when the stroke has changed any pixel of the mask so far.
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// The finished stroke and the mask with it.
    pub fn finish(self) -> (Stroke, Arc<Field>) {
        (self.stroke, self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, StrokeList};

    fn brush(mode: StrokeMode, r: f32, points: &[[f32; 2]]) -> Stroke {
        Stroke {
            mode,
            radius_m: r,
            strength: 1.0,
            hardness: 0.3,
            falloff: Falloff::Smooth,
            points: points.to_vec(),
        }
    }

    fn s_curve() -> Vec<Stroke> {
        let pts: Vec<[f32; 2]> = (0..40)
            .map(|i| {
                let t = i as f32 / 39.0;
                [
                    400.0 + 3200.0 * t,
                    2000.0 + 900.0 * (t * std::f32::consts::TAU).sin(),
                ]
            })
            .collect();
        vec![
            brush(StrokeMode::Paint, 260.0, &pts),
            brush(StrokeMode::Paint, 400.0, &[[1000.0, 3300.0]]),
            Stroke {
                strength: 0.8,
                ..brush(
                    StrokeMode::Erase,
                    150.0,
                    &[[1500.0, 1800.0], [2600.0, 2300.0]],
                )
            },
            brush(
                StrokeMode::Smooth,
                300.0,
                &[[2500.0, 1500.0], [3200.0, 2600.0]],
            ),
        ]
    }

    fn bits(f: &Field) -> Vec<u32> {
        f.data.iter().map(|v| v.to_bits()).collect()
    }

    #[test]
    fn the_same_strokes_give_the_same_bytes_every_time() {
        let e = Extent::square(4096.0);
        let a = rasterise(&s_curve(), 300, 300, e);
        for _ in 0..3 {
            assert_eq!(bits(&rasterise(&s_curve(), 300, 300, e)), bits(&a));
        }
        assert!(a.data.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(a.data.contains(&1.0), "the solid centre paints white");
    }

    /// Mean and worst difference of `lo` from `hi` sampled at `lo`'s pixel centres.
    fn compare(lo: &Field, hi: &Field) -> (f32, f32) {
        let (mut sum, mut worst) = (0.0f32, 0.0f32);
        for y in 0..lo.h {
            for x in 0..lo.w {
                let p = lo.extent.world_at(x, y, lo.w, lo.h);
                let d = (lo.get(x, y) - hi.sample_world(p[0], p[1])).abs();
                sum += d;
                worst = worst.max(d);
            }
        }
        (sum / (lo.w * lo.h) as f32, worst)
    }

    #[test]
    fn a_505_preview_matches_a_2017_build_where_they_overlap() {
        let e = Extent::square(4096.0);
        let lo = rasterise(&s_curve(), 505, 505, e);
        let hi = rasterise(&s_curve(), 2017, 2017, e);
        let (mean, worst) = compare(&lo, &hi);
        assert!(mean < 0.002, "mean {mean}");
        assert!(worst < 0.08, "worst {worst}");
        // Paint and erase are functions of world position alone: where two grids share a
        // pixel centre (coarse pixel x and fine pixel 3x + 1), they give the same number.
        let paint = &s_curve()[..2];
        let c = rasterise(paint, 100, 100, e);
        let f = rasterise(paint, 300, 300, e);
        for y in 0..100 {
            for x in 0..100 {
                let d = (c.get(x, y) - f.get(3 * x + 1, 3 * y + 1)).abs();
                assert!(d < 1e-4, "({x}, {y}) differs by {d}");
            }
        }
    }

    #[test]
    fn a_tile_of_the_world_matches_the_whole_where_they_overlap() {
        let whole = rasterise(&s_curve(), 512, 512, Extent::square(4096.0));
        let tile = Extent {
            origin_m: [1024.0, 1024.0],
            size_m: [2048.0, 2048.0],
        };
        let part = rasterise(&s_curve(), 256, 256, tile);
        for y in 0..256 {
            for x in 0..256 {
                let d = (part.get(x, y) - whole.get(x + 128, y + 128)).abs();
                // Smooth reads clamped edges at the tile border, so allow a little there.
                assert!(d < 0.05, "({x}, {y}) differs by {d}");
            }
        }
        let (mean, _) = compare(&part, &whole);
        assert!(mean < 1e-3, "mean {mean}");
    }

    #[test]
    fn erase_takes_paint_away_and_smooth_softens_an_edge() {
        let e = Extent::square(1000.0);
        let paint = brush(StrokeMode::Paint, 200.0, &[[500.0, 500.0]]);
        let painted = rasterise(std::slice::from_ref(&paint), 100, 100, e);
        assert_eq!(painted.get(50, 50), 1.0);
        // A wider, harder eraser is solid everywhere the paint reached.
        let eraser = Stroke {
            hardness: 0.8,
            ..brush(StrokeMode::Erase, 260.0, &[[500.0, 500.0]])
        };
        let erased = rasterise(&[paint.clone(), eraser], 100, 100, e);
        assert!(
            erased.data.iter().all(|v| *v == 0.0),
            "a full-strength erase clears it"
        );
        let half = Stroke {
            strength: 0.5,
            ..brush(StrokeMode::Erase, 200.0, &[[500.0, 500.0]])
        };
        let halved = rasterise(&[paint.clone(), half], 100, 100, e);
        assert!((halved.get(50, 50) - 0.5).abs() < 1e-6);
        // A hard-edged square of paint, then Smooth across its edge.
        let hard = Stroke {
            hardness: 0.99,
            falloff: Falloff::Linear,
            ..brush(StrokeMode::Paint, 200.0, &[[300.0, 500.0], [700.0, 500.0]])
        };
        let edge = rasterise(std::slice::from_ref(&hard), 100, 100, e);
        let smooth = brush(StrokeMode::Smooth, 150.0, &[[500.0, 700.0]]);
        let soft = rasterise(&[hard, smooth], 100, 100, e);
        let jump = |f: &Field| {
            (60..80)
                .map(|y| (f.get(50, y) - f.get(50, y + 1)).abs())
                .fold(0.0f32, f32::max)
        };
        assert!(
            jump(&soft) < jump(&edge) * 0.6,
            "{} vs {}",
            jump(&soft),
            jump(&edge)
        );
        // Smooth never adds paint where there was none nearby.
        assert_eq!(soft.get(5, 5), 0.0);
    }

    #[test]
    fn painting_point_by_point_gives_the_nodes_mask_exactly() {
        let e = Extent::square(4096.0);
        let strokes = s_curve();
        for res in [97, 256] {
            let mut base = Arc::new(Field::new(res, res, e));
            for s in &strokes {
                let mut session = StrokeSession::new(base.clone(), s.clone());
                for p in &s.points {
                    session.push(*p);
                }
                assert!(session.changed());
                let (done, f) = session.finish();
                assert_eq!(&done, s);
                base = f;
            }
            assert_eq!(
                bits(&base),
                bits(&rasterise(&strokes, res, res, e)),
                "{res}"
            );
        }
    }

    /// What one frame of painting costs on the CPU at the 1009² preview: one new segment
    /// rasterised into its patch. Run with `cargo test --release -p tir-nodes brush_frame_cost
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn brush_frame_cost_at_1009() {
        let e = Extent::square(4096.0);
        let res = 1009;
        let t0 = std::time::Instant::now();
        let many: Vec<Stroke> = (0..50).flat_map(|_| s_curve()).collect();
        let base = Arc::new(rasterise(&many, res, res, e));
        eprintln!(
            "rasterise {} strokes at {res}²: {:.1} ms",
            many.len(),
            t0.elapsed().as_secs_f64() * 1e3
        );
        for (mode, r) in [
            (StrokeMode::Paint, 150.0),
            (StrokeMode::Paint, 600.0),
            (StrokeMode::Smooth, 150.0),
            (StrokeMode::Smooth, 600.0),
        ] {
            let mut s = StrokeSession::new(base.clone(), brush(mode, r, &[]));
            let n = 200;
            let t0 = std::time::Instant::now();
            for i in 0..n {
                // Points spaced as the brush records them: a fifth of the radius apart.
                let t = i as f32 * r * 0.2;
                s.push([500.0 + t % 3000.0, 2000.0 + (t * 0.01).sin() * 800.0]);
            }
            let per = t0.elapsed().as_secs_f64() * 1e3 / n as f64;
            eprintln!("{mode:?} r {r} m: {per:.3} ms per new point");
        }
    }

    #[test]
    fn erasing_nothing_changes_nothing() {
        let base = Arc::new(Field::new(64, 64, Extent::square(1000.0)));
        let mut s = StrokeSession::new(base, brush(StrokeMode::Erase, 100.0, &[]));
        s.push([500.0, 500.0]);
        s.push([600.0, 520.0]);
        assert!(!s.changed());
    }

    #[test]
    fn the_node_cooks_its_strokes_and_ignores_brush_settings() {
        let reg = crate::registry();
        let imp = reg.get(PAINT_MASK).unwrap();
        let schema = imp.schema();
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 128,
            h: 128,
            extent: Extent::square(4096.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = schema.default_params();
        let empty = imp.cook(&ctx, &[], &p).unwrap();
        assert!(empty[0].field().unwrap().data.iter().all(|v| *v == 0.0));
        p.insert(
            "strokes".into(),
            ParamValue::Strokes(StrokeList::new(s_curve())),
        );
        let a = imp.cook(&ctx, &[], &p).unwrap();
        assert_eq!(
            bits(a[0].field().unwrap()),
            bits(&rasterise(&s_curve(), 128, 128, ctx.extent))
        );
        let display: Vec<_> = schema
            .params
            .iter()
            .filter(|p| p.display_only)
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(
            display,
            [
                "name", "colour", "radius_m", "strength", "falloff", "hardness"
            ]
        );
        p.insert("radius_m".into(), ParamValue::Float(10.0));
        let b = imp.cook(&ctx, &[], &p).unwrap();
        assert_eq!(bits(a[0].field().unwrap()), bits(b[0].field().unwrap()));
        assert_eq!(layer_colour(&p), PAINT_COLOURS[0].1);
    }
}
