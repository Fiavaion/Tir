# Soak test

PRD M6 asks for "a 2-hour session of continuous slider edits with no leak above 200 MB". The soak test (`crates/tir-ui/src/soak.rs`) runs the whole app headless on its own wgpu device and drives it one frame at a time, as eframe does. It never opens a window. It opens five shipped Scenes in turn, river-gorge (Erosion, Rivers, Fill Sinks) first. It changes parameters through the node panel's own `commit_param`: slider drags over several frames, enum picks, new seeds, bypass toggles, and undo and redo. Each new edit cancels the running cook, as a real drag does, and about a third of the edits are left to finish cooking. Resident memory (RSS: `task_info` on macOS, `GetProcessMemoryInfo` on Windows, `/proc/self/status` on Linux) is sampled as it goes.

**Pass:** no panics, cooks keep finishing, and RSS grows less than the limit after the warm-up. The warm-up is the first full turn through the Scenes, and it lasts until the cook cache is full. The cache is bounded at `Engine::budget_bytes` (2 GiB) and fills by design. If the cache never fills during the run, growth is measured net of the cache.

Samples are taken only after the cook has finished, because a single reading taken mid-cook swings by a few hundred MB. Growth is the median of the last quarter of the samples after the warm-up, minus the median of the first quarter. A leak shifts the whole level, so it shows up in the medians. The peak is reported as well.

On macOS, each soak frame runs inside its own Objective-C autorelease pool, as AppKit gives the main thread every event-loop turn. Without that pool, the objects Metal autoreleases for each submit were never freed on the test thread. That showed up as roughly 4 MB a minute of growth that the app does not have: `heap` counted `MTLResourceList` going from 136 to 2734 over 21 minutes, with IOAccelerator regions growing alongside. The cook thread needs no pool of its own; the counts were flat with or without one.

The test uses the test build's own Tír folder in the system temp folder, and the Scenes are built into a temp folder of their own. It never touches `~/Documents/Tir`.

| Run | Length | Warm-up | Limit | When |
|---|---|---|---|---|
| `soak::short_soak` | 90 s | 40 s and a full cache (about 50 s) | 300 MB (gross leaks only) | every `cargo test` / `scripts/ci.sh` |
| `soak::full_soak` | `TIR_SOAK_MINUTES` (default 120) | 5 min and a full cache | 200 MB | by hand, before a release |

One line is printed per sample (RSS, cook cache, egui textures, thumbnails, undo depth, log length, cooks finished and requested, Scene), then a summary.

## macOS

```sh
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
TIR_SOAK_MINUTES=120 cargo test -p tir-ui --lib soak::full_soak -- --ignored --nocapture 2>&1 | tee soak.log
```

## Windows (PowerShell)

```powershell
$env:TIR_SOAK_MINUTES = "120"
cargo test -p tir-ui --lib soak::full_soak -- --ignored --nocapture 2>&1 | Tee-Object soak.log
```

`pwsh scripts/ci.ps1` already runs the short soak as part of the normal tests. For a quick check, run the short version alone with `cargo test -p tir-ui --lib soak::short_soak -- --nocapture`. The test profile is optimised, so you don't need `--release`. Without a wgpu adapter, both tests print a line and skip.
