# Tír — status after the overnight one-shot build (29 Oct 2026, morning hand-off)

## Morning pass (29 Oct): realism and Learning/Standard mode

Owner feedback: the Recipes looked like abstract graphics. Changes, all CI-green:
- **`erosion` node** (`crates/tir-nodes/src/simulate/fluvial.rs`): stream-power fluvial incision solved implicitly along the drainage tree (Braun & Willett 2013), hillslope diffusion, talus relaxation, simple sediment drop; outputs height, flow (log drainage area), wear, deposit. Deterministic, O(n) per step, ~2.7 s at 1009² for 120 steps on CPU (rayon). Parameters: age (years), river cutting, slope softening, scree angle, deposition, detail. This replaces `hydraulic_erode` in every Recipe; the pipe model is kept but un-starred (its standing-wave ripples on cones were the "dashed contour" artefact the owner saw).
- **`surface_colour` node**: slope/height/flow/deposit colour model with five biomes (temperate, alpine, desert, volcanic, arctic), snow line, variation, seed; outputs linear RGB. The viewport uses the same model as its default look when no colour node is wired (`View → Look`).
- **Terrace** gained `min_slope` so strata appear only on cliffs.
- **Viewport** (`crates/tir-viewport/src/terrain.wgsl`): sky pass, bilinear height sampling, per-fragment normals, sun with ray-marched soft shadows, horizon-based AO (CPU, uploaded as R8), hemisphere sky + ground bounce ambient, aerial-perspective fog, ACES tone map, Fresnel water plane with shoreline foam. View menu: biome, snow line, shadows, AO, haze, water level, sun. Camera now targets the terrain's mid height.
- **`tir snapshot <project> --out x.png [--res --yaw --pitch --distance --biome --water --set]`** renders headless with the viewport renderer; used to iterate the look without the window.
- **Recipes rebuilt** around erosion + surface colour (+ fine noise after erosion, Gaea-style). Node counts: Hills 7, Mesas 8, Volcano 11, Alpine 7, River 7. Alpine Range is the showcase (8 km extent, snow line 1500 m).
- **Learning / Standard mode** (`View → Mode`, or the button at the right of the menu bar; saved in `~/Documents/Tir/settings.toml`, `TIR_MODE=standard` overrides). Standard hides the Learn menu, Simple view, lessons panel, canvas hint and Recipe grade, opens straight into the graph with the full palette, and keeps promoted sliders as "Project sliders".
- Known rough edges: mesa cliffs show fine vertical rills at 512² preview (erosion on 50° faces); volcano flanks are uniform; no beach band; erosion runs on CPU (GPU port later); preview cook of a Recipe is ~1 s at 512².


## What exists and works

**Build and run**
```bash
export PATH="$HOME/.cargo/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cargo run --release -p tir-app                 # the desktop app (opens the Alpine Range Recipe)
cargo run --release -p tir-cli -- snapshot ~/Documents/Tir/Recipes/alpine-range.tir --out shot.png --res 1009
cargo run --release -p tir-cli -- recipes      # list Recipes
cargo run --release -p tir-cli -- new ~/Documents/Tir/alpine.tir --recipe alpine-range
cargo run --release -p tir-cli -- build ~/Documents/Tir/alpine.tir --res 2017 --out ~/Documents/Tir/out
cargo run --release -p tir-cli -- lesson-check ~/Documents/Tir/alpine.tir
cargo run --release -p tir-cli -- bench        # timings per Recipe at 512² and 1024²
scripts/ci.sh                                  # fmt, clippy -D warnings, cargo deny, all tests
```
`TIR_START=graph|replay|lessons cargo run -p tir-app` opens the app in that view (used for unattended screenshots).

