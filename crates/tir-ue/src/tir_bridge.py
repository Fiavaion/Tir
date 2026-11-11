# Tir -> Unreal live bridge (zero-install). Runs inside the UE 5.8 editor.
#
# In the editor's Python console (the folder is shown in Tir's "Send to Unreal" window):
#   import sys; sys.path.insert(0, r"<bridge folder>"); import tir_bridge; tir_bridge.start()
# Then every push from Tir lands on the Tir edit layer within a second. tir_bridge.stop() ends it.
#
# Headless (tests): UnrealEditor-Cmd Proj.uproject -ExecutePythonScript="tir_bridge.py --once <bridge folder>"
import json
import os
import sys
import time
import traceback

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)

try:
    import unreal
except ImportError:  # syntax checks outside the editor
    unreal = None

import tir_import

# The manifest/ack format version this script reads (tir_ue::PROTOCOL_VERSION; docs/ue/bridge-protocol.md).
PROTOCOL_VERSION = 2
# Largest vertices-per-side a pull may ask for: the biggest valid landscape size.
MAX_EXPORT_RES = 8161

STATE = {"dir": HERE, "seq": None, "handle": None, "last_poll": 0.0, "busy": False, "bad_json": {}}


def log(msg):
    tir_import.log("bridge: " + str(msg))


def read_json(path):
    """The JSON object in `path`, or None when the file is missing. A file that is there but unreadable or not an
    object is logged (once per distinct error) and recorded in STATE["bad_json"] so the caller can say so in an ack."""
    try:
        with open(path, encoding="utf-8") as fh:
            value = json.load(fh)
        if not isinstance(value, dict):
            raise ValueError("expected a JSON object, got %s" % type(value).__name__)
        STATE["bad_json"].pop(path, None)
        return value
    except FileNotFoundError:
        STATE["bad_json"].pop(path, None)
        return None
    except Exception as exc:
        msg = "%s: %s" % (os.path.basename(path), exc)
        if STATE["bad_json"].get(path) != msg:
            STATE["bad_json"][path] = msg
            log("unreadable: " + msg)
        return None


# "Size in Unreal" of the last push imported onto a landscape, kept on the actor as tags so a pull can tell Tir
# to scale it back to real size: the factor ("TirSizeInUnreal=0.25") and the actor's scale just after that import
# ("TirScaleAtPush=101.6,101.6,53.7"), so a landscape rescaled in Unreal afterwards is still brought back to real
# size. Actor tags are saved with the level (scripts/ue-bridge-test.sh checks a pull after reopening it). A
# real-size push records them too ("TirSizeInUnreal=1.0"), so a 1x landscape rescaled in Unreal also comes back
# at real size; a landscape without them (never pushed, or pushed by an older bridge) reads as unchanged.
SIZE_TAG = "TirSizeInUnreal="
SCALE_TAG = "TirScaleAtPush="


def push_size_in_unreal(sidecar):
    """The push's "Size in Unreal" factor, checked as the import checks it (1 when the sidecar has none)."""
    with open(sidecar, encoding="utf-8") as fh:
        meta = json.load(fh)
    return float(tir_import.world_meta(meta)["ue"].get("size_in_unreal", 1.0))


def actor_scale(land):
    s = land.get_actor_transform().scale3d
    return [float(s.x), float(s.y), float(s.z)]


def record_size_in_unreal(land, s):
    """Replace the landscape's size tags with `s` and its scale now (real size included)."""
    tags = [t for t in land.get_editor_property("tags")
            if not str(t).startswith(SIZE_TAG) and not str(t).startswith(SCALE_TAG)]
    tags.append(unreal.Name(SIZE_TAG + repr(s)))
    tags.append(unreal.Name(SCALE_TAG + ",".join(repr(v) for v in actor_scale(land))))
    land.set_editor_property("tags", tags)


def _tag(land, prefix):
    for t in land.get_editor_property("tags"):
        t = str(t)
        if t.startswith(prefix):
            return t[len(prefix):]
    return None


def recorded_size_in_unreal(land):
    """The size tag's factor, or 1 when the landscape has none (or only one Tir would never write)."""
    try:
        s = float(_tag(land, SIZE_TAG))
    except (TypeError, ValueError):
        return 1.0
    return s if tir_import.MIN_SCALE <= s <= tir_import.MAX_SCALE else 1.0


