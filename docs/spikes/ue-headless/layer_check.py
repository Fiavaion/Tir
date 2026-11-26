# Compare the material layers on the landscape with the weightmaps of the latest push in a bridge
# folder. Used by run_bridge.py (right after the push) and run_reload.py (after reopening the level).
import os, json, struct, zlib
import unreal
import tir_import


def png8(path):
    """8-bit greyscale PNG -> (w, h, rows of bytes). Pure Python."""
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


def heights(folder, n=5):
    """Ground height (m) on an n x n grid over the pushed terrain, by line traces against the landscape's
    collision: CPU data saved with the level, so it reads the same before saving and after reopening."""
    latest = json.load(open(os.path.join(folder, "latest.json")))
    meta = tir_import.world_meta(json.load(open(tir_import.inside(folder, latest["sidecar"]))))
    land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
    world = tir_import.get_world()
    ext_cm = [float(v) * 100.0 for v in meta["extent"]["size_m"]]
    x0, y0 = tir_import.terrain_corner(land)
    out = []
    for j in range(n):
        for i in range(n):
            x, y = x0 + (i + 0.5) / n * ext_cm[0], y0 + (j + 0.5) / n * ext_cm[1]
            hit = unreal.SystemLibrary.line_trace_single(
                world, unreal.Vector(x, y, 1.0e7), unreal.Vector(x, y, -1.0e7),
                unreal.TraceTypeQuery.TRACE_TYPE_QUERY1, False, [], unreal.DrawDebugTrace.NONE, True)
            hit = hit[0] if isinstance(hit, tuple) else hit
            ok = hit is not None and hit.to_tuple()[0]
            out.append(round(hit.to_tuple()[4].z / 100.0, 1) if ok else None)
    return out


def check(folder, expected_names=None, tag="TIRBR"):
    """{ok, layers: {name: stats}, target_layers, material}. ok needs every layer within 0.2 mean absolute
    difference, cells the weightmap calls "mostly this layer" (> 0.7) above 0.4 when there are at least three, any layer with weight in its
    weightmap (> 0.05 at a sample) reading some weight back, and some weight somewhere."""
    out = {"ok": False, "layers": {}}
    try:
        latest = json.load(open(os.path.join(folder, "latest.json")))
        sidecar = tir_import.inside(folder, latest["sidecar"])
        meta = json.load(open(sidecar))
        layers = meta["ue"].get("layers") or []
        land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
        n = 5
        got = tir_import.sample_paint_layers(land, meta, [l["name"] for l in layers], n)
        good = bool(layers)
        if expected_names is not None:
            good = good and sorted(expected_names) == sorted(l["name"] for l in layers)
        for l in layers:
            w, h, rows = png8(tir_import.inside(os.path.dirname(sidecar), l["file"]))
            want = [rows[min(h - 1, int((j + 0.5) / n * h))][min(w - 1, int((i + 0.5) / n * w))] / 255.0
                    for j in range(n) for i in range(n)]
            diff = sum(abs(a - b) for a, b in zip(want, got[l["name"]])) / len(want)
            strong = [g for a, g in zip(want, got[l["name"]]) if a > 0.7]
            # A thin layer (a one-cell river line in Flow) can have a lone strong sample that the editor's
            # coarser landscape averages down; only a layer with a few strong samples must hold them.
            held = len(strong) < 3 or all(g > 0.4 for g in strong)
            # A layer that reads all zero where its weightmap has weight never arrived. Thin mask layers
            # (Flow, Deposit) stay under the mean-difference bar even then, so check it on its own.
            arrived = max(got[l["name"]]) > 0 or max(want) <= 0.05
            out["layers"][l["name"]] = {"mean_abs_diff": round(diff, 3), "max_got": max(got[l["name"]]),
                                        "strong_cells": len(strong), "strong_held": held, "arrived": arrived}
            unreal.log("%s layer %s: png %s" % (tag, l["name"], [round(v, 2) for v in want]))
            unreal.log("%s layer %s: ue  %s" % (tag, l["name"], got[l["name"]]))
            good = good and diff < 0.2 and held and arrived
        out["ok"] = good and any(v["max_got"] > 0 for v in out["layers"].values())
        out["target_layers"] = [str(x) for x in land.get_target_layer_names()]
        mat = land.get_editor_property("landscape_material")
        out["material"] = mat.get_path_name() if mat else None
    except Exception:
        import traceback
        out["error"] = traceback.format_exc().splitlines()[-1]
        unreal.log("%s layer check failed: %s" % (tag, traceback.format_exc()))
    return out
