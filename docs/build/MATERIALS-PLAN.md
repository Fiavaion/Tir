# Landscape materials plan: a material builder in Tír, built automatically in Unreal

Written 30 Oct 2026 from the owner's request:

> Before testing the UE workflow, add automatic landscape material creation. A user could map
> three materials (grass, rock, snow) to the landscape; the masks are generated in Tír and mapped
> to a landscape material. Also add a material builder to the app, to make the step from Tír into
> UE easier.

## Owner decisions (30 Oct 2026)

- **Where each layer's look comes from:** texture sets (colour, normal, roughness) the student picks as files, plus a free CC0 starter pack (grass, rock, snow) shipped with Tír.
- **Which masks drive the layers:** any mask in the graph. The default comes from Tír's surface model (grass on flats, rock on steep ground, snow up high).
- **How many layers:** 3 by default, up to 8.
- **Re-sending:** Tír owns a base material, and the student tweaks a material instance in Unreal. Those tweaks survive every re-send.
- **Builder:** a material builder inside Tír.

## Where we start

- Each push sends weight-blended paint layers. These are the seven surface-model layers (Grass, Soil, Scree, Rock, Riverbed, Snow, Sand) or Splat Mixer masks.
- In Unreal, `tir_import.py` paints them as weight patches on Tír's edit layer.
- When the landscape has no material, it is given `M_TirLayers`, a flat-colour Landscape Layer Blend material with one colour parameter per layer.

## Data model (Tír side)

`materials.toml` in the project folder. It is absent in existing projects, and its absence means "the default 3-layer starter material".

```toml
[[layer]]
name = "Grass"                 # paint layer name in Unreal: ASCII letters, digits and _ only
mask = { surface = ["Grass", "Soil", "Riverbed", "Sand"] }   # or { node = 12, pin = 0 }
albedo = "materials/grass_albedo.jpg"      # project-relative, confined to the project folder
normal = "materials/grass_normal.png"      # optional
roughness = "materials/grass_rough.jpg"    # optional
tiling_m = 4.0                 # one texture repeat, in metres
tint = [1.0, 1.0, 1.0]
roughness_scale = 1.0
blend = "weight"               # or "height" (uses albedo luminance unless a height map is given)
sharpness = 0.5                # height blend contrast, 0..1
triplanar = true               # optional; absent = on when the mask takes Rock or Scree
```

**Masks**
- A layer takes either a list of surface-model layers or any Mask output in the graph.
- The default three layers split the seven surface layers:
  - Grass: Grass, Soil, Riverbed, Sand.
  - Rock: Rock, Scree.
  - Snow: Snow.
- Weights are normalised so they sum to 1 at every pixel. Where no mask is set, the first layer fills the rest, the same rule as Splat Mixer.
- Layers may number from 1 to 8.

**Textures**
- Textures are copied into `<project>/materials/` when picked, so the project folder stays portable. Paths are confined like `resolve_project_path`.
- The starter pack is embedded in the app and copied in on first use.

**Tiling and other values** are in world units: `tiling_m` is in metres, at least 0.05 (`MIN_TILING_M` on both sides; a float32 0.05 widens to just above it). The tint is linear.

**Layer names** follow one rule on both sides (`plain_name` in Tír, `layer_name_ok` in `tir_import.py`): ASCII letters, digits and `_`, up to 32 characters from Tír (Unreal accepts 64). The panel turns typed spaces and `-` into `_` as you type, says why other characters went, and uses the name on Enter or when the field loses focus. Generated names are `Layer_4`, and a clash becomes `Grass_2`.

**A `materials.toml` that cannot be read** does not stop the project opening: it opens without a material, the status line says why, and saving leaves the file alone until a new material replaces it.

## Push sidecar (contract between Tír and Unreal)

`UeImport` gains `material: Option<MaterialSpec>`. It has a serde default, so old sidecars still read.

