---
name: tir-unreal-bridge
description: "How Tír talks to Unreal 5.8 on this Mac (29 Oct 2026 night): file bridge (push/pull via ~/Documents/Tir/Bridge/<layer>, tir_bridge.py in the editor, LandscapeTexturePatch layer), headless proof script, what UE Python can and cannot do, what is deferred (C++ plugin, World Partition)"
metadata:
  node_type: memory
  type: project
  originSessionId: 6c3099e8-bafa-4c09-8bbf-38f14a8920d8
  modified: 2026-10-30T00:47:49.386Z
---

The Unreal link is a **file bridge, no compiled plugin** (owner chose the Python path first; PLAN A9). Tír writes `push-<n>/` + atomic `latest.json` into `~/Documents/Tir/Bridge/<layer>/`; `tir_bridge.py` (one console line, shown in the app's "Send to Unreal" window) polls from the editor tick and imports through a `LandscapeTexturePatch` onto its own edit layer, answering `ack.json`. Pull: `pull.json` → editor exports EXR (R/G 16-bit) + sidecar with transform → `unreal_landscape_in` node decodes metres.

**Why:** UE's Python cannot create landscapes or edit layers, but the texture patch is fully scriptable and non-destructive; a file protocol needs nothing installed on lab machines and is testable headless.

**How to apply:**
- Proof: `scripts/ue-bridge-test.sh` (≈70 s; `UnrealEditor-Cmd` on `docs/spikes/ue-headless/TirProbe.uproject` + PCG sample level which has a Landscape). Run it after touching `tir_import.py`, `tir_bridge.py`, `tir push/pull`.
- UE Python facts: `landscape_export_heightmap_to_render_target` needs `force_layers_full_update()` and sometimes 2–4 attempts before non-zero; `read_render_target_raw_uv` is too slow per pixel (export to EXR instead); `Texture2D.source` is protected; heights decode as `(z_cm + ((r·255·256 + g·255) − 32768)/128 · scale_z)/100` m.
- Live-editor facts (29 Oct, late): the windowed editor pops a modal "Insert New Landscape Edit Layer" on first patch layer; suppressed via find_object("/Script/Landscape.Default__LandscapeSettings") + C++ name `bShowDialogForAutomaticLayerCreation` (Python name and `set` console cmd both fail). `-ExecutePythonScript` quits the GUI editor when done; use `-ExecCmds="py x.py"` for live tests. Student landscapes are often not the push size (PCG sample is 255x382): fit scales per axis from the landscape's quads.
- Paint layers (30 Oct): weight patches on the same LandscapeTexturePatch (`create_weight_patch`). `LandscapeLayerInfoObject.layer_name` is read-only in Python; name infos by importing a T3D via `AssetImportTask` + `LevelFactory`, then `duplicate_asset`. `target_layers` is read-only, but the map from `get_editor_property` aliases the actor's; insert, then re-set `landscape_material` with `PropertyAccessChangeNotifyMode.ALWAYS`. An unnamed layer info asserts at editor shutdown. Patch textures must be saved assets (`/Game/Tir/Patches/`), not `import_file_as_texture2d` (transient, lost on reload). Anchor placement on the landscape bounds corner, not the actor location.
- "Fit" moves the student's landscape (explicit checkbox); otherwise the ack carries a Z-range warning.
- Deferred: C++ plugin (TCP/shared memory, bind patch by name), World Partition tiling, pulling a chosen layer/landscape by name, rotated landscapes.
- See [[tir-realism-pass]] for the scene/preview side and [[tir-overnight-build-decisions]].
- Materials (30 Oct): base `M_TirLandscape_<sig>` + instance `MI_Tir_<label>_<6hex>`; student-changed values kept via metadata tags; textures `T_tex_<hash>_<C|N|R>`. Weight patches can import with "contains no miplevels" and paint nothing — wait for real mips (`wait_texture_ready`) before use. Proofs: `scripts/ue-material-e2e.sh`, viewer project via `scripts/ue-viewer-project.sh` (close the editor first). Never save engine packages: see [[tir-agent-safety]].
- Splines (31 Oct): paths go to Unreal as Landscape Splines via a T3D level import, one T3D per push. Actor names must stay short (14 chars used): at ≥20 chars UE fails silently. Set the exact (accented) name afterwards with `set_actor_label`. Ownership tag `TirPathActor:<name>` protects students' own splines. Spline x/y use the height image width (`height.w`), not the landscape vertex count. Road meshes are opt-in (`[ue] road_meshes`). Proof: `scripts/ue-spline-test.sh`.
- Crash dialogs: every UE run passes `-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False` so a crash fails the run without leaving a dialog for the owner.
