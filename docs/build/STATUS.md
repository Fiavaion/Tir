# Tír — status (4 Nov 2026, rivers widen downstream; straight-channel fix in progress; AI plan step 1 scored)

Read this first. Morning notes for the overnight pass: [MORNING-2026-11-03.md](MORNING-2026-11-03.md). Windows setup: [WINDOWS.md](WINDOWS.md).

## Where things stand

- **Branch:** `overnight/structural-pass` (pushed, 38 commits ahead of `main`). **Not merged to `main`**: it merges only after the owner approves the look.
- **Test status (last records):**
  - Full: `cargo test --workspace --no-fail-fast` | 4aea5ac | 671 passed, 2 failed, 10 ignored. The lessons failure was fixed in b0d4686; river_guide is covered below.
  - `cargo test -p tir-cli --test river_guide` | 690669a | 11 passed, 2 failed, 1 ignored (3198 s). The failures:
    - `stressed_guides_keep_the_water_on_the_ground`: riverbeds climbed at terrace edges. Fixed in 708e348; the rivers unit tests are 22/0 there.
    - `guides_on_every_shipped_landscape_keep_the_water_on_the_ground`: this failed before the change too. Base fails 22 cases and the branch fails 27, all perched or sheet water of 1–6 cells, with 0 climbs. Not yet investigated.
  - No full CI on 708e348 yet. It is due at the phase gate.
- **Blockers:** none. The owner arranges Spark large-model swaps.

## Done 3–4 Nov

| What | Notes |
|---|---|
| Rivers widen downstream (9828697, 690669a, 708e348) | Width grows with drainage area, from Start width (default 2 m) to Mouth width (default 50 m). Width also varies with slope. Thin streams draw at sub-pixel cover. Depth follows the width. A final pass stops the bed from rising downstream. Old `width` loads as start = W, mouth = 5W (`tir-core/src/migrate.rs`, `NodeSchema.migrate`). Seven recipes and 16 scenes were retuned, and the AI cookbook teaches the new settings. The owner said the rivers are "better" |
| AI plan step 1 (ad722bd, 76e3f58, b4d3712, 0690712) | Plans are auto-repaired, the AI can reply with a whole graph, and `tir ai-bench` repeats runs over 30 briefs. Spark large models get `thinking:false` |
| DeepSeek (Spark `large-deepseek`, spec decoding off) | Same 15 briefs: before 1/15 → edits 5/15 → graph 6/15; Sonnet medium reference 9/15. Across all 30 briefs: edits 10/30 (7 plan or cook failures), graph 10/30 (2). Results are in `target/bench/ds-*`. A single run is noisy by about ±3 |

## In progress

- **Straight river channels.** In Alpine Range, the owner found a ruler-straight thin channel near the west edge, and a nearly straight east–west tributary. An implement agent is working in worktree branch `worktree-agent-a78c106817d305133` (`.claude/worktrees/agent-a78c106817d305133`). It will deliver:
  - the root cause;
  - a fix;
  - before-and-after top-down pictures;
  - a test that catches straight paths.

  The owner sees the pictures before anything merges into this branch.

## Known gaps

- **Real defects:**
  - straight channels (in progress);
  - the river_guide shipped-landscape case above;
  - the widest river trunks can have slightly jagged banks.
- **Deferred:**
  - scene thumbnails still show the old rivers;
  - `crates/tir-cli/examples/river_lines.rs` still uses the 0.99 mask threshold;
  - braided rivers;
  - a rock-hardness input for Rivers;
  - the 14 terrain regressions from the overnight pass (see the morning notes);
  - the DeepSeek runs are not yet on the scorecard artifact.
- **Cleanup:** remove old worktrees once their branches are merged: `D:\AIprojects\Tir-before-wt`, the rivers worktree `agent-a32c2e6ba934c5990`, and the straight-channel worktree.
- **Carried over from 2 Nov:**
  - the cache counts shared `Arc`s twice;
  - the soak gate has little headroom (198/200 MB);
  - accessibility pass;
  - orange warning-text contrast;
  - Freeze gaps (the CLI assistant, Path edits, Paint Mask sliders);
  - Unreal look items;
  - Unreal PowerShell twins.

## Next tasks, in order

1. Review the straight-channel fix: check the before-and-after pictures, show them to the owner, then merge it into `overnight/structural-pass`.
2. AI plan step 3: masked lava, a crater floor mask, a Path the assistant can set, and features along one side of the map. Re-score on Spark after it. Step 2 (schema-constrained decoding) was recommended to shrink, and the owner has not answered on that yet.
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
