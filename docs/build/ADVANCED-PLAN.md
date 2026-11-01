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
   - **As built (phase 4):** radius, strength, edge and hardness are stored once per stroke, not per point. Mouse input has no pressure, so every point of a stroke has the same brush; one set per stroke keeps a stroke to one readable line in `graph.toml`. Per-point values can be added later, with serde defaults, if pen pressure arrives.
   - The brush the next stroke uses is not in the graph: it is kept per Paint Mask with the project's view settings in `project.toml`, so changing it is not an undo step; like anything written to the project's files, a real change leaves the project unsaved until it is saved. The layer's name and colour stay node parameters, since they label the mask.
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

**As built (slice 5A: the Path node, Height and Mask):**
- Data (`tir-core/src/paths.rs`): a `paths` parameter holding named paths; each point is "x,y,width,height" in metres on one line per path. On disk the list is a table (`[[nodes.params.paths.path]]`), so it never reads back as strokes. Unreadable paths are dropped with a warning.
- Curve: centripetal Catmull–Rom with mirrored end points, sampled a tenth of the width apart, 20 to 250 m (`Path::curve`), each sample with its tangent, distance along the path, width and height. Width and height ease between points.
- Cook (`tir-nodes/src/path.rs`): pin 0 Height, pin 1 Mask. Each pixel takes the largest mask and profile over the curve's pieces in reach, so bends and crossings never step. Roughness warps the sample point, swells the width and varies the height (seeded by the node's Seed). Profiles: Ridge, Valley, Plateau, Channel. The edge never fades over less than 15% of the half-width. Path names and the display-only Colour are left out of the cache key, so renaming or recolouring recooks nothing.
- **Wander** (`wander_m`, 0–500 m, default 0; added 1 Nov at the owner's request, "a value that allows the user to increase or decrease deviation from that path"): the line strays sideways from where it was drawn (`Path::wandered` in `tir-core/src/paths.rs`, called through `Style::curve`). The offset is a sine along the distance travelled, whose pace (±45%) and swing (55–100% of Wander) are each varied by smooth noise, so the bends alternate like a river's but no two are the same length or size. A full meander averages ten times Wander, never under 200 m nor under eight of the drawn curve's sample spacings (a tenth of the path's width each), so it reads the same at any setting and a wide path meanders on the scale of its width: the farthest bend is about Wander from the drawn line (0.6–1.05 times it on a 10 km line, by seed), the line never runs more than about 50° off the drawn one, and it never turns on a radius under a third of Wander. The ends stay pinned to the drawn ends, easing in over an eighth of a meander. The noise is a function of distance along the line in metres and the node's Seed (its own stream, apart from the roughness), never of tiles, threads or point indices. At 0 the curve is `Path::curve` itself, so every project made before Wander cooks byte for byte the same. Height, Mask, Direction and the Unreal splines (`tir_ue::spline_path` takes the wandered curve) all come from that one line. The viewport still draws and edits the points and the line as drawn.
  - **Cost.** The wandered line is never sampled finer than the drawn curve (and at most a thirty-second of a meander apart), so the Path costs what it did. Guided Range's Path (two ranges 2–3 km wide) at 8129², CPU: 2.1 s at Wander 0, 2.1 s at 20, 2.2 s at 150 and 2.2 s at 500, the same 62 samples (`wander_cost_on_the_guided_range_at_8129` in `tests/path.rs`). The first version sampled every 10 m whatever the width: 35.6 s at Wander 20 and 9.0 s at 150 on this machine (the review measured 98 s and 25 s).
  - **No loops.** To each side the line strays at most 0.9 of the way to the drawn line's medial axis on that side: the radius of the largest circle touching the line there that holds no other part of it (the bend's radius on the inside of a bend, half the gap where another stretch lies across), eased in from half that, so a gentle line is untouched. Moved by less than that along their own sideways directions, no two samples can meet. A 150 m hairpin at Wander 250 and a 300 m hairpin at 500 never cross themselves over seeds 1–16 (`a_wandered_line_never_crosses_itself_round_a_tight_bend`); without the limit, seed 2 crosses.
  - **Known limit.** The drawn spacing used for the meander length is the largest gap anywhere on the path, so one very wide span (two points 2.5 km wide at a river mouth) lengthens the meander along the whole path. Per-span spacing would fix it if it ever matters.
  - **Unreal.** A wandering path's control points are a sixteenth of a meander apart or closer (the first curve sample past that is kept, so at least eight a meander), against 100 m otherwise. The spline as Unreal draws it (Hermite along each point's direction, TangentLen one chord) stays within 1.2–1.8 m of the wandered line at Wander 20 and 200 m. The Drawn River now sends 109 control points instead of 96; its heights and layers are byte for byte unchanged by the review fixes.
