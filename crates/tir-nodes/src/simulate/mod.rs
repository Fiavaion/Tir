//! Simulation nodes. Parameters are in world units and years ("age"). Hydraulic and Thermal
//! Erode turn age into a step count from the physical time one step covers at the cook's cell
//! size ([`sim_steps`]), so a preview and a build of the same land run the same physical time
//! (PRD §5.4); their data maps carry absolute quantities through fixed scales ([`maps`]). All
//! are flagged `approximate`: a grid only converges on the continuous result.

pub mod aeolian;
pub mod channels;
pub mod flow;
pub mod fluvial;
pub mod hydraulic;
pub mod jitter;
pub mod landscape;
pub mod maps;
pub mod meanders;
pub mod planform;
pub mod rivers;
pub(crate) mod sand_slabs;
pub mod thermal;
pub mod tidal;

use tir_core::{CookCtx, Registry};

pub fn register(r: &mut Registry) {
    r.register(aeolian::Dunes);
    r.register(thermal::ThermalErode);
    r.register(hydraulic::HydraulicErode);
    r.register(flow::FillSinks);
    r.register(fluvial::Erosion);
    r.register(meanders::Meanders);
    r.register(channels::BraidedRiver);
    r.register(channels::Delta);
    r.register(tidal::TidalCreeks);
    r.register(rivers::Rivers);
    r.register(rivers::Sea);
}

/// Most steps a simulation node runs in one cook. Past it a cook would take hours (a step is
/// a full pass over every cell), so the node stops early, the land is less worn than its Age
/// asks, and the cook warns ([`tir_core::CancelToken::warn`]).
pub const MAX_SIM_STEPS: u32 = 100_000;

/// Steps of `per_step` each to cover `total` (same unit, e.g. years or simulated seconds),
/// rounded, at most [`MAX_SIM_STEPS`]; `node` names the node in the warning when capped.
pub fn sim_steps(ctx: &CookCtx, node: &str, total: f64, per_step: f64) -> u32 {
    let want = (total / per_step.max(f64::MIN_POSITIVE)).round().max(0.0);
    if want > MAX_SIM_STEPS as f64 {
        ctx.cancel.warn(format!(
            "{node}: Age needs {want:.0} steps at this resolution; it ran the first {MAX_SIM_STEPS}, \
             so the land is less worn than asked. Lower the Age or the resolution."
        ));
        MAX_SIM_STEPS
    } else {
        want as u32
    }
}

#[cfg(test)]
mod tests {
    use tir_core::{CancelToken, CookCtx, Extent};

    fn ctx(cancel: &CancelToken) -> CookCtx<'_> {
        CookCtx {
            w: 8,
            h: 8,
            extent: Extent::square(8.0),
            cancel,
            backend: None,
            project_dir: None,
        }
    }

    #[test]
    fn steps_cover_the_time_and_the_cap_warns() {
        let cancel = CancelToken::new();
        let c = ctx(&cancel);
        assert_eq!(super::sim_steps(&c, "N", 500.0, 10.0), 50);
        assert_eq!(super::sim_steps(&c, "N", 500.0, 5.0), 100);
        assert_eq!(super::sim_steps(&c, "N", 0.0, 5.0), 0);
        assert!(cancel.warnings().is_empty());
        assert_eq!(super::sim_steps(&c, "N", 1e9, 1.0), super::MAX_SIM_STEPS);
        assert_eq!(cancel.warnings().len(), 1);
        assert!(cancel.warnings()[0].starts_with("N: "));
    }
}
