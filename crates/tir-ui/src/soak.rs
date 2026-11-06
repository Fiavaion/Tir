//! Soak test (PRD M6: "a 2-hour session of continuous slider edits with no leak above
//! 200 MB"). The whole app runs headless on its own wgpu device, frame by frame, as eframe
//! drives it: shipped Scenes open in turn, and parameters change through the node panel's own
//! entry point ([`crate::details::commit_param`]) as slider drags, enum picks, new seeds and
//! bypass toggles, with undo and redo mixed in. The background cook runs as it does in the app:
//! each new edit cancels the cook before it, and some edits are left to finish.
//!
//! The process's resident memory is sampled as it goes. After a warm-up (the first full turn
//! through the Scenes), it must not grow by more than the limit, and nothing may panic.
//!
//! `short_soak` catches gross leaks in 90 s and the full run takes hours; both are ignored in
//! targeted runs and run at the phase gate (see docs/build/SOAK.md):
//!
//! ```text
//! TIR_SOAK_MINUTES=120 cargo test -p tir-ui --release --lib soak::full_soak -- --ignored --nocapture
//! ```

use crate::{Mode, TirApp};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tir_core::{Action, NodeId, ParamKind, ParamSchema, ParamValue};

/// Shipped Scenes the soak turns through: the heaviest (Erosion, Rivers and Fill Sinks over 36
/// nodes) first, then ones with strata, sea and no erosion at all.
const SCENES: [&str; 5] = [
    "river-gorge",
    "alpine-massif",
    "dolomite-towers",
    "coastal-dunes",
    "mountain-lakes",
];

/// One frame at 60 Hz, the pace eframe repaints at while a slider is dragged.
const FRAME: Duration = Duration::from_millis(16);

const MB: f64 = 1024.0 * 1024.0;

/// This process's resident memory in bytes, or `None` where it cannot be read.
#[cfg(target_os = "macos")]
pub(crate) fn rss_bytes() -> Option<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct TimeValue {
        seconds: i32,
        microseconds: i32,
    }
    /// `mach_task_basic_info` from <mach/task_info.h>.
    #[repr(C)]
    #[derive(Default)]
    struct MachTaskBasicInfo {
        virtual_size: u64,
        resident_size: u64,
        resident_size_max: u64,
        user_time: TimeValue,
        system_time: TimeValue,
        policy: i32,
        suspend_count: i32,
    }
    const MACH_TASK_BASIC_INFO: u32 = 20;
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, info: *mut i32, count: *mut u32) -> i32;
    }
    let mut info = MachTaskBasicInfo::default();
    let mut count = (std::mem::size_of::<MachTaskBasicInfo>() / 4) as u32;
    // SAFETY: `info` is a correctly sized and aligned `mach_task_basic_info` and `count` holds
    // its size in natural_t units, as task_info requires; `mach_task_self_` is set by libSystem
    // before main.
    let kr = unsafe {
        task_info(
            mach_task_self_,
            MACH_TASK_BASIC_INFO,
            (&mut info as *mut MachTaskBasicInfo).cast(),
            &mut count,
        )
    };
    (kr == 0).then_some(info.resident_size)
}

/// This process's working set (its resident memory) in bytes.
#[cfg(windows)]
pub(crate) fn rss_bytes() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: an all-zero PROCESS_MEMORY_COUNTERS is valid; `cb` gives the call its size, and
    // the pseudo-handle from GetCurrentProcess needs no closing.
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        (GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) != 0)
            .then_some(c.WorkingSetSize as u64)
    }
}

/// This process's resident memory in bytes (VmRSS in /proc/self/status).
#[cfg(target_os = "linux")]
pub(crate) fn rss_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(crate) fn rss_bytes() -> Option<u64> {
    None
}

