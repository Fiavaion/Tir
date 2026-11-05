# Tír status (5 Nov 2026, MVP night 1 built; owner tests at 19:00)

Read [MORNING-2026-11-05.md](MORNING-2026-11-05.md) first: what changed, what to try, every overnight decision, and what's left. The plan is [MVP-PLAN.md](MVP-PLAN.md).

## Where things stand

- **Branch `mvp/night-1`**, pushed. It is stacked on `overnight/structural-pass`. **Nothing is on `main`**; it merges only after the owner approves the look.
- **Last gate:** `pwsh scripts/ci.ps1` | `a12f9a3` | ci: 1084 passed, 0 failed, 15 ignored (48 test runs). fmt, clippy and deny are clean, and river_guide every-landscape passes (276 cases, 0 failing).
  - `cf43a99` since then changes only a test (the paint brush timing test, rewritten and back in the normal run; 5/5 alone, and it passed in the tir-nodes parallel run).
- **Unreal plugin:** `scripts/ue-plugin-test.ps1` | `2bce9c9` | PASS on a probe project copy.
- **App for the owner:** `target\app-mvp\Run Tir MVP.cmd`, a release build of `a12f9a3` with a sandboxed `TIR_HOME`.
- **Memory soak fails** (`soak::full_soak`, 30 min, `bc53e69`): 1009 MB growth against a 200 MB limit, stepping up on each Coastal Dunes cook. Short soak passes. Open, not diagnosed.
- **Blockers:** none for the owner's test.

## Built on night 1 (details in the morning notes)

- **Audit and fixes:** a full audit of the core, nodes, simulation, UI, viewport, Unreal, CLI, lessons and AI. Every finding was fixed with a test, or annotated as not a defect (see `audit/mvp-*.md`).
- **Details panel:** Unreal-style, with folding sections, search, changed markers and reset, a right-click menu on each row, file pickers, settings that refill other settings, and full canvas menus with auto-arrange.
- **Play here:** first person, walking, flying and swimming, with sky, fog, shadows and foliage.
- **Foliage:** Layer, Mix and Scatter nodes, exported to Unreal through PCG, with exact instance placement.
- **Unreal plugin:** a C++ UE 5.8 plugin with a Tír tab, push and pull, foliage, materials and splines. The Python bridge is kept as a fallback.
- **Recovery:** autosave as per-session timestamped copies (the ownership model, reviewed), plus close confirmation.
- **Straight rivers:** fixed in three rounds; river_guide went from 25 failing cases to 0.
- **Erosion maps:** in world units at any resolution.
- **Height into Mask:** made explicit, with a Normalize node and a migration on load.
- **Tests:** the parallel test hang and crashes were fixed (shared GPU device, a watchdog, and the Vulkan validation layer turned off).

## Open, in order

1. **The owner's 19:00 test**, then their verdicts.
2. **Memory growth in the long soak:** find what the Coastal Dunes cooks keep (a leak, or allocator high-water), fix, and re-run `full_soak` (see [SOAK.md](SOAK.md)).
3. **Next look item** (proposal in the morning notes): detail erosion on the broad planar ramps (Alpine Range and Alpine Massif).
4. **AI benchmark re-baseline** after the overhaul: DeepSeek, then GLM when the Spark owner loads it.
5. **The owner's own actions:** install the .NET Framework 4.8 SDK; optionally update the Vulkan SDK; merge to `main` when happy.

## Known limits, not defects

- After a graphics-device loss, the 3D view needs a restart (eframe can't swap its device). Cooking moves to the CPU and a notice says so.
- Recovery copies from another computer that shares a OneDrive folder are labelled "from <computer>" and are never deleted here.

## References

[MVP-PLAN.md](MVP-PLAN.md), [audit/](audit/), [../research/](../research/), [SCENE-REBASELINE.md](SCENE-REBASELINE.md), [SCORECARD.md](SCORECARD.md), [../ue/plugin.md](../ue/plugin.md), [../ue/bridge-protocol.md](../ue/bridge-protocol.md), [../foliage/format.md](../foliage/format.md), [ENV.md](ENV.md), [WINDOWS.md](WINDOWS.md)
