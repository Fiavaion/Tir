# Checks of tir_bridge.py's "Size in Unreal" record against a stub `unreal` module, under plain python3 (no
# editor): a push at a size below 1 tags the landscape, a pull reports the tag, a real-size push records 1; a pull
# whose export comes back all zero (textures still compiling after a reopen) waits, retries, and never acks ok;
# a really flat landscape pulls; a landscape rescaled since the push gets a warning.
# Usage: python3 -B tir_bridge_stub.py <folder holding tir_bridge.py and tir_import.py>
# Run by tests/python.rs. The headless editor run (scripts/ue-bridge-test.sh) checks the real thing.
import json
import os
import shutil
import sys
import tempfile
import types

sys.path.insert(0, sys.argv[1])
import tir_bridge as b  # noqa: E402
import tir_import as t  # noqa: E402


class Vec:
    def __init__(self, x, y, z):
        self.x, self.y, self.z = x, y, z


class Transform:
    def __init__(self, z_cm, scale):
        self.translation = Vec(0.0, 0.0, z_cm)
        self.scale3d = Vec(scale[0], scale[1], scale[2])


class Landscape:
    """A landscape fitted to a 4096 m terrain pushed at 0.25: 1024 m across in Unreal."""

    def __init__(self, name="Landscape"):
        self.props = {"tags": ["Keep"]}
        self.scale = (101.6, 101.6, 53.7)
        self.name = name

    def get_editor_property(self, k):
        return list(self.props[k])

    def set_editor_property(self, k, v):
        self.props[k] = [str(x) for x in v]

    def get_name(self):
        return self.name

    def force_layers_full_update(self):
        pass

    def get_actor_bounds(self, only_colliding):
        return Vec(51200.0, 51200.0, 0.0), Vec(51200.0, 51200.0, 0.0)

    def get_actor_transform(self):
        return Transform(16250.0, self.scale)

    def landscape_export_heightmap_to_render_target(self, rt, raw):
        EXPORT["exports"] += 1
        return True


# What the export reads: "terrain" (heights vary with position), "flat" (one value everywhere), "hole" (terrain
# with a zero at the centre sample, ground at the bottom of the range) or "compiling" (all zero, Unreal's black
# placeholder, until the stub's finish_all_asset_compilation runs).
EXPORT = {"mode": "terrain", "compiled": True, "waits": 0, "exports": 0}


class Compiling:
    @staticmethod
    def finish_all_asset_compilation():
        EXPORT["waits"] += 1
        EXPORT["compiled"] = True


class Rendering:
    @staticmethod
    def create_render_target2d(world, w, h, fmt):
        return (w, h)

    @staticmethod
    def read_render_target_raw_uv(world, rt, u, v):
        mode = EXPORT["mode"]
        if mode == "flat":
            return types.SimpleNamespace(r=0.5, g=0.25)
        if mode == "compiling" and not EXPORT["compiled"]:
            return types.SimpleNamespace(r=0.0, g=0.0)
        if mode == "hole" and abs(u - 0.5) < 0.01 and abs(v - 0.5) < 0.01:
            return types.SimpleNamespace(r=0.0, g=0.0)
        return types.SimpleNamespace(r=0.25 + 0.5 * u, g=v)

    @staticmethod
    def export_render_target(world, rt, folder, name):
        open(os.path.join(folder, name), "wb").close()


unreal = types.SimpleNamespace(
    Landscape=Landscape, Name=str, RenderingLibrary=Rendering, AutomationUtilsBlueprintLibrary=Compiling,
    TextureRenderTargetFormat=types.SimpleNamespace(RTF_RGBA16F=1))
b.unreal = unreal
t.unreal = unreal
LAND = Landscape()
t.find_landscapes = lambda: [LAND]
t.get_world = lambda: None
t.layer_names = lambda land: ["Tir"]
IMPORTS = []


def fake_import(sidecar, log_path, fit=False, landscape=None):
    land, warnings = t.select_landscape(landscape)
    IMPORTS.append(land.get_name())
    return {"ok": True, "message": "imported", "warnings": warnings, "landscape": land.get_name()}


t.do_import = fake_import

checks = {}


def check(name, ok):
    checks[name] = bool(ok)


folder = tempfile.mkdtemp()


def write_latest(extra):
    """A manifest as an older or newer Tir would write it."""
    with open(os.path.join(folder, "latest.json"), "w") as fh:
        json.dump(extra, fh)


