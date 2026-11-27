# Tír against Gaea 2.0 → 3.0: what we can and cannot do

Written 2 Nov 2026 from the owner's Gaea summary (`Gaea 2.0 → 3.0 Features, Optimisations & Functionality.md`, repo root), checked against the code and [PRD.md](../../PRD.md). Effort: S = days, M = about a week, L = several weeks.

Tír does not chase Gaea's feature count (PRD non-goal). It takes what strengthens its own edge: teaching, Mac and Windows, the live Unreal bridge, free and uncapped.

## Already in Tír

| Gaea | Tír today |
|---|---|
| XPU (GPU with CPU fallback) | wgpu kernels; CPU reference kernels (`tir build --cpu`) |
| Erosion 2, Thermal, Lakes | stream-power erosion, thermal and hydraulic erode, Rivers with flat lakes, Strata, Terrace, Plateau |
| Progressive Previews | 256² coarse pass, then full; 4K preview, one-off 8K preview and a cook progress bar (2 Nov, uncommitted at time of writing) |
| Cache / Freeze | Freeze and the cook cache |
| Undo | undo, plus construction log and Replay (Gaea has neither) |
| Macros (partly) | groups with promoted parameters (Project sliders); insert another graph as a group |
| Vector tools (partly) | Path and Paint Mask; drawn paths push to Unreal as Landscape Splines |
| Readout | hover readout in the 3D view: x, y, height, slope |
| CLI / Swarm | `tir build / push / bench / snapshot / contact` |
| Gaea2Unreal | live, bidirectional, edit-layer-aware, metres-native bridge |
| Mutations / seeds | "New seed" on every graph; `tir contact` sheets |
| Examples Browser | 30+ Scenes and the Recipes |
| Weightmaps | material layers to Unreal |
| Platform and price | Mac and Windows, built-in assistant, free with no caps |

## Plan, in order

Each phase lists every "can do" and "later" item. "Later" items are possible but heavy; start them only when the phase before is done.

### Phase 1: get the terrain right — structural pass (blocks everything else)
The owner's 4K review (2 Nov) showed the Scenes look wrong close up. Many are assembled from hard shapes (Plane, Slope Ramp, Ridge Line, min/subtract blends) with one light Erosion pass at the end. That leaves seams, flat facets, floating shelves, regular ribbing, combed stripes and flat water sheets. The fix is structural, modelled on Gaea 2's Primitives → Landscapes → Surfaces:

```
guides (shapes, Paths, masks) → landscape: uplift + large-scale erosion → surface: detail erosion, thermal, sediment → water (Rivers last) → colour
```

Hard shapes become guides that steer uplift and erosion, never the final surface. Owner decisions: [questions/2026-11-02-overnight.html](questions/2026-11-02-overnight.html).

- **1a. Audit (read-only).** Render every Scene and Recipe at 4096² from fixed close-up cameras and measure the defects: max neighbour drop, % over 60°/75°, ribbing (periodic slope bands), grid lock, planar-facet area, blend seams, water sheets. The output is a scorecard and a gallery, with each defect tagged as a node bug or a graph-design problem.
- **1b. Shared node fixes.** Whatever the audit tags as node bugs (ribbing, grid artefacts, water sheets, erosion too weak at high resolution), each with a test that fails first.
- **1c. Layered structure.** New or reworked nodes as needed (e.g. Uplift; erosion that runs at landscape and surface scale), plus a documented family template.
- **1d. Rebuild by family**, worst first (gorges and canyons, alpine, then the rest). Lessons are updated to the new graphs and must pass `tir lesson-check`. Water tests and determinism hold throughout.
- **1e. Owner review**: a before/after gallery per family, plus a morning test checklist.

Items 1–2 below are the first fixes from this review.

