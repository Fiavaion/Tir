# Spike: UE 5.8 headless import on macOS (28–29 Oct 2026)

**Setup.** UE 5.8.4 (Launcher install) at `/Users/Shared/Epic Games/UE_5.8`, macOS 26 / Xcode 27.1 (editor runs; nothing compiled). A blank `.uproject` with `PythonScriptPlugin`, `EditorScriptingUtilities`, `LandscapePatch` and `PCG` enabled (`docs/spikes/ue-headless/TirProbe.uproject`). Headless run:

```
UnrealEditor-Cmd Proj.uproject -ExecutePythonScript=script.py -unattended -nopause -nosplash -stdout -FullStdOutLogOutput
```
About 25–30 s per run including the level load. No "rebuild modules" prompt for a content-only project.

**Findings (PRD §7.5, T9).**
1. No Python API creates a Landscape or an edit layer (`ALandscape::CreateLayer` is not reflected; `LandscapeEditorSubsystem`/`LandscapeImportHelper` are absent). Tests used the PCG sample level `/PCG/SampleContent/SimpleForest/SimpleForest`, which contains a Landscape.
2. `landscape_import_heightmap_from_render_target(rt, False, layer_index)` works headless: the re-exported heightmap changed (flat 5.7 KB EXR → 75 KB) and samples inside the imported region became non-zero. It writes into an existing layer (index 0 by default) — not non-destructive on its own.
3. **`LandscapeTexturePatch` is fully scriptable** and is the path to a layer of our own: spawn an Actor, add the component via `SubobjectDataSubsystem`, `set_landscape`, `set_height_texture_asset`, `request_landscape_update`. After that `get_edit_layers_bp()` lists a new `LandscapePatchEditLayer_0` next to the student's `LandscapeEditLayer_0`. Encoding/placement API: `set_height_encoding_mode`, `set_height_encoding_settings`, `set_height_source_mode`, `set_blend_mode`, `set_falloff_mode`, `get_full_unscaled_world_size`.
4. `import_file_as_texture2d` loads the PNG16 (505×505) fine; `Texture2D.source` is protected from Python (do not read it).
5. Reading heights back headless needs `force_layers_full_update()` before `landscape_export_heightmap_to_render_target`; without it readback is all zeros.

**Decision for the fallback script.** Primary = texture patch (own procedural layer); fallback = render-target import into a named/first layer. The C++ plugin remains the plan for live streaming (patch bound by name, pull, bake).

Scripts and logs: `docs/spikes/ue-headless/` (probe, runner, verifier); raw logs stayed in the git-ignored `ue-test/`.

**Result (29 Oct, 00:40).** `tir_import.py` now uses the texture patch as its primary path: `LandscapeTexturePatchSourceMode.TEXTURE_ASSET`, encoding `ZERO_TO_ONE` with `LandscapeTexturePatchEncodingSettings { world_space_encoding_scale = (max−min)·100, zero_in_encoding = −min/(max−min) }`, `zero_height_meaning = WORLD_ZERO`, `ALPHA_BLEND`, coverage `set_unscaled_coverage(size_m·100)`. Headless proof on the PCG level (landscape fitted to the sidecar transform with the test-only `TIR_FIT=1`): edit layers after import `['LandscapeEditLayer_0', 'LandscapePatchEditLayer_0']`; decoded heights in the patched corner 1427–1940 m, inside the exported 650–2546 m range. Caveats: the first export after `request_landscape_update()` reads zeros (the script re-exports up to 4 times); the script does not move or scale the student's landscape, so heights clamp if its Z range does not contain the export range (a warning is still to be added); the render-target import remains as the fallback.

**Result (29 Oct, night).** The import is now the receiving half of a live file bridge (`tir_bridge.py`, `tir push`, `tir pull`; see `docs/build/STATUS.md`). `run_bridge.py` here drives both directions headless: push ack `imported 505 x 505 onto the texture-patch edit layer`, pull ack `exported Landscape_0 at 505 x 505`, decoded by Tír as 505×505 over 3024 m, 301.8–446.2 m.
