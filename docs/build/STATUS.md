# Tír status (6 Nov 2026, after the owner's first MVP test)

## Paused 8 Nov 2026 (laptop moved home); resume with "go"

Overnight look and landform rounds are merged on `mvp/night-1` (pushed, `942f391`). The full write-up of this round replaces this section when the run finishes.

- **Done and pushed:**
  - look round 1 (colour, light, haze), dunes rebuilt, cliffs, colour round 2, detail and Scene fixes (Crest Sharpen);
  - round 4 landform nodes: Crater Field, Ice Cap, Tower Karst, Hoodoos, Meanders, Braided River, Delta, Tidal Creeks;
  - the usability top 5, the Play here camera fix, regenerated picker thumbnails, and the Salt Flat and Erg Sand Sea fixes.
- **Re-grade against the references:** the mean went from 1.88 to 2.75 (25 Scenes up, 7 the same, 0 down). Private review page: https://claude.ai/artifact/GYZjSmScsotDAFiwzXwRVQ
- **In flight:**
  - Branch `look/r4-rivers-fix` (`2bef0ef`, pushed, from `627298a`) fixes a stray sheet-water cell at the River Delta apex.
  - When the laptop went to standby, its `river_guide` gate was running in worktree `.claude/worktrees/agent-af51704bd9fb0ea54`.
  - At `c04e4b5`, river_guide failed in one case: mountain-lakes, ring guide at 1009. `34fdb46` (fill restored) should fix it; it is not confirmed yet.
- **Gates so far:**
  - `cargo clippy -D warnings`, `tir-nodes --lib` 286/0, `tir-learn` 15/0, and the cli lessons, effect_mask, cli and water tests all pass | `c04e4b5`
  - `tir-learn` 15/0 and `lessons` 5/0 | `942f391`
- **Next, in order:**
  1. Finish or rerun `cargo test --release -p tir-cli --test river_guide` on `look/r4-rivers-fix` merged with `mvp/night-1`, and merge it.
  2. Re-render river-delta and redo its thumbnail.
  3. Full `pwsh scripts/ci.ps1`.
  4. 30-minute soak.
  5. Rebuild the app into `target\app-mvp`.
  6. Write the full STATUS.md.
- **Known flake:** `paint::tests::the_largest_smooth_brush_costs_about_what_a_small_one_does` fails under heavy machine load and passes when run alone.

What the owner reported on 5 Nov, and what was done about it, is under "Round 2" below. The night-1 notes are in [MORNING-2026-11-05.md](MORNING-2026-11-05.md); the plan is [MVP-PLAN.md](MVP-PLAN.md). Outputs that changed on purpose: [CHANGES-2026-11-06.md](CHANGES-2026-11-06.md).

## Where things stand

- **Branch `mvp/night-1`**, pushed. It is stacked on `overnight/structural-pass`. **Nothing is on `main`**; it merges only after the owner approves.
- **Last full gate:** `pwsh scripts/ci.ps1` | `f1f4646` | ci: 1114 passed, 0 failed, 14 ignored (48 test runs), including river_guide.
  - `0eeac0a` since then merges the review fixes. Its tree is identical to `fix/review-f1f4646`, where `cargo test -p tir-ui --lib` (380/0/3), `-p tir-core -p tir-nodes --lib` (132/0, 245/0/4), `-p tir-project --lib` (30/0), clippy `-D warnings` and fmt passed.
- **Memory soak:** `TIR_SOAK_MINUTES=30 soak::full_soak` | `0eeac0a` | PASS: growth 111 MB (limit 200), longest cook wait 25.2 s, no cook panics. Was 1009 MB growth on `15d1bb4`.
- **Unreal plugin:** `scripts/ue-plugin-test.ps1` | `2bce9c9` | PASS (not re-run; no plugin or bridge changes since).
- **App for the owner:** `target\app-mvp\Run Tir MVP.cmd`, a release build of `0eeac0a` with a sandboxed `TIR_HOME`. Checked to start and close cleanly.
- **Blockers:** none.

## Round 2 (owner's 5 Nov report)