- Editor (`tir-ui/src/path_ui.rs`, sharing `tool_ui.rs` with the brush): click adds a point (into the line when on it, else at the end), drag moves one, Alt-click deletes one, and the toolbar picks, adds, renames and deletes paths and sets the chosen point's width and height. Each is one undo step.
- For 5B: Direction can come from `Pieces` (`Piece::closest` and `CurveSample::lerp` give the tangent at the nearest point) as a third output, pin 2.

**As built (slice 5B: Direction and its consumers):**
- Wire type (`tir-core/src/field.rs`): `DataKind::Direction`, a `DirectionField` of (axis x, axis y, strength 0..1) per cell, in world space. It is shown as a pin in reddish purple (Okabe–Ito), so open question 3 is built as recommended: visible. It converts to nothing and nothing converts to it; the canvas, the cook (`WrongType`) and the assistant's plan check refuse a mismatch.
- It is an axis, not an arrow: stored with x ≥ 0, and every consumer ignores the sign. A range runs both ways along its line, and none of the consumers needs the direction of travel; a river guide (5C) takes a Mask, not a Direction.
- Path pin 2: the tangents of the pieces in reach are added as doubled angles (the structure-tensor trick), each weighted by its length, its nearness and 1/(1 + (2d/half-width)²)². Strength is full across the width, fading over the edge plus Direction reach (`falloff_m`, default 1500 m; 800 m before the 31 Oct decision), times how much the tangents agree. Where two paths cross at right angles the preference cancels to none. A one-point path has no direction.
- Noise (`tir-nodes/src/direction.rs`, mirrored in `noise_gen_dir.wgsl`): Fractal Noise, Ridged Noise, Billow and Cells take an optional Direction (in 0) and Stretch (1–16, default 4; 3 for Cells). A squeeze that turns with the local direction tears far from the origin, so the half turn of axes is cut into 12 fixed ones, 15° apart. Each is one constant squeeze for the whole map; a cell blends the two either side of its axis and the round pattern by strength, rescaled by 1/√Σw² about the pattern's typical value so the contrast holds. It is continuous everywhere. Where the direction turns as fast as the features are long, the hand-over steepens (up to 1.6 times the steepest stretched pattern for the fractals, 3.2 times for Cells).
- Warp (in 1) combs instead of swirling: the push is noise as long as the swirls along the axis and Stretch times narrower across it, kept only along the axis. Mountain (in 0) counts distance along the axis Stretch times less (default 3), so the peak draws out into a ridge.
- Unwired, every node is byte-identical to before. Every node output of all 41 Scenes and Recipes, on CPU and GPU, hashed the same before and after; the unwired GPU kernel only moved its mode switch into `noise_value.wgsl`.
- Scene "Guided Range": two paths meeting at a pass; Path Ridge height plus ridged noise steered by the Path's Direction (multiplied by the path's height so it stays on the ranges), with hills and a dome for drainage, then the Alpine Massif's erosion, rivers and colour. The crest lies on average 110 m (west) and 145 m (north) from the drawn lines; inside the ranges the land changes half as much along the lines as across them (0.50, against 0.94 with Stretch 1). Renders: `docs/build/shots/guided-range.png`, and steered against round (Stretch 1) from one camera: `guided-range-steered.png`, `guided-range-round.png`.
- Only land enters a group. Grouping (⌘G and the assistant's group op) never takes a Direction or Mask input as the entry. Mask this group and Cut out another group refuse an entry that is not a Height input, with a plain message.
- `tir lesson-check` cooks each modify step with the earlier predict steps' changes still in place, and fails a step that changes the result on the shipped graph but nothing after a prediction (Guided Range's Stretch step after its Direction wire was disconnected, for example). It found the same fault in Alpine Massif, Caldera and Rainforest Hills, whose predict steps now come last, as Guided Range's does.

