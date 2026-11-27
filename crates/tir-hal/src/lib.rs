//! Compute HAL. The `Backend` trait in `tir-core` is the opaque handle; this crate provides the
//! wgpu implementation (`GpuBackend`) and a small helper to run a compute kernel over a 2D grid
//! with uniform parameters, returning the result as f32 pixels.
//!
//! Amendment A1/A2 (docs/build/PLAN.md): canonical data stays on the CPU for this build; nodes
//! upload, dispatch and read back. Zero-copy residency comes with the Metal 4 backend.

use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

/// Whether a device is still usable. Set from wgpu's device-lost callback (a driver reset or
/// TDR, an unplugged GPU); shared so the UI can notice and rebuild.
#[derive(Clone, Debug, Default)]
pub struct DeviceHealth {
    lost: Arc<AtomicBool>,
    reason: Arc<Mutex<Option<String>>>,
}

impl DeviceHealth {
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// Why the device was lost, if it was.
    pub fn reason(&self) -> Option<String> {
        lock(&self.reason).clone()
    }

    fn mark_lost(&self, why: String) {
        *lock(&self.reason) = Some(why);
        self.lost.store(true, Ordering::Release);
    }
}

/// The flags every wgpu instance Tír makes uses: wgpu's defaults for the build without the
/// graphics API's own validation layer, unless `WGPU_VALIDATION=1` asks for it (the other
/// `WGPU_*` flag variables apply as usual).
///
/// Why: wgpu turns the layer on in every debug build, and test binaries are debug builds. On a
/// Windows PC with the Vulkan SDK installed that loads `VkLayer_khronos_validation.dll`, which
/// crashed parallel `tir-ui` test runs with an access violation inside the layer (same offset
/// every time, per the Windows event log) while several threads used the one device. wgpu's own
/// checks still run; release builds never had the layer.
pub fn instance_flags() -> wgpu::InstanceFlags {
    (wgpu::InstanceFlags::from_build_config() - wgpu::InstanceFlags::VALIDATION).with_env()
}

/// A wgpu instance description without a display handle, with [`instance_flags`].
pub fn instance_descriptor() -> wgpu::InstanceDescriptor {
    let mut d = wgpu::InstanceDescriptor::new_without_display_handle();
    d.flags = instance_flags();
    d
}

/// A poisoned lock still holds consistent data here (plain maps and strings), so use it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Kernels are cached by name and source, so a changed source under an old name is built anew.
type PipelineKey = (String, u64);

pub struct GpuBackend {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter_name: String,
    health: DeviceHealth,
    pipelines: Mutex<HashMap<PipelineKey, Arc<wgpu::ComputePipeline>>>,
}

