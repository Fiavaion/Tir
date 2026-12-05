# Tír Bridge: the Unreal editor plugin

`unreal/TirBridge` is a C++ editor plugin for Unreal Engine 5.8, built and tested on Win64 and on the Mac (a
universal arm64 and x86_64 dylib). It does what `tir_bridge.py` does, without pasting a line into the Python console:
it watches Tír's bridge folder, imports each push onto the landscape, answers pulls, and shows what happened in a
**Tír** tab. The Python bridge stays as the fallback, one tick away. The wire format is
[bridge-protocol.md](bridge-protocol.md); the plugin reads manifest version 2 and version 1.

## Install into a project

1. Build it once (below), or take a build someone made for the same engine version.
2. Copy the built plugin folder (it holds `TirBridge.uplugin`, `Binaries/`, `Content/`, `Source/`) to
   `<YourProject>/Plugins/TirBridge/`.
3. Open the project. The plugin is enabled by default; it also turns on the engine plugins it needs (Landscape
   Patch, Python Editor Script Plugin (for the fallback switch), Editor Scripting Utilities).

A Blueprint-only project needs nothing else: the binaries are already built. In a C++ project you can instead put
the source folder (`unreal/TirBridge`) in `Plugins/` and let the project build it.

## Build

```powershell
& 'D:\Program Files\Epic Games\UE_5.8\Engine\Build\BatchFiles\RunUAT.bat' BuildPlugin `
  "-Plugin=<repo>\unreal\TirBridge\TirBridge.uplugin" "-Package=<out>\TirBridge" -TargetPlatforms=Win64
```

Needs Visual Studio 2022 with the C++ workload. Unreal's build tool also wants the **.NET Framework SDK (4.6 or
later)** just to read one engine module's rules (SwarmInterface); without it the build stops with "Could not find
NetFxSDK install dir". The real fix is the Visual Studio Installer component ".NET Framework 4.8 SDK".
`scripts/ue-plugin-test.ps1` works around it when the SDK is missing: it points `UE_SDKS_ROOT` (for the build
process only) at a stand-in folder in `ue-test/` with an empty `mscoree.h`, which is enough because the plugin
never compiles or links against it.

On the Mac (Xcode, UE 5.8 from the Epic launcher):

```bash
"/Users/Shared/Epic Games/UE_5.8/Engine/Build/BatchFiles/RunUAT.sh" BuildPlugin \
  -Plugin="<repo>/unreal/TirBridge/TirBridge.uplugin" -Package="<out>/TirBridge" -TargetPlatforms=Mac
