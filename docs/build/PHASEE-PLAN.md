# Phase E: bake, then sculpt

The last phase of the owner's 20 Nov walkthrough list: "bake to an image, then paint, liquify-style push/pull and strokes". The owner's answers on 26 Nov (all the recommended ones): build it overnight; height edits are strokes in world metres kept by a node, like Paint Mask; Bake freezes the graph above it to a 16-bit image so painting does not recook everything. The design choices below are mine and are open to the owner's review in the morning.

## Decisions

- **E1. A Sculpt node** (`sculpt`, category Modify) keeps a list of brush strokes and applies them in order to the height wired into it. An empty Sculpt node passes its input through unchanged. Output: `height`.
- **E2. Five tools:** Raise, Lower, Smooth, Flatten, Push. Push is the liquify one: dragging carries the ground along under the brush. "Pull" is Push dragged the other way; Raise and Lower cover pulling up and pushing down.
- **E3. Editing in the 3D view** with a Sculpt node selected (Advanced mode, as Paint Mask): the tool strip shows the five tools; the brush ring is sized in metres; `[` and `]` change the size; hold Ctrl to swap Raise and Lower, and Shift to Smooth. A stroke is recorded while the button is down. While it is drawn the terrain recooks at low resolution from a copy of the graph, and the full cook follows on release (`crate::tool_ui::LiveCooks`). Each stroke is one undo step.
- **E4. Bake to image,** on the node's right-click menu and in the details panel, for any node with a height output:
  - The node's height is cooked at the project's build resolution on a worker thread (the UI never waits), and written into the project's `assets/` as a 16-bit PNG spanning its own lowest to highest height.
  - Then, in one undo step: an **Image In** node reading that file over the whole map (Black height and White height set to that range), followed by an empty **Sculpt** node, takes over every wire the baked node fed. The Sculpt node is selected, ready to paint.
  - The nodes above are left as they were, no longer wired to anything downstream, so they cost nothing to cook. Undo brings the old wiring back. The file stays in `assets/`.
- **E5. Precision:** 16 bits over the field's own range is a 3 cm step for a 2000 m range. A field with no range (flat) bakes to a flat image with Black height = White height.

## Data model (tir-core)

`tir_core::sculpt` (beside `strokes`), re-exported from `tir_core`:

```rust
pub enum SculptTool { Raise, Lower, Smooth, Flatten, Push }   // ids "raise", "lower", "smooth", "flatten", "push"
pub struct SculptStroke {
    pub tool: SculptTool,
    pub radius_m: f32,    // 5 ..= 20 000, default 200
    pub amount_m: f32,    // Raise/Lower: metres added or taken at the brush centre, 0 ..= 2000, default 20
    pub strength: f32,    // 0..1, default 0.5: Smooth, Flatten and Push blend; Raise/Lower ignore it
    pub hardness: f32,    // 0..0.99, default 0 (a 0.3 default raised flat-topped ramparts with a crease at each shoulder; 0 gives a rounded ridge)
    pub falloff: Falloff, // as Paint Mask's
    pub level_m: f32,     // Flatten: the level, the ground under the stroke's first point; others ignore it
    pub points: Vec<[f32; 2]>, // world metres, saved as one line "x,y x,y ..." like Stroke
}
pub struct SculptList(pub Arc<Vec<SculptStroke>>);  // like StrokeList: sanitised(), summary(), is_empty(), len()
pub const SCULPT_PARAM: &str = "strokes";
```

- `ParamKind::Sculpt`, `ParamValue::Sculpt(SculptList)`, wired everywhere `Shapes` is: default, normalise (sanitise), validate, summary, the cook hash, graph.toml load and save (unreadable entries dropped and counted in the load warnings), the assistant (cannot set strokes; summarised by count and tools, never coordinates), the plan list, the details panel (not a widget: "Paint on the terrain in the viewport to sculpt"), Reset node and Copy settings skip it (drawn content), clearing it is its own undo step.
- The untagged-enum order must keep every existing list readable: a sculpt list carries its own key (e.g. `sculpt = [...]`), so it never reads as shapes, paths or paint strokes, and they never read as it.
- `sanitised()` clamps every field to its range, drops non-finite values and strokes with no points.

## The Sculpt node (tir-nodes, CPU reference)

`sculpt` in category Modify. Help: "Shapes the ground by hand with brush strokes: raise, lower, smooth, flatten or push the terrain about. Paint them in the 3D view." Synonyms: sculpt, brush, paint height, hand edit, raise, lower, smooth, flatten, push, pull, liquify, smudge, dig, build up. Input `height` (required), param `strokes`, output `height`.