impl tir_core::node::Backend for GpuBackend {
    fn name(&self) -> &str {
        &self.adapter_name
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl GpuBackend {
    /// Create a backend on the best available adapter. Returns `Err` when there is no GPU
    /// (e.g. CI containers), so callers can fall back to CPU reference kernels.
    ///
    /// A software adapter (a CPU pretending to be a GPU, such as Microsoft's WARP on a Windows
    /// machine or CI runner without a graphics card) counts as no GPU: the CPU reference kernels
    /// are faster, and GPU parity is only proven on real hardware (Metal on the Mac; Direct3D 12
    /// or Vulkan on an NVIDIA PC).
    pub fn new() -> Result<Self> {
        let instance = wgpu::Instance::new(instance_descriptor());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .context("no wgpu adapter")?;
        if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
            anyhow::bail!("only a software adapter ({})", adapter.get_info().name);
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("tir"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .context("request_device")?;
        Ok(Self::from_device(device, queue, adapter.get_info().name))
    }

    /// Wrap a device the UI already owns (eframe's render state).
    ///
    /// Errors inside [`Self::run_2d`] and [`Session`] are caught by error scopes and returned,
    /// so the node falls back to its CPU reference. Anything else uncaptured is logged. When
    /// the device is lost, [`gpu`] stops handing the backend out (cooks run on the CPU) and
    /// [`Self::health`] tells the owner to rebuild it.
    pub fn from_device(device: wgpu::Device, queue: wgpu::Queue, adapter_name: String) -> Self {
        device.on_uncaptured_error(std::sync::Arc::new(|e: wgpu::Error| {
            eprintln!("wgpu error outside a GPU node: {e}");
        }));
        let health = DeviceHealth::default();
        let h = health.clone();
        device.set_device_lost_callback(move |reason, message| {
            eprintln!("GPU device lost ({reason:?}): {message}; cooking falls back to the CPU");
            h.mark_lost(format!("{reason:?}: {message}"));
        });
        GpuBackend {
            device,
            queue,
            adapter_name,
            health,
            pipelines: Mutex::new(HashMap::new()),
        }
    }

    /// The device's health, shared (clone it to watch from elsewhere).
    pub fn health(&self) -> &DeviceHealth {
        &self.health
    }

    pub fn is_lost(&self) -> bool {
        self.health.is_lost()
    }

    fn ensure_alive(&self) -> Result<()> {
        if self.is_lost() {
            anyhow::bail!(
                "GPU device lost: {}",
                self.health.reason().unwrap_or_default()
            );
        }
        Ok(())
    }

    /// Run `f` catching the validation and out-of-memory errors it raises (on this thread).
    fn scoped<T>(&self, f: impl FnOnce() -> T) -> (T, Result<()>) {
        let oom = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let invalid = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let out = f();
        // Innermost first.
        let e1 = pollster::block_on(invalid.pop());
        let e2 = pollster::block_on(oom.pop());
        let err = match e1.or(e2) {
            Some(e) => Err(anyhow::anyhow!("wgpu: {e}")),
            None => Ok(()),
        };
        (out, err)
    }

    /// The kernel's pipeline, built (and checked) on first use. A kernel that fails to build
    /// is an error and is not cached.
    fn pipeline(&self, name: &str, wgsl: &str) -> Result<Arc<wgpu::ComputePipeline>> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        wgsl.hash(&mut h);
        let key = (name.to_string(), h.finish());
        let mut cache = lock(&self.pipelines);
        if let Some(p) = cache.get(&key) {
            return Ok(p.clone());
        }
        let (pipeline, built) = self.scoped(|| {
            let module = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(name),
                    source: wgpu::ShaderSource::Wgsl(tir_kernels_with_common(wgsl).into()),
                });
            Arc::new(
                self.device
                    .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some(name),
                        layout: None,
                        module: &module,
                        entry_point: Some("main"),
                        compilation_options: Default::default(),
                        cache: None,
                    }),
            )
        });
        built.with_context(|| format!("kernel {name}"))?;
        cache.insert(key, pipeline.clone());
        Ok(pipeline)
    }

    /// Largest storage buffer one binding may hold, bytes.
    pub fn max_buffer_bytes(&self) -> u64 {
        let l = self.device.limits();
        l.max_storage_buffer_binding_size.min(l.max_buffer_size)
    }

    /// Run `wgsl` (entry point `main`, workgroup 16×16) over a `w`×`h` grid. Binding 0 is a
    /// uniform buffer with `params`; bindings 1..n are read-only storage inputs; the last binding
    /// is the f32 output of `w*h*out_stride` elements. Returns the output, or `Err` when it
    /// would not fit the device, the device is lost, or wgpu reports an error.
    #[allow(clippy::too_many_arguments)]
    pub fn run_2d(
        &self,
        name: &str,
        wgsl: &str,
        w: u32,
        h: u32,
        params: &[u8],
        inputs: &[&[f32]],
        out_stride: u32,
    ) -> Result<Vec<f32>> {
        use wgpu::util::DeviceExt;
        self.ensure_alive()?;
        let out_len = u64::from(w) * u64::from(h) * u64::from(out_stride) * 4;
        let biggest = inputs
            .iter()
            .map(|d| d.len() as u64 * 4)
            .fold(out_len, u64::max);
        anyhow::ensure!(
            biggest <= self.max_buffer_bytes(),
            "{name}: {biggest} bytes is over the device's buffer limit"
        );
        let pipeline = self.pipeline(name, wgsl)?;
        let (staging, scoped) = self.scoped(|| {
            // Uniform buffers must be 16-byte aligned in size.
            let mut pbytes = params.to_vec();
            while !pbytes.len().is_multiple_of(16) {
                pbytes.push(0);
            }
            let ubuf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("params"),
                    contents: &pbytes,
                    usage: wgpu::BufferUsages::UNIFORM,
                });
            let in_bufs: Vec<wgpu::Buffer> = inputs
                .iter()
                .map(|data| {
                    let bytes: &[u8] =
                        bytemuck::cast_slice(if data.is_empty() { &[0.0f32][..] } else { data });
                    self.device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("in"),
                            contents: bytes,
                            usage: wgpu::BufferUsages::STORAGE,
                        })
                })
                .collect();
            let out_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("out"),
                size: out_len,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("staging"),
                size: out_len,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut entries = vec![wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            }];
            for (i, b) in in_bufs.iter().enumerate() {
                entries.push(wgpu::BindGroupEntry {
                    binding: 1 + i as u32,
                    resource: b.as_entire_binding(),
                });
            }
            entries.push(wgpu::BindGroupEntry {
                binding: 1 + in_bufs.len() as u32,
                resource: out_buf.as_entire_binding(),
            });
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bg"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            });
            let mut enc = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some(name),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bg, &[]);
                pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
            }
            enc.copy_buffer_to_buffer(&out_buf, 0, &staging, 0, out_len);
            self.queue.submit([enc.finish()]);
            staging
        });
        scoped?;
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .context("poll")?;
        rx.recv().context("map callback")?.context("map_async")?;
        let data = slice.get_mapped_range().context("mapped range")?;
        let out: Vec<f32> = bytemuck::cast_slice(&data).to_vec();
        drop(data);
        staging.unmap();
        Ok(out)
    }
}

