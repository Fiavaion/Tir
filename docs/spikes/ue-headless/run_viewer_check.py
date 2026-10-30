# Second editor run for the viewer project: reopen TIR_SAVE_MAP from disk and check what the owner will see:
# the landscape carries MI_Tir_<label> (parent M_TirLandscape_<sig>), the patch still has its height and weight
# textures, the paint layers read back like the weightmaps, the camera and PlayerStart are there.
# Writes viewer-check.json next to the push.
import os, sys, json
import unreal
folder = os.environ["TIR_BRIDGE"]
save_map = os.environ["TIR_SAVE_MAP"]
sys.path.insert(0, folder)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tir_import
import layer_check

L = lambda s: unreal.log("TIRVC " + str(s))
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
L("load_level %s -> %s" % (save_map, les.load_level(save_map)))
land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
tir_import.finish_compiling()
for _ in range(3):
    land.force_layers_full_update()
checks, out = {}, {}
mat = land.get_editor_property("landscape_material")
out["landscape_material"] = mat.get_path_name() if mat else None
parent = mat.get_editor_property("parent") if isinstance(mat, unreal.MaterialInstance) else None
out["parent"] = parent.get_path_name() if parent else None
checks["material is MI_Tir_*"] = bool(mat) and mat.get_name().startswith("MI_Tir_")
checks["parent is M_TirLandscape_*"] = bool(parent) and parent.get_name().startswith("M_TirLandscape_")
_, comp = tir_import.find_patch(tir_import.PATCH_LABEL)
checks["patch present"] = comp is not None
if comp is not None:
    wt = {str(n): comp.get_weight_patch_texture_asset(n) for n in comp.get_all_weight_patch_layer_names()}
    out["weight_textures"] = {n: (t.get_path_name() if t else None) for n, t in wt.items()}
    checks["weight textures on the patch"] = all(wt.values()) and len(wt) >= 3
lc = layer_check.check(folder, tag="TIRVC")
out["layers"] = lc["layers"]
out["target_layers"] = lc.get("target_layers")
checks["paint layers match the weightmaps after reload"] = bool(lc["ok"])
labels = [a.get_actor_label() for a in unreal.get_editor_subsystem(unreal.EditorActorSubsystem).get_all_level_actors()]
checks["camera and PlayerStart saved"] = "Tir Gorge View" in labels and "Tir PlayerStart" in labels
result = {"ok": all(checks.values()), "checks": checks}
result.update(out)
with open(os.path.join(folder, "viewer-check.json"), "w") as fh:
    json.dump(result, fh, indent=1)
L("check: %s" % json.dumps(result))
L("done")
