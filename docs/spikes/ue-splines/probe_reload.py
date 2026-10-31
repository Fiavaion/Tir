# Second editor run of the splines probe (Q3): reopen /Game/TirSplines/SplineMap, saved by probe_splines.py, and
# check the Landscape spline actor (control points, widths, segments, spline meshes), the SplineComponent path
# and the heights editor_apply_spline wrote into the layer under Tir's patch all came back.
# Run with -ExecCmds="py probe_reload.py" (it ticks to merge edit layers). Env: TIR_SPLINE_OUT (with saved.json).
# Writes <out>/reload.json and logs "TIRSPR" lines. Saves nothing.
import os, json, traceback
import unreal

OUT = os.environ["TIR_SPLINE_OUT"]
MAP = "/Game/TirSplines/SplineMap"
TAG = "TirPath"
L = lambda s: unreal.log("TIRSPR " + str(s))
eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
saved = json.load(open(os.path.join(OUT, "saved.json")))
R = {}


def world():
    return unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).get_editor_world()


def landscape():
    return [a for a in eas.get_all_level_actors() if isinstance(a, unreal.Landscape)][0]


def trace_z(x, y):
    hit = unreal.SystemLibrary.line_trace_single(
        world(), unreal.Vector(x, y, 1.0e7), unreal.Vector(x, y, -1.0e7),
        unreal.TraceTypeQuery.TRACE_TYPE_QUERY1, False, [], unreal.DrawDebugTrace.NONE, True)
    hit = hit[0] if isinstance(hit, tuple) else hit
    t = hit.to_tuple() if hit is not None else None
    return round(t[4].z / 100.0, 2) if t and t[0] else None


def settle():
    lib = getattr(unreal, "AutomationUtilsBlueprintLibrary", None)
    if lib is not None:
        lib.finish_all_asset_compilation()
    landscape().force_layers_full_update()


def heights(keys):
    return {k + "_on": [trace_z(x, y) for x, y in saved["on"][k]] for k in keys}


def close(a, b, tol=0.3):
    return len(a) == len(b) and all(x is not None and y is not None and abs(x - y) <= tol for x, y in zip(a, b))


def flow():
    yield 10
    settle()
    yield 30
    actors = [a for a in eas.get_all_level_actors() if a.actor_has_tag(TAG)]
    R["tagged"] = [a.get_actor_label() + " (" + a.get_class().get_name() + ")" for a in actors]
    L("tagged actors: %s" % R["tagged"])
    spl = [a for a in actors if isinstance(a, unreal.LandscapeSplineActor)]
    want = saved.get("actor") or {}
    if spl:
        a = spl[0]
        comp = a.get_components_by_class(unreal.LandscapeSplinesComponent)[0]
        cps = []
        i = 0
        while True:
            cp = unreal.find_object(None, "%s.TirCP_%d" % (comp.get_path_name(), i))
            if cp is None:
                break
            loc = cp.get_editor_property("location")
            cps.append({"loc_m": [round(loc.x / 100, 1), round(loc.y / 100, 1), round(loc.z / 100, 1)],
                        "half_width_cm": cp.get_editor_property("width"),
                        "side_falloff_cm": cp.get_editor_property("side_falloff")})
            i += 1
        segs = 0
        while unreal.find_object(None, "%s.TirSeg_%d" % (comp.get_path_name(), segs)) is not None:
            segs += 1
        R["spline_actor"] = {"label": a.get_actor_label(),
                             "landscape_actor": (lambda l: l.get_name() if l else None)(a.get_editor_property("landscape_actor")),
                             "control_points": cps, "segments": segs,
                             "spline_meshes": len(comp.get_spline_mesh_components())}
        L("spline actor: %s" % json.dumps(R["spline_actor"]))
        R["control_points_match"] = [ (c["loc_m"], c["half_width_cm"]) for c in cps] == [
            (c["loc_m"], c["half_width_cm"]) for c in want.get("control_points", [])]
        R["segments_match"] = segs == len(want.get("segments", []))
        R["meshes_match"] = R["spline_actor"]["spline_meshes"] == want.get("spline_meshes")
    holders = [a for a in actors if a.get_components_by_class(unreal.SplineComponent)
               and not isinstance(a, unreal.LandscapeSplineActor)]
    R["spline_component_points"] = holders[0].get_components_by_class(unreal.SplineComponent)[0] \
        .get_number_of_spline_points() if holders else None
    R["with_patch"] = heights(("A", "A2", "B", "B2"))
    R["with_patch_match"] = all(close(R["with_patch"][k], saved["with_patch"][k]) for k in R["with_patch"])
    patch = [l for l in landscape().get_edit_layers_bp() if l.get_class().get_name() == "LandscapePatchEditLayer"][0]
    patch.set_editor_property("visible", False)
    settle()
    yield 30
    settle()
    yield 10
    R["patch_hidden"] = heights(("A", "A2", "B", "B2"))
    R["patch_hidden_match"] = all(close(R["patch_hidden"][k], saved["patch_hidden"][k]) for k in R["patch_hidden"])
    patch.set_editor_property("visible", True)
    L("checks: control points %s, segments %s, meshes %s, spline points %s, heights with patch %s, under patch %s" % (
        R.get("control_points_match"), R.get("segments_match"), R.get("meshes_match"),
        R["spline_component_points"], R["with_patch_match"], R["patch_hidden_match"]))


def run():
    try:
        yield from flow()
    except Exception:
        R["error"] = traceback.format_exc()
        L("FAILED %s" % R["error"])
    with open(os.path.join(OUT, "reload.json"), "w") as fh:
        json.dump(R, fh, indent=1, default=str)
    L("done")


# Load at the top level, not from the tick callback (see probe_splines.setup).
R["load_level"] = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem).load_level(MAP)
R["world"] = world().get_path_name()
L("load %s -> %s (%s)" % (MAP, R["load_level"], R["world"]))
GEN = run()
state = {"wait": 5, "busy": False}


def tick(dt):
    if state["busy"]:
        return
    state["busy"] = True
    try:
        if state["wait"] > 0:
            state["wait"] -= 1
            return
        try:
            state["wait"] = next(GEN) or 0
        except StopIteration:
            unreal.unregister_slate_post_tick_callback(handle)
            unreal.SystemLibrary.quit_editor()
    except Exception:
        L("tick failed %s" % traceback.format_exc())
        unreal.unregister_slate_post_tick_callback(handle)
        unreal.SystemLibrary.quit_editor()
    finally:
        state["busy"] = False


handle = unreal.register_slate_post_tick_callback(tick)