/// An Objective-C autorelease pool, drained when this is dropped. In the app, AppKit drains one
/// on the main thread every event-loop turn; this test's thread stands in for the main thread
/// and has none, so each frame gets its own. Without it the objects Metal autoreleases for each
/// submit (a command buffer's resource list, 48 KB, and its shared memory) are never freed, and
/// the soak "leaks" about 4 MB a minute that the app does not. (The cook thread needs none:
/// with a pool there too, the counts were the same.)
struct AutoreleasePool {
    #[cfg(target_os = "macos")]
    token: *mut std::ffi::c_void,
}

#[cfg(target_os = "macos")]
#[link(name = "objc")]
unsafe extern "C" {
    fn objc_autoreleasePoolPush() -> *mut std::ffi::c_void;
    fn objc_autoreleasePoolPop(token: *mut std::ffi::c_void);
}

impl AutoreleasePool {
    fn new() -> Self {
        AutoreleasePool {
            // SAFETY: pushing a pool has no preconditions; the token is popped once, on drop,
            // on this thread (a raw pointer field keeps the type off other threads).
            #[cfg(target_os = "macos")]
            token: unsafe { objc_autoreleasePoolPush() },
        }
    }
}

impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        // SAFETY: the token came from objc_autoreleasePoolPush on this thread, and pools are
        // popped in reverse order of pushing because each lives in one scope.
        #[cfg(target_os = "macos")]
        unsafe {
            objc_autoreleasePoolPop(self.token)
        };
    }
}

/// Panics on the cook worker's thread: the thread dies quietly, so they are counted here.
static COOK_PANICS: AtomicUsize = AtomicUsize::new(0);

fn count_cook_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() == Some("tir-cook") {
                COOK_PANICS.fetch_add(1, Ordering::SeqCst);
            }
            previous(info);
        }));
    });
}

/// xorshift64*: the same edits on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}

pub(crate) struct Plan {
    pub duration: Duration,
    /// How long each Scene stays open before the next one replaces it.
    pub dwell: Duration,
    /// Growth is measured from the end of the warm-up; at least one full turn of the Scenes.
    pub warmup: Duration,
    pub sample_every: Duration,
    pub limit_mb: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct Sample {
    pub t: f64,
    pub rss_mb: f64,
    pub cache_mb: f64,
    pub textures: usize,
    pub thumbs: usize,
    pub undo: usize,
    pub log: usize,
    pub scene: &'static str,
}

#[derive(Debug, Default)]
pub(crate) struct Report {
    pub samples: Vec<Sample>,
    pub frames: u64,
    pub edits: u64,
    pub undos: u64,
    pub redos: u64,
    pub scenes_opened: u64,
    pub mode_changes: u64,
    pub replays: u64,
    pub cooks_requested: u64,
    pub cooks_finished: u64,
    pub max_undo: usize,
    pub max_log: usize,
    pub max_textures: usize,
    pub max_cache_mb: f64,
    pub cache_budget_mb: f64,
    pub cook_panics: usize,
    pub longest_wait_s: f64,
}

/// See [`Report::growth`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Growth {
    pub start: f64,
    pub peak: f64,
    pub end: f64,
    pub growth: f64,
}

impl Report {
    /// When the cook cache first held 90% of its budget: it fills by design (least recently
    /// used results are dropped past the budget), so growth before then is not a leak.
    fn cache_full_at(&self) -> Option<f64> {
        self.samples
            .iter()
            .find(|s| s.cache_mb >= 0.9 * self.cache_budget_mb)
            .map(|s| s.t)
    }

    /// Resident memory after the warm-up, in MB: the median of its first quarter, the peak,
    /// the median of its last quarter, and the growth (last quarter minus first). Medians,
    /// because one sample swings by a few hundred MB with what a cook has in flight; a leak
    /// moves the whole level. The warm-up lasts `warmup` and until the cook cache is full. A
    /// run whose cache never fills (a slow machine, a short run) is measured net of the cache.
    pub fn growth(&self, warmup: Duration) -> Growth {
        let full = self.cache_full_at();
        let w = full.unwrap_or(0.0).max(warmup.as_secs_f64());
        let net = |s: &Sample| match full {
            Some(_) => s.rss_mb,
            None => s.rss_mb - s.cache_mb,
        };
        let mut after: Vec<f64> = self.samples.iter().filter(|s| s.t > w).map(net).collect();
        if after.is_empty() {
            after.extend(self.samples.last().map(net));
        }
        let quarter = after.len().div_ceil(4);
        let median = |xs: &[f64]| {
            let mut v = xs.to_vec();
            v.sort_by(f64::total_cmp);
            v.get(v.len() / 2).copied().unwrap_or(0.0)
        };
        let start = median(&after[..quarter]);
        let end = median(&after[after.len() - quarter..]);
        Growth {
            start,
            peak: after.iter().copied().fold(start, f64::max),
            end,
            growth: end - start,
        }
    }

