# Live check of the Tir Bridge editor plugin with its watcher ON (scripts/ue-plugin-test.ps1, editor started with
# -ExecCmds so it keeps ticking; this script quits it). Stages, driven from the editor tick:
#  1. Load a level with a Landscape. The plugin must be watching and keep <bridge root>/tir-plugin.json fresh;
#     tir_bridge.py (from TIR_BRIDGE_SRC) started on the same folder must stand aside. A PCG volume tagged as an
#     older push's foliage is put in the level, and the set-up /Game/Tir/TirSetup gets a guessed broadleaf slot only.
#  2. Push 1: Rolling Hills (its Foliage Scatter plants the Surface Colour's woods: Conifers, Broadleaves). Both layers have no
#     chosen meshes (one empty, one a guess): they are left out, named in the ack's foliage_empty and its warnings,
#     their points are kept, the old PCG volume is gone, and no placeholder meshes exist. Then the conifer, broadleaf
#     and rocks slots are filled; Rebuild foliage (with the push folder moved away) and a re-push place the woods from
#     those slots: counts == instances.bin, placement, and the conifer mesh picked by weight (3:1).
#  3. Push 2: the same terrain with a Foliage Scatter (make_foliage_project.py: Pines conifer, Boulders rocks): the
#     woods actors go; counts; sampled instances where docs/foliage/format.md puts them, sunk as the slot says (a
#     sized rock from its bounds bottom), on the ground (and not on the ground mirrored north-south), facing Tir's
#     yaw (Unreal Yaw = +yaw_deg; the mirrored sign must not fit); rocks sized from their bounds within the slot's range and tilted at most its angle. An
#     artist's mesh for the Pines layer: Rebuild foliage uses it, a re-push keeps it. Density maps, Pull to Tir and
#     the Python bridge toggle.
#  4. Push 3 through tir_bridge.py (no foliage). Push 4: Pines only (plugin again): Boulders' actor goes; Pines as a
#     skinned asset from the engine's content when one is found (instanced skinned mesh component), else untested.
#  5. Push 5 at Size in Unreal 0.5: counts and placement. Then a second landscape in the level, pushed the same layers
#     (Pines, Boulders): each landscape keeps its own points (TirPoints_<landscape key>_<layer>) and actors through a
#     push to it, a Rebuild and a push to the other. Save the level under /Game/TirScratch; live-check.json.
# Foliage actors and points are per landscape: "TirFoliage <layer> (<landscape label>)", tagged
# TirFoliageLayer:<landscape key>/<layer>, the key as in MI_Tir_<key>. An actor of an older push (tagged by layer
# alone) goes with the first push.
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
eal = unreal.EditorAssetLibrary
out = {"ok": False, "checks": {}, "untested": []}
st = {"phase": "load", "t": time.time(), "handle": None}
checks = out["checks"]
# Skeletal meshes of the engine (and plugins on by default); the first that loads is the skinned test asset.
SKINNED_CANDIDATES = ["/Engine/EngineMeshes/SkeletalCube", "/AnimatorKit/Meshes/SKM_PhysCube"]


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
    """The level's own landscape (the one every push goes to unless it names another)."""
    if st.get("land_a") is None:
        import tir_import
        st["land_a"] = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
    return st["land_a"]


def land_key(land):
    """The plugin's landscape key: what MI_Tir_<key> carries (label, 6 hex of the actor path's sha1)."""
    import tir_import
    return tir_import.instance_name(land)[len("MI_Tir_"):]


def lab(name, land=None):
    """The label of a layer's foliage actor for a landscape (the level's own by default)."""
    return "TirFoliage %s (%s)" % (name, (land or landscape()).get_actor_label())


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


def actor(label):
    for a in unreal.get_editor_subsystem(unreal.EditorActorSubsystem).get_all_level_actors():
        if a.get_actor_label() == label:
            return a
    return None


def comps(label):
    a = actor(label)
    if not a:
        return []
    return (list(a.get_components_by_class(unreal.InstancedStaticMeshComponent))
            + list(a.get_components_by_class(unreal.InstancedSkinnedMeshComponent)))


