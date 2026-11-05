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
   Patch, Python Editor Script Plugin, Editor Scripting Utilities).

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

Two steps still run in Tír's own `tir_import.py` (the copy Tír writes next to each push), called from C++ through
`Content/Python/tir_plugin_glue.py`: the **landscape material** (the simple colour material `M_TirLayers`, or the
textured `M_TirLandscape_<sig>` with the landscape's instance `MI_Tir_<label>_<hash>`, keeping the student's
tweaks) and **drawn paths as Landscape Splines** (a T3D import). Their assets are therefore exactly the Python
bridge's. With the Python plugin off, the landscape keeps its material and the ack says so; heights and paint
layers still arrive.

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

## Next: foliage through PCG

`Public/TirFoliageImporter.h` is the extension point: `ITirFoliageImporter::Import(FTirFoliageRequest)` with
`FTirPcgFoliageImporter` compiled but not called. Its input is Tír's foliage bundle, format version 1
(`docs/foliage/format.md`): `foliage.json`, per-layer 16-bit linear density PNGs (row 0 = south edge) and
`instances.bin` (`TIRFOL01`, u64 count, 24-byte records x, y, z, yaw, scale as f32 plus layer u32, world metres);
the record and layer structs are in the header. The decided plan: place Tír's exact instances from `instances.bin`
as PCG point data feeding one template graph per layer, with a placeholder mesh per layer swappable in one place,
so Unreal matches Tír; import the density maps too (linear, no mips) for artists who want their own PCG scatter.
Positions use the splines' texel-centre remap and the push's Size in Unreal; the yaw sign (`Yaw = -yaw_deg`) is to
be confirmed in the first test. The bridge protocol has no foliage block yet; adding one is a version bump
(docs/research/unreal-foliage-pcg.md has the background).
