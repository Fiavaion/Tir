# Getting started with Tír

Tír makes landscapes. You shape them with sliders or with a graph of nodes. You can then send them into Unreal Engine 5.8.

Everything runs on your computer, a Windows PC or an Apple Silicon Mac. There are no accounts and no internet is needed.

Related guides: [Scene gallery](scenes.md) · [Teacher's guide](teachers-guide.md)

## 1. Install

**On Windows** (10 or 11, 64-bit, with a graphics card that supports DirectX 12 or Vulkan):

1. Double-click the `Tir-<version>-x64.msi` file you were given. It installs in a few seconds, for your user only, with no administrator rights.
2. If Windows SmartScreen says "Windows protected your PC", choose **More info**, then **Run anyway**. Only do this for a file from your teacher or the project's own download page.
3. Open **Tír** from the Start menu.

No installer allowed? Unzip `Tir-<version>-x64.zip` anywhere and run `tir-app.exe`.

**On a Mac** (Apple Silicon):

1. Open the `Tir-<version>-arm64.dmg` file you were given.
2. Drag **Tír** onto the **Applications** shortcut in the window.
3. Open Tír from Applications. The app is signed and notarised, so macOS should open it without a warning.
4. The first time, macOS asks if Tír may access your **Documents** folder. Click **Allow**. If you click Don't Allow, Tír cannot save your work. See [Troubleshooting](teachers-guide.md#troubleshooting) to fix it.

Tír keeps its files in `Documents/Tir` on both systems.

## 2. The start picker

When Tír opens it shows **Choose a landscape to start from**. You see pictures in groups:

- **Recent**: the last few projects you opened or saved.
- **Recipes**: landscapes built step by step. They come with lessons.
- **Scenes**: finished landscapes to explore and change. They are grouped as Mountains, Volcanic and craters, Desert, Coast and water, and Temperate and tropical.

Click a card to open it. The buttons at the bottom are:

- **Continue with ...** keeps the project that is open now.
- **Start empty** makes a new project with no nodes.
- **Show at startup** turns this picker on or off. You can always bring it back with **File ▸ Browse scenes…**.

See every picture in the [Scene gallery](scenes.md).

### Recipes or Scenes?

| | Recipes | Scenes |
|---|---|---|
| What they are | Short graphs you can follow | Finished landscapes |
| Opens in | Simple view with sliders | The node graph |
| Lessons | Yes: predict, modify, wire it up | No |
| Best for | Learning what each node does | Seeing how a real look is made |

Start with a Recipe. Move to Scenes when you want to take one apart.

When you open a Recipe or Scene, Tír saves a copy in `Documents/Tir/Recipes` or `Documents/Tir/Scenes`. If you changed that copy before, Tír does not overwrite it. It keeps your version as `<name> (your edits N).tir`.

## 3. Learning mode and Standard mode

Tír has three modes. The switch at the right of the menu bar has three parts, **Learning**, **Standard** and **Advanced**, and the mode you are in is lit. Click another part to switch. You can also choose a mode under **Mode** in the **View** menu.

- **Learning mode** (the default) gives you the Simple view, the Learn menu, lessons, Replay and a short list of starred nodes.
- **Standard mode** goes straight to the node graph with every node. The teaching parts are hidden.
- **Advanced mode** is Standard plus groups, masks, the Outliner, painting and drawn paths. See [Advanced mode](advanced-mode.md).

Tír remembers your choice.

## 4. Sliders and "How is this made?"

A Recipe opens in the **Simple view**. The panel on the right has a few sliders, such as hill height or hill size. Drag one and the landscape changes. In the graph view, hovering a slider lights up the node it controls.

Press **How is this made?** to show the node graph behind the sliders. Press **Replay how it was built** to watch the graph appear node by node.

Use **View ▸ Graph view** or **Simple view** to switch back and forth.

## 5. The node graph

A node does one job. You join nodes with wires. Data flows from left to right.

- **Add a node:** right-click the canvas and type what you want, such as `rain`. The search knows other words for things. At first Tír shows only the starred (★) nodes. Untick **Beginner palette (★)** to see all of them.
- **Wire nodes:** drag from one pin to another. Pin colours tell you the kind of data. Height and mask pins do not mix, except that a height can feed a mask input.
- **Solo:** click a node's thumbnail to see just that node in the viewport. Click again to go back to the output.
- **Edit values:** click a node. The panel on the right shows its parameters in metres, degrees and years.
- **Bypass** switches a node off without deleting it. **Set as output** chooses which node is the final terrain.
- **Show me (help)** gives a one-line description of the node. **Remove** deletes it.
- **Undo** is ⌘Z. Redo is ⇧⌘Z.

**Node flags.** The small square buttons at the left of each node's title bar are its flags. A flag is filled when it is on and outlined when it is off. **View** (👁) shows that node in the viewport for now, the same as clicking its thumbnail. It is not saved. **Bypass** (⏭) switches the node off without deleting it. In Standard and Advanced mode there are two more. **Output** (🏁) marks the node that is the project's final terrain, and only one node has it on. **Freeze** (❄) keeps the node's result as it is now, so changes further up the graph no longer reach it, and its thumbnail shows a snowflake. To change a frozen node's own settings, unfreeze it first: click its ❄ flag (shown on a frozen node in Learning mode too) or right-click the node and choose Unfreeze. The frozen result is saved in the project folder, so the node gives the same result after you reopen the project and in a build from the command line (`tir build`). It is kept at the sizes you last viewed and built it at; a build at any other size cooks the node again and warns that it may not match what you froze. Each frozen node makes the project bigger, by about 64 MB for each of its outputs at 4096 × 4096. When you unfreeze or delete the node, saving removes its stored result. A node frozen in a project saved by an older Tír has no stored result yet: unfreeze it and freeze it again to keep one. A padlock (🔒) means the node is locked in the Outliner. A node's key settings, its two or three most-used values, sit under its thumbnail and work like the sliders in the right panel. To hide them, turn off **View ▸ Settings on nodes**. You can undo Bypass, Output, Freeze and changes to settings. The right-click menu has Bypass, Set as output and Freeze or Unfreeze in every mode. Clicking the Output flag of the node shown as the result when no output is set saves it as the output.

To put a parameter in the Simple view, press the ↑ button next to it.

To list every node on the command line, run `tir nodes`.

## 6. The viewport

The viewport shows your terrain.

- **Move the view:** drag to orbit. Right-drag, middle-drag or shift-drag to pan. Scroll to zoom. The Maya and Unreal controls work too: Alt + left / middle / right mouse orbits, pans and zooms.
- **Move the sun:** hold Alt+L over the 3D view and move the mouse. Left and right turn the sun round, up and down change its height. The bearing and height show on the view. It is the same as the Sun direction and Sun height sliders in the View menu.
- **3D / 2D:** 3D is the lit landscape. 2D is a top-down map. Hover over the terrain to read its position, height and slope.
- **Colour, Shade, Slope, Mask:** Colour is the normal look. Shade is a grey light-and-shadow view. Slope colours steep ground. Mask shows a mask in black and white.
- **Water 0 m:** adds a flat water level at 0 m. Rivers and Sea nodes draw their own water.

The **View** menu has more: sun direction (a compass bearing: 0 is north, the top of the map; 90 east; 180 south) and height, haze, shadows, ambient occlusion, contour lines and height exaggeration. **Preview resolution** sets the quality of the preview (256², 512², 1024² or 2048²). Tír shows a quick 256² version first, then refines it. The status bar says "refining…" while it works.

**Remember light & camera** stores the current sun and camera in the project.

## 7. Save your work

- **File ▸ Save** (⌘S) and **Save As…** write a project folder whose name ends in `.tir`. The folder holds plain text files.
- **File ▸ Open…** opens a `.tir` folder.
- **File ▸ Open Recent** and the Recent row in the picker bring back your last five projects.

## 8. The assistant

Press **Assistant** in the menu bar. Type what you want in plain language, such as "add a sea at 200 m". The assistant shows **Proposed changes**. Nothing changes until you press **Apply**. ⌘Z undoes the changes one by one. **Discard** throws them away.

In the Assistant panel press **Settings** and choose where the model runs:

- **on the college server (Spark):** your college's own server. Your teacher sets it up; when it is set up, it is the default. If the server cannot be reached, the assistant says "AI server unavailable".
- **on this computer (Ollama):** a model on your own computer through the Ollama app. Install Ollama, pull a model, then pick it from the list. Nothing leaves your computer.
- **in the cloud (Claude API):** see below.

Tír never switches from one to another by itself.

The assistant can look at a render of its result and correct itself once. Use the **Let the assistant look at the result** switch. This needs a model that can see. If none is installed, the assistant suggests `ollama pull qwen2.5vl:7b` (about 6 GB).

You can choose **in the cloud (Claude API)** instead. This is opt-in. It needs your own API key. Tír sends your request, the node list and the graph to Anthropic. It does not send the terrain. If you turn on looking at the result, it also sends small pictures of the terrain. The key is kept securely on your computer: in the macOS Keychain (item "Tir Claude API key") on a Mac, and in a file only your Windows account can read on Windows. It is never written to `settings.toml`.

On the command line: `tir ask <project> "<request>" [--apply]`.

## 9. Use a real place (DEM import)

The **dem_in** node loads real elevation data. It reads:

- SRTM `.hgt` files
- GeoTIFF files with one band
- ESRI ASCII `.asc` files

Steps:

1. Put the file **inside your project folder** (the `.tir` folder). Tír will not read files outside it.
2. Add a `dem_in` node and type the file name in its `path`, for example `N10E010.hgt`.
3. Heights are in metres. Tír fills gaps in the data and puts north at the top of the map, as an exported heightmap has it and as Unreal places it.
4. Tír stretches the file over the whole map. The log line shows the true size of the area, so you can tell when the land is wider or narrower than the real place.

## 10. Build and export

**File ▸ Build / Export…** builds the output node at full size. Choose:

- **Landscape size**, a size Unreal accepts
- **Format**: `png16`, `r16` or `exr`
- **Folder**

It writes the height image, a JSON file with the Unreal scale, an import cheat-sheet and a Python script for Unreal.

On the command line:

```
tir build <project> --res 1009 --out out
```

## 11. Send to Unreal

Tír talks to Unreal Engine 5.8 through files in `Documents/Tir/Bridge`. 1 m in Tír is 1 m in Unreal. The terrain goes onto its own edit layer, so your own sculpting is safe.

You can connect in two ways:

- **Python line only.** Nothing to install. You paste one line into Unreal's Python console each session. It sends the terrain, the paint layers and the materials. It does not place trees or rocks.
- **The TirBridge plugin.** Copy a folder into your project once. Unreal then picks up every push by itself, and you also get a **Tír** tab, trees and rocks from your own assets, and a choice of your own materials. The plugin is built and tested on Windows and on Apple Silicon Macs.

### Install the plugin (once per project)

The Tír download has a folder named `TirBridge`. On Windows it is next to the app in the install folder or the `.zip`; on a Mac it is in the `.dmg`, next to Tír.

1. Close Unreal, or at least the project.
2. Copy the `TirBridge` folder into your project's `Plugins` folder, so that you have `<YourProject>/Plugins/TirBridge/TirBridge.uplugin`. Make the `Plugins` folder if the project has none.
3. Open the project. The plugin is on by default. It also turns on the engine plugins it needs (Landscape Patch, Python Editor Script Plugin, Editor Scripting Utilities).

It is made for Unreal 5.8. Teachers: see the [Unreal requirements](teachers-guide.md#unreal-requirements).

### Set up (once per Unreal session)

1. Open a level in Unreal 5.8 that has a **Landscape**.
2. In Tír press **Unreal** in the menu bar. The **Send to Unreal** window opens.
3. **With the plugin:** nothing more to do. Unreal checks for new terrain every half second. Open **Window ▸ Tír** in Unreal to see the Tír tab.
4. **Without the plugin:** press **Copy** next to the Python line. In Unreal choose **Window ▸ Output Log**, switch the box at the bottom from **Cmd** to **Python**, paste the line and press Enter. It looks like this:

```
import sys; sys.path.insert(0, r"<bridge folder>"); import tir_bridge; tir_bridge.start()
```

Unreal now checks for new terrain every half second.

### Push, fit, pull

- **Push:** choose the **Edit layer** name and the **Landscape size**, then press **Send now**. Tír builds the terrain and Unreal imports it. The window shows Unreal's answer within a second or so. Tick **Send after every change** to push each time you stop editing.
- **Paint layers:** **Send material layers** is on by default. A push sends Grass, Soil, Scree, Rock, Riverbed, Snow and Sand as weightmaps, plus Flow and Deposit when your graph has them. They go onto Tír's edit layer, so nothing of yours is overwritten. If the landscape has no material, Tír assigns a ready-made one. If you keep your own material, Unreal's answer lists the layer names it needs. Use a Landscape Layer Blend with matching names. The names are fixed, so a desert's lowland layer is still called "Grass".
- **Saving:** the Tír layer survives saving and reopening the level. Its textures are saved as assets under `/Game/Tir/Patches/<layer>/`.
- **Fit:** tick **Fit the landscape to the terrain** to move and scale the Landscape actor to match. It also works when the landscape's components do not start at the actor origin. This changes your landscape, so it is off by default. The answer warns you if the landscape is not square or has fewer vertices than the push. If it is off and the landscape cannot hold the heights, the window shows a warning that says what to set.
- **Pull:** press **Pull landscape from Unreal** to bring the Unreal landscape back. Add an **unreal_landscape_in** node to use it. Sculpt in Unreal, erode in Tír, then push back. A landscape sent at a smaller **Size in Unreal** comes back at real size: Unreal remembers the size Tír sent it at.

Command line: `tir push <project> --res 1009 --fit`, `tir pull`, `tir pull-show`. Add `--no-layers` to `tir build` or `tir push` to send heights only.

### Your own materials, trees and rocks (plugin only)

The first push makes a set-up asset in your project, `/Game/Tir/TirSetup`. It says which of your own assets Tír's layers use.

- **Materials:** slots for **Grass**, **Rock** and **Snow**. Put a material or material instance in a slot, such as a surface from Fab, and the landscape uses its textures for that layer. An empty slot uses Tír's own textures.
- **Trees and rocks:** slots for the layers a Foliage Scatter node plants (for example Conifers, Broadleaves and Rocks). Each slot holds a list of meshes with weights. A mesh can be a static mesh or an animated (skinned) tree. Unreal places them as instances. A push with no Foliage Scatter node in the graph sends the ground only. Most of the wooded Scenes have one.
- **Guesses:** each slot can be a guess. A guess is not used until you untick **Guess (untick when right)**. Until then a material layer uses Tír's textures, and a tree or rock layer is left out.

In the **Tír** tab (Window ▸ Tír):

- **Search folders** looks through your project's folders (`/Game/Fab` by default) for grass, rock and snow surfaces and for trees, bushes and rocks, and fills empty slots with guesses. It never changes a slot you confirmed.
- **Apply to level** builds the material and the trees again from the slots as they are now, without a new push.
- **Use a separate set-up for this landscape** gives the selected landscape its own copy of the set-up. An empty slot there falls back to the project's.
- **Check settings** shows whether the project has what animated trees need (Nanite foliage, DirectX 12, Shader Model 6). **Fix** writes the missing ones into the project's `Config/DefaultEngine.ini`. Restart Unreal afterwards.
- **Rebuild foliage** places the trees and rocks again. **Pull to Tír** sends the landscape's heights back now. **Use Python bridge instead** switches back to the Python line.

After a push, if some layers have no confirmed choice yet, a small window lists them with the guesses filled in. Press **Use these** to confirm, or **Later** to close it. The landscape is built either way.

If something fails, see [Troubleshooting](teachers-guide.md#troubleshooting). The plugin is described in full in [the plugin notes](../ue/plugin.md).

## 12. Command line cheat-sheet

```
tir recipes                      list Recipes
tir scenes                       list Scenes
tir new my.tir --recipe archipelago
tir new my.tir --scene caldera
tir build my.tir --res 2017 --out out
tir lesson-check my.tir
tir snapshot my.tir --out shot.png
```

Run `tir --help` for the rest.
