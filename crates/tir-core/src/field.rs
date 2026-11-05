//! Heightfield, mask and colour buffers with world-space extent metadata.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The world rectangle a field covers, in metres.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Extent {
    /// World position of the field's lower-left corner, metres.
    pub origin_m: [f32; 2],
    /// Width and height in metres.
    pub size_m: [f32; 2],
}

impl Extent {
    pub const fn square(size_m: f32) -> Self {
        Extent {
            origin_m: [0.0, 0.0],
            size_m: [size_m, size_m],
        }
    }

    /// World coordinate of a pixel centre.
    #[inline]
    pub fn world_at(&self, x: u32, y: u32, w: u32, h: u32) -> [f32; 2] {
        [
            self.origin_m[0] + (x as f32 + 0.5) / w as f32 * self.size_m[0],
            self.origin_m[1] + (y as f32 + 0.5) / h as f32 * self.size_m[1],
        ]
    }

    /// Metres per pixel along x for a field of width `w`.
    #[inline]
    pub fn metres_per_px(&self, w: u32) -> f32 {
        self.size_m[0] / w as f32
    }

    /// [`Extent::metres_per_px`] held at or above [`MIN_CELL_M`], for nodes that divide by
    /// the cell size (a zero-size extent would otherwise give infinities).
    #[inline]
    pub fn cell_m(&self, w: u32) -> f32 {
        self.metres_per_px(w).max(MIN_CELL_M)
    }
}

/// Smallest cell size (metres) [`Extent::cell_m`] returns: a micrometre, far below any real
/// terrain cell, so it only ever guards a degenerate extent.
pub const MIN_CELL_M: f32 = 1e-6;

impl Default for Extent {
    fn default() -> Self {
        Extent::square(4096.0)
    }
}

/// Wire data types (PRD §5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DataKind {
    /// f32 metres.
    Height,
    /// f32 0..1.
    Mask,
    /// RGBA f32.
    Colour,
    /// Which way the land runs: a unit axis per cell and how strongly it holds (see
    /// [`DirectionField`]).
    Direction,
}

impl DataKind {
    /// Implicit conversions are limited to Height → Mask (PRD §5.3).
    pub fn accepts(self, from: DataKind) -> bool {
        self == from || (self == DataKind::Mask && from == DataKind::Height)
    }

    pub fn label(self) -> &'static str {
        match self {
            DataKind::Height => "Height",
            DataKind::Mask => "Mask",
            DataKind::Colour => "Colour",
            DataKind::Direction => "Direction",
        }
    }
}

/// A scalar field: height (metres) or mask (0..1).
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub w: u32,
    pub h: u32,
    pub extent: Extent,
    pub data: Vec<f32>,
}

impl Field {
    /// The field's cell size to divide by (see [`Extent::cell_m`]).
    #[inline]
    pub fn cell_m(&self) -> f32 {
        self.extent.cell_m(self.w)
    }

    pub fn new(w: u32, h: u32, extent: Extent) -> Self {
        Field {
            w,
            h,
            extent,
            data: vec![0.0; (w * h) as usize],
        }
    }

