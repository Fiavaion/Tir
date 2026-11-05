# Live check of the Tir Bridge editor plugin with its watcher ON (scripts/ue-plugin-test.ps1, editor started with
# -ExecCmds so it keeps ticking; this script quits it). Stages, driven from the editor tick:
#  1. Load a level with a Landscape. The plugin must be watching and keep <bridge root>/tir-plugin.json fresh;
#     tir_bridge.py (from TIR_BRIDGE_SRC) started on the same folder must stand aside.
#  2. Write live-ready.json {"stage": 1}; the test script pushes Rolling Hills; wait for the plugin's ack.
#  3. Write {"stage": 2}; the test script pushes the same terrain with foliage; wait for the ack and for PCG to
#     finish, then: instanced-mesh instances per layer == instances.bin per layer; sampled instances sit where
#     docs/foliage/format.md puts them, on the ground (and not on the ground mirrored north-south), facing the way
#     Tir's yaw says (Unreal Yaw = +yaw_deg; the mirrored sign must not fit).
#  4. Swap the conifer mesh in TirFoliageLayers (an artist's choice), Rebuild foliage, push the same bundle again:
#     the choice survives and the instances use it; counts still match.
#  5. Save the level under /Game/TirScratch and write live-check.json.
import json
import math
import os
import struct
import sys
import time

import unreal

root = os.environ["TIR_BRIDGE_DIR"]
folder = os.path.join(root, "Tir")
save_map = os.environ.get("TIR_SAVE_MAP")
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
lib = unreal.TirBridgeLibrary
out = {"ok": False, "checks": {}}
st = {"phase": "load", "t": time.time(), "handle": None}
checks = out["checks"]


def log(msg):
    unreal.log("TIRLIVE " + str(msg))


def read(path):
    try:
        with open(path) as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return None


def signal(stage):
    tmp = os.path.join(root, "live-ready.json.tmp")
    with open(tmp, "w") as fh:
        json.dump({"stage": stage}, fh)
    os.replace(tmp, os.path.join(root, "live-ready.json"))
    log("ready for push %d" % stage)


def landscape():
    import tir_import
    return [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]


def status():
    return json.loads(lib.foliage_status())


def read_instances(path):
    with open(path, "rb") as fh:
        data = fh.read()
    assert data[:8] == b"TIRFOL01"
    n = struct.unpack("<Q", data[8:16])[0]
    return [struct.unpack("<fffffI", data[16 + 24 * i:40 + 24 * i]) for i in range(n)]


def ground(world, x, y):
    hit = unreal.SystemLibrary.line_trace_single(world, unreal.Vector(x, y, 1.0e7), unreal.Vector(x, y, -1.0e7),
                                                 unreal.TraceTypeQuery.TRACE_TYPE_QUERY1, False, [],
                                                 unreal.DrawDebugTrace.NONE, True)
    hit = hit[0] if isinstance(hit, tuple) else hit
    t = hit.to_tuple()
    return t[4].z if t[0] else None


def volume(label):
    for a in unreal.get_editor_subsystem(unreal.EditorActorSubsystem).get_all_level_actors():
        if isinstance(a, unreal.PCGVolume) and a.get_actor_label() == label:
            return a
    return None


def isms(label):
    v = volume(label)
    return v.get_components_by_class(unreal.InstancedStaticMeshComponent) if v else []


