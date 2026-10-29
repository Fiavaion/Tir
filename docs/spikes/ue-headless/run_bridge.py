# Headless check of the live bridge: load a level with a Landscape, process the latest push in
# the bridge folder given by TIR_BRIDGE (fitting the landscape), and leave ack.json behind.
import os, sys, runpy, json
import unreal
folder = os.environ["TIR_BRIDGE"]
unreal.log("TIRBR loading level")
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
unreal.log("TIRBR load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
sys.path.insert(0, folder)
import tir_bridge
ack = tir_bridge.process_once(folder, force=True)
unreal.log("TIRBR ack: %s" % json.dumps(ack))
pull = tir_bridge.process_pull(folder, force=True)
unreal.log("TIRBR pull: %s" % json.dumps(pull))
unreal.log("TIRBR done")
