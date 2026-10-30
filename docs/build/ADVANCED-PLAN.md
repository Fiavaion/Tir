# Advanced mode plan: presets as building blocks, groups, masks, painting and paths

Written 30 Oct 2026 from the owner's request:

> More granular control over the individual presets. Take those presets and use them as a starting
> point for other scenes. A mask layer, so a group of nodes can be masked out of a different group
> of nodes. Draw strokes on the surface to tell the system that a mountain range should flow in this
> direction along this path. Multiple paths, different masks, a wider range of customisability,
> contained in an Advanced mode: Learning, Standard, Advanced.

This plan follows the PRD where the PRD already names the feature, and says so:
- Groups/macros (FR-G1, Utility → Group/Macro).
- Promote any parameter (FR-G7).
- Paint Mask and Spline/Path Shape (§6, Shapes).
- Layer With Mask (already built).

The project rules apply to every slice, and the plan relies on them:
- Parameters are in world units.
- Output is deterministic.
- Random numbers are seeded by world coordinate plus node seed.
- The UI thread never blocks on a cook.
- Every node ships with a schema, a CPU reference, a test, help text and synonyms.

## Where we start (30 Oct 2026)

| Have | Missing |
|---|---|
| Learning and Standard modes (`Mode` in tir-ui/src/lib.rs) | Advanced mode |
| 30 Scenes and Recipes, each with 2–6 promoted sliders and a lesson | Grouped or "all settings" control per Scene; saving your own presets |
| Save As; a changed shipped copy is kept as "(your edits N)" | "New from this Scene", a My Presets shelf, inserting a Scene into another project |
| Blend's optional mask input, Layer With Mask, Choose By Mask, height/slope/flow selectors | Groups; a mask on a group of nodes |
| Viewport hover probe (height, slope) | Picking a point on the surface to draw on; brush and path tools |
| Wire types: Height, Mask, Colour | A direction type (which way a range or river should run) |

## Mode split

| Mode | Who | What they see |
|---|---|---|
| **Learning** (as now) | Students starting out | Simple view, lessons, Replay, beginner palette |
| **Standard** (as now, plus phase 1) | Most students | Full palette and graph, Scene sliders in sections, "Show every setting", My Presets |
| **Advanced** (new) | Confident students, teachers | Everything in Standard, plus groups, masks on groups and nodes, Paint and Path tools in the viewport, the Outliner, and promoting and editing sliders |

- Switching modes is always free from the View menu. The PRD says the choice is never forced.
- A project opened in a simpler mode keeps its groups, masks and paths. They cook the same; only the tools to edit them are hidden.
- Groups show collapsed in Standard mode.

## Data model decisions

The heavy lifting happens here, once.

1. **Groups are a document construct, flattened before cooking.**
   - `graph.toml` gains a `[[group]]` table with:
     - id, name and colour;
     - member node ids;
     - exposed input and output pins;
     - exposed parameters;
     - an optional mask.
   - The engine cooks the flattened graph, so the cache, GPU path, determinism and the Unreal bridge are untouched.
   - A test proves that a grouped graph and its ungrouped twin produce byte-identical output.
2. **A mask on a group (or on a single node) also flattens.**
   - It becomes a Layer With Mask between the group's input and its output: the group's work shows where the mask is white, and the land underneath shows elsewhere.
   - Settings: Strength (0–1), Invert, and Edge softness (metres).
   - "Mask group A out of group B" is wiring A's output (or a selector on it) into B's mask with Invert on.
3. **Strokes are vectors in world metres, not pixels.**
   - A stroke is a list of points (x, y in metres), with radius (m), strength and falloff per point.
   - Strokes live in the node's parameters, saved in `graph.toml`, so they:
     - undo like any edit;
     - diff in git;
     - rasterise identically at preview and at 8129² build size.
   - Painted masks are not stored as images, so they never go blurry or change with resolution.