1. **Fix the river-corridor walls (M).** Single-cell drops of 400–500 m along the main river corridors, at 2048² and 4096² alike; the old 1024-point preview mesh hid them.
   - **Cause (found 2 Nov):** the Rivers node, not Erosion. `rivers()` carves each cell for its nearest course cell and judges the reach on that course cell's ground. Where the land beside it stands far higher, for example the side of a deep hollow Erosion left, the carving stops at an edge and leaves a cliff.
   - **Fix (in a worktree, awaiting owner approval of the look):** `taper_carving` in `simulate/rivers.rs`. It only lowers, only next to carved cells, never channel beds, with at most a 60° wall. Alpine Range max drop: 439 → 25 m at 2048², 523 → 20 m at 4096². Water tests pass.
   - **Follow-up:** Erosion's own steepness (up to 48 m steps) and the 592 m hollow it leaves in Alpine Range (the open "Alpine Range hollow" tweak); hanging side-stream steps.
2. **Triplanar texturing for steep faces (S–M).** Removes the vertical smears in the viewport; the same gap is listed for the Unreal material.

### Phase 2: high-resolution workflow
3. **Build Regions (M):** build a drawn box at higher resolution than the whole map. Builds on the 8K preview.
4. **16K single-piece builds (S–M):** PRD FR-S3; memory checks and tests.
5. **Tiled builds and World Partition push (L):** PRD FR-S2, FR-U8; not built yet.

### Phase 3: teaching
6. **Macros as library nodes (M):** save a group with its promoted parameters as a reusable node; educators ship "Volcano" or "Fjord" nodes students can open.
7. **A/B compare and a seed-variation grid (S–M):** `tir contact` covers half.
8. **Variables and expressions (M):** drive parameters from shared values.
9. **Node-writing guide (S):** Tír's answer to Gaea's SDK, since it is open source.
10. **Translations, Irish first (M):** extract UI strings first.

### Phase 4: Unreal and pipeline
11. **Roads and lakes as Path modes (M):** flatten a banked corridor; fill a basin to a level; both push as splines.
12. **Mesh export, glTF and OBJ (S–M):** for Blender and Fine Art Media.
13. **Turntable and batch builds (S):** `snapshot` and `build` in a loop.
14. *Later:* **USD import and export (M–L)**, only if a school pipeline needs it.
15. *Later:* **Blender, Houdini and Unity plugins (L each)**, PRD horizon; file export covers them meanwhile.
16. *Later:* **Network rendering (L)**, little classroom value.

### Phase 5: geography and simulation
17. **Rain by mask, Selective Precipitation (S–M):** a rain mask input on Erosion, then rain shadow from wind direction.
18. **Snow accumulation node (M):** depth by height, slope and aspect; snow is colour only today.
19. **Glacier (L):** PRD horizon.
20. *Later:* **Sediments, Scree and Debris upgrades (M each)**, after Phase 1.
21. *Later:* **Sand: wind-driven dune physics (L)**, research-heavy; the Dunes node covers the look.

### Phase 6: small UI wins (fit in anywhere)
22. **Measuring tool (S):** distance and height difference; the hover readout exists.
23. **Reference-image overlay for drawing (S).**
24. **Several masks overlaid at once (S).**
25. **Command bar (S):** search-to-add already exists.

### AI track (runs beside the phases above)
Gaea has no equivalent; this is a Tír differentiator. The plan lives in [AI-PLAN.md](AI-PLAN.md):
- AI-1: sketch → Paths and masks;
- AI-2: local RAG (embeddings over Scenes, Recipes, node help, corpus);
- AI-3: description and/or reference image → a new network (from an empty canvas, added 2 Nov);
- AI-4: tutor and plain-language masks;
- AI-5: `tir mcp`.

Local (Ollama) and Cloud (Claude) are both user choices. It needs the owner's open choices in AI-PLAN.md answered first, and the Windows Credential Manager key store for Cloud.

## Cannot, or should not

| Gaea | Reason |
|---|---|
| World Space, God Mode | a new engine; tiled builds plus UE World Partition give students what they need |
| 2.7D / triplanar displacement, overhangs | PRD non-goal; UE Mesh Terrain is the horizon route (FR-U11) |
| Renderer 3.0 GI, OCIO / ACES | Unreal renders the final image |
| EcoSystems (trees, shrubs) | PRD non-goal; export masks for UE PCG |
| Editions, floating licences, CUDA / HIP | Tír is free; wgpu already runs on NVIDIA; CUDA is optional (M5) |
| 180+ node parity | PRD aims for the classic looks, not the count |
