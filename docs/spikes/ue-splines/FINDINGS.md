# Spike: Tír paths as Unreal Landscape Splines, from Python (UE 5.8, headless)

31 Oct 2026. This was a probe; the recommended route (spline data plus optional road meshes, by T3D import, no deformation) is now built into push and `tir_import.py` (`apply_splines`), checked headless by `scripts/ue-spline-test.sh`. The probe scripts here are unchanged.

**Short answer.**
- Python can put a path on the landscape as Landscape Splines: control points, widths, falloffs, tangents and a spline mesh. They survive save and reload, and a re-push can replace them without duplicates.
- Python cannot make Unreal deform or paint the landscape with them on a landscape carrying Tír's texture patch. There is no splines edit layer, Python cannot create or reorder one, and `editor_apply_spline` writes beneath Tír's patch, where it is hidden.
- Recommendation: send paths as spline data plus optional meshes via Python, and leave the shape to Tír's heightfield, which already carves the paths. Deforming in Unreal needs the deferred C++ plugin.

## How it was run

`run.sh all` runs four editor sessions, one at a time, each under a timeout. They run on a scratch project, `ue-test/splines/SplineProbe`, a copy of `docs/spikes/ue-headless/TirProbe.uproject`.

| Step | Script | What it does |
|---|---|---|
| api | `api_surface.py` | Lists the spline classes, properties and functions (`evidence/api-surface.json`). |
| setup | `setup_scene.py` | Saves the PCG sample level AS `/Game/TirSplines/SplineMap` before any change, imports a real `tir push` of rolling-hills (fitted, texture patch on the `Patches` edit layer, seven paint layers), then saves /Game only. |
| probe | `probe_splines.py` | Path A as Landscape Splines by T3D import, with Plane meshes. Path B through `Landscape.editor_apply_spline`. Measures heights and paint, re-pushes, saves /Game only, renders with a SceneCapture2D. |
| reload | `probe_reload.py` | Reopens the saved map in a new editor and compares everything. |
| (by hand) | `t3d_name_rule.py` | Which actor names a T3D import accepts. |

How the measurements work:
- Heights are line traces against landscape collision, in metres.
- Paint is `editor_get_paint_layer_weight_by_name_at_location`.
- "Patch hidden" means Tír's `Patches` edit layer was set invisible, so the traces read the layers beneath it.

The paths:
- Each path has 4 points over about 1.8 km of the 6 km fitted landscape.
- Full widths are 16, 20, 24 and 28 m, with 12 m side falloff.
- Each target height is the ground minus 5 m, a cut, so any deformation shows.

Evidence: `evidence/probe.json`, `reload.json`, `setup.json`, `saved.json`, `log-lines.txt`, and `example-path.t3d` (an example of the generated T3D).

## Q1. Create Landscape Splines on an existing landscape: partly. Yes through a T3D level import, no through the plain Python API.

**Plain Python: no.**
- `LandscapeSplineActor` spawns (root component `RootComponent0`), and control points and segments come from `new_object` with their properties set.
- But the component's `control_points` gives "Failed to find property", `segments` is "protected and cannot be read", and `connected_segments` and the connection's `control_point` are not exposed (`import_text` can set the latter).
- Result: 0 spline meshes; the component never sees the points.

**T3D level import: yes.**
- The import uses `AssetImportTask` + `LevelFactory`. The file holds a `LandscapeSplineActor` whose `RootComponent0` declares named `LandscapeSplineControlPoint` and `LandscapeSplineSegment` subobjects. They set Location, Rotation, Width, SideFalloff, EndFalloff, LayerName, bRaiseTerrain/bLowerTerrain and `Connections(0/1)=(ControlPoint=…,TangentLen=±L)`.
- The objects' PostEditImport fills the hidden arrays. Re-setting any control point property afterwards (the probe re-sets `location`) rebuilds the spline.
- Read back: TirCP_0 at [10592.0, 4042.0, 404.4] m, half-width 800 cm, falloff 1200 cm, yaw 16.7, layer Rock. 3 segments with TangentLen ±62641.8. Mesh tangent directions run [0.96, 0.29] → [0.95, 0.32] → [0.94, 0.35], a smooth curve.
- Conventions:
  - Location is the spline actor's local space; the actor is imported at the origin, so this is world centimetres.
  - `width` is the half-width in centimetres.
  - The end connection's TangentLen is negative.