4. **Paths are vectors too.**
   - A path is a polyline smoothed as a centripetal Catmull–Rom curve (Yuksel et al. 2011).
   - Each point has a width (m) and a height or depth (m).
   - One Path node holds any number of paths.
5. **A new wire type, Direction.**
   - It is a unit vector field per cell, drawn as a two-channel image. It answers "which way should the land run here?"
   - It comes from paths: the tangent of the nearest path, blended by distance.
   - Warp, the noise nodes and Mountain gain an optional Direction input that stretches their features along it (anisotropic noise: stretch the sample coordinates along the local direction).

## Phases

Every phase:
- ships on its own, with its tests green, CI passing and a commit;
- adds before/after renders in `docs/build/shots/`;
- ends with an independent review.

### Phase 1: presets you can build on (Standard mode)
*Most value for the least work; no new engine concepts.*

**Granular control**
- Each Scene's sliders are sorted into sections: Shape, Erosion, Water, Surface.
- "Show every setting" lists every parameter of every node in the Scene, under the node's friendly name, with units and help text.
- Every Scene gets a Variation seed slider, so one preset gives many landforms.
- Advanced only: promote, unpromote, rename and set the range of any slider (the ↑ button exists; it gains an edit form).

**Presets as starting points**
- "New from this Scene" makes an untitled copy that remembers which Scene and version it came from.
- File → Save as My Preset stores the project in `~/Documents/Tir/Presets/` with a rendered thumbnail. The snapshot renderer already exists.
- My Presets appears as a shelf in the startup picker beside the shipped Scenes.

**Acceptance**
- From River Gorge, a student can make, save and reopen their own preset in under a minute, with no file dialog except the name.
- The picker shows that preset's thumbnail.
- Sections are filled in for all 30 Scenes, which `scripts/mkscene.py` generates from the specs.

### Phase 2: groups (Advanced)
- Select nodes, then Group (⌘G). Groups can be collapsed and expanded, renamed and coloured. Double-click a group to open it; a breadcrumb leads back out.
- Exposed parameters show on the collapsed group.
- **Insert Scene as group:** drop any Scene or My Preset into the current graph as one collapsed group, with a height input and output. This is how presets become building blocks, for example River Gorge's carving applied to your own mountains.
- Undo and the construction log cover grouping, ungrouping and editing inside a group.

**Acceptance**
- Grouped and ungrouped twins give byte-identical output.
- Inserting River Gorge into a blank project and wiring it to Mountain cooks.
- The water invariant test passes on all Scenes with their graphs grouped.

### Phase 3: masks on groups and nodes (Advanced)
- Every group, and in Advanced every Height node, gains an optional **Mask** pin plus Strength, Invert and Edge softness.
- **Mask view:** the viewport's existing Mask button shows the selected group's mask in colour over the terrain.
- The Outliner, a side panel, lists groups and their masks with visibility, solo and lock.

**Acceptance**
- A "mountains only above the lake" example: Erosion masked by Height Select.
- A "one group cut out of another" example: Dunes masked out of Mesas by an inverted mask.
- Both cook identically on CPU and GPU.

### Phase 4: Paint Mask (Advanced; in Standard as a node)
- A **Paint Mask** node. Its brush tools (Paint, Erase, Smooth) work in the 3D and 2D viewport, picking the surface by casting a ray onto the heightfield.
- Radius is in metres, with strength and falloff. Strokes are recorded as vectors (decision 3).
- During a stroke, only the changed patch is rasterised and the preview cooks at low resolution. The full cook runs when the brush is released, so the UI never blocks.
- Several Paint Mask nodes are allowed; each is a separate mask layer with its own name and colour.

**Acceptance**
- Painting at 1009² preview stays above 50 fps.
- The same strokes give byte-identical masks across runs.
- A 505² preview and an 8129² build match where they overlap.

### Phase 5: Paths: "make the range run along here" (Advanced)
- A **Path** node.
  - Draw a path by clicking points on the terrain; drag points to edit, and Alt-click to delete.
  - There are several paths per node, each named.
  - Width and height can be set per point.
