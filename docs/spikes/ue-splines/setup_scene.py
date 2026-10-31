# First editor run of the splines probe (-ExecutePythonScript, no ticks): make the scene probe_splines.py works on.
# 1. Load the PCG sample level and save it AS /Game/TirSplines/SplineMap before changing anything (the engine's
#    own map is never saved), then reopen the copy.
# 2. Import the Tir push in TIR_BRIDGE (rolling-hills, fitted, on a texture-patch edit layer with paint layers).
# 3. Save the copy and /Game only (save_map on the copy, save_directory("/Game/")).
# Importing the push in the ticking probe editor crashed it at the end of a frame (SIGSEGV in
# FTypedElementInternalData::LogExternalReferencesOnDestruction, on objects tir_import's imports had touched), so
# it runs here, as run_bridge.py does. Logs "TIRSPS" lines and writes <TIR_SPLINE_OUT>/setup.json.
import os, sys, json, traceback
import unreal

OUT = os.environ["TIR_SPLINE_OUT"]
SRC_MAP = "/PCG/SampleContent/SimpleForest/SimpleForest"
MAP = "/Game/TirSplines/SplineMap"
L = lambda s: unreal.log("TIRSPS " + str(s))
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
R = {}


def world():
    return unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).get_editor_world()


try:
    R["load_source"] = les.load_level(SRC_MAP)
    R["source_world"] = world().get_path_name()
    R["save_as_game_copy"] = unreal.EditorLoadingAndSavingUtils.save_map(world(), MAP)
    R["load_copy"] = les.load_level(MAP)
    R["working_world"] = world().get_path_name()
    if not R["working_world"].startswith(MAP + "."):
        raise RuntimeError("not working on the /Game copy; stopping before any change")
    folder = os.environ["TIR_BRIDGE"]
    sys.path.insert(0, folder)
    import tir_bridge
    import tir_import
    tir_import.SAVE_ASSETS = True  # Tir's own assets, all under /Game/Tir
    ack = tir_bridge.process_once(folder, force=True)
    R["tir_push"] = {"ok": ack.get("ok"), "paint_layers": ack.get("paint_layers"), "warnings": ack.get("warnings")}
    if not world().get_path_name().startswith(MAP + "."):
        raise RuntimeError("the world changed under the import; not saving")
    R["save_map"] = unreal.EditorLoadingAndSavingUtils.save_map(world(), MAP)
    R["save_directory"] = unreal.EditorAssetLibrary.save_directory("/Game/", True, True)
except Exception:
    R["error"] = traceback.format_exc()
for k, v in R.items():
    L("%s: %s" % (k, json.dumps(v, default=str)[:600]))
with open(os.path.join(OUT, "setup.json"), "w") as fh:
    json.dump(R, fh, indent=1, default=str)
L("done")
