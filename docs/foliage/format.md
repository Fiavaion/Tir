# Foliage bundle format (version 1)

`tir foliage <project>` cooks the project's Foliage Scatter node and writes a folder (default
`out/foliage`) that an Unreal importer reads. The writer is `tir_cli::foliage::export_foliage`;
the file types and readers are in `tir_io::foliage`. Every file is written atomically (temporary
file, flush, rename), so a reader never sees half a file.

```
foliage.json                     manifest (this document)
layer1_pines_density.png         one density map per wired layer
layer2_broadleaf_density.png
layer3_rocks_debris_density.png
instances.bin                    every placed instance
```

```
tir foliage <project> [--res 1009] [--density-res N] [--out out/foliage]
                      [--node ID] [--set node.param=value]... [--cpu]
```

- `--res`: cells per side for the height and the instances (match the heightmap you push).
- `--density-res`: cells per side for the density maps. Default: `--res`. Use up to twice
  `--res` for finer maps.
- `--node`: which Foliage Scatter node to use, when the project has more than one.

## Trees and rocks from Surface Colour

Surface Colour has three mask outputs after its colour: **Conifers** and **Broadleaves** (the
share of each cell under that kind's tree crowns; together they are the woods it paints) and
**Scree** (the Scree paint layer's weight, the same as the layer sent to Unreal). Wired into a
Foliage Scatter slot, each one names its layer:

| Output | `name` | `kind` |
|---|---|---|
| Conifers | Conifers | `conifer` |
| Broadleaves | Broadleaves | `broadleaf` |
| Scree | Rocks | `rocks` |

The wooded starter Scenes ship with a Foliage Scatter wired this way: Conifers in slot 1 (6 m
apart, 3 m clear), Broadleaves in slot 2 (8 m, 4 m) and Rocks in slot 6 (5 m), at most 400 000
instances. Delete or unwire it and a push sends the ground only.

When the graph wires a Surface Colour's Conifers or Broadleaves output into anything, every
build (`tir build`, the app's build and every push) also writes the two as forest maps beside
the heightmap:

```
forest-conifer.png               the Conifers output
forest-broadleaf.png             the Broadleaves output
```

- They are density maps in the format below (16-bit linear greyscale, the same row order as the
  heightmap PNG), at the heightmap's size.
- A map that is zero everywhere is not written, and a build removes the maps an earlier build
  left in its folder when it writes none.

## Frame and units

Everything is in Tír world units at real size: metres and degrees.

- The terrain covers `extent`. `origin_m` is the corner with the smallest x and y (the
  north-west corner), `size_m` the width and height.
- x runs east and y runs south, as in Tír: north is −y, the top of the map.
- Row 0 of every PNG here (the heightmap, the density maps, the forest maps) is field row 0:
  the north edge, y = `origin_m[1]`, the image's top row. In Unreal it is the landscape's −Y
  edge (the plugin maps x to X and y to Y without a flip; see
  [bridge-protocol.md](../ue/bridge-protocol.md#frame)).
- Heights are absolute metres, the same numbers the heightmap export writes.

Unreal multiplies every length by the push's Size in Unreal (`ue.scale`).

## foliage.json

```json
{
  "generator": "tir 0.x.y",
  "format_version": 1,
  "extent": { "origin_m": [0.0, 0.0], "size_m": [4096.0, 4096.0] },
  "height_min_m": 12.5,
  "height_max_m": 1890.0,
  "height_res": [1009, 1009],
  "ue": { "xy_scale": ..., "z_scale": ..., "location_z_cm": ..., "scale": ..., ... },
  "density_maps": { "width": 2018, "height": 2018, "encoding": "linear16", "metres_per_pixel": 2.03 },
  "layers": [
    { "index": 0, "name": "Pines", "kind": "conifer", "map": "layer1_pines_density.png",
      "spacing_m": 3.0, "clearance_m": 2.0, "instance_count": 182733 }
  ],
  "instances": { "file": "instances.bin", "count": 512345, "encoding": "tirfol01-le",
                 "header_bytes": 16, "record_bytes": 24 },
  "seed": 1
}
```

| Field | Meaning |
|---|---|
| `format_version` | 1. A reader refuses versions it does not know. |
| `extent` | The world rectangle the maps and instances cover. |
| `height_min_m`, `height_max_m` | The height field's lowest and highest value. This is the same range the heightmap sidecar records (raw 0 and 65535 of a png16 export). |
| `height_res` | Cells per side of the height field the instances were placed on, which is also where their `z_m` comes from. Push the heightmap at this size and every instance sits on its ground. |
| `ue` | The Unreal import plan for this height field, the same object as the heightmap sidecar's `ue`: `xy_scale`, `z_scale` (Unreal's Scale Z for this range), `location_z_cm`, `raw_zero_m`, `scale` (Size in Unreal; left out at 1) and `layout`. |
| `density_maps` | Size and encoding of every map. All maps share one size. |
| `layers` | One entry per wired Scatter slot, in priority order (slot 1 first). Unwired slots are left out, so `index` may skip numbers. |
| `layers[].name` | The Foliage Layer's "Layer name". If that is empty, its kind's name ("Rocks & debris"). A slot fed by a Surface Colour output is named after it (see above). If the slot is fed by neither (directly or through a Foliage Mix), it is "Layer N". |
| `layers[].kind` | `conifer`, `broadleaf`, `shrubs`, `grass`, `flowers`, `rocks` or `custom`. |
| `layers[].spacing_m` | The closest two instances of this layer stand. |
| `layers[].clearance_m` | Lower-priority instances keep at least this far from this layer's instances. |
| `instances` | The instance file and its layout. |
| `seed` | The Scatter node's seed. |

## Density maps

- 16-bit greyscale PNG, linear. Raw `0..=65535` maps to density `0..=1` (`raw / 65535`).
- Import them in Unreal as linear: sRGB off, no mipmaps, uncompressed (R16 / G16) or
  "Grayscale", so the values reach your own scatter (a texture sampler in a PCG graph, say)
  unchanged. The Tír Bridge plugin imports them this way, as `/Game/Tir/Foliage/Density/T_Density_<layer>`;
  it places Tír's own instances from `instances.bin`, not from the maps.
- Row 0 is the north edge (y = `origin_m[1]`), the same row order as the heightmap PNG (see
  Frame and units).
- Pixel `(i, j)` covers the cell centred at
  `origin + ((i + 0.5) / width, (j + 0.5) / height) * size`.
- A map is the density the Scatter node received for that slot: after the Foliage Mix, before
  clumping.
- Density 1 means "as dense as the spacing allows". At density `d`, the expected count is
  `d * area / cell²`, where `cell = spacing_m / (1 - irregularity)` and irregularity is the
  Scatter node's setting, 0.5 by default. A re-scatter that targets the same numbers should use
  points per m² = `d / cell²`.

## instances.bin

Little-endian, no padding:

| Offset | Size | Content |
|---|---|---|
| 0 | 8 | magic `TIRFOL01` (ASCII) |
| 8 | 8 | instance count, u64 |
| 16 | 24 × count | records |

Each record:

| Offset | Type | Content |
|---|---|---|
| 0 | f32 | `x_m`: world x, metres |
| 4 | f32 | `y_m`: world y, metres |
| 8 | f32 | `z_m`: ground height there, metres. It is sampled bilinearly from the height field at `height_res`. |
| 12 | f32 | `yaw_deg`: turn about the vertical axis, degrees from east (+x) towards south (+y), `0 ≤ yaw < 360` |
| 16 | f32 | `scale`: uniform size multiplier (1 = the mesh as modelled) |
| 20 | u32 | `layer`: the layer's `index` in `layers` |

Records are sorted by layer, then by lattice row and column. The same project, settings and
`--res` give byte-identical files.

## Placing instances in Unreal

Reproducing Tír's placement exactly uses the same frame as the drawn-path splines
(`tir_ue::splines`). Unreal lays the height image's texel centres from edge to edge: texel `i`
of `n` sits at `i / (n - 1)` of the span. Tír's pixel centres sit at `(i + 0.5) / n`. So move
each point onto the landscape's own grid first:

```
landscape_m(rel_m, size_m, n) = (rel_m / size_m * n - 0.5) / (n - 1) * size_m
X_cm = corner_x_cm + landscape_m(x_m - origin_x, size_x, n) * 100 * scale
Y_cm = corner_y_cm + landscape_m(y_m - origin_y, size_y, n) * 100 * scale
Z_cm = z_m * 100 * scale
```

- `n` is the pushed height image's width (`height_res`).
- `corner_*_cm` is the landscape's first vertex, as `tir_import.py`'s `terrain_corner`.
- `scale` is `ue.scale` (1 when left out).

Z is absolute because the import sets the landscape's Z location (`location_z_cm`) so that
heights in metres map straight to world centimetres.

Use `Yaw = +yaw_deg` (confirmed by `scripts/ue-plugin-test.ps1`, 5 Nov 2026). Tír's yaw turns +x towards +y;
Unreal's yaw turns +X towards +Y (`FRotator(0, 90, 0)` faces +Y), and the mapping above takes x to X and y to Y
without a flip, so the angle carries over unchanged. The test checks it on a real push: sampled instances sit on
the landscape's ground (median 0.1 m off, against 35 m for the same instances mirrored north-south), and each
instance's forward axis matches Tír's direction through the mapping (`-yaw_deg` does not).

The Tír Bridge plugin places the instances this way as instanced meshes, with each mesh's size,
sink and lean taken from the project's set-up ([plugin.md](../ue/plugin.md#foliage)).

## How the instances were placed (for a matching re-scatter)

Each layer has a world-anchored lattice with `cell = spacing_m / (1 - irregularity)`:

1. Each cell holds one candidate, jittered within the cell's central `irregularity` share. This
   is why two instances of one layer are never closer than `spacing_m`.
2. A candidate is kept when its hash is below the density there. The density is multiplied by a
   low-frequency clumping pattern when Clumping is above 0.
3. A kept candidate is then dropped if it falls inside the `clearance_m` of a kept instance of a
   higher-priority layer.
4. When the total would pass the Scatter node's Most instances, every layer is thinned evenly.

Every random draw hashes the world cell, the layer and the seed, never a tile or thread index.
A tile therefore places exactly the instances the whole map places inside it (except where the
Most instances ceiling thins them). Your own re-scatter from the density maps (in PCG, say)
cannot reproduce the hashes, so it is a close match, not an exact one. Use `instances.bin` for
an exact match.
