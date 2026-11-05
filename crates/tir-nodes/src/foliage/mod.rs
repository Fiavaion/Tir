//! Foliage: where plants and rocks grow (Foliage Layer), how layers share the ground (Foliage
//! Mix) and where each instance stands (Foliage Scatter). The rules follow
//! `docs/research/foliage-and-terrain-tools.md`; the export bundle is `tir_io::foliage`.
//!
//! A layer's density is a 0..1 Mask: 1 means the layer is as dense as its spacing allows.

pub mod layer;
pub mod mix;
pub mod scatter;
#[cfg(test)]
mod tests;

use tir_core::{ParamValue, Registry};

pub use layer::{FOLIAGE_LAYER, FoliageKind, preset_params};
pub use mix::FOLIAGE_MIX;
pub use scatter::{FOLIAGE_SCATTER, ScatterLayer, ScatterSettings, scatter, scatter_from_params};
pub use tir_io::foliage::FoliageInstance;

/// Layer slots on the Mix and Scatter nodes, in priority order (slot 1 first).
pub const LAYER_SLOTS: usize = 6;

pub fn register(r: &mut Registry) {
    r.register(layer::FoliageLayer);
    r.register(mix::FoliageMix);
    r.register(scatter::FoliageScatter);
}

/// The input or output pin name of slot `i` (0-based) on the Mix and Scatter nodes.
pub fn slot_pin(i: usize) -> &'static str {
    [
        "layer_1", "layer_2", "layer_3", "layer_4", "layer_5", "layer_6",
    ][i]
}

/// The param name `prefix_<i+1>` for slot `i`.
fn slot_param(prefix: &str, i: usize) -> String {
    format!("{prefix}_{}", i + 1)
}

fn float(v: f32) -> ParamValue {
    ParamValue::Float(v)
}
