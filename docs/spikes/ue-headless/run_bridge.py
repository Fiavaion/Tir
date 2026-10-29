# Headless check of the live bridge: load a level with a Landscape, process the latest push in
# the bridge folder given by TIR_BRIDGE (fitting the landscape), and leave ack.json behind.
# Then read the material layers back from the landscape and compare them with the pushed
# weightmaps; the verdict goes to layer-check.json.
import os, sys, json, struct, zlib
import unreal
folder = os.environ["TIR_BRIDGE"]
unreal.log("TIRBR loading level")
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
unreal.log("TIRBR load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
sys.path.insert(0, folder)
import tir_bridge
import tir_import
tir_import.SAVE_ASSETS = False  # leave the probe project's Content untouched
ack = tir_bridge.process_once(folder, force=True)
unreal.log("TIRBR ack: %s" % json.dumps(ack))
# A second push in the same session reuses the layer infos, material and target layers.
again = tir_bridge.process_once(folder, force=True)
unreal.log("TIRBR ack again: ok=%s paint_layers=%s" % (again.get("ok"), again.get("paint_layers")))
if again.get("paint_layers") != ack.get("paint_layers") or not again.get("ok"):
    ack = again


def png8(path):
    """8-bit greyscale PNG -> (w, h, rows of bytes). Pure Python, no filters skipped."""
    d = open(path, "rb").read()
    pos, idat, w, h = 8, b"", 0, 0
    while pos < len(d):
        ln = struct.unpack(">I", d[pos:pos + 4])[0]
        typ, body = d[pos + 4:pos + 8], d[pos + 8:pos + 8 + ln]
        if typ == b"IHDR":
            w, h = struct.unpack(">II", body[:8])
        elif typ == b"IDAT":
            idat += body
        pos += 12 + ln
    raw, rows, prev = zlib.decompress(idat), [], bytearray(w)
    for y in range(h):
        f, line = raw[y * (w + 1)], bytearray(raw[y * (w + 1) + 1:(y + 1) * (w + 1)])
        for i in range(w):
            a = line[i - 1] if i else 0
            b = prev[i]
            c = prev[i - 1] if i else 0
            if f == 1:
                line[i] = (line[i] + a) & 255
            elif f == 2:
                line[i] = (line[i] + b) & 255
            elif f == 3:
                line[i] = (line[i] + (a + b) // 2) & 255
            elif f == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else (b if pb <= pc else c))) & 255
        rows.append(line)
        prev = line
    return w, h, rows


check = {"ok": False, "layers": {}}
try:
    latest = json.load(open(os.path.join(folder, "latest.json")))
    sidecar = os.path.join(folder, latest["sidecar"])
    meta = json.load(open(sidecar))
    layers = meta["ue"].get("layers") or []
    land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
    n = 5
    got = tir_import.sample_paint_layers(land, meta, [l["name"] for l in layers], n)
    good = bool(layers) and sorted(ack.get("paint_layers", [])) == sorted(l["name"] for l in layers)
    for l in layers:
        w, h, rows = png8(os.path.join(os.path.dirname(sidecar), l["file"]))
        want = [rows[min(h - 1, int((j + 0.5) / n * h))][min(w - 1, int((i + 0.5) / n * w))] / 255.0
                for j in range(n) for i in range(n)]
        diff = sum(abs(a - b) for a, b in zip(want, got[l["name"]])) / len(want)
        # Where the weightmap says "mostly this layer", Unreal must show mostly this layer too.
        strong = [g for a, g in zip(want, got[l["name"]]) if a > 0.7]
        held = all(g > 0.4 for g in strong)
        check["layers"][l["name"]] = {"mean_abs_diff": round(diff, 3), "max_got": max(got[l["name"]]),
                                      "strong_cells": len(strong), "strong_held": held}
        unreal.log("TIRBR layer %s: png %s" % (l["name"], [round(v, 2) for v in want]))
        unreal.log("TIRBR layer %s: ue  %s" % (l["name"], got[l["name"]]))
        good = good and diff < 0.2 and held
    check["ok"] = good and any(v["max_got"] > 0 for v in check["layers"].values())
    check["target_layers"] = [str(x) for x in land.get_target_layer_names()]
    mat = land.get_editor_property("landscape_material")
    check["material"] = mat.get_path_name() if mat else None
except Exception:
    import traceback
    check["error"] = traceback.format_exc().splitlines()[-1]
    unreal.log("TIRBR layer check failed: %s" % traceback.format_exc())
with open(os.path.join(folder, "layer-check.json"), "w") as fh:
    json.dump(check, fh, indent=1)
unreal.log("TIRBR layer check: %s" % json.dumps(check))
pull = tir_bridge.process_pull(folder, force=True)
unreal.log("TIRBR pull: %s" % json.dumps(pull))
unreal.log("TIRBR done")