def check_placement(bundle, manifest, instances):
    """Sampled instances against docs/foliage/format.md: position (and ground), yaw sign."""
    import tir_import
    land = landscape()
    world = tir_import.get_world()
    cx, cy = tir_import.terrain_corner(land)
    ox, oy = manifest["extent"]["origin_m"]
    sx, sy = manifest["extent"]["size_m"]
    nx, ny = manifest["height_res"]
    s = float((manifest.get("ue") or {}).get("scale", 1.0))
    lm = lambda rel, span, n: (rel / span * n - 0.5) / (n - 1) * span
    place = lambda x, y: (cx + lm(x - ox, sx, nx) * 100 * s, cy + lm(y - oy, sy, ny) * 100 * s)
    names = {l["index"]: l["name"] for l in manifest["layers"]}
    res = {"near": 0, "far": 0, "yaw_plus": 0, "yaw_minus": 0, "sampled": 0, "ground_diff_m": [], "mirror_diff_m": []}
    for layer, name in names.items():
        mine = [r for r in instances if r[5] == layer]
        step = max(1, len(mine) // 25)
        placed = []
        for c in isms("TirFoliage " + name):
            for i in range(c.get_instance_count()):
                placed.append(c.get_instance_transform(i, True))
        for r in mine[::step][:25]:
            x, y, z, yaw, scale = r[:5]
            ex, ey = place(x, y)
            res["sampled"] += 1
            best = min(placed, key=lambda t: (t.translation.x - ex) ** 2 + (t.translation.y - ey) ** 2) if placed else None
            if best is None:
                continue
            d = math.hypot(best.translation.x - ex, best.translation.y - ey)
            res["near" if d < 5.0 and abs(best.translation.z - z * 100 * s) < 5.0 else "far"] += 1
            # Tir's direction (cos, sin) through the same x->X, y->Y map, against the instance's forward axis.
            dx, dy = math.cos(math.radians(yaw)) * nx / (nx - 1), math.sin(math.radians(yaw)) * ny / (ny - 1)
            want = math.degrees(math.atan2(dy, dx))
            got = best.rotation.rotator().yaw
            diff = lambda a, b: abs((a - b + 180.0) % 360.0 - 180.0)
            res["yaw_plus"] += diff(got, want) < 1.0
            res["yaw_minus"] += diff(got, -want) < 1.0 and diff(want, -want) > 2.0
            g = ground(world, ex, ey)
            mx, my = place(x, oy + sy - (y - oy))
            gm = ground(world, mx, my)
            if g is not None and gm is not None:
                res["ground_diff_m"].append(abs(g - z * 100 * s) / 100.0)
                res["mirror_diff_m"].append(abs(gm - z * 100 * s) / 100.0)
    med = lambda v: sorted(v)[len(v) // 2] if v else None
    res["ground_median_m"], res["mirror_median_m"] = med(res["ground_diff_m"]), med(res["mirror_diff_m"])
    del res["ground_diff_m"], res["mirror_diff_m"]
    return res


def counts_match(bundle_dir):
    manifest = read(os.path.join(bundle_dir, "foliage.json"))
    instances = read_instances(os.path.join(bundle_dir, "instances.bin"))
    got = status()["layers"]
    per = {}
    for l in manifest["layers"]:
        want = sum(1 for r in instances if r[5] == l["index"])
        have = got.get("TirFoliage " + l["name"], {}).get("instances")
        per[l["name"]] = {"instances_bin": want, "ism": have}
    return all(v["instances_bin"] == v["ism"] and v["ism"] for v in per.values()), per, manifest, instances


def tick(_dt):
    # Some editor calls (saving, PCG cleanup) pump Slate, which would run this callback again from inside step().
    if st.get("busy"):
        return
    st["busy"] = True
    try:
        step()
    except Exception:
        import traceback
        out["error"] = traceback.format_exc()
        log("failed: %s" % out["error"])
        finish()
    finally:
        st["busy"] = False


def wait(cond, what, timeout=600.0):
    if cond():
        return True
    if time.time() - st["t"] > timeout:
        raise RuntimeError("timed out waiting for " + what)
    return False


def go(phase):
    st["phase"], st["t"] = phase, time.time()
    log("phase " + phase)


def step():
    p = st["phase"]
    if p == "load":
        les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
        log("load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
        checks["plugin watching"] = bool(lib.is_watching())
        sys.path.insert(0, os.environ["TIR_BRIDGE_SRC"])
        import tir_bridge
        st["tb"] = tir_bridge
        os.makedirs(folder, exist_ok=True)
        tir_bridge.start(folder)
        go("flag")
    elif p == "flag":
        if not wait(lambda: time.time() - st["t"] > 8.0, "the flag"):
            return
        flag = read(os.path.join(root, "tir-plugin.json")) or {}
        checks["flag fresh and active"] = flag.get("active") is True and abs(time.time() - flag.get("time", 0)) < 15
        tb = st["tb"]
        checks["tir_bridge.py stands aside"] = bool(tb.plugin_active(folder)) and tb.STATE.get("plugin_noted") is True
        tb.stop()
        signal(1)
        go("ack1")
    elif p == "ack1":
        if not wait(lambda: (read(os.path.join(folder, "ack.json")) or {}).get("seq") == 1, "ack 1"):
            return
        ack = read(os.path.join(folder, "ack.json"))
        out["ack1"] = ack
        # Only the plugin's acks carry "foliage"; tir_bridge.py's do not.
        checks["push 1 acked ok by the plugin"] = ack.get("ok") is True and "foliage" in ack
        signal(2)
        go("ack2")
    elif p == "ack2":
        if not wait(lambda: (read(os.path.join(folder, "ack.json")) or {}).get("seq") == 2, "ack 2"):
            return
        ack = read(os.path.join(folder, "ack.json"))
        out["ack2"] = ack
        checks["push 2 acked ok with foliage"] = ack.get("ok") is True and len(ack.get("foliage", [])) == 2
        go("generate")
    elif p == "generate":
        latest = read(os.path.join(folder, "latest.json"))
        st["bundle"] = os.path.dirname(os.path.join(folder, latest["foliage"]))
        if not wait(lambda: not status()["generating"] and counts_match(st["bundle"])[0], "PCG generation", 300.0):
            return
        ok, per, manifest, instances = counts_match(st["bundle"])
        out["counts"] = per
        checks["ISM instances per layer == instances.bin"] = ok
        place = check_placement(st["bundle"], manifest, instances)
        out["placement"] = place
        checks["instances where the format puts them"] = place["sampled"] > 0 and place["near"] == place["sampled"]
        # The landscape keeps only its own vertices (fewer than the push), so the ground is close, not exact; the
        # same instances mirrored north-south must land well off the ground on this asymmetric terrain.
        checks["on the ground, not mirrored"] = (place["ground_median_m"] is not None and place["ground_median_m"] < 10.0
                                                 and place["mirror_median_m"] > 2.0 * max(place["ground_median_m"], 1.0))
        checks["yaw = +yaw_deg (and not -yaw_deg)"] = place["yaw_plus"] == place["near"] and place["yaw_minus"] < place["near"]
        # An artist's mesh choice: the conifer kind becomes the engine cone.
        asset = unreal.EditorAssetLibrary.load_asset("/Game/Tir/Foliage/TirFoliageLayers")
        cone = unreal.EditorAssetLibrary.load_asset("/Engine/BasicShapes/Cone")
        kinds = asset.get_editor_property("kinds")
        kinds["conifer"] = unreal.TirFoliageMeshList(meshes=[unreal.TirFoliageMesh(mesh=cone, weight=1)])
        asset.set_editor_property("kinds", kinds)
        unreal.EditorAssetLibrary.save_loaded_asset(asset, False)
        out["rebuilt"] = lib.rebuild_foliage()
        go("rebuild")
    elif p == "rebuild":
        cone = lambda: bool(isms("TirFoliage Pines")) and all(
            c.get_editor_property("static_mesh").get_path_name().startswith("/Engine/BasicShapes/Cone")
            for c in isms("TirFoliage Pines"))
        # Generation is scheduled, not immediate: wait for the cone to show (or give up after two minutes).
        if not cone() and time.time() - st["t"] < 120.0:
            return
        checks["rebuild uses the artist's mesh"] = cone() and not status()["generating"]
        out["repush"] = json.loads(lib.process_push(folder, True) or "null")
        go("repush")
    elif p == "repush":
        if not wait(lambda: time.time() - st["t"] > 2.0 and not status()["generating"], "the re-push", 300.0):
            return
        asset = unreal.EditorAssetLibrary.load_asset("/Game/Tir/Foliage/TirFoliageLayers")
        conifer = asset.get_editor_property("kinds")["conifer"].get_editor_property("meshes")
        checks["re-push keeps the artist's mesh choice"] = (
            len(conifer) == 1 and conifer[0].get_editor_property("mesh").get_path_name().startswith("/Engine/BasicShapes/Cone")
            and all(c.get_editor_property("static_mesh").get_path_name().startswith("/Engine/BasicShapes/Cone")
                    for c in isms("TirFoliage Pines")))
        ok, per, _, _ = counts_match(st["bundle"])
        checks["counts still match after the re-push"] = ok
        out["counts_after_repush"] = per
        densities = unreal.EditorAssetLibrary.list_assets("/Game/Tir/Foliage/Density", False, False)
        checks["density maps imported"] = len(densities) == 2
        if save_map:
            import tir_import
            # Saved at the end of the frame when called from a tick; checked by its file in the next phase.
            unreal.EditorLoadingAndSavingUtils.save_map(tir_import.get_world(), save_map)
            go("saved")
        else:
            finish()
    elif p == "saved":
        umap = os.path.join(unreal.Paths.convert_relative_path_to_full(unreal.Paths.project_content_dir()),
                            save_map[len("/Game/"):] + ".umap")
        if not os.path.isfile(umap) and time.time() - st["t"] < 60.0:
            return
        checks["level saved"] = os.path.isfile(umap)
        finish()


def finish():
    if st.get("done"):
        return
    st["done"] = True
    out["ok"] = bool(checks) and all(checks.values()) and "error" not in out
    with open(os.path.join(root, "live-check.json"), "w") as fh:
        json.dump(out, fh, indent=1)
    log("check ok=%s %s" % (out["ok"], json.dumps(checks)))
    if st["handle"] is not None:
        unreal.unregister_slate_post_tick_callback(st["handle"])
    unreal.SystemLibrary.quit_editor()


st["handle"] = unreal.register_slate_post_tick_callback(tick)