def size_in_unreal_now(land):
    """(factor pushed, [X, Y, Z] factor now): the pushed factor times how much the actor was scaled on each axis
    since that push. Without a readable scale record the landscape is taken as unchanged."""
    pushed = recorded_size_in_unreal(land)
    try:
        then = [float(v) for v in _tag(land, SCALE_TAG).split(",")]
        if len(then) != 3 or not all(v > 0.0 for v in then):
            raise ValueError
    except (AttributeError, ValueError):
        return pushed, [pushed] * 3
    now = actor_scale(land)
    return pushed, [pushed * n / t for n, t in zip(now, then)]


def write_ack(folder, ack):
    ack["time"] = int(time.time())
    tmp = os.path.join(folder, "ack.json.tmp")
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(ack, fh, indent=1)
    os.replace(tmp, os.path.join(folder, "ack.json"))


def process_once(folder=None, force=False):
    """Import the latest push if it is new. Returns the ack dict, or None when nothing changed."""
    folder = folder or STATE["dir"]
    latest_path = os.path.join(folder, "latest.json")
    latest = read_json(latest_path)
    if not latest:
        bad = STATE["bad_json"].get(latest_path)
        if bad and STATE.get("acked_bad") != bad:
            # Nothing to act on, but say why: Tir would otherwise wait for an ack that never comes.
            STATE["acked_bad"] = bad
            ack = {"seq": 0, "ok": False, "message": "latest.json could not be read (%s)" % bad,
                   "warnings": [], "layers": [], "paint_layers": []}
            write_ack(folder, ack)
            return ack
        return None
    STATE["acked_bad"] = None
    seq = latest.get("seq")
    if STATE["seq"] is None:
        done = read_json(os.path.join(folder, "ack.json"))
        STATE["seq"] = done.get("seq") if done else None
    if not force and seq == STATE["seq"]:
        return None
    STATE["seq"] = seq
    ack = {"seq": seq, "ok": False, "message": "", "warnings": [], "layers": [], "paint_layers": []}
    try:
        del tir_import.LOG[:]
        version = latest.get("version", 0)
        if not isinstance(version, int) or isinstance(version, bool) or version > PROTOCOL_VERSION:
            raise ValueError("this push uses bridge protocol %r; this tir_bridge.py reads up to %d. "
                             "Update tir_bridge.py from Tir's Bridge folder." % (version, PROTOCOL_VERSION))
        landscape = latest.get("landscape")
        if landscape is not None and not isinstance(landscape, str):
            raise ValueError("latest.json: landscape must be text, got %r" % (landscape,))
        # latest.json is untrusted input: its sidecar must be a file inside the bridge folder.
        sidecar = tir_import.inside(folder, str(latest.get("sidecar", "")))
        log("push %s: %s (fit=%s, landscape=%s)" % (seq, sidecar, latest.get("fit"), landscape or "default"))
        info = tir_import.do_import(sidecar, os.path.join(folder, "tir_import.log"), fit=bool(latest.get("fit")),
                                    landscape=landscape or None)
        ack["ok"] = bool(info.get("ok"))
        ack["message"] = info.get("message", "")
        ack["warnings"] = info.get("warnings", [])
        ack["layers"] = info.get("layers", [])
        ack["paint_layers"] = info.get("paint_layers", [])
        ack["splines"] = info.get("splines", [])
        if info.get("landscape"):
            ack["landscape"] = info["landscape"]
        if latest.get("foliage"):
            ack["warnings"].append("this push carries foliage, which only the Tir Bridge editor plugin places "
                                   "(docs/ue/plugin.md); the height and paint layers were imported")
        if ack["ok"]:
            # The same landscape do_import used.
            s = push_size_in_unreal(sidecar)
            try:
                record_size_in_unreal(tir_import.select_landscape(info.get("landscape"))[0], s)
            except Exception as exc:
                ack["warnings"].append("the size in Unreal (%g) was not recorded on the landscape, so a pull "
                                       "will come back at this size: %s" % (s, exc))
    except Exception:
        ack["message"] = "exception: " + traceback.format_exc().splitlines()[-1]
        log(traceback.format_exc())
    tir_import.flush(os.path.join(folder, "tir_import.log"))
    write_ack(folder, ack)
    log("ack %s ok=%s %s" % (seq, ack["ok"], ack["message"]))
    return ack


def landscape_size_m(land):
    """World size of the landscape in metres from its bounds (XY only)."""
    origin, extent = land.get_actor_bounds(False)
    return [extent.x * 2.0 / 100.0, extent.y * 2.0 / 100.0], [
        (origin.x - extent.x) / 100.0, (origin.y - extent.y) / 100.0]