```json
"material": {
  "version": 1,
  "normal_convention": "directx",
  "layers": [
    { "name": "Grass", "albedo": "tex-3f2a….jpg", "normal": "tex-91c0….png", "roughness": null,
      "tiling_m": 4.0, "tint": [1,1,1], "roughness_scale": 1.0, "blend": "weight", "sharpness": 0.5,
      "fallback": [0.22, 0.36, 0.12] }
  ]
}
```

- Texture files are written into the push folder, named by content hash (`tex-<sha256-16>.<ext>`). Unreal imports a hash once and reuses it after that.
- Every material layer name is also a weight-blended paint layer in the same push. `fallback` is the mean albedo colour, used when a layer has no albedo.
- `version` is the integer 1 (not `true`, not `1.0`); Unreal refuses anything else.
- Texture entries are plain file names in the push folder, never paths. A texture Tír cannot send (missing, outside the project folder, not PNG/JPG/TGA) is left out with a warning in the push report; its layer shows its plain colour and the rest of the push goes ahead. An untitled copy reads its textures from its staging folder, and Save As copies `materials/` along.
- **`fallback` is sRGB (0–1)**, as a colour picker shows it; Unreal converts it to linear (^2.2). `tint` stays linear.
- **`normal_convention`** is one field for the whole material: `"directx"` (the default when absent) or `"opengl"`, for which Unreal flips the green channel. Tír writes `"directx"`: the starter normals are DirectX already, and a student's own normal map is sent as it is.
- Texture file names match `tex-<stem>.(png|jpg|jpeg|tga)`, the stem being letters, digits, `-` and `_`. Tír only accepts textures with those extensions.
- **`triplanar`** (per layer, optional, `true`/`false`, absent = `false`): Unreal projects that layer's textures from the sides as well as from above, so steep walls show no stretched streaks. Tír resolves it before sending: the layer's own `triplanar` in `materials.toml`, else on when its mask takes Rock or Scree from the surface model (so the starter Rock has it, and so does a Rock layer in a project saved before the field existed). The panel shows it as "Wrap round cliffs". Anything but a boolean is refused.
- **`height`** (per layer, optional, a texture file in the push folder, absent = none) and **`roughness_channel`** (per layer, optional, `"r"` or `"g"`, absent = `"r"`): added to version 1 without a bump, written only when set, so a push of a material that uses neither is byte-identical to before. `height` is a grey picture of the layer's bumps (copied as `tex-<hash>.<ext>` like the other textures; Tír's parsing drops a path outside the project folder, the push leaves out a file it cannot read, with a warning). `roughness_channel = "g"` says the roughness texture is an ORM map (occlusion, roughness, metal) whose green channel is roughness. Both are optional in `materials.toml` too; the panel shows them as a Height slot and an "ORM map (roughness in green)" box. Any other channel value makes `materials.toml` unreadable (reported like any parse error). Older Unreal-side readers ignore both.
- **The default.** A project with no `materials.toml` (and no read error) sends `Materials::starter()`: Grass, Rock and Snow, with the starter textures. They are read from the copies built into the app (`tir_project::starter`), so nothing is written into the project folder; the paint layers are those three too. The Material panel shows them as "Tír's default materials", and the first edit writes `materials.toml` and copies the starter textures into `materials/`. A project whose `materials.toml` cannot be read keeps the old push (plain surface-colour layers, no `material` block) and the error is shown.
- The starter Rock's `roughness_scale` is 1.6 (`STARTER_ROCK_ROUGHNESS`): its roughness map averages about 0.5, which read shiny; 1.6 makes it about 0.8. Grass and Snow stay at 1.0.

### Size in Unreal (`ue.scale`)

