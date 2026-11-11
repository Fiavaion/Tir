//! How much memory a build needs, so a size the machine cannot hold is refused up front with a
//! plain message instead of swapping for an hour. At 8129² one height field is 264 MB, and
//! erosion alone holds about thirty of them.
//!
//! The estimate replays the cook: the same node order and the same release rule as
//! `Engine::cook_nodes`, with each node's own working memory from a table measured on an
//! M5 Pro. On Apple silicon GPU buffers live in the same unified memory, so GPU and CPU bytes
//! add up.
//!
//! Measured at 8129² (resident memory against this model): Alpine Massif 10.4 GB / 8.3,
//! Rolling Hills 10.5 / 8.3, Canyonlands 10.6 / 8.3, Erg Sand Sea 3.2 / 2.5. The ratio is a
//! steady 1.27 (allocator and driver slack), so the model is scaled by `SLACK`. The process
//! footprint can read higher still (13.4 GB for Canyonlands): macOS leaves freed blocks in it
//! until it needs the pages back, which costs nothing when memory is short.

use std::collections::HashMap;
use tir_core::{DataKind, Engine, Graph, NodeId};

/// Process, wgpu device and pipelines, before any field is allocated.
const BASE_BYTES: u64 = 200 << 20;

/// Measured resident memory over the modelled bytes, rounded up (see the module notes).
const SLACK: f64 = 1.35;

/// Share of physical memory a build may plan to use; the rest is for macOS, the app's own
/// preview and whatever else the student has open.
pub const USABLE_SHARE: f64 = 0.65;

/// Bytes per cell a node needs while it cooks, beyond its inputs and its outputs. Measured as
/// peak footprint of `fractal_noise → node` at 4033² minus `fractal_noise` alone, less the
/// node's outputs, then rounded up.
fn working_bytes_per_cell(type_id: &str, gpu: bool) -> u64 {
    match (type_id, gpu) {
        // 20 GPU buffers plus the CPU-side breached surface (Priority-Flood) every few steps.
        ("erosion", true) => 94,
        ("erosion", false) => 64,
        ("hydraulic_erode", true) => 125,
        ("hydraulic_erode", false) => 85,
        // CPU only: some twenty arrays for routing, lakes and carving.
        ("rivers", _) => 95,
        ("flow_wetness", _) => 28,
        // Over hard rock: eight GPU buffers (heights ×2, hardness, share, give, loose, envelope
        // ×2); the CPU reference keeps share, give, loose, the next step and the envelope ×2.
        // Estimated from the buffer count, not measured.
        ("thermal_erode", true) => 40,
        ("thermal_erode", false) => 28,
        ("fill_sinks", _) => 12,
        _ => 8,
    }
}

fn output_bytes_per_cell(engine: &Engine, graph: &Graph, id: NodeId) -> u64 {
    engine
        .registry
        .schema(&graph.nodes[&id].type_id)
        .map(|s| {
            s.outputs
                .iter()
                .map(|o| match o.kind {
                    DataKind::Colour => 16,
                    DataKind::Direction => 12,
                    DataKind::Height | DataKind::Mask => 4,
                })
                .sum()
        })
        .unwrap_or(4)
}

/// Peak bytes a build of `nodes` (as `build` requests them) needs at `res`², including the
/// export of `layer_count` 8-bit paint layers and the 16-bit height image.
pub fn estimate_build_bytes(
    engine: &Engine,
    graph: &Graph,
    nodes: &[NodeId],
    res: u32,
    layer_count: u64,
) -> u64 {
    let cells = u64::from(res) * u64::from(res);
    let gpu = engine.backend.is_some();
    let mut order = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &n in nodes {
        order.extend(
            graph
                .ancestors_topo(n)
                .into_iter()
                .filter(|&id| seen.insert(id)),
        );
    }
    let mut readers: HashMap<NodeId, u64> = HashMap::new();
    for &id in &order {
        for w in graph.inputs_of(id) {
            *readers.entry(w.from.node).or_default() += 1;
        }
    }
    // Live outputs (bytes per cell), as the cook holds them, and what the cache keeps of
    // the ones the cook has let go.
    let mut live: HashMap<NodeId, u64> = HashMap::new();
    let mut released = 0u64;
    let mut peak = 0u64;
    for &id in &order {
        let out = output_bytes_per_cell(engine, graph, id);
        let held: u64 = live.values().sum();
        let cache = (released * cells).min(engine.budget_bytes as u64);
        let work = working_bytes_per_cell(&graph.nodes[&id].type_id, gpu);
        peak = peak.max((held + out + work) * cells + cache);
        live.insert(id, out);
        for w in graph.inputs_of(id) {
            let from = w.from.node;
            if let Some(n) = readers.get_mut(&from) {
                *n -= 1;
                if *n == 0
                    && !nodes.contains(&from)
                    && let Some(b) = live.remove(&from)
                {
                    released += b;
                }
            }
        }
    }
    // Export: the kept outputs, every paint layer at once, the 16-bit height and its PNG.
    let kept: u64 = live.values().sum();
    let cache = (released * cells).min(engine.budget_bytes as u64);
    let export = (kept + layer_count + 4) * cells + cache;
    BASE_BYTES + (peak.max(export) as f64 * SLACK) as u64
}

