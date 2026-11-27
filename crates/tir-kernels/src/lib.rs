//! WGSL kernel sources, embedded as strings. Each kernel mirrors a CPU reference in `tir-nodes`.

/// Shared hashing and noise functions, prepended to every kernel.
pub const COMMON: &str = include_str!("wgsl/common.wgsl");

pub fn with_common(src: &str) -> String {
    format!("{COMMON}\n{src}")
}

/// The noise generators: round, and stretched along a Direction input. Both start with the
/// shared parameters and pattern in `noise_value.wgsl`.
pub const NOISE_GEN: &str = concat!(
    include_str!("wgsl/noise_value.wgsl"),
    include_str!("wgsl/noise_gen.wgsl")
);
pub const NOISE_GEN_DIR: &str = concat!(
    include_str!("wgsl/noise_value.wgsl"),
    include_str!("wgsl/noise_gen_dir.wgsl")
);
pub const THERMAL: &str = include_str!("wgsl/thermal.wgsl");

macro_rules! thermal_loose {
    ($file:literal) => {
        concat!(
            include_str!("wgsl/thermal_loose_common.wgsl"),
            include_str!(concat!("wgsl/", $file))
        )
    };
}
/// Thermal Erode over hard rock carrying loose debris, with cliff collapse (mirroring
/// `tir_nodes::simulate::thermal::thermal_run`), each prefixed with the shared header.
pub const THERMAL_SHARE: &str = thermal_loose!("thermal_share.wgsl");
pub const THERMAL_GIVE: &str = thermal_loose!("thermal_give.wgsl");
pub const THERMAL_MOVE: &str = thermal_loose!("thermal_move.wgsl");
pub const THERMAL_ENVELOPE: &str = thermal_loose!("thermal_envelope.wgsl");
pub const THERMAL_COLLAPSE: &str = thermal_loose!("thermal_collapse.wgsl");
macro_rules! hydraulic {
    ($file:literal) => {
        concat!(
            include_str!("wgsl/hydraulic_common.wgsl"),
            include_str!(concat!("wgsl/", $file))
        )
    };
}
/// The four passes of virtual-pipes hydraulic erosion (mirroring
/// `tir_nodes::simulate::hydraulic`), each prefixed with the shared header.
pub const HYDRAULIC: [&str; 4] = [
    hydraulic!("hydraulic_0.wgsl"),
    hydraulic!("hydraulic_1.wgsl"),
    hydraulic!("hydraulic_2.wgsl"),
    hydraulic!("hydraulic_3.wgsl"),
];

macro_rules! fluvial {
    ($file:literal) => {
        concat!(
            include_str!("wgsl/fluvial_common.wgsl"),
            include_str!(concat!("wgsl/", $file))
        )
    };
}
/// Stream-power erosion kernels (mirroring `tir_nodes::simulate::fluvial`), each prefixed with
/// the shared fluvial header.
pub const FLUVIAL_RCV: &str = fluvial!("fluvial_rcv.wgsl");
pub const FLUVIAL_AREA: &str = fluvial!("fluvial_area.wgsl");
pub const FLUVIAL_HILL: &str = fluvial!("fluvial_hill.wgsl");
pub const FLUVIAL_COEF: &str = fluvial!("fluvial_coef.wgsl");
pub const FLUVIAL_JUMP: &str = fluvial!("fluvial_jump.wgsl");
pub const FLUVIAL_APPLY: &str = fluvial!("fluvial_apply.wgsl");
pub const FLUVIAL_SPREAD: &str = fluvial!("fluvial_spread.wgsl");
pub const FLUVIAL_DIFFUSE: &str = fluvial!("fluvial_diffuse.wgsl");
pub const FLUVIAL_ACCOUNT: &str = fluvial!("fluvial_account.wgsl");

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kernel, as the HAL builds it.
    fn all() -> Vec<String> {
        let mut k = vec![NOISE_GEN, NOISE_GEN_DIR, THERMAL];
        k.extend([
            THERMAL_SHARE,
            THERMAL_GIVE,
            THERMAL_MOVE,
            THERMAL_ENVELOPE,
            THERMAL_COLLAPSE,
        ]);
        k.extend(HYDRAULIC);
        k.extend([
            FLUVIAL_RCV,
            FLUVIAL_AREA,
            FLUVIAL_HILL,
            FLUVIAL_COEF,
            FLUVIAL_JUMP,
            FLUVIAL_APPLY,
            FLUVIAL_SPREAD,
            FLUVIAL_DIFFUSE,
            FLUVIAL_ACCOUNT,
        ]);
        k.into_iter().map(with_common).collect()
    }

    #[test]
    fn shared_tables_and_headers_are_declared_once() {
        for src in all() {
            for decl in [
                "const D8_DX",
                "struct P ",
                "struct FP ",
                "fn inb(",
                "fn at(",
            ] {
                assert!(src.matches(decl).count() <= 1, "{decl} twice in:\n{src}");
            }
            assert!(!src.contains("const DX") && !src.contains("const NBX"));
        }
    }
}