**As built (slice 5C: river along a path):**
- Rivers in 1 is an optional **Guide** that takes a Mask only (`PinSchema::mask_only`). A Height would be scaled to 0–1 and lead the river along the highest land, so it is refused like a Direction: by the canvas (`PinSchema::accepts`, with its own message for any non-Mask), the cook (`WrongType`) and the assistant's plan check. The library tags it `guide(Mask only)`. Grouping still enters by the Height, never the Guide.
- **The guide only steers; it carves nothing.** As the plan first said, it makes downhill routes cheaper. Two review rounds tried carving a valley along the guide, first before routing, then along the river's course. Both left perched rivers or shelves beside the cut, so neither was kept, and the Guide depth parameter is gone. A graph saved with a `guide_depth` still loads and cooks the same; the setting is ignored. Parameters: Guide width (m, 20–3000, default 400), how far either side of the line water is drawn onto it; Guide strength (0–1, default 1). Unwired, or at strength 0, Rivers is byte-identical.
- **How the guide steers** (`guided_receivers` in `simulate/rivers.rs`). Every step still goes downhill on the same breached routing surface, so water never climbs. Where the guide pulls (`guide_pull`: on the guide 1 plus how far inside it, falling to 0 half the Guide width outside it), a cell may take any downhill neighbour that meets two conditions:
  - it falls at least half as steeply as the steepest way down (`GUIDE_FOLLOW` 0.5 at full strength; at strength 0 only the steepest);
  - it stays on low ground (`low_around`): across the step and the two steps 45° either side of it, the ground within 150 m is nowhere more than 12 m below where the land's general slope would put it. The general slope is the secant across the 150 m reach in x and y, so a plain tilted however steeply is low ground everywhere, while a bench or a valley side above a floor beside it is not. (The first version measured against the cell's own height, a hidden cut-off of about 8%: across a diagonal step the ground falls with the tilt, and steering died on steeper plains, including the lesson's first step.)
  - the ground itself falls. On a level tread or a filled flat the routing surface falls only by its tie-break, and a step along the level is not downhill. Without this rule a 5 m terraced 5% ramp had one climb.

  Among those, it takes the one the guide pulls hardest, which is the middle line; ties go to the steeper. Elsewhere, steepest descent stands.
- **No river set on a bench** (`keep_off_benches`). Where a river cell downstream of a steered cell stands perched as the water check measures it (more than 20 m above the lowest ground within 150 m across its course three cells on), and the unguided land has no perched river in that cell, every steered cell above it goes the steepest way instead. This repeats until none is left. It is judged on the land Rivers is given, which the river's own channel only lowers. On the shipped landscapes it undoes nothing in River Valley, Guided Range or the Drawn River; 0–3.5% of the steered cells in Canyonlands; and 5–21% in Wadi Canyon. The river's channel, banks, lakes and bank-slope limiter are the existing code, unchanged.
- **Straight runs.** Water steps to one of eight neighbours. Where the drawn line runs under 45° to the fall line, the pull towards the middle line already makes the course alternate between straight down and diagonal, so it follows the curve. Where the line runs at 45° or more, the other step either side of its direction is level; the follow rule refuses it, so the course can only step diagonally and runs straight until the line turns. Following such a line any other way would mean water running along a contour.
  - The Drawn River's meander is therefore drawn within about 38° of the fall line. That shortened its longest run from about 1.1 km (meander drawn up to 50° off) to under 500 m. The irregular meander that replaced the regular sine (31 Oct) is drawn within 34°: at 36–38° its long bends gave runs of 515–535 m, and the run measure moves by 100 m or more between near-identical lines, so the margin is kept.
  - With Wander (1 Nov) the long runs are the other kind: straight down the plain, where the line turns back across the fall line on a wide bend and stays within a cell or two of one column. Wander first used smooth noise (Catmull–Rom value noise along the line): its broad humps gave runs of 515–1030 m on about half the path seeds whatever the meander length (3, 4 or 6 times Wander a noise cell). The varied sine that replaced it keeps every bend's apex tight, and diagonal runs stayed under 320 m even where the line ran 50° off the fall line. Without Wander the Scene's gentle curve gives column runs of 455–911 m.
  - Error-diffused tracing along the guide's direction (Bresenham) was built and measured as asked. It changed nothing measurable: longest run 475 m against 475 m, average 334 m against 312 m. Removing it failed no test, so it was taken out again.
  - Pull dither at cell scale and wander at 80–300 m were also tried and dropped.