- `ue.scale` is a plain factor, 0.01 to 10 (Unreal allows one part in a million either side, since a float32 0.01 reaches the JSON as 0.0099999998), written only when it is not 1 (a real-size push is byte-identical to one from before the field existed; an absent field reads as 1). Tír's per-project setting is `[ue] scale` in `project.toml` (absent = 1), shown as "Size in Unreal" in the Send to Unreal and Build windows with presets (real size; 4, 2 and 1 km across when smaller than the terrain) and a free factor. `tir push`/`tir build --scale` take a factor (`0.25`), a width (`4km`, `1500m`) or `real` for one run.
- Every other number in the sidecar stays at real size (extent, heights, `xy_scale`, `z_scale`, `location_z_cm`), and the height image is the same bytes at any scale. Unreal applies the factor to all of them before importing (`world_meta` in `tir_import.py`): X, Y and Z shrink together, and the actor's Z location moves with the heights. The cheat sheet prints the scaled numbers.
- **Tiling stays in real metres** on the scaled landscape: `tiling_m` is not scaled. Unreal turns landscape coordinates into metres with the landscape's own quad size, so a 4 m grass texture repeats every 4 Unreal metres on a 1 km landscape as on a 9 km one: the ground looks right to someone walking on it, which is what the smaller landscape is for. The distance and macro parameters below are Unreal metres too.
- Pulling a scaled landscape back gives heights at Unreal's size (not divided back to real size).
- A generated sample of the whole sidecar is `docs/spikes/ue-headless/material_sidecar_sample.json` (test `crates/tir-cli/tests/materials.rs`; `TIR_BLESS=1` rewrites it). Its textures are the starter files in `assets/materials/starter/`, named by the first 16 hex digits of their SHA-256.

## Unreal side (`tir_import.py`)

**Base material** `/Game/Tir/Materials/M_TirLandscape_<sig>`, where `<sig>` is a short hash of the material's structure: `GRAPH_VERSION` (4 since 24 Nov 2026: roughness channel, height maps, height centre; 3 from the look pass of 30 Oct evening), layer names, which maps are present (the height map among them), the blend types, `triplanar` and the roughness channel. The editor plugin (`TirMaterials.cpp`) builds the same graph and signature, so a project can switch between it and the Python bridge.
- Each layer has:
  - texture parameters `<L> Albedo`, `<L> Normal`, `<L> Roughness Map` and (with a height map) `<L> Height Map`, using shared wrap samplers so 8 layers fit;
  - the vector `<L> Roughness Channel`, (1, 0, 0) or (0, 1, 0): roughness is the roughness map's red channel, or the green of an ORM map. Tír sets it on every push from `roughness_channel`; it is not a student value;
  - `LandscapeLayerCoords` driven by `<L> Tiling (m)`;
  - scalars `<L> Roughness` and `<L> Sharpness`, and the vector `<L> Tint`;
  - `<L> Far Tiling (m)` (default 8 × the tiling): the same textures at a larger repeat, faded in with camera distance, so repeats do not show from about 100 m. Colour and normal use it; roughness stays at the near tiling only (a roughness repeat is hard to see, and it saves 3 samples on a triplanar layer);
  - when `triplanar`, colour, normal and roughness sampled from above and from the two sides, blended by the world normal (weights |n|⁴); the normal map is blended as sampled, a cheap approximation that reads well on rock.
