//! WGSL kernel sources, embedded as strings. Each kernel mirrors a CPU reference in `tir-nodes`.

/// Shared hashing and noise functions, prepended to every kernel.
pub const COMMON: &str = include_str!("wgsl/common.wgsl");

pub fn with_common(src: &str) -> String {
    format!("{COMMON}\n{src}")
}