def push(seq, scale):
    sub = os.path.join(folder, "push-%d" % seq)
    os.makedirs(sub)
    ue = {"xy_scale": 406.3, "z_scale": 214.9, "location_z_cm": 65000.0, "height_min_m": 100.0,
          "height_max_m": 1200.0, "raw_zero_m": 650.0, "layout": {"vertices": 1009}}
    if scale is not None:
        ue["scale"] = scale
    side = {"extent": {"origin_m": [0, 0], "size_m": [4096.0, 4096.0]}, "height_min_m": 100.0,
            "height_max_m": 1200.0, "ue": ue}
    with open(os.path.join(sub, "terrain.json"), "w") as fh:
        json.dump(side, fh)
    with open(os.path.join(folder, "latest.json"), "w") as fh:
        json.dump({"seq": seq, "sidecar": "push-%d/terrain.json" % seq, "fit": True}, fh)
    return b.process_once(folder)


def pull(seq):
    info = b.export_landscape(folder, {"seq": seq, "res": 505})
    with open(os.path.join(folder, "pull", "landscape.json")) as fh:
        return info, json.load(fh)


# 1. A push at 0.25 is recorded on the landscape, beside the student's own tags.
ack = push(1, 0.25)
check("push at 0.25 acknowledged", ack["ok"] and not ack["warnings"])
TAGS = ["Keep", "TirSizeInUnreal=0.25", "TirScaleAtPush=101.6,101.6,53.7"]
check("landscape tagged with the size and its scale", LAND.props["tags"] == TAGS)

# 2. The pull carries it, with Unreal's own (small) extent and transform.
info, side = pull(1)
check("pull ok", info["ok"] and info["warnings"] == [])
check("pull reports size in Unreal 0.25", side["size_in_unreal"] == 0.25 and
      side["size_in_unreal_axes"] == [0.25] * 3 and side["pushed_size_in_unreal"] == 0.25)
check("extent is Unreal's", side["extent"]["size_m"] == [1024.0, 1024.0])

# 3. Pushing again at 0.25 keeps one tag; a real-size push clears it and the pull reports 1.
push(2, 0.25)
check("one record only", LAND.props["tags"] == TAGS)

# 3a. The student scales the landscape 4x across and 2x up in Unreal after the push: the pull reports the size
# it has now (1x across, 0.5x up), so Tir still brings it back to real size.
LAND.scale = (406.4, 406.4, 107.4)
info, side = pull(2)
check("rescaled after the push", side["size_in_unreal_axes"] == [1.0, 1.0, 0.5] and
      side["size_in_unreal"] == 1.0 and side["pushed_size_in_unreal"] == 0.25)
# Tir's height patch does not follow the rescale: the pull says so, and that sending again fixes it.
check("rescaled pull warns the patch no longer lines up", info["ok"] and info["warnings"] == [b.RESCALED_WARNING])
# A new push records the new scale, and the warning goes.
push(20, 0.25)
info, side = pull(20)
check("a new push records the scale now", LAND.props["tags"][-1] == "TirScaleAtPush=406.4,406.4,107.4" and
      side["size_in_unreal_axes"] == [0.25] * 3 and info["warnings"] == [])
# Even a slight rescale on one axis (1.0001x up) moves the landscape under the patch: warned.
LAND.scale = (406.4, 406.4, 107.4 * 1.0001)
check("a slight rescale on one axis warns", pull(20)[0]["warnings"] == [b.RESCALED_WARNING])
LAND.scale = (406.4, 406.4, 107.4)
# An unreadable scale record leaves the pushed factor as it is.
LAND.props["tags"] = ["TirSizeInUnreal=0.25", "TirScaleAtPush=1,0,1"]
check("bad scale record ignored", b.size_in_unreal_now(LAND) == (0.25, [0.25] * 3))
LAND.props["tags"] = ["Keep", "TirSizeInUnreal=0.25"]
push(3, None)
check("real size records 1 and the scale", LAND.props["tags"] == [
    "Keep", "TirSizeInUnreal=1.0", "TirScaleAtPush=406.4,406.4,107.4"])
check("pull at real size reports 1", pull(3)[1]["size_in_unreal_axes"] == [1.0] * 3)
# 3b. The student rescales a real-size push in Unreal (2x across, 4x up): the pull reports it, so Tir undoes it.
LAND.scale = (812.8, 812.8, 429.6)
side = pull(3)[1]
check("1x push rescaled", side["size_in_unreal_axes"] == [2.0, 2.0, 4.0] and
      side["size_in_unreal"] == 2.0 and side["pushed_size_in_unreal"] == 1.0)
