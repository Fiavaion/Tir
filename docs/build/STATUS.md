# Tír status

**Last updated:** 8 Nov 2026. The overnight look and landform run was paused while the laptop moved home. Resume with "go".

## Where things stand

- **Branch:** `mvp/night-1` is pushed at `3f560ca`. Nothing is on `main`; merging needs the owner's approval.
- **Phase:** the MVP look pass, driven by a graded comparison of all 32 starter Scenes with real photos and other tools.
  - The look rounds are merged.
  - Round 4 (new landform generators) is merged.
  - Still to do: the river-fix merge and the phase gate (full CI, soak, app build).
- **Re-grade against the references:** mean 1.88 → 2.75, with 25 Scenes up, 7 the same and 0 down. No Scene reaches 4 yet; each reads as its landform but is clearly CG.
  - Erg Sand Sea and Salt Flat and Ranges were fixed after grading and not re-graded.
  - Private review page (guides this phase only; the reference images never ship): https://claude.ai/artifact/GYZjSmScsotDAFiwzXwRVQ
- **In flight:**
  - Branch `look/r4-rivers-fix` (`2bef0ef`, pushed, built on `627298a`) fixes a stray sheet-water cell at the River Delta apex.
  - Its `river_guide` gate was running in worktree `.claude/worktrees/agent-af51704bd9fb0ea54` when the laptop went to standby.

## Build and test status

- **Last targeted gate** | `c04e4b5` | all passed except river_guide:
  - `cargo clippy --workspace --all-targets -D warnings`: 0 warnings
  - `tir-nodes --lib`: 286/0/4
  - `tir-learn`: 15/0
  - `tir-cli --test lessons|effect_mask|cli|water`: 5/6/7/3, 0 failed
- **Since c04e4b5 (Scene specs only):** `cargo test -p tir-learn` 15/0 and `-p tir-cli --test lessons` 5/0 | `942f391`
- **river_guide** | `c04e4b5` | 0 passed, 1 failed: `scene:mountain-lakes ring 1200 m wide @1009`, new sheet 2. Fixed by `34fdb46` (the fill before Landscape Erosion is restored); not yet re-run.
- **Last full CI:** `pwsh scripts/ci.ps1` | `f1f4646` | ci: 1114 passed, 0 failed, 14 ignored. This is stale; everything above has merged since.
- **Last soak:** `TIR_SOAK_MINUTES=30 soak::full_soak` | `0eeac0a` | PASS, growth 111 MB. Also stale.
- **App:** `target\app-mvp\Run Tir MVP.cmd` is built from `7e847c0` (7 Nov), before this run's merges.

## What landed this run (8 Nov, on `mvp/night-1`)

- **Look round 1:** colour per biome (tree line, forest canopy, rock types, fields with hedgerows, snow by slope, aspect and flow), fill light with horizon AO, bluer sky, aerial haze, valley fog, airless preset, water colour, clarity and surf per Scene.
- **Dunes:** rebuilt as analytic forms (transverse, seif, barchan, star, parabolic) with one 33° avalanche pass. The Werner slab simulation is removed.
- **Cliffs:** a per-cell resting angle from hardness, an Alternating strata pattern, plateau lip and apron, and a crater rim cliff with scree and ejecta.
- **Colour round 2:**
  - A Pan input (clay, salt or gravel) and warmer, varied sand.
  - Whole field parcels.
  - Sand and reef under the sea.
  - One open-sea flood fill.
- **Detail and Scene fixes:**
  - New Crest Sharpen node.
  - Less smoothing on the mountain Scenes.
  - Camera, sun and setting fixes in 21 Scenes. For example, the glacial trough is now lit and seen along its valley.
- **New landform nodes:** Crater Field, Ice Cap, Tower Karst, Hoodoos, Meanders, Braided River, Delta, Tidal Creeks. Surface Colour gains Ice and "Steepest plants".
- **Usability top 5:** add-node search (Enter, arrows, multi-word), cancellable cooks with the current node shown, image drop into an unsaved project, an export dialog with a file list and Open folder, and a Scene picker with search, chips and "Make my copy".
- **Play here:** the camera now starts level and no longer jumps when the mouse first moves.
- **Picker thumbnails:** regenerated.
- **Outputs that changed on purpose:** [CHANGES-2026-11-06.md](CHANGES-2026-11-06.md).

## Decisions made without the owner (please confirm)

