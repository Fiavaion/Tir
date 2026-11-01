# Second editor run of the persistence check: reopen the level run_bridge.py saved (TIR_SAVE_MAP),
# with no push, and check that the Tir patch still carries the heights and the material layers.
# Writes reload-check.json and answers a fresh pull into the bridge folder (and, with TIR_RESCALE, a second
# pull after rescaling the landscape).
import os, sys, json
import unreal
folder = os.environ["TIR_BRIDGE"]
save_map = os.environ["TIR_SAVE_MAP"]
sys.path.insert(0, folder)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tir_bridge
import tir_import
import layer_check
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
unreal.log("TIRRL load_level %s -> %s" % (save_map, les.load_level(save_map)))
land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
# Headless there are no editor ticks: let the reloaded patch textures finish compiling before the
# landscape re-merges its edit layers (a live editor does this on its own).
tir_import.finish_compiling()
for _ in range(3):
    land.force_layers_full_update()
actor, comp = tir_import.find_patch(tir_import.PATCH_LABEL)
out = {"patch": comp is not None}
if comp is not None:
    h = comp.get_editor_property("height_texture_asset")
    out["height_texture"] = h.get_path_name() if h else None
    out["weight_textures"] = {str(n): (lambda t: t.get_path_name() if t else None)(
        comp.get_weight_patch_texture_asset(n)) for n in comp.get_all_weight_patch_layer_names()}
check = layer_check.check(folder, tag="TIRRL")
out["layers_ok"] = check["ok"]
out["layers"] = check["layers"]
out["target_layers"] = check.get("target_layers")
try:
    out["heights"] = layer_check.heights(folder)
    before = json.load(open(os.path.join(folder, "layer-check.json"))).get("heights")
    out["heights_before_save"] = before
    out["heights_ok"] = bool(before) and None not in before and len(set(before)) > 1 and all(
        b is not None and a is not None and abs(a - b) < 0.5 for a, b in zip(before, out["heights"]))
except Exception as exc:
    out["heights_ok"] = False
    out["heights_error"] = str(exc)
unreal.log("TIRRL traced heights (m): %s" % out.get("heights", out.get("heights_error")))
with open(os.path.join(folder, "reload-check.json"), "w") as fh:
    json.dump(out, fh, indent=1)
unreal.log("TIRRL reload check: %s" % json.dumps(out))
# Heights: answer a pull from the reopened level; the test decodes it with `tir pull-show`.
req = {"seq": 1000, "res": 505}
with open(os.path.join(folder, "pull.json"), "w") as fh:
    json.dump(req, fh)
unreal.log("TIRRL pull: %s" % json.dumps(tir_bridge.process_pull(folder, force=True)))
# The student then rescales the landscape in Unreal (TIR_RESCALE="x,y,z", times its scale now) and pulls again:
# the reopened pull is kept in pull-reopened/, the rescaled one is left in pull/. The level is not saved again.
rescale = os.environ.get("TIR_RESCALE")
if rescale:
    import shutil
    shutil.rmtree(os.path.join(folder, "pull-reopened"), ignore_errors=True)
    shutil.copytree(os.path.join(folder, "pull"), os.path.join(folder, "pull-reopened"))
    f = [float(v) for v in rescale.split(",")]
    s = land.get_actor_scale3d()
    land.set_actor_scale3d(unreal.Vector(s.x * f[0], s.y * f[1], s.z * f[2]))
    unreal.log("TIRRL rescaled %s -> %s, tags %s" % (
        [s.x, s.y, s.z], land.get_actor_scale3d(), [str(t) for t in land.get_editor_property("tags")]))
    req = {"seq": 1001, "res": 505}
    with open(os.path.join(folder, "pull.json"), "w") as fh:
        json.dump(req, fh)
    unreal.log("TIRRL pull rescaled: %s" % json.dumps(tir_bridge.process_pull(folder, force=True)))
unreal.log("TIRRL done")
