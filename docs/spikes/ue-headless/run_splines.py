# Headless check of drawn paths as Landscape Splines (scripts/ue-spline-test.sh), first editor run.
# TIR_SPLINES holds three bridge folders made by `tir push`: A (a Scene with two drawn paths, real size), B (the same
# at half size with Road meshes on, so every point moves) and C (no paths). Each is imported in turn, in the order A
# (with TIR_SPLINE_MESH set, the override), B, C, A, and after each the Landscape Splines Tir made are checked against
# the push's sidecar: one actor per path, its control-point count, every control point where the sidecar puts it
# (from the landscape's corner, at the push's Size in Unreal) and on the ground (line traces against the landscape),
# meshes only when asked. A re-push must replace Tir's splines, never add to them, and a push without paths must
# leave none of Tir's. A spline the student made, and a copy of one of Tir's (made after the first push), must
# survive every push. Writes splines-check.json. With TIR_SAVE_MAP set, the level is saved (save_map plus /Game only)
# for run_splines_reload.py.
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
import plugin_shim  # noqa: E402
plugin_shim.install(tir_bridge)
import tir_import  # noqa: E402
import spline_check  # noqa: E402

eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
tir_import.SAVE_ASSETS = bool(save_map)
student = eas.spawn_actor_from_class(unreal.LandscapeSplineActor, unreal.Vector(0, 0, 0))
student.set_actor_label("Student road")
keep = {"student": student.get_name()}
out = {"steps": [], "ok": True}
for name, mesh_env, want_meshes in (("A", "/Engine/BasicShapes/Plane", True), ("B", "", True), ("C", "", False),
                                    ("A", "", False)):
    folder = os.path.join(root, name)
    os.environ["TIR_SPLINE_MESH"] = mesh_env
    ack = tir_bridge.process_once(folder, force=True)
    res = spline_check.check(folder, want_meshes=want_meshes)
    if "copy" not in keep and tir_import.tir_spline_actors():
        # The student duplicates one of Tir's splines: same tags, new name.
        copy = eas.duplicate_actor(tir_import.tir_spline_actors()[0])
        eas.select_nothing()
        keep["copy"] = copy.get_name()
        res["copy_is_tirs"] = tir_import.is_tir_spline(copy)
    alive = set(a.get_name() for a in tir_import.all_actors())
    res["kept"] = {k: v in alive for k, v in keep.items()}
    res["push"] = name
    res["ack_ok"] = bool(ack and ack.get("ok"))
    res["ack_splines"] = ack.get("splines") if ack else None
    res["ok"] = (res["ok"] and res["ack_ok"] and all(res["kept"].values()) and not res.get("copy_is_tirs", False))
    out["steps"].append(res)
    out["ok"] = out["ok"] and res["ok"]
    unreal.log("TIRSPL push %s: %s" % (name, json.dumps(res)))
out["ok"] = out["ok"] and "copy" in keep
os.environ["TIR_SPLINE_MESH"] = ""
with open(os.path.join(root, "kept-actors.json"), "w") as fh:
    json.dump(keep, fh)
if save_map:
    if not save_map.startswith("/Game/"):
        raise RuntimeError("refusing to save outside /Game: %s" % save_map)
    world = tir_import.get_world()
    unreal.log("TIRSPL save_map %s -> %s" % (save_map, unreal.EditorLoadingAndSavingUtils.save_map(world, save_map)))
    unreal.log("TIRSPL save /Game -> %s" % unreal.EditorAssetLibrary.save_directory("/Game/", True, True))
with open(os.path.join(root, "splines-check.json"), "w") as fh:
    json.dump(out, fh, indent=1)
unreal.log("TIRSPL done ok=%s" % out["ok"])
