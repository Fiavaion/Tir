//! WGSL kernel sources, embedded as strings. Each kernel mirrors a CPU reference in `tir-nodes`.

/// Shared hashing and noise functions, prepended to every kernel.
pub const COMMON: &str = include_str!("wgsl/common.wgsl");

pub fn with_common(src: &str) -> String {
    format!("{COMMON}\n{src}")
}

pub const NOISE_GEN: &str = include_str!("wgsl/noise_gen.wgsl");
pub const THERMAL: &str = include_str!("wgsl/thermal.wgsl");
pub const HYDRAULIC: [&str; 4] = [
    include_str!("wgsl/hydraulic_0.wgsl"),
    include_str!("wgsl/hydraulic_1.wgsl"),
    include_str!("wgsl/hydraulic_2.wgsl"),
    include_str!("wgsl/hydraulic_3.wgsl"),
];