- **The uphill rule:** the river follows the guide wherever the land lets water flow along it and leaves it where it would have to climb or run along a valley side. Where it cannot follow, nothing is carved, so there are no dry slots. A Mask has no direction, so a guide drawn up a slope leads the river down it.
- **A lake is flat.** The nested-crater stress case (deep wide crater, shallow small one on its floor) found guided water standing up to 8 m above its lake. The cause is in Rivers, not in the guide. A cell of a pool a river runs through took the higher of its lake's level and its nearest river cell's water, and near an inflow that river cell is upstream and higher. Such a cell now takes its lake's level, kept no lower than 50 m under the deepest cut, as every other water cell is. `a_lake_is_flat_even_beside_the_river_flowing_in` pins the flat surface and fails under the old rule. `a_deep_low_river_never_rises_out_of_its_lake` pins the clamp: a single Rivers 100 m deep in a hollow. Without the clamp the course rises 98.8 m from its lake to the next cell.
  - Scope, corrected by the review: heights and layers are unchanged everywhere, but drawn water changes in 8 shipped projects. Every change is on drawn water, and every one is an improvement. Sheet cells: Guided Range on GPU 85 → 0 at 505 and 5 → 0 at 257; Estuary Marsh on CPU 11 → 0 at 505 and 1 → 0 at 257; River Valley on GPU 1 → 0 at 505; Scottish Glen at 1009 291 → 0 on CPU and 171 → 0 on GPU; Rolling Hills on CPU 8 → 1 at 1009. Alpine Massif (505) and Rolling Farmland (GPU 257) change drawn water with identical water reports. Highland Moor's largest spill fell from 1.61 m to 0.91 m. Guided Range on CPU loses one wet cell at 505 (5483 → 5482). The review also saw water rising out of lakes in Canyonlands (22–24 m) and Wadi Canyon (111 m). That was the missing clamp in the first version of this fix, now restored. Accepted for unguided graphs as a water-invariant fix. Known limit: on plains steeper than about 19% one perched cell turns steering off above it, so the guided river disappears rather than leaving the line locally; the Drawn River lesson and Plain tilt slider stay within 15%.
- **Gates** (`tests/river_guide.rs`, judged against the same graph unguided). The guide is wired to the Rivers whose water is drawn: the last one not bypassed, the same node the water check judges. (The review found the first version wiring the first Rivers in graphs with two.)
  - 0 uphill and 0 climbs anywhere;
  - no perched river and no sheet of water within two guide widths of the guide where the unguided graph has none within 25 m. A course moves a cell or two when its catchment changes, and that is not a new perched river; the review's own tool used ±3 cells.
  - **Exception for landscapes that perch more than 5% of their river cells unguided** (Wadi Canyon at 505 and 1009, 19% and 69%; Canyonlands at 1009, 13%; both terraced ramps at 25 m, 11–13%). In canyon country any course that moves at all lands on another perched bench, so cell by cell is the wrong test there. Instead: no cell on the course the guide steered is perched where the unguided graph has none within 25 m. That course runs from every cell whose way down changed, along all its receivers to the edge. Total perched is at most one percentage point above unguided, and sheet is gated as everywhere else.

  Coverage, all passing at 505 and 1009:
  - every shipped Scene and Recipe with Rivers (18 of them), with five guide shapes on the drawn Rivers: a wavering line at 400 m and 1200 m wide, and straight east–west, north–south and diagonal lines and a closed ring around the middle at 1200 m;
  - 25 stress cases: a 200 m ridge, a loop, a ring, four contours (one 2500 m steep, one 3 km wide), off and along the map's edge, corner to corner, 3 km and 20 m guides, half strength, craters of 28, 30, 32, 60 and 200 m (one also 1.5 km wide), both nested craters, a guide ending inside a deep crater and one along its wall, and an 80 m crater with lakes to 100 m under 400 m and 900 m guides; and 12 terraced ramps (5 m terraces on a 5% ramp and 25 m on 15%, each with a guide along a contour and one down the slope, 400, 1200 and 3000 m wide).
  - The Drawn River's plain tilted 2, 4, 6, 8, 10, 12 and 15% (with Wander 150 m): along 89–90% of the line, mean 10–11 m, 429–437 course cells within 60 m of it against none unguided, and 0 uphill, climbs or perched at every tilt.
  - Each step of the Drawn River's lesson, applied in turn, keeps the guided river: 437, 457 and then 455 course cells near the line, against none unguided.
  - Every Drawn River sweep case (Pattern and path seeds, other Wanders) is also held to 0 uphill, climbs and perched.
  - tests/water.rs also gates a guided River Valley Recipe and the Drawn River.