**API surface.**
- Works from Python:
  - `LandscapeSplineActor`: `landscape_actor`, tags and label.
  - `LandscapeSplinesComponent.get_spline_mesh_components()`.
  - Control-point properties, all read-write: `location`, `rotation`, `width`, `side_falloff`, `end_falloff`, the left/right falloff factors, `layer_name`, `layer_width_ratio`, `raise_terrain`, `lower_terrain`, `mesh`, `mesh_scale`, `segment_mesh_offset`.
  - Segment properties, all read-write: `connections` (FixedArray[2]), `spline_meshes`, `layer_name`, `raise_terrain`/`lower_terrain`, `random_seed`, `place_spline_meshes_in_streaming_levels`.
  - `LandscapeSplineMeshEntry`, `Landscape.editor_apply_spline(...)`, and the `LandscapeEditLayerSplines` class.
- Missing:
  - Component `ControlPoints`/`Segments`, control-point `ConnectedSegments`, and connection `control_point` (except through `import_text`).
  - Any function to add points, update splines or apply them (ApplySplines).
  - The Landscape properties `spline_component`, `landscape_guid` and `edit_layers`.
  - Any edit-layer create, clear or reorder (`call_method` reports "Failed to find function").
  - `LandscapeSubsystem`, `LandscapeEditorSubsystem` and `LandscapeEditorLibrary` (only `LandscapeBlueprintBrush*` exist).

**T3D rules.**
- The actor's object `Name=` must be new each import. A taken name fails with "The Root map package name : '…', conflicts with the existing object : 'TirPath_RidgeRoad'".
- It must not be the ActorLabel plus `_…`. `TirPath_RidgeRoad_T1` and `TirPath_RidgeRoad_7` (label `TirPath_RidgeRoad`) import nothing, with no warning; `TirPathRidgeRoad8`, `TirRoadT1` and `Tir_Path_Road` import.
- It must be short. Found when building the import (31 Oct): names of up to 17 characters imported; `TirSpline93765e891n0` (20) and `TirSplineabcdefghijkl` (21) imported nothing, with no warning. `tir_import.py` uses 14.
- Call `select_nothing()` after the import.

## Q2. Apply heights and paint, and on which edit layer: no.

The edit layers are `Layer` (LandscapeEditLayer) and `Patches` (LandscapePatchEditLayer). Tír's patch alpha-blends over everything; with it hidden, the ground is a flat 420.55 m.

**Landscape Splines deform and paint nothing.**
- There is no LandscapeEditLayerSplines layer, and Python can't create one.
- With the patch hidden, A_on was [420.55, 420.55, 419.99, 419.99, …] before and after, and Rock paint stayed 0.
- With the patch shown, the first three points read +0.66 to +0.74 m (410.01 against 409.35). That is the road meshes' collision at control point z + 5.5 m = 409.85 m, not the ground.

**`editor_apply_spline` (one call per span, so each point keeps its own width) deforms and paints only an existing layer, hidden under the patch.**
- Into `Layer` with the patch shown: B_on is unchanged.
- With the patch hidden: [463.05, 417.99, 441.61, 403.59, 423.71, 430.15, 419.26] against targets [468.02, 417.9, 441.75, 386.33]. Interior points are within 0.1 m and the ends taper. Rock paint is [0.9, 1.0, 1.0, 0.54, …].
- Into `Patches`: no error and no change.
- Into a missing layer: `LogLandscape: Error: Invalid landscape edit layer name ("TirPaths") … Cannot apply spline.`
- `evidence/b-apply-spline-oblique.png` shows the cut with the patch hidden.

**Own or reserved layer: not possible from Python.** A splines layer above `Patches` needs the C++ plugin, or a student adding one by hand (not tested).

## Q3. Survive save and reload: yes.