def comp_mesh(c):
    if isinstance(c, unreal.InstancedSkinnedMeshComponent):
        return c.get_editor_property("skinned_asset")
    return c.get_editor_property("static_mesh")


def mesh_size(m):
    """The mesh's own bounds size (cm), as the plugin sizes it: static bounding box, skeletal imported bounds."""
    if isinstance(m, unreal.StaticMesh):
        b = m.get_bounding_box()
        return (b.max.x - b.min.x, b.max.y - b.min.y, b.max.z - b.min.z)
    e = m.get_imported_bounds().box_extent
    return (2 * e.x, 2 * e.y, 2 * e.z)


def mesh_bottom(m):
    """The mesh's own bounds bottom (cm below its pivot is negative), as the plugin reads it."""
    if isinstance(m, unreal.StaticMesh):
        return m.get_bounding_box().min.z
    b = m.get_imported_bounds()
    return b.origin.z - b.box_extent.z


def transforms(c):
    # Through the plugin: a skinned component's instance ids do not survive Python's conversion.
    return list(lib.foliage_instance_transforms(c))


def setup():
    return lib.get_setup(True)


def slot(meshes, size=(0.0, 0.0), sink=0.0, frac=0.0, tilt=0.0, guess=False):
    return unreal.TirFoliageSlot(meshes=[unreal.TirFoliageMesh(mesh=m, weight=w) for m, w in meshes], guess=guess,
                                 size_m=unreal.Vector2D(size[0], size[1]), sink_m=sink, sink_fraction=frac, tilt_deg=tilt)


def set_slot(which, key, value):
    s = setup()
    m = s.get_editor_property(which)
    m[key] = value
    s.set_editor_property(which, m)
    eal.save_loaded_asset(s, False)


def slot_for(name, kind):
    s = setup()
    for which, key in (("layers", name), ("kinds", kind)):
        m = s.get_editor_property(which)
        if key in m and any(x.get_editor_property("mesh") for x in m[key].get_editor_property("meshes")):
            return m[key]
    return None


def mesh_paths(label):
    return sorted({comp_mesh(c).get_path_name() for c in comps(label) if comp_mesh(c)})


