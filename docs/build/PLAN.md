# Tír one-shot build plan (overnight, 28–29 Oct 2026)

Owner decisions taken before this run (28 Oct 2026, evening):
- **Scope:** "Core demo": cook engine, node canvas with live thumbnails, 3D/2D viewport, ≈25–30 nodes including Hydraulic and Thermal erosion, undo + construction log, `.tir` text project, PNG16/R16/EXR export with UE sidecar, 5 Recipes with Simple view, "How is this made?" reveal and Replay, headless `tir build`, Python UE fallback script.
- **Kernels:** WGSL via wgpu compute for this run; `tir-hal` keeps a backend trait so Metal 4 / Slang / CUDA can slot in later. Recorded as an amendment to PRD T5/T6 (see §Amendments).
- **UE:** owner installs UE 5.8 on this Mac. Export + sidecar + Python fallback are verified headless if the install is usable; the TirBridge C++ plugin gets source, protocol and Z-scale unit tests, compiled only if time allows. Live push is not the gate.
- **Repo:** local git only. All Proposed PRD decisions (T2, T3, T5–T16) treated as ratified for this build, with the amendments below.
- **Routing:** Fable 5.1 orchestrates and writes the core code inline (CEM posture). Sonnet agents take research, boilerplate, scans and triage. Opus-high `verify` reviews slices.
- **Milestone-by-milestone execution** (PRD header) is suspended for this run.

## Amendments to the PRD for this run

| # | Amendment | Why |
|---|---|---|
| A1 | Kernels are WGSL (wgpu compute) with CPU reference implementations; Slang/Metal 4/CUDA deferred | slangc not installed; bake-off impossible overnight |
| A2 | Canonical data lives in CPU `Field`s; GPU nodes upload/dispatch/read back. Zero-copy GPU residency (T7) deferred | Reliability of a one-shot; preview sizes (≤1024²) make readback cheap (4 MB) |
| A3 | Node canvas is `egui-snarl` (Atidarla has no code to reuse; PRD Q4 resolved) | Only option available |
| A4 | Beginner palette + full palette both present; ★ nodes prioritised for GPU kernels | Time |
| A5 (29 Oct, morning) | Main erosion is the stream-power model (`erosion`: implicit Braun & Willett solver + hillslope diffusion + talus, outputs flow/wear/deposit) on CPU; the Mei pipe model stays as `hydraulic_erode` but is not the starred node. Colour comes from `surface_colour` (slope/height/flow/deposit, five biomes) rather than height ramps. The viewport lights with sun + ray-marched soft shadows + horizon AO + sky/ground ambient + fog + ACES. App has Learning and Standard modes. | Owner: Recipes looked like abstract graphics, not landscapes; research (Gaea/World Machine workflow, Cordonnier 2016, Schott 2023) says the look comes from fluvial drainage networks plus lighting and slope-aware colour |
| A6 (29 Oct, afternoon) | Rivers and seas are first-class: `rivers` carves channels where drainage area passes a threshold and outputs a water-surface height field; `sea` outputs a flat one; the viewport draws any `water` output as a displaced grid at its own height. Geology nodes `strata` (hardness by layer, into `erosion`), `plateau` (distance-transform caprock/apron profile) and `dunes`. Six new Recipes (Archipelago, Sand Sea, Highland Moor, Canyonlands, Badlands, Fjord Coast); Desert Mesas and Volcanic Island rebuilt; Desert Mesas is now an explorer Recipe (13 nodes). | Owner: mesa and volcano "still bad", others "need improvement", "we need more starter presets"; Gaea research (docs/research/) names stratified cliffs, talus, rivers with depth and seas as the missing ingredients |
| A7 (29 Oct, afternoon) | An Assistant (crate `tir-ai`): plain-language requests become a JSON edit plan that is validated against the node library and applied as ordinary undoable Actions. Default provider is a local model through Ollama (nothing leaves the machine). The Claude API is an explicit opt-in with the user's own key; it sends the request, the node library and the graph description, never terrain data. This is the one deliberate exception to "fully offline": offline remains the default and the app works without any model. | Owner: "have AI embedded into the application, with the option for local processing and cloud API" |
| A8 (29 Oct, evening) | Thirty shipped Scenes (`scenes/<slug>.tir`, compiled into `tir-learn`, File → Open Scene, `tir scenes`, `tir new --scene`): finished landscapes as plain projects, grouped by kind, each with a brief and a saved `[view]` (sun, haze, camera) that the app and `tir snapshot` apply. Projects carry `[view]`; View → "Remember light & camera" stores it. Preview defaults to 1024² with a 256² first pass (`coarse_res`), saved in settings. `dunes` gained `form` (transverse, barchan, linear, star). Erosion routes over sink-filled terrain and lets channels cut gorges through rims; the implicit solve runs per drainage tree in parallel. `surface_colour` gained a `barren` biome; beaches scale with relief; bands start at the shore. The assistant's prompt carries a field guide (`docs/ai/cookbook.md`) and the three library examples closest to the request; `tir corpus` exports every Scene and Recipe as brief → edit-list examples for fine-tuning. | Owner: "dunes are still bad, we should be able to use over 512 on this laptop … make 30 scene files of varying landscapes and use this phase as a way to learn how the application works, this information will feed into the AI functionality" |
| A9 (29 Oct, night) | The Unreal bridge is live without a compiled plugin: Tír writes each push to `~/Documents/Tir/Bridge/<layer>/push-<n>/` and replaces `latest.json` atomically; `tir_bridge.py`, started once in the editor's Python console, polls from the editor tick and imports onto the Tír layer through a `LandscapeTexturePatch`, answering `ack.json` (status, Z-range warning, layer list). Pull is the same in reverse: `pull.json` → the editor exports its merged landscape as EXR + sidecar → the `unreal_landscape_in` node decodes metres. App: "Send to Unreal" window (Send now, Send after every change, Fit the landscape, Pull). CLI: `tir push`, `tir pull`, `tir pull-show`; `scripts/ue-bridge-test.sh` proves both directions headless. The C++ plugin (PRD T9) is deferred: the file bridge gives the PRD's FR-U2/U6 behaviour with nothing to compile on lab machines. | Owner: "move on" after the Scenes pass; the gate before UE integration was the presets |

