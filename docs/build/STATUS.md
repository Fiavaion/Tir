# Tír — status (2 Nov 2026, node controls redesign merged; development moves to Windows)

Read this first. Then read [WINDOWS.md](WINDOWS.md) for setting up the PC.

## Where things stand

- **Branch:** `main`, shared on GitHub (`Fiavaion/Tir`, private). Pull before starting; push when done.
- **Test status:** CI on merged main: `ci: 604 passed, 0 failed, 11 ignored (40 test runs)` on 7843825, exit 0; fmt, clippy and `cargo deny check licenses` clean
- **Unreal (logged, not gating):** bridge test at 1x and 0.25x passes, and the reopened pull is identical. Spline test 2/2. No crash lines.
- **Blockers:** none.
- **Optional owner action:** in the Epic Launcher, "Verify" UE 5.8 on the Mac. Only `SimpleForest.umap` in the PCG plugin was ever modified.

## 2 Nov on Windows (PC arrival)

- **First Windows CI:** `pwsh scripts/ci.ps1` on `0ab2f93`: `ci: 603 passed, 0 failed, 10 ignored (40 test runs)`, fmt, clippy and deny clean. One test fewer than the Mac run (a `cfg(unix)` test). `river_guide` took about 60 min (Unreal was installing alongside). No path-string or GPU parity failures.
- **4K preview and 8K preview button (uncommitted):** preview menu adds 4096²; viewport mesh cap 1024 → 2048; "Preview at 8K" one-off cook with memory check; status-bar progress bar (nodes done / total, Cancel); ambient occlusion computed from at most 1024². tir-ui 207/0, tir-viewport 16/0. A 4K cook of Alpine Range takes about 60 s in the app.
- **River-corridor walls found and fixed (fix awaiting owner approval):** the sharper preview showed 400–500 m single-cell drops along river corridors, at 2048² and 4096² alike. The cause is the Rivers node's bank carving, not Erosion. Details in [GAEA-PLAN.md](GAEA-PLAN.md) Phase 1.
- **Triplanar (uncommitted):** `terrain.wgsl` procedural albedo and cliff grain are now triplanar (textured layers already were). It's a small gain; the remaining cliff smear comes from the top-down per-cell colour field.
- UE 5.8.4 on this PC is at `D:\Program Files\Epic Games\UE_5.8`.

## Merged 1 Nov

| What | Notes |
|---|---|
| Review follow-ups | scale tags recorded at 1x; picker wiring tests; Unreal script gates that can now fail; texture cache test race fixed |
| Windows support | `folders.rs` uses Documents and follows OneDrive; `TIR_HOME`; memory guard; DX12 and Vulkan; platform wording; reserved file names; `.gitattributes`; `windows.yml`; `scripts/ci.ps1` |
| CI totals line | `ci.sh` and `ci.ps1` end with `ci: N passed, F failed, I ignored` |
| Cross-platform docs | `CLAUDE.md`, `README.md`, [WINDOWS.md](WINDOWS.md) |
| Path Wander for Drawn River | `wander_m` 0 to 500 m; default 0 is byte-identical to before; "River wander" slider; lesson step 3 |
| Unreal bridge pull fix | waits for the heightmap to compile; refuses all-zero exports; rescale warning shown in Tír; `tir pull-show` |
| Soak test | headless app, 2 hours of edits, memory sampled. See [SOAK.md](SOAK.md) |

## Merged 2 Nov: node controls redesign

The owner's form answers are in [questions/tir-node-controls-2026-11-01.json](questions/tir-node-controls-2026-11-01.json). The owner asked for node flags like TouchDesigner's, under Tír's own names.

| What | Notes |
|---|---|
| Settings panel | Node and Project tabs; 1 to 3 key settings per node (`ParamSchema.key`), the rest behind "More settings" (remembered per node type in settings.toml); one-line rows; type values with units ("1.5 km", "35°", "1,5", "50%"); Shift fine-drag; switches, side-by-side buttons for up to 4 choices; one undo step per typed value or drag; a lesson step opens "More settings" when it checks a setting there |
| Node flags | 👁 View (temporary preview), ⏭ Bypass, 🏁 Output (saved result), ❄ Freeze. Learning shows View and Bypass, plus Freeze on frozen nodes so they can be unfrozen. Freeze/Unfreeze is also in the right-click menu |
| Freeze | the engine holds the node's result (`Engine::sync_frozen_after`); upstream edits don't recook it; holds are cleared when another project loads; undo restores the held result; settings refused with "Unfreeze to edit"; only small preview results are pinned in the cache |
| Settings on nodes | key sliders under each node's thumbnail; View ▸ "Settings on nodes" turns them off |
| Effect mask | optional last input on 13 land-changing nodes; one engine blend `a + (b - a) * m`; the node's change masks (deposits, wear, scree, lakes) follow it; unwired nodes are byte-identical |
| Mask view | selecting a node that makes a mask shows the mask in grey on the terrain, with no water drawn over it; the coloured tint and `mask_colour` are gone; `tir snapshot --mask <node>` |