- **Mutations:** removing each mechanism fails named tests. Steering: the slope test and the Drawn River tests. The follow fraction: the steering unit test and both gate tests. The low-ground rule: the steering unit test (the bench guard now covers it in the gates). Its tilt detrend: both low-ground unit tests, the tilt test and the lesson-step test. The bench guard: both gate tests. The level-ground rule: the stress gate (the 5 m terraced ramp). The pull's middle line: the steering unit test. Its draw from outside the guide: the steering unit test, the slope test and the Drawn River tests. Lake flatness: `a_lake_is_flat_even_beside_the_river_flowing_in`, the stress gate and the landscape gate. The lake clamp: `a_deep_low_river_never_rises_out_of_its_lake`.
- **Measured** (a gentle curve with Wander 150 m, 1 Nov; the hand-drawn irregular meander before it: 90%, mean 9 m, worst 81 m, run 337 m; the regular sine before that: 90%, mean 11 m, worst 89 m, run 277 m). All distances are to the wandered line. Drawn River at 505: the river runs along 90% of the line, mean 10 m and worst 96 m from it; longest straight run 416 m. Over Pattern and path seeds 1–16 (a path seed also picks the wander): at least 89% of the line, mean at most 12 m (5.9 m average at 1009), worst at most 98 m. Longest straight run (course cells within 60 m of the line): 455 m at 505 (path seed 2) (354 m average) and 327 m at 1009 (255 m average). At Wander 100 m, path seeds 1–16 at 505: at most 475 m. Not every Wander keeps every seed under the 500 m bound, an aesthetic limit (how straight the river looks), not a water one: at 60 m path seed 12 runs 614 m; at 250 m 1 of 16 path seeds does (seed 14, 515 m); at 500 m 3 of 16 do (seeds 3, 9 and 15, 554–574 m). Every one of those 32 cases at 250 and 500 m has 0 uphill, climbs and perched. So the full sweep gates the Scene's Wander and 100 m on every bound for every seed, and 250 and 500 m on the water rules for every seed (the run reported, not gated); 250 m is held to every bound on chosen seeds. The Pattern sweep gives the same numbers for every seed (see Found below).
  - A guide drawn straight up a 400 m slope: 0 uphill and 0 climbs; the river runs down the lower 55% of the line (where 4 km² has drained onto it), mean 15 m and worst 91 m from it. Over a rise: 0 uphill. 505 against 2017: heights differ by 0.08 m on average (99th percentile 0.37 m); line to river, mean 15 m against 9 m. Two cooks are byte-identical.
- Cost: at 8129² a guided Rivers takes 18.0–18.6 s against 16.5–16.8 s unguided, about +10% (measured before the bench guard). The whole Drawn River build at 8129² on CPU: 35.0–35.3 s guided against 29.4–29.6 s unguided; it was 31.2 s guided before the bench guard, so the guard costs about 4 s (its repeated drainage passes). The earlier carving build was +35%.
- **Found, not changed (before this slice, unguided):** in a 200 m basin a river rises 3.1 m from one cell to the next, away from any lake; and in a 60 m hollow two outflow channel cells stand 4 m above the lake they leave.
- **Found, not changed (31 Oct):** the Drawn River's Pattern sweep in `tests/river_guide.rs` gives identical numbers for all 16 seeds, before and after the new meander, The sweep does vary the land (node 2's seed changes the build), but 15 m hills at a 2500 m scale never reverse the tilt, so the guide alone decides the course. To make it test something, sweep with Hill height raised.
- Scene "Drawn River": a gentle curve from 300 m below the high edge to 100 m above the bottom (13 points, one wave 200 m either side, never more than 7° off the fall line), drawn as a Path with Wander 150 m, which bends it into an irregular meander; a River wander slider (0–500 m) shows the slider doing the work. (It replaced a hand-drawn irregular meander, 49 points with the bends baked in (31 Oct), and before that a regular sine, 400 m either side, that the owner called "a very regular wave on a smooth plain".) The Path's Mask feeds the Rivers Guide, on a plain tilted 600 m over 10 km with 15 m hills and no Erosion. Erosion cuts grooves straight down a tilt, and steering rightly cannot cross them. The Plain tilt slider runs from 2% to 15% (200–1500 m), the range the tilt test covers. The lesson: tilt the plain to 10–15% (Rise 1000–1500 m), start the river higher up, set Wander to 250 m or more and watch the bends widen, then predict (last) what disconnecting the Guide does. The answer: the river along the line disappears, the water runs down the plain in thin parallel streaks, and only a few small streams form near the bottom (94–178 course cells over the whole map unguided, none near the line). Renders: `docs/build/shots/drawn-river.png`; the same with Guide strength 0, `drawn-river-unguided.png`; and the guide drawn up a slope, `guide-up-a-slope.png`.