## Slices (each ends with its tests green and a commit)

| # | Slice | Acceptance | Owner |
|---|---|---|---|
| S1 | Workspace, CI script, `tir-core` graph model + params + fields + extent | `cargo test` green; graph add/remove/connect/validate tests | lead |
| S2 | Cook engine: pull-based, dirty propagation, per-node cache, cancellation token, cook order | tests: only dirty ancestors recook; cancellation stops a long cook; cache hit on unchanged params | lead |
| S3 | Undo/redo + construction log (`history.jsonl`) | tests: every mutating action undoable, log replays to identical graph | lead |
| S4 | `tir-project` `.tir/` format round-trip (project.toml, graph.toml, promoted.toml, history.jsonl), deterministic ordering | round-trip test; git-diff readability test (stable ordering) | lead |
| S5 | `tir-nodes` CPU reference nodes: Shapes, Noise, Combine, Shape modifiers, Masks, Gradient Map (≈28) | per-node unit test; determinism (two runs byte-identical); world-coordinate seeding test (same output at two resolutions, resampled) | lead (boilerplate to Sonnet) |
| S6 | Simulate: Thermal, Hydraulic (pipe), Fill Sinks, Flow/Wetness; age-based stepping | mass conservation test; age→steps mapping test; 512² vs 1024² similarity ≥ 0.9 SSIM at matched scale | lead |
| S7 | `tir-hal` wgpu backend + WGSL kernels for ★ nodes (fBm, ridged, cells, warp, blend, remap, terrace, thermal, hydraulic) | GPU vs CPU parity ≤ 1e-3 relative on 256²; `tir bench` numbers | lead |
| S8 | `tir-io`: PNG16, R16, EXR export; PNG/EXR import; JSON sidecar | round-trip tests; sidecar has UE Z scale per Epic worked example | Sonnet (bounded) |
| S9 | `tir-ue`: UE-valid sizes, Z/XY scale maths, tile naming, resample-to-valid-size, Python fallback script, cheat-sheet | unit tests vs Epic 4207 m → 821.68; valid size table test | lead + Sonnet |
| S10 | `tir-cli`: `tir build`, `tir bench`, `tir lesson-check`, `tir new` | CLI integration tests on a shipped Recipe; determinism of two builds | lead |
| S11 | `tir-viewport`: wgpu displaced grid, hillshade, orbit camera, overlays, 2D view with contours, value probe | screenshot smoke test (headless render to PNG, non-blank, hillshade variance) | lead |
| S12 | `tir-ui`: egui shell with snarl canvas, thumbnails, params panel from schema, search-to-add with synonyms, solo/bypass, undo/redo, promote | app launches; headless egui harness tests for canvas ops | lead |
| S13 | `tir-learn`: 5 Recipes (Rolling Hills, Alpine Range, Volcanic Island, Desert Mesas, River Valley) with promoted sliders, captions, lesson scripts; Simple view; "How is this made?" reveal; Replay scrubber; Predict cards (basic) | `tir lesson-check` passes on all 5; each Recipe builds deterministically; replay reconstructs graph | lead (recipes authored with Sonnet help) |
| S14 | UE headless verification: create UE project, run Python fallback, import exported PNG16 into edit layer "Tir"; TirBridge plugin skeleton | log of headless run; plugin builds (if time) | lead |
| S15 | Hardening: clippy -D warnings, cargo deny, `verify` review pass, soak run of CLI builds, app launch smoke, status doc, scorecard | all green; `docs/build/STATUS.md` written for the morning | lead + verify |

## Testing layers
1. Unit tests per crate (`cargo test --workspace`).
2. Parity tests GPU vs CPU (skipped automatically when no adapter).
3. Determinism tests (byte-identical builds).
4. CLI integration tests (`tests/` in tir-cli) on shipped Recipes.
5. Headless viewport render smoke test (PNG written to target/, checked non-blank).
6. UE headless import run (if UE present) — logged, not gating.
7. `scripts/ci.sh`: fmt, clippy -D warnings, deny, test — run before every commit.

## Research-driven additions considered for the plan
- FastFlow-style GPU flow accumulation (Jain 2024) — deferred; CPU priority-flood + D8/MFD now.
- "Preview fidelity" badge per simulation node — included in schema (cheap).
- Plain-language synonyms in node search ("rain", "cliff", "river") — included.
- Scale reference figure + 100 m grid in viewport — included if time.
