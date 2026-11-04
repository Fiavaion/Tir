# Tír MVP plan — night 1 (4–5 Nov 2026)

The owner's answers are in [questions/tir-mvp-2026-11-04.json](questions/tir-mvp-2026-11-04.json). The research is in [../research/](../research/), and the audit in [audit/](audit/) (`mvp-*.md`).

## MVP definition (owner)

1. **Student loop.** A student works unaided: from a Scene or a blank graph, to clear node settings, to walking the terrain in first person, to a push to Unreal 5.8 with materials and foliage. It takes under an hour, with no crashes, dead ends or confusing screens.
2. **Professional tool.** Tír is also capable enough for professional terrain work, closer to Gaea or World Machine.
3. **Modes as a bridge.** The Learning, Standard and Advanced modes connect the two. A student's results come as close as possible to professional quality, and switching to the professional setup is easy.

## Rules for the night

- **No technical debt.** Every audit finding is fixed. Anything that needs the owner goes in the morning notes with a recommendation; nothing is written off as "deferred".
- **Phase gates.** Each phase passes its targeted tests, then a fresh `verify` review, before the next one starts. The full CI run happens once, at the end.
- **Branch.** Work lands on `mvp/night-1`, built on `overnight/structural-pass`, and is pushed. Nothing goes to `main` without the owner. The app on this PC is rebuilt from the branch for the test.
- **Owner test at 19:00 on 5 Nov.** New work stops at 18:00. Then: rebuild, morning notes, and a test checklist.
- **Re-baselining (owner's note).** After the overhaul, the AI bench and the look scorecards get new baselines. The invariants stay as hard tests:
  - determinism;
  - water never flows uphill;
  - the river bed never rises downstream;
  - the UI never blocks on a cook;
  - no telemetry;
  - the sandbox stays sandboxed.
- **GLM.** Waits until the morning; no Spark calls overnight.

## Phases

| # | Phase | Acceptance |
|---|---|---|
| 0 | Research (5 personas) | Done; notes are in `docs/research/` |
| 1 | Audit: core, nodes, simulate, UI, viewport, UE/CLI/learn/AI, MVP gaps | Findings are in `docs/build/audit/mvp-*.md`, ranked by severity |
| 2 | Fix every finding | Each finding is fixed with a test where it is logic. Targeted tests pass, and the verify pass is clean |
| 3 | Details panel (Unreal-style) | See below |
| 4 | Play here | See below |
| 5 | Foliage maps and in-app preview | See below |
| 6 | Unreal plugin, PCG and foliage | See below |
| — | Straight rivers: graded floors, then mesh routing | Runs alongside the phases. Merged only if Alpine Range, Alpine Massif, Fjord Coast and Desert Mesas show no straight lines; the owner saw step 1 |

### Phase 3: details panel

- Docked on the right in every mode, and fills the moment a node is selected.
- Every setting is shown, in folding categories (from a schema `group`), with a search filter (Ctrl+F or `/`).
- Changed values are marked; reset is per setting and per node (Reset node, one undo step).
- Values are typed with units or dragged; each row has a right-click menu (Reset, Copy, Paste, Halve, Double, Help).
- Learning mode keeps the Recipe sliders as the first tab, with a clear way back.
- The sliders on the canvas nodes are off by default.
- The node menu gains Rename, Duplicate, Copy settings, Paste settings and Reset node. The empty-canvas menu and a new viewport menu get full entries.
- Frame-harness tests cover each behaviour.

### Phase 4: Play here

- Entered from the right-click menu on the 3D or 2D view (spawning at the clicked point), from the right-click menu on a node (map centre, viewing that node's result), from a Play button, or with F5.
- Controls: WASD or the arrow keys move, the mouse looks, Shift runs, Space jumps, G toggles fly mode, and Esc returns with the camera restored.
- The walker is 1.8 m tall and walks at 1.4 m/s (6 m/s running). Slopes over 45° are blocked. Water is waded in or swum through. The walker stops at the map edge.
- Sky, sun, fog, materials and foliage are drawn.
- Unit tests for the controller:
  - dt independence;
  - the slope limit;
  - step-up;
  - jump height;
  - never below ground;
  - never out of bounds.
- A snapshot test of the render.

### Phase 5: foliage

- Named layers: conifer, broadleaf, shrubs, grass, flowers, rocks and debris, plus user-added layers.
- The rules use world units: height or treeline, slope, aspect, moisture and flow, deposition, wear, snow, and water. Layers compete by priority.
- Deterministic scatter, seeded by world coordinate.
- A preview of instanced plants in the 3D view and in Play here.
- Export: one 16-bit linear density map per layer, plus a JSON sidecar.

### Phase 6: Unreal

- A C++ editor plugin for UE 5.8 on Windows. It provides a Tír panel, push and pull, and a manifest reader. The Python bridge is kept as a fallback.
- A template PCG graph per layer, with placeholder meshes you can swap in one place per layer.
- A repeat push updates only the maps.
- A headless test on the probe project only. It counts instances against the expected density, and saves `/Game` only.
- Check early for the 5.8 PCG GPU layer-weight problem.
