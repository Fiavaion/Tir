//! The whole app on the test run's one headless wgpu device, for tests of its wiring, and the
//! watchdog that turns a stuck test into a loud failure naming it.

use crate::TirApp;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// The whole app on the test run's headless wgpu device, for tests of its wiring (the picker,
/// replacing the project). `None` when there is no adapter (CI containers); on the Mac it must
/// be `Some`. It has a Tír folder of its own ([`crate::settings::set_test_home`]), the calling
/// test's from then on: tests running side by side never share a session's heartbeat or open
/// project record, recovery copies, settings, Recent list or Recipe folders.
pub(crate) fn test_app() -> Option<TirApp> {
    let rs = test_render_state()?;
    crate::settings::set_test_home();
    Some(TirApp::with_render_state(&rs))
}

type Gpu = (wgpu::Instance, wgpu::Adapter, wgpu::Device, wgpu::Queue);

/// The one headless wgpu device every test in this run shares, with the adapter's full limits;
/// `None` when there is no adapter. Made once and never dropped. A device of its own per test
/// had parallel tests make and tear down wgpu instances and devices at the same time, and on
/// Windows (NVIDIA, Vulkan) that is not safe: with 16 threads making devices at once some never
/// came back from device creation, and parallel runs hung for good or died with an access
/// violation in the driver.
fn shared_gpu() -> Option<&'static Gpu> {
    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    GPU.get_or_init(|| {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("tir-ui test"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .ok()?;
        Some((instance, adapter, device, queue))
    })
    .as_ref()
}

/// What `tir_cli::make_engine(false)` makes, on the shared device ([`shared_gpu`]): no test
/// makes a device of its own. Without a hardware adapter, an engine without a backend, as there.
pub(crate) fn gpu_engine() -> tir_core::Engine {
    let hardware = |(_, a, _, _): &&Gpu| a.get_info().device_type != wgpu::DeviceType::Cpu;
    let backend = shared_gpu()
        .filter(hardware)
        .map(|(_, adapter, device, queue)| {
            let gpu = tir_hal::GpuBackend::from_device(
                device.clone(),
                queue.clone(),
                adapter.get_info().name,
            );
            Arc::new(gpu) as Arc<dyn tir_core::node::Backend>
        });
    tir_core::Engine::new(tir_nodes::shared_registry()).with_backend(backend)
}

/// The shared headless wgpu device ([`shared_gpu`]) with an egui renderer of its own, as
/// eframe makes for the window. `None` when there is no adapter.
pub(crate) fn test_render_state() -> Option<egui_wgpu::RenderState> {
    watch("getting the GPU device");
    let (instance, adapter, device, queue) = shared_gpu()?;
    let target_format = wgpu::TextureFormat::Bgra8Unorm;
    let renderer = egui_wgpu::Renderer::new(device, target_format, Default::default());
    watch("running");
    Some(egui_wgpu::RenderState {
        available_adapters: vec![adapter.clone()],
        adapter: adapter.clone(),
        instance: instance.clone(),
        device: device.clone(),
        queue: queue.clone(),
        target_format,
        renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
        surface_config: egui_wgpu::SurfaceConfig {
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: None,
        },
    })
}

/// Take one of the "one test at a time" locks, `name`d for the watchdog, so a report says who
/// holds it and who waits for it.
pub(crate) fn one_at_a_time(
    lock: &'static Mutex<()>,
    name: &'static str,
) -> MutexGuard<'static, ()> {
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
/// (`TIR_TEST_WATCHDOG_SECS`, default 300). Waiting for a "one at a time" lock may take three
/// times as long: the test holding the lock trips first.
fn limit() -> Duration {
    static L: OnceLock<Duration> = OnceLock::new();
    *L.get_or_init(|| {
        let s = std::env::var("TIR_TEST_WATCHDOG_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|s| *s > 0)
            .unwrap_or(300);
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
        if self.waiting_for.is_some() {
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

static TABLE: OnceLock<Mutex<HashMap<ThreadId, Entry>>> = OnceLock::new();

fn table() -> MutexGuard<'static, HashMap<ThreadId, Entry>> {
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
pub(crate) fn watch(step: &'static str) {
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

    /// Two test apps side by side each have a Tír folder of their own, their workers too: one
    /// app's open project and sessions are never another's "other window".
    #[test]
    fn test_apps_side_by_side_never_share_a_tir_folder() {
        let Some(app) = test_app() else {
            return;
        };
        let home = crate::tir_home();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p.tir");
        tir_project::Project::new("P").save(&dir).unwrap();
        app.session.note_open(Some(&dir));
        let job = crate::jobs::Job::spawn("t-home", |_| crate::tir_home());
        match crate::jobs::wait(&job) {
            crate::jobs::Poll::Done(h) => assert_eq!(h, home, "a worker sees its app's folder"),
            _ => panic!("the job did not finish"),
        }
        let (other_home, seen) = std::thread::spawn(move || {
            let other = test_app().unwrap();
            let seen = crate::recovery::in_use_elsewhere(&dir, Some(&other.session));
            (crate::tir_home(), seen)
        })
        .join()
        .unwrap();
        assert_ne!(other_home, home, "a folder of its own");
        assert!(
            !seen,
            "the other test's app is not another window of this one"
        );
    }
}
