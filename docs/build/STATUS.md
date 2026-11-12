# Tír status

**Last updated:** 12 Nov 2026. The cook-engine fix from the audit is in and gated; the round 6 review page is published with a strict re-grade; the audit's decisions are in a form for the owner.

## Where things stand

- **Branch:** `mvp/night-1` is pushed. Nothing is on `main`; merging needs the owner's approval.
- **Round 6** (from the owner's 11 Nov review, owner mean 3.21) is complete, pushed and **ready for the owner's review**.
  - Review page (private): https://claude.ai/artifact/GYZjSmScsotDAFiwzXwRVQ. Feedback saves to its `feedback_r6` collection.
  - Strict re-grade: mean **2.31** (2.22 last round). Up: Estuary Marsh, Salt Flat Ranges, Tundra Lakes (each 2 to 3). Down: none. The grader still calls all four dune Scenes computer-generated.
  - The grader for 11 Scenes (Glacial Trough to River Gorge) compared against one real photo per Scene, not all of them.
  - Renders: `.scratch/review-r6/` (git-ignored). Page sources and notes: the session scratchpad, `review/`.
- **Decisions for the owner:** [questions/2026-11-12-audit-decisions.html](questions/2026-11-12-audit-decisions.html) (nine questions, Export when done). A skipped question means no change.
- **Audit:** results page (private): https://claude.ai/artifact/NLACeu7RakhsyD4AyfUCr5
  - 10 interface bugs fixed, each with a test that drives the real app window.
  - The AI crate hardened against the project's own rules (key, address, one model at a time).
  - 11 smaller fixes in the command line, the core and the Unreal bridge.
  - Two test tools added: interface pictures without a desktop screenshot, and window tests.

## Build and test status

- **Latest gate (cook-engine fix):** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `af7fe5d` | ci: 1245 passed, 0 failed, 17 ignored (51 test runs); river_guide left out.
- **Audit gate:** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `c0ab346` | ci: 1242 passed, 0 failed, 17 ignored (51 test runs); river_guide left out.
  - fmt, clippy `-D warnings` and cargo-deny ran inside it.
  - `-RequireGpu` is new: a GPU test that finds no graphics card now fails instead of skipping.
  - This was the second run. The first failed one Unreal bridge test because a worktree built for "before" pictures shared `target/`, so a test binary held the old bridge script. The workspace crates were cleaned (`cargo clean -p` for each, debug and release) and the gate was run again from nothing. Never share `target/` between a worktree and the main tree.
- **river_guide:** not re-run since `d480723`. No node or kernel code has changed. The cook engine has (`tir-core/src/cook.rs`, which nodes a cook visits when results are cached); its own tests and the workspace tests cover that, and a build from the command line starts with an empty cache. Run river_guide before any merge to `main`.
- **Round 6 gate:**
  - `pwsh scripts/ci.ps1 -SkipSlow` | `d480723` | ci: 1221 passed, 0 failed, 16 ignored.
  - `cargo test --release -p tir-cli --test river_guide` | `d480723` | 13 passed, 0 failed, 1 ignored (4340 s; other builds were running beside it).
- **Soak and app build:** not re-run. The last soak was at `7afa92a`, which passed. The release build output was removed by the clean above; the next release build takes the full time.
- **Quarantined test:** `paint::tests::the_largest_smooth_brush_costs_about_what_a_small_one_does` stays `#[ignore]` (a timing test; passes alone).

## What landed in round 6

- **Detail you can see:** surface detail fixed to the world and faded by pixel footprint, rills in the terrain shader, sharper baked slopes.
- **Cover from the land, not noise:** marsh zones, terraces, upland turf and pavement, crisp wood edges, landform meadow.
- **Dunes rethought:** transverse dunes, barchans and small dunes grown by a slab model that moves sand; laid backs; muted desert sand; coastal cover placed by landform.
- **New nodes:** Thaw Lakes, Alluvial Fans, Fine Relief (hillside gullies from a channel-start rule, rubble on gentle ground; in seven Scenes).
- **Scenes rebuilt from references:** Tundra Lakes, Salt Flat Ranges.
- **Scene fixes:** River Delta branches and fans out, the straight line at the edge of Shield Volcano Coast is gone, Dolomite Towers have snow tops, Hoodoo Badlands beds are coloured.

## What the audit changed

**Interface bugs (each has a test in `crates/tir-ui/src/window_tests.rs` or beside the code):**
1. Backspace and Delete did nothing in any text box, and Ctrl+Z there undid a graph edit: the app took the keys first.
2. Deleting every node left the old terrain on show with "cooking…" spinning for ever and the window redrawing 30 times a second.
3. Opening another project kept the last project's pan and zoom, so its graph could be off screen.
4. A wide graph opened with its last column cut off.
5. Auto-arrange changed the saved positions but nothing moved on screen, and its columns left no room for wires.
6. A long node name pushed the Outliner's Lock button out of the panel.
7. Save As "island v1.2" saved as "island v1.tir".
8. "1000000 yr" did not fit its box: ages now read "850 yr", "25 kyr", "1 Myr".
9. A slider removed after a damaged slider file had been replaced came back on reopen; and after Save As from a project whose history could not be read, the history was never written again.
10. "Ctrl++F" in a hint, stray spaces in a tooltip.

**Interface additions:** Help menu with a Keys and mouse list (the key handler, the menus and the list read one table); Ctrl+N, Ctrl+O, Ctrl+Shift+S, Ctrl+Y; shortcuts right-aligned in menus; File ▸ Exit; tidier status bar (no GPU or cook time in Learning); setting names left-aligned in Details; slider help at body size in Learning; the 32 Scenes regenerated so nodes no longer touch (positions only).

**AI rules:** the Spark address and key are only ever taken together from one file; Spark calls do not follow redirects; a large Spark model plans alone (no second model to look); the Claude key cannot reach a log through debug output; the default Claude model is Sonnet, and `ai-bench --provider claude` needs `--model`.

**Command line, core, Unreal:** `--set` refuses a mistyped setting, node or value; `--provider` refuses a mistyped name; an aborted benchmark exits with an error; graph errors read "node 7 not found" instead of Rust debug forms; a lesson file with no steps fails `lesson-check`; the Unreal bridge reads names outside ASCII correctly on Windows.

**Tools:**
- `TIR_UI_SHOTS=<folder> cargo test -p tir-ui --lib ui_shots -- --ignored` draws 27 screens of the app off screen and writes PNGs (see `ENV.md`).
- `scripts/mkscene.py` writes UTF-8 with LF line ends on every machine.
- The `ci:` line now says what a run left out (river_guide, GPU tests, cargo-deny).

## What changed on 12 Nov

- **Cook engine:** a cook now walks back from the node asked for and stops at the first result the cache still has. Before, every ancestor was visited, so one whose own result had been evicted cooked again although nothing needed it (it bit once a graph outgrew the 2 GB cache).
  - A cached result now carries what the nodes behind it said, so their warnings still show when they are not visited.
  - The progress count is the nodes a cook visits, not every ancestor.
  - Tests: `a_node_behind_a_cached_result_does_not_cook_again_when_its_own_result_is_evicted`, `a_node_not_visited_because_a_later_result_is_cached_still_says_what_it_said`, `a_warning_from_two_nodes_back_is_carried_by_each_result_made_from_it`.
- **Round 6 review page** rebuilt at the usual address with this round's renders, last round's, the references and the strict grader's note per Scene.
- **Decision form** written for the eight audit decisions plus the scratch folder.

## Decisions for the owner

All of the audit's decisions below are in the form linked above, with a recommendation each.

**From the audit:**
1. **North:** Dunes, Strata, Thaw Lakes and Surface Colour take north as -y; DEM, Aspect, Hillshade, Foliage Layer, Hoodoos and Image In take +y. Pick one.
2. **Frozen nodes:** a frozen result lives only in memory, so a reopened project or `tir build` cooks it afresh and can differ from what was on screen. Save the held result, or warn on Build and Send?
3. **Preview and build differ in channel nodes:** Delta, Braided River, Meanders and Tidal Channels draw their random numbers by grid position. Fix to world position (changes their look), or document?
4. **Graph legibility:** a Scene opens at about half size and node titles cannot be read. Options: a larger minimum zoom with scrolling, bigger titles at low zoom, or a left-to-right flow layout (up to 17 columns wide).
5. **Blend, Multiply and Screen:** B is stretched to its own lowest and highest value in the cooked field, so a constant B gives A × 0. Two Scenes (Appalachian Folds, Guided Range) rely on it.
6. **8-bit colour export** uses gamma 2.2, not the sRGB curve.
7. **Recipe graphs** still have touching nodes (they are not made by `mkscene.py`).
8. **89 agent worktrees** are on disk, 87 under `.claude/worktrees/` and two beside the project (`D:\AIprojects\Tir-before-wt`, `D:\AIprojects\Tir-rg`). Remove the ones whose branches are merged?

**From round 6:**
9. Surface detail: strength, and a switch to turn it off?
10. Estuary Marsh: Fields on, or opt-in like the rest?
11. Table Mountain cliff colour; River Delta plain and islands.
12. Dunes: height against spacing; multi-wind Seif and Star dunes later?
13. Salt pan rock islands, paler washes; tundra polygon size.
14. Dolomite snow tops; Dolomite meadow reads too blue-green.
15. Remove the old `fine` layer in the seven Scenes that now have Fine Relief?
16. Meteor Crater ejecta mask.
17. Remake thumbnails and baselines (every Scene changed this round).

**Carried from round 5:** Icecap Nunataks rock colour and name; Crags in Scottish Glen; Chalk Sea Cliffs scrub.

## Gaps

**Real defects, found by the audit and not fixed:**
- **The frame and sea beyond the map show pale under water** in the 3D view.

**Checked and left alone:**
- Rivers' level averaging across a channel was reported as slow at wide rivers. Measured: River Gorge at 2049 builds in 33 s at 150 m and 35 s at 1000 m. Not a problem.
- Crater Field has no population cap, but the count is bounded by the grid and the cook can be cancelled.

**Agent findings not verified:** listed on the results page, with file and line.

**Known limits:** as before (device loss needs a restart; panel widths do not survive a restart; hoodoo caps cannot overhang; Rivers builds at 4096 take 210–260 s).

## Next, in order

1. **The owner reviews round 6** on the review page (verdict, grade and notes per Scene, then Export or tell me).
2. **The owner answers the decision form** and exports it.
3. **Round 7** from that review, plus the decisions that were answered; then thumbnails and baselines, a soak, river_guide and an app rebuild.

Carried over, not started: re-baseline the AI benchmark; DX12 or Vulkan for cooking on Windows; the .NET Framework 4.8 SDK.

## Blockers

None. Merging to `main` waits for the owner.

## References

- Plans and history: [ROUND6-PLAN.md](ROUND6-PLAN.md), [MVP-PLAN.md](MVP-PLAN.md), [CHANGES-2026-11-06.md](CHANGES-2026-11-06.md)
- Tracking: [SCORECARD.md](SCORECARD.md), [SOAK.md](SOAK.md), [SCENE-REBASELINE.md](SCENE-REBASELINE.md)
- Setup: [WINDOWS.md](WINDOWS.md), [ENV.md](ENV.md)
- Guides: [../guide/scenes.md](../guide/scenes.md), [../guide/teachers-guide.md](../guide/teachers-guide.md)
- Unreal: [../ue/plugin.md](../ue/plugin.md)