```

The binary is `Binaries/Mac/libUnrealEditor-TirBridge.dylib`. `scripts/package-mac.sh` builds it, signs the dylib
with the app's Developer ID (Unreal's editor is ad-hoc signed and loads it as it is; the signature and the
notarised DMG let Gatekeeper accept it after a student copies it out of a download) and puts the folder in the DMG.

`scripts/ue-plugin-test.ps1` (Windows) and its twin `scripts/ue-plugin-test.sh` (Mac) build the plugin, copy the probe project to `ue-test/plugin/TirProbe` with the
plugin in it, pushes Rolling Hills from `tir` (sandboxed with `TIR_HOME`/`TIR_BRIDGE_DIR`), runs the editor
headless on the copy and checks the ack, the paint layers, the heights, a pull and the saved level.

## Use

- **Window > Tír** opens the tab. From the top:
  - the bridge folder (and why it is that folder), with **Open folder**;
  - the last push, then **Pull to Tír**, **Rebuild foliage** and **Use Python bridge instead**;
  - **Materials and meshes**: which set-up is shown (the project's, or the selected landscape's own), the buttons
    **Search folders**, **Apply to level**, **Use a separate set-up for this landscape** and **Check settings**, a
    line saying what the last button did, the settings check when it applies, and the set-up itself in a details
    view (below);
  - a log of every push and pull this session, under a splitter.
- Push from Tír (Send to Unreal, or `tir push`). Within half a second the plugin imports it and writes `ack.json`,
  which Tír shows.
- **Pull to Tír** exports the landscape's heights into the bridge folder now, answering Tír's last pull request
  (or a new one numbered 0 when Tír never asked). Tír's *Unreal Landscape In* node reads them on its next cook.
  Pull requests Tír makes (`tir pull`, the app) are answered automatically, as with the Python bridge.
- Settings: **Editor Preferences > Plugins > Tír Bridge** (kept per user and project): bridge folder, Use Python
  bridge instead, Save Tír assets, Check every (s).

### Which folder

The same rules as Tír (`bridge.rs`): `TIR_BRIDGE_DIR`, else `TIR_HOME\Bridge`, else the plugin's *Bridge folder*
setting, else `Documents\Tir\Bridge` (the Documents known folder, so OneDrive redirection is followed). The plugin
watches every layer folder in it (`Tir`, or whatever edit layer Tír sends to), and the folder itself when the
setting points straight at one layer folder.

## What it does on a push

The same as `tir_import.do_import`, with the same names and paths, so a project can switch between the plugin and
the Python bridge freely:

- Picks the landscape: the one the push names (actor name or label), else the only one, else the first with a
  warning in the ack; an unknown name is an error ack listing the landscapes.
- Fit (when the push asks): moves and scales the landscape to the terrain and frames the camera.
- Imports `terrain.png` as `/Game/Tir/Patches/<edit layer>/Height` and puts it on the `TirPatch` actor's
  LandscapeTexturePatch (its own edit layer, Zero-to-One encoding over the terrain's height range).
- Paint layers: layer infos `/Game/Tir/Layers/LI_<name>` (named directly in C++, where Python needs a T3D import),
  target layers on the landscape, one weight patch per layer from `/Game/Tir/Patches/<edit layer>/Weight_<name>`.
- Records "Size in Unreal" on the landscape (`TirSizeInUnreal=`, `TirScaleAtPush=` tags) for pulls.
- Writes `ack.json` and `tir_import.log` in the layer folder.

- Landscape material (C++ port of `tir_import.choose_material`): the student's own material is kept (with a
  warning); without a material in the push (an old Tír), the simple colour material `/Game/Tir/M_TirLayers`; with
  one (every push from a current Tír: its own materials, or the default Grass, Rock and Snow), the textured base
  `/Game/Tir/Materials/M_TirLandscape_<sig>` and the landscape's instance `MI_Tir_<label>_<hash>`, keeping the
  student's tweaks (`TirSent.*` metadata tags). Textures `/Game/Tir/Materials/Textures/T_<name>_<C|N|R|H>`. A layer
  whose slot in the set-up holds a checked material takes its textures from that material instead (below).
- Drawn paths as Landscape Splines (C++ port of `tir_import.apply_splines`): one T3D level import, actors tagged
  `TirPath`, `TirPathId:<id>`, `TirPathActor:<name>` and labelled `TirPath <name>`; a student's splines stay.
- Foliage, when the push carries a bundle (below).
- When the project's set-up has nothing chosen at all (a first push), a folder search fills it with guesses first,
  and after the push the set-up window asks about every layer whose slot is not decided yet or only a guess (below).

Python is not needed for any of this; `Content/Python/tir_plugin_glue.py` only starts and stops the Python bridge
for the fallback switch. The existing end-to-end checks of the Python bridge (`run_splines.py`,
`run_material_e2e.py`) run unchanged against the plugin in `scripts/ue-plugin-test.ps1` and `.sh` (`TIR_VIA_PLUGIN=1`).

Not ported: the Python bridge's render-target fallback for when the texture patch fails (the plugin reports the
failure in the ack instead), and resolving symbolic links when checking that manifest paths stay inside the bridge
folder (`..` and absolute paths are refused).

## Fallback: the Python bridge

Tick **Use Python bridge instead** in the Tír tab (or the setting). The plugin stops watching, marks its flag file
inactive, and starts Tír's `tir_bridge.py` on the active layer folder in the editor's Python. Untick it to stop the
Python bridge and watch with the plugin again. The two never import the same push twice: while the plugin watches
it keeps `tir-plugin.json` fresh at the bridge root, and `tir_bridge.py` stands aside while that file is fresh
(see [bridge-protocol.md](bridge-protocol.md#plugin-flag-tir-pluginjson-written-by-the-tír-bridge-editor-plugin)).
Without the plugin, the console line Tír shows still starts the Python bridge as before.

## For scripts and tests

`unreal.TirBridgeLibrary` (Python) / *Tir Bridge* (Blueprint): `process_push(layer_folder, force)`,
`process_pull(layer_folder, force)` (each returns the ack JSON, or "" when there was nothing new),
`get_bridge_root()`, `is_watching()`. Start the editor with `-TirBridgeNoWatch` to keep the watcher off and drive
these yourself (the headless test does); commandlets never watch. A push a script drives never opens the set-up
window.

The Tír tab's buttons are the same calls: `pull_now()` (Pull to Tír), `rebuild_foliage()` (Rebuild foliage),
`set_use_python_bridge(bool)` / `uses_python_bridge()` (Use Python bridge instead), `search_setup_folders()`
(Search folders), `apply_to_level()` (Apply to level), `use_separate_setup(landscape)` (Use a separate set-up for
this landscape), `check_project_settings()` and `fix_project_settings()` (Check settings and Fix). The set-up
window's Use these: `use_setup_choices(landscape, choices_json)`. The set-up:
`get_setup(create)`, `set_material_slot(layer, material, guess)`, `resolve_material_slot(landscape, layer)`. For
checks: `foliage_status()`, `foliage_instance_transforms(component)` and `spline_t3d_text(name)`.
`scripts/ue-plugin-test.ps1` drives them in its setup and live stages.

## The set-up: your own materials and meshes

`/Game/Tir/TirSetup` (a data asset, made on the first push) says which of the project's own assets Tír's layers
are drawn with. The Tír tab shows it in a details view; you can also open it from the Content Browser.

- **Search Folders**: where Search folders looks, `/Game/Fab` by default (where Fab puts downloads).
- **Materials**: one slot per Tír material layer (Grass, Rock and Snow are always there), each a material or
  material instance, such as a Fab surface. Its colour, normal, roughness (or ORM) and height maps replace Tír's
  textures for that layer; the material's own textures are used as they are, never copied. Tiling, tint and the
  other values stay on Tír's material instance, as before.
- **Layers** and **Kinds**: foliage slots, by Tír layer name or by kind (conifer, broadleaf, shrubs, grass,
  flowers, rocks, custom). A layer's own slot wins over its kind's. Each slot holds meshes with weights (a static
  mesh, or a skinned asset such as an animated tree) and how they sit on the ground: **Size M** (the largest
  horizontal size in metres, picked between the two numbers per instance; 0 keeps each mesh's own size),
  **Sink M**, **Sink Fraction** (a share of the mesh's height) and **Tilt Deg**. A new kind slot starts from that
  kind's defaults: rocks 1.5 to 4 m, sunk 0.3 of their height, leaning up to 12°; trees sunk 0.25 m at their own
  size; other kinds sunk 0.05 m.
- **Guess (untick when right)** on each slot: the folder search's guesses are not used until you untick it. Until
  then a material layer uses Tír's own textures, and a foliage layer is left out (its trees or rocks are not
  placed, and the ack says so).
- **Decided** on each slot: you have chosen for this layer, even if the choice is "none". The set-up window sets it
  for every layer it lists when you press Use these, and editing a slot in the tab sets it too. An empty decided
  material slot means Tír's own textures; an empty decided foliage slot means the layer is left out (the ack lists
  it in `foliage_empty`, without a warning). A push asks only about layers whose slot is not decided or is a guess,
  so a student with no assets of their own answers once. A slot set and unticked counts as decided (slots made
  before this mark).

A push never changes a decided slot, so your choices survive every push. Each change made in the tab is saved at
once.

**Search folders** looks through the search folders (the Asset Registry) and puts what fits into slots that are
not decided, or are guesses, as guesses; a decided slot (an empty one included) is never changed. Fab and Megascans names are often codes, so it matches the words of each asset's name and its
folder path, as whole words (so "ash" does not match "splash", nor "ice" "device"):
- surfaces: material instances under a `/Surfaces/` folder, or named after a slot: Grass (grass, meadow, moss,
  turf), Rock (rock, cliff, stone, granite), Snow (snow, ice). A surface that fits only one slot wins over one that
  fits two (a snowy rock);
- meshes: conifer (pine, spruce, fir, cypress, larch, cedar, conifer), broadleaf (oak, birch, alder, poplar, maple,
  beech, ash, willow, cherry, broadleaf), shrubs (shrub, bush), grass (fern, grass) and rocks (rock, boulder,
  stone; static meshes only). A mesh that fits several kinds goes to the first in that order;
- matches are taken in path order, up to eight meshes a slot, weight 1. Tír's own `/Game/Tir` is never searched.

**Apply to level** builds the landscape material again from the slots as they are now and places the foliage
again, without a push. Each push leaves its material description and folder on the landscape's material instance
for this. Tír keeps only the newest pushes in the bridge folder, so a texture whose file is gone is taken from the
asset that push imported (`/Game/Tir/Materials/Textures/T_<name>_<C|N|R|H>`), and a layer with a slot material
needs neither. Only when a texture is in neither place does the tab say to push from Tír again.

**Use a separate set-up for this landscape** copies the project's set-up to `/Game/Tir/Setups/TirSetup_<label>`
and tags the selected landscape (or the level's only one) `TirSetup=<path>`. That landscape then uses its own copy
first; a slot left empty there falls back to the project's. The tab shows the selected landscape's own set-up
when it has one.

## The set-up window

After a push in an interactive editor, if any of the push's layers has no decided choice (a material layer whose
slot is not decided or is a guess, or a foliage layer left out for that reason), a small window opens (not modal)
and lists them. Each layer has a picker (materials for a material layer; static meshes and skinned assets for a
foliage layer, one picker per mesh and an empty one to add another), filled with the search's guesses, and a box to
choose none: **Use Tír's textures** for a material layer, **Leave this layer out** for a foliage layer.

- **Use these** marks every listed layer decided with what the window shows (the guesses are unticked; a ticked
  box, or a picker left empty, decides the layer as none, and it is not asked about again), saves the set-up and
  does Apply to level. The set-up is read again at that moment: a layer you decided in the tab while the window was
  open keeps the tab's choice, and the window's status line names it.
- **Later** closes the window; the tab has the same slots.

The landscape and every decided slot are built whatever you choose. The window never opens in an unattended or
commandlet run, with `-TirBridgeNoWatch`, or for a push a script drives (`process_push`): the layers are written to
`tir_import.log` and the tab's log instead ("layers without a confirmed choice in the set-up: ...").

## Project settings for animated trees

Skinned assets (animated trees from Fab's plant packs, say) need Nanite foliage, DirectX 12 and Shader Model 6.
The tab shows their state from the project's `Config/DefaultEngine.ini` whenever the set-up holds a skinned asset,
and always after **Check settings**. `DefaultGraphicsRHI=DefaultGraphicsRHI_Default` (or no such line) counts as
DirectX 12, which it is on Windows 10 and later, and the tab says so. **Fix** writes what is missing and never
removes a line: a key is set by changing only its last plain line in the section (or adding one), and the `-`/`+`
lines go after the section's own lines, because Unreal applies them in order (so an earlier
`!D3D12TargetedShaderFormats=ClearArray` or `-D3D12TargetedShaderFormats=PCD3D_SM6` line stays, and is
overridden). What it writes:

```ini
[/Script/Engine.RendererSettings]
r.Nanite.Foliage=True