Each piece had a fresh review, and every finding was fixed with a test.

## Soak result

- The 2-hour full soak passes: **198 MB growth against the 200 MB limit**. That is very little headroom. Growth is a 10 to 40 minute ramp, then a plateau.
- Steady memory is about 3 GB during editing, because the cook cache budget is 2 GiB (`Engine::budget_bytes`).
- A Metal autorelease leak was found and fixed. It was in the test harness only; no app code changed.
- The short soak in CI (90 s, 300 MB limit) measured 77 to 208 MB standalone. It could flake.
- The 200 MB gate has only been proven on Metal.

## Known gaps and deferrals (not defects)

- The cache counts `Value` bytes by length. Shared `Arc`s are counted twice and `Vec` spare capacity is not counted. Fixing this is the candidate for real memory bounding.
- Consider a smaller, or RAM-scaled, cache budget for 8 GB student machines.
- Soak gate headroom: start measuring later, or fix the counting above.
- Accessibility pass (after the node-controls redesign).
- Orange warning text contrast.
- The height patch does not follow an Unreal rescale. There is a warning only.
- Wander: `drawn_spacing` has a wide-span limit, and the run bound is exceeded at some seeds. Looks only.
- River guide steering has a cutoff at about 19%. A graded guard comes later.
- `tests/water.rs` guide test is very slow when run alongside a soak on the GPU.
- `river_guide` tests take about 18 min in debug CI.
- Carried over from 30–31 Oct, still open:
  - Unreal look: 4 m grass tiling repeats visibly at 100 m; starter grass reads tan, not green; rock streaks on steep walls (no triplanar); a faint texture repeat on large rock walls from ~6 km.
  - Copying a student's tweaks from an old `MI_Tir_<label>` instance to the new hashed one is tested only against a simulated editor, and not for every landscape sharing an old instance.
  - Scene tweaks with no owner answer yet: Alpine Range hollow, Alpine Massif lakes, Terraced Hills pond.
  - Viewer project (Mac): `scripts/ue-viewer-project.sh` builds `~/Documents/Tir/Unreal/TirViewer/TirViewer.uproject` (map `/Game/Tir/RiverGorge_Materials`). Its Windows twin is in the WINDOWS.md backlog.

## Next tasks, in order

1. Owner tests the app by hand, including the new panel, the node flags, Freeze and Effect masks. In progress on Windows.
   - Then the feature plan in [GAEA-PLAN.md](GAEA-PLAN.md), starting with Phase 1: the river-corridor walls and triplanar texturing.
2. Small gaps left over from the Freeze review:
   - the command-line assistant (`tir-cli/src/lib.rs:55`) checks locks but not frozen nodes;
   - editing a Path on a frozen node (`path_ui.rs` ~432) is refused only when the edit ends;
   - the Paint Mask brush sliders aren't disabled on a frozen node.
3. Accessibility pass. It can be lighter now, because the redesign added keyboard focus and screen-reader names.
4. Windows backlog in [WINDOWS.md](WINDOWS.md): the first real `pwsh scripts/ci.ps1` run, GPU parity on DX12 and NVIDIA, PowerShell twins of the Unreal scripts, and the rest.
5. Owner calls still open:
   - Rivers and Sea have no Effect mask, because masking them would leave water walls;
   - the brush colour shows only on the cursor while painting;
   - the cook-cache budget;
   - the soak gate headroom.

## References

- [WINDOWS.md](WINDOWS.md), [SOAK.md](SOAK.md), [SCORECARD.md](SCORECARD.md)
- [PLAN.md](PLAN.md), [GAEA-PLAN.md](GAEA-PLAN.md), [ADVANCED-PLAN.md](ADVANCED-PLAN.md), [MATERIALS-PLAN.md](MATERIALS-PLAN.md), [AI-PLAN.md](AI-PLAN.md)
- Questions: [2026-10-31 decisions](questions/2026-10-31-decisions.html), [2026-10-30 decisions](questions/2026-10-30-decisions.html), [spikes/ue-splines/FINDINGS.md](../spikes/ue-splines/FINDINGS.md)
