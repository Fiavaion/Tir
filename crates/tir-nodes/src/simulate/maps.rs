//! Data maps from absolute quantities. A simulation's masks (deposits, wear, scree, flow,
//! sediment, water depth) carry a quantity in world units (metres of ground, square metres a
//! second of water) mapped through a fixed reference scale, never divided by the largest value
//! in the cooked field: the same place reads the same value in a preview, a build and every
//! tile of a tiled build, so foliage and material rules can threshold it.

use tir_core::{Extent, Field};

/// How a quantity maps onto a 0..1 data map. The reference values are in the quantity's own
/// unit and are documented in the help of the node output that uses them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MapScale {
    /// 0 at zero, 1 at `full` and above.
    Linear { full: f32 },
    /// Logarithmic, for quantities spanning decades (discharge, drainage area): 0 at `zero`
    /// and below, 1 at `full` and above.
    Log { zero: f32, full: f32 },
}

impl MapScale {
    /// The map value of `v`, in 0..1 (0 for NaN).
    pub fn map(self, v: f32) -> f32 {
        let t = match self {
            MapScale::Linear { full } => v / full,
            MapScale::Log { zero, full } => {
                if v <= zero {
                    0.0
                } else {
                    (v / zero).ln() / (full / zero).ln()
                }
            }
        };
        if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) }
    }
}

/// Drainage area (m²) a flow map shows as 0: a thousand square metres, a hillside's own water.
pub const DRAINAGE_ZERO_M2: f32 = 1.0e3;
/// Drainage area (m²) a flow map shows as 1: a hundred square kilometres, a sizeable river.
pub const DRAINAGE_FULL_M2: f32 = 1.0e8;
/// The flow maps' scale: log drainage area from [`DRAINAGE_ZERO_M2`] to [`DRAINAGE_FULL_M2`],
/// so channels show as lines and a river reads the same on any map.
pub const DRAINAGE: MapScale = MapScale::Log {
    zero: DRAINAGE_ZERO_M2,
    full: DRAINAGE_FULL_M2,
};

/// A data map of `values` (one per cell of a `w` × `h` field over `extent`) through `scale`.
pub fn data_map(w: u32, h: u32, extent: Extent, values: &[f32], scale: MapScale) -> Field {
    Field {
        w,
        h,
        extent,
        data: values.iter().map(|&v| scale.map(v)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_and_log_scales_are_fixed_and_clamped() {
        let lin = MapScale::Linear { full: 4.0 };
        assert_eq!(lin.map(0.0), 0.0);
        assert_eq!(lin.map(1.0), 0.25);
        assert_eq!(lin.map(9.0), 1.0);
        assert_eq!(lin.map(-1.0), 0.0);
        assert_eq!(lin.map(f32::NAN), 0.0);
        let log = MapScale::Log {
            zero: 0.01,
            full: 100.0,
        };
        assert_eq!(log.map(0.0), 0.0);
        assert_eq!(log.map(0.01), 0.0);
        assert!((log.map(1.0) - 0.5).abs() < 1e-6);
        assert_eq!(log.map(1e4), 1.0);
    }

    #[test]
    fn a_value_maps_the_same_whatever_else_is_in_the_field() {
        // The per-field-max normalisation this replaces gave 1 to the largest value of each
        // tile; a fixed scale gives a cell the same value in any crop.
        let e = Extent::square(10.0);
        let s = MapScale::Linear { full: 2.0 };
        let a = data_map(2, 1, e, &[1.0, 1.5], s);
        let b = data_map(2, 1, e, &[1.0, 8.0], s);
        assert_eq!(a.data[0], b.data[0]);
    }
}