/// Physical memory of this machine, when the OS says.
pub fn machine_memory_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut v: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: `hw.memsize` is a u64; `v` and `len` describe a buffer of exactly that size.
        let r = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&mut v as *mut u64).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (r == 0 && v > 0).then_some(v)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // SAFETY: sysconf has no preconditions.
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        (pages > 0 && size > 0).then(|| pages as u64 * size as u64)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: MEMORYSTATUSEX is plain data, so all-zero is a valid value; dwLength is set
        // to its size as GlobalMemoryStatusEx requires.
        let mut s: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        s.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: `s` is a valid, writable MEMORYSTATUSEX with dwLength set.
        let ok = unsafe { GlobalMemoryStatusEx(&mut s) } != 0;
        (ok && s.ullTotalPhys > 0).then_some(s.ullTotalPhys)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// Whole gigabytes, rounded up, for messages ("about 21 GB").
pub fn gb(bytes: u64) -> u64 {
    bytes.div_ceil(1 << 30)
}

/// `Err` with a plain-language explanation when a build of `need` bytes at `res`² will not fit
/// in `machine` bytes of memory. `smaller` gives the estimate at another size, to suggest the
/// largest Unreal size that fits.
pub fn check_fits(
    res: u32,
    need: u64,
    machine: u64,
    smaller: impl Fn(u32) -> u64,
) -> Result<(), String> {
    let usable = (machine as f64 * USABLE_SHARE) as u64;
    if need <= usable {
        return Ok(());
    }
    let mut msg = format!(
        "A {res}² build of this project needs about {} GB of memory, more than this computer can \
         spare (it has {} GB, and the system and open apps need about a third of that).",
        gb(need),
        gb(machine)
    );
    let fit = tir_ue::common_sizes()
        .into_iter()
        .filter(|&s| s < res)
        .rev()
        .map(|s| (s, smaller(s)))
        .find(|&(_, b)| b <= usable);
    match fit {
        Some((s, b)) => msg.push_str(&format!(" Try {s}² (about {} GB) instead.", gb(b).max(1))),
        None => msg.push_str(" Close other apps or use a smaller size."),
    }
    Err(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::PinRef;

    fn chain(types: &[&str]) -> (Graph, Vec<NodeId>) {
        let reg = tir_nodes::registry();
        let mut g = Graph::new();
        let ids: Vec<NodeId> = types
            .iter()
            .map(|t| g.add_node(t, reg.schema(t).unwrap().default_params(), [0.0, 0.0]))
            .collect();
        for w in ids.windows(2) {
            g.connect(PinRef { node: w[0], pin: 0 }, PinRef { node: w[1], pin: 0 })
                .unwrap();
        }
        (g, ids)
    }

    #[test]
    fn estimate_scales_with_cells_and_erosion_dominates() {
        let mut engine = crate::make_engine(true);
        engine.budget_bytes = 0;
        let (g, ids) = chain(&["fractal_noise", "erosion", "blur"]);
        let out = *ids.last().unwrap();
        let small = estimate_build_bytes(&engine, &g, &[out], 1009, 0) - BASE_BYTES;
        let big = estimate_build_bytes(&engine, &g, &[out], 8129, 0) - BASE_BYTES;
        let ratio = big as f64 / small as f64;
        assert!((ratio - 64.9).abs() < 0.1, "{ratio}");
        // CPU erosion at 8129²: its working set, its input and four outputs, 84 B a cell.
        assert_eq!(big, (84.0 * 8129.0 * 8129.0 * SLACK) as u64);
        let (g2, ids2) = chain(&["fractal_noise", "blur"]);
        let plain = estimate_build_bytes(&engine, &g2, &[ids2[1]], 8129, 0);
        assert!(plain < big / 4, "{plain} vs {big}");
    }

    #[test]
    fn released_outputs_do_not_pile_up() {
        // A chain holds one node's input and output at a time, however long it is; the cache
        // adds what it keeps, up to its budget.
        let mut engine = crate::make_engine(true);
        engine.budget_bytes = 0;
        let need = |types: &[&str]| {
            let (g, ids) = chain(types);
            estimate_build_bytes(&engine, &g, &[*ids.last().unwrap()], 4096, 0)
        };
        let short = need(&["fractal_noise", "blur"]);
        let long = need(&[
            "fractal_noise",
            "blur",
            "blur",
            "blur",
            "blur",
            "blur",
            "blur",
        ]);
        assert_eq!(short, long);
        engine.budget_bytes = 1 << 30;
        let (g, ids) = chain(&[
            "fractal_noise",
            "blur",
            "blur",
            "blur",
            "blur",
            "blur",
            "blur",
        ]);
        let cached = estimate_build_bytes(&engine, &g, &[*ids.last().unwrap()], 4096, 0);
        let extra = cached - long;
        assert!(
            extra > 0 && extra <= ((1u64 << 30) as f64 * SLACK) as u64,
            "{extra}"
        );
    }

    #[test]
    fn too_big_says_so_and_suggests_a_size() {
        let gib = 1u64 << 30;
        // Need grows with cells: 21 GB at 8129², a quarter of that at 4033².
        let need = |s: u32| (21.0 * gib as f64 * (s as f64 / 8129.0).powi(2)) as u64;
        let e = check_fits(8129, need(8129), 16 * gib, need).unwrap_err();
        assert!(e.contains("8129²") && e.contains("16 GB"), "{e}");
        assert!(e.contains("Try 4033²"), "{e}");
        assert!(check_fits(8129, need(8129), 48 * gib, need).is_ok());
        assert!(check_fits(4033, need(4033), 16 * gib, need).is_ok());
        // Nothing fits: no size to suggest.
        let e = check_fits(1009, 20 * gib, 8 * gib, |_| 20 * gib).unwrap_err();
        assert!(e.contains("smaller size"), "{e}");
    }
}