For each stroke in order, on the result so far:
- **Coverage** `c(p)` = the brush profile (radius, hardness, falloff: Paint Mask's profile) at the distance from `p` to the nearest segment of the stroke's polyline. As in Paint Mask, it is the largest coverage any segment gives, so it does not depend on how densely the points were recorded. One point is a dab.
- **Raise / Lower:** `h ± amount_m × c`.
- **Smooth:** `lerp(h, blur(h), strength × c)`, where `blur` is a Gaussian of the height as it was before this stroke, with sigma `radius_m / 4` (at least 1 cell) in metres.
- **Flatten:** `lerp(h, level_m, strength × c)`.
- **Push:** the polyline is resampled every `radius_m / 8` metres along its length (so recording density does not matter). The displacement is `D(p) = strength × Σ_k profile(|p − q_k| / r) × (q_{k+1} − q_k)`, capped at `radius_m` in length. Then `h'(p) = h(p − D(p))`, sampled bilinearly. Ground under the brush is carried along the drag, up to about a radius.
- **Reach** (`reach_m`, for tiled-build halos): the node's reach is the largest `2 × radius_m` over its strokes. Every sample is at a world position, so a tile cooks the same as the whole map within float rounding. (If exact tile equality needs a fixed-order blur, use one.)
- **Deterministic:** the same strokes and input give identical bytes at any thread count.
- **Every node rule:** schema, CPU reference, unit tests (each tool's effect at the centre and nothing beyond the radius; density independence; a Push moves a bump along the drag and never further than a radius; Smooth lowers a spike; Flatten reaches the level at strength 1; tiles match the whole; determinism; an empty list passes the input through), help, synonyms. No GPU kernel is needed: the engine's CPU path cooks it.

## The 3D-view editor (tir-ui, `sculpt_ui`, mirroring `paint_ui`)

- Active when the selected node is a Sculpt node, in Advanced mode, outside Replay. The tool strip shows the five tools for it, as it shows Paint/Erase/Smooth for Paint Mask.
- The brush ring is drawn on the terrain at the cursor, sized in metres. `[` and `]` change the size. The toolbar sets Size, Amount (Raise/Lower) or Strength (the others), Hardness and Falloff.
- Press, drag and release make one stroke. Flatten's `level_m` is the cooked ground under the press. Ctrl swaps Raise and Lower for that stroke; Shift makes it Smooth.
- Nothing touches the project until release. Esc cancels the stroke. Each stroke is one undo step (`Action::SetParam` on `strokes`, old and new lists).
- While dragging: low-resolution live cooks from a copy of the graph, and the full cook on release (`LiveCooks`).

## Bake (tir-ui, tir-project, tir-io)

- The right-click menu on a node with a height output, and a button in its details panel: **Bake to image**. Help line: "Freezes this node's height into a picture in the project folder and puts an Image In and a Sculpt node in its place, so you can paint on it without recooking everything above."
- The cook runs on a worker thread at the project's build resolution, with the status line showing it. Esc or a project change cancels it, and nothing is written.
- The file is `assets/baked-<node id>-<n>.png` (16-bit grey), with the next free `n`.
- The graph change is one undo step ("Bake to image"). It adds Image In (`path`, `low`, `high`, placement whole map) to the right of the baked node and Sculpt to the right of that, moves the baked node's outgoing height wires to Sculpt's output, wires Image In → Sculpt, and selects Sculpt. If the baked node was the project's output, the output moves to Sculpt.
- Tests: the bake writes a file that Image In reads back to within one 16-bit step of the cooked field. The wiring and the output move. Undo gives back the old graph exactly. A cancelled bake writes nothing. Headless builds and Send to Unreal of a baked project work.

## Slices

| Slice | What | Files | Who |
|---|---|---|---|
| E1 | Data model, the `Sculpt` param plumbing, the Sculpt node with tests, docs | tir-core (sculpt.rs, schema, validate, lib, action), tir-project, tir-ai, tir-ui (param_row, details, actions: only what the variant needs), tir-nodes (new sculpt node file, register) | implement, opus. **Done 27 Nov.** `reach_m` is a constant, because the engine never reads it; the exact halo for a tile is `tir_nodes::sculpt::halo_m`. Smooth is three integer box blurs; Push keeps its moves in world-anchored buckets. A 2048² cook with 50 strokes takes 92 ms |
| E2 | The 3D-view sculpt editor | tir-ui (new sculpt_ui/, palette, viewport hook-up) | implement, opus. **Done 27 Nov.** With a Sculpt node selected, the strip is Select plus the five tools (keys R, L, M, F, U); `[`/`]` size the brush; the brush lives in the editor, not the project |
| E3 | Bake to image | tir-ui (new bake.rs, node menu, details button), tir-io (16-bit writer if needed) | implement, opus. **Done 27 Nov.** Refuses a node in a group, a field outside Image In's −5000..9000 m, and a step that would touch a locked node. Not offered in Learning mode |
| E4 | Quality pass: each tool on a real Scene, close looks for one-cell faults; guide section; STATUS | snapshots, docs | main session. **Done 27 Nov:** each tool measured on Rolling Hills (Raise and Lower exact at the centre, Flatten exact at its level, Push carries a hilltop about one radius), close looks clean; the brush's default hardness changed from 0.3 to 0 |

Gate: `pwsh scripts/ci.ps1 -RequireGpu` once at the end; one verify pass on the phase diff, its findings fixed in one pass; then commit and push (owner's answer, 26 Nov).
