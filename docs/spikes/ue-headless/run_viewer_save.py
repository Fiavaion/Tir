# Build a level to look at: import the latest push in TIR_BRIDGE onto the PCG sample level's landscape (fitted,
# textured material, paint layers), add a camera and a PlayerStart looking at the gorge, put the sun at a
# daylight angle, and save it all as TIR_SAVE_MAP. Run with -ExecutePythonScript in the viewer project.
# Writes viewer-save.json next to the push. Retries the import once when a paint layer did not arrive
# (a weight texture merged before it had mips paints nothing; seen with a warm DDC).
import os, sys, json
import unreal
folder = os.environ["TIR_BRIDGE"]
save_map = os.environ["TIR_SAVE_MAP"]
sys.path.insert(0, folder)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tir_bridge
import tir_import
import layer_check

L = lambda s: unreal.log("TIRVW " + str(s))
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
L("load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
tir_import.SAVE_ASSETS = True
out = {"tries": []}
for attempt in range(3):
    ack = tir_bridge.process_once(folder, force=True)
    tir_import.finish_compiling()
    land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
    land.force_layers_full_update()
    check = layer_check.check(folder, ack.get("paint_layers", []), tag="TIRVW")
    # A layer that reads all zero where its weightmap has weight never arrived (layer_check alone lets the
    # Flow/Deposit masks through: they have no "mostly this layer" cells on its 5 x 5 grid).
    missing = [n for n, v in check["layers"].items() if v["max_got"] == 0 and v["mean_abs_diff"] > 0.01]
    layers_ok = check["ok"] and not missing
    out["tries"].append({"ack_ok": ack.get("ok"), "layers_ok": layers_ok, "missing": missing,
                         "max_weight": {k: v["max_got"] for k, v in check["layers"].items()}})
    L("import %d: ack ok=%s layers ok=%s missing=%s" % (attempt + 1, ack.get("ok"), layers_ok, missing))
    if ack.get("ok") and layers_ok:
        break
out["ack"] = ack
latest = json.load(open(os.path.join(folder, "latest.json")))
meta = json.load(open(tir_import.inside(folder, latest["sidecar"])))
size = [float(v) * 100.0 for v in meta["extent"]["size_m"]]
lo, hi = float(meta["height_min_m"]) * 100.0, float(meta["height_max_m"]) * 100.0
x0, y0 = tir_import.terrain_corner(land)
world = tir_import.get_world()


def ground(x, y):
    hit = unreal.SystemLibrary.line_trace_single(
        world, unreal.Vector(x, y, 1.0e7), unreal.Vector(x, y, -1.0e7),
        unreal.TraceTypeQuery.TRACE_TYPE_QUERY1, False, [], unreal.DrawDebugTrace.NONE, True)
    hit = hit[0] if isinstance(hit, tuple) else hit
    t = hit.to_tuple() if hit is not None else None
    return t[4].z if t and t[0] else (lo + hi) / 2.0


# Look at the rockiest part of the middle of the terrain (the gorge walls), from 1 km away and 450 m up.
w, h, rows = layer_check.png8(os.path.join(os.path.dirname(tir_import.inside(folder, latest["sidecar"])),
                                           "terrain.layer-Rock.png"))
best, spot, r = -1, (w // 2, h // 2), max(4, w // 40)
for j in range(h // 4, 3 * h // 4, r):
    for i in range(w // 4, 3 * w // 4, r):
        s = sum(rows[j + dj][i + di] for dj in range(-r, r + 1, r) for di in range(-r, r + 1, r))
        if s > best:
            best, spot = s, (i, j)
tx, ty = x0 + (spot[0] + 0.5) / w * size[0], y0 + (spot[1] + 0.5) / h * size[1]
target = unreal.Vector(tx, ty, ground(tx, ty))
eye = unreal.Vector(tx - 70000.0, ty - 70000.0, 0.0)
eye.z = max(target.z, ground(eye.x, eye.y)) + 45000.0
rot = unreal.MathLibrary.find_look_at_rotation(eye, target)
cam = eas.spawn_actor_from_class(unreal.CameraActor, eye, rot)
cam.set_actor_label("Tir Gorge View")
start = eas.spawn_actor_from_class(unreal.PlayerStart, eye, rot)
start.set_actor_label("Tir PlayerStart")
unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).set_level_viewport_camera_info(eye, rot)
out["camera"] = {"eye_m": [round(eye.x / 100), round(eye.y / 100), round(eye.z / 100)],
                 "target_m": [round(target.x / 100), round(target.y / 100), round(target.z / 100)]}
for a in eas.get_all_level_actors():
    if isinstance(a, unreal.DirectionalLight):
        a.set_actor_rotation(unreal.Rotator(roll=0.0, pitch=-40.0, yaw=-60.0), False)
        out["sun"] = "pitch -40, yaw -60 (was the sample level's -27)"
L("save_map %s -> %s" % (save_map, unreal.EditorLoadingAndSavingUtils.save_map(world, save_map)))
# Save only this project's /Game content. Never save_dirty_packages: the level came from the PCG plugin's sample
# (/PCG/SampleContent/SimpleForest), and saving it would overwrite the engine's copy for every project.
L("save /Game -> %s" % unreal.EditorAssetLibrary.save_directory("/Game/", True, True))
mat = land.get_editor_property("landscape_material")
out["landscape_material"] = mat.get_path_name() if mat else None
out["ok"] = bool(ack.get("ok")) and out["tries"][-1]["layers_ok"]
with open(os.path.join(folder, "viewer-save.json"), "w") as fh:
    json.dump(out, fh, indent=1)
L("result: %s" % json.dumps(out))
L("done")
