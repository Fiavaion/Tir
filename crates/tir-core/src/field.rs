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

/// The most cells one field may have: 16385² (a 16384-cell build plus its edge), about 1 GiB of
/// f32. A file that says it is larger is refused before anything is allocated.
pub const MAX_FIELD_CELLS: usize = 16385 * 16385;

/// Why a field could not be made.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FieldError {
    #[error("{w}×{h} is too big: Tír handles at most {max} cells (16385×16385)", max = MAX_FIELD_CELLS)]
    TooBig { w: u32, h: u32 },
    #[error("{w}×{h} needs {want} values but {got} were given")]
    WrongLength {
        w: u32,
        h: u32,
        want: usize,
        got: usize,
    },
}

/// Cells in a `w`×`h` buffer, in `usize` so it never wraps (u32 × u32 overflows past 65535²).
#[inline]
pub fn cells(w: u32, h: u32) -> usize {
    w as usize * h as usize
}

/// `cells(w, h)`, or an error when that is more than [`MAX_FIELD_CELLS`].
pub fn checked_cells(w: u32, h: u32) -> Result<usize, FieldError> {
    (w as usize)
        .checked_mul(h as usize)
        .filter(|&n| n <= MAX_FIELD_CELLS)
        .ok_or(FieldError::TooBig { w, h })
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
            data: vec![0.0; cells(w, h)],
        }
    }

    /// A flat field, or an error for a size past [`MAX_FIELD_CELLS`]: for sizes read from a
    /// file, which must never decide how much is allocated unchecked.
    pub fn try_new(w: u32, h: u32, extent: Extent) -> Result<Self, FieldError> {
        checked_cells(w, h)?;
        Ok(Field::new(w, h, extent))
    }

    /// A field over `data` (row-major), checked: the size within [`MAX_FIELD_CELLS`] and
    /// exactly `w × h` values.
    pub fn from_data(w: u32, h: u32, extent: Extent, data: Vec<f32>) -> Result<Self, FieldError> {
        let want = checked_cells(w, h)?;
        if data.len() != want {
            return Err(FieldError::WrongLength {
                w,
                h,
                want,
                got: data.len(),
            });
        }
        Ok(Field { w, h, extent, data })
    }

    pub fn from_fn(w: u32, h: u32, extent: Extent, f: impl Fn(u32, u32) -> f32 + Sync) -> Self {
        use rayon::prelude::*;
        let mut data = vec![0.0f32; cells(w, h)];
        data.par_chunks_mut(w.max(1) as usize)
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
        self.data[y as usize * self.w as usize + x as usize]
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
        self.data[y as usize * self.w as usize + x as usize] = v;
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

    /// The field scaled to 0..1 over its own range.
    pub fn normalised(&self) -> Self {
        let (lo, hi) = self.min_max();
        let range = (hi - lo).max(1e-6);
        self.map(|v| ((v - lo) / range).clamp(0.0, 1.0))
    }

    pub fn bytes(&self) -> usize {
        self.data.len() * 4
    }

    /// Central-difference slope in degrees at a pixel, with each axis's own cell size from
    /// the extent (a non-square extent or grid has different cells along x and y).
    pub fn slope_deg(&self, x: u32, y: u32) -> f32 {
        let mx = self.extent.size_m[0] / self.w as f32;
        let my = self.extent.size_m[1] / self.h as f32;
        let (xi, yi) = (x as i64, y as i64);
        let dx = (self.get_clamped(xi + 1, yi) - self.get_clamped(xi - 1, yi)) / (2.0 * mx);
        let dy = (self.get_clamped(xi, yi + 1) - self.get_clamped(xi, yi - 1)) / (2.0 * my);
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
    /// What stands on the ground, for the viewport to draw (tree crowns). Not part of the
    /// colour: exports leave it out, and a colour without it is drawn from its colours alone.
    pub cover: Option<Arc<Cover>>,
}

/// The plants a colour field's ground carries, beside its colours.
#[derive(Clone, Debug, PartialEq)]
pub struct Cover {
    /// Share of each cell under tree crowns (0..1), row-major like the colours.
    pub woods: Vec<f32>,
    /// Share of each cell under crowns whose colour already shows the wood as seen from above
    /// (small woods among fields, lifted towards the patchwork round them): the viewport draws
    /// those crowns about that colour instead of darker than it. Empty, or as long as `woods`.
    pub lifted: Vec<f32>,
    /// Share of each cell's crowns that are conifers (0..1; the rest broadleaf), 0 where there
    /// are no crowns. Empty (all broadleaf), or as long as `woods`.
    pub conifer: Vec<f32>,
    /// Width of a typical tree crown (metres).
    pub crown_m: f32,
}

impl ColourField {
    pub fn new(w: u32, h: u32, extent: Extent) -> Self {
        ColourField {
            w,
            h,
            extent,
            data: vec![[0.0; 4]; cells(w, h)],
            cover: None,
        }
    }
    pub fn from_fn(
        w: u32,
        h: u32,
        extent: Extent,
        f: impl Fn(u32, u32) -> [f32; 4] + Sync,
    ) -> Self {
        use rayon::prelude::*;
        let mut data = vec![[0.0f32; 4]; cells(w, h)];
        data.par_chunks_mut(w.max(1) as usize)
            .enumerate()
            .for_each(|(y, row)| {
                for (x, v) in row.iter_mut().enumerate() {
                    *v = f(x as u32, y as u32);
                }
            });
        ColourField {
            w,
            h,
            extent,
            data,
            cover: None,
        }
    }
    pub fn bytes(&self) -> usize {
        self.data.len() * 16
            + self.cover.as_ref().map_or(0, |c| {
                (c.woods.len() + c.lifted.len() + c.conifer.len()) * 4
            })
    }
}

/// "Which way should the land run here?" (ADVANCED-PLAN decision 5): per cell, a unit axis in
/// world space (x east, y south: north is −y, the top of the map) and a strength, 0 (no
/// preference) to 1.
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
            data: vec![[1.0, 0.0, 0.0]; cells(w, h)],
        }
    }

    #[inline]
    pub fn get(&self, x: u32, y: u32) -> [f32; 3] {
        self.data[y as usize * self.w as usize + x as usize]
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

    /// Convert to the pin's kind if an implicit conversion exists. Height → Mask is the value
    /// clamped to 0..1, cell by cell: a height of 0.5 is a mask of 0.5 whatever the rest of the
    /// map holds. (Scaling to the field's own range made one wire mean different things at
    /// different extents, previews and tiles.)
    pub fn coerce(self, to: DataKind) -> Option<Value> {
        match (self, to) {
            (v, k) if v.kind() == k => Some(v),
            (Value::Height(f), DataKind::Mask) => {
                Some(Value::Mask(Arc::new(f.map(|v| v.clamp(0.0, 1.0)))))
            }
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
    fn sizes_are_counted_without_wrapping_and_file_sizes_are_checked() {
        // 65536² wraps to 0 in u32.
        assert_eq!(cells(65536, 65536), 1 << 32);
        let e = Extent::square(1.0);
        assert_eq!(
            Field::try_new(65536, 65536, e),
            Err(FieldError::TooBig { w: 65536, h: 65536 })
        );
        assert_eq!(
            checked_cells(u32::MAX, u32::MAX),
            Err(FieldError::TooBig {
                w: u32::MAX,
                h: u32::MAX
            })
        );
        assert_eq!(Field::try_new(3, 2, e).unwrap().data.len(), 6);
        assert!(matches!(
            Field::from_data(3, 2, e, vec![0.0; 5]),
            Err(FieldError::WrongLength {
                want: 6,
                got: 5,
                ..
            })
        ));
        let f = Field::from_data(3, 2, e, (0..6).map(|i| i as f32).collect()).unwrap();
        assert_eq!(f.get(2, 1), 5.0);
        // An empty field is fine to make and to fill.
        assert!(Field::from_fn(0, 4, e, |_, _| 1.0).data.is_empty());
        assert!(
            ColourField::from_fn(0, 0, e, |_, _| [1.0; 4])
                .data
                .is_empty()
        );
    }

    #[test]
    fn slope_uses_each_axis_cell_size() {
        // 1000 m east-west by 4000 m north-south on a square 10×10 grid: cells 100 m by 400 m.
        let e = Extent {
            origin_m: [0.0, 0.0],
            size_m: [1000.0, 4000.0],
        };
        // A plane rising 1 m per metre northwards: 45°, whatever the cell's x size.
        let north = Field::from_fn(10, 10, e, |_, y| e.world_at(0, y, 10, 10)[1]);
        assert!(
            (north.slope_deg(5, 5) - 45.0).abs() < 1e-3,
            "{}",
            north.slope_deg(5, 5)
        );
        // Rising 1 m per metre eastwards: also 45°.
        let east = Field::from_fn(10, 10, e, |x, _| e.world_at(x, 0, 10, 10)[0]);
        assert!((east.slope_deg(5, 5) - 45.0).abs() < 1e-3);
        // A non-square grid over a square extent too.
        let sq = Extent::square(1000.0);
        let tall = Field::from_fn(10, 40, sq, |_, y| sq.world_at(0, y, 10, 40)[1] * 0.5);
        let want = 0.5f32.atan().to_degrees();
        assert!((tall.slope_deg(5, 20) - want).abs() < 1e-3);
    }

    #[test]
    fn height_coerces_to_mask_but_not_colour() {
        // Clamped cell by cell, not scaled to the field's range.
        let f = Arc::new(Field::from_fn(4, 4, Extent::square(4.0), |x, _| {
            x as f32 * 0.5 - 0.25
        }));
        let m = Value::Height(f.clone()).coerce(DataKind::Mask).unwrap();
        let row: Vec<f32> = (0..4).map(|x| m.field().unwrap().get(x, 0)).collect();
        assert_eq!(row, vec![0.0, 0.25, 0.75, 1.0]);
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