- Outputs:
  - **Mask:** distance to the path with soft edges, width in metres.
  - **Height:** a profile along the path, chosen from Ridge, Valley, Plateau or Channel, broken up by noise so it never reads as a ruler line. This applies the lesson of the river-bank fix.
  - **Direction:** the wire type from decision 5.
- Consumers:
  - **Mountain range along a path:** Path height (Ridge) plus ridged noise steered by Path direction. This gives "this range flows in this direction".
  - **River along a path:** Rivers gains an optional **Guide** mask input. The guide lowers the surface water routes over and carves the valley along the path. The water rules still hold: water never runs uphill, and the guide only makes downhill routes cheaper.
  - **Warp and the noise nodes** take Direction, so any texture can be combed along the paths.
- Example Scenes: "Guided Range" (two ranges meeting at a pass) and "Drawn River".

**Acceptance**
- A path drawn as an S produces a ridge whose crest follows the S, and the river_lines metric shows no grid-locked lines.
- A guide drawn up a slope produces no uphill water (tests/water.rs).
- CPU and GPU agree on everything the Direction input drives.

### Phase 6: Advanced mode polish and teaching
- Keyboard shortcuts and a tool palette in the viewport (Select, Paint, Erase, Smooth, Path).
- The Outliner grows to list paths and painted layers.
- Unreal: paths can optionally go across as Landscape Splines. This is to be checked, because the Python bridge's spline support needs a probe first.
- Docs: an "Advanced mode" chapter in docs/guide, and teacher notes.
- Two Advanced lessons, built with the existing lesson system: "Mask a group" and "Draw a range".

## How this fits the rest of the work

| Order | Work |
|---|---|
| Now | Finish the Hoodoo Badlands straight-line erosion fix (agent running), then rebuild and notarise the app with the river-bank fix |
| 1 | Phase 1 (presets), which also closes the STATUS item "Scene sliders" |
| 2 | Phases 2 and 3 together (groups, then masks on them), with a shared design review before code |
| 3 | Phase 4 (Paint Mask), which needs viewport picking; that picking is reused by phase 5 |
| 4 | Phase 5 (Paths and Direction), the largest phase; split into Path → Mask/Height, then Direction plus consumers, then the river guide |
| 5 | Phase 6 polish, docs and lessons; then the M6 hardening items (soak test, accessibility) on the larger app |

**Routing:**
- Each phase is planned and reviewed on the orchestrator.
- It is built as two or three implement slices, run in parallel when they touch separate files.
- It is reviewed by a verify pass at high effort.
- Owner checkpoints come after phases 1, 3 and 5, each with a notarised build to try.

**Rough size:**

| Phase | Implement slices |
|---|---|
| 1 | 1–2 |
| 2 and 3 | 3 |
| 4 | 2 |
| 5 | 4 |
| 6 | 2 |

## Open decisions for the owner

1. **"Show every setting" in Standard mode, or only in Advanced?** Recommended: Standard, collapsed by default.
2. **Should teachers be able to lock a class into Learning or Standard mode** (a classroom setting)? Recommended: later, after phase 6.
3. **Direction as a visible new wire type** (one more colour to learn), or hidden inside path-aware nodes? Recommended: visible; it is the general mechanism behind "flows in this direction".
4. **Paths to Unreal as Landscape Splines:** worth a probe in phase 6, or out of scope?

## Phase 2–3 design: groups and masks (30 Oct 2026)

### Groups are membership, not containers
- `Graph` gains `groups: BTreeMap<GroupId, Group>`. It has a serde default and is not written when empty, so every existing `graph.toml` stays byte-identical.
- Each `Group` has:
  - `id`, `name` and `colour`;
  - `members: BTreeSet<NodeId>`;
  - `parent: Option<GroupId>` for nesting;
  - `collapsed` and `pos`;
  - `exposed_params: Vec<{node, param, label}>`;
  - `entry: Option<PinRef>`, the internal input pin that the group's "land underneath" feeds;
  - `mask: Option<GroupMask>`.
