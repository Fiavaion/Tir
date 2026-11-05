# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) Tir contributors.
#
# Called by the Tir Bridge plugin (C++) for the two steps it leaves to Tir's own tir_import.py, so their output stays
# exactly what the Python bridge makes: the landscape material (the simple colour material or the textured
# M_TirLandscape_<sig> / MI_Tir_<label>_<hash>) and drawn paths as Landscape Splines. tir_import.py is the copy Tir
# writes next to each push (the layer folder), so it always matches the Tir that sent the push.
#
# Each entry point writes its result as JSON to `out_path`; the plugin reads it back.
import importlib.util
import json
import os
import sys
import traceback

import unreal


def _tir_import(layer_folder):
    """tir_import from `layer_folder`, loaded from that file (reloaded when the file changes)."""
    path = os.path.join(layer_folder, "tir_import.py")
    if not os.path.isfile(path):
        raise RuntimeError("tir_import.py is not in %s; push again from Tir" % layer_folder)
    mod = sys.modules.get("tir_import")
    stamp = os.path.getmtime(path)
    if mod is not None and os.path.abspath(getattr(mod, "__file__", "")) == os.path.abspath(path) \
            and getattr(mod, "_tir_plugin_stamp", None) == stamp:
        return mod
    spec = importlib.util.spec_from_file_location("tir_import", path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules["tir_import"] = mod
    spec.loader.exec_module(mod)
    mod._tir_plugin_stamp = stamp
    return mod


def _write(out_path, result):
    tmp = out_path + ".tmp"
    with open(tmp, "w") as fh:
        json.dump(result, fh, indent=1)
    os.replace(tmp, out_path)


def _run(out_path, layer_folder, save_assets, fn):
    result = {"ok": False, "log": [], "warnings": []}
    ti = None
    try:
        ti = _tir_import(layer_folder)
        ti.SAVE_ASSETS = bool(save_assets)
        del ti.LOG[:]
        result.update(fn(ti))
        result["ok"] = True
    except Exception:
        result["error"] = traceback.format_exc().splitlines()[-1]
        unreal.log_warning("[tir] plugin glue: %s" % traceback.format_exc())
    if ti is not None:
        result["log"] = list(ti.LOG)
    _write(out_path, result)


def _landscape(path):
    land = unreal.find_object(None, path)
    if land is None:
        raise RuntimeError("landscape %s not found" % path)
    return land


def choose_material(out_path, layer_folder, land_path, sidecar, push_folder, save_assets):
    """tir_import.choose_material for the plugin: {material: path or None, warnings: [...]}."""
    def go(ti):
        with open(sidecar) as fh:
            meta = ti.world_meta(json.load(fh))
        layers = meta["ue"].get("layers") or []
        mat, warnings = ti.choose_material(_landscape(land_path), meta, layers, push_folder)
        return {"material": mat.get_path_name() if mat is not None else None, "warnings": list(warnings)}
    _run(out_path, layer_folder, save_assets, go)


def apply_splines(out_path, layer_folder, land_path, sidecar, push_folder, save_assets):
    """tir_import.apply_splines for the plugin: {splines: [names], warnings: [...]}."""
    def go(ti):
        with open(sidecar) as fh:
            meta = ti.world_meta(json.load(fh))
        made, warnings = ti.step("drawn paths as splines", lambda: ti.apply_splines(
            _landscape(land_path), meta, push_folder), ([], ["drawn paths were not sent as splines"]))
        return {"splines": list(made), "warnings": list(warnings)}
    _run(out_path, layer_folder, save_assets, go)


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
