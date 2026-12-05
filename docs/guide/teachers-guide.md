# Teacher's guide

Tír is a terrain generator that shows its working. Every landscape is a short graph of nodes, and students can open it and take it apart. This guide helps you plan lessons, set up a lab and check work.

Related guides: [Getting started](getting-started.md) (for students) · [Scene gallery](scenes.md)

## What Tír teaches

Two things at once:

1. **How land forms.** Each node stands for a process: rivers cutting, rock crumbling, wind piling sand, water filling a hollow.
2. **How node graphs work.** Students move from sliders, to reading a graph, to rewiring one, to building their own.

All parameters are in world units: metres, degrees and years. A student sets erosion *age* to 150 000 years, not "100 iterations". That keeps the geography in view.

### Concepts by Recipe and Scene

| Concept | Node(s) | Where to see it |
|---|---|---|
| Noise gives a shape, erosion makes it real | `fractal_noise`, `ridged_noise`, `erosion` | Rolling Hills, Alpine Range, Highland Moor |
| Rivers obey gravity: they follow the ground downhill and grow as more land drains into them | `erosion`, `rivers` | River Valley, Alpine Massif, Rolling Farmland |
| A river where you draw it, and only where water can run | `path` mask into the `rivers` Guide | Drawn River |
| Time matters: young land is rough, old land is worn down | `erosion` age | Meteor Crater (200 000 years) against Appalachian Folds (1 200 000 years) |
| Hard and soft rock erode differently | `strata`, `plateau` | Desert Mesas, Monument Buttes, Table Mountain, Dolomite Towers |
| Canyons: a river cutting down through layered rock | `rivers`, `strata` | Canyonlands, Wadi Canyon, River Gorge |
| Closed basins and lakes: water fills a hollow, then spills over the lowest point | `fill_sinks`, `rivers` lake depth, `sea` | Mountain Lakes, Scottish Glen, Tundra Lakes |
| Deposition: rivers drop sediment where they slow down | `erosion` deposition | River Delta, Estuary Marsh |
| Sea level and shorelines | `sea`, `surface_colour` sea level | Archipelago, Atoll Lagoon, Chalk Sea Cliffs, Fjord Coast |
| Glacial shapes: wide flat floors and steep walls | `rivers` with a wide valley floor | Glacial Trough, Scottish Glen, Fjord Coast |
| Ice caps: a smooth ice dome, nunataks and outlet glaciers | `ice_cap` | Icecap Nunataks |
| Dunes and wind | `dunes` (transverse, barchan, linear, star) | No Scene; add a Dunes node to a new project |
| Volcanoes and impacts | `mountain`, `dome`, `crater`, `crater_field` | Volcanic Island, Caldera, Shield Volcano Coast, Crater Field, Meteor Crater |
| Folding and tilt | `ridge_line`, `slope_ramp` | Appalachian Folds, Salt Flat and Ranges |
| Erosion turns any shape into a landform | `shapes` (sphere, cone, box, cylinder, wedge, ring) into `erosion` | Start from Shapes |
| Limestone and karst | `cells`, `plateau` with a steep apron | Karst Towers |
| Human landscapes | `terrace`, `surface_colour` variation | Terraced Hills, Rolling Farmland |
| Real places | `dem_in` | See [DEM import](getting-started.md#9-use-a-real-place-dem-import) |

Be honest with students about the limits:

- **Glaciers are not simulated.** The glacial Scenes copy the *shape* of a glaciated valley with a wide river valley floor. They do not model ice.
- **Erosion is a model.** It is a stream-power river model with soil creep and scree. It is good for the look of the land and for talking about process. It is not a research tool.
- **Dunes are shaped forms**, not a simulation of wind and sand.

## A suggested plan: six sessions

About 60 to 90 minutes each. Cut it to four by merging sessions 2 and 3, and 5 and 6.

### Session 1: Sliders and the viewport

- Install Tír. Open **Rolling Hills**.
- Use the Simple view sliders. Orbit, zoom, and switch between Colour, Shade and Slope.
- Press **How is this made?** and look at the graph. Name the nodes together.
- Finish with the first lesson (Predict). See [Lessons](#lessons).

**Goal:** a student can say what noise, warp and erosion do in plain words.

### Session 2: Erosion and rivers

- Open **River Valley**, then **Alpine Range**.
- Bypass `erosion` and compare. Change its *age* and *River cutting*.
- Discuss why rivers join up and never run uphill.
- Do the Modify lesson.

**Goal:** explain why erosion is what turns noise into land.

### Session 3: Rock, time and climate

- Open **Desert Mesas**, **Canyonlands** and **Badlands**.
- Vary `strata` thickness and contrast. Compare hard caprock to soft striped rock.
- Compare young and old land with erosion age.
- Do the Wire-it-up lesson.

**Goal:** link rock type and time to landform.

### Session 4: Water and coast

- Open **Archipelago**, then **Fjord Coast**.
- Move the sea level. Watch islands appear and vanish.
- Move the sun low (View ▸ Sun height). Low light shows the shape of the coast.

**Goal:** explain how sea level changes a landscape.

### Session 5: Take a Scene apart

- Each pair picks one **Scene** from the [gallery](scenes.md) and does its lesson first: it explains how that landform forms.
- They open the graph, use solo on each node, and write a one-sentence job for every node.
- They change one thing and predict the result before they look.

**Goal:** read an unfamiliar graph.

### Session 6: Build your own and send it to Unreal

- Each student builds a landscape of their own, starting from **Start empty** or from a Recipe.
- Build it, then push it into Unreal with the [bridge](getting-started.md#11-send-to-unreal).
- Pull it back, add detail, and compare.

**Goal:** a finished terrain in Unreal that the student can explain.

## Lessons

Every Recipe has three lessons. Every Scene has one short lesson on the landform it shows: a Predict question, then one or two Modify tasks (see [Scene lessons](#scene-lessons)).

- **Predict.** The student answers a question such as "What will happen if you bypass Warp?" and presses **Commit and see what happens**. Tír applies the change. **Undo the change** puts it back.
- **Modify.** A task such as "Make the hills about twice as tall". The student changes the graph or a slider until the check passes. A hint ladder shows hints one at a time. **Show me the node** points to the right node.
- **Wire it up.** Tír removes all the wires. The student reconnects them. Tír compares the result with the original and shows a match percentage. Any wiring that gives the same result counts. **Give up: restore the wires** is always there.

Lessons never block the canvas. A student can hide them with **I know this ✕** and bring them back with **Show lessons**. Lessons appear only in Learning mode, except the [Advanced lessons](#advanced-mode), which appear in Advanced mode too.

### Writing or checking lessons

A lesson is a TOML file in the project's `lessons` folder, for example `01-predict.toml`. Each file has a `title` and a list of `[[steps]]`. A step is `predict`, `modify` or `wire`. Add `advanced = true` under the title for a lesson that needs Advanced mode's tools, so it shows in Advanced mode as well.

Put predict steps after the modify steps. A prediction's change stays made, so a later task can end up changing nothing (a Stretch slider after its Direction wire was taken away, say); `tir lesson-check` fails a lesson where that happens.

To check that lessons still match the graph:

```
tir lesson-check my.tir
```

It prints `ok` or an error for each lesson file. A project with no lessons prints "This project has no lessons yet." and exits normally; add `--require` to make that an error. Run it after you edit a graph, because a lesson points at nodes by number.

Lessons travel with the project. To get a project with lessons to study or copy, start from a Recipe or a Scene:

```
tir new my.tir --recipe rolling-hills
tir new my.tir --scene caldera
```

A Scene's sliders and lesson are written in its spec, `scenes/specs/<name>.json` (`promoted` and `lesson`), and `scripts/mkscene.py` turns them into `promoted.toml` and `lessons/01-lesson.toml`.

### Scene lessons

Each Scene's lesson, and the sliders it opens with in the Simple view.

| Scene | Lesson | Sliders |
|---|---|---|
| Alpine Massif | How a range drains | Ridge height, Dome height, Erosion age, Snow line |
| Appalachian Folds | Ridges and valleys | Middle ridge height, Ridge bending, Erosion age, River width |
| Atoll Lagoon | A volcano that sank | Atoll size, Reef height, Sea floor, Reef wiggle |
| Caldera | When a volcano collapses | Volcano height, Caldera depth, Caldera radius, Resurgent dome, Erosion age |
| Chalk Sea Cliffs | The sea cuts back the land | Cliff height, Platform slope, Downland roll, Erosion age |
| Crater Field | A surface with no weather | Crater spacing, Largest crater, Surface age, Big crater radius, Big crater depth |
| Dolomite Towers | Hard rock walls | Wall top height, Rock layer thickness, Scree slope, Erosion age, Snow line |
| Drawn River | Water still runs downhill | Hill height, River wander, Guide width, Plain tilt |
| Estuary Marsh | A drowned valley | Hill height, Land slope, Erosion age, River width |
| Glacial Trough | U-shaped valleys | Peak height, Trough width, Snow line, Erosion age |
| Guided Range | Telling the land which way to run | Peak height, Direction reach, Erosion age, Snow line |
| Hoodoo Badlands | Soft rock and storms | Relief, Layer thickness, Erosion age, Steepest slope |
| Icecap Nunataks | Peaks above the ice | Peak height, Ice edge height, Ice thickness, Outlet glaciers |
| Karst Towers | Rock that dissolves | Tower height, Tower spacing, Foot slope, Erosion age |
| Meteor Crater | An impact in the desert | Crater radius, Crater depth, Rim height, Erosion age |
| Monument Buttes | Mesa, butte, spire | Butte height, Rock layer thickness, Scree slope, Erosion age |
| Mountain Lakes | Hollows left by ice | Peak height, Snow line, Erosion age, Ridge bending |
| Rainforest Hills | Heavy rain | Hill height, Erosion age, River width, River depth |
| River Delta | Where a river meets the sea | Land slope, Bumps, Channel width, Erosion age |
| River Gorge | Meanders cut into rock | Gorge depth, Meander bend, Erosion age, River width |
| Rolling Farmland | Soft, rounded hills | Hill height, Hill size, Curviness, Erosion age |
| Salt Flat and Ranges | A basin with no way out | First range height, Second range height, Ruggedness, Erosion age |
| Scottish Glen | Ice, then rain | Hill height, Glen floor width, Loch depth, Erosion age |
| Shield Volcano Coast | Runny lava, heavy rain | Volcano height, Volcano radius, Island base, Erosion age |
| Table Mountain | A hard, flat cap | Plateau height, Scree slope, Rock layer thickness, Erosion age |
| Terraced Hills | Steps made by people | Step height, Hill height, Flattest terraced slope, Erosion age |
| Tundra Lakes | Water with nowhere to go | Relief, Hollow size, Erosion age |
| Wadi Canyon | Flash floods in the desert | Wadi width, Rock layer thickness, Erosion age, Plateau tilt |

## Advanced mode

Advanced mode is for students who can already read a graph (after Session 5). It adds groups, masks, the Outliner, Paint Mask, Paths and the viewport's tool palette. The student chapter is [Advanced mode](advanced-mode.md).

### What to teach, in order

1. **Presets.** "Make my copy" copies a Recipe or Scene, so students can experiment without fear. **Save as My Preset** lets a student keep a good start and reuse it, or add it to another project as a group (right-click the canvas, **Scenes…**).
2. **Groups.** A group names a job ("the erosion"). Ask students to group a Scene's graph into three or four jobs and name them; the terrain does not change, which is a good check that grouping is only organising.
3. **Masks.** "Where does this happen?" is the question a mask answers. Start with Height Select (snow, a tree line, a shoreline), then Slope Select (cliffs), then a painted mask. Point out that a mask is a real Layer With Mask node they can open and read.
4. **The Outliner.** Show is "what does the land look like without this group?"; Solo is "what does this group make on its own?"; Lock protects a finished part. Students who compare Show on and off can explain what each group contributes.
5. **Paint Mask and Paths.** Hand-drawn input is where students meet the difference between pixels and the world: a brush radius and a path width are metres on the ground, so a mask painted at the preview size is still sharp in a large build.
6. **Direction.** A drawn line can tell noise which way to run. Compare a steered range (Stretch 4 or more) with Stretch 1 and ask why real ranges have ridges and valleys along their length (folding and faulting).

### The tool palette

The palette sits at the right of the viewport in Advanced mode: Select (V), Paint (B), Erase (E), Smooth (S) and Path (P), with [ and ] for the brush size. The keys work only when no text box has the keyboard. If a student picks a tool with nothing to work on, Tír selects the last Paint Mask or Path they used, or offers to add one, and says so in the status bar. Brush size is saved with the project but is not an undo step; strokes and path points are undo steps.

### Advanced lessons

Two lesson projects practise these tools. They are built into the app, under **Advanced lessons** at the end of the picker (**File ▸ Browse scenes…**) in Advanced and Learning mode (Standard mode shows no lessons, so it does not list them); each opens as a copy in Documents/Tir/Lessons. Their source is `lessons/advanced/`. Their lessons show in Advanced mode (in Learning mode they show with a note to switch).

| Project | Lesson | Steps |
|---|---|---|
| `mask-a-group.tir` | Mask a group | Find the group's mask in the Outliner; move where it applies (Height Select From); soften its edge; invert it; predict what bypassing the erosion inside the group does |
| `draw-a-range.tir` | Draw a range | Bend the drawn line with the Path tool and roughen the crest; comb the peaks along the line (Stretch); predict what the Plateau profile does |

Check them after any change with `tir lesson-check lessons/advanced/mask-a-group.tir --require`.

### Things students get stuck on

- **"Painting does nothing."** The brush paints the selected Paint Mask, and the mask does nothing until it is wired into a Mask pin. The palette's offer adds the node but does not wire it.
- **"I can't change it."** The node or its group is locked in the Outliner. Locked things can still be selected, shown, hidden and soloed.
- **"The view will not turn."** A tool is active, so the left button paints or draws. Press V (Select), or hold Alt and drag.
- **"My mask shows a hard line."** Raise the group's Edge softness, in metres.

## Classroom setup

- **Offline.** Tír needs no internet, no account and sends no usage data. It works in a locked-down lab.
- **Hardware.** Windows 10 or 11 PCs (64-bit, a DirectX 12 or Vulkan graphics card) or Apple Silicon Macs. Teach on the machines students will use. A 1024² preview is smooth on a recent gaming PC or MacBook Pro. If a machine is slow, set **View ▸ Preview resolution** to 512².
- **Install on Windows.** Put `Tir-<version>-x64.msi` on a shared drive or USB stick. Each student double-clicks it: it installs for that user only (in `%LOCALAPPDATA%\Programs\Tir`), needs no administrator rights and adds a Start-menu shortcut. Where installers are blocked, use the portable `Tir-<version>-x64.zip` instead. Unless your college signs the installer, SmartScreen asks once (**More info ▸ Run anyway**); signing it with the college's certificate removes that step (see `docs/build/WINDOWS.md`).
- **Install on a Mac.** Put the DMG on a shared drive or USB stick. Each student copies Tír to Applications. On first launch each user clicks **Allow** for Documents access.
- **Files.** Everything lives in `Documents/Tir` (on Windows, the Documents folder OneDrive may redirect): `Recipes`, `Scenes`, `Bridge` and `settings.toml`. If your lab wipes or redirects home folders, tell students to save projects somewhere they keep.
- **Settings.** `Documents/Tir/settings.toml` is a plain text file. It holds the mode (`mode = "learning"` or `"standard"`), the preview size (`preview_res`), whether the picker shows at start (`show_scene_picker`), recent projects and the assistant (`[assistant]`). To give a class the same start, copy a prepared `settings.toml` into each account before first launch.
- **Assistant.** Off by default until a student opens it. It runs on the college's Spark server when that is set up (`SPARK_BASE_URL` and `SPARK_API_KEY` in the environment or a `.env` file next to the app or in the Tír folder; see the README), or on a local Ollama model. The Claude option needs the student's own key, which is kept in the macOS Keychain or a Windows-protected file, never in `settings.toml`. For a shared lab, use Spark or the local model and do not enter keys.
- **Handing out and collecting work.** A project is a folder ending in `.tir` with text files in it. Zip it, share it by a learning platform, or keep it in Git. The file `history.jsonl` in the folder records how the student built the graph.

### Unreal requirements

- **Unreal Engine 5.8** on the same computer. Tír was tested with 5.8.4 from the Epic launcher.
- A level with a **Landscape** in it.
- The engine plugins **Python Editor Script Plugin**, **Editor Scripting Utilities** and **Landscape Patch** on. The test project had them enabled. If something fails in Unreal, check these in Edit ▸ Plugins and restart the editor.
- **Two ways to connect.** Choose one for the class.
  - *The TirBridge plugin (recommended).* Copy the `TirBridge` folder from the Tír download into each student project's `Plugins` folder, once per project. Unreal then picks up every push with no console line, and adds a **Tír** tab (Window ▸ Tír). The plugin is built and tested on Windows and on Apple Silicon Macs. It switches on the engine plugins above itself.
  - *The Python line only.* Students choose Window ▸ Output Log, switch the box at the bottom from Cmd to Python, and run one line, once per Unreal session. The **Send to Unreal** window shows it with a Copy button. This sends the terrain, paint layers and materials, but no trees or rocks, and has no Tír tab.
- **Trees, rocks and the students' own materials (plugin only).** The first push makes `/Game/Tir/TirSetup` in the project. It holds slots for the Grass, Rock and Snow materials and weighted mesh lists for the tree and rock layers. **Search folders** fills empty slots with guesses from `/Game/Fab`, and a guess is not used until the student unticks **Guess**. After a push, a small window lists layers that still need a choice. Students with no assets of their own can press **Use these** and Tír's own textures are used. Animated (skinned) trees need Nanite foliage, DirectX 12 and Shader Model 6; **Check settings** in the Tír tab shows them and **Fix** writes them into the project's `DefaultEngine.ini` (restart Unreal after). See [the plugin notes](../ue/plugin.md).
- A push with no Foliage Scatter node sends the ground only. Most wooded Scenes have one; the desert, crater, ice and tundra Scenes and most Recipes (all but Start from Shapes) do not, so they send no trees or rocks.
- Terrain is imported at "1 m = 1 m". A student's landscape needs a Z range that fits the terrain, or Unreal clips it. Tick **Fit the landscape to the terrain** on the first push to fix scale and position. It changes the landscape, so tell students first.
- Tír writes to its own edit layer (called `Tir` unless changed). A student's sculpting on other layers stays.
- Paint layers are sent as weightmaps (Grass, Soil, Scree, Rock, Riverbed, Snow, Sand, plus Flow and Deposit when the graph has them). They land on Tír's edit layer, so nothing is overwritten. With no landscape material, Tír assigns a ready-made one. The **Send material layers** box is on by default; `--no-layers` turns it off on the command line. Layer names are fixed, so a desert's lowland layer is still called "Grass".
- The Tír layer survives saving and reopening the level. Its textures are saved under `/Game/Tir/Patches/<layer>/`.

## Assessment ideas

- **Explain the graph.** Give a Scene. The student writes one sentence per node saying what it does to the land. Mark accuracy, not length.
- **Predict, then check.** Before changing a parameter, the student writes what they expect. They test it and write what happened. Mark the reasoning.
- **Break and fix.** Hand out a graph with a deliberate fault, such as a river carved before the last noise node, so water runs uphill. The student finds and fixes it. (A warning shows in the status bar when water no longer fits the ground.)
- **Match the brief.** "Make a dry canyon with a flat sandy floor." Compare with Canyonlands or Wadi Canyon.
- **Replay as evidence.** Use **Replay how it was built** on a student's project to see the order they worked in.
- **Landform report.** The student picks a real place, finds a DEM, loads it with `dem_in`, and compares it with a Scene that looks similar.
- **Unreal hand-in.** A screenshot of the terrain in Unreal plus the `.tir` folder, with a short note on the three most important nodes.

Rubric idea, four marks each: correct use of world units, use of erosion that fits the geology, a clear and tidy graph, and an explanation in the student's own words.

## Troubleshooting

### Documents permission

**Symptom:** Tír cannot save, or recipes and scenes do not appear.
**Fix:** Open System Settings ▸ Privacy & Security ▸ Files and Folders (or Documents Folder). Turn on Documents for Tír, then restart Tír. If macOS never asked, remove Tír from that list and open it again.

### The preview is slow or blank

- Lower **View ▸ Preview resolution** to 512² or 256².
- Tír uses the Mac's graphics chip (through Metal). If no suitable chip is found, it uses the CPU and is slower. Close other heavy apps.
- A full-size build of 4033² or 8129² uses a lot of memory. Use a smaller size on 16 GB Macs. On the command line, `--cpu` forces the reference code and gives the same shape.

### Erosion or builds look different at different sizes

The preview and the build are different resolutions. Fine features can disappear in the preview and come back in a build. Check the final size before judging.

### "No answer from Unreal yet"

Unreal is not watching yet. If the project has the TirBridge plugin, check that it is on (Edit ▸ Plugins), that **Window ▸ Tír** does not say the Python bridge is handling pushes, and that its **Bridge folder** matches the one in Tír's window. Without the plugin, the Python line has not run: start the watcher (see [Send to Unreal](getting-started.md#11-send-to-unreal)), then press **Send now** again, and check that the folder in the line is the **Bridge folder** shown in the window. If a student changes the Edit layer name, copy the line again.

### Unreal says the push FAILED

Read the message in the Send to Unreal window. Common causes:

- **No Landscape in the level.** Create one first.
- **The landscape's Z range is too small.** The warning says what to set, or tick **Fit the landscape to the terrain**.
- **The landscape is not square, or has fewer vertices than the push.** Choose a smaller **Landscape size** or make a matching landscape.
- **Python plugins off.** Enable them and restart Unreal.
- **Trees or rocks missing.** In the plugin's Tír tab, check that the slots hold meshes and that **Guess** is unticked, then press **Apply to level**. A guess is not used.
- **Paint layers do not show.** Check that the landscape material has a Landscape Layer Blend with the layer names Unreal's answer lists.

### A dialog about edit layers

Unreal can ask about creating a new edit layer. Tír turns that dialog off for its import and puts the setting back afterwards. If a dialog is still open, close it, then press **Send now** again.

### Pull gives the wrong landscape

Pull takes the **first Landscape** in the level, with all layers merged. If a level has several landscapes, hide or remove the extras. A rotated landscape is not handled yet.

### Nothing changes in Unreal after Send

Wait a second or two. Tír shows "waiting for the editor to pick up the latest push" until Unreal answers. Large sizes take longer. A 1009² push takes a few seconds.

### The assistant says "no model" or does not answer

Start the Ollama app and pull a model. To let the assistant check its own result, a vision model is needed. Without one it suggests `ollama pull qwen2.5vl:7b` (about 6 GB). Press **Refresh models** in the Assistant settings. The first answer can take minutes while a big model loads.

### Water floats or runs uphill

A node that changes the height sits after `rivers`. Move `rivers` to the end of the height chain, just before colour and output.

### Real data will not load

`dem_in` reads `.hgt`, one-band GeoTIFF and `.asc` only. The file must be inside the project folder and the path must be relative to it.