- The save covered /Game only: `save_map` on the copy plus `save_directory("/Game/")`.
- Reload log: `TIRSPR checks: control points True, segments True, meshes True, spline points 4, heights with patch True, under patch True`.

## Q4. Spline mesh: yes.

- `LandscapeSplineMeshEntry(mesh=/Engine/BasicShapes/Plane, scale_to_width=True)` was set on each segment, with `place_spline_meshes_in_streaming_levels=False`.
- This gives 60 SplineMeshComponents across x 10606.7 to 12376.2 m and y 3858.3 to 4225.7 m.
- They reload intact.
- `segment_mesh_offset` lifts them, and traces hit them at the expected height. The dim renders don't show the planes.

## Q5. Sidecar and re-push

**Evidence:**
- Importing again without deleting gave 2 actors.
- Deleting by label and tag, then importing the moved path, gave 1 actor.
- Applying the same path twice with `editor_apply_spline` changed heights by at most 0.07 m.
- After a moved path B was applied, the old B heights stayed [463.12, 417.98, …]: there is no clear-layer API.

**Proposed sidecar, added to the push's `ue` block:**
```json
"paths": [{"id": "p-3f2a", "name": "Ridge Road",
  "points": [{"pos_m": [x, y], "z_m": 404.4, "width_m": 16.0, "side_falloff_m": 12.0}],
  "end_falloff_m": 12.0, "paint_layer": null, "deform": false, "mesh": null}]
```
How `tir_import.py` would read it:
- `pos_m` is Tír world metres, placed with the terrain's corner, scale and `ue.scale` mapping.
- `z_m` is Tír's final terrain height at the point (PathPoint.height_m is already in it).
- Rotation comes from `CurveSample.tangent`. TangentLen is the chord length, negative at the end.
- Unreal's `width` is `width_m * 50` cm.

Re-push procedure:
1. Destroy actors tagged `TirPath` + `TirPathId:<id>`, after `select_nothing()`.
2. Import a fresh T3D named `TirPath<slug><n>`.
3. Set `landscape_actor`, re-set one control point property, then set the meshes.
4. Delete tagged actors whose id is no longer in the push.

## Recommendation

**Go via Python for spline data and meshes. Use the deferred C++ plugin only if Unreal must deform or paint along paths.**
- Keep raise/lower off. Tír's heightfield and weightmaps already carry the path, and a student who later adds a splines layer by hand would otherwise get the cut twice.
- PCG can read the splines (`PCGLandscapeSplineData` exists in the module).
- The plugin would provide a splines layer above Tír's patch, layer order, clearing on re-push, and ApplySplines.
- Risks: the route relies on PostEditImport and undocumented name rules, so add a headless import-and-reload test if it is built. World Partition levels were not tested.

## Also found
1. **The editor can crash after importing a Tír push.**
   - It's a SIGSEGV in `FTypedElementInternalData::LogExternalReferencesOnDestruction` at the end of a frame, after "still externally referenced when being destroyed" warnings on the TirLI seed layer infos, AssetImportTask or InterchangeSourceData.
   - It happened after the import had finished and saved in most setup runs, and twice inside a ticking editor.
   - It may make `scripts/ue-bridge-test.sh` flaky.
   - **Fixed 31 Oct:** `duplicate_asset` (which `create_layer_infos` uses to copy the seed's layer infos) leaves its source in the editor's object selection. When the seed is garbage collected, that selection still references it. `tir_import.py` now clears the object selection before it removes the seed. Bridge test: 5 of 8 runs crashed before the fix, and the other 3 logged the warnings. After it, 12 bridge runs and 5 material e2e runs had no crash and no warning. The test scripts now fail on a crash and no longer start CrashReportClient.
2. **The engine's PCG `SimpleForest.umap` is still the copy overwritten on 30 Oct 15:55.** Loading logs `LoadErrors … dependent package /Game/Tir/Layers/LI_Deposit … not available`. This probe did not touch it. Verifying the engine install in the Epic launcher would restore it.
3. **An `AssetImportTask` pumps Slate.** Ticking scripts need a busy guard.
