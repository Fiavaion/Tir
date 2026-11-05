# Tír Bridge: the Unreal editor plugin

`unreal/TirBridge` is a C++ editor plugin for Unreal Engine 5.8 (Win64; the module also lists Mac but is only built
and tested on Windows so far). It does what `tir_bridge.py` does, without pasting a line into the Python console:
it watches Tír's bridge folder, imports each push onto the landscape, answers pulls, and shows what happened in a
**Tír** tab. The Python bridge stays as the fallback, one tick away. The wire format is
[bridge-protocol.md](bridge-protocol.md); the plugin reads manifest version 2 and version 1.

## Install into a project

1. Build it once (below), or take a build someone made for the same engine version.
2. Copy the built plugin folder (it holds `TirBridge.uplugin`, `Binaries/`, `Content/`, `Source/`) to
   `<YourProject>/Plugins/TirBridge/`.
3. Open the project. The plugin is enabled by default; it also turns on the engine plugins it needs (Landscape
   Patch, PCG, Python Editor Script Plugin (for the fallback switch), Editor Scripting Utilities).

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

`scripts/ue-plugin-test.ps1` builds the plugin, copies the probe project to `ue-test/plugin/TirProbe` with the
plugin in it, pushes Rolling Hills from `tir` (sandboxed with `TIR_HOME`/`TIR_BRIDGE_DIR`), runs the editor
headless on the copy and checks the ack, the paint layers, the heights, a pull and the saved level.

## Use

- **Window > Tír** opens the tab: the bridge folder (and why it is that folder), the last push, a log of every push
  and pull this session, **Pull to Tír**, and **Use Python bridge instead**.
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
  warning); without a material in the push, the simple colour material `/Game/Tir/M_TirLayers`; with one, the
  textured base `/Game/Tir/Materials/M_TirLandscape_<sig>` and the landscape's instance `MI_Tir_<label>_<hash>`,
  keeping the student's tweaks (`TirSent.*` metadata tags). Textures `/Game/Tir/Materials/Textures/T_<name>_<C|N|R>`.
- Drawn paths as Landscape Splines (C++ port of `tir_import.apply_splines`): one T3D level import, actors tagged
  `TirPath`, `TirPathId:<id>`, `TirPathActor:<name>` and labelled `TirPath <name>`; a student's splines stay.
- Foliage, when the push carries a bundle (below).

Python is not needed for any of this; `Content/Python/tir_plugin_glue.py` only starts and stops the Python bridge
for the fallback switch. The existing end-to-end checks of the Python bridge (`run_splines.py`,
`run_material_e2e.py`) run unchanged against the plugin in `scripts/ue-plugin-test.ps1` (`TIR_VIA_PLUGIN=1`).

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
these yourself (the headless test does); commandlets never watch.

`foliage_status()` (instances per Tír foliage volume) and `spline_t3d_text(name)` are there for checks too. The Tír tab's buttons are the same calls: `pull_now()` (Pull to Tír), `rebuild_foliage()` (Rebuild foliage) and `set_use_python_bridge(bool)` / `uses_python_bridge()` (Use Python bridge instead); `scripts/ue-plugin-test.ps1` drives them in its live stage.

## Foliage (PCG)

When the project has a Foliage Scatter node, `tir push` (and Send to Unreal) adds the foliage bundle of
`tir foliage` to the push, cooked at the push's size (`docs/foliage/format.md`), and names it in `latest.json`
(`foliage`). For each foliage layer the plugin:

- turns Tír's exact instances (`instances.bin`) into PCG point data, `/Game/Tir/Foliage/Points/PCGD_<layer>`,
  placed on the landscape the same way as the heightmap and the splines (texel-centre remap, Size in Unreal), with
  Tír's yaw and scale (Unreal Yaw = +Tír yaw: both turn from +x towards +y, and x, y map to X, Y unmirrored);
- makes a PCG graph once, `/Game/Tir/Foliage/Graphs/PCG_<layer>` (Load PCG Data Asset, then Static Mesh Spawner),
  on a PCG Volume over the terrain labelled `TirFoliage <layer>`, and generates it;
- imports the layer's density map as `/Game/Tir/Foliage/Density/T_Density_<layer>` (linear, no mips, grayscale
  uncompressed) for artists who build their own PCG scatter (a re-scatter is close to Tír's, not exact).

A later push replaces the points and maps and generates again. Volumes of layers the push no longer has are
removed (their assets stay). The graphs read points only, never the landscape's paint layers, so 5.8's PCG issue
with landscape layer weights on the GPU does not apply.

To send the ground only, untick **Send foliage** on the Send to Unreal node, or use `tir push --no-foliage`. A push
of more than 5 million instances still goes, with a warning that says how to thin it (raise the Foliage Scatter's
spacing, lower its Most instances, or leave foliage out): the editor slows down well before PCG's own limits.

### Swapping the meshes

Open `/Game/Tir/Foliage/TirFoliageLayers` (a data asset). **Kinds** maps a layer kind (conifer, broadleaf, shrubs,
grass, flowers, rocks, custom) to a list of meshes with weights; **Layers** maps a Tír layer name to a list and wins
over its kind. Change the meshes there, then press **Rebuild foliage** in the Tír tab (or push again). The plugin
only adds kinds it has not seen, with placeholder meshes it makes under `/Game/Tir/Foliage/Meshes` (a cone tree, a
round-crowned tree, a shrub, a crossed-card plant, a flowering plant, a rock, a marker box), tinted with material instances of `/Game/Tir/Foliage/Materials/M_TirFoliage` (`MI_TirFoliage_<Bark|Conifer|Broadleaf|Shrub|Grass|Flower|Rock|Marker>`: dark green conifers, green broadleaves, olive shrubs, light green grass, magenta flower heads, grey rocks). Materials and meshes are made once; a material you change, or a material you put on a placeholder mesh, is kept. It never
changes an entry that exists, so your choices survive every push. Edit meshes in the data asset, not in the graphs:
the spawner's mesh list is rewritten from the data asset on every push and rebuild.
