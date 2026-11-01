# Tír — status (1 Nov 2026, final Mac pass; development moves to Windows)

Read this first. Then read [WINDOWS.md](WINDOWS.md) for setting up the PC.

## Where things stand

- **Branch:** `main`, shared on GitHub (`Fiavaion/Tir`, private). Pull before starting; push when done.
- **Test status:** CI on merged main: `ci: 551 passed, 0 failed, 11 ignored (39 test runs)` on 3c31e38, exit 0; fmt, clippy and `cargo deny check licenses` clean
- **Unreal (logged, not gating):** bridge test at 1x and 0.25x passes, and the reopened pull is identical. Spline test 2/2. No crash lines.
- **Blockers:** none.
- **Optional owner action:** in the Epic Launcher, "Verify" UE 5.8 on the Mac. Only `SimpleForest.umap` in the PCG plugin was ever modified.

## Merged today (1 Nov)

| What | Notes |
|---|---|
| Review follow-ups | scale tags recorded at 1x; picker wiring tests; Unreal script gates that can now fail; texture cache test race fixed |
| Windows support | `folders.rs` uses Documents and follows OneDrive; `TIR_HOME`; memory guard; DX12 and Vulkan; platform wording; reserved file names; `.gitattributes`; `windows.yml`; `scripts/ci.ps1` |
| CI totals line | `ci.sh` and `ci.ps1` end with `ci: N passed, F failed, I ignored` |
| Cross-platform docs | `CLAUDE.md`, `README.md`, [WINDOWS.md](WINDOWS.md) |
| Path Wander for Drawn River | `wander_m` 0 to 500 m; default 0 is byte-identical to before; "River wander" slider; lesson step 3 |
| Unreal bridge pull fix | waits for the heightmap to compile; refuses all-zero exports; rescale warning shown in Tír; `tir pull-show` |
| Soak test | headless app, 2 hours of edits, memory sampled. See [SOAK.md](SOAK.md) |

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

1. Owner tests the app by hand.
2. Owner answers [questions/2026-11-01-node-controls.html](questions/2026-11-01-node-controls.html) (export `tir-node-controls-2026-11-01.json`). Then build the node-controls redesign: key settings on the node, and a full panel without nested accordions.
3. Accessibility pass.
4. Windows backlog in [WINDOWS.md](WINDOWS.md): the first real `pwsh scripts/ci.ps1` run, GPU parity on DX12 and NVIDIA, PowerShell twins of the Unreal scripts, and the rest.

## References

- [WINDOWS.md](WINDOWS.md), [SOAK.md](SOAK.md), [SCORECARD.md](SCORECARD.md)
- [PLAN.md](PLAN.md), [ADVANCED-PLAN.md](ADVANCED-PLAN.md), [MATERIALS-PLAN.md](MATERIALS-PLAN.md), [AI-PLAN.md](AI-PLAN.md)
- Questions: [2026-10-31 decisions](questions/2026-10-31-decisions.html), [2026-10-30 decisions](questions/2026-10-30-decisions.html), [spikes/ue-splines/FINDINGS.md](../spikes/ue-splines/FINDINGS.md)
