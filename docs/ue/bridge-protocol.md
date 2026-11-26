# Tír to Unreal file bridge: protocol

Version 2 (`tir_ue::PROTOCOL_VERSION`, `PROTOCOL_VERSION` in `tir_bridge.py`, `TirBridge::ProtocolVersion` in the
editor plugin). Code: `crates/tir-ue/src/bridge.rs`. Any other reader or writer (the C++ editor plugin in
`unreal/TirBridge`) follows this document. A field is added, removed or changes
meaning only with a version bump, except an optional field that a reader which does not know it can ignore without misreading the rest (such as `foliage`); readers accept every version they know and refuse a newer one with a message.

Version 1 is the original format: no `version` field, no `landscape`. Version 2 manifests still carry every version 1
field, so old readers keep working; a version 1 manifest (`version` absent, read as 0) is accepted by version 2 readers.

## Frame

Tír's x and y become Unreal's X and Y unmirrored and unturned: column `i` of `terrain.png` lies along +X, row `j`
along +Y, so the image's top row (Tír's north edge, its −y) is the landscape's −Y edge. That is north as Unreal's
Georeferencing plugin and GIS heightmaps lay it out in the engine's left-handed frame (east +X, north −Y). Unreal's
Sun Position and SunSky actors take north as +X unless told otherwise, so their North Offset needs setting (a
quarter turn) for the sun to agree with Tír's.

## Folder

`<TIR_BRIDGE_DIR or Documents/Tir/Bridge>/<layer slug>/` (the slug keeps letters and digits, everything else becomes `-`).
Tír writes `push-<seq>/` (`terrain.png` 16-bit height, `terrain.json` sidecar, `terrain.layer-<name>.png` weightmaps,
`tex-<sha16>.png` textures), then replaces `latest.json` atomically (`.tmp` then rename). Tír keeps the newest 3 pushes.
The sequence number is one past the highest of `latest.json`, the `push-<n>` folders and `ack.json`, so a damaged
`latest.json` never reuses an acked number.

## latest.json (written by Tír)

| field | type | notes |
|---|---|---|
| `version` | integer | 2. Absent in version 1. Refuse a larger value. |
| `seq` | integer | Act when it differs from the last `ack.json` seq. |
| `dir`, `png`, `sidecar` | text | Relative to the layer folder, `/` separators on every system. Untrusted: must resolve inside the folder. |
| `layer` | text | Edit layer name. |
| `fit` | bool | Move and scale the landscape to the terrain. |
| `project` | text | Project name. |
| `time` | integer | Unix seconds. |
| `paint_layers` | text[] | Paint layers sent. |
| `landscape` | text, optional | Landscape actor to write to, matched against the actor name, then the label. Absent: the only landscape in the level; with several, the first, plus a warning in the ack. An unknown name is an error ack listing the landscapes that exist. |
| `foliage` | text, optional | The push's foliage bundle (`foliage.json`, [format](../foliage/format.md)), relative like `sidecar` and untrusted the same way. Written when the push carries foliage: the graph's Foliage Scatter's. The editor plugin places it as instanced meshes; `tir_bridge.py` ignores it and says so in the ack's warnings. |

## ack.json (written by the editor, tmp + rename)

`seq`, `ok`, `message`, `warnings[]`, `layers[]`, `paint_layers[]`, `splines[]`, `foliage[]` (layers placed; the plugin only),
`foliage_empty[]` (the plugin only: layers of the bundle left out because the project's set-up has no confirmed meshes for
them, only guesses or nothing; each also gets a warning), `time`, and optional `landscape`
(the actor name the push went to; the next pull reads from it). An unreadable `latest.json` gets an ack with
`seq` 0, `ok` false and the reason, once per distinct error. An unsupported `version` gets an ack with `ok` false.

## Sidecar `ue` block (terrain.json)

`layout{vertices, components_per_side, sections_per_component, quads_per_section}`, `xy_scale` (100 x m per vertex),
`z_scale` (range_m x 100 / 512), `location_z_cm`, `scale` ("Size in Unreal", absent at 1), `height_min_m`,
`height_max_m`, `raw_zero_m`, `edit_layer`, `layers[{name, file, weight_blend}]`, `material{version = 1,
normal_convention, layers[{..., height?, roughness_channel?}]}` (every push carries one: with no `materials.toml` it is Tír's default Grass, Rock and Snow; `height` is a texture file, `roughness_channel` is `"g"` for an ORM map and absent for `"r"`), `paths[]` (splines), `spline_meshes`. The real transform is value x scale; the heightmap
is stretched edge to edge.

## Pull

Tír writes `pull.json` `{seq, res, time}`. The editor clamps `res` to 2..8161 (a warning says so), uses the landscape
named in the last `ack.json` (else the default rule above), and writes `pull/landscape.exr` (RG16 height),
`pull/landscape.json` `{width, height, extent{origin_m, size_m}, z_cm, scale_z, xy_scale, landscape, seq, layers,
size_in_unreal, size_in_unreal_axes, pushed_size_in_unreal}` and `pull-ack.json` `{seq, ok, message, res, warnings[], time}`.

## Plugin flag (tir-plugin.json, written by the Tír Bridge editor plugin)

Two readers can watch the same folder: the editor plugin (`unreal/TirBridge`, `docs/ue/plugin.md`) and
`tir_bridge.py`. While the plugin watches, it keeps `<bridge root>/tir-plugin.json` (tmp + rename) fresh every 5 s:

| field | type | notes |
|---|---|---|
| `plugin` | text | `TirBridge`. |
| `version` | integer | The protocol version the plugin reads. |
| `active` | bool | true while the plugin imports pushes; false after "Use Python bridge instead". |
| `pid` | integer | The editor process; the plugin deletes only its own flag on shutdown. |
| `time` | integer | Unix seconds of the last refresh. |

`tir_bridge.py`'s tick polling stands aside while the flag in its folder or the folder's parent says `active` and
`time` is within 15 s, so a push is never imported twice; a stale flag (the editor is gone) is ignored. `--once`
runs (headless tests) always act. Tír itself does not read or write this file.

## Editor state

Assets live under `/Game/Tir` (Layers, Patches, Materials, Textures); heights go onto a LandscapeTexturePatch edit layer.
The push's size factor is kept on the Landscape actor as tags `TirSizeInUnreal=` and `TirScaleAtPush=x,y,z`.

The plugin's set-up is `/Game/Tir/TirSetup` (a landscape tagged `TirSetup=<path>` uses its own, under `/Game/Tir/Setups`).
Foliage assets (plugin): `/Game/Tir/Foliage` (Points, Density), per landscape key `<label>_<hash>` (as in `MI_Tir_<key>`);
one actor per landscape and layer labelled `TirFoliage <layer> (<landscape label>)`, tagged `TirFoliageLayer:<key>/<layer>`,
in the outliner folder `Tir/Foliage`. The landscape's material instance keeps the last push's
material spec and folder as its `TirLastPush` metadata tag, for Apply to level.