[/Script/WindowsTargetPlatform.WindowsTargetSettings]
DefaultGraphicsRHI=DefaultGraphicsRHI_DX12
-D3D12TargetedShaderFormats=PCD3D_SM5
+D3D12TargetedShaderFormats=PCD3D_SM6
```

The editor reads these when it starts, so restart it after Fix (the tab says so).

## Foliage

A push carries a foliage bundle (`docs/foliage/format.md`, named in `latest.json` as `foliage`) when the project
has a Foliage Scatter node (its layers; the wooded starter Scenes plant Conifers, Broadleaves and Rocks from their
Surface Colour). Everything is kept per landscape, by the landscape's key
`<label>_<hash>` (the label and six hex digits of a hash of the actor's path, as in `MI_Tir_<label>_<hash>`), so two
landscapes with the same layer names, in one level or in two, never share points or actors. For each foliage layer
the plugin:

- keeps Tír's exact instances (`instances.bin`) in `/Game/Tir/Foliage/Points/TirPoints_<key>_<layer>`, so **Rebuild
  foliage** and **Apply to level** work without the push folder;
- places them on one plain actor per landscape and layer, labelled `TirFoliage <layer> (<landscape label>)` (tag
  `TirFoliageLayer:<key>/<layer>`, outliner folder `Tir/Foliage`), with one instanced component per mesh of the
  layer's slot: an instanced static
  mesh component for a static mesh, an instanced skinned mesh component for a skinned asset. No PCG is involved;
- picks each instance's mesh by weight from a hash of its world position and the layer name, so the same push
  always gives the same picks;
- sizes it: with Size M set, the mesh's largest horizontal extent becomes a size between the two numbers (by hash)
  times Tír's instance scale; otherwise the mesh's own size times Tír's scale;
- stands it on the ground: Tír's ground height, then (with Size M set, as for rocks) lifted so the mesh's bounds
  bottom touches the ground, then sunk by Sink M times the scale and Sink Fraction times the mesh's height, leaning
  up to Tilt Deg (by hash) and turned by Tír's yaw (Unreal Yaw = +Tír yaw), at the place the format says
  (texel-centre remap, Size in Unreal);
- imports the layer's density map as `/Game/Tir/Foliage/Density/T_Density_<key>_<layer>` (linear, no mips,
  grayscale) for artists who build their own scatter (a re-scatter is close to Tír's, not exact).

A layer whose slot is empty or only guessed is left out: its actor stays without meshes, the ack lists it in
`foliage_empty` with a warning, and a later Rebuild foliage, Apply to level or push places it once the slot is
filled (a layer decided as left out has no warning). A later push to a landscape replaces that landscape's points
and maps and builds again; its actors of layers the push no longer has are removed (their points stay). Other
landscapes' actors are left alone, except those whose landscape is no longer in the level (its path changed, say
after Save As, so they could never be rebuilt). Actors and points of pushes from before the landscape key (tagged
`TirFoliageLayer:<layer>`, `TirPoints_<layer>`) of the pushed landscape are removed by its next push. **Rebuild
foliage** places each layer of the landscapes in the current level from that landscape's own points, and leaves
an actor of an older push or of a landscape not in the level as it is, with a warning. Placement follows the slots
as they are at that moment, so changing a slot and pressing Rebuild foliage (or Apply to level) is enough.

To send the ground only, untick **Send foliage** on the Send to Unreal node, or use `tir push --no-foliage`.

## What the Python bridge does not do

`tir_bridge.py` builds the same landscape material graph (same signature, so the two can share a project) but has
no set-up: no slots, no folder search, no window, no settings check, and no foliage (its ack says that only the
plugin places foliage).