    pub fn summary(&self, plan: &Plan) -> String {
        let Growth {
            start: base,
            peak,
            end,
            growth,
        } = self.growth(plan.warmup);
        let cache_note = match self.cache_full_at() {
            Some(t) => format!("cook cache full at {t:.0} s"),
            None => "cook cache never full: RSS figures after the warm-up are net of it".into(),
        };
        let first = self.samples.first().map_or(0.0, |s| s.rss_mb);
        let last = self.samples.last().map_or(0.0, |s| s.rss_mb);
        let min = self
            .samples
            .iter()
            .map(|s| s.rss_mb)
            .fold(f64::INFINITY, f64::min);
        let ran = self.samples.last().map_or(0.0, |s| s.t);
        format!(
            "soak: ran {:.1} min, {} frames, {} edits, {} undo, {} redo, {} Scene opens, \
             {} mode changes, {} replays\n\
             soak: cooks requested {}, finished {}, cancelled or superseded {}; \
             longest wait for a cook {:.1} s; cook-thread panics {}\n\
             soak: RSS start {first:.0} MB, min {min:.0} MB, last sample {last:.0} MB; after the \
             warm-up: first quarter {base:.0} MB, peak {peak:.0} MB, last quarter {end:.0} MB \
             (medians); growth {growth:.0} MB (limit {:.0} MB)\n\
             soak: max undo depth {}, max log length {}, max egui textures {}, \
             max cook cache {:.0} MB of {:.0} MB ({cache_note})",
            ran / 60.0,
            self.frames,
            self.edits,
            self.undos,
            self.redos,
            self.scenes_opened,
            self.mode_changes,
            self.replays,
            self.cooks_requested,
            self.cooks_finished,
            self.cooks_requested.saturating_sub(self.cooks_finished),
            self.longest_wait_s,
            self.cook_panics,
            plan.limit_mb,
            self.max_undo,
            self.max_log,
            self.max_textures,
            self.max_cache_mb,
            self.cache_budget_mb,
        )
    }
}

/// The app and what drives it: the egui context, eframe's frame, and the device it renders on.
struct Driver {
    app: TirApp,
    rs: egui_wgpu::RenderState,
    ctx: egui::Context,
    frame: eframe::Frame,
    start: Instant,
    rng: Rng,
    report: Report,
    scene: &'static str,
    /// When the cook last finished or nothing was waiting on it.
    settled_at: Instant,
    /// The last frame's submission, waited for after the next one (as presenting does).
    last_frame: Option<wgpu::SubmissionIndex>,
}

