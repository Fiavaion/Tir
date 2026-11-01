# Checks of tir_bridge.py's "Size in Unreal" record against a stub `unreal` module, under plain python3 (no
# editor): a push at a size below 1 tags the landscape, a pull reports the tag, a real-size push records 1.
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

    def __init__(self):
        self.props = {"tags": ["Keep"]}
        self.scale = (101.6, 101.6, 53.7)

    def get_editor_property(self, k):
        return list(self.props[k])

    def set_editor_property(self, k, v):
        self.props[k] = [str(x) for x in v]

    def get_name(self):
        return "Landscape"

    def force_layers_full_update(self):
        pass

    def get_actor_bounds(self, only_colliding):
        return Vec(51200.0, 51200.0, 0.0), Vec(51200.0, 51200.0, 0.0)

    def get_actor_transform(self):
        return Transform(16250.0, self.scale)

    def landscape_export_heightmap_to_render_target(self, rt, raw):
        return True


class Rendering:
    @staticmethod
    def create_render_target2d(world, w, h, fmt):
        return (w, h)

    @staticmethod
    def read_render_target_raw_uv(world, rt, u, v):
        return types.SimpleNamespace(r=0.5, g=0.25)

    @staticmethod
    def export_render_target(world, rt, folder, name):
        open(os.path.join(folder, name), "wb").close()


unreal = types.SimpleNamespace(
    Landscape=Landscape, Name=str, RenderingLibrary=Rendering,
    TextureRenderTargetFormat=types.SimpleNamespace(RTF_RGBA16F=1))
b.unreal = unreal
t.unreal = unreal
LAND = Landscape()
t.find_landscapes = lambda: [LAND]
t.get_world = lambda: None
t.layer_names = lambda land: ["Tir"]
t.do_import = lambda sidecar, log_path, fit=False: {"ok": True, "message": "imported"}

checks = {}


def check(name, ok):
    checks[name] = bool(ok)


folder = tempfile.mkdtemp()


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
check("pull ok", info["ok"])
check("pull reports size in Unreal 0.25", side["size_in_unreal"] == 0.25 and
      side["size_in_unreal_axes"] == [0.25] * 3 and side["pushed_size_in_unreal"] == 0.25)
check("extent is Unreal's", side["extent"]["size_m"] == [1024.0, 1024.0])

# 3. Pushing again at 0.25 keeps one tag; a real-size push clears it and the pull reports 1.
push(2, 0.25)
check("one record only", LAND.props["tags"] == TAGS)

# 3a. The student scales the landscape 4x across and 2x up in Unreal after the push: the pull reports the size
# it has now (1x across, 0.5x up), so Tir still brings it back to real size.
LAND.scale = (406.4, 406.4, 107.4)
side = pull(2)[1]
check("rescaled after the push", side["size_in_unreal_axes"] == [1.0, 1.0, 0.5] and
      side["size_in_unreal"] == 1.0 and side["pushed_size_in_unreal"] == 0.25)
# A new push records the new scale.
push(20, 0.25)
check("a new push records the scale now", LAND.props["tags"][-1] == "TirScaleAtPush=406.4,406.4,107.4" and
      pull(20)[1]["size_in_unreal_axes"] == [0.25] * 3)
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

shutil.rmtree(folder)
print(json.dumps(checks, indent=1))
failed = [k for k, v in checks.items() if not v]
if failed:
    sys.exit("failed: %s" % ", ".join(failed))
print("ok")
