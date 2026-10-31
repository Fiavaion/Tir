# Tír — status (31 Oct 2026, morning hand-off)

Last updated 31 Oct 2026, evening: all 31 Oct owner answers merged (reach, lessons in picker, pull at real size, Drawn River bends, Unreal splines with road meshes). Earlier: river guide (5C) merged after its fifth review. Earlier: the overnight run of Advanced phases 4–6, materials M3, the Unreal scale and look pass, and the Unreal crash fix.

## Where things stand

- **Branch:** `main` at 689b364, local git only, no open worktrees.
- **Gate:** `scripts/ci.sh` exit 0 at 689b364: **524 tests passed**, 0 failed, 9 ignored. Unreal (logged): `TIR_UE_SCALE=0.25 scripts/ue-bridge-test.sh` pass (pull scaled back before and after reopen); `scripts/ue-spline-test.sh 2` 2/2; 0 crashes. Every slice merged tonight had a fresh-context `verify` review; failed reviews were fixed and re-reviewed or re-tested before merge.
- **Unreal (logged):** after the crash fix, `scripts/ue-bridge-test.sh` 12 runs in a row and `scripts/ue-material-e2e.sh` 5 in a row, 0 crashes (before: 5 of 8 crashed).
- **App:** `dist/Tír.app` rebuilt and notarised from 689b364.
- **Owner questions:** [questions/2026-10-31-decisions.html](questions/2026-10-31-decisions.html) (export goes to Downloads).

## Merged since the 30 Oct evening decisions

| What | Notes |
|---|---|
| Unreal: Size in Unreal, rock triplanar, distance tiling, macro variation, matte rock | real size stays the default; tiling stays in real metres |
| Groups and Outliner decisions | Learning edits groups; double-click opens; Set result follows parents; Invert ignored without a mask; Show/Solo/Lock; presets in Open Recent |
| Materials M3 | textured viewport preview matching the Unreal material; View > Textured preview |
| Scene picker fix | cards wrap; never off-screen |
| Paint Mask (phase 4) | world-metre strokes; Paint/Erase/Smooth brushes; live patch cooks; brush settings saved with the project, not undo steps |
| Paths 5A | Path node (Height, Mask), drawn and edited in the viewport |
| Paths 5B | Direction wire; steered Fractal/Ridged/Billow/Cells, Warp combing, Mountain; Scene "Guided Range"; `lesson-check` catches a step that an earlier prediction left showing nothing (fixed in Alpine Massif, Caldera, Rainforest Hills) |
| Phase 6A | tool palette (V B E S P, [ ]); Outliner path and layer rows; Advanced mode guide and teacher notes; lessons "Mask a group" and "Draw a range" (lessons/advanced/) |
| Unreal Landscape Splines probe | [spikes/ue-splines/FINDINGS.md](../spikes/ue-splines/FINDINGS.md): Python can make splines and meshes, not deform or paint under Tír's patch |
| Paths 5C: Rivers Guide | a Mask on Rivers' Guide pin steers water along a drawn line, only between downhill ways; never carves. Water never climbs, perches on benches, or runs along contours (gates: tests/water.rs, tests/river_guide.rs, 487-case whole-map probe in review). Scene "Drawn River" with lesson. Lake clamp fix changes drawn water (improvements only) in 8 Scenes |
| 31 Oct answers | Direction reach 1500 m; Advanced lessons in the picker (Learning and Advanced); pull returns real size, also after a rescale in Unreal; Drawn River irregular meander; paths go to Unreal as Landscape Splines (guides only; exact names; student splines never deleted; road-mesh checkbox, off by default) |
| Unreal crash fix | `duplicate_asset` left seed layer infos in the editor's object selection; cleared before the seed is destroyed. Test scripts now fail on crashes and stop crash dialogs |

## Still open

**Real defects**
- **Tests used to write the real `~/Documents/Tir/settings.toml`** (startup mode). Fixed in 6A (`tir_home()` under `cfg(test)`); the owner's startup mode may have been changed before the fix (backup from 29 Oct says Learning; it is now Advanced).
- **Engine sample level:** `SimpleForest.umap` in UE 5.8 is still the copy overwritten on 30 Oct. Verify the engine in the Epic Games Launcher.
- Outflow channel cells by lakes stand up to 4.5 m above the lake in the hidden first Rivers of Canyonlands and Wadi Canyon (pre-existing; not in drawn water).