**Acceptance**
- A path drawn as an S produces a ridge whose crest follows the S, and the river_lines metric shows no grid-locked lines.
- A guide drawn up a slope produces no uphill water (tests/river_guide.rs; tests/water.rs gates a guided River Valley).
- CPU and GPU agree on everything the Direction input drives.

### Phase 6: Advanced mode polish and teaching
- Keyboard shortcuts and a tool palette in the viewport (Select, Paint, Erase, Smooth, Path).
- The Outliner grows to list paths and painted layers.
- Unreal: paths can optionally go across as Landscape Splines. This is to be checked, because the Python bridge's spline support needs a probe first.
  - **Probe result (31 Oct 2026, UE 5.8 headless, [docs/spikes/ue-splines/](../spikes/ue-splines/)):** Python cannot build Landscape Splines through its own API: the component's control-point and segment arrays are hidden. A T3D level import can, the same trick `tir_import.py` uses for layer infos. It gives a `LandscapeSplineActor` with per-point widths, side falloffs, tangents and a spline mesh, which survives save and reload. A re-push can replace it by tag without duplicates. Unreal cannot deform or paint along those splines on a Tír landscape: there is no splines edit layer, Python cannot create, reorder or clear edit layers, and `Landscape.editor_apply_spline` writes beneath Tír's full-coverage patch, where it is hidden and cannot be undone. Recommendation: send paths as spline data plus optional meshes via Python, with raise and lower off, since Tír's heightfield already carves them. Unreal-side deformation needs the deferred C++ plugin. Evidence: `evidence/` (probe, reload and API JSON, log lines, a render of the cut under the patch); scripts: `run.sh`.
- Docs: an "Advanced mode" chapter in docs/guide, and teacher notes.
- Two Advanced lessons, built with the existing lesson system: "Mask a group" and "Draw a range".