- Nodes stay in the flat graph, and wires stay node to node. A group's pins on the canvas are derived: they are the wires that cross its boundary, plus the `entry` pin.
- A plain group therefore changes nothing that cooks. Grouped and ungrouped output is identical by construction, and the test proves it.
- Rules:
  - A node belongs to at most one group at each level.
  - A group's members must all share its parent.
  - Deleting a group ungroups it and keeps its nodes.

### A mask flattens to Layer With Mask, inside the engine
- `GroupMask` holds:
  - `from: PinRef`, a Mask or Height output anywhere outside the group;
  - `strength` (0–1);
  - `invert`;
  - `soften_m`, edge softness in metres.
- `Engine::cook` and `Engine::cook_nodes` flatten before cooking, so every caller gets it for free: the UI, CLI build, snapshot, water check, layers, the Unreal push and lessons.
- For each masked group with output node `O`:
  - The flattener adds a synthetic `layer_with_mask` node `L`. Its inputs are the land underneath (the wire into `entry`; a 0 m plane if there is none), `O`, and the mask (softened, then inverted, then multiplied by strength).
  - Every wire from `O` to a node outside the group is redirected to `L`.
  - Synthetic ids are taken from a reserved range derived from the group id. They are stable, so the cook cache works.
- Viewing node `O` itself (solo) shows the unmasked result. The graph's result goes through `Graph::result()`, which maps `output` to `L` when the output is a masked group's output. Callers that read `graph.output` directly switch to `result()`.
- The lint (Rivers last), cycle checks and determinism all run on the flattened graph. A mask taken from inside its own group's downstream is a cycle and is refused when it is set.
- **Per-node mask (Advanced):** it is a group of one with a `solo` flag. The canvas draws it as the node with a mask pin, not as a group frame. It is one mechanism with one test suite.

### Undo
- New actions:
  - `CreateGroup { group }`;
  - `DeleteGroup { group }` (ungroup);
  - `SetGroup { old, new }`, which covers rename, colour, members, exposed parameters, entry, mask and collapse.
- Insert Scene as group is one `Action::Group` of AddNodes, Connects and a CreateGroup. Node ids are remapped into this graph's `next_id` range.
- Each action is written to `history.jsonl` and described in plain language for the assistant and Replay.

### Canvas
- An expanded group is a tinted frame behind its members, with a title bar. A collapsed group is one box with the derived pins, its exposed parameters and a mask pin.
- Double-clicking a group shows only its members, with a breadcrumb bar ("Graph › River Gorge › Banks") to go back out.
- ⌘G groups the selection and ⇧⌘G ungroups it. Dragging a node into or out of a frame changes its membership.
- Insert Scene as group is in the add-node menu and the picker in Advanced mode. It places the group at the cursor, collapsed, with its entry left unwired, so the student chooses where their land enters.

### Masks in the UI
- A mask pin sits on the group (or on any Height node in Advanced). Wire any Mask or Height output into it.
- The group's settings show Strength, Invert and Edge softness.
- The viewport's Mask button shows the selected group's effective mask, softened and inverted, as an overlay.
- The Outliner, a side panel in Advanced mode, lists groups and masks with show, solo, lock and rename.

### Slices
| Slice | Scope | Depends on |
|---|---|---|
| 2A core | `Group`/`GroupMask` types and serde; flatten in the engine; `Graph::result()`; the new actions with undo and log; Insert Scene as group as a core function; tests (grouped = ungrouped bytes, masked group = hand-wired Layer With Mask bytes, CPU = GPU, cycle refusal, round trip, every Scene groups and ungroups cleanly, water invariants with groups) | – |
| 2B canvas | frames, collapse, enter and breadcrumb, ⌘G and ⇧⌘G, drag membership, derived pins, exposed parameters, Insert Scene as group in the UI | 2A |
| 3 masks UI | mask pins on groups and on Advanced nodes, mask settings, Mask overlay, Outliner | 2A; after 2B (same canvas file) |