# Tir's height patch is its own actor in world metres, so it does not follow a rescale of the landscape.
RESCALED_WARNING = ("The landscape was rescaled in Unreal after sending, so Tír's height patch no longer lines up "
                    "with it; send again from Tír to fix it.")
EXPORT_ATTEMPTS = 4
EXPORT_GRID = 17


def export_samples(world, rt):
    """Raw 16-bit heights (R high byte, G low byte) on an EXPORT_GRID x EXPORT_GRID grid over the export."""
    out = []
    for j in range(EXPORT_GRID):
        for i in range(EXPORT_GRID):
            c = unreal.RenderingLibrary.read_render_target_raw_uv(
                world, rt, (i + 0.5) / EXPORT_GRID, (j + 0.5) / EXPORT_GRID)
            out.append(int(round(c.r * 255.0)) * 256 + int(round(c.g * 255.0)))
    return out


def export_landscape(folder, req):
    """Answer a pull request: the merged landscape heights as an EXR (Unreal's own R/G 16-bit
    encoding) plus a sidecar in metres, into <folder>/pull/. The sidecar carries the landscape's size in
    Unreal on each axis (the factor recorded at the push, times any rescale since), which Tir divides out to
    get real size back."""
    out = os.path.join(folder, "pull")
    os.makedirs(out, exist_ok=True)
    info = {"seq": req.get("seq"), "ok": False, "message": "", "res": None, "warnings": []}
    try:
        res = int(req.get("res", 1009))
    except (TypeError, ValueError):
        info["message"] = "pull.json: res must be a whole number, got %r" % (req.get("res"),)
        return info
    # res sizes an RGBA16F render target: keep it to the biggest landscape there is.
    clamped = max(2, min(res, MAX_EXPORT_RES))
    if clamped != res:
        info["warnings"].append("pull size %d is outside 2 to %d; used %d" % (res, MAX_EXPORT_RES, clamped))
    res = clamped
    info["res"] = res
    # The landscape the last push went to (its ack records the name); a pull may also name one itself.
    name = req.get("landscape")
    if name is None:
        last = read_json(os.path.join(folder, "ack.json")) or {}
        name = last.get("landscape")
    try:
        land, pick_warnings = tir_import.select_landscape(name if isinstance(name, str) else None)
    except ValueError as exc:
        info["message"] = str(exc)
        return info
    info["warnings"] += pick_warnings
    world = tir_import.get_world()
    try:
        land.force_layers_full_update()
    except Exception as e:
        log("force_layers_full_update: %s" % e)
    # The export fills the render target with the whole landscape, so keep its aspect: `res` is the long side.
    size_m, origin_m = landscape_size_m(land)
    w, h = res, res
    if size_m[0] > size_m[1]:
        h = max(2, int(round(res * size_m[1] / size_m[0])))
    elif size_m[1] > size_m[0]:
        w = max(2, int(round(res * size_m[0] / size_m[1])))
    for old in ("landscape.exr", "landscape.json"):
        try:
            os.remove(os.path.join(out, old))
        except OSError:
            pass
    rt = unreal.RenderingLibrary.create_render_target2d(world, w, h, unreal.TextureRenderTargetFormat.RTF_RGBA16F)
    ok, raw = False, []
    for attempt in range(EXPORT_ATTEMPTS):
        if attempt:
            land.force_layers_full_update()
        # After a level is reopened, the layer update leaves the landscape's heightmap textures compiling, and
        # until they finish the export reads Unreal's black placeholder: an all-zero EXR (a flat pull). A
        # uniform non-zero export is a landscape that really is flat, and is pulled as it is.
        tir_import.finish_compiling()
        ok = land.landscape_export_heightmap_to_render_target(rt, True)
        raw = export_samples(world, rt)
        if ok and any(raw):
            break
    if not ok:
        info["message"] = "Unreal could not export the landscape's heights; try the pull again"
        return info
    if not any(raw):
        info["message"] = (
            "Unreal was not ready to export the landscape: its heights came back empty after %d tries, so "
            "nothing was pulled. Wait a moment and pull again." % EXPORT_ATTEMPTS)
        log("pull: empty (all-zero) export after %d tries" % EXPORT_ATTEMPTS)
        return info
    unreal.RenderingLibrary.export_render_target(world, rt, out, "landscape.exr")
    t = land.get_actor_transform()
    side = {
        "generator": "unreal-landscape", "format": "exr-rg16", "width": w, "height": h,
        "extent": {"origin_m": origin_m, "size_m": size_m},
        "z_cm": t.translation.z, "scale_z": t.scale3d.z, "xy_scale": t.scale3d.x,
        "landscape": land.get_name(), "seq": req.get("seq"), "layers": tir_import.layer_names(land),
    }
    pushed, axes = size_in_unreal_now(land)
    side["size_in_unreal"] = axes[0]
    side["size_in_unreal_axes"] = axes
    side["pushed_size_in_unreal"] = pushed
    if any(abs(a - pushed) > 1e-6 * pushed for a in axes):
        info["warnings"].append(RESCALED_WARNING)
    with open(os.path.join(out, "landscape.json"), "w", encoding="utf-8") as fh:
        json.dump(side, fh, indent=1)
    info["ok"] = bool(ok) and os.path.exists(os.path.join(out, "landscape.exr"))
    info["message"] = ("exported %s at %d x %d" % (land.get_name(), w, h)) if info["ok"] else "export failed"
    return info