    pub fn from_fn(w: u32, h: u32, extent: Extent, f: impl Fn(u32, u32) -> f32 + Sync) -> Self {
        use rayon::prelude::*;
        let mut data = vec![0.0f32; (w * h) as usize];
        data.par_chunks_mut(w as usize)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, v) in row.iter_mut().enumerate() {
                    *v = f(x as u32, y as u32);
                }
            });
        Field { w, h, extent, data }
    }

    /// Map every pixel; parallel.
    pub fn map(&self, f: impl Fn(f32) -> f32 + Sync) -> Self {
        use rayon::prelude::*;
        let mut out = self.clone();
        out.data.par_iter_mut().for_each(|v| *v = f(*v));
        out
    }

    #[inline]
    pub fn get(&self, x: u32, y: u32) -> f32 {
        self.data[(y * self.w + x) as usize]
    }

    /// Clamped neighbour read.
    #[inline]
    pub fn get_clamped(&self, x: i64, y: i64) -> f32 {
        let xc = x.clamp(0, self.w as i64 - 1) as u32;
        let yc = y.clamp(0, self.h as i64 - 1) as u32;
        self.get(xc, yc)
    }

    #[inline]
    pub fn set(&mut self, x: u32, y: u32, v: f32) {
        self.data[(y * self.w + x) as usize] = v;
    }

    pub fn min_max(&self) -> (f32, f32) {
        self.data
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &v| {
                (lo.min(v), hi.max(v))
            })
    }

    /// Bilinear sample at continuous pixel coordinates (0..w, 0..h), clamped.
    pub fn sample(&self, px: f32, py: f32) -> f32 {
        let fx = (px - 0.5).clamp(0.0, self.w as f32 - 1.0);
        let fy = (py - 0.5).clamp(0.0, self.h as f32 - 1.0);
        let x0 = fx.floor() as u32;
        let y0 = fy.floor() as u32;
        let x1 = (x0 + 1).min(self.w - 1);
        let y1 = (y0 + 1).min(self.h - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let a = self.get(x0, y0) * (1.0 - tx) + self.get(x1, y0) * tx;
        let b = self.get(x0, y1) * (1.0 - tx) + self.get(x1, y1) * tx;
        a * (1.0 - ty) + b * ty
    }

    /// Sample at a world coordinate (metres), bilinear, clamped to the extent.
    pub fn sample_world(&self, wx: f32, wy: f32) -> f32 {
        let px = (wx - self.extent.origin_m[0]) / self.extent.size_m[0] * self.w as f32;
        let py = (wy - self.extent.origin_m[1]) / self.extent.size_m[1] * self.h as f32;
        self.sample(px, py)
    }

    /// Resample to a new resolution over the same extent (bilinear).
    pub fn resampled(&self, w: u32, h: u32) -> Self {
        let sx = self.w as f32 / w as f32;
        let sy = self.h as f32 / h as f32;
        Field::from_fn(w, h, self.extent, |x, y| {
            self.sample((x as f32 + 0.5) * sx, (y as f32 + 0.5) * sy)
        })
    }

    /// Height → Mask implicit conversion: normalise to 0..1 over the field's range.
    pub fn normalised(&self) -> Self {
        let (lo, hi) = self.min_max();
        let range = (hi - lo).max(1e-6);
        self.map(|v| ((v - lo) / range).clamp(0.0, 1.0))
    }

    pub fn bytes(&self) -> usize {
        self.data.len() * 4
    }

    /// Central-difference slope in degrees at a pixel (uses extent for metres per pixel).
    pub fn slope_deg(&self, x: u32, y: u32) -> f32 {
        let mpp = self.extent.metres_per_px(self.w);
        let (xi, yi) = (x as i64, y as i64);
        let dx = (self.get_clamped(xi + 1, yi) - self.get_clamped(xi - 1, yi)) / (2.0 * mpp);
        let dy = (self.get_clamped(xi, yi + 1) - self.get_clamped(xi, yi - 1)) / (2.0 * mpp);
        (dx * dx + dy * dy).sqrt().atan().to_degrees()
    }
}

/// RGBA colour field, linear f32.
#[derive(Clone, Debug, PartialEq)]
pub struct ColourField {
    pub w: u32,
    pub h: u32,
    pub extent: Extent,
    pub data: Vec<[f32; 4]>,
}

impl ColourField {
    pub fn new(w: u32, h: u32, extent: Extent) -> Self {
        ColourField {
            w,
            h,
            extent,
            data: vec![[0.0; 4]; (w * h) as usize],
        }
    }
    pub fn from_fn(
        w: u32,
        h: u32,
        extent: Extent,
        f: impl Fn(u32, u32) -> [f32; 4] + Sync,
    ) -> Self {
        use rayon::prelude::*;
        let mut data = vec![[0.0f32; 4]; (w * h) as usize];
        data.par_chunks_mut(w as usize)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, v) in row.iter_mut().enumerate() {
                    *v = f(x as u32, y as u32);
                }
            });
        ColourField { w, h, extent, data }
    }
    pub fn bytes(&self) -> usize {
        self.data.len() * 16
    }
}

/// "Which way should the land run here?" (ADVANCED-PLAN decision 5): per cell, a unit axis in
/// world space (x east, y north) and a strength, 0 (no preference) to 1.
///
/// It is an axis, not an arrow: (x, y) and (−x, −y) say the same thing, so every value is kept
/// with x ≥ 0 (see [`axis`]) and anything that reads it must not depend on the sign: a
/// mountain range runs both ways along its line. Where the strength is 0 the axis is
/// meaningless; [`DirectionField::new`] fills it with east.
#[derive(Clone, Debug, PartialEq)]
pub struct DirectionField {
    pub w: u32,
    pub h: u32,
    pub extent: Extent,
    /// Per cell: axis x, axis y, strength.
    pub data: Vec<[f32; 3]>,
}

impl DirectionField {
    /// No preference anywhere.
    pub fn new(w: u32, h: u32, extent: Extent) -> Self {
        DirectionField {
            w,
            h,
            extent,
            data: vec![[1.0, 0.0, 0.0]; (w * h) as usize],
        }
    }

    #[inline]
    pub fn get(&self, x: u32, y: u32) -> [f32; 3] {
        self.data[(y * self.w + x) as usize]
    }

    /// The cell whose centre is nearest world point (wx, wy), clamped to the extent.
    pub fn at_world(&self, wx: f32, wy: f32) -> [f32; 3] {
        let px = (wx - self.extent.origin_m[0]) / self.extent.size_m[0] * self.w as f32;
        let py = (wy - self.extent.origin_m[1]) / self.extent.size_m[1] * self.h as f32;
        let x = (px.floor() as i64).clamp(0, self.w as i64 - 1) as u32;
        let y = (py.floor() as i64).clamp(0, self.h as i64 - 1) as u32;
        self.get(x, y)
    }

    pub fn bytes(&self) -> usize {
        self.data.len() * 12
    }
}

