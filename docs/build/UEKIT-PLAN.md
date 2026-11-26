# Unreal kit: materials and foliage from the user's own assets (with Phase C)

Owner decisions: `docs/build/questions/2026-11-24-landscape-material.html`, answered 24 Nov 2026.
- Every answer is the recommended one except timing, which is "all in one go".
- This phase includes the walkthrough's Phase C (forest maps).

**Goal:** a student presses **Send to Unreal** and gets the landscape with their own grass, rock and snow materials and their own trees and rocks. No scripting and no AI service are involved.

**Success:**
- On a probe project holding Fab surfaces, Fab rocks and Megaplant trees, one push of an unchanged starter Scene and one press of **Use these** in the window give:
  - a three-material landscape with no white stroke;
  - trees and rocks from those assets.
- Every later push reuses the choices without asking.

## What exists (24 Nov)
- **Tír materials.** `materials.toml` (`tir-core/src/material.rs`) is optional, and no Scene ships one.
  - With no materials.toml, a push sends the surface colours as plain layers, and the plugin uses `M_TirLayers`.
  - With one, the push's height sidecar carries `ue.material` (`MATERIAL_SPEC_VERSION = 1`), and the plugin builds `M_TirLandscape_<sig>` plus a per-landscape MI.
  - Textures are re-set on every push (`TirMaterials.cpp:1380-1390`).
- **Height-blend bug.** Height is `saturate((lum-0.5)*(1+15*sharpness)+0.5)` (`TirMaterials.cpp:957-987`). It is 0 for dark textures, and UE's `LB_HeightBlend` then hands about ⅓ of a 50/50 edge to an absent layer (STATUS.md Gaps).
- **Foliage.**
  - Only a Foliage Scatter node makes a foliage bundle (`docs/foliage/format.md`), and no Scene has one.
  - Woods come from Surface Colour as `Cover.woods`, a single share used by the viewport only. Conifer vs broadleaf is local to `canopy()` in `colour.rs`.
  - The plugin places static meshes through PCG from `UTirFoliageLayers` (weighted, static only) and makes `SM_Tir*` placeholders.
- **Tír tab** (`STirBridgePanel.cpp`): labels, three buttons, a checkbox and a log.
- **Python bridge** (`tir_import.py`): ports materials line by line and shares the signature. It has no foliage.

## Design