def process_pull(folder=None, force=False):
    folder = folder or STATE["dir"]
    req = read_json(os.path.join(folder, "pull.json"))
    if not req:
        return None
    done = read_json(os.path.join(folder, "pull-ack.json"))
    if not force and done and done.get("seq") == req.get("seq"):
        return None
    log("pull %s" % req.get("seq"))
    try:
        ack = export_landscape(folder, req)
    except Exception:
        ack = {"seq": req.get("seq"), "ok": False, "message": "exception: " + traceback.format_exc().splitlines()[-1]}
        log(traceback.format_exc())
    ack["time"] = int(time.time())
    tmp = os.path.join(folder, "pull-ack.json.tmp")
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(ack, fh, indent=1)
    os.replace(tmp, os.path.join(folder, "pull-ack.json"))
    tir_import.flush(os.path.join(folder, "tir_import.log"))
    log("pull ack %s ok=%s %s" % (ack.get("seq"), ack["ok"], ack["message"]))
    return ack


# The Tir Bridge editor plugin (unreal/TirBridge) keeps this file at the bridge root while it watches the folder,
# rewriting its time every few seconds; the polling below stands aside while it is fresh, so a push is never imported
# twice. A stale file (the editor that wrote it is gone) is ignored. --once runs (tests) always act.
PLUGIN_FLAG = "tir-plugin.json"
PLUGIN_FLAG_FRESH_S = 15


def plugin_active(folder=None):
    """True when the plugin says it is watching `folder` (the flag sits in it or its parent, the bridge root)."""
    folder = folder or STATE["dir"]
    for d in (folder, os.path.dirname(os.path.abspath(folder))):
        flag = read_json(os.path.join(d, PLUGIN_FLAG))
        if flag and flag.get("active") is True:
            try:
                if abs(time.time() - float(flag.get("time", 0))) <= PLUGIN_FLAG_FRESH_S:
                    return True
            except (TypeError, ValueError):
                pass
    return False


def _tick(delta_seconds):
    now = time.time()
    if STATE["busy"] or now - STATE["last_poll"] < 0.5:
        return
    STATE["last_poll"] = now
    if plugin_active():
        if not STATE.get("plugin_noted"):
            STATE["plugin_noted"] = True
            log("the Tir Bridge plugin is watching %s; this script stands aside (tick 'Use Python bridge "
                "instead' in the plugin's Tir tab to hand the folder to this script)" % STATE["dir"])
        return
    STATE["plugin_noted"] = False
    STATE["busy"] = True
    try:
        process_once()
        process_pull()
    except Exception:
        log(traceback.format_exc())
    finally:
        STATE["busy"] = False


def start(folder=None):
    """Watch the bridge folder from the editor tick."""
    if unreal is None:
        print("[tir] start() must run inside the Unreal editor")
        return
    if folder:
        STATE["dir"] = folder
    stop()
    STATE["handle"] = unreal.register_slate_post_tick_callback(_tick)
    log("watching %s" % STATE["dir"])


def stop():
    if unreal is not None and STATE["handle"] is not None:
        try:
            unreal.unregister_slate_post_tick_callback(STATE["handle"])
        except Exception:
            pass
        STATE["handle"] = None


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    folder = args[0] if args else HERE
    if "--once" in sys.argv:
        ack = process_once(folder, force="--force" in sys.argv)
        print("[tir] bridge once: %s" % json.dumps(ack))
        pull = process_pull(folder, force="--force" in sys.argv)
        print("[tir] bridge pull: %s" % json.dumps(pull))
    else:
        start(folder)
