# With TIR_VIA_PLUGIN=1, the probe scripts' tir_bridge.process_once / process_pull run the Tir Bridge editor
# plugin's own steps (unreal.TirBridgeLibrary) instead of the Python bridge, so the same checks prove the plugin's
# C++ port (scripts/ue-plugin-test.ps1). Without it nothing changes.
import json
import os
import sys

import unreal


def install(tir_bridge):
    if not os.environ.get("TIR_VIA_PLUGIN"):
        return False
    lib = getattr(unreal, "TirBridgeLibrary", None)
    if lib is None:
        raise RuntimeError("TIR_VIA_PLUGIN is set but the Tir Bridge plugin is not loaded")

    def process_once(folder=None, force=False):
        folder = folder or tir_bridge.STATE["dir"]
        ack = json.loads(lib.process_push(folder, bool(force)) or "null")
        # The checks read the import's log lines from tir_import.LOG; the plugin writes the same lines to
        # <folder>/tir_import.log.
        ti = sys.modules.get("tir_import")
        if ack is not None and ti is not None:
            try:
                with open(os.path.join(folder, "tir_import.log"), encoding="utf-8") as fh:
                    ti.LOG.extend(line.rstrip("\n") for line in fh if line.strip())
            except OSError:
                pass
        return ack

    def process_pull(folder=None, force=False):
        return json.loads(lib.process_pull(folder or tir_bridge.STATE["dir"], bool(force)) or "null")

    tir_bridge.process_once = process_once
    tir_bridge.process_pull = process_pull
    unreal.log("TIRPLUGIN the checks below run through the Tir Bridge plugin")
    return True
