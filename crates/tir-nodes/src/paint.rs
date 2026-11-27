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
    CancelToken, CookCtx, CookError, DataKind, Extent, Falloff, Field, NodeImpl, NodeSchema,
    ParamSchema, ParamValue, Params, PinSchema, Registry, Stroke, StrokeMode, Value,
};

pub const PAINT_MASK: &str = "paint_mask";

/// The layer colours a Paint Mask can use for its brush ring and its Outliner swatch (sRGB);
/// the painted mask itself shows in grey.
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
        "A mask you paint onto the terrain with a brush: right-click it and choose Paint, then drag on the terrain. Wire a mask or picture into Base to paint over it."
    )
    .synonyms(&[
        "paint",
        "brush",
        "draw",
        "hand painted",
        "stencil",
        "selection",
        "layer",
        "draw mask",
        "hand drawn"
    ])
    .input(PinSchema::optional("base", DataKind::Mask))
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(ParamSchema::strokes(
        tir_core::action::STROKES_PARAM,
        "Strokes",
        "What you have painted, kept as brush paths in metres so it stays sharp at any size."
    ).key())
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
            "The colour of this layer's brush ring and its swatch in the Outliner, to tell layers apart. The painted mask itself shows in grey.",
            &PAINT_COLOURS.map(|(n, _)| n),
            0
        )
        .display_only()
        .key()
    ),
    |ctx, inputs, p| {
        let strokes = p
            .get(tir_core::action::STROKES_PARAM)
            .and_then(ParamValue::strokes)
            .map_or(&[][..], |l| l.0.as_slice());
        let start = match inputs.first().and_then(Option::as_ref).and_then(Value::field) {
            Some(b) => Field {
                extent: ctx.extent,
                ..fit(ctx, b).map(|v| v.clamp(0.0, 1.0))
            },
            None => Field::new(ctx.w, ctx.h, ctx.extent),
        };
        Ok(vec![mask(rasterise_over(start, strokes, ctx.cancel)?)])
    }
);

/// Rasterise `strokes` over `extent` at `w` × `h`, as the node does.
pub fn rasterise(strokes: &[Stroke], w: u32, h: u32, extent: Extent) -> Field {
    rasterise_cancellable(strokes, w, h, extent, &CancelToken::new())
        .expect("a fresh token is never cancelled")
}

/// [`rasterise`], checking `cancel` between strokes.
pub fn rasterise_cancellable(
    strokes: &[Stroke],
    w: u32,
    h: u32,
    extent: Extent,
    cancel: &CancelToken,
) -> Result<Field, CookError> {
    rasterise_over(Field::new(w, h, extent), strokes, cancel)
}