impl Driver {
    /// One frame as eframe runs it: input, the app's `ui`, then the texture changes uploaded
    /// to (and freed from) the egui renderer on the device.
    fn frame(&mut self) {
        let began = Instant::now();
        let _pool = AutoreleasePool::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            time: Some(self.start.elapsed().as_secs_f64()),
            predicted_dt: FRAME.as_secs_f32(),
            ..Default::default()
        };
        let requested = self.app.viewport.requested_rev;
        let finished = (self.app.cooked_rev, self.app.cook_partial);
        let app = &mut self.app;
        let frame = &mut self.frame;
        let mut out = self.ctx.run_ui(input, |ui| eframe::App::ui(app, ui, frame));
        {
            let mut r = self.rs.renderer.write();
            for (id, deltas) in &out.textures_delta.set {
                for delta in deltas {
                    r.update_texture(&self.rs.device, &self.rs.queue, *id, delta);
                }
            }
            for id in &out.textures_delta.free {
                r.free_texture(id);
            }
        }
        out.textures_delta.clear();
        // eframe submits each frame's painting (with the texture uploads queued above) and
        // presents it; presenting waits while the frame before last is still on the GPU (wgpu's
        // default frame latency of 2), so a busy GPU slows the window rather than letting its
        // frames queue up. Without that wait here, frames piled up behind long cooks, each
        // holding a command encoder that wgpu then keeps (with its driver memory) for good, and
        // the soak measured a growth the app does not have.
        let submitted = self.rs.queue.submit([]);
        if let Some(before) = self.last_frame.replace(submitted) {
            let _ = self.rs.device.poll(wgpu::PollType::Wait {
                submission_index: Some(before),
                timeout: None,
            });
        }
        let _ = self.rs.device.poll(wgpu::PollType::Poll);
        if self.app.viewport.requested_rev != requested {
            self.report.cooks_requested += 1;
        }
        let now = (self.app.cooked_rev, self.app.cook_partial);
        if now != finished && !now.1 {
            self.report.cooks_finished += 1;
        }
        if self.settled() {
            self.settled_at = Instant::now();
        } else {
            let waited = self.settled_at.elapsed().as_secs_f64();
            self.report.longest_wait_s = self.report.longest_wait_s.max(waited);
        }
        self.report.frames += 1;
        if let Some(rest) = FRAME.checked_sub(began.elapsed()) {
            std::thread::sleep(rest);
        }
    }

    fn settled(&self) -> bool {
        self.app.cooked_rev == self.app.core.cook_rev && !self.app.cook_partial
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    /// Run frames until the cook has finished, or `limit` passes.
    fn settle(&mut self, limit: Duration) {
        let t0 = Instant::now();
        self.frame();
        while !self.settled() && t0.elapsed() < limit {
            self.frame();
        }
    }

    /// Open a Scene as the picker does (a fresh build, its graph shown), from `dir`, which
    /// holds the shipped build, so this test never rewrites the shared Tír folder.
    fn open(&mut self, slug: &'static str, dir: &std::path::Path) {
        let p = tir_project::Project::load(dir).expect("the Scene opens");
        crate::load_shipped(&mut self.app.core, &mut self.app.learn, p);
        self.app.show_graph = true;
        self.app.reveal_started = None;
        self.app.apply_project_view();
        self.scene = slug;
        self.report.scenes_opened += 1;
    }

    /// A parameter of an unlocked node that a widget in the node panel edits.
    fn pick_param(&mut self) -> Option<(NodeId, ParamSchema)> {
        let core = &self.app.core;
        let mut found = vec![];
        for (id, node) in &core.project.graph.nodes {
            if core.project.graph.is_locked(*id) {
                continue;
            }
            let Some(schema) = core.registry.schema(&node.type_id) else {
                continue;
            };
            for ps in &schema.params {
                let editable = matches!(
                    ps.kind,
                    ParamKind::Float { .. }
                        | ParamKind::Int { .. }
                        | ParamKind::Bool { .. }
                        | ParamKind::Enum { .. }
                        | ParamKind::Seed { .. }
                );
                if editable && !ps.display_only {
                    found.push((*id, ps.clone()));
                }
            }
        }
        found.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
        let i = self.rng.below(found.len());
        (!found.is_empty()).then(|| found.swap_remove(i))
    }

    fn current(&self, id: NodeId, ps: &ParamSchema) -> ParamValue {
        self.app
            .core
            .project
            .graph
            .nodes
            .get(&id)
            .and_then(|n| n.params.get(&ps.name).cloned())
            .unwrap_or_else(|| ps.default_value())
    }

    fn commit(&mut self, id: NodeId, ps: &ParamSchema, v: ParamValue) {
        crate::details::commit_param(&mut self.app.core, id, ps, v);
        self.report.edits += 1;
    }

    /// Drag a number slider over several frames, one edit per frame, as the pointer moves.
    fn drag(&mut self, id: NodeId, ps: &ParamSchema) {
        let (lo, hi, log, int) = match ps.kind {
            ParamKind::Float { min, max, log, .. } => (min, max, log, false),
            ParamKind::Int { min, max, .. } => (min as f32, max as f32, false, true),
            _ => return,
        };
        let to_t = |v: f32| match log && lo > 0.0 {
            true => (v.max(lo) / lo).ln() / (hi / lo).ln(),
            false => (v - lo) / (hi - lo).max(f32::EPSILON),
        };
        let from_t = |t: f32| match log && lo > 0.0 {
            true => lo * (hi / lo).powf(t),
            false => lo + t * (hi - lo),
        };
        let start = to_t(self.current(id, ps).as_f32()).clamp(0.0, 1.0);
        let end = (start + (self.rng.unit() - 0.5) * 0.3).clamp(0.0, 1.0);
        let steps = 8 + self.rng.below(32);
        for i in 1..=steps {
            let v = from_t(start + (end - start) * i as f32 / steps as f32);
            let v = match int {
                true => ParamValue::Int(v.round() as i32),
                false => ParamValue::Float(v),
            };
            self.commit(id, ps, v);
            self.frame();
        }
    }

    /// One thing a user does, then a pause: a short one (the next edit cancels the cook) or
    /// long enough for the cook to finish.
    fn step(&mut self) {
        let roll = self.rng.below(100);
        match roll {
            0..=54 => {
                if let Some((id, ps)) = self.pick_param() {
                    match ps.kind {
                        ParamKind::Float { .. } | ParamKind::Int { .. } => self.drag(id, &ps),
                        ParamKind::Enum { ref options, .. } => {
                            let o = options[self.rng.below(options.len())].clone();
                            self.commit(id, &ps, ParamValue::Enum(o));
                        }
                        ParamKind::Bool { .. } => {
                            let b = self.current(id, &ps) != ParamValue::Bool(true);
                            self.commit(id, &ps, ParamValue::Bool(b));
                        }
                        ParamKind::Seed { .. } => {
                            let s = 1 + self.rng.below(9999) as i32;
                            self.commit(id, &ps, ParamValue::Int(s));
                        }
                        _ => {}
                    }
                }
            }
            55..=64 => {
                // The "new seed" button beside a seed, or Edit > New seeds for everything.
                if self.rng.chance(0.2) {
                    self.app.core.new_seeds_for_everything();
                    self.report.edits += 1;
                } else if let Some((id, ps)) = self.pick_param()
                    && matches!(ps.kind, ParamKind::Seed { .. })
                {
                    let s = 1 + self.rng.below(9999) as i32;
                    self.commit(id, &ps, ParamValue::Int(s));
                }
            }
            65..=71 => {
                // The canvas menu's Bypass / Un-bypass, queued as the canvas queues it.
                let ids: Vec<NodeId> = self.app.core.project.graph.nodes.keys().copied().collect();
                if !ids.is_empty() {
                    let id = ids[self.rng.below(ids.len())];
                    let bypass = self.app.core.project.graph.nodes[&id].bypass;
                    self.app.core.pending.push(Action::SetBypass {
                        node: id,
                        old: bypass,
                        new: !bypass,
                    });
                    self.report.edits += 1;
                }
            }
            72..=83 => {
                for _ in 0..1 + self.rng.below(3) {
                    self.app.core.undo();
                    self.report.undos += 1;
                    self.frame();
                }
            }
            84..=93 => {
                for _ in 0..1 + self.rng.below(2) {
                    self.app.core.redo();
                    self.report.redos += 1;
                    self.frame();
                }
            }
            _ => self.elsewhere(),
        }
        if self.rng.chance(0.35) {
            self.settle(Duration::from_secs(60));
        } else {
            let n = self.rng.below(20);
            self.frames(n);
        }
    }

    /// Something away from the node settings, so the views with caches of their own are
    /// driven too: another mode (Learning shows the Simple view), Replay played and left, the
    /// landscape material added or removed, and the Outliner shown or hidden.
    fn elsewhere(&mut self) {
        match self.rng.below(4) {
            0 => {
                let mode = Mode::ALL[self.rng.below(3)];
                self.app.core.set_mode(mode);
                self.app.show_graph = mode != Mode::Learning || self.rng.chance(0.5);
                self.report.mode_changes += 1;
            }
            1 => {
                self.app.core.replay = Some(crate::ReplayState {
                    pos: 0,
                    playing: true,
                    speed: 8.0,
                    last_tick: 0.0,
                    graph: tir_core::Graph::new(),
                });
                let n = 10 + self.rng.below(30);
                self.frames(n);
                self.app.core.replay = None;
                self.app.core.structure_rev += 1;
                self.app.core.cook_rev += 1;
                self.report.replays += 1;
            }
            2 => {
                let m = match self.app.core.project.materials {
                    Some(_) => None,
                    None => Some(tir_core::Materials::starter()),
                };
                self.app.core.set_materials(m);
                self.report.edits += 1;
            }
            _ => self.app.show_outliner = !self.app.show_outliner,
        }
    }

    fn sample(&mut self) {
        let core = &self.app.core;
        let s = Sample {
            t: self.start.elapsed().as_secs_f64(),
            rss_mb: rss_bytes().unwrap_or(0) as f64 / MB,
            cache_mb: self.app.engine.cache_bytes() as f64 / MB,
            textures: self.ctx.tex_manager().read().num_allocated(),
            thumbs: core.thumbs.len(),
            undo: core.project.history.undo_depth(),
            log: core.project.history.log.len(),
            scene: self.scene,
        };
        eprintln!(
            "soak t={:7.1}s rss={:7.1}MB cache={:7.1}MB textures={:3} thumbs={:3} undo={:4} \
             log={:5} cooks={}/{} scene={}",
            s.t,
            s.rss_mb,
            s.cache_mb,
            s.textures,
            s.thumbs,
            s.undo,
            s.log,
            self.report.cooks_finished,
            self.report.cooks_requested,
            s.scene,
        );
        let r = &mut self.report;
        r.max_undo = r.max_undo.max(s.undo);
        r.max_log = r.max_log.max(s.log);
        r.max_textures = r.max_textures.max(s.textures);
        r.max_cache_mb = r.max_cache_mb.max(s.cache_mb);
        r.samples.push(s);
    }
}