- **Details panel width snapped back:** the panel's scroll area sized the panel to its content, and slider rows overflowed by a few points each frame. A dragged width now sticks; value boxes have a fixed width.
- **Scenes opening with no viewport:** not reproduced (every Scene, every mode, two window sizes, each node selected). Every side and bottom panel is now capped as a share of the window, so the viewport always keeps at least 40% of the width (tested).
- **Image import and painting:**
  - Image In takes PNG, JPEG, TIFF and EXR, placed in metres and degrees. Drop a picture onto Tír to add it.
  - "Paint this…" and "Paint over this…" are in the node menu and the details panel, in every mode, and don't change your mode.
  - Brush: Shift erases, `[` `]` resize, Done/Esc stop, Clear asks first. Each stroke, clear or drop is one undo step.
- **Wadi Canyon at 4K (straight lines and errors):** all came from the Rivers node.
  - The river's settings were taken from the nearest course point, so they jumped between points. They are now smoothed.
  - Its slope limits worked along the grid's 8 directions; they now work the same in every direction.
  - The stepped floor, sheared faces, wall streaks, the striped strip and the scalloped banks are gone at 4096.
- **Dunes not natural:** rebuilt as a sand-and-wind simulation (Werner 1995, Paris et al. 2019), in three rounds.
  - Crisp crests and slip faces at the angle of repose, with forks, ends and bare ground between dunes.
  - Barchans in Seif Corridors, crescent ridgelets on the Sand Sea, and star dunes with arms.
  - Coastal Dunes now uses the Dunes node. New setting: Sand supply.
- **Memory growth:** graphics-driver memory kept by wgpu's pooled command encoders. Long or cancelled cooks queued many GPU submissions at once; at most two are now in flight.
- **Review:** a fresh review of all of the above found 6 defects. All are fixed with tests (brush keys outside Advanced, promoted dune slider migration, a drop landing in the wrong project, Clear confirmation per layer, help text, layout test threshold).

## Open, in order

1. **The owner's verdicts** on round 2: dunes, Wadi Canyon at 4K, painting, and panel layout.
2. **Rivers cook time and memory at large sizes:** Wadi Canyon at 4096 takes 228 s (158 s before round 2), because its two fast-marching passes are single-threaded. The node holds about 470 MB extra at 4096 and about 1.9 GB at 8192. Next steps: a bucketed queue, and running the bank pass only on cells that change.
3. **Dune limits:** star dune faces still show faint striations; windward slopes on small dunes are about 16° (the steep end of real ones); Coastal has no foredunes or blowouts (they need vegetation in the model). Every preview cook runs the full dune simulation.
4. **Next look item** (proposal in the 5 Nov morning notes): detail erosion on the broad planar ramps (Alpine Range and Alpine Massif).
5. **AI benchmark re-baseline** after the overhaul: DeepSeek, then GLM when the Spark owner loads it.
6. **Graphics backend:** `tir-hal/Cargo.toml` says "Direct3D 12 first", but wgpu picks Vulkan on this PC. Decide whether cooking should prefer DX12 on Windows (untested).
7. **The owner's own actions:** install the .NET Framework 4.8 SDK; optionally update the Vulkan SDK; merge to `main` when happy.

## Known limits, not defects

- After a graphics-device loss, the 3D view needs a restart (eframe can't swap its device). Cooking moves to the CPU and a notice says so.
- Recovery copies from another computer that shares a OneDrive folder are labelled "from <computer>" and are never deleted here.
- Panel widths don't survive a restart (eframe persistence is off).

## References

[MVP-PLAN.md](MVP-PLAN.md), [audit/](audit/), [../research/](../research/), [../research/dunes.md](../research/dunes.md), [SCENE-REBASELINE.md](SCENE-REBASELINE.md), [SCORECARD.md](SCORECARD.md), [SOAK.md](SOAK.md), [../ue/plugin.md](../ue/plugin.md), [../ue/bridge-protocol.md](../ue/bridge-protocol.md), [../foliage/format.md](../foliage/format.md), [ENV.md](ENV.md), [WINDOWS.md](WINDOWS.md)
