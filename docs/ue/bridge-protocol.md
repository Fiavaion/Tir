# Tír to Unreal file bridge: protocol

Version 2 (`tir_ue::PROTOCOL_VERSION`, `PROTOCOL_VERSION` in `tir_bridge.py`). Code: `crates/tir-ue/src/bridge.rs`.
Any other reader or writer (the planned C++ plugin) follows this document. A field is added, removed or changes
meaning only with a version bump; readers accept every version they know and refuse a newer one with a message.

Version 1 is the original format: no `version` field, no `landscape`. Version 2 manifests still carry every version 1
field, so old readers keep working; a version 1 manifest (`version` absent, read as 0) is accepted by version 2 readers.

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

## ack.json (written by the editor, tmp + rename)

`seq`, `ok`, `message`, `warnings[]`, `layers[]`, `paint_layers[]`, `splines[]`, `time`, and optional `landscape`
(the actor name the push went to; the next pull reads from it). An unreadable `latest.json` gets an ack with
`seq` 0, `ok` false and the reason, once per distinct error. An unsupported `version` gets an ack with `ok` false.

## Sidecar `ue` block (terrain.json)

`layout{vertices, components_per_side, sections_per_component, quads_per_section}`, `xy_scale` (100 x m per vertex),
`z_scale` (range_m x 100 / 512), `location_z_cm`, `scale` ("Size in Unreal", absent at 1), `height_min_m`,
`height_max_m`, `raw_zero_m`, `edit_layer`, `layers[{name, file, weight_blend}]`, `material{version = 1,
normal_convention, layers[]}`, `paths[]` (splines), `spline_meshes`. The real transform is value x scale; the heightmap
is stretched edge to edge.

## Pull

Tír writes `pull.json` `{seq, res, time}`. The editor clamps `res` to 2..8161 (a warning says so), uses the landscape
named in the last `ack.json` (else the default rule above), and writes `pull/landscape.exr` (RG16 height),
`pull/landscape.json` `{width, height, extent{origin_m, size_m}, z_cm, scale_z, xy_scale, landscape, seq, layers,
size_in_unreal, size_in_unreal_axes, pushed_size_in_unreal}` and `pull-ack.json` `{seq, ok, message, res, warnings[], time}`.

## Editor state

Assets live under `/Game/Tir` (Layers, Patches, Materials, Textures); heights go onto a LandscapeTexturePatch edit layer.
The push's size factor is kept on the Landscape actor as tags `TirSizeInUnreal=` and `TirScaleAtPush=x,y,z`.

Not in the protocol yet: foliage/PCG density maps.