fn tir_kernels_with_common(src: &str) -> String {
    tir_kernels::with_common(src)
}

/// Fetch the GPU backend from a cook context, if any and still usable (a lost device means
/// every node cooks on the CPU).
pub fn gpu<'a>(ctx: &'a tir_core::CookCtx<'a>) -> Option<&'a GpuBackend> {
    ctx.backend
        .and_then(|b| b.as_any().downcast_ref::<GpuBackend>())
        .filter(|g| !g.is_lost())
}

/// Most distinct parameter sets a session keeps bound before it submits and starts afresh.
const MAX_CACHED_BIND_GROUPS: usize = 512;

/// A multi-pass session: storage buffers stay on the GPU between dispatches and are read back
/// once at the end. Used by simulation nodes that run hundreds of steps. Errors anywhere in
/// the session surface from [`Session::read`]. Lives on one thread (its error scopes do).
pub struct Session<'a> {
    gpu: &'a GpuBackend,
    encoder: Option<wgpu::CommandEncoder>,
    dispatches: u32,
    /// Bind groups (with their uniform buffer) keyed by kernel, params and buffer set, so a
    /// simulation that alternates between two ping-pong configurations reuses them. Bounded
    /// by [`MAX_CACHED_BIND_GROUPS`]: a simulation whose parameters change every step does not
    /// pile them up.
    bind_groups: HashMap<(String, Vec<u8>, Vec<u64>), wgpu::BindGroup>,
    /// The first wgpu error raised by the session's work, reported by [`Session::read`].
    error: Option<anyhow::Error>,
    /// The session's newest submission still on the GPU. See [`Session::flush`].
    in_flight: Option<wgpu::SubmissionIndex>,
}

/// A GPU storage buffer of f32 (or packed vec2/vec4) elements.
pub struct Buf {
    buffer: wgpu::Buffer,
    len: u64,
    id: u64,
}