- Material-wide parameters (group "Tir Distance"), all in Unreal metres except the strength: `Far Start (m)` 15 and `Far End (m)` 90 (where each layer fades from its tiling to its far tiling), `Macro Size (m)` 120 and `Macro Strength` 0.25 (value noise over the landscape lightens and darkens the blended colour in large patches by up to ±25 %).
- Textures are texture-object parameters, each sampled several times through the shared wrap sampler, so the material uses no samplers of its own. The bridge test builds the heaviest base Tír can ask for (8 layers, all triplanar, colour + normal + roughness) and checks it compiles: a material that fails has no shader, so 0 pixel-shader instructions. On Metal `MaterialStatistics.num_samplers` is not filled in (it reads 0 for any material, own samplers or not), so the checks report pixel texture samples instead.
- A Landscape Layer Blend combines the layers, as weight blend or height blend. A height-blend layer's height is `saturate((h − <L> Height Centre) × (1 + 15 × sharpness) + 0.5)`, where `h` is its height map, or else its colour texture's linear luminance. `<L> Height Centre` is the mean of that texture, worked out once from the texture's source image and kept on the instance as the `TirHeightCentre.<L>` metadata tag (a Fab texture is never changed to hold it); 0.5 without either texture. Before 4 the centre was a fixed 0.5, so a dark texture's height was near 0 everywhere and Unreal's height blend handed about a third of a 50/50 edge to a missing layer (the white stroke). It is set every push and is not a student value. Where the paint layers' weights add up to less than 1 (an import gap), the first layer fills the rest, so nothing renders black.
- Every patch texture (height and weightmaps) is waited on until it is built (real size, not the editor's 32 × 32 placeholder) before the patch uses it; one still building after 120 s is used anyway and the ack warns that its layer may be empty.
- The base material is built once per structure. A new structure gives a new base. A build that fails part-way is deleted, so the next push builds it again rather than reusing half a material.

**Instance** `/Game/Tir/Materials/MI_Tir_<landscape label>_<hash>`, whose parent is the matching base. `<hash>` is 6 hex digits of the landscape actor's path, so two landscapes with the same label get their own instance. A landscape still using an instance from before the hash (`MI_Tir_<label>`) gets a copy of it, with the student's values and Tír's last-sent tags.
- Tír always sets the textures.
- For tiling, far tiling, tint, roughness, sharpness and the four distance and macro parameters, Tír sets a parameter only if the instance's value still equals what Tír sent last time. The last-sent values are stored as asset metadata tags. A value the student changed in Unreal is never overwritten, and the ack warns that the student's value was kept.
- When Tír sets a value it always writes the instance's own override, even if it equals the parent's default, so a later change of base cannot move it.

**Textures** are imported to `/Game/Tir/Materials/Textures/T_tex_<hash>_<C|N|R|H>`, one asset per file and role, so one file used as colour and as roughness gets the right settings for each. Normal maps get normal-map compression, and roughness and height maps are linear (no sRGB).

**Slot materials (the editor plugin only, 24 Nov 2026).** The plugin's set-up asset `/Game/Tir/TirSetup` (see `docs/ue/plugin.md`) maps each Tír material layer to a surface material of the student's own (a Fab surface, say). For a layer whose slot holds a checked material (not a guess):
- the instance takes that layer's textures from the material instead of the push: it reads the texture parameters of the material and its parents and sorts them first by name (colour: BaseColor, Albedo, Diffuse, Color; normal: Normal; ORM: ORM, MetallicRoughness, ARM, Packed, Mask, roughness in green; roughness: Rough; height: Height, Displacement, Disp), then by the texture's settings (normal-map compression, sRGB colour, Masks as ORM);
- those texture assets are referenced as they are: nothing is copied or exported, and the push's own files for the layer are not imported. A push never overwrites them;
- tiling, tint and the other values keep the "keep the student's value" rule above.

A guessed or empty slot, or a material with no colour texture, keeps the push's textures (the ack warns for the last two). The Python bridge has no slots. **Apply to level** in the plugin's Tír tab builds the material again from the current slots without a push: each push leaves its material spec and folder on the instance (`TirLastPush` metadata tag), and Apply reads them back.

**Assigning the material**
- The landscape gets the instance when it has no material or already has a Tír material.
- A push without a material block switches a Tír textured material back to the simple `M_TirLayers` (the seven surface layers), and the ack says so.
- Otherwise its own material is kept, with the existing warning, which now names the layers its blend needs.

**Headless test:** `scripts/ue-bridge-test.sh` gains a material check:
- the base and instance exist;
- the parameters are set;
- the textures were imported once;
- a second push with a changed tiling value updates the instance, and an instance value changed in between is kept.

## Builder (Tír UI)

A **Material** panel, opened from the View menu and the "Send to Unreal" window.

**Rows:** one per layer, up to 8, each showing:
- a swatch or thumbnail and the name;
- a mask chooser: "Surface: Grass + Soil + …", or any Mask output, with Show on terrain;
- three texture slots, each with Choose file… and starter-pack picks;
- Tiling (m), Tint, Roughness, and Blend (weight or height, with sharpness).

**Controls:** add, remove and reorder layers, and "Reset to starter material".

**Mode gating:**
- Learning: pick starter textures for the three default layers only.
- Standard: everything except masks from the graph.
- Advanced: everything.

**Undo:** edits are undoable, as the slider edits were, and logged to `history.jsonl`.

**Viewport preview**
- **M1:** each layer's mean albedo colour times its tint, blended by the weights, so the colours match what Unreal will show.
- **M3 (done, 30 Oct):** real tiled textures in the viewport and `tir snapshot`, drawn as the Unreal material draws them.
  - One texture array per role, 8 slices with full mips: colour 1024² sRGB, normal 512² two-channel, roughness 512². Layer weights are a two-slice RGBA8 array. That is 9 sampled textures, 3 samplers and 2 uniform buffers per stage, inside wgpu's default limits.
  - Textures are decoded and mipped on the cook worker, cached per file version, and copied 3 slices per frame, keyed by content hash. Tint, tiling, roughness and sharpness edits copy nothing.
  - The look matches Unreal: tiling in metres, tinted, M1's normalised weights, height blend from albedo luminance, and triplanar only where `triplanar()` is on (others are projected from above). Colour and normal also use the far tiling (8 ×), faded in linearly from 15 m to 90 m; roughness uses the near tiling only. The ±25 % macro variation is at 120 m (constants in `tir_viewport`, checked against `tir_import.py`). DirectX normals need no flip.
  - Texture coordinates are taken relative to the camera plus `fract(eye / tiling)` in double precision, so fine tilings stay exact on large maps.
  - Fallback is the M1 mean colours: with no material, no readable textures, slices still copying, or View ▸ Textured preview off. Off also skips decoding and frees the arrays. The toggle is saved as `textured_preview`, and switching it recooks the material without moving `cook_rev`, so it never triggers an Unreal push. `tir snapshot --no-textures` draws the mean colours.

## Starter pack

- Three CC0 texture sets from Poly Haven (polyhaven.com, CC0, no attribution required; we credit them anyway): a grass or meadow ground, a grey rock face, and snow.
- Each has colour (JPG, 1K), normal (PNG) and roughness (JPG, 1K). Total under 8 MB, so the normal maps are 512² 8-bit PNGs, taken from Poly Haven's DirectX variant (`nor_dx`) and renormalised after downscaling; no green flip is needed for Unreal.
- They go in `assets/materials/starter/`, with a `LICENSE-CC0.txt` and a `CREDITS.md` naming each source page.
- They are embedded in the app (`include_bytes!`), as the thumbnails are. The app stays fully offline; the pack is fetched once during development only.

## Slices

| Slice | Scope | Runs |
|---|---|---|
| **M1 Tír side** | `materials.toml` model and serde; mask weights (surface groups and graph masks, normalised); textures copied into the project; starter pack fetched and embedded; Material panel with undo; the sidecar `material` block with hashed textures; mean-colour viewport preview; CLI `tir build`/`push` carry it; tests | in parallel with M2 |
| **M2 Unreal side** | base material and instance building in `tir_import.py`; texture import with the right compression; metadata-tag "keep the student's value" rule; assignment rules; headless test extended; written against the sidecar contract above using a hand-made sidecar | in parallel with M1 |
| **M3 textured preview** | tiled albedo, normal and roughness in the viewport shader, per layer, from the same spec | after M1 |

After M1 and M2 merge, an end-to-end headless run checks that Tír pushes River Gorge with the starter material, and that Unreal shows the three textured layers.
