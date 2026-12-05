# Tír 0.5.0 beta release notes

Tír is an open-source, node-based terrain generator. You shape a landscape with sliders, or open the graph of nodes behind it to see and change how it is made. The result can be sent to an Unreal Engine 5.8 Landscape. Everything runs on your computer: no accounts, no telemetry, no internet needed.

This is the first public release, a **beta**. It is meant for students and teachers, and for professionals who want to try it on real work. Expect rough edges: the known limits are listed at the end. Please report problems on the project's GitHub page (Issues).

## What is in 0.5.0

**Start from something finished**
- **28 Scenes**: finished landscapes to explore and change, such as mountains, volcanic islands, craters, deserts, coasts and rivers. See the [Scene gallery](guide/scenes.md).
- **11 Recipes**: landscapes built step by step, each with three lessons. One of them, Start from Shapes, begins with a flat plain and one shape.
- A start picker with pictures, search, and **My Presets** for projects you keep as your own starting points.

**Three modes**
- **Learning** (the default): the Simple view with sliders, a short list of starred nodes, lessons, and Replay, which shows how a graph was built node by node.
- **Standard**: the full node graph.
- **Advanced**: Standard plus groups, masks on groups, the Outliner and the hand tools below. See [Advanced mode](guide/advanced-mode.md).

**Lessons**
- Every Recipe has a Predict, a Modify and a Wire-it-up lesson. Every Scene has one short lesson on its landform. Teachers can write their own as text files. See the [Teacher's guide](guide/teachers-guide.md).

**Looking at the land**
- A 3D view with sun, water, mist and trees, and a 2D top view.
- **Play mode** (F5, or right-click the view): walk the terrain at human size, at 1.8 m tall.

**Shaping by hand (Advanced mode)**
- **Groups and masks**: keep a big graph readable, and change the land only where a mask is white.
- **Paint Mask**: paint a mask on the terrain in metres, not pixels.
- **Paths**: draw lines for ranges, rivers and roads. They are also sent to Unreal as splines.
- **Shapes**: start from a sphere, cone, box, cylinder, wedge or ring placed on the ground.
- **Sculpt**: Raise, Lower, Smooth, Flatten and Push brush strokes, kept in metres.
- **Bake to image**: freeze the graph above a node into a 16-bit picture, then sculpt on top of it.

**Real units**
- Every setting is in metres, degrees or years. North is the top of the map, and directions are compass bearings.
- A real place can be loaded from a height file (`dem_in`).

**Materials and export**
- Grass, Rock and Snow materials with colour, normal, roughness and height maps. With none of your own, Tír uses its default set.
- **File ▸ Build / Export…** writes a height image (`png16`, `r16` or `exr`), the Unreal scale and a cheat-sheet.
- The `tir` command-line tool builds and checks projects without the app.

**Send to Unreal 5.8**
- Terrain goes onto its own edit layer, at 1 m = 1 m, with paint layers for grass, rock, snow and more. You can pull a landscape back into Tír.
- With the **TirBridge plugin**: your own materials and your own trees and rocks (a set-up asset, a **Tír** tab in Unreal, a folder search, instanced foliage). Without it, the Python line still sends the terrain, paint layers and materials. See [Send to Unreal](guide/getting-started.md#11-send-to-unreal).

**The assistant**
- Describe a change in plain words and the assistant proposes it. Nothing changes until you press **Apply**, and undo works.
- It runs on your own computer through Ollama by default. A school can instead point it at its own server. The Claude API is opt-in and needs your own key. Tír never switches from one to another by itself.
- No telemetry, no accounts, and Tír works fully offline without the assistant.

## System needs

- **Windows 10 or 11, 64-bit (x64)**, with a graphics card that supports DirectX 12 or Vulkan. Installer `.msi` or portable `.zip`.
- **Apple Silicon Mac**, as a signed and notarised `.dmg`.
- **Unreal Engine 5.8** for Send to Unreal. Not needed for anything else.
- Memory: a full-size build of 4033 or 8129 points uses a lot. Use a smaller size on computers with 16 GB.
- Optional: the Ollama app and a model for the local assistant.

How to install: [README](../README.md#install).

## Known limits

- **Unsigned installer.** Windows SmartScreen may warn about the installer. Choose More info, then Run anyway, unless your college signs it.
- **Unreal plugin.** Built and tested on Windows and on Apple Silicon Macs (in the `.dmg`, next to Tír). The window and the set-up editing, animated trees (Megaplants) and the Fix for project settings have been tested by script, not yet by a person.
- **Trees and rocks in Unreal.** Only Scenes with a Foliage Scatter node send them. The desert, crater, ice and tundra Scenes (eight in all) and most Recipes have none (Start from Shapes has one). The Python line sends no trees or rocks.
- **3D view.** The 3D mesh stops at 2048 cells, so very large builds look the same as 2048 in the view.
- **Surfaces in some Scenes.** Cliff walls in a few Scenes (Dolomite Towers, Hoodoo Badlands, Wadi Canyon, Meteor Crater) still look rough or streaky when you zoom in close.
- **Rivers.** Where a side stream joins a river, the river surface can shift by about a metre over the last few cells of the stream. A river you redraw across a cut-off bend can pond there, like an oxbow lake.
- **Hoodoo caps** cannot overhang. A Rivers build at 4096 can take four minutes.
- **Sculpt and Bake.** Bake is refused for a node inside a group. A baked picture stays in the project's `assets` folder after an undo. Sculpt runs on the CPU, not the GPU, and has not yet been tried by a person in the window.
- **Shapes.** Moving a Raise, Lower or Flatten shape with the East and North sliders does not make its foot follow the ground, as dragging does. The height handle can sit under the toolbar on a small map.
- **Channel nodes** (Delta, Braided River, Meanders, Tidal Creeks) plan on a 1024-cell grid, so a small preview of them is slow (a few seconds). On a map wider than about 40 km, narrow channels are drawn wider.
- **Layout.** Panel widths are not kept after a restart. If the graphics device is lost, restart Tír.
- **Pull** from Unreal takes the first Landscape in the level, and a rotated landscape is not handled yet.