static NEXT_BUF_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl<'a> Session<'a> {
    pub fn new(gpu: &'a GpuBackend) -> Self {
        Session {
            gpu,
            error: None,
            encoder: Some(gpu.device.create_command_encoder(&Default::default())),
            dispatches: 0,
            bind_groups: HashMap::new(),
            in_flight: None,
        }
    }

    pub fn buffer(&self, data: &[f32]) -> Buf {
        use wgpu::util::DeviceExt;
        let bytes: &[u8] = bytemuck::cast_slice(if data.is_empty() { &[0.0f32][..] } else { data });
        let buffer = self
            .gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("session"),
                contents: bytes,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            });
        Buf {
            buffer,
            len: bytes.len() as u64,
            id: NEXT_BUF_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// A zeroed buffer of `len` f32. wgpu zeroes new buffers itself; uploading zeros would
    /// stage a second copy of every buffer until the first submit (at 8129² erosion makes 19).
    pub fn zeros(&self, len: usize) -> Buf {
        let size = (len.max(1) * 4) as u64;
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("session"),
            size,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Buf {
            buffer,
            len: size,
            id: NEXT_BUF_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// Record one dispatch. Binding 0 = uniform params; bindings 1.. = `bufs` in order.
    pub fn dispatch(
        &mut self,
        name: &str,
        wgsl: &str,
        w: u32,
        h: u32,
        params: &[u8],
        bufs: &[&Buf],
    ) {
        use wgpu::util::DeviceExt;
        let pipeline = match self.gpu.pipeline(name, wgsl) {
            Ok(p) => p,
            Err(e) => {
                self.note(Err(e));
                return;
            }
        };
        let key = (
            name.to_string(),
            params.to_vec(),
            bufs.iter().map(|b| b.id).collect::<Vec<_>>(),
        );
        if !self.bind_groups.contains_key(&key) {
            if self.bind_groups.len() >= MAX_CACHED_BIND_GROUPS {
                // Work recorded so far keeps what it uses alive until the GPU is done.
                self.flush();
                self.bind_groups.clear();
            }
            let mut pbytes = params.to_vec();
            while !pbytes.len().is_multiple_of(16) {
                pbytes.push(0);
            }
            let ubuf = self
                .gpu
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("params"),
                    contents: &pbytes,
                    usage: wgpu::BufferUsages::UNIFORM,
                });
            let mut entries = vec![wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            }];
            for (i, b) in bufs.iter().enumerate() {
                entries.push(wgpu::BindGroupEntry {
                    binding: 1 + i as u32,
                    resource: b.buffer.as_entire_binding(),
                });
            }
            let (bg, err) = self.gpu.scoped(|| {
                self.gpu
                    .device
                    .create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some(name),
                        layout: &pipeline.get_bind_group_layout(0),
                        entries: &entries,
                    })
            });
            self.note(err);
            self.bind_groups.insert(key.clone(), bg);
        }
        let bg = &self.bind_groups[&key];
        let enc = self.encoder.as_mut().expect("session finished");
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(name),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, bg, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
        }
        self.dispatches += 1;
        // Submit periodically so command buffers stay small and the GPU starts early.
        if self.dispatches.is_multiple_of(256) {
            self.flush();
        }
    }

    /// Overwrite a buffer from the CPU. Work recorded so far is submitted first, so it sees the
    /// old contents and everything recorded afterwards sees the new ones.
    pub fn write(&mut self, buf: &Buf, data: &[f32]) {
        self.flush();
        self.gpu
            .queue
            .write_buffer(&buf.buffer, 0, bytemuck::cast_slice(data));
    }

    /// Submit the work recorded so far, then wait for the submission before it: at most two
    /// of the session's command buffers are on the GPU at once. Without the wait a long
    /// simulation records far ahead of the GPU, every submission still on it holds a command
    /// encoder of its own, and wgpu keeps every encoder it ever needed at once, with the
    /// driver memory it grew (about 18 MB each on an NVIDIA card under Vulkan). Cancelled cooks
    /// leave their submissions queued, so a run of quick edits piled them up and the app's
    /// memory grew for good by hundreds of MB.
    fn flush(&mut self) {
        let enc = self.encoder.take().expect("session finished");
        let gpu = self.gpu;
        let (index, err) = gpu.scoped(|| gpu.queue.submit([enc.finish()]));
        self.note(err);
        if let Some(previous) = self.in_flight.replace(index) {
            // A lost device fails the wait; `read` says so.
            let _ = gpu.device.poll(wgpu::PollType::Wait {
                submission_index: Some(previous),
                timeout: None,
            });
        }
        self.encoder = Some(self.gpu.device.create_command_encoder(&Default::default()));
    }

    /// Keep the first error.
    fn note(&mut self, r: Result<()>) {
        if let Err(e) = r {
            self.error.get_or_insert(e);
        }
    }

    /// Submit pending work and read a buffer back. `Err` when the device is lost or anything
    /// in the session so far raised a wgpu error.
    pub fn read(&mut self, buf: &Buf) -> Result<Vec<f32>> {
        self.gpu.ensure_alive()?;
        let staging = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("staging"),
            size: buf.len,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.encoder
            .as_mut()
            .expect("session finished")
            .copy_buffer_to_buffer(&buf.buffer, 0, &staging, 0, buf.len);
        self.flush();
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        self.gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .context("poll")?;
        rx.recv().context("map callback")?.context("map_async")?;
        let data = slice.get_mapped_range().context("mapped range")?;
        let out: Vec<f32> = bytemuck::cast_slice(&data).to_vec();
        drop(data);
        staging.unmap();
        Ok(out)
    }
}

/// Pack a list of f32/u32 params into bytes for a uniform buffer (std140-compatible when the
/// WGSL struct uses only scalar u32/f32 fields in the same order).
pub fn pack_params(items: &[ParamBytes]) -> Vec<u8> {
    let mut v = Vec::with_capacity(items.len() * 4);
    for i in items {
        match i {
            ParamBytes::U(x) => v.extend_from_slice(&x.to_le_bytes()),
            ParamBytes::F(x) => v.extend_from_slice(&x.to_le_bytes()),
        }
    }
    v
}

pub enum ParamBytes {
    U(u32),
    F(f32),
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOUBLE: &str = r#"
struct P { w: u32, h: u32, k: f32, _pad: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> inp: array<f32>;
@group(0) @binding(2) var<storage, read_write> out: array<f32>;
@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    out[i] = inp[i] * p.k + hash2(i32(id.x), i32(id.y), 1u) * 0.0;
}
"#;

