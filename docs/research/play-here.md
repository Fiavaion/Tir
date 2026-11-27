# Research: first-person walk mode (game-engine persona), 4 Nov

## Grounding in the current code
- MESH_MAX = 2048 (`tir-viewport/src/lib.rs:1283`). One grid mesh covers the whole map, so ground-level geometry is faceted.
- `Camera` (lib.rs:133) is an orbit camera. Walk mode needs a yaw/pitch camera that feeds the same uniform.
- `terrain.wgsl` already has near/far material tiling with a distance blend (lines 399–443) and an `inv_view_proj` ray (line 129).
- `pick.rs` does the raycast for the spawn point.

## Input
- Grab the cursor through egui `ViewportCommand::CursorGrab`: try Locked, fall back to Confined. Windows likely supports only Confined; this is unverified.
- Hide the cursor with `ViewportCommand::CursorVisible(false)`.
- Mouse look: use raw `DeviceEvent::MouseMotion` (egui `Event::MouseMoved`; check whether eframe 0.36 forwards it). Fallback: re-centre the cursor each frame and use the offset.
- While walking:
  - draw no focusable widgets;
  - read keys only when `!wants_keyboard_input`;
  - handle Esc first: release the grab and restore the editor camera.
- Timing:
  - fixed 120 Hz physics step with an accumulator; mouse look per frame;
  - clamp dt to 50 ms;
  - `request_repaint` every frame.

## Rendering
- **Tonight:** bilinear height plus procedural micro-displacement under 20 m, keyed to world XZ and faded to 0 by 60 m. The controller uses the base height only.
- **Lighting and sky tonight:**
  - detail normals; normals from central differences in the fragment shader;
  - analytic sky (Preetham-like) plus exp² height fog;
  - heightfield horizon shadow: march 16–24 steps toward the sun.
- **Later:**
  - geometry clipmap, 6–8 rings of 64–128 vertices (ring 0 at 1 m, outer about 256 m), height fetched in the vertex shader, geomorph at edges, snapped per ring;
  - CDLOD as the alternative;
  - Hillaire LUT sky;
  - cascaded shadow maps.

## Controller
- Capsule: r 0.35, h 1.8, eye 1.65.
- Ground: sample 5 bilinear points and take the max. The bilinear must match the mesh's triangle split.
- Movement:
  - slope limit 50°, slide on steeper ground; step-up 0.4 m;
  - g 9.81, jump v 5 m/s, coyote and jump buffer 0.1 s; snap to ground only when descending under 0.3 m.
- Water depth:
  - under 0.4 m: speed ×0.7;
  - 0.4–1.4 m: ×0.5;
  - over 1.4 m: swim with buoyancy, Space/Ctrl for vertical, underwater tint.
- Bounds: clamp to the map minus 1 m, soft push-back over the last 20 m.
- Fly (G): Shift ×5, floor at ground + 0.5 m.
- Spawn: raycast, start 2 m above the ground.

## Foliage
- Place on a jittered grid or blue noise keyed to a world-coordinate hash plus seed; accept a point if hash < density. Cells about 1 m for grass, 6 m for shrubs.
- A compute pass expands instances around the camera, culls them, and writes indirect args. Use one indirect draw per LOD; `multi_draw_indirect` isn't portable to Metal.
- LOD:
  - 0–30 m: blades;
  - 30–120 m: cross cards;
  - 120–400 m: impostors or billboards;
  - then fade into the terrain colour.
- Use dithered fade.

## Phases and acceptance
- **A:** controller, input, fly, Esc, spawn. Unit tests:
  - bilinear matches the mesh within 1e-4;
  - distance walked is independent of dt within 1%;
  - a 60° slope blocks;
  - a 0.3 m step is climbed, 0.6 m is not;
  - jump apex = v²/2g within 2%;
  - never below ground and never out of bounds over 10k random steps.
- **B:** sky and fog snapshot.
- **C:** clipmap, no cracks, under 4 ms.
- **D:** water.
- **E:** foliage, byte-identical instance buffers.
- **F:** cascaded shadows and Hillaire sky.

## Sources
- GPU Gems 2 ch.2 (geometry clipmaps)
- fstrugar/CDLOD
- Hillaire 2020
- Unity CharacterController docs
- Jahrmann & Wimmer 2017
- egui #1611, winit #1677
