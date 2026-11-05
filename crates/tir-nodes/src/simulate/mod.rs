//! Simulation nodes. Parameters are in world units and years ("age"); each node maps age to a
//! step count that scales with resolution so preview and build approximate the same physical
//! time (PRD §5.4). All are flagged `approximate` because grid erosion is resolution-dependent.

pub mod flow;
pub mod fluvial;
pub mod hydraulic;
pub mod jitter;
pub mod landscape;
pub mod rivers;
pub mod thermal;

use tir_core::Registry;

pub fn register(r: &mut Registry) {
    r.register(thermal::ThermalErode);
    r.register(hydraulic::HydraulicErode);
    r.register(flow::FillSinks);
    r.register(fluvial::Erosion);
    r.register(rivers::Rivers);
    r.register(rivers::Sea);
}

/// Steps for a given age in years at the cook resolution. Transport per step is about one
/// cell, so finer grids need proportionally more steps for the same physical distance.
pub fn steps_for_age(age_years: f32, years_per_step_at_512: f32, w: u32) -> u32 {
    let base = age_years / years_per_step_at_512.max(1e-3);
    (base * w as f32 / 512.0).round().clamp(0.0, 4000.0) as u32
}

#[cfg(test)]
mod tests {
    #[test]
    fn steps_scale_with_resolution() {
        assert_eq!(super::steps_for_age(500.0, 10.0, 512), 50);
        assert_eq!(super::steps_for_age(500.0, 10.0, 1024), 100);
        assert_eq!(super::steps_for_age(0.0, 10.0, 1024), 0);
    }
}