# A landscape from an older bridge (or never pushed) has no tags and reads as real size whatever its scale.
LAND.props["tags"] = ["Keep"]
check("no tags reads as unchanged", b.size_in_unreal_now(LAND) == (1.0, [1.0] * 3))
LAND.scale = (406.4, 406.4, 107.4)

# 4. A tag Tir would never write reads as real size.
for bad in ("TirSizeInUnreal=lots", "TirSizeInUnreal=1000", "TirSizeInUnreal=0"):
    LAND.props["tags"] = [bad]
    check("bad tag %s reads as 1" % bad, b.recorded_size_in_unreal(LAND) == 1.0)

# 5. A float32 factor written by Tir (0.1 widens to 0.10000000149011612) round-trips through the tag.
LAND.props["tags"] = []
push(4, 0.10000000149011612)
check("float32 factor round-trips", pull(4)[1]["size_in_unreal"] == 0.10000000149011612)

# 6. Reopened level: the textures the layer update touched are still compiling, so the export reads all zero.
# The bridge waits for them and the pull comes back with real heights.
EXPORT.update(mode="compiling", compiled=False, waits=0)
info = b.export_landscape(folder, {"seq": 5, "res": 505})
check("pull waits for compiling textures", info["ok"] and EXPORT["waits"] >= 1 and
      os.path.exists(os.path.join(folder, "pull", "landscape.exr")))

# 7. A landscape that really is flat (one non-zero value everywhere) is pulled as it is, first time.
EXPORT.update(mode="flat", exports=0)
info = b.export_landscape(folder, {"seq": 6, "res": 505})
check("uniform non-zero export ok", info["ok"] and EXPORT["exports"] == 1 and
      os.path.exists(os.path.join(folder, "pull", "landscape.exr")))

# 7a. Zero at the centre and heights elsewhere is a real landscape (ground at the bottom of the range), not the
# placeholder: pulled first time.
EXPORT.update(mode="hole", exports=0)
info = b.export_landscape(folder, {"seq": 8, "res": 505})
check("zero at the centre only is ok", info["ok"] and EXPORT["exports"] == 1)

# 8. An all-zero export (Unreal's placeholder, textures that never finish compiling) is never acknowledged ok:
# retried, then failed in plain words, with no landscape left in pull/ for Tir to decode.
EXPORT.update(mode="compiling", compiled=False, exports=0)
Compiling.finish_all_asset_compilation = staticmethod(lambda: None)  # never finishes
info = b.export_landscape(folder, {"seq": 7, "res": 505})
check("all-zero export not ok", not info["ok"] and "not ready" in info["message"])
check("all-zero export retried", EXPORT["exports"] == b.EXPORT_ATTEMPTS)
check("all-zero export leaves nothing to decode", not os.path.exists(os.path.join(folder, "pull", "landscape.exr"))
      and not os.path.exists(os.path.join(folder, "pull", "landscape.json")))
EXPORT.update(mode="terrain")

# 9. Landscape targets: a named landscape is chosen by name (actor name or label), an unknown name is refused with
# the names that exist, and with several landscapes and no name the first is used with a warning. Pulls follow the
# landscape the last push went to.
OTHER = Landscape("Landscape_2")
OTHER.props["tags"] = []
t.find_landscapes = lambda: [LAND, OTHER]
OTHER.get_actor_label = lambda: "Island"
sub = os.path.join(folder, "push-30")
os.makedirs(sub, exist_ok=True)
with open(os.path.join(sub, "terrain.json"), "w") as fh:
    json.dump({"extent": {"origin_m": [0, 0], "size_m": [4096.0, 4096.0]}, "height_min_m": 100.0,
               "height_max_m": 1200.0, "ue": {"xy_scale": 406.3, "z_scale": 214.9, "location_z_cm": 65000.0,
                                            "height_min_m": 100.0, "height_max_m": 1200.0, "raw_zero_m": 650.0,
                                            "layout": {"vertices": 1009}}}, fh)
base = {"version": 2, "seq": 30, "sidecar": "push-30/terrain.json", "fit": False}
write_latest(dict(base))
ack = b.process_once(folder)
check("several landscapes, none named: first used with a warning",
      ack["ok"] and ack["landscape"] == "Landscape" and len(ack["warnings"]) == 1 and "2 landscapes" in ack["warnings"][0])
