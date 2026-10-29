# Headless check of the live bridge: load a level with a Landscape, process the latest push in
# the bridge folder given by TIR_BRIDGE (fitting the landscape), and leave ack.json behind.
# Then read the material layers back from the landscape and compare them with the pushed
# weightmaps (layer-check.json). With TIR_SAVE_MAP set, Tir's assets are saved and the level is
# saved under that name, for run_reload.py to reopen in a second editor run.
import os, sys, json
import unreal
folder = os.environ["TIR_BRIDGE"]
save_map = os.environ.get("TIR_SAVE_MAP")
unreal.log("TIRBR loading level")
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
unreal.log("TIRBR load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
sys.path.insert(0, folder)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tir_bridge
import tir_import
import layer_check
# Without a save, leave the probe project's Content untouched.
tir_import.SAVE_ASSETS = bool(save_map)
ack = tir_bridge.process_once(folder, force=True)
unreal.log("TIRBR ack: %s" % json.dumps(ack))
# A second push in the same session reuses the layer infos, material and target layers.
again = tir_bridge.process_once(folder, force=True)
unreal.log("TIRBR ack again: ok=%s paint_layers=%s" % (again.get("ok"), again.get("paint_layers")))
if again.get("paint_layers") != ack.get("paint_layers") or not again.get("ok"):
    ack = again
check = layer_check.check(folder, ack.get("paint_layers", []))
try:
    check["heights"] = layer_check.heights(folder)
except Exception as exc:
    check["heights_error"] = str(exc)
unreal.log("TIRBR traced heights (m): %s" % check.get("heights", check.get("heights_error")))
with open(os.path.join(folder, "layer-check.json"), "w") as fh:
    json.dump(check, fh, indent=1)
unreal.log("TIRBR layer check: %s" % json.dumps(check))
pull = tir_bridge.process_pull(folder, force=True)
unreal.log("TIRBR pull: %s" % json.dumps(pull))
if save_map:
    world = tir_import.get_world()
    unreal.log("TIRBR save_map %s -> %s" % (save_map, unreal.EditorLoadingAndSavingUtils.save_map(world, save_map)))
unreal.log("TIRBR done")