    #[test]
    fn runs_a_kernel_when_a_gpu_exists() {
        let Some(gpu) = test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let inp: Vec<f32> = (0..20 * 10).map(|i| i as f32).collect();
        let params = [
            20u32.to_le_bytes(),
            10u32.to_le_bytes(),
            2.0f32.to_le_bytes(),
            [0; 4],
        ]
        .concat();
        let out = gpu
            .run_2d("double", DOUBLE, 20, 10, &params, &[&inp], 1)
            .unwrap();
        assert_eq!(out.len(), 200);
        assert_eq!(out[7], 14.0);
        assert_eq!(out[199], 398.0);
    }

    #[test]
    fn a_broken_kernel_is_an_error_not_a_log_line() {
        let Some(gpu) = test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        // Binding 3 does not exist: the dispatch fails validation.
        let bad = DOUBLE.replace("binding(2)", "binding(3)");
        let params = [20u32, 10, 0, 0].map(u32::to_le_bytes).concat();
        let inp = vec![1.0f32; 200];
        assert!(
            gpu.run_2d("bad", &bad, 20, 10, &params, &[&inp], 1)
                .is_err()
        );
        // The device is fine afterwards, and a different source under the same name is a
        // different kernel.
        let ok = gpu
            .run_2d("bad", DOUBLE, 20, 10, &params, &[&inp], 1)
            .unwrap();
        assert_eq!(ok[0], 0.0);
        let mut s = Session::new(&gpu);
        let a = s.buffer(&inp);
        let b = s.zeros(200);
        s.dispatch("bad", &bad, 20, 10, &params, &[&a, &b]);
        assert!(s.read(&b).is_err());
    }

    #[test]
    fn oversized_runs_are_refused_before_touching_the_gpu() {
        let Some(gpu) = test_support::gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        // 65536² × 4 floats overflowed u32 before; now it is a clean error.
        let r = gpu.run_2d("double", DOUBLE, 65536, 65536, &[0; 16], &[&[]], 4);
        assert!(r.unwrap_err().to_string().contains("buffer limit"));
    }

    #[test]
    fn a_lost_device_hands_nodes_back_to_the_cpu() {
        // A device of its own: this test destroys it.
        let Some(gpu) = test_support::own_gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        let health = gpu.health().clone();
        assert!(!health.is_lost());
        gpu.device.destroy();
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        assert!(health.is_lost(), "the lost callback ran");
        assert!(health.reason().unwrap().contains("Destroyed"));
        let inp = vec![1.0f32; 200];
        let params = [20u32, 10, 0, 0].map(u32::to_le_bytes).concat();
        assert!(
            gpu.run_2d("double", DOUBLE, 20, 10, &params, &[&inp], 1)
                .is_err()
        );
    }

    /// A long session never gets far ahead of the GPU: its submissions wait for the one
    /// before, so wgpu keeps few command encoders. Each encoder it ever needed at once stays
    /// (with the driver memory behind it, ~18 MB under Vulkan on an NVIDIA card): unbounded,
    /// a slow kernel run 3000 times left one per queued submission, and the soak grew by 1 GB.
    #[test]
    fn a_long_session_keeps_few_submissions_in_flight() {
        // A device of its own, so other tests' encoders are not counted.
        let Some(gpu) = test_support::own_gpu() else {
            eprintln!("no GPU; skipping");
            return;
        };
        // Slow on purpose: recording outpaces the GPU, as a big simulation's does.
        const SLOW: &str = r#"
struct P { w: u32, h: u32, _a: u32, _b: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> inp: array<f32>;
@group(0) @binding(2) var<storage, read_write> out: array<f32>;
@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    var v = inp[i];
    for (var k = 0u; k < 256u; k++) { v = fract(v * 1.0001 + 0.37); }
    out[i] = v;
}
"#;
        let n = 1024u32;
        let params = [n, n, 0, 0].map(u32::to_le_bytes).concat();
        let encoders = || {
            gpu.device
                .get_internal_counters()
                .hal
                .command_encoders
                .read()
        };
        let before = encoders();
        let mut s = Session::new(&gpu);
        let mut a = s.buffer(&vec![0.5; (n * n) as usize]);
        let mut b = s.zeros((n * n) as usize);
        for _ in 0..3000 {
            s.dispatch("slow", SLOW, n, n, &params, &[&a, &b]);
            std::mem::swap(&mut a, &mut b);
        }
        let out = s.read(&a).expect("the session ran");
        assert_eq!(out.len(), (n * n) as usize);
        let grown = encoders() - before;
        assert!(
            grown <= 3,
            "{grown} more command encoders kept after one session"
        );
    }
}