**Deliberate deferrals**
- Unreal-side deformation along paths needs the C++ plugin.
- River guide: on plains steeper than about 19% one perched cell switches steering off above it, so the guided river vanishes rather than leaving the line locally. The lesson and Plain tilt slider stay within 15%. The bench guard adds about 4 s to an 8129² build and undoes 5–21% of steering in Wadi Canyon.
- `river_guide` tests take ~18 min of `ci.sh` in debug; candidates to run in release.
- `materials::tests::viewport_textures_are_decoded_once_and_keyed_by_content` fails under `--release` only (pre-existing on main; passes in `ci.sh`).
- A faint texture repeat on large rock walls from ~6 km (owner's call, in the form).

## Next tasks, in order

1. Small follow-ups from review: always record the actor scale at push (also at 1×); app-wiring tests for the picker and `do_replace`; `ue-bridge-test.sh` older `grep && grep` gates cannot fail under `set -e`, and it should fail on "Caught signal"; investigate the flaky `viewport_textures_are_decoded_once_and_keyed_by_content`.
2. M6 hardening: soak test, accessibility.
3. Later: the AI plan ([AI-PLAN.md](AI-PLAN.md)); ask the owner's four choices by form first.

# Earlier: 30 Oct 2026, end of day


Last updated 30 Oct 2026, evening: session close after Advanced mode phases 1–3, the landscape material builder (M1 + M2 + review fixes) and the river-bank slope limiter.

## Where things stand

- **Branch:** `main` at `cc5c9ba`, clean tree, no worktrees, local git only.
- **Gate:** `scripts/ci.sh` exit 0 at `cc5c9ba`: fmt, clippy -D warnings, cargo deny, **294 tests passed** (run this session after the last merge).
- **Unreal (logged, not gating), run this session after the review fixes:** `scripts/ue-bridge-test.sh` 31/31; `scripts/ue-material-e2e.sh` 13/13 checks, 5 of 5 River Gorge runs with every paint layer filled (the "contains no miplevels" empty-layer bug did not recur after `wait_texture_ready`).
- **App:** `dist/Tír.app` rebuilt with `TIR_NOTARY_PROFILE=tir-notary scripts/package-mac.sh`, notarised (Accepted, staple validated) and open on the owner's desktop.

## Done this session (30 Oct)

- **Rivers:** banks are laid back by a slope limiter (15–32°, regional slope ×1.1, reach eased out) instead of a fading bluff; fixes the line along River Gorge and the trench in River Valley. "Bank roughness" (default 0.6) varies the banks. Rock threshold in `surface_colour` gets noise (strata-type texture). Hoodoo Badlands grid grooves fixed (erosion receiver scatter). Thumbnails re-rendered.
- **Seeds everywhere:** every random stream has a Seed param; the default reproduces old output; Pattern slider first; "New seeds for everything".
- **Advanced mode, phases 1–3** ([ADVANCED-PLAN.md](ADVANCED-PLAN.md)): presets as starting points (Save as My Preset, My Presets shelf, unsaved-changes guard, delete to the Trash); groups on the canvas (frames, collapse, look inside, ⌘G); masks on groups and nodes, Change Mask node, Outliner.
- **Landscape materials** ([MATERIALS-PLAN.md](MATERIALS-PLAN.md)): Material panel (1–8 layers, starter pack of three CC0 Poly Haven sets, any mask), `materials.toml`, sidecar `material` block v1; Unreal builds `M_TirLandscape_<sig>` + `MI_Tir_<label>_<hash>` and keeps values the student changed. All 20 review findings fixed in `cc5c9ba`.

## Gaps

**Real defects / look problems (Unreal)**
- Starter grass reads tan/brown, not green.
- 4 m grass tiling repeats visibly at 100 m (no macro variation).
- Rock stretches on steep walls (top-down projection, no triplanar); rock slightly glossy.
- Copying a student's tweaks from an old `MI_Tir_<label>` instance to the new hashed instance is tested only against a simulated editor.
- No direct check that zero-weight pixels in Unreal show the first layer (fills are verified by the e2e renders only).

**Deliberate deferrals**
- Outliner visibility/solo/lock (owner decision pending).
- Materials M3 (textured viewport preview); Advanced phases 4–6.
- `presets.rs` real-Trash delete test is `#[ignore]` (it touches the user's real Trash).

## Owner decisions, 30 Oct evening ([form](questions/2026-10-30-decisions.html), [answers](questions/tir-decisions-2026-10-30.json))

- **Scale:** real-world size stays the default. Add a "Size in Unreal" scale option, mainly for testing: in the Send to Unreal window and in the project's landscape settings (saved per project). The terrain shrinks evenly, heights included.
- **Unreal material:** grass is fine; triplanar projection on rock only; macro colour variation plus a larger second tiling blended in with distance; rock more matte by default.
- **Groups:** Learning mode can open and fully edit groups; double-clicking a group's name opens it, and Rename moves to the right-click menu; Set result updates parent groups too; Invert is ignored while no mask is wired; Outliner gets show, solo and lock; saved presets go in File → Open Recent.
- **Kept:** fixed paint-layer names; the 65 % memory refusal.
- **Next:** all three of Paint Mask (phase 4), Paths (phase 5, after Paint Mask's picking) and M3 (textured viewport preview).

## Next tasks, in order

1. In parallel: the Unreal slice (scale option plus material look), the groups/Outliner decisions slice, and M3 textured preview.
2. Paint Mask (Advanced phase 4), after the groups slice merges.
3. Paths and Direction (phase 5).

## Blockers

- **UE 5.8 needs a Verify** in the Epic Games Launcher: an earlier viewer-project run saved the PCG sample `SimpleForest.umap` inside the engine folder. The scripts now save `/Game` only.
- Still open: copying student tweaks for every landscape sharing an old instance; the Scene tweaks (Alpine Range hollow, Alpine Massif lakes, Terraced Hills pond) got no answer.

## References touched this session

- [ADVANCED-PLAN.md](ADVANCED-PLAN.md), [MATERIALS-PLAN.md](MATERIALS-PLAN.md)
- `scripts/ue-bridge-test.sh`, `scripts/ue-material-e2e.sh`, `scripts/ue-viewer-project.sh`, `scripts/package-mac.sh`
- `docs/spikes/ue-headless/material_sidecar_sample.json`, `docs/spikes/ue-headless/run_material_e2e.py`
- Viewer project: `~/Documents/Tir/Unreal/TirViewer/TirViewer.uproject` (map `/Game/Tir/RiverGorge_Materials`)

# Earlier: 30 Oct 2026, during the day

## Next: Advanced mode plan (30 Oct 2026)

Presets as building blocks, groups, masks, Paint Mask, Paths and Direction, and a third mode: see [ADVANCED-PLAN.md](ADVANCED-PLAN.md). Phase 1 (presets) comes first, after the Hoodoo erosion fix and an app rebuild.

- Outliner visibility, solo and lock toggles are deferred pending your decision; the Outliner has collapse, select, mask and bypass only.

## Unreal material end to end (30 Oct 2026)

`scripts/ue-material-e2e.sh [scene.tir]` (logged, not gating, about 1.5 min): `tir push --starter-material --fit` of a real Scene (default River Gorge) into a scratch bridge, one headless editor run of `docs/spikes/ue-headless/run_material_e2e.py`, checks written to `ue-test/material-e2e/e2e-check.json`, and six PNGs rendered by a SceneCapture2D in Unreal (overview, mid view, grass/rock close-up; textured instance, then the flat M_TirLayers). It uses `-ExecCmds="py …"`, not `-ExecutePythonScript`, so the editor keeps ticking for shaders and captures. `TIR_E2E_SUN=0` keeps the sample level's own sun angle.

- All 13 checks pass on River Gorge: heights (1.2 m mean off the push), Grass/Rock/Snow/Flow/Deposit layers, `MI_Tir_Landscape` on `M_TirLandscape_<sig>`, 9 textures imported once, tiling 4/8/6 m and quad size set, a re-push reuses everything.
- **Intermittent bug, 2 of 7 imports** (warm DDC): `Weight_<layer> contains no miplevels!`. That weight patch then paints nothing. When it hit Grass, every grass area rendered black. The scripts print that log line when it happens.
- **Viewer project**: `scripts/ue-viewer-project.sh` builds `~/Documents/Tir/Unreal/TirViewer/TirViewer.uproject`, which opens straight into `/Game/Tir/RiverGorge_Materials` (camera "Tir Gorge View", PlayerStart, sun at pitch -40). The reload is checked headlessly.
- **UE 5.8 install needs a Verify** (Epic Launcher → UE 5.8 → Verify): one viewer run on 30 Oct saved the PCG plugin's sample level `SimpleForest.umap` inside the engine folder. The script now saves `/Game` only.
- Look: rock lands on the gorge walls as intended. The starter grass reads tan/brown, not green. 4 m grass tiling repeats visibly at 100 m. Rock streaks on steep walls (top-down projection, no triplanar). No snow on River Gorge, whose peaks reach 1203 m.


## Overnight pass (29–30 Oct): water obeys gravity, erosion drains basins, Unreal paint layers

All merged to `main`, CI green after every merge (143 tests at the end).

**Water.** Rivers route on the true ground (Priority-Flood breaching, `breached_surface` in `simulate/flow.rs`), not over a filled lid, which is what made rivers run straight with right-angle turns, traverse hillsides and climb up to 25 m. Water levels are a running minimum downstream and stay inside their banks; hollows up to `lake_depth` become flat lakes; deeper ones are breached. Rivers must be the last height-changing node (lint in `tir-core/src/lint.rs`, shown in the status bar and to the assistant). `crates/tir-cli/tests/water.rs` builds every Scene and Recipe and fails on any uphill water, water standing on hillsides, or a Sea above its own level; `--example water_check` and `--example river_lines` measure it. Result: 0 uphill in all 41 projects (was up to 77 % of a river's cells on the strict metric).

**Erosion.** The real causes of deep closed basins were pits re-forming between lake refreshes (6403 interior pits one step after a refresh in Alpine Massif) and the fixed map edge. Erosion now routes over the breached surface with ordered receivers between refreshes (no pits, no loops, CPU and WGSL identical), and hollows spilling over the map edge are cut down. Deepest basin: Alpine Massif 614→242 m, Fjord Coast 389→157 m, Glacial Trough 819→352 m; Rivers' deepest cut 660→544 m (Alpine Range), 595→224 m (Alpine Massif). GPU≈CPU 0.065 % of relief (was 0.11–0.14 %). An independent review found and got fixed a Sea that could rise 5 m above its level, and added GPU parity tests for the edge rule and exact ties.

**App GPU bug.** The app's wgpu device used default limits (8 storage buffers); the erosion kernels need 12, so erosion silently failed in the app only (Fjord Coast and Icecap looked flat). The app now requests adapter limits, and GPU erosion declines a too-small device and falls back to the CPU.

**8129² builds.** Alpine Massif 815 s / 20 GB → 172 s / 10.2 GB (outputs byte-identical): one shared cook for height, layers and colour instead of re-running erosion; GPU buffers no longer staged. Builds and pushes estimate memory first and refuse in plain language with a smaller size. Next memory win: Rivers (~95 B a cell).

**Unreal.** Material layers go across the bridge as paint layers on Tír's own edit layer (weight patches on the same LandscapeTexturePatch); a ready-made `M_TirLayers` is assigned when the landscape has none. Layer infos are named via a T3D import (UE Python can't set `layer_name`), target layers through the aliased map. Patch textures are saved assets under `/Game/Tir/Patches/`, so the layer survives save and reopen (proven headless with a second editor run). Fit now anchors on the landscape's bounds corner (the PCG sample's components start away from the actor). Bridge file names are confined to the push folder. `scripts/ue-bridge-test.sh` passes (heights, 7 layers, reload).

**New.** `dem_in` node (SRTM `.hgt`, GeoTIFF, ESRI `.asc`; real metres; north up; size reported). Recent projects (startup reopens the last one; File ▸ Open Recent; picker row); opening a shipped Recipe or Scene keeps a changed copy as "<slug> (your edits N).tir". All 30 Scenes have 3–5 world-unit sliders and a lesson that passes `tir lesson-check` (generated from the specs by `scripts/mkscene.py`). The assistant renders its result, a local vision model (`qwen3.6:35b`) judges it and gets one correction round; examples are chosen by meaning (`qwen3-embedding:0.6b`, cached). Guides: `docs/guide/getting-started.md`, `teachers-guide.md`, `scenes.md`; README rewritten.

**Fixed scenes.** Estuary Marsh now has its drowned valley (a negative `ridge_line` height had been clamped to 0); Salt Flat's pan is flat and white; Rolling Hills' stepped grey river trenches are gone; Scottish Glen keeps its loch.

**Hardening (release audit: 0 blockers).** Claude key in the macOS Keychain (migrated out of settings.toml); assistant talks only to localhost Ollama; `image_in`/`dem_in` cannot read outside the project; DEM size caps; a bad history line no longer stops a project opening; settings read and written as TOML with a backup; Info.plist explains the Documents prompt; no startup panic without a GPU; Settings no longer blocks the UI fetching models; UI: Learning | Standard switch, one "Sea level" control, "Browse all scenes…".

**Open, not done**
- North orientation of `dem_in` through PNG export into Unreal is unverified with a real DEM (`image_in` and export do not flip rows; `dem_in` does, by the Field convention).
- The DEM's real size is reported, not applied to the project extent.
- Not watched live in a windowed Unreal editor: paint layers and save/reopen (headless runs pass). Lab Macs may lack the Automation Utils plugin used to wait for texture compiles.
- Seed for river courses is fixed (Rivers/Erosion have no seed param).
- Wadi Canyon's "perched" share (plateau streams near rims) is high; looks right, worth a look.


## Late pass (29 Oct): live Unreal test, weak scenes, GPU erosion, signed app

**Unreal, live in the editor window** (first time; earlier proofs were headless). Three faults found and fixed in `tir_import.py`/`tir_bridge.py`:
- The windowed editor opens a modal "Insert New Landscape Edit Layer" dialog the first time a patch layer is made, which blocked the push. The import now switches `LandscapeSettings.bShowDialogForAutomaticLayerCreation` off for the import and restores it (only reachable as `find_object("/Script/Landscape.Default__LandscapeSettings")` with the C++ property name; `set` console commands are blocked in the editor).
- Fit assumed the landscape had the push's vertex count. It now scales each axis from the landscape's own quads, and the ack warns when the landscape is not square or has fewer vertices than the push. Fit also frames the editor camera on the terrain.
- Pull keeps the landscape's aspect.
Live numbers (1009², Dolomite then Caldera): first push imported without a click; second push → ack 5 s (4 s build + ~1 s import); pull 1 s. Note for testing: launching with `-ExecutePythonScript` quits the editor after the script's work; use `-ExecCmds="py script.py"` for a live session.

**Scenes.** Alpine Massif, Coastal Dunes, River Gorge, Terraced Hills rebuilt (lessons in `docs/ai/cookbook.md`). `surface_colour` has an optional `sand` mask input; `terrace` fades steps narrower than ~2 cells. The other 26 are byte-identical.

**GPU erosion.** `erosion` runs on the GPU when present (receivers, pointer-doubling area with integer atomics, exact pointer-jumping implicit solve, stencil diffusion/talus); sink fill stays on CPU every 16 steps. Alpine Massif build: 1009² 3.8→1.3 s, 2017² 16.8→5.7 s, 4033² 89→26 s. GPU≈CPU (mean diff 0.11 % of relief), GPU runs bit-identical; `--cpu` gives the reference. GPU path holds ~19 full-size buffers (~5 GB at 8129², not yet run).

**Full-size builds (8129²).** First runs since GPU erosion: Alpine Massif took 815 s and a 20 GB peak, because at 264 MB a field the 2 GB cook cache held only a few, so the paint layers and colour preview re-ran the erosion. Now a build is one cook (`Engine::cook_nodes`) that drops each output after its last reader, GPU `Session::zeros` no longer stages a copy of every buffer, and the CLI build runs without a cache: Alpine 173 s / 10.4 GB resident, Rolling Hills 169 s / 10.5 GB, Canyonlands 145 s / 10.6 GB, Erg Sand Sea 21 s / 3.2 GB; outputs byte-identical. Builds and pushes estimate their memory first (`tir_cli::memory`, per-node table measured on the M5 Pro) and refuse in plain words with a smaller size when it exceeds 65 % of the machine (CLI `--ignore-memory` overrides; the app's Build and Send to Unreal windows show the estimate or the warning). On a 16 GB Mac these scenes are refused at 8129² and offered 4033². The largest buffer at 8129² is hydraulic's 1.06 GB flux; this adapter allows 4 GiB per binding. Rivers (CPU, ~95 B a cell) is the next thing to slim.

**Packaging.** `scripts/package-mac.sh` → `dist/Tír.app` + `dist/Tir-<ver>-arm64.dmg`, Developer ID, hardened runtime; icon from a Caldera render (`packaging/macos/`). Notarisation runs when `TIR_NOTARY_PROFILE` is set; the owner must first run `xcrun notarytool store-credentials tir-notary --apple-id … --team-id 9RWD38STJV`. First launch asks for Documents access (Tír keeps Recipes/Scenes in `~/Documents/Tir`).

# Earlier: night hand-off (29 Oct 2026)

## Night pass (29 Oct): the Unreal bridge, live, both ways, no plugin

Owner: "move on" (to Unreal integration) after the Scenes pass. CI-green; headless round trip proven on this Mac with UE 5.8 (`scripts/ue-bridge-test.sh`, ~70 s).

**How it works.** Files, not sockets, so nothing has to be compiled or installed in Unreal:
- **Push.** Tír builds the terrain at the chosen size (505…8129) into `~/Documents/Tir/Bridge/<layer>/push-<n>/` (PNG16 + sidecar + colour + the two Python scripts) and then replaces `latest.json` in one rename. In the editor, `tir_bridge.py` (one line in the Python console, shown in the window with a Copy button) polls that file every half second from the editor tick and imports a new sequence number through a `LandscapeTexturePatch` onto its own edit layer. It answers `ack.json`: ok/failed, message, a warning when the landscape's Z range cannot hold the terrain, the level's edit layers. The window shows the answer within a second.
- **Fit.** "Fit the landscape to the terrain" moves and scales the Landscape actor to the sidecar's transform (1 m = 1 m). Off by default because it changes the student's landscape; without it the Z-range warning says what to set.
- **Send after every change.** When ticked, every settled preview cook (one second after the last change, one push in flight) is built and pushed. Builds at 1009² take a few seconds on this Mac, so the loop is "edit, look, it is in Unreal".
- **Pull.** "Pull landscape from Unreal" writes `pull.json`; the editor exports its merged landscape (`landscape_export_heightmap_to_render_target` → EXR) with a sidecar carrying the actor transform and bounds. The new `unreal_landscape_in` node (Shapes) decodes Unreal's R/G 16-bit encoding into metres and stretches it over the project extent; the app clears the cook cache when a pull answer arrives so the node refreshes. Sculpt in Unreal, erode in Tír, push back on the Tír layer.
- **CLI.** `tir push <proj> [--res --layer --fit]`, `tir pull [--layer --res]`, `tir pull-show`. `scripts/ue-bridge-test.sh` pushes Rolling Hills at 505², asks for a pull, runs `UnrealEditor-Cmd` once on the probe project with `docs/spikes/ue-headless/run_bridge.py`, and checks both acks; last run: imported onto `LandscapePatchEditLayer_0`, pulled back as 505×505 over 3024 m, heights 301.8–446.2 m (inside the pushed 301.8–523 m).

**Not done / caveats**
- The C++ plugin (PRD T9: TCP or shared memory, patch bound by name, bake) is deferred; the file bridge covers FR-U2 and FR-U6. World Partition tiled pushes (FR-U8) are not started.
- The pull takes the first Landscape actor and the merged result of all layers; choosing a layer or a landscape by name is not exposed.
- The pulled extent comes from the actor's bounds; a rotated landscape would be wrong.
- Not watched in the editor window (screen locked): the live tick path (`register_slate_post_tick_callback`) is exercised only by its `process_once`/`process_pull` functions in the headless run.
- Lines in the UE log appear twice (print and unreal.log both reach stdout); cosmetic.

**How to look**
```bash
cargo run --release -p tir-cli -- push ~/Documents/Tir/Scenes/alpine-massif.tir --res 1009 --fit
# in Unreal's Output Log (Python): the one-liner printed above, then watch the layer appear
scripts/ue-bridge-test.sh                       # headless proof, needs UE 5.8
```

# Earlier: evening hand-off (29 Oct 2026)

## Evening pass (29 Oct): thirty Scenes, 1024² preview, dune forms, the assistant's field guide

Owner at the end of the afternoon: "dunes are still bad, we should be able to use over 512 on this laptop, I want to be able to be excited about this application … make 30 scene files of varying landscapes and use this phase to learn how the application works; this information will feed into the AI functionality". Everything below is CI-green.

**Preview resolution.** Default is now 1024² (View → Preview resolution: 256/512/1024/2048, saved in `~/Documents/Tir/settings.toml`). Every cook runs a 256² pass first and shows it at once ("refining…" in the status bar), then the full pass replaces it. The erosion's implicit solve now runs per drainage tree in parallel (`stack_segments` + a shared-pointer write into disjoint trees), so a Recipe cooks in 2.8–4.1 s at 1024² and 0.7–1.1 s at 512² on this Mac.

**Dunes.** `dunes` has a `form`: transverse (linked sinuous ridges with a barchanoid bow), barchan (isolated crescents, horns downwind), linear (seif ridges along the wind, ending and pinching), star (packed pyramids with three sharp ridges each). Crest spacing stretches across the field, the envelope swells and dies along the crests, slip faces fall at 32°. Sand Sea is now big transverse dunes with small barchans climbing their backs, lit by a 20° sun from the south-west. What made the difference in the end was the light: dunes need a sun at 16–24° across the wind.

**Per-project view.** `project.toml` has an optional `[view]` (sun_altitude, sun_azimuth, haze, yaw, pitch, distance). The app applies it on open (Recipes and Scenes all carry one); View → "Remember light & camera" writes the current one back; `tir snapshot` uses it unless `--yaw/--pitch/--distance/--sun-alt/--sun-az/--haze` override.

**Scenes.** Thirty finished landscapes in `scenes/<slug>.tir/`, built from `scenes/specs/<slug>.json` by `scripts/mkscene.py` and compiled into `tir-learn` (`all_scenes`, `build_scene`). File → Open Scene (grouped: Mountains, Volcanic and craters, Desert, Coast and water, Temperate and tropical); `tir scenes`; `tir new x.tir --scene <slug>`. `scripts/scene-shots.py [slugs…]` rebuilds, renders every scene with its own view and tiles them into a contact sheet (`tir contact`), which is how they were judged, at `--res 505`. The test cooks all thirty at 65².

**Erosion.** Drainage is routed over a sink-filled copy of the surface (refreshed every 16 steps), so closed basins drain through their sill instead of trapping every stream; under a lake nothing is cut. Channels with a real catchment keep cutting through faces steeper than the scree angle (gorges through rims); only hillslope cells roll off. Deep closed basins in ridged noise still leave lakes or, with `fill_sinks` before erosion, flat floors: tilt the base or use fill_sinks (see the cookbook).

**Colour.** `barren` biome (regolith, no life). Beach band width scales with relief (a flat delta is no longer all beach). With `sea_level` set, height bands start at the shore, so a volcano in the sea is green at its foot. `snow_line` 9000 is now truly no snow.

**Assistant.** The prompt now carries `docs/ai/cookbook.md` (the field guide written from building the scenes: graph shape, extents and heights per landscape, node-by-node values, pitfalls) and the three Scenes/Recipes whose name and brief best match the request, as compact graphs to copy from. `tir corpus --out tir-corpus.jsonl` writes all 41 examples as brief → graph → edit list (the exact reply shape) for fine-tuning or evaluating local models. Verified with `qwen3.6:35b`: "Build a desert of big star dunes under a low evening sun, with small dunes in the gaps" on an empty project → star dunes + barchans + blend + thermal_erode + desert colour, applied and rendered.

The planner now also rejects plans that leave the graph uncookable (a required input unwired, a mask or colour wired into a height input) and sea levels outside the terrain's height range; both feed the automatic correction round, which is what the local model needs most (its first answer to "turn the hills into a rocky coast" put the sea at 0 m under 150 m hills, then unwired the warp).

**Scene verdicts at 505² (contact sheets in the session scratchpad).** Strong: Erg Sand Sea, Star Dune Field, Caldera, Monument Buttes, Karst Towers, Dolomite Towers, Table Mountain, Salt Flat and Ranges, Meteor Crater, Atoll Lagoon, Glacial Trough, Mountain Lakes, Icecap Nunataks, Wadi Canyon, Chalk Sea Cliffs, Shield Volcano Coast. Fine: Seif Corridors (still fairly regular), Scottish Glen, Appalachian Folds, Hoodoo Badlands, Crater Field, Rolling Farmland, Rainforest Hills, Tundra Lakes, River Delta, Estuary Marsh. Weakest: Alpine Massif (a flat filled basin floor in the middle), Coastal Dunes (foredunes read as plough lines), River Gorge (the gorge is subtle from the default camera), Terraced Hills (contour aliasing at 505; fine at 1024).

**Rough edges**
- `fill_sinks` inside erosion costs ~0.3 s per 1024² cook; a GPU port of erosion is still the next real speed step and the enabler for 4k builds.
- Dune crests are a slope discontinuity, so at 505 the small barchans' brinks show dotted; at 1024 they are clean.
- The assistant still cannot see the picture; example retrieval is word overlap, not embeddings.
- Scenes have no lessons or promoted sliders (Recipes do).
- The screen was locked for the last part of the pass, so the 1024² progressive preview and the "refining…" status were not checked in the app window, only through the same renderer in `tir snapshot` and the unit tests.

**How to look**
```bash
TIR_RECIPE=sand-sea TIR_MODE=standard cargo run --release -p tir-app      # 1024² preview, saved light
cargo run --release -p tir-cli -- scenes
cargo run --release -p tir-cli -- snapshot scenes/star-dune-field.tir --out x.png --res 1009
/opt/homebrew/bin/python3 scripts/scene-shots.py --out target/shots erg-sand-sea star-dune-field
cargo run --release -p tir-cli -- ask x.tir "add a sea at 200 m" --model qwen3.6:35b --apply
cargo run --release -p tir-cli -- corpus --out tir-corpus.jsonl
```

# Earlier: afternoon hand-off (29 Oct 2026)

## Afternoon pass (29 Oct): rivers, geology, six new Recipes, the Assistant

Owner feedback at midday: Desert Mesas and Volcanic Island still bad, the others improving, more starter presets wanted, Gaea's gallery and tutorial playlist as the bar, and AI in the app with local and cloud options. Research notes from both are in `docs/research/` (node taxonomy and workflow; what the playlist teaches). Everything below is CI-green (`scripts/ci.sh`: fmt, clippy -D warnings, cargo deny, all tests).

**New nodes** (all with schema, help, synonyms, CPU reference, tests)
- `strata` (Shape): rock layers of varying thickness and hardness, tilt, roughness → `hardness` and `layer` masks. Wired into `erosion`'s hardness input it gives benched cliffs.
- `plateau` (Shapes): mask → flat top, vertical caprock, scree apron at an angle, via an exact Euclidean distance transform (`geology::nearest_to`, Felzenszwalb).
- `dunes` (Shapes): transverse dunes with a gentle windward slope and a steep slip face, wind direction, sinuosity.
- `rivers` (Simulate): drainage area on a sink-filled copy, channels where area ≥ a catchment in km², width and depth growing with area, a flat valley floor option, `fill` (how full the channel is), outputs height / `water` (surface height field) / rivers mask / depth. Channels are blurred one cell to hide the D8 staircase.
- `sea` (Simulate): flat `water` at a level, merged with an optional rivers water input; shore and depth masks.
- `surface_colour` gained `sea_level` (beach band), per-biome vegetation height share and slope thresholds (volcanic flanks stay green at 30°).
- `erosion`: incision rolls off on faces steeper than the scree angle (no more parallel rills on cliffs); the diffusion sub-step cap is gone (it produced NaN at 1009² with strong smoothing: Highland Moor rendered as sky).

**Viewport**: any node with a `water` output is cooked and drawn as a water grid at its own height (binding 7, `water_lin`); the flat "Water" checkbox still works and the two merge. Sun lower (30°) and warmer, micro-relief bump on slopes, height-banded colour breakup on steep faces (stops stretched cliffs looking brushed). Palettes retuned (desert redder, alpine rock darker, temperate less yellow).

**Recipes** (11): Rolling Hills, Archipelago, Sand Sea, Highland Moor (starter); Desert Mesas, Volcanic Island, Alpine Range, Canyonlands, Badlands (explorer); River Valley, Fjord Coast (builder). Mesas now come from a warped-noise footprint → `plateau` → `strata` → `erosion`; the volcano is a concave cone with a parasitic cone, ribs, a coastal dome, a shelf sea floor and `sea_level` colour. Every Recipe has predict / modify / wire-it-up lessons; the recipe test cooks all of them.

**Assistant** (`crates/tir-ai`, panel via the "Assistant" button in the menu bar, `TIR_ASSISTANT=1` opens it at start; CLI `tir ask <project> "<request>" [--apply] [--provider local|claude] [--model …]`)
- Prompt = node library (types, pins, params with ranges and units) + current graph + output height range + teaching voice in Learning mode.
- The model answers JSON `{say, edits[]}`; `plan()` resolves aliases, validates types, params and pins, clamps values, and emits Actions (add/set/wire/unwire/remove/bypass/output). The panel shows the plan; Apply runs it through `Core::apply` so ⌘Z undoes it. One automatic correction round when a plan fails validation.
- Providers: Ollama (`/api/chat`, `format: json`, `think: false`; model list from `/api/tags`) and the Claude API (raw Messages API, `anthropic-version 2026-10-21`, structured output via `output_config.format`, effort low, refusal stop reason surfaced). Settings in `~/Documents/Tir/settings.toml` under `[assistant]`.
- Verified end to end with `qwen3.6:35b` on this Mac: "make the hills twice as tall and add a sea at 150 m…" → set height 1200, add sea wired after the detail blend, set colour sea_level 150, applied and saved. First call waits for Ollama to load the model (about 2½ min for a 22 GB model); later calls take seconds.

**Second afternoon round (owner: Sand Sea repetitive, the rest "not good enough", judged at the 512² preview)**
- Rivers carve against a blurred channel outline (union with the true cells), which removes the 45° staircase walls on Canyonlands and the ragged river banks.
- Dunes rebuilt: crest trains that swell and die (so trains end and join), a second train at an angle, a short steep slip face; Sand Sea retuned.
- Lowland patchwork colour (fields and woods on gentle ground, wobbled Worley cells, saturating with variation) for temperate and alpine; the moor and hills stop reading as one flat green.
- Cliff bedding shows in patches, rock and snow darker; Rolling Hills more relief, Badlands more relief and a steeper scree angle, Canyonlands wider valley floors and more deposition.
- Every Recipe is now checked at `--res 505`, the same as the app preview, not only at 1009.

**Rough edges, in priority order**
- Canyon rims at 512² preview still show 45° steps from steepest-descent routing (the one-cell blur helps; a multiple-flow-direction router would fix it).
- Erosion remains CPU-only (preview cook of a Recipe ≈ 1–1.4 s at 512²).
- Sand Sea crests are soft; Badlands is pale; Alpine rock is still bright; no orographic rain, no sediment classes, no snow drift.
- The assistant does not see the picture; it works from the graph and the height range only. The local model occasionally invents a parameter (now skipped with a warning instead of failing).
- `tir snapshot` has no sun controls yet.

**How to look**
```bash
cargo run --release -p tir-app                         # opens Alpine Range; File → Open Recipe for the other ten
TIR_RECIPE=canyonlands TIR_MODE=standard TIR_ASSISTANT=1 cargo run --release -p tir-app
cargo run --release -p tir-cli -- snapshot ~/Documents/Tir/Recipes/fjord-coast.tir --out x.png --res 1009 --pitch 24 --distance 0.9 --yaw 40
cargo run --release -p tir-cli -- ask ~/Documents/Tir/Recipes/rolling-hills.tir "add a lake in the lowest valley" --model qwen3.6:35b
```

# Earlier: morning hand-off (29 Oct 2026)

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