**As built (slice 6A: palette, Outliner rows, docs and lessons; the Unreal splines probe is not in it):**
- Palette (`tir-ui/src/palette.rs`): Select V, Paint B, Erase E, Smooth S, Path P, and `[` / `]` for the brush radius (×1.25 per press, whole metres, 1 to 2000 m). The keys need no modifier held and no text box with the keyboard, and only exist in Advanced mode outside Replay; the app's other keys are all ⌘ combinations, Delete, Backspace, Esc, Enter and Tab. The tools still belong to the selected node; Select puts its tool away (`Core::tool_put_away`) until another tool or node is chosen. A tool with nothing to work on selects the Paint Mask or Path used last, else the first, else offers to add one (one undo step). The radius keys change the brush kept with the view settings: unsaved, never an undo step, and nothing at either end of the range.
- `tool_ui::on_panel` now covers two panels (the tool's panel at the left, the palette at the right), so a press on either never reaches the terrain.
- Outliner (`masks_ui.rs`): `Row::Path` under each Path (name and point count) and `Row::Layer` under each Paint Mask (layer name, colour, stroke count). Clicking selects the node and, for a path, makes it the editor's active path (`PathState::choose`). The rows have no toggles of their own: they say when their node is hidden or locked, and still select.
- Lessons: `Lesson::advanced` (written only when set) shows a lesson in Advanced mode as well as Learning. The two lesson projects are `lessons/advanced/mask-a-group.tir` and `draw-a-range.tir`, outside the compiled-in Scenes; `crates/tir-cli/tests/lessons.rs` runs `tir lesson-check --require` on both and checks every step changes the terrain when done in order, with the predict step last.
- Docs: `docs/guide/advanced-mode.md` and the teacher's guide's Advanced mode section.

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

## Phase 2–3 design: groups and masks (30 Oct 2026, revised after review)

An independent review of the first draft found that hiding the mask inside the engine would not work:
- At least six parts of the app read the graph themselves rather than through the engine: the memory check, paint layers, the water check, the viewport's choice of node, snapshot water, and the lint.
- Hidden mask links could create loops that the wiring check cannot see.
- A masked Rivers would break the water rules.
- The draft's "CPU = GPU" acceptance was not achievable as written.

The revised design uses only real, visible nodes.

### Groups are membership, not containers
- `Graph` gains `groups: BTreeMap<GroupId, Group>`. It is serialised through `GraphDoc` in tir-project as a `[[group]]` array, and is not written when empty. Every existing `graph.toml` stays byte-identical.
- Each `Group` has:
  - `id`, `name` and `colour`;
  - `members: BTreeSet<NodeId>`;
  - `parent: Option<GroupId>`;
  - `collapsed` and `pos`;
  - `entry: Option<PinRef>`, the internal input pin that "the land underneath" feeds;
  - `exit: Option<PinRef>`, the output pin that is the group's result;
  - `hidden` and `locked`, the Outliner's toggles (30 Oct evening decision; serde defaults, not written when off).
- Exposed parameters are not a separate list. The existing promoted sliders (`Project.promoted`) are shown on a collapsed group when their node is a member, so one mechanism owns this.
- Nodes stay in the flat graph, and wires stay node to node. The canvas derives the group's pins from the wires that cross its boundary, with `entry` and `exit` marked.
- Nothing about cooking changes, so grouped and ungrouped output is identical by construction. The one exception is a hidden group: its nodes cook as if bypassed (`Graph::is_bypassed`, used by the engine, its cache key, the lint and the water checks).
- **Set result** on a nested group also moves the result of each group it sits in whose result was the same pin (`tir_core::groups::set_group_exit`), so the outer groups' exits follow. One undo step.
- **Modes (30 Oct evening decision):** every mode, Learning included, can open groups, collapse and expand them and edit the nodes inside, as Standard does. Learning no longer shows every group collapsed. Changing the groups themselves (make, ungroup, rename, recolour, members, entry, masks) stays Advanced.
- **Double-clicking a group's name opens it**, in every mode. Rename is in the group's right-click menu (Advanced).
- Rules:
  - A node belongs to at most one group at each level.
  - Members share the group's parent.
  - Deleting a group ungroups it.
- `Graph::remove_node` drops the node from its group and clears `entry`/`exit` if they referred to it. `RemoveNode` records the node's group, entry and exit so that undo restores them, the way `was_output` already does. The assistant's edit path goes through the same code.

### Masks are a real Layer With Mask node
- "Mask this group" is one undoable `Action::Group`:
  1. Add a Layer With Mask node as a member, placed at the group's exit.
  2. Wire the land underneath (whatever feeds `entry`) to its A input, and the old exit pin to its B input.
  3. Move the exit's outgoing wires onto the new node, which becomes the new exit.
  4. Wire the group's mask pin on the canvas (the derived boundary pin of that node's mask input) to the chosen source.
- **Per-node mask (Advanced):** the same insert, after a single node.
- Layer With Mask gains:
  - `strength` (ratio, default 1);
  - `soften_m` (edge softness in metres, default 0), applied to the mask in world units.
  
  At the defaults, existing scenes keep byte-identical output. The node keeps its schema, unit test and help entry.
- **Invert with no mask wired is ignored (30 Oct evening decision):** an empty mask pin means unmasked, so the whole group applies even with Invert on. Before, an empty pin read as white, which Invert turned black, so the group did nothing. Layer With Mask has no GPU kernel, so the CPU path is the only one. A saved graph with an inverted, unwired Layer With Mask now cooks differently (B everywhere instead of A).
- Because the node is real, everything that walks the graph sees it, with no special cases:
  - the engine, the cache and the GPU;
  - the cycle check in `connect`;
  - the lint, the water check, memory, paint layers and the viewport;
  - the assistant and Replay.
  
  Students can open the group and see how the mask works.
- **Water:** masking a group whose exit is at or after Rivers or Sea adds a node after Rivers, which the lint already flags. The UI refuses to offer "Mask this group" there, and explains: "Mask the land before the water: put Rivers after this group."
- **"Mask group A out of group B":** wire the same mask into B with Invert, or use the new **Change Mask** node.
  - Change Mask outputs 1 where a group's exit differs from its entry by more than a threshold in metres (soft edge in metres). It answers "where did group A change the land?"
  - It gives A's real footprint. Wiring A's height into a mask would only normalise heights, which is not a footprint.