def check_placement(manifest, instances):
    """Sampled instances against docs/foliage/format.md and their slot: position, sunk z, size, tilt, yaw sign."""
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
    res = {"near": 0, "far": 0, "yaw_plus": 0, "yaw_minus": 0, "sampled": 0, "size_ok": 0, "tilt_ok": 0,
           "ground_diff_m": [], "mirror_diff_m": []}
    for l in manifest["layers"]:
        name = l["name"]
        sl = slot_for(name, l["kind"])
        if sl is None:
            continue
        size = sl.get_editor_property("size_m")
        lo, hi = (size.x if size.x > 0 else size.y), (size.y if size.y > 0 else size.x)
        sink, frac, tilt = sl.get_editor_property("sink_m"), sl.get_editor_property("sink_fraction"), sl.get_editor_property("tilt_deg")
        mine = [r for r in instances if r[5] == l["index"]]
        step = max(1, len(mine) // 25)
        placed = []
        for c in comps(lab(name)):
            ms = mesh_size(comp_mesh(c))
            bottom = mesh_bottom(comp_mesh(c))
            placed += [(t, ms, bottom) for t in transforms(c)]
        for r in mine[::step][:25]:
            x, y, z, yaw, scale = r[:5]
            ex, ey = place(x, y)
            res["sampled"] += 1
            best = min(placed, key=lambda p: (p[0].translation.x - ex) ** 2 + (p[0].translation.y - ey) ** 2) if placed else None
            if best is None:
                continue
            t, ms, bottom = best
            k = t.scale3d.x
            # A sized slot (rocks) stands the mesh's bounds bottom on the ground first (the engine Sphere's pivot is
            # its centre, so it is lifted by its radius); unsized meshes stand on their pivot.
            lift = -bottom * k if hi > 0 else 0.0
            ez = z * 100 * s + lift - sink * 100 * s * scale - frac * ms[2] * k
            d = math.hypot(t.translation.x - ex, t.translation.y - ey)
            near = d < 5.0 and abs(t.translation.z - ez) < 5.0
            res["near" if near else "far"] += 1
            if not near:
                res.setdefault("far_by_layer", {}).setdefault(name, []).append([round(d, 1), round(t.translation.z - ez, 1)])
            # Size: a sized slot fits the largest horizontal extent in [lo, hi] x Tir's scale, else native x scale.
            base = s * scale
            if hi > 0:
                metres = max(ms[0], ms[1]) * k / (100.0 * base)
                res["size_ok"] += lo - 1e-3 <= metres <= hi + 1e-3
            else:
                res["size_ok"] += abs(k - base) <= 1e-4 * base
            q = t.rotation  # the up axis's z after the rotation: 1 - 2 (x^2 + y^2)
            up_z = 1.0 - 2.0 * (q.x * q.x + q.y * q.y)
            res["tilt_ok"] += math.degrees(math.acos(max(-1.0, min(1.0, up_z)))) <= tilt + 0.1
            # Tir's direction (cos, sin) through the same x->X, y->Y map, against the instance's heading.
            dx, dy = math.cos(math.radians(yaw)) * nx / (nx - 1), math.sin(math.radians(yaw)) * ny / (ny - 1)
            want = math.degrees(math.atan2(dy, dx))
            got = t.rotation.rotator().yaw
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


def placement_ok(place):
    return (place["sampled"] > 0 and place["near"] == place["sampled"] and place["size_ok"] == place["sampled"]
            and place["tilt_ok"] == place["sampled"] and place["yaw_plus"] == place["near"]
            and place["yaw_minus"] < place["near"])


def ground_ok(place):
    # The landscape keeps only its own vertices (fewer than the push), so the ground is close, not exact; the same
    # instances mirrored north-south must land well off the ground on this asymmetric terrain.
    return (place["ground_median_m"] is not None and place["ground_median_m"] < 10.0
            and place["mirror_median_m"] > 2.0 * max(place["ground_median_m"], 1.0))


def bundle_of_latest():
    latest = read(os.path.join(folder, "latest.json"))
    return os.path.dirname(os.path.join(folder, latest["foliage"]))


def counts_match(bundle_dir, layers=None, land=None):
    manifest = read(os.path.join(bundle_dir, "foliage.json"))
    instances = read_instances(os.path.join(bundle_dir, "instances.bin"))
    got = status()["layers"]
    per = {}
    for l in manifest["layers"]:
        if layers is not None and l["name"] not in layers:
            continue
        want = sum(1 for r in instances if r[5] == l["index"])
        have = got.get(lab(l["name"], land), {}).get("instances")
        per[l["name"]] = {"instances_bin": want, "ism": have}
    return bool(per) and all(v["instances_bin"] == v["ism"] and v["ism"] for v in per.values()), per, manifest, instances


def share(label, path_start):
    """The share of a layer's instances on meshes whose path starts with path_start."""
    layer = status()["layers"].get(label, {})
    total = layer.get("instances") or 0
    n = sum(v for k, v in (layer.get("meshes") or {}).items() if k.startswith(path_start))
    return n / total if total else None


def tick(_dt):
    # Some editor calls (saving) pump Slate, which would run this callback again from inside step().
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


def acked(seq):
    return (read(os.path.join(folder, "ack.json")) or {}).get("seq") == seq


def step():
    p = st["phase"]
    if "shapes" not in st:
        st["shapes"] = [eal.load_asset("/Engine/BasicShapes/" + n) for n in ("Cube", "Cylinder", "Cone", "Sphere")]
    cube, cyl, cone, sphere = st["shapes"]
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
        # An older push's PCG volume (its tag), to be cleaned up; a set-up with only a guessed broadleaf slot.
        old = unreal.get_editor_subsystem(unreal.EditorActorSubsystem).spawn_actor_from_class(unreal.PCGVolume, unreal.Vector(0, 0, 0))
        old.set_actor_label("TirFoliage Old")
        old.set_editor_property("tags", [unreal.Name("TirFoliage:Old")])
        # An actor of a push before the landscape key (tagged by layer alone): the next push removes it.
        legacy = unreal.get_editor_subsystem(unreal.EditorActorSubsystem).spawn_actor_from_class(unreal.Actor, unreal.Vector(0, 0, 0))
        legacy.set_actor_label("TirFoliage Legacy")
        legacy.set_editor_property("tags", [unreal.Name("TirFoliageLayer:Conifers")])
        # An older /Game/Tir/Foliage/TirFoliageLayers (before the set-up): its layer entries are copied into the new
        # set-up from their kind's ground settings (a tree by its name), meshes and weights kept; then it goes.
        factory = unreal.DataAssetFactory()
        factory.set_editor_property("data_asset_class", unreal.TirFoliageLayers)
        old_layers = unreal.AssetToolsHelpers.get_asset_tools().create_asset("TirFoliageLayers", "/Game/Tir/Foliage", unreal.TirFoliageLayers, factory)
        old_layers.set_editor_property("layers", {
            "Old Pines": unreal.TirFoliageMeshList(meshes=[unreal.TirFoliageMesh(mesh=cone, weight=2)]),
            "Mystery": unreal.TirFoliageMeshList(meshes=[unreal.TirFoliageMesh(mesh=cube, weight=1)])})
        set_slot("kinds", "broadleaf", slot([(sphere, 1)], sink=0.25, guess=True))
        migrated = setup().get_editor_property("layers")
        out["migrated"] = {k: [migrated[k].get_editor_property("sink_m"), [m.get_editor_property("weight") for m in migrated[k].get_editor_property("meshes")]]
                           for k in migrated}
        checks["older layer entries migrate with their kind's ground settings"] = (
            "Old Pines" in migrated and "Mystery" in migrated
            and abs(migrated["Old Pines"].get_editor_property("sink_m") - 0.25) < 1e-6
            and abs(migrated["Mystery"].get_editor_property("sink_m") - 0.05) < 1e-6
            and [m.get_editor_property("weight") for m in migrated["Old Pines"].get_editor_property("meshes")] == [2])
        eal.delete_asset("/Game/Tir/Foliage/TirFoliageLayers")
        signal(1)
        go("ack1")
    elif p == "ack1":
        if not wait(lambda: acked(1), "ack 1"):
            return
        ack = read(os.path.join(folder, "ack.json"))
        out["ack1"] = ack
        st["woods"] = bundle_of_latest()
        manifest = read(os.path.join(st["woods"], "foliage.json"))
        out["woods_layers"] = [(l["name"], l["kind"]) for l in manifest["layers"]]
        checks["push 1 acked ok by the plugin"] = ack.get("ok") is True and "foliage" in ack
        checks["woods bundle: Conifers, Broadleaves"] = out["woods_layers"] == [
            ("Conifers", "conifer"), ("Broadleaves", "broadleaf")]
        warn = " ".join(ack.get("warnings", []))
        checks["empty and guessed layers left out and reported"] = (
            ack.get("foliage") == [] and sorted(ack.get("foliage_empty", [])) == ["Broadleaves", "Conifers"]
            and "foliage layer Conifers was left out" in warn and "foliage layer Broadleaves was left out" in warn
            and "only guesses" in warn and all(not comps(lab(n)) for n in ("Conifers", "Broadleaves")))
        instances = read_instances(os.path.join(st["woods"], "instances.bin"))
        pts = eal.load_asset("/Game/Tir/Foliage/Points/TirPoints_%s_Conifers" % land_key(landscape()))
        checks["points kept for a left-out layer, keyed by landscape"] = bool(pts) and pts.get_editor_property("count") == sum(
            1 for r in instances if r[5] == 0) and pts.get_editor_property("layer_name") == "Conifers" and pts.get_editor_property(
            "landscape_key") == land_key(landscape())
        checks["an older push's PCG volume removed"] = actor("TirFoliage Old") is None
        checks["an older push's layer actor (no landscape key) removed"] = actor("TirFoliage Legacy") is None
        checks["no placeholder meshes"] = not eal.does_directory_exist("/Game/Tir/Foliage/Meshes") or not eal.list_assets(
            "/Game/Tir/Foliage/Meshes", True, False)
        checks["no TirFoliageLayers written"] = not eal.does_asset_exist("/Game/Tir/Foliage/TirFoliageLayers")
        # The student fills the slots: conifers by weight 3:1, broadleaves, rocks sized from their bounds.
        set_slot("kinds", "conifer", slot([(cube, 3), (cyl, 1)], sink=0.25))
        set_slot("kinds", "broadleaf", slot([(cone, 1)], sink=0.25))
        set_slot("kinds", "rocks", slot([(sphere, 1)], size=(1.5, 4.0), frac=0.3, tilt=12.0))
        # Rebuild foliage works from the points assets alone: the push folder is moved away meanwhile.
        push_dir = os.path.dirname(st["woods"])
        os.replace(push_dir, push_dir + ".away")
        try:
            out["rebuilt1"] = lib.rebuild_foliage()
            ok, per, _, _ = counts_match(os.path.join(push_dir + ".away", os.path.basename(st["woods"])))
        finally:
            os.replace(push_dir + ".away", push_dir)
        out["counts_rebuild1"] = per
        checks["Rebuild foliage places the left-out layers from their points"] = out["rebuilt1"] == 2 and ok
        out["repush1"] = json.loads(lib.process_push(folder, True) or "null")
        ok, per, manifest, instances = counts_match(st["woods"])
        out["counts_woods"] = per
        checks["woods push places Conifers and Broadleaves from the slots"] = (
            ok and bool(out["repush1"]) and sorted(out["repush1"].get("foliage", [])) == ["Broadleaves", "Conifers"]
            and out["repush1"].get("foliage_empty") == [] and mesh_paths(lab("Broadleaves")) == ["/Engine/BasicShapes/Cone.Cone"])
        place = check_placement(manifest, instances)
        out["placement_woods"] = place
        checks["woods placed where the format puts them, sunk"] = placement_ok(place)
        out["conifer_cube_share"] = share(lab("Conifers"), "/Engine/BasicShapes/Cube")
        checks["conifer mesh picked by weight (3:1, within 3%)"] = (
            out["conifer_cube_share"] is not None and abs(out["conifer_cube_share"] - 0.75) < 0.03
            and mesh_paths(lab("Conifers")) == ["/Engine/BasicShapes/Cube.Cube", "/Engine/BasicShapes/Cylinder.Cylinder"])
        signal(2)
        go("ack2")
    elif p == "ack2":
        if not wait(lambda: acked(2), "ack 2"):
            return
        ack = read(os.path.join(folder, "ack.json"))
        out["ack2"] = ack
        checks["push 2 acked ok with foliage"] = (ack.get("ok") is True and sorted(ack.get("foliage", [])) == ["Boulders", "Pines"]
                                                  and ack.get("foliage_empty") == [])
        checks["layers the push lacks lose their actors"] = actor(lab("Conifers")) is None and actor(lab("Broadleaves")) is None
        st["bundle"] = bundle_of_latest()
        ok, per, manifest, instances = counts_match(st["bundle"])
        out["counts"] = per
        checks["instances per layer == instances.bin"] = ok
        place = check_placement(manifest, instances)
        out["placement"] = place
        checks["instances where the format puts them, sunk, sized, tilted"] = placement_ok(place)
        checks["on the ground, not mirrored"] = ground_ok(place)
        checks["yaw = +yaw_deg (and not -yaw_deg)"] = place["yaw_plus"] == place["near"] and place["yaw_minus"] < place["near"]
        out["pines_cube_share"] = share(lab("Pines"), "/Engine/BasicShapes/Cube")
        checks["Pines mesh picked by weight (3:1, within 6%)"] = out["pines_cube_share"] is not None and abs(out["pines_cube_share"] - 0.75) < 0.06
        a = actor(lab("Pines"))
        checks["layer actor tagged with its landscape, in the Tir/Foliage folder"] = bool(a) and (
            "TirFoliageLayer:%s/Pines" % land_key(landscape())) in [str(t) for t in a.get_editor_property("tags")] and str(
            a.get_folder_path()) == "Tir/Foliage"
        # An artist's mesh choice by layer name (wins over the kind): Rebuild uses it.
        set_slot("layers", "Pines", slot([(cone, 1)], sink=0.25))
        out["rebuilt"] = lib.rebuild_foliage()
        checks["rebuild uses the artist's mesh"] = out["rebuilt"] == 2 and mesh_paths(lab("Pines")) == ["/Engine/BasicShapes/Cone.Cone"]
        out["repush"] = json.loads(lib.process_push(folder, True) or "null")
        pines = setup().get_editor_property("layers")["Pines"].get_editor_property("meshes")
        checks["re-push keeps the artist's mesh choice"] = (
            len(pines) == 1 and pines[0].get_editor_property("mesh").get_path_name().startswith("/Engine/BasicShapes/Cone")
            and mesh_paths(lab("Pines")) == ["/Engine/BasicShapes/Cone.Cone"])
        ok, per, _, _ = counts_match(st["bundle"])
        checks["counts still match after the re-push"] = ok
        out["counts_after_repush"] = per
        densities = [os.path.basename(d).split(".")[0] for d in eal.list_assets("/Game/Tir/Foliage/Density", False, False)]
        out["densities"] = densities
        k = land_key(landscape())
        checks["density maps imported, keyed by landscape"] = {"T_Density_%s_Pines" % k, "T_Density_%s_Boulders" % k} <= set(densities)
        # The Tir tab's Pull to Tir button.
        pull = json.loads(lib.pull_now() or "null")
        out["pull_now"] = pull
        checks["Pull to Tir button exports the landscape"] = bool(pull and pull.get("ok")) and os.path.isfile(
            os.path.join(folder, "pull", "landscape.exr"))
        # The tab's Use Python bridge instead box: the plugin stands down and tir_bridge.py takes the next push.
        lib.set_use_python_bridge(True)
        flag = read(os.path.join(root, "tir-plugin.json")) or {}
        checks["Python toggle: plugin stands down"] = lib.uses_python_bridge() and not lib.is_watching() and flag.get("active") is False
        signal(3)
        go("ack3")
    elif p == "ack3":
        if not wait(lambda: acked(3), "ack 3 (Python bridge)"):
            return
        ack = read(os.path.join(folder, "ack.json"))
        out["ack3"] = ack
        # tir_bridge.py's ack: no foliage list, and a warning that only the plugin places foliage.
        checks["Python toggle: tir_bridge.py imports the push"] = ack.get("ok") is True and "foliage" not in ack and any(
            "only the Tir Bridge editor plugin" in w for w in ack.get("warnings", []))
        lib.set_use_python_bridge(False)
        tb = sys.modules.get("tir_bridge")
        flag = read(os.path.join(root, "tir-plugin.json")) or {}
        checks["Python toggle: plugin takes over again"] = (not lib.uses_python_bridge() and lib.is_watching()
                                                            and flag.get("active") is True and tb.STATE.get("handle") is None)
        # Pines as a skinned asset, when the engine ships one this project can load.
        st["skinned"] = None
        # Else any skeletal mesh the project has mounted (engine and enabled plugins), by path.
        reg = unreal.AssetRegistryHelpers.get_asset_registry()
        found = sorted(str(a.package_name) for a in reg.get_assets_by_class(unreal.TopLevelAssetPath("/Script/Engine", "SkeletalMesh"), True))
        out["skeletal_meshes_found"] = found[:20]
        for path in SKINNED_CANDIDATES + found:
            m = eal.load_asset(path) if eal.does_asset_exist(path) else None
            if isinstance(m, unreal.SkeletalMesh) and max(mesh_size(m)) > 0:
                st["skinned"] = m
                break
        out["skinned_asset"] = st["skinned"].get_path_name() if st["skinned"] else None
        if st["skinned"]:
            set_slot("layers", "Pines", slot([(st["skinned"], 1)], sink=0.25))
        else:
            out["untested"].append("skinned layer: no SkeletalMesh loads (tried %s and the asset registry)" % ", ".join(SKINNED_CANDIDATES))
        signal(4)
        go("ack4")
    elif p == "ack4":
        if not wait(lambda: acked(4), "ack 4"):
            return
        ack = read(os.path.join(folder, "ack.json"))
        out["ack4"] = ack
        checks["plugin imports again (not push 3 twice)"] = ack.get("ok") is True and ack.get("foliage") == ["Pines"]
        ok, per, manifest, instances = counts_match(bundle_of_latest())
        out["counts_push4"] = per
        kinds = setup().get_editor_property("kinds")
        checks["layer removed: its actor goes, the slots stay"] = (
            ok and actor(lab("Boulders")) is None and actor(lab("Pines")) is not None and "rocks" in kinds)
        if st["skinned"]:
            layer = status()["layers"].get(lab("Pines"), {})
            place = check_placement(manifest, instances)
            out["placement_skinned"] = place
            checks["skinned asset placed as instanced skinned meshes"] = (
                ok and layer.get("skinned") == 1 and layer.get("components") == 1
                and mesh_paths(lab("Pines")) == [st["skinned"].get_path_name()] and placement_ok(place))
        signal(5)
        go("ack5")
    elif p == "ack5":
        if not wait(lambda: acked(5), "ack 5"):
            return
        out["ack5"] = read(os.path.join(folder, "ack.json"))
        st["bundle"] = bundle_of_latest()
        ok, per, manifest, instances = counts_match(st["bundle"])
        out["counts_scaled"] = per
        place = check_placement(manifest, instances)
        out["placement_scaled"] = place
        out["scaled_ue_scale"] = (manifest.get("ue") or {}).get("scale")
        checks["Size in Unreal 0.5: counts, positions, sizes, ground, yaw"] = (
            ok and out["scaled_ue_scale"] == 0.5 and placement_ok(place) and ground_ok(place))
        two_landscapes()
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


def two_landscapes():
    """A second landscape with the same layer names: a push to each, a Rebuild, then a push to the first again; each
    keeps its own points and instances. The second landscape and its actors are removed afterwards."""
    import tir_import
    land_a = landscape()
    name_b = lib.create_landscape(4, 1, 63)
    land_b = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape) and l.get_name() == name_b][0]
    latest_path = os.path.join(folder, "latest.json")
    with open(latest_path, encoding="utf-8") as fh:
        latest_text = fh.read()
    names = ["Pines", "Boulders"]

    def write_latest(text):
        # Atomically, as Tir does: the watcher polls this file.
        with open(latest_path + ".tmp", "w", encoding="utf-8") as fh:
            fh.write(text)
        os.replace(latest_path + ".tmp", latest_path)

    def push_to(land):
        d = json.loads(latest_text)
        d["landscape"] = land.get_name()
        write_latest(json.dumps(d))
        return json.loads(lib.process_push(folder, True) or "null") or {}

    def both():
        a = counts_match(st["bundle"], names, land_a)
        b = counts_match(st["bundle"], names, land_b)
        return a[0] and b[0], {"a": a[1], "b": b[1]}

    res = {"key_a": land_key(land_a), "key_b": land_key(land_b)}
    try:
        ack_b = push_to(land_b)
        res["ack_b"] = {k: ack_b.get(k) for k in ("ok", "landscape", "foliage", "foliage_empty")}
        ok1, res["after_push_b"] = both()
        res["rebuilt"] = lib.rebuild_foliage()
        ok2, res["after_rebuild"] = both()
        ack_a = push_to(land_a)
        res["ack_a"] = {k: ack_a.get(k) for k in ("ok", "landscape", "foliage", "foliage_empty")}
        ok3, res["after_push_a"] = both()
        points = ["/Game/Tir/Foliage/Points/TirPoints_%s_%s" % (land_key(l), n) for l in (land_a, land_b) for n in names]
        res["points"] = {p: eal.does_asset_exist(p) for p in points}
        checks["two landscapes, same layer names: own points and instances through pushes to each and a Rebuild"] = (
            res["key_a"] != res["key_b"] and ack_b.get("ok") is True and ack_b.get("landscape") == name_b
            and sorted(ack_b.get("foliage", [])) == sorted(names) and ok1 and res["rebuilt"] == 4 and ok2
            and ack_a.get("ok") is True and ok3 and all(res["points"].values()))
    finally:
        write_latest(latest_text)
        subsystem = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
        tag_b = "TirFoliageLayer:%s/" % land_key(land_b)
        for a in subsystem.get_all_level_actors():
            if any(str(t).startswith(tag_b) for t in a.get_editor_property("tags")):
                subsystem.destroy_actor(a)
        subsystem.destroy_actor(land_b)
        out["two_landscapes"] = res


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