### D1. Tír always sends three materials
- With no `materials.toml`, a push and a build use `Materials::starter()` (Grass, Rock, Snow; starter textures from the app's assets).
- The Materials panel shows those three as the default instead of the empty state. Editing them writes `materials.toml`.
- **Spec additions** (optional fields, still version 1; old readers ignore them):
  - `height`: a texture file, role H.
  - `roughness_channel`: `"r"` by default, or `"g"` for an ORM map whose green channel is roughness.
- The panel's roughness slot gets an "ORM map" toggle, and the panel gains a height slot.

### D2. Forest maps (Phase C)
- `canopy()` returns its conifer share beside the woods share.
  - `Cover` gains `conifer: Vec<f32>`.
  - `ColourBrush` carries it.
- **Amended 26 Nov (owner: trees optional, controlled by a node; "as recommended"):** no hidden woods scatter.
  - Surface Colour gains three mask outputs after the colour: Conifers (woods×conifer), Broadleaves (woods×(1−conifer)) and Scree (the Scree paint layer's weight, worked out in the same paint pass).
  - Foliage Scatter names a slot fed by them Conifers / Broadleaves / Rocks (kinds conifer, broadleaf, rocks). Spacing, clumping, cap and Seed are the node's, so the Seed rule holds.
  - The 20 wooded starter Scenes ship with a Foliage Scatter (`plants`): Conifers slot 1 (6 m, 3 m clear), Broadleaves slot 2 (8 m, 4 m), Rocks slot 6 (5 m), at most 400 000. A push without a Foliage Scatter sends the ground only; `--no-foliage` / Send foliage off as before.
  - `forest-conifer.png` and `forest-broadleaf.png` (16-bit linear, the heightmap's row order, row 0 = north) are written only when the graph wires the Conifers or Broadleaves output; a map that is zero everywhere is not written, and stale ones are removed.
  - The bundle's `source` field and the fixed woods seed are gone.
- **Determinism:** the scatter's own: world coordinate plus the node's Seed.

### D3. The setup asset (Unreal)
`UTirSetup` (a `UDataAsset`) lives at `/Game/Tir/TirSetup`.
- `SearchFolders: TArray<FString>`, default `["/Game/Fab"]`.
- `Materials: TMap<FString, FTirMaterialSlot>`, keyed by Tír layer name (Grass, Rock and Snow always present).
  - `FTirMaterialSlot { TSoftObjectPtr<UMaterialInterface> Material; bool bGuess; }`.
- `Layers: TMap<FString, FTirFoliageSlot>`, keyed by Tír layer name; `Kinds: TMap<FString, FTirFoliageSlot>`, keyed by kind.
  - Lookup is layer name first, then kind.
  - `FTirFoliageSlot { TArray<FTirFoliageMesh> Meshes; bool bGuess; FVector2f SizeM; float SinkM; float SinkFraction; float TiltDeg; }`.
  - `FTirFoliageMesh { TSoftObjectPtr<UObject> Mesh (AllowedClasses StaticMesh, SkinnedAsset); int32 Weight; }`.
  - Defaults by kind: rocks `SizeM` (1.5, 4), `SinkFraction` 0.3, `TiltDeg` 12; trees `SinkM` 0.25 and native size; other kinds `SinkM` 0.05.
- **Per-landscape override.** The landscape tag `TirSetup=<asset path>` names an override asset. Any slot set in it wins over the project asset, and an empty slot falls through.
- **Migration.** On first use, entries of an existing `/Game/Tir/Foliage/TirFoliageLayers` that are not `SM_Tir*` placeholders are copied in. The old class stays loadable but is no longer written.

### D4. Materials from slots
- For a layer whose slot holds a material (checked, not a guess), the plugin takes the textures from that material instead of the push.
  - It reads the texture parameters of the MI and its parents.
  - **Classification:** first by name.
    - Colour: BaseColor, Albedo, Diffuse, Color.
    - Normal: Normal.
    - ORM: ORM, MetallicRoughness, ARM, Packed, Mask (roughness = G).
    - Roughness: Rough (roughness = R).
    - Height: Height, Displacement, Disp.
  - Then by texture settings: normal-map compression means normal, sRGB means colour, Masks means ORM.
  - The Tír MI references the source texture assets directly; nothing is copied or exported.
- The push's Tír textures are used for layers with no checked slot, as today.
- Slot textures are never overwritten by a push. Tiling, tint and the other scalars keep their TirSent rules.
- **Graph changes** (`GraphVersion` 4, ported to `tir_import.py` so the signatures still match):
  - Roughness is sampled through a per-layer vector parameter `<L> Roughness Channel` (1,0,0 or 0,1,0).
  - Layers with a height texture blend on it.
  - Layers without one use `saturate((lum − <L> Height Centre)·(1+15·sharpness) + 0.5)`. The plugin sets `<L> Height Centre` to the colour texture's mean linear luminance, computed once from the texture source and cached on the texture as metadata. It is not a student parameter.
  - The signature includes each layer's height role.
- **No materials in the push** (an old Tír): unchanged, `M_TirLayers`.

### D5. Foliage placement (replaces the PCG path)
- **One actor per layer**, plain `AActor` "TirFoliage <layer>", tagged and placed in the Tir/Foliage folder.
  - It holds one component per mesh: `UInstancedStaticMeshComponent` for a static mesh, or `UInstancedSkinnedMeshComponent` for a skinned asset (`AddInstances(transforms, anim indices 0, false, true)`).
  - The layer's points are kept in `/Game/Tir/Foliage/Points/TirPoints_<layer>` (a small plugin data asset), so **Rebuild foliage** works without the push folder.
- **Mesh pick per instance:** weighted, from a hash of the instance's world position and the layer name. There are no streams by index.
- **Size:**
  - With `SizeM` set, the mesh's bounds are scaled so its largest horizontal extent is lerp(SizeM) by hash × Tír's instance scale.
  - Otherwise native size × Tír scale.
- **Ground:**
  - z = Tír's ground z − `SinkM`·scale − `SinkFraction`·mesh height.
  - Tilt is ±`TiltDeg` by hash.
  - Yaw follows format.md.
- **Gone:** the PCG graphs, volumes and placeholder meshes. The density maps are still imported for artists' own PCG.
- Rebuild foliage and a re-push rebuild the components from the current slots.

### D6. Folder search and guesses
- **Search folders** button, and the first push with an empty setup, scan `SearchFolders` through the Asset Registry.
  - **Surfaces:** material instances whose path contains `/Surfaces/` or whose name matches a slot keyword.
    - Grass: grass, meadow, moss, turf.
    - Rock: rock, cliff, stone, granite.
    - Snow: snow, ice.
  - **Meshes:**
    - Static meshes matching rock, boulder or stone go to rocks.
    - Static or skinned assets matching tree keywords go to conifer: pine, spruce, fir, cypress, larch, cedar, conifer.
    - Broadleaf keywords: oak, birch, alder, poplar, maple, beech, ash, willow, cherry, broadleaf.
    - Shrub and bush go to shrubs; fern and grass meshes go to grass.
  - **Order:** matches are sorted by path. Up to eight meshes per slot, weight 1 each.
  - Found entries are written with `bGuess = true`. The search never replaces a slot that is not a guess.

### D7. The Tír tab and the empty-layer window
- **Tab:**
  - the existing rows;
  - an embedded details view of the active `UTirSetup`, with asset pickers, weights and the `bGuess` checkbox shown as "Guess (untick when right)";
  - buttons **Search folders**, **Apply to level** (rebuild material and foliage from the current slots, no push needed), **Use a separate set-up for this landscape** and **Check settings**.
- **Window:** after a push in an interactive editor, if any Tír layer in the push has an empty or guessed slot, a non-modal window lists those layers.
  - Each layer gets a picker prefilled with its guesses.
  - **Use these** unticks the guesses and applies them. **Later** closes the window.
  - The landscape and the checked slots are built regardless. Unchecked foliage layers are left out; unchecked materials use Tír's textures.
  - Unattended or `-TirBridgeNoWatch` runs never open it; they log the empty layers instead.
- **Settings check:**
  - It shows `r.Nanite.Foliage` and DX12 + SM6 status whenever a skinned asset is in the setup.
  - **Fix** writes them to the project's `DefaultEngine.ini` (the same keys TirViewer has now) and says an editor restart is needed.

### D8. Python bridge
- It ports D4's graph and signature (GraphVersion 4, roughness channel, height role, height centre), so the e2e checks still match.
- Slots, setup, window and foliage stay plugin-only. `docs/ue/plugin.md` says so.

## Slices
| # | Scope | Files | Agent |
|---|---|---|---|
| R1 | D2 forest maps and the woods scatter, with bundle `source`, format.md and tests (amended 26 Nov: woods as Surface Colour outputs, see D2) | tir-nodes colour.rs + foliage, tir-core field.rs, tir-cli foliage.rs + push part of lib.rs, tir-io foliage, docs/foliage | implement, opus |
| R2 | D1 starter default, `height`/`roughness_channel`, Materials panel default + ORM toggle + height slot, tests | tir-core material.rs, tir-project, tir-cli materials.rs + build's material match in lib.rs, tir-ui materials_ui, tir-ue lib.rs | implement, sonnet (after R1, same tree) |
| P1 | D3 setup asset + migration; D4 slot materials, graph v4, height centre; D8 Python port; material e2e updates | plugin Public/Private (new TirSetup.h/.cpp, TirMaterials.cpp), tir_import.py, spikes material scripts | implement, opus |
| P2 | D5 placement (static + skinned), points asset, Rebuild; stage 7 test rewrite | TirFoliageImporter.*, TirBridgeLibrary.*, run_plugin_live.py, make_foliage_project.py | implement, opus (after P1) |
| P3 | D6 search, D7 tab, window, settings check; docs/ue/plugin.md, bridge-protocol.md, MATERIALS-PLAN.md | STirBridgePanel.cpp, new STirSetupWindow, TirSetup search, docs | implement, opus (after P2) |

- **Order:** R1 ∥ P1, then R2 ∥ P2, then P3.
  - The Rust and plugin slices touch disjoint files.
  - The plugin builds run serially, one plugin slice at a time.
- **Gate:**
  - `pwsh scripts/ci.ps1 -RequireGpu`;
  - `scripts/ue-plugin-test.ps1` with `TIR_UE_REQUIRED=1`;
  - a probe end-to-end with Fab-style assets: probe content made from engine meshes renamed by keyword, plus one skinned asset if the engine ships one.
  - Then one verify pass, and its findings fixed in a single pass.