1. **Forest** shares the Grass paint layer, so the 7-layer contract and the Unreal material are unchanged.
2. **Default lighting:** shadows are darker (the shadow test floor is now 36) and the default haze is 2.2e-5.
3. **Sea node:** "Fill hollows" (off by default; Tundra Lakes only). The Sea also fills pools beside river water up to 8 m above its level (was 5 m), for Estuary Marsh.
4. **Hard rock steepening** is an offset in degrees; 0 gives the old output.
5. **Changed Scenes and lessons:**
   - Wadi Canyon is dry: the Rivers node is removed and its lesson changed.
   - The Meteor lesson changed.
   - The Seif small-dune slider is removed.
6. **Hoodoo Badlands** is now a 1.2 km map so pillars can be resolved. Its sliders are now 6–30 m spacing and 8–60 m height.
7. **Karst towers** are almost fully green ("Steepest plants" at 77°). Showing bare grey faces brings back a grey ring at the foot.
8. **Ground under the sea** is sand or reef in every biome, including volcanic coasts.
9. **Crater Field** density is set as "Crater spacing" in metres. **Ice Cap** strength is set as the thickness 1 km in from the edge, in metres, not a yield stress in kPa.
10. **Erg Sand Sea** no longer has pans: at erg scale they read as snow. Star Dune Field keeps its pans.
11. **Braided River** is in no Scene yet; River Gorge or Glacial Trough are the candidates.
12. **River Gorge** takes 257 s to build at 4096 (was 186 s), the cost of its side streams.

## Gaps

**Real defects:**
- The River Delta apex sheet cell. The fix is on `look/r4-rivers-fix` and still needs its gate.
- The Mountain Lakes river_guide case. Fixed; still needs a confirming run.

**Logged look gaps, most common first** (from the re-grade):
1. Rock and ground surfaces are smooth and one colour: no crags, streaks, gullies or talus (19 Scenes).
2. Land cover ignores the landform: no forest belts on slopes, no trees along rivers, no marsh bands (17).
3. Regular, repeating patterns: field grids, evenly spaced dunes and terraces, a comb of hoodoos, an even karst scatter (15).
4. Cliffs lack a sheer caprock over talus: Monument Buttes, Table Mountain, Wadi (9).
5. Water looks the same everywhere; Mountain Lakes has almost no lakes; the karst river reads white (9).
6. Default light and sky: Crater Field needs a black sky and hard shadows (6).

**Known limits:**
- After a graphics-device loss the 3D view needs a restart.
- Panel widths don't survive a restart.
- Hoodoo caps can't overhang in a heightfield.
- Rivers' fast-marching passes are single-threaded, so builds at 4096 are slow:
  - Scottish Glen about 215 s
  - Wadi Canyon about 210 s
  - River Gorge about 257 s
- **Flaky test:** `paint::tests::the_largest_smooth_brush_costs_about_what_a_small_one_does` fails under heavy machine load and passes when run alone.

## Next, in order

1. Confirm or rerun `cargo test --release -p tir-cli --test river_guide` on `look/r4-rivers-fix` merged with `mvp/night-1` (about 75 min, save the full log). Then merge it, re-render River Delta, and redo its thumbnail with `scripts/scene-thumbs.ps1 river-delta`.
2. Run the phase gate:
   - `pwsh scripts/ci.ps1` (full, with river_guide)
   - the 30-minute soak
   - `cargo build --release -p tir-app --target-dir target/app-mvp`, then update the comment in `Run Tir MVP.cmd`
3. Get the owner's verdicts on the decisions above. Then the next look round, aimed at the top gaps: surface detail and rock colour variation, land cover that follows the landform, and breaking up regular patterns.

Carried over, not started:
- Re-baseline the AI benchmark after the overhaul: DeepSeek, then GLM when the Spark owner loads it.
- Graphics backend: `tir-hal` says "Direct3D 12 first", but wgpu picks Vulkan on this PC. Decide whether cooking should prefer DX12 on Windows.
- Owner actions: install the .NET Framework 4.8 SDK, and optionally update the Vulkan SDK.

## Blockers

None. Merging to `main` waits for the owner.

## References

- Plans and history: [MVP-PLAN.md](MVP-PLAN.md), [CHANGES-2026-11-06.md](CHANGES-2026-11-06.md), [MORNING-2026-11-05.md](MORNING-2026-11-05.md)
- Tracking: [SCORECARD.md](SCORECARD.md), [SOAK.md](SOAK.md), [SCENE-REBASELINE.md](SCENE-REBASELINE.md)
- Setup: [WINDOWS.md](WINDOWS.md), [ENV.md](ENV.md)
- Guides: [../guide/scenes.md](../guide/scenes.md), [../guide/teachers-guide.md](../guide/teachers-guide.md)
- Unreal: [../ue/plugin.md](../ue/plugin.md)
