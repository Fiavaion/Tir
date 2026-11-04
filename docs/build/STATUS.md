# Tír — status (4 Nov 2026, Rivers straight-line fix merged; Landscape Erosion grooves fix in progress)

Read this first. Morning notes for the overnight pass: [MORNING-2026-11-03.md](MORNING-2026-11-03.md). Windows setup: [WINDOWS.md](WINDOWS.md).

## Where things stand

- **Branch:** `overnight/structural-pass` (pushed, 38 commits ahead of `main`). **Not merged to `main`**: it merges only after the owner approves the look.
- **Test status (last records):**
  - Full: `cargo test --workspace --no-fail-fast` | 4aea5ac | 671 passed, 2 failed, 10 ignored. The lessons failure was fixed in b0d4686; river_guide is covered below.
  - `cargo test -p tir-cli --test river_guide` | 690669a | 11 passed, 2 failed, 1 ignored (3198 s). The failures:
    - `stressed_guides_keep_the_water_on_the_ground`: riverbeds climbed at terrace edges. Fixed in 708e348; the rivers unit tests are 22/0 there.
    - `guides_on_every_shipped_landscape_keep_the_water_on_the_ground`: this failed before the change too. Base fails 22 cases and the branch fails 27, all perched or sheet water of 1–6 cells, with 0 climbs. Not yet investigated.
  - `cargo test -p tir-nodes --lib simulate` | 85848d2 (cherry-picked as 82c077a) | 63 passed, 0 failed. Clippy and fmt clean.
  - `cargo test --release -p tir-cli --test water` | 85848d2, before a clippy-only edit | 3 passed, 0 failed.
  - river_guide stressed test | 85848d2, before the clippy-only edit | 1 passed. The shipped-landscape test now fails 26 cases (27 at 708e348).
  - No full CI on the branch tip yet. It is due at the phase gate.
- **Blockers:** none. The owner arranges Spark large-model swaps.

## Done 3–4 Nov

| What | Notes |
|---|---|
| Rivers widen downstream (9828697, 690669a, 708e348) | Width grows with drainage area, from Start width (default 2 m) to Mouth width (default 50 m). Width also varies with slope. Thin streams draw at sub-pixel cover. Depth follows the width. A final pass stops the bed from rising downstream. Old `width` loads as start = W, mouth = 5W (`tir-core/src/migrate.rs`, `NodeSchema.migrate`). Seven recipes and 16 scenes were retuned, and the AI cookbook teaches the new settings. The owner said the rivers are "better" |
| AI plan step 1 (ad722bd, 76e3f58, b4d3712, 0690712) | Plans are auto-repaired, the AI can reply with a whole graph, and `tir ai-bench` repeats runs over 30 briefs. Spark large models get `thinking:false` |
| DeepSeek (Spark `large-deepseek`, spec decoding off) | Same 15 briefs: before 1/15 → edits 5/15 → graph 6/15; Sonnet medium reference 9/15. Across all 30 briefs: edits 10/30 (7 plan or cook failures), graph 10/30 (2). Results are in `target/bench/ds-*`. A single run is noisy by about ±3 |

## Straight rivers (owner report, 4 Nov)

In Alpine Range, the owner found a ruler-straight thin channel near the west edge, and a nearly straight east–west tributary.

- **Rivers fix, merged as 82c077a.** Rivers used D8 steepest descent, which sends each cell's water to its single steepest downhill neighbour. On smooth slopes that ruled courses into straight lines along the grid. Now `wandering_receivers` makes a seeded D-infinity draw for river cells:
  - only strictly lower neighbours are taken;
  - hollows keep breached routing.

  In Alpine Range, the share of river on straight runs of 48 or more cells fell from 3.6% to 0%. The test is `a_river_down_a_smooth_slope_is_not_a_ruled_line`. The visible change is small.
- **Main cause, still open: Landscape Erosion.** Its coarse fluvial network (`fluvial_with`, a grid of about 40 m, B-spline upsampled) cuts straight grooves along the grid axes and diagonals, and Rivers follows them. Adding noise to the finished height doesn't help; that was tried.
- **In progress.** The owner approved this approach:
  - a seeded D-infinity draw in Landscape Erosion's routing;
  - seeded variation in erodibility (rock hardness), not in height.

  An implement agent is building it in a worktree, on branch `fix/erosion-straight-grooves` (from 82c077a). It will deliver:
  - a before-and-after straightness table (`examples/river_lines.rs`) for every eroded landscape;
  - pictures in `%TEMP%\claude\d--AIprojects-Tir\49d73aa6-1f16-4238-9799-b10a66449671\scratchpad\erosion-grooves\`;
  - a test.

  Every eroded scene will change. The owner sees the pictures before it merges.

## Known gaps

- **Real defects:**
  - straight grooves from Landscape Erosion (in progress);
  - the river_guide shipped-landscape case above;
  - the widest river trunks can have slightly jagged banks.
- **Deferred:**
  - scene thumbnails still show the old rivers;
  - `crates/tir-cli/examples/river_lines.rs` still uses the 0.99 mask threshold;
  - braided rivers;
  - a rock-hardness input for Rivers;
  - the 14 terrain regressions from the overnight pass (see the morning notes);
  - the DeepSeek runs are not yet on the scorecard artifact.
- **Cleanup:** remove old worktrees once their branches are merged: `D:\AIprojects\Tir-before-wt`, the rivers worktree `agent-a32c2e6ba934c5990`, and the straight-channel worktree `agent-a78c106817d305133` (its branch `fix/rivers-straight-channels` is now merged).
- **Carried over from 2 Nov:**
  - the cache counts shared `Arc`s twice;
  - the soak gate has little headroom (198/200 MB);
  - accessibility pass;
  - orange warning-text contrast;
  - Freeze gaps (the CLI assistant, Path edits, Paint Mask sliders);
  - Unreal look items;
  - Unreal PowerShell twins.

## Next tasks, in order

1. Review `fix/erosion-straight-grooves`:
   - check its straightness table and pictures;
   - show the pictures to the owner;
   - merge it on approval.
2. AI plan step 3: masked lava, a crater floor mask, a Path the assistant can set, and features along one side of the map. Re-score on Spark afterwards. Step 2 (schema-constrained decoding) shrinks to one preflight check that the Spark models accept a JSON schema. That was explained to the owner, who asked why and then approved going ahead with the grooves first.
3. Owner look approval, then the phase gate (full `pwsh scripts/ci.ps1`), then merge to `main`.

## Standing rules (this phase)

- Benchmarks use Claude Haiku 5.5 and Sonnet 5.5 only; ask the owner before using Opus.
- Spark large models:
  - only one is loaded at a time;
  - send at most 1–2 requests at once, with a timeout of 900 s or more;
  - check which model is loaded first;
  - no cloud fallback;
  - keys stay in `.env` and are never logged.

## References

- [AI-PLAN.md](AI-PLAN.md), [GAEA-PLAN.md](GAEA-PLAN.md), [SCORECARD.md](SCORECARD.md), [WINDOWS.md](WINDOWS.md), [SOAK.md](SOAK.md), [PLAN.md](PLAN.md)
- `docs/ai/cookbook.md` (compiled into the assistant's system prompt)
- `crates/tir-nodes/src/simulate/rivers.rs`, `crates/tir-core/src/migrate.rs`
