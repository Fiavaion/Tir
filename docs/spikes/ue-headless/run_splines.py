# Headless check of drawn paths as Landscape Splines (scripts/ue-spline-test.sh), first editor run.
# TIR_SPLINES holds three bridge folders made by `tir push`: A (a Scene with two drawn paths, real size), B (the same
# at half size, so every point moves) and C (no paths). Each is imported in turn, in the order A, B (with a mesh
# along the splines), C, A, and after each the Landscape Splines Tir made are checked against the push's sidecar:
# one actor per path, its control-point count, every control point where the sidecar puts it (from the landscape's
# corner, at the push's Size in Unreal) and on the ground (line traces against the landscape). A re-push must
# replace the splines, never add to them, and a push without paths must leave none. Writes splines-check.json.
# With TIR_SAVE_MAP set, the level is saved (save_map plus /Game only) for run_splines_reload.py.
import json
import os
import sys

import unreal

root = os.environ["TIR_SPLINES"]
save_map = os.environ.get("TIR_SAVE_MAP")
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
unreal.log("TIRSPL load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
sys.path.insert(0, os.path.join(root, "A"))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tir_bridge  # noqa: E402
import tir_import  # noqa: E402
import spline_check  # noqa: E402

tir_import.SAVE_ASSETS = bool(save_map)
out = {"steps": [], "ok": True}
for name, mesh in (("A", ""), ("B", "/Engine/BasicShapes/Plane"), ("C", ""), ("A", "")):
    folder = os.path.join(root, name)
    os.environ["TIR_SPLINE_MESH"] = mesh
    ack = tir_bridge.process_once(folder, force=True)
    res = spline_check.check(folder, want_meshes=bool(mesh))
    res["push"] = name
    res["ack_ok"] = bool(ack and ack.get("ok"))
    res["ack_splines"] = ack.get("splines") if ack else None
    res["ok"] = res["ok"] and res["ack_ok"]
    out["steps"].append(res)
    out["ok"] = out["ok"] and res["ok"]
    unreal.log("TIRSPL push %s: %s" % (name, json.dumps(res)))
os.environ["TIR_SPLINE_MESH"] = ""
if save_map:
    if not save_map.startswith("/Game/"):
        raise RuntimeError("refusing to save outside /Game: %s" % save_map)
    world = tir_import.get_world()
    unreal.log("TIRSPL save_map %s -> %s" % (save_map, unreal.EditorLoadingAndSavingUtils.save_map(world, save_map)))
    unreal.log("TIRSPL save /Game -> %s" % unreal.EditorAssetLibrary.save_directory("/Game/", True, True))
with open(os.path.join(root, "splines-check.json"), "w") as fh:
    json.dump(out, fh, indent=1)
unreal.log("TIRSPL done ok=%s" % out["ok"])
