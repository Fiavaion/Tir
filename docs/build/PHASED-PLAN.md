# Phase D: start from shapes

The owner's walkthrough note (20 Nov): "add 3D primitives into any scene… put a sphere onto a plane and then that is used as starting point for adding erosion", for a better creative flow. Form [2026-11-26-start-shapes.html](questions/2026-11-26-start-shapes.html): every answer is the recommended one.

## Decisions

- **D1. One Shapes node** holds any number of shapes, laid over the ground wired into its optional `height` input (none wired: flat ground at 0 m). Output: `height`. The single-shape nodes (Dome, Mountain, Crater, Ridge Line, Slope Ramp) stay as they are.
- **D2. Kinds:** Sphere, Cone (optional crater on top), Box, Cylinder, Wedge, Ring. Pyramid and Ramp are not in this phase.
- **D3. Editing in the 3D view** with the Shapes node selected (Advanced mode, as the Path editor): a toolbar picks the kind; a click on the terrain drops a shape there; dragging a shape moves it; handles change size (width and length), height and turn; Alt + click deletes. Each change is one undo step; while dragging, the terrain recooks at low resolution from a copy of the graph, and the full cook follows on release (the Path editor's pattern, `crate::tool_ui::LiveCooks`). The selected shape's values are also sliders in the details panel.
- **D4. How a shape meets the ground,** per shape: **Add** (default), **Raise to**, **Lower to**, **Flatten**.
- **D5. Irregularity** per shape, 0..1, default 0.2, with its own Seed.
- **D6. Start from shapes:** a starter recipe, first in the picker's Recipes row: a flat plane with one sphere, then erosion, rivers, colour (and, as the wooded Scenes do, a Foliage Scatter planting its woods).

A height map cannot hold overhangs: a Sphere is its top half.

## Data model (tir-core)

`tir_core::shapes` (beside `paths`), re-exported from `tir_core`:

```rust
pub enum ShapeKind { Sphere, Cone, Box, Cylinder, Wedge, Ring }     // ids "sphere", "cone", ...
pub enum ShapeMode { Add, Raise, Lower, Flatten }                  // ids "add", "raise", "lower", "flatten"
pub struct Shape {
    pub kind: ShapeKind,
    pub pos: [f32; 2],      // centre, world metres (the frame PathPoint::pos uses)
    pub width_m: f32,       // across, before the turn (10 m ..= 50 km)
    pub length_m: f32,      // along (10 m ..= 50 km); round kinds: an ellipse
    pub height_m: f32,      // -5000 ..= 9000; negative digs in
    pub turn_deg: f32,      // compass bearing of the length axis, 0 = north, clockwise
    pub edge_m: f32,        // soft edge, 0 ..= 5000
    pub form: f32,          // 0..1, per kind: Cone crater size, Box corner rounding, Wedge crest roundness, Ring wall thickness (Sphere, Cylinder: unused)
    pub mode: ShapeMode,
    pub foot_m: f32,        // Raise/Lower/Flatten: the level the shape stands on (absolute metres); Add ignores it
    pub irregularity: f32,  // 0..1, default 0.2
    pub seed: u32,          // this shape's own random stream
}
pub struct ShapeList(pub Arc<Vec<Shape>>);   // like PathList: sanitised(), summary(), is_empty(), len()
pub const SHAPES_PARAM: &str = "shapes";
```

- `ParamKind::Shapes`, `ParamValue::Shapes(ShapeList)`, `ParamSchema::shapes(..)` and `ParamValue::shapes()`, wired everywhere `Paths` is: default value, normalise (sanitise), validate, summary, the cook hash, graph.toml load and save (a table of tables, like paths; an unreadable entry is dropped and counted in the load warnings like paths), the assistant (cannot set shapes; summarised by count and kinds, never coordinates), the plan list, the details panel (not a widget: "Click the terrain in the viewport to add shapes"), undo merging (its own step, as strokes and paths).
- graph.toml: one table per shape, every field named, readable (e.g. `[[nodes.params.shapes.shape]] kind = "sphere" pos = [4000.0, 4000.0] width_m = 3000.0 ...`).
- `sanitised()` clamps every field to its range and drops non-finite ones.

## The Shapes node (tir-nodes, CPU reference)

`shapes` in category Generate, beginner; help: "Lays simple shapes (spheres, cones, boxes, cylinders, wedges, rings) on the ground wired into it, for erosion and the rest of the graph to work on. Place and size them in the 3D view."; synonyms: primitives, sphere, cone, box, cylinder, wedge, ring, block, blob, base shape, start shape. Inputs: optional `height`. Params: `shapes` (the list). Output `height`.

For each shape in list order, on the result so far:
- Local frame: rotate the world offset from `pos` by `turn_deg`; `u` along the length (half `a = length/2`), `v` across (half `b = width/2`).
- **Irregularity:** before evaluating, the position is warped by world-anchored gradient noise seeded by the shape's `seed` (amplitude `irregularity × 0.15 × min(a, b)`, scale about `min(a, b)`), and the profile is multiplied by `1 + irregularity × 0.2 × noise` at about a quarter of that scale. Seeded by world coordinate and the shape's seed only (never cell, tile or thread).
- **Profile** `p` (0..1) over the footprint, `r = sqrt((u/a)² + (v/b)²)`:
  - Sphere: `sqrt(1 − r²)`.
  - Cone: `1 − r`; with `form > 0` a crater of radius `form` (share of `r`) cut from the top: the rim at `1 − form`, the bowl falling to about 60 % of the rim's height at the centre.
  - Cylinder: 1 inside the ellipse.
  - Box: 1 inside the rectangle `|u| ≤ a, |v| ≤ b`, corners rounded by `form × min(a, b)`.
  - Wedge: across, `1 − |v|/b` blended towards `sqrt(1 − (v/b)²)` by `form`; the ends are rounded (a stadium footprint).
  - Ring: a raised wall centred on `r = 1 − t/2` with `t = 0.05 + 0.9 × form` (default form 0.3), a smooth (cos²) bump of width `t`; the floor inside is 0.
- **Soft edge:** `w = smoothstep(0, 1, −d / e)`, where `d` is the signed distance in metres to the footprint boundary (negative inside) and `e = max(edge_m, 2.5 × cell size)`, so an edge is never sharper than about 2.5 cells. For Add, the shape adds `height_m × min(p, w)` (the S4 look pass: the product `p × w` made a band about 1.7 times as steep as the flank round the foot of a cone or wedge); for the other modes `s = foot_m + height_m × p` and the result is `lerp(b, max(b, s), w)` (Raise), `lerp(b, min(b, s), w)` (Lower), `lerp(b, s, w)` (Flatten).
- Never samples the input at a point (so any tile cooks the same as the whole map). Deterministic: the same list and input give identical bytes.
- Every node rule: schema, CPU reference, unit tests (each kind's peak, footprint and edge; each mode; irregularity 0 is exact and symmetric; tiles match the whole; determinism; a negative height digs), one-line help, synonyms. GPU kernel: not needed (it is cheap); the engine's CPU path cooks it.

## The 3D-view editor (tir-ui, `shapes_ui`, mirroring `path_ui`)

- Active when the selected node is a Shapes node, in Advanced mode, outside Replay.
- Toolbar (the Path editor's overlay panel): the six kinds as buttons, the active one highlighted; the selected shape's mode; Delete.
- Click on the terrain (not on a shape): add a shape of the active kind there: width/length 2000 m (or a quarter of the map, whichever is smaller), height 600 m, edge 200 m, form 0.3, Add, irregularity 0.2, a new seed (one more than the largest in the list), `foot_m` = the ground height under the click (from the cooked surface). The new shape is selected.
- Click on a shape: select it. Drag its body: move (`foot_m` follows the ground under the new centre for Raise/Lower/Flatten). Handles drawn over the terrain for the selected shape: two size handles (end of the length axis, side of the width axis), a height handle (a vertical stalk above the centre; drag up/down), a turn handle (a ring handle off the length end). Alt + click on a shape deletes it.
- Shapes are drawn as their footprint outline on the terrain (selected one brighter), as paths are.
- Every add, move, resize, height change, turn and delete is one undo step (`Action::SetParam` on `shapes`, old and new lists). Nothing touches the project until the gesture ends; Esc cancels a drag; a drag that ends where it began leaves no step.
- While dragging: low-resolution live cooks from a copy of the graph, the full cook on release (`LiveCooks`).
- Details panel: the selected shape's fields as sliders and dropdowns (kind, mode, width, length, height, turn, edge, the form slider labelled for the kind, foot level for the non-Add modes, irregularity, seed). Each slider change is one undo step.

## Start from shapes (tir-learn)

A recipe `start-shapes`, "Start from Shapes", grade starter, first in `all_recipes()`: "A flat plain with one sphere on it, already eroded, with rivers and colour. Move it, resize it or add more shapes and watch the erosion work on them." Graph: Plane (100 m) → Shapes (one Sphere at the centre, 3000 m wide, 1200 m high) → Erosion → Rivers → Surface Colour (temperate), plus the Foliage Scatter planting the colour's woods as the wooded Scenes do. 8 km square. Thumbnail `recipe-start-shapes` (the picker test demands one), made the way the other recipe thumbnails are.

## Slices

| Slice | What | Files | Who |
|---|---|---|---|
| S1 | Data model, the `Shapes` param plumbing, the Shapes node with tests, docs | tir-core (shapes.rs, schema, validate, lib), tir-project, tir-ai (prompt, plan, reply), tir-ui (param_row, details, actions, core_state: only what the new variant needs to compile and behave like paths), tir-nodes (new shapes node file, lib register) | implement, opus. **Done 26 Nov** (uncommitted): `tir_core::shapes`, `tir_nodes::shapes_node` |
| S2 | The 3D-view editor and the details-panel sliders | tir-ui (new shapes_ui/, viewport hook-up, details) | implement, opus |
| S3 | Start from shapes recipe and thumbnail | tir-learn recipes, thumbs, picker list | main session. **Done 26 Nov:** `recipes/start.rs`. It uses the Erosion node (150 000 years), not Landscape Erosion, which wore the sphere down to a small cone inside a ring at the old footprint |
| S4 | Quality pass: each kind eroded, close looks for one-cell faults; tune defaults | snapshots | main session. **Done 26 Nov:** all six kinds raw and eroded, the four modes on noise ground, and a close look at the eroded recipe. One fault was fixed: Add now uses `min(p, w)` (see Soft edge), with a test |

Gate: `pwsh scripts/ci.ps1 -RequireGpu` once at the end; one verify pass on the phase diff, its findings fixed in one pass.
