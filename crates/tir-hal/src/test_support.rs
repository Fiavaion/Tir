//! For tests only (this crate's, and others' through the `test-support` feature): one GPU
//! device per test binary, and a watchdog that turns a stuck test into a loud failure naming
//! it instead of a run that never ends.
//!
//! Why one device: tests that each made their own wgpu instance and device in parallel hung
//! and crashed on Windows (NVIDIA, Vulkan). With 16 threads making devices at once some never
//! came back from device creation, and parallel runs hung for good or died with an access
//! violation in the driver. A test that needs a device of its own (one it destroys, or one with
//! other limits) makes it inside [`with_device_lock`], so no two are ever made at once.

use crate::GpuBackend;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// The wgpu objects of the binary's one device.
pub type Wgpu = (wgpu::Instance, wgpu::Adapter, wgpu::Device, wgpu::Queue);

/// Run `f`, which makes (or drops) a wgpu device, while no other test does.
pub fn with_device_lock<R>(f: impl FnOnce() -> R) -> R {
    static MAKING: Mutex<()> = Mutex::new(());
    watch("waiting to make a GPU device");
    let _g = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    watch("making a GPU device");
    let r = f();
    watch("running");
    r
}

/// The binary's one headless device, on the high-performance adapter with its full limits;
/// `None` without an adapter. Made once and never dropped. Any adapter, a software one too
/// (the UI's wiring tests run on it); [`gpu`] takes only hardware.
pub fn shared_wgpu() -> Option<&'static Wgpu> {
    static GPU: OnceLock<Option<Wgpu>> = OnceLock::new();
    let gpu = GPU.get_or_init(|| {
        with_device_lock(|| {
            let instance = wgpu::Instance::new(crate::instance_descriptor());
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    ..Default::default()
                }))
                .ok()?;
            let (device, queue) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("tir test"),
                    required_limits: adapter.limits(),
                    ..Default::default()
                }))
                .ok()?;
            Some((instance, adapter, device, queue))
        })
    });
    watch("running");
    gpu.as_ref()
}

/// What [`GpuBackend::new`] makes, on the binary's one device, and the calling test watched
/// from now on; `None` without a hardware adapter (a software one counts as none, as there).
pub fn gpu() -> Option<Arc<GpuBackend>> {
    static BACKEND: OnceLock<Option<Arc<GpuBackend>>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            let found = shared_wgpu().and_then(|(_, adapter, device, queue)| {
                let info = adapter.get_info();
                (info.device_type != wgpu::DeviceType::Cpu).then(|| {
                    Arc::new(GpuBackend::from_device(
                        device.clone(),
                        queue.clone(),
                        info.name,
                    ))
                })
            });
            // A GPU test with no adapter returns early and counts as passed. On a machine that
            // has a graphics card that is a driver or setup fault to hear about, not a pass.
            assert!(
                found.is_some() || !gpu_required(),
                "TIR_REQUIRE_GPU is set and no hardware graphics adapter was found: the GPU \
                 tests would have been skipped and counted as passed"
            );
            found
        })
        .clone()
}

/// `TIR_REQUIRE_GPU` is set (to anything but nothing or 0): a GPU test that cannot find a
/// hardware adapter fails instead of skipping.
fn gpu_required() -> bool {
    std::env::var_os("TIR_REQUIRE_GPU").is_some_and(|v| !v.is_empty() && v != "0")
}

/// A device of the test's own (one it may destroy), made while no other test makes one.
pub fn own_gpu() -> Option<GpuBackend> {
    with_device_lock(GpuBackend::new).ok()
}

/// Take one of the "one test at a time" locks, `name`d for the watchdog, so a report says who
/// holds it and who waits for it.
pub fn one_at_a_time(lock: &'static Mutex<()>, name: &'static str) -> MutexGuard<'static, ()> {
    watch("waiting for its turn");
    update(|e| e.waiting_for = Some(name));
    let g = lock.lock().unwrap_or_else(|e| e.into_inner());
    update(|e| {
        e.waiting_for = None;
        e.holds = Some(name);
    });
    watch("running");
    g
}

