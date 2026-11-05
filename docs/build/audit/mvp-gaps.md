# MVP gap analysis (4 Nov 2026)

Inspection basis: ~70 registered node types (crates/tir-nodes/src/lib.rs register list), 3 modes (crates/tir-ui/src/lib.rs:72), 32 Scenes + 11 Recipes, exports in crates/tir-io (PNG16, R16, EXR, 8-bit mask/colour PNG), Unreal file bridge (crates/tir-ue, tir-ui/src/unreal.rs), builds 16..16384 (tir-cli/src/lib.rs:189). Tiled builds are "not built yet" (GAEA-PLAN.md:56). Sections 1-3 are summarised in the backlog rationale; the ranked backlog is the deliverable.

## 4. Ranked MVP backlog (beyond details panel, Play here, foliage maps, UE plugin+PCG)

### MUST (before the 19:00 test)
1. **Student end-to-end smoke run, scripted.** Acceptance: a headless/TIR_HOME-sandboxed run does Scene -> change a setting -> Build -> Send to Unreal (probe project) -> ack, with zero errors, and a written timing under 60 min of human steps.
2. **No dead ends in the Learning -> Unreal hand-off.** Acceptance: from a fresh Scene, Send to Unreal is reachable in <=2 clicks, and if UE is missing/closed the window says what to do in one plain sentence (no stack, no blank state).
3. **One-click "Materials + foliage included" push default.** Acceptance: the first push from any Scene carries heightmap, material layers/weightmaps and foliage density maps without the student ticking options; the UE side shows them on first open.
4. **Mode switch preserves the graph and selection and explains itself.** Acceptance: Learning -> Standard -> Advanced -> back keeps the open project, selected node and view; a one-line "what changed" toast names what appeared.
5. **Known-visible defects the tester will meet: Landscape Erosion straight grooves.** Acceptance: merged fix/erosion-straight-grooves, owner has approved pictures, river-straightness table shows <=1% runs on all eroded Scenes.
6. **Crash/panic sweep of every Scene and Recipe in all 3 modes.** Acceptance: each of 43 landscapes opens, cooks at preview res, and builds at 1024 without panic or a "failed" banner (CLI loop, one report line per landscape).
7. **Plain-language build memory/size guard visible in Build dialog.** Acceptance: choosing a size the PC cannot do shows the smaller suggested size and a working button to apply it (exists in panels.rs:1158; verify on a 16 GB PC at 4096/8192).
8. **Undo/redo and reset-to-default reachable for every setting once details panel lands.** Acceptance: Ctrl+Z reverts a slider drag as one step; reset restores schema default; both covered by a test.

### SHOULD
9. **Sediment/deposition and Snow/Ice-cover nodes** (Gaea Sediment Deposit, Snow; WM Deposition, Snow). Acceptance: each node has schema, CPU ref, test, help; a Scene shows alluvial fans/snow line and exports a Deposit/Snow mask.
10. **Data-map export bundle** (flow, slope, curvature, wetness, occlusion, deposition as 16-bit/EXR plus normal map). Acceptance: one Export button writes named maps beside the height; filenames and ranges documented in a sidecar.
11. **Tiled build + World Partition push** (PRD FR-S2/U8; currently missing). Acceptance: an 8192 or 16384 build runs in tiles with identical bytes to a monolithic build at 4096 on the seam rows, and UE receives N tiles.
12. **Mesh export (OBJ/glTF, LOD'd) and 32-bit RAW/R32.** Acceptance: Export writes a mesh that opens in Blender at correct metres scale; R32 round-trips within 1e-6 m.
13. **Texturing depth: auto-material rules with masks per layer, colour-map export at build res (not preview).** Acceptance: a 4096 colour PNG and per-layer weightmaps are written, matching the viewport material within a defined tolerance.
14. **Mode bridge "Show me the pro graph".** Acceptance: in Learning, a button on a Recipe expands the guided view into its full node graph with each Recipe slider linked to the node setting it drives (hover shows the node and setting).
15. **Node catalogue gaps by pro frequency:** Voronoi/Perlin variety, Slump/Rockslide, Stratify variants, Mask combine/Distance/Blob/Edge, Erosion Wizard-like preset node. Acceptance: >=12 new nodes, each meets the every-node rule; coverage table vs Gaea families updated.
16. **Variables/Parameter promotion and Groups/Macros for reuse** (WM devices, Gaea Group). Acceptance: select nodes -> Make Group, expose 3 settings, save to library, reuse in another project.
17. **Accessibility and orange warning contrast** (carried over). Acceptance: warning text >=4.5:1; all main actions keyboard reachable.
18. **Scene thumbnails regenerated after rivers/erosion changes.** Acceptance: thumbnails match a fresh preview cook of each Scene.

### LATER
19. Braided rivers; rock-hardness input for Rivers.
20. Gaea-style Build Manager (batch variants, seeds, resolutions). Acceptance: a queue builds N variants unattended with a summary table.
21. Python/CLI scripting parity and headless farm builds documented for pros.
22. Unreal PowerShell twins of the UE test scripts; macOS Metal parity re-check.
23. Time-lapse/erosion-age animation export; world-scale (planet) mode (explicitly not planned).
