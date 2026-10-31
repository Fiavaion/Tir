# Second editor run of scripts/ue-spline-test.sh: reopen the level run_splines.py saved (TIR_SAVE_MAP), with no push,
# and check that Tir's Landscape Splines from the last push (bridge folder A) are still there, one per path, with the
# same control points. Writes splines-reload.json.
import json
import os
import sys

import unreal

root = os.environ["TIR_SPLINES"]
save_map = os.environ["TIR_SAVE_MAP"]
sys.path.insert(0, os.path.join(root, "A"))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tir_import  # noqa: E402
import spline_check  # noqa: E402

les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
unreal.log("TIRSPR load_level %s -> %s" % (save_map, les.load_level(save_map)))
res = spline_check.check(os.path.join(root, "A"))
with open(os.path.join(root, "splines-reload.json"), "w") as fh:
    json.dump(res, fh, indent=1)
unreal.log("TIRSPR reload: %s" % json.dumps(res))
unreal.log("TIRSPR done ok=%s" % res["ok"])
