//! Shared by the integration tests that cook on the GPU: the engine `tir_cli::make_engine`
//! makes, but on the test binary's one device (`tir_hal::test_support`). Tests that each made
//! their own device in parallel hung and crashed the driver.

#![allow(dead_code)]

use std::sync::Arc;

/// `tir_cli::make_engine(cpu)` on the shared device: no backend for `cpu`, or without a
/// hardware adapter.
pub fn engine(cpu: bool) -> tir_core::Engine {
    let backend = if cpu {
        None
    } else {
        tir_hal::test_support::gpu().map(|g| g as Arc<dyn tir_core::node::Backend>)
    };
    tir_core::Engine::new(tir_nodes::shared_registry()).with_backend(backend)
}

/// Whether there is a hardware adapter to compare against.
pub fn has_gpu() -> bool {
    tir_hal::test_support::gpu().is_some()
}