/// How long a watched test may stay at one step before the watchdog stops the whole run
/// (`TIR_TEST_WATCHDOG_SECS`, default 1200). Waiting for a lock may take three times as long:
/// the test holding it trips first. Generous: the slowest whole-Scene tests in tir-cli run
/// past five minutes in a debug build on a busy machine, and a hang runs for ever.
fn limit() -> Duration {
    static L: OnceLock<Duration> = OnceLock::new();
    *L.get_or_init(|| {
        let s = std::env::var("TIR_TEST_WATCHDOG_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|s| *s > 0)
            .unwrap_or(1200);
        Duration::from_secs(s)
    })
}

/// One watched test.
struct Entry {
    test: String,
    step: &'static str,
    since: Instant,
    started: Instant,
    /// The "one at a time" lock it waits for, or holds.
    waiting_for: Option<&'static str>,
    holds: Option<&'static str>,
}

impl Entry {
    fn allowed(&self) -> Duration {
        if self.waiting_for.is_some() || self.step.starts_with("waiting") {
            limit() * 3
        } else {
            limit()
        }
    }

    fn line(&self) -> String {
        let lock = match (self.waiting_for, self.holds) {
            (Some(l), _) => format!(", waiting for {l}"),
            (None, Some(l)) => format!(", holding {l}"),
            (None, None) => String::new(),
        };
        format!(
            "{}: {}{lock}, {} s at this step, {} s in all",
            self.test,
            self.step,
            self.since.elapsed().as_secs(),
            self.started.elapsed().as_secs(),
        )
    }
}

fn table() -> MutexGuard<'static, HashMap<ThreadId, Entry>> {
    static TABLE: OnceLock<Mutex<HashMap<ThreadId, Entry>>> = OnceLock::new();
    TABLE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Takes the calling test out of the table when its thread ends (libtest runs each test on a
/// thread named after it), however the test ends.
struct Leave;

impl Drop for Leave {
    fn drop(&mut self) {
        table().remove(&std::thread::current().id());
    }
}

thread_local! {
    static LEAVE: Leave = const { Leave };
}

/// Watch the calling test from now on, now at `step`; each call is progress and starts the
/// step's clock again. The first call starts the watchdog thread. When a watched test stays at
/// one step longer than [`limit`], the watchdog prints every watched test with its step and
/// lock and aborts the run, so a hang fails loudly with the test's name instead of keeping CI
/// busy for ever.
pub fn watch(step: &'static str) {
    static DOG: OnceLock<()> = OnceLock::new();
    DOG.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("tir-test-watchdog".into())
            .spawn(watchdog);
    });
    LEAVE.with(|_| {});
    let me = std::thread::current();
    let now = Instant::now();
    let mut t = table();
    let e = t.entry(me.id()).or_insert_with(|| Entry {
        test: me.name().unwrap_or("an unnamed test").to_string(),
        step,
        since: now,
        started: now,
        waiting_for: None,
        holds: None,
    });
    e.step = step;
    e.since = now;
}

fn update(f: impl FnOnce(&mut Entry)) {
    if let Some(e) = table().get_mut(&std::thread::current().id()) {
        f(e);
    }
}

fn watchdog() {
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let t = table();
        let Some(stuck) = t.values().find(|e| e.since.elapsed() > e.allowed()) else {
            continue;
        };
        let mut all: Vec<_> = t.values().collect();
        all.sort_by_key(|e| e.started);
        let mut say = format!(
            "\ntest watchdog: {} is stuck (over {} s at one step; TIR_TEST_WATCHDOG_SECS). \
             Stopping the run.\nWatched tests still running:\n",
            stuck.test,
            stuck.allowed().as_secs(),
        );
        for e in all {
            say.push_str(&format!("  {}\n", e.line()));
        }
        // Straight to the process's stderr: `eprintln!` here would land in the output libtest
        // captures for the test that started this thread, and the abort would lose it.
        use std::io::Write;
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(say.as_bytes());
        let _ = err.flush();
        std::process::abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watched_test_leaves_the_table_when_it_ends() {
        static L: Mutex<()> = Mutex::new(());
        let id = std::thread::spawn(|| {
            let _g = one_at_a_time(&L, "the test lock");
            let line = table()[&std::thread::current().id()].line();
            assert!(line.contains("running, holding the test lock"), "{line}");
            std::thread::current().id()
        })
        .join()
        .unwrap();
        assert!(!table().contains_key(&id));
    }

    #[test]
    fn every_test_gets_the_same_device() {
        let Some(a) = gpu() else { return };
        let b = gpu().unwrap();
        assert!(Arc::ptr_eq(&a, &b));
    }
}
