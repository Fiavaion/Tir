# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) Tir contributors.
#
# The Tir Bridge plugin's switch to the Python fallback: start or stop Tir's own tir_bridge.py (the copy Tir writes
# next to each push) in the editor's Python. The plugin itself imports pushes in C++.
import sys


def start_python_bridge(layer_folder):
    """The fallback: Tir's own tir_bridge.py watching `layer_folder` (the plugin has stopped watching)."""
    if layer_folder not in sys.path:
        sys.path.insert(0, layer_folder)
    import tir_bridge
    tir_bridge.start(layer_folder)


def stop_python_bridge():
    mod = sys.modules.get("tir_bridge")
    if mod is not None:
        mod.stop()