/// Apply `strokes` in order over `base` (the mask wired into Base, or black), checking
/// `cancel` between strokes.
pub fn rasterise_over(
    mut f: Field,
    strokes: &[Stroke],
    cancel: &CancelToken,
) -> Result<Field, CookError> {
    for s in strokes {
        cancel.check()?;
        apply_stroke(&mut f, s);
    }
    Ok(f)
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
    /// The whole of field `f`.
    pub fn of(f: &Field) -> PxRect {
        PxRect {
            x0: 0,
            y0: 0,
            x1: f.w,
            y1: f.h,
        }
    }
    /// Grown by `d` pixels on every side, clipped to a `w` × `h` field.
    fn grown(self, d: u32, w: u32, h: u32) -> PxRect {
        PxRect {
            x0: self.x0.saturating_sub(d),
            y0: self.y0.saturating_sub(d),
            x1: self.x1.saturating_add(d).min(w),
            y1: self.y1.saturating_add(d).min(h),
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

/// World bounds of one segment drawn with radius `r`.
pub(crate) fn segment_bounds(a: [f32; 2], b: [f32; 2], r: f32) -> [f32; 4] {
    [
        a[0].min(b[0]) - r,
        a[1].min(b[1]) - r,
        a[0].max(b[0]) + r,
        a[1].max(b[1]) + r,
    ]
}

/// The brush a coverage is worked out with: a Paint Mask stroke's, or a Sculpt stroke's with
/// strength 1 (a sculpt tool applies its own strength or amount to the coverage).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Brush {
    pub radius_m: f32,
    pub strength: f32,
    pub hardness: f32,
    pub falloff: Falloff,
}

impl From<&Stroke> for Brush {
    fn from(s: &Stroke) -> Self {
        Brush {
            radius_m: s.radius_m,
            strength: s.strength,
            hardness: s.hardness,
            falloff: s.falloff,
        }
    }
}

/// Coverage of segment `a`–`b` at the pixel centre `p`: the brush profile at its distance.
#[inline]
fn segment_coverage(p: [f32; 2], a: [f32; 2], b: [f32; 2], s: &Brush) -> f32 {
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
    s: &Brush,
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
    let rows = &mut cov[(y0 - area.y0) as usize * aw..(y1 - area.y0) as usize * aw];
    rows.par_chunks_mut(aw).enumerate().for_each(|(row, line)| {
        let y = y0 + row as u32;
        for x in x0..x1 {
            let v = &mut line[(x - area.x0) as usize];
            if *v >= s.strength {
                continue;
            }
            let c = segment_coverage(f.extent.world_at(x, y, f.w, f.h), a, b, s);
            if c > *v {
                *v = c;
            }
        }
    });
}

/// Mask values are blurred as whole numbers in steps of 1 / `QUANT`: integer sums are exact
/// whatever order they are added in, so a blurred pixel is the same number whichever region
/// was blurred to get it, and the sliding windows cost the same at any blur width.
const QUANT: u32 = 1 << 16;
/// The widest box blur, in pixels each side: wider than any field the app makes, so in
/// practice there is no cap.
pub(crate) const MAX_HALF_PX: u32 = 30_000;

/// Half the width, in pixels, of each of the Smooth brush's two box blurs on field `f`: the
/// two together spread over `SMOOTH_SHARE` of the radius, in metres, at any resolution.
fn blur_half_px(f: &Field, s: &Stroke) -> u32 {
    let mpp = f.extent.size_m[0] / f.w as f32;
    ((0.5 * SMOOTH_SHARE * s.radius_m / mpp).round() as u32).clamp(1, MAX_HALF_PX)
}

/// One box blur of half-width `h` over `out`, from `src` laid over `src_rect` (which must hold
/// `out` grown by `h`, clipped to the `fw` × `fh` field). At the edges it averages only the
/// pixels inside the field. Whole numbers in, rounded whole numbers out.
/// Sums are `i64`, so any value a quantised mask or height holds fits; the average is rounded
/// half up.
fn box_pass(src: &[i64], src_rect: PxRect, out: PxRect, h: u32, fw: u32, fh: u32) -> Vec<i64> {
    use rayon::prelude::*;
    let rows = out.grown(h, fw, fh);
    let (sw, ow) = (src_rect.width() as usize, out.width() as usize);
    let span = |c: u32, n: u32| (c.saturating_sub(h), (c + h).min(n - 1));
    // Horizontal sums over a sliding window, row by row.
    let mut hsum = vec![0i64; ow * rows.height() as usize];
    hsum.par_chunks_mut(ow).enumerate().for_each(|(i, line)| {
        let y = rows.y0 + i as u32;
        let row = &src[(y - src_rect.y0) as usize * sw..][..sw];
        let at = |x: u32| row[(x - src_rect.x0) as usize];
        let (lo, hi) = span(out.x0, fw);
        let mut sum: i64 = (lo..=hi).map(at).sum();
        for (j, v) in line.iter_mut().enumerate() {
            let x = out.x0 + j as u32;
            *v = sum;
            if x + 1 == out.x1 {
                break;
            }
            if x >= h {
                sum -= at(x - h);
            }
            if x + h + 1 < fw {
                sum += at(x + h + 1);
            }
        }
    });
    // Vertical sums over a sliding window, then the average over the pixels counted.
    let hrow = |y: u32| &hsum[(y - rows.y0) as usize * ow..][..ow];
    let (lo, hi) = span(out.y0, fh);
    let mut acc = vec![0i64; ow];
    for y in lo..=hi {
        for (a, v) in acc.iter_mut().zip(hrow(y)) {
            *a += *v;
        }
    }
    let cols: Vec<i64> = (out.x0..out.x1)
        .map(|x| {
            let (l, r) = span(x, fw);
            i64::from(r - l + 1)
        })
        .collect();
    let mut res = Vec::with_capacity(out.area());
    for y in out.y0..out.y1 {
        let (l, r) = span(y, fh);
        let cy = i64::from(r - l + 1);
        for (a, cx) in acc.iter().zip(&cols) {
            let n = cx * cy;
            res.push((a + n / 2).div_euclid(n));
        }
        if y + 1 == out.y1 {
            break;
        }
        if y >= h {
            for (a, v) in acc.iter_mut().zip(hrow(y - h)) {
                *a -= *v;
            }
        }
        if y + h + 1 < fh {
            for (a, v) in acc.iter_mut().zip(hrow(y + h + 1)) {
                *a += *v;
            }
        }
    }
    res
}

/// `passes` box blurs of half-width `h` over `r` of a `fw` × `fh` field whose whole-number
/// values `value(x, y)` gives, at a cost per pixel that does not grow with `h`. Every result
/// is exact integer arithmetic on its own neighbourhood, so it is the same whichever
/// rectangle asked for it (and whichever tile of a larger map, away from the tile's edge).
pub(crate) fn box_blur(
    fw: u32,
    fh: u32,
    r: PxRect,
    h: u32,
    passes: u32,
    value: impl Fn(u32, u32) -> i64,
) -> Vec<i64> {
    let mut rect = r.grown(passes * h, fw, fh);
    let mut q = Vec::with_capacity(rect.area());
    for y in rect.y0..rect.y1 {
        for x in rect.x0..rect.x1 {
            q.push(value(x, y));
        }
    }
    for k in (0..passes).rev() {
        let out = r.grown(k * h, fw, fh);
        q = box_pass(&q, rect, out, h, fw, fh);
        rect = out;
    }
    q
}

/// The Smooth brush's blur of `f` over `r`: two box blurs of half-width `h` (a tent of
/// half-width 2h), at a cost per pixel that does not grow with `h`. Every value is exact
/// integer arithmetic on its own neighbourhood, so it is the same whichever rectangle asked
/// for it: the brush's patches and the node agree to the bit.
pub fn blur_rect(f: &Field, r: PxRect, h: u32) -> Vec<f32> {
    box_blur(f.w, f.h, r, h, 2, |x, y| {
        (f.get(x, y).clamp(0.0, 1.0) * QUANT as f32).round() as i64
    })
    .into_iter()
    .map(|v| v as f32 / QUANT as f32)
    .collect()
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

/// The coverage over `area` of field `f` of a polyline drawn as `segments` with `brush`: at
/// each pixel, the largest any segment gives, so it does not depend on how densely the points
/// were recorded.
pub(crate) fn coverage(
    f: &Field,
    area: PxRect,
    segments: impl Iterator<Item = ([f32; 2], [f32; 2])>,
    brush: &Brush,
) -> Vec<f32> {
    let mut cov = vec![0.0f32; area.area()];
    for (a, b) in segments {
        if let Some(r) = rect_for(f, segment_bounds(a, b, brush.radius_m)) {
            cover_segment(f, &mut cov, area, r, a, b, brush);
        }
    }
    cov
}

/// Apply one stroke to `f` (the mask the strokes before it made).
pub fn apply_stroke(f: &mut Field, s: &Stroke) {
    let Some(area) = s.bounds().and_then(|b| rect_for(f, b)) else {
        return;
    };
    let cov = coverage(f, area, s.segments(), &Brush::from(s));
    let blur = (s.mode == StrokeMode::Smooth).then(|| blur_rect(f, area, blur_half_px(f, s)));
    let aw = area.width() as usize;
    for y in area.y0..area.y1 {
        for x in area.x0..area.x1 {
            let k = (y - area.y0) as usize * aw + (x - area.x0) as usize;
            let i = (y * f.w + x) as usize;
            let bl = blur.as_ref().map_or(0.0, |v| v[k]);
            f.data[i] = compose(s.mode, f.data[i], cov[k], bl);
        }
    }
}

/// A stroke being painted: applied segment by segment over the mask before it. Each new point
/// recomputes only the pixels its segment covers more than before.
pub struct StrokeSession {
    stroke: Stroke,
    base: Arc<Field>,
    out: Arc<Field>,
    /// Coverage over the whole field.
    cov: Vec<f32>,
    /// Smooth: the blurred mask before the stroke, over the whole field (made once).
    blur: Option<Vec<f32>>,
    changed: bool,
    /// The next point starts a new polyline.
    new_line: bool,
}

impl StrokeSession {
    /// Start painting with `brush` (its points are ignored) over `base`, the mask before it.
    pub fn new(base: Arc<Field>, brush: Stroke) -> Self {
        let stroke = Stroke {
            points: vec![],
            breaks: vec![],
            ..brush
        }
        .sanitised();
        let blur = (stroke.mode == StrokeMode::Smooth)
            .then(|| blur_rect(&base, PxRect::of(&base), blur_half_px(&base, &stroke)));
        StrokeSession {
            cov: vec![0.0; base.data.len()],
            out: base.clone(),
            base,
            blur,
            stroke,
            changed: false,
            new_line: false,
        }
    }

    /// The brush left the terrain: the next point starts a new polyline, with nothing painted
    /// across the gap.
    pub fn break_line(&mut self) {
        self.new_line = !self.stroke.points.is_empty();
    }

    /// Add a point (world metres). Returns the bounds of the pixels that changed, if any.
    pub fn push(&mut self, p: [f32; 2]) -> Option<PxRect> {
        use rayon::prelude::*;
        if !(p[0].is_finite() && p[1].is_finite()) {
            return None;
        }
        let s = &mut self.stroke;
        let a = match s.points.last() {
            Some(l) if !self.new_line => *l,
            // The dot that starts a polyline, as in `Stroke::segments`.
            _ => p,
        };
        if self.new_line {
            s.breaks.push(s.points.len() as u32);
            self.new_line = false;
        }
        s.points.push(p);
        let s = &self.stroke;
        let brush = Brush::from(s);
        let base = &*self.base;
        let r = rect_for(base, segment_bounds(a, p, s.radius_m))?;
        let w = base.w as usize;
        let out = Arc::make_mut(&mut self.out);
        let span = (r.y0 as usize * w)..(r.y1 as usize * w);
        let blur = self.blur.as_deref();
        // Per row: the first and last column that changed. Coverage only rises, so a pixel
        // that changes now differs from the mask before the stroke.
        let changed: Vec<Option<(u32, u32)>> = self.cov[span.clone()]
            .par_chunks_mut(w)
            .zip(out.data[span].par_chunks_mut(w))
            .enumerate()
            .map(|(row, (cov, line))| {
                let y = r.y0 + row as u32;
                let mut hit: Option<(u32, u32)> = None;
                for x in r.x0..r.x1 {
                    let xi = x as usize;
                    if cov[xi] >= s.strength {
                        continue;
                    }
                    let c =
                        segment_coverage(base.extent.world_at(x, y, base.w, base.h), a, p, &brush);
                    if c <= cov[xi] {
                        continue;
                    }
                    cov[xi] = c;
                    let i = y as usize * w + xi;
                    let v = compose(s.mode, base.data[i], c, blur.map_or(0.0, |bl| bl[i]));
                    if v.to_bits() != line[xi].to_bits() {
                        line[xi] = v;
                        hit = Some(hit.map_or((x, x), |(l, h)| (l.min(x), h.max(x))));
                    }
                }
                hit
            })
            .collect();
        let mut bounds: Option<PxRect> = None;
        for (row, hit) in changed.into_iter().enumerate() {
            if let Some((l, h)) = hit {
                let y = r.y0 + row as u32;
                let b = bounds.get_or_insert(PxRect {
                    x0: l,
                    y0: y,
                    x1: h + 1,
                    y1: y + 1,
                });
                b.x0 = b.x0.min(l);
                b.x1 = b.x1.max(h + 1);
                b.y1 = y + 1;
            }
        }
        self.changed |= bounds.is_some();
        bounds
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
    use tir_core::StrokeList;

    fn brush(mode: StrokeMode, r: f32, points: &[[f32; 2]]) -> Stroke {
        Stroke {
            mode,
            radius_m: r,
            strength: 1.0,
            hardness: 0.3,
            falloff: Falloff::Smooth,
            points: points.to_vec(),
            breaks: vec![],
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
            // Two polylines: the brush left the terrain between the second and third points.
            Stroke {
                breaks: vec![2],
                ..brush(
                    StrokeMode::Paint,
                    120.0,
                    &[
                        [600.0, 600.0],
                        [900.0, 700.0],
                        [2500.0, 3500.0],
                        [2800.0, 3600.0],
                    ],
                )
            },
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
                for (i, p) in s.points.iter().enumerate() {
                    if s.breaks.contains(&(i as u32)) {
                        session.break_line();
                    }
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
            (StrokeMode::Paint, 2000.0),
            (StrokeMode::Smooth, 150.0),
            (StrokeMode::Smooth, 600.0),
            (StrokeMode::Smooth, 2000.0),
        ] {
            let (start, per) = point_cost(&base, mode, r);
            eprintln!("{mode:?} r {r} m: start {start:.2} ms, {per:.3} ms per new point");
        }
    }

    /// The points the timing tests paint with brush radius `r`, spaced as the brush records
    /// them: a fifth of the radius apart.
    fn timing_points(r: f32) -> Vec<[f32; 2]> {
        (0..60)
            .map(|i| {
                let t = i as f32 * r * 0.2;
                [500.0 + t % 3000.0, 2000.0 + (t * 0.01).sin() * 800.0]
            })
            .collect()
    }

    /// Milliseconds to start a stroke over `base` and, on average, to add each point.
    fn point_cost(base: &Arc<Field>, mode: StrokeMode, r: f32) -> (f64, f64) {
        let t0 = std::time::Instant::now();
        let mut s = StrokeSession::new(base.clone(), brush(mode, r, &[]));
        let start = t0.elapsed().as_secs_f64() * 1e3;
        let pts = timing_points(r);
        let t0 = std::time::Instant::now();
        for &p in &pts {
            s.push(p);
        }
        (start, t0.elapsed().as_secs_f64() * 1e3 / pts.len() as f64)
    }

    /// Pixels `StrokeSession::push` looks at, on average, for each of the timing points: the
    /// bounds of each new segment. A wider brush looks at more of them (about 15 times as many
    /// for r 2000 m as for r 500 m at 1009²), so its points cost more by that much.
    fn scanned_px(f: &Field, r: f32) -> f64 {
        let pts = timing_points(r);
        let total: usize = (0..pts.len())
            .filter_map(|i| rect_for(f, segment_bounds(pts[i.saturating_sub(1)], pts[i], r)))
            .map(|b| b.area())
            .sum();
        total as f64 / pts.len() as f64
    }

    /// The largest Smooth brush at the 1009² preview costs no more than a quarter-size one for
    /// the work it has to do: its start (the one blur of the whole mask) costs about the same,
    /// and so does each pixel its points look at. A blur whose cost grows with the radius again
    /// (about 100 times the cost at r 2000 m) fails the first; per-point work that grows with
    /// the radius beyond the pixels covered fails the second. Each is the best of five after a
    /// warm-up, both radii timed in the same run, and the bound is three times a ratio measured
    /// at about 1 (start) and 0.5 to 0.9 (per pixel), so a busy machine does not fail it.
    #[test]
    #[ignore = "timing test, flaky under machine load; run alone with --ignored"]
    fn the_largest_smooth_brush_costs_about_what_a_small_one_does() {
        let e = Extent::square(4096.0);
        let base = Arc::new(rasterise(&s_curve(), 1009, 1009, e));
        let best = |r: f32| {
            point_cost(&base, StrokeMode::Smooth, r);
            (0..5)
                .map(|_| point_cost(&base, StrokeMode::Smooth, r))
                .fold((f64::INFINITY, f64::INFINITY), |(s, p), (s1, p1)| {
                    (s.min(s1), p.min(p1))
                })
        };
        let ((s_start, s_point), (l_start, l_point)) = (best(500.0), best(2000.0));
        // Nanoseconds per pixel looked at.
        let (s_px, l_px) = (
            s_point * 1e6 / scanned_px(&base, 500.0),
            l_point * 1e6 / scanned_px(&base, 2000.0),
        );
        eprintln!(
            "Smooth at 1009², r 500 m against r 2000 m: start {s_start:.2} / {l_start:.2} ms, \
             per point {s_point:.3} / {l_point:.3} ms, per pixel {s_px:.2} / {l_px:.2} ns"
        );
        assert!(
            l_start < 3.0 * s_start,
            "start {l_start} ms against {s_start} ms"
        );
        assert!(l_px < 3.0 * s_px, "{l_px} ns against {s_px} ns a pixel");
    }

    /// The largest brush, Smooth, at the 1009² preview: under 10 ms a point in an optimised
    /// build (a frame's budget at 60 fps with room for drawing), under 20 ms in a dev build.
    /// Absolute times depend on the machine and its load, so this runs only on request
    /// (`cargo test --release -p tir-nodes keeps_up -- --ignored --nocapture`, as for
    /// `tir bench`).
    #[test]
    #[ignore]
    fn the_largest_smooth_brush_keeps_up_at_1009() {
        let e = Extent::square(4096.0);
        let base = Arc::new(rasterise(&s_curve(), 1009, 1009, e));
        let (start, per) = point_cost(&base, StrokeMode::Smooth, 2000.0);
        eprintln!("Smooth r 2000 m at 1009²: start {start:.2} ms, {per:.3} ms per point");
        // CI's dev profile measures about 0.3 ms a point here; its bound is looser but still
        // catches a blur that grows with the radius again (30 ms or more a point optimised).
        let (per_max, start_max) = if cfg!(debug_assertions) {
            (20.0, 200.0)
        } else {
            (10.0, 50.0)
        };
        assert!(per < per_max, "{per} ms per point");
        assert!(start < start_max, "{start} ms to start");
    }

    #[test]
    fn a_large_smooth_brush_matches_between_505_and_2017() {
        // A hard-edged band, then a Smooth wide enough that its blur passed the old 256 px cap
        // at 2017² on a 4096 m map.
        let e = Extent::square(4096.0);
        let strokes = [
            Stroke {
                hardness: 0.95,
                falloff: Falloff::Linear,
                ..brush(
                    StrokeMode::Paint,
                    500.0,
                    &[[800.0, 2048.0], [3300.0, 2048.0]],
                )
            },
            brush(StrokeMode::Smooth, 1600.0, &[[2048.0, 2400.0]]),
        ];
        assert!(blur_half_px(&Field::new(2017, 2017, e), &strokes[1]) * 2 > 256);
        let lo = rasterise(&strokes, 505, 505, e);
        let hi = rasterise(&strokes, 2017, 2017, e);
        let edge = rasterise(&strokes[..1], 505, 505, e);
        assert_ne!(bits(&lo), bits(&edge), "the smooth did something");
        let (mean, worst) = compare(&lo, &hi);
        eprintln!("large Smooth, 505 vs 2017: mean {mean:.5}, worst {worst:.4}");
        assert!(mean < 0.003 && worst < 0.08, "mean {mean}, worst {worst}");
    }

    #[test]
    fn a_blurred_pixel_is_the_same_whichever_region_asked_for_it() {
        let e = Extent::square(2000.0);
        let f = rasterise(&s_curve(), 211, 211, e);
        let whole = blur_rect(&f, PxRect::of(&f), 9);
        let part = PxRect {
            x0: 3,
            y0: 40,
            x1: 120,
            y1: 211,
        };
        let piece = blur_rect(&f, part, 9);
        for y in part.y0..part.y1 {
            for x in part.x0..part.x1 {
                let a = whole[(y * 211 + x) as usize];
                let b = piece[((y - part.y0) * part.width() + x - part.x0) as usize];
                assert_eq!(a.to_bits(), b.to_bits(), "({x}, {y})");
            }
        }
        // A flat mask blurs to itself, edges included.
        let mut flat = Field::new(50, 50, e);
        flat.data.fill(0.5);
        assert!(
            blur_rect(&flat, PxRect::of(&flat), 30)
                .iter()
                .all(|v| *v == 0.5)
        );
    }

    #[test]
    fn nothing_is_painted_across_a_break() {
        let e = Extent::square(4096.0);
        let two = &s_curve()[4];
        let f = rasterise(std::slice::from_ref(two), 256, 256, e);
        assert!(f.sample_world(900.0, 700.0) > 0.9 && f.sample_world(2500.0, 3500.0) > 0.9);
        assert_eq!(f.sample_world(1700.0, 2100.0), 0.0, "the gap");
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
    fn the_node_cooks_its_strokes_and_its_layer_labels_never_change_it() {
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
        assert_eq!(display, ["name", "colour"]);
        p.insert("name".into(), ParamValue::Text("Forest".into()));
        // A graph saved when the brush was a node setting still cooks the same.
        p.insert("radius_m".into(), ParamValue::Float(10.0));
        let b = imp.cook(&ctx, &[], &p).unwrap();
        assert_eq!(bits(a[0].field().unwrap()), bits(b[0].field().unwrap()));
        assert_eq!(layer_colour(&p), PAINT_COLOURS[0].1);
    }

    #[test]
    fn strokes_paint_and_erase_over_a_wired_base_and_unwired_is_unchanged() {
        use tir_core::CancelToken;
        let e = Extent::square(1000.0);
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 50,
            h: 50,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let strokes = vec![
            brush(StrokeMode::Paint, 100.0, &[[200.0, 200.0]]),
            brush(StrokeMode::Erase, 100.0, &[[800.0, 800.0]]),
        ];
        let mut p = PaintMask.schema().default_params();
        p.insert(
            tir_core::action::STROKES_PARAM.into(),
            ParamValue::Strokes(StrokeList(Arc::new(strokes.clone()))),
        );
        // Unwired (or no input at all): the strokes over black, as before.
        let plain = rasterise(&strokes, 50, 50, e);
        for inputs in [vec![], vec![None]] {
            let out = PaintMask.cook(&ctx, &inputs, &p).unwrap();
            assert_eq!(bits(out[0].field().unwrap()), bits(&plain));
        }
        // Over a half-grey base: painted white at one corner, erased at the other, the base
        // left alone between.
        let base = Value::Mask(Arc::new(Field::from_fn(50, 50, e, |_, _| 0.5)));
        let out = PaintMask.cook(&ctx, &[Some(base)], &p).unwrap();
        let f = out[0].field().unwrap();
        assert_eq!(f.sample_world(200.0, 200.0), 1.0);
        assert!(f.sample_world(800.0, 800.0) < 0.01);
        assert_eq!(f.sample_world(500.0, 500.0), 0.5);
        // A height wired in is clamped to 0..1.
        let tall = Value::Height(Arc::new(Field::from_fn(50, 50, e, |_, _| 300.0)));
        let out = PaintMask.cook(&ctx, &[Some(tall)], &p).unwrap();
        assert_eq!(out[0].field().unwrap().sample_world(500.0, 500.0), 1.0);
    }
}