**Crates** (all tests green, clippy clean, `cargo deny` licences ok)
| Crate | What | Tests |
|---|---|---|
| tir-core | graph with stable ids, schemas (world units), pull cook engine with content-addressed cache + cancellation, undo/redo, construction log, replay | 18 |
| tir-nodes | 42 nodes: Shapes (8), Noise (5), Combine (4), Shape modifiers (9), Masks (6), Colour (3), Simulate (Thermal, Hydraulic pipe model, Fill Sinks), Output (3). Every node: schema, help, synonyms, CPU reference, generic cook/determinism test. GPU WGSL kernels for Fractal/Ridged/Billow/Cells noise, Thermal and Hydraulic with CPU-parity tests | 20 |
| tir-hal | wgpu backend (Metal), one-shot `run_2d` and multi-pass `Session` with cached bind groups | 1 |
| tir-kernels | WGSL sources (shared hash/noise mirror the CPU code) | – |
| tir-project | `*.tir/` text format (project.toml, graph.toml, promoted.toml, history.jsonl, lessons/), round-trip + byte-identical re-save | 3 |
| tir-io | PNG16 / R16 / EXR export+import, mask/colour PNG8, JSON sidecar | 7 |
| tir-ue | UE-valid sizes, Z/XY scale (Epic's 4207 m → 821.68 test), 16-bit encoding, tile naming, import cheat-sheet, Python fallback script | 7 |
| tir-learn | lesson format (Predict / Modify / Wire-it-up), `check_lesson`, 5 Recipes built through the construction log with captions and promoted sliders | 3 |
| tir-viewport | wgpu displaced-grid renderer: hillshade, colour, slope/mask overlays, water plane, contours, 2D top-down, value probe; headless screenshot test | 2 |
| tir-cli | `tir new/recipes/build/bench/lesson-check/ue-script/nodes`; integration tests incl. two builds byte-identical, GPU≈CPU | 2 |
| tir-ui / tir-app | egui app: Simple view ⇄ Graph ("How is this made?" reveal), snarl canvas with live thumbnails, solo, bypass, schema-driven parameter panel with promote, search-to-add with synonyms, undo/redo (⌘Z), Replay scrubber with captions, Lessons panel (Predict cards, Modify tasks with hint ladder, Wire-it-up graded by output similarity), Build dialog, native file dialogs | smoke-tested by screenshot |

**Recipes:** Rolling Hills (starter), Desert Mesas (starter), Volcanic Island (explorer), Alpine Range (explorer), River Valley (builder). Opening one writes it to `~/Documents/Tir/Recipes/<slug>.tir`.

**Performance on this M5 Pro (release, GPU):** full Recipe cook at 512² 0.02–0.06 s; at 1024² 0.08–0.44 s (River Valley, two erosions + CPU flow routing, slowest). PT-2 (hydraulic at 1024² ≤ 1.5 s) is met with margin; CPU-only (`--cpu`) is 4–6× slower on erosion. See `tir bench`.

**Erosion quality:** the pipe model grew single-pixel pillars (measured: 659 spike pixels up to 171 m on Volcanic Island at 512²). A bank-slippage relaxation every 4 steps (thermal at 45°) removes them (0 spikes, worst 34 m) on CPU and GPU alike.

**Unreal 5.8 (installed during the night):** headless `UnrealEditor-Cmd … -ExecutePythonScript` runs in ~30 s. The Python fallback (`tir_import.py`, written next to every build) now uses a `LandscapeTexturePatch` as its primary path, which makes UE create a `LandscapePatchEditLayer` of its own, so the student's sculpt layer is untouched (PRD FR-U2). Proven headless on a sample level: the patch layer appears and read-back heights match the exported range. Fallback: render-target import into the named/first layer. Still to do: a warning when the landscape's Z range cannot hold the export range; a test on a landscape created at the sidecar's own layout; the C++ plugin for live streaming. Details: `docs/spikes/ue-headless-import.md`.

## Amendments to the PRD taken during the build (see docs/build/PLAN.md)
A1 WGSL kernels instead of Slang/Metal 4; A2 CPU-canonical data with upload/readback; A3 egui-snarl canvas; A4 beginner palette prioritised. The UE C++ plugin was not started (owner choice: Python path first).

## Review (Opus 5.5 `verify`, fresh context) and what was fixed
20 findings (1 blocker, 6 high, 5 medium, 8 low). Fixed tonight: GPU buffers over the device limit no longer panic (size guard → CPU fallback, adapter limits requested, uncaptured errors logged; `tir build --res 4033/8129` verified); thermal erosion's wrong opposite-direction index (mass is now conserved, asymmetric test added); hydraulic erosion settles suspended sediment at the end; Text parameters survived loading as Enum (Image In path, export name, layer name); undo restored 0 instead of the schema default; undo of a removed output node restores it; coalesced slider drags are one log entry so `compact` matches the undo stack; dangling wires in a loaded project no longer panic the cook thread; lesson checks evaluate normalised params and clamp solutions; thermal falls back to CPU when the GPU declines; Image In cannot read outside the project folder; Blend "screen" used the wrong range; cache byte accounting on replace; resolution and extent validated.

Still open from the review (not fixed tonight):
- Hydraulic sediment transport is semi-Lagrangian and gains/loses ~4 % mass; a flux-form transport is the fix (test documents the bound).
- Cancellation on the GPU is at submit granularity (hundreds of ms at 4096²); long CPU passes (fill sinks, flow, blur) do not check the token.
- Cache key ignores Image In file contents, project_dir and backend (stale result if the PNG changes on disk).
- Slider/move coalescing has no drag-end boundary (edits minutes apart merge into one undo).
- `undo()` pops before applying; a failing inverse would drop the action.
- Blur kernel cap (256 px) and morphology cap (64 px) make preview and 8k builds differ; fill-sinks epsilon is below f32 resolution above ~2 km.
- `History::compact` does not carry `next_id` (ids could be reused after compaction; compaction has no caller yet).

## Known gaps and rough edges (for the UI/UX pass)
- Thumbnails are 64²; node bodies are fixed 96 px.
- The canvas view resets when a project loads (by design) but there is no "frame all" button.
- Replay drives the canvas and viewport but does not animate node appearance.
- "Show me" per-node mini-examples (FR-L8) only show the help sentence.
- Stack view (FR-L3), A/B compare (FR-V3), DEM import (FR-I2), Paint Mask, Group/Macro, Portal are not built.
- Image In resamples to the cook extent rather than reading the image's own metres.
- GPU erosion time is dominated by step count (one dispatch per pass per step); tiling and the Metal 4 backend are deferred.
- Build dialog writes PNG16 + sidecar + cheat-sheet + Python script; weightmaps are not exported.
- No app icon, no DMG, no signing.

## Suggested first manual test (10 minutes)
1. `cargo run --release -p tir-app`. Drag the Simple view sliders; press "How is this made?".
2. Right-click the canvas, type "rain", add Hydraulic Erode, wire it after Thermal Erode, click its thumbnail to solo it.
3. Learn → Replay; then the Lessons panel: Predict → Commit; Modify → drag the slider; Wire-it-up → Start.
4. File → Build / Export… choose a folder, 505², Build. Open the `.unreal-import.md` next to the PNG.
5. In UE 5.8: open any level with a Landscape (or create one), then in the Python console
   `exec(open('/path/to/out/tir_import.py').read())` with `TIR_SIDECAR` set to the JSON, or import the PNG by hand with the cheat-sheet values.