write_latest(dict(base, seq=31, landscape="Island"))
ack = b.process_once(folder)
check("named by label", ack["ok"] and ack["landscape"] == "Landscape_2" and ack["warnings"] == [])
check("size tag recorded on the named landscape", any(x.startswith("TirSizeInUnreal=") for x in OTHER.props["tags"]))
info, side = pull(31)
check("pull follows the last push's landscape", info["ok"] and side["landscape"] == "Landscape_2")
write_latest(dict(base, seq=32, landscape="Landscape"))
ack = b.process_once(folder)
check("named by actor name", ack["ok"] and ack["landscape"] == "Landscape")
write_latest(dict(base, seq=33, landscape="Nope"))
ack = b.process_once(folder)
check("unknown name refused with the names that exist", not ack["ok"] and "Nope" in ack["message"]
      and "Landscape_2" in ack["message"])
t.find_landscapes = lambda: []
write_latest(dict(base, seq=34))
check("no landscape is an ack, not an exception", "no Landscape actor" in b.process_once(folder)["message"])
t.find_landscapes = lambda: [LAND]

# 10. Old manifests (no version, no landscape) still import; a newer protocol is refused in plain words.
write_latest({"seq": 35, "sidecar": "push-30/terrain.json", "fit": False})
check("manifest without version reads", b.process_once(folder)["ok"])
write_latest(dict(base, seq=36, version=99))
ack = b.process_once(folder)
check("newer protocol refused", not ack["ok"] and "protocol" in ack["message"])
IMPORTS_BEFORE = len(IMPORTS)
check("newer protocol imported nothing", IMPORTS_BEFORE == len(IMPORTS))

# 11. A malformed latest.json gets an ack that says so (once), not silence.
with open(os.path.join(folder, "latest.json"), "w") as fh:
    fh.write("{ not json")
ack = b.process_once(folder)
check("malformed latest.json acked ok=false", ack is not None and not ack["ok"] and "latest.json" in ack["message"])
check("and only once", b.process_once(folder) is None)
write_latest(dict(base, seq=37))
check("a good manifest after a bad one imports", b.process_once(folder)["ok"])

# 12. A pull asking for an absurd size is clamped; a non-number is refused.
info = b.export_landscape(folder, {"seq": 40, "res": 10 ** 9})
check("huge pull clamped", info["ok"] and info["res"] == b.MAX_EXPORT_RES and len(info["warnings"]) == 1)
info = b.export_landscape(folder, {"seq": 41, "res": -5})
check("negative pull clamped", info["ok"] and info["res"] == 2)
info = b.export_landscape(folder, {"seq": 42, "res": "big"})
check("non-numeric pull refused", not info["ok"] and "res" in info["message"])

# 13. The editor plugin's flag (tir-plugin.json at the bridge root) makes the tick polling stand aside while fresh.
import time as _time
layer = os.path.join(folder, "Tir")
os.makedirs(layer)
root_flag = os.path.join(folder, b.PLUGIN_FLAG)
folder_was, folder = folder, layer
check("no flag: the script polls", not b.plugin_active(folder))
with open(root_flag, "w") as fh:
    json.dump({"plugin": "TirBridge", "active": True, "pid": 1, "time": int(_time.time())}, fh)
check("fresh active flag at the root: the script stands aside", b.plugin_active(folder))
with open(root_flag, "w") as fh:
    json.dump({"plugin": "TirBridge", "active": True, "pid": 1, "time": int(_time.time()) - 60}, fh)
check("stale flag ignored", not b.plugin_active(folder))
with open(root_flag, "w") as fh:
    json.dump({"plugin": "TirBridge", "active": False, "pid": 1, "time": int(_time.time())}, fh)
check("inactive flag (Use Python bridge instead) ignored", not b.plugin_active(folder))
os.remove(root_flag)
folder = folder_was

# 14. Tír writes its JSON as UTF-8. A name with letters outside ASCII (the app's own name has one) reads back as
# written on every machine: on Windows, Python's default is the ANSI code page, which turned "Tír" into "TÃ­r".
named = os.path.join(folder, "named.json")
with open(named, "wb") as fh:
    fh.write('{"name": "Tír – Ærø"}'.encode("utf-8"))
check("a name outside ASCII is read as written", (b.read_json(named) or {}).get("name") == "Tír – Ærø")

shutil.rmtree(folder)
print(json.dumps(checks, indent=1))
failed = [k for k, v in checks.items() if not v]
if failed:
    sys.exit("failed: %s" % ", ".join(failed))
print("ok")