/// The axis of (x, y) as Direction keeps it: unit length with x ≥ 0 (east when (x, y) is 0).
pub fn axis(x: f32, y: f32) -> [f32; 2] {
    let len = (x * x + y * y).sqrt();
    if !len.is_finite() || len <= 0.0 {
        return [1.0, 0.0];
    }
    let (x, y) = (x / len, y / len);
    if x < 0.0 || (x == 0.0 && y < 0.0) {
        [-x, -y]
    } else {
        [x, y]
    }
}

/// A value travelling along a wire.
#[derive(Clone, Debug)]
pub enum Value {
    Height(Arc<Field>),
    Mask(Arc<Field>),
    Colour(Arc<ColourField>),
    Direction(Arc<DirectionField>),
}

impl Value {
    pub fn kind(&self) -> DataKind {
        match self {
            Value::Height(_) => DataKind::Height,
            Value::Mask(_) => DataKind::Mask,
            Value::Colour(_) => DataKind::Colour,
            Value::Direction(_) => DataKind::Direction,
        }
    }

    /// Scalar field for Height or Mask values.
    pub fn field(&self) -> Option<&Arc<Field>> {
        match self {
            Value::Height(f) | Value::Mask(f) => Some(f),
            Value::Colour(_) | Value::Direction(_) => None,
        }
    }

    pub fn colour(&self) -> Option<&Arc<ColourField>> {
        match self {
            Value::Colour(c) => Some(c),
            _ => None,
        }
    }

    pub fn direction(&self) -> Option<&Arc<DirectionField>> {
        match self {
            Value::Direction(d) => Some(d),
            _ => None,
        }
    }

    /// Convert to the pin's kind if an implicit conversion exists.
    pub fn coerce(self, to: DataKind) -> Option<Value> {
        match (self, to) {
            (v, k) if v.kind() == k => Some(v),
            (Value::Height(f), DataKind::Mask) => Some(Value::Mask(Arc::new(f.normalised()))),
            _ => None,
        }
    }

    pub fn bytes(&self) -> usize {
        match self {
            Value::Height(f) | Value::Mask(f) => f.bytes(),
            Value::Colour(c) => c.bytes(),
            Value::Direction(d) => d.bytes(),
        }
    }

    pub fn resolution(&self) -> (u32, u32) {
        match self {
            Value::Height(f) | Value::Mask(f) => (f.w, f.h),
            Value::Colour(c) => (c.w, c.h),
            Value::Direction(d) => (d.w, d.h),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_coords_are_pixel_centres() {
        let e = Extent::square(1000.0);
        assert_eq!(e.world_at(0, 0, 10, 10), [50.0, 50.0]);
        assert_eq!(e.world_at(9, 9, 10, 10), [950.0, 950.0]);
    }

    #[test]
    fn resample_preserves_constant() {
        let f = Field::from_fn(8, 8, Extent::square(8.0), |_, _| 3.5);
        let g = f.resampled(16, 16);
        assert!(g.data.iter().all(|&v| (v - 3.5).abs() < 1e-6));
    }

    #[test]
    fn height_coerces_to_mask_but_not_colour() {
        let f = Arc::new(Field::from_fn(4, 4, Extent::square(4.0), |x, _| x as f32));
        let m = Value::Height(f.clone()).coerce(DataKind::Mask).unwrap();
        let (lo, hi) = m.field().unwrap().min_max();
        assert_eq!((lo, hi), (0.0, 1.0));
        assert!(Value::Height(f).coerce(DataKind::Colour).is_none());
    }

    #[test]
    fn direction_connects_only_to_direction() {
        use DataKind::*;
        for k in [Height, Mask, Colour] {
            assert!(!k.accepts(Direction), "Direction into {k:?}");
            assert!(!Direction.accepts(k), "{k:?} into Direction");
        }
        assert!(Direction.accepts(Direction));
        let d = Value::Direction(Arc::new(DirectionField::new(4, 4, Extent::square(4.0))));
        assert_eq!(d.kind(), Direction);
        assert!(d.field().is_none());
        assert!(d.clone().coerce(Height).is_none() && d.clone().coerce(Mask).is_none());
        assert_eq!(d.bytes(), 16 * 12);
        let f = Value::Height(Arc::new(Field::new(4, 4, Extent::square(4.0))));
        assert!(f.coerce(Direction).is_none());
    }

    #[test]
    fn an_axis_is_unit_length_and_points_east_of_north() {
        assert_eq!(axis(-2.0, 0.0), [1.0, 0.0]);
        assert_eq!(axis(0.0, -3.0), [0.0, 1.0]);
        let a = axis(-1.0, 1.0);
        assert!(a[0] > 0.0 && a[1] < 0.0 && ((a[0].hypot(a[1])) - 1.0).abs() < 1e-6);
        assert_eq!(axis(0.0, 0.0), [1.0, 0.0]);
        assert_eq!(axis(f32::NAN, 1.0), [1.0, 0.0]);
        let f = DirectionField::new(2, 2, Extent::square(10.0));
        assert_eq!(f.at_world(-100.0, 100.0), [1.0, 0.0, 0.0]);
    }
}