/// Run the soak to `plan`; `None` when there is no wgpu adapter.
pub(crate) fn run(plan: &Plan) -> Option<Report> {
    count_cook_panics();
    let rs = crate::test_render_state()?;
    let app = TirApp::with_render_state(&rs);
    let scenes = tempfile::tempdir().expect("a folder for the Scenes");
    let dirs: Vec<(&'static str, std::path::PathBuf)> = SCENES
        .iter()
        .map(|slug| {
            let d = scenes.path().join(format!("{slug}.tir"));
            tir_learn::build_scene(slug, &d).expect("a shipped Scene builds");
            (*slug, d)
        })
        .collect();
    let mut d = Driver {
        app,
        rs,
        ctx: egui::Context::default(),
        frame: eframe::Frame::_new_kittest(),
        start: Instant::now(),
        rng: Rng(0x7469_7220_736f_616b),
        report: Report::default(),
        scene: SCENES[0],
        settled_at: Instant::now(),
        last_frame: None,
    };
    // Standard mode: the graph, its thumbnails and the node panel are all on screen.
    d.app.core.mode = Mode::Standard;
    d.app.core.beginner_palette = false;
    d.report.cache_budget_mb = d.app.engine.budget_bytes as f64 / MB;
    let panics_before = COOK_PANICS.load(Ordering::SeqCst);
    let mut next_scene = 0;
    let mut opened_at: Option<Instant> = None;
    let mut sampled_at: Option<Instant> = None;
    while d.start.elapsed() < plan.duration {
        // Each pass of the loop is progress: the test watchdog times one pass, not the soak.
        crate::test_support::watch("soaking");
        if opened_at.is_none_or(|t| t.elapsed() >= plan.dwell) {
            let (slug, dir) = &dirs[next_scene % dirs.len()];
            d.open(slug, dir);
            next_scene += 1;
            opened_at = Some(Instant::now());
            d.settle(Duration::from_secs(60));
        }
        d.step();
        if sampled_at.is_none_or(|t| t.elapsed() >= plan.sample_every) {
            // Measured with the cook finished, so no cook's working buffers are counted.
            d.settle(Duration::from_secs(60));
            d.sample();
            sampled_at = Some(Instant::now());
        }
    }
    d.settle(Duration::from_secs(60));
    d.sample();
    d.report.cook_panics = COOK_PANICS.load(Ordering::SeqCst) - panics_before;
    Some(d.report)
}

fn check(plan: &Plan) {
    let Some(report) = run(plan) else {
        eprintln!("no wgpu adapter: skipping the soak");
        return;
    };
    let summary = report.summary(plan);
    eprintln!("{summary}");
    let growth = report.growth(plan.warmup).growth;
    assert_eq!(report.cook_panics, 0, "the cook thread panicked\n{summary}");
    assert!(report.cooks_finished > 0, "no cook finished\n{summary}");
    assert!(
        report.longest_wait_s < 120.0,
        "a cook never finished: the worker may have stopped\n{summary}"
    );
    if rss_bytes().is_some() {
        assert!(
            growth < plan.limit_mb,
            "resident memory grew {growth:.0} MB after the warm-up (limit {:.0} MB)\n{summary}",
            plan.limit_mb
        );
    } else {
        eprintln!("soak: resident memory cannot be read on this platform; growth not checked");
    }
}

/// Reads the whole process's resident memory, so other tests running alongside it move the
/// reading; it runs at the phase gate with the soaks (`--ignored`), not in the parallel run.
#[test]
#[ignore = "process-wide memory reading; run alone with the soaks at the phase gate"]
fn resident_memory_is_read_and_follows_an_allocation() {
    let Some(before) = rss_bytes() else {
        return;
    };
    assert!(before > 1 << 20, "{before} bytes resident");
    let block = vec![1u8; 64 << 20];
    let after = rss_bytes().expect("still readable");
    assert!(after > before + (32 << 20), "{before} -> {after}");
    drop(block);
}

/// A short soak, run at the phase gate (it takes 90 s of a real GPU, so it is not in the
/// targeted test runs): 90 seconds, one quick turn of the Scenes and a full
/// cook cache (about 50 s on an M5 Pro) as the warm-up, then a check for gross leaks: leaking
/// every cook's result or texture would pass 300 MB within the remaining half minute. Other
/// tests run in the same process meanwhile and the window is short, so the limit is looser
/// than the full run's.
#[test]
#[ignore = "90 s on the GPU: run at the phase gate, see docs/build/SOAK.md"]
fn short_soak() {
    check(&Plan {
        duration: Duration::from_secs(90),
        dwell: Duration::from_secs(8),
        warmup: Duration::from_secs(40),
        sample_every: Duration::from_secs(2),
        limit_mb: 300.0,
    });
}

/// The full soak, `TIR_SOAK_MINUTES` long (default 120): one minute per Scene, so the warm-up
/// (the first full turn of the Scenes) is five minutes, and growth after it must stay under
/// 200 MB.
#[test]
#[ignore = "runs for TIR_SOAK_MINUTES (default 120); see docs/build/SOAK.md"]
fn full_soak() {
    let minutes: f64 = std::env::var("TIR_SOAK_MINUTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120.0);
    let dwell = Duration::from_secs(60);
    check(&Plan {
        duration: Duration::from_secs_f64(minutes * 60.0),
        dwell,
        warmup: dwell * SCENES.len() as u32,
        sample_every: Duration::from_secs(30),
        limit_mb: 200.0,
    });
}