- **Generator groups** (no entry) cannot be masked until an entry is set. The tooltip says so, because a mask against nothing is meaningless.

### Insert Scene as group
- Copy the Scene's nodes into this graph with ids remapped above `next_id`, and leave out its sink nodes: Surface Colour, Splat Mixer, Export and Send to Unreal. The current project keeps its own colour and outputs.
- Set `exit` to the Scene's result pin. Leave `entry` unset; the student sets it by choosing a member's input pin. The wire already in that pin is replaced, which is one undoable step.
- Place the group at the cursor, collapsed.

### Undo and log
- New actions:
  - `CreateGroup { group }`;
  - `DeleteGroup { group }`;
  - `SetGroup { old, new }`.
- `SetGroup` changes that only touch `collapsed`, `pos` or `locked` are cosmetic: they are not replayed and do not trigger a cook. Hiding or showing a group recooks. Repeated SetGroup edits to the same group coalesce like SetParam, only when they change the same fields. Show/hide and lock toggles never merge, except a toggle straight back: a merged step that ends where it began (hide then show, a slider dragged back) is dropped from undo and the log, and the project is no longer unsaved because of it.
- `SetLocked { node, old, new }` locks a node; it is cosmetic.

### Outliner show, solo and lock (30 Oct evening decision)
- The Outliner lists every group and, under it, its nodes; nodes in no group come last. Each row has Show, Solo and Lock toggles.
- **Show:** a hidden group's nodes cook as if bypassed, without changing their own Bypass, so showing it again restores them as they were. A node's Show toggle is its Bypass. Undoable.
- **Solo:** the viewport shows only the group's result node (or the node), through the existing solo mechanism. View state, not saved, not in the undo history.
- **Lock:** `Core::apply` refuses any edit to a locked node, or a node in a locked group (parameters, wires into it, moving, removing, its note, its group membership), and a locked group's name, colour, place, members, entry and result, with a status message. Removing an unlocked node that feeds a locked one is refused too, since it cuts that wire. Outside Advanced the message says to switch to Advanced, where the Outliner is. The canvas puts back anything dragged; sliders on locked nodes are greyed out; an assistant plan that touches anything locked is not applied at all, in the app or by `tir ai --apply` (`tir_core::plan_edits_locked`); New seeds for everything skips locked nodes and says how many. The assistant's graph prompt marks hidden and locked nodes and groups. Show, solo, collapse, Bypass and unlocking always work. Undoable; saved in `graph.toml`.
- The Outliner's toggles are labelled in words, which read more plainly than symbols. A test checks that every character in tir-ui's strings draws in egui's default fonts (by rendering it, since `Fonts::has_glyph` wrongly reports characters in the emoji font as missing); arrows, ticks and similar marks that do not draw were replaced.
- The Outliner's existing "Bypass" switch on a group (bypass every node in it) stays beside Show.
- A cancelled step winds the unsaved state back only to where that step began, and never past a change made outside the history in between (such as Save light and camera).
- Groups appear in the assistant's graph prompt and edit vocabulary.

### Acceptance (CPU and GPU compared within the existing parity tolerances, never bytes across backends)
- Grouped graph = ungrouped twin, byte for byte, per backend.
- At default strength and softness, a masked group equals the hand-wired Layer With Mask, byte for byte.
- Every Scene groups and ungroups cleanly. The water invariants hold with groups.
- Deleting a member, undoing and redoing all round-trip group membership.
- Insert River Gorge into a blank project, set its entry on a Mountain, and the result cooks. The project's colour node is unchanged.

### Slices
| Slice | Scope | Depends on |
|---|---|---|
| 2A core | `Group` types and GraphDoc serialisation; remove_node and undo cleanup; the three actions with coalescing; Insert Scene as group (core); Layer With Mask `strength`/`soften_m`; the Change Mask node; "Mask this group" as a core action builder; groups in the assistant prompt; tests above | – |
| 2B canvas | frames, collapse, enter and breadcrumb, ⌘G and ⇧⌘G, drag membership, derived pins with entry/exit, promoted sliders on collapsed groups, Insert Scene as group in the UI | 2A |
| 3 masks UI | "Mask this group" and per-node mask commands, mask pin, Strength and softness on the group, Mask overlay for the selected group, Outliner, the refusal after Rivers | 2A; after 2B |
