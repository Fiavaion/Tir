# Headless probe: can UE 5.8's Python put Tir paths on a Landscape as Landscape Splines?
# Second editor run (after setup_scene.py). Run with -ExecCmds="py probe_splines.py": the editor must tick, as
# the landscape merges its edit layers and rebuilds spline meshes on ticks. The script quits the editor when done.
# Env: TIR_SPLINE_OUT, the folder for probe.json, saved.json, the T3D files and the renders.
#
# Steps (each logged as "TIRSP <step> ..." and recorded in probe.json):
#   setup     open /Game/TirSplines/SplineMap, the copy of the PCG sample level with the Tir push on it.
#   survey    landscape, edit layers (name and class), target layers, existing splines, functions on offer.
#   q1_python the pure-Python route: spawn a LandscapeSplineActor, new_object() control points and segments,
#             and try to link them (component arrays, segment connections).
#   q1_t3d    the T3D route (as tir_import.py makes layer infos): a level import of a LandscapeSplineActor
#             whose component holds named control points and segments with widths, falloffs and tangents.
#   q2        heights and paint weights along the path before and after, with Tir's patch layer shown and
#             hidden (what the layer under it holds).
#   q2_apply  the other route: Landscape.editor_apply_spline() with an ordinary SplineComponent, per span.
#   q4        a spline mesh (BasicShapes Plane) assigned to the segments from Python.
#   q5        re-push: import again without deleting (duplicates?), then delete by label and tag and import
#             the path moved; apply path B moved (does the old carve stay?).
#   q3        save /Game only (save_map on the /Game copy plus save_directory("/Game/")); probe_reload.py
#             reopens it in a second editor run.
#   render    SceneCapture2D views of both paths (never a desktop screenshot), after the save.
import os, json, math, traceback
import unreal

OUT = os.environ["TIR_SPLINE_OUT"]
os.makedirs(OUT, exist_ok=True)
MAP = "/Game/TirSplines/SplineMap"
TAG = "TirPath"
L = lambda s: unreal.log("TIRSP " + str(s))
eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
R = {"steps": {}}


def rec(step, key, value):
    R["steps"].setdefault(step, {})[key] = value
    L("%s %s: %s" % (step, key, json.dumps(value, default=str)[:900]))


def attempt(step, key, fn):
    """Run fn, record its result or the exception text. Returns the result or None."""
    try:
        v = fn()
        rec(step, key, {"ok": True, "value": v if isinstance(v, (int, float, str, bool, list, dict, type(None)))
                        else str(v)})
        return v
    except Exception as exc:
        rec(step, key, {"ok": False, "error": "%s: %s" % (type(exc).__name__, exc)})
        return None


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


def paint_weight(name, x, y):
    land = landscape()
    loc = unreal.Vector(x, y, land.get_actor_location().z)
    return round(max([c.editor_get_paint_layer_weight_by_name_at_location(loc, name) or 0.0
                      for c in land.get_components_by_class(unreal.LandscapeComponent)]), 3)


def edit_layers():
    out = []
    for layer in landscape().get_edit_layers_bp() or []:
        try:
            out.append({"name": str(layer.get_name_bp()) if hasattr(layer, "get_name_bp") else str(layer.get_name()),
                        "class": layer.get_class().get_name(),
                        "visible": layer.get_editor_property("visible")})
        except Exception as exc:
            out.append({"repr": str(layer), "error": str(exc)})
    return out


def tagged():
    return [a for a in eas.get_all_level_actors() if a.actor_has_tag(TAG)]


# ---------------------------------------------------------------------------------------------------- paths
def make_path(name, frac_y, bend, width_m, falloff_m, cut_m):
    """A Tir-like path across the landscape (world metres) as Tir would send it: points with full width,
    side falloff and the target height relative to the ground (negative cuts in)."""
    land = landscape()
    o, e = land.get_actor_bounds(False)
    pts = []
    for i, u in enumerate((-0.3, -0.1, 0.1, 0.3)):
        x = o.x + u * e.x
        y = o.y + frac_y * e.y + (bend * e.y if i in (1, 2) else 0.0) * (1 if i == 1 else -1)
        pts.append({"pos_m": [round(x / 100.0, 1), round(y / 100.0, 1)], "width_m": width_m + 4.0 * i,
                    "side_falloff_m": falloff_m, "z_offset_m": cut_m})
    return {"name": name, "points": pts}


def ground_cm(p):
    z = trace_z(p["pos_m"][0] * 100.0, p["pos_m"][1] * 100.0)
    return (z if z is not None else 0.0) * 100.0


def samples(path):
    """World XY (cm) to measure: each point, each chord midpoint, and two points 4 widths off to the side."""
    pts = [(p["pos_m"][0] * 100.0, p["pos_m"][1] * 100.0) for p in path["points"]]
    on = pts + [((a[0] + b[0]) / 2, (a[1] + b[1]) / 2) for a, b in zip(pts, pts[1:])]
    w = path["points"][0]["width_m"] * 100.0
    off = [(pts[1][0], pts[1][1] + 4 * w + 3000.0), (pts[2][0], pts[2][1] - 4 * w - 3000.0)]
    return on, off


def heights(xy):
    return [trace_z(x, y) for x, y in xy]


def yaw_at(pts, i):
    a, b = pts[max(0, i - 1)], pts[min(len(pts) - 1, i + 1)]
    return math.degrees(math.atan2(b[1] - a[1], b[0] - a[0]))


def path_t3d(path, z_cm, label, land, layer_name, mesh_props=False):
    """T3D text of a LandscapeSplineActor holding the path's control points and segments, in the format the
    landscape spline tool's own copy/paste uses (objects declared, then their properties)."""
    pts = [(p["pos_m"][0] * 100.0, p["pos_m"][1] * 100.0) for p in path["points"]]
    decl, body = [], []
    for i, p in enumerate(path["points"]):
        decl.append('            Begin Object Class=/Script/Landscape.LandscapeSplineControlPoint Name="TirCP_%d"\n'
                    '            End Object\n' % i)
        segs = []
        if i > 0:
            segs.append("(Segment=LandscapeSplineSegment'TirSeg_%d',End=True)" % (i - 1))
        if i < len(pts) - 1:
            segs.append("(Segment=LandscapeSplineSegment'TirSeg_%d',End=False)" % i)
        body.append(
            '            Begin Object Name="TirCP_%d"\n'
            '               Location=(X=%.1f,Y=%.1f,Z=%.1f)\n'
            '               Rotation=(Pitch=0.0,Yaw=%.4f,Roll=0.0)\n'
            '               Width=%.1f\n'
            '               SideFalloff=%.1f\n'
            '               EndFalloff=%.1f\n'
            '               LayerName="%s"\n'
            '               bRaiseTerrain=True\n'
            '               bLowerTerrain=True\n'
            '%s'
            '            End Object\n' % (
                i, pts[i][0], pts[i][1], z_cm[i], yaw_at(pts, i), p["width_m"] * 50.0, p["side_falloff_m"] * 100.0,
                p["side_falloff_m"] * 100.0, layer_name,
                "".join("               ConnectedSegments(%d)=%s\n" % (k, s) for k, s in enumerate(segs))))
    for i in range(len(pts) - 1):
        decl.append('            Begin Object Class=/Script/Landscape.LandscapeSplineSegment Name="TirSeg_%d"\n'
                    '            End Object\n' % i)
        ln = math.hypot(pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1])
        body.append(
            '            Begin Object Name="TirSeg_%d"\n'
            "               Connections(0)=(ControlPoint=LandscapeSplineControlPoint'TirCP_%d',TangentLen=%.1f)\n"
            "               Connections(1)=(ControlPoint=LandscapeSplineControlPoint'TirCP_%d',TangentLen=%.1f)\n"
            '               LayerName="%s"\n'
            '               bRaiseTerrain=True\n'
            '               bLowerTerrain=True\n'
            '            End Object\n' % (i, i, ln, i + 1, -ln, layer_name))
    arrays = "".join("            ControlPoints(%d)=LandscapeSplineControlPoint'TirCP_%d'\n" % (i, i)
                     for i in range(len(pts)))
    arrays += "".join("            Segments(%d)=LandscapeSplineSegment'TirSeg_%d'\n" % (i, i)
                      for i in range(len(pts) - 1))
    # The actor's object name must be new on every import (a name already taken fails the import with "conflicts
    # with the existing object") and must not be the label plus "_..." (TirPath_RidgeRoad_T1 or
    # TirPath_RidgeRoad_7 with label TirPath_RidgeRoad import nothing, silently; see t3d_name_rule.py).
    # The label and the tag are what identify Tir's path.
    IMPORTS[0] += 1
    return ("Begin Map\n   Begin Level\n"
            "      Begin Actor Class=/Script/Landscape.LandscapeSplineActor Name=%s\n"
            '         Begin Object Class=/Script/Landscape.LandscapeSplinesComponent Name="%s"\n%s'
            '         End Object\n'
            '         Begin Object Name="%s"\n%s%s'
            '         End Object\n'
            "         LandscapeActor=Landscape'%s'\n"
            '         Tags(0)="%s"\n'
            '         ActorLabel="%s"\n'
            "      End Actor\n   End Level\nEnd Map\n") % (
        "TirPath%s%d" % (label.replace("TirPath_", "").replace("_", ""), IMPORTS[0]), COMP_NAME, "".join(decl), COMP_NAME, "".join(body), arrays, land.get_path_name(), TAG, label)


def import_t3d(text, fname):
    path = os.path.join(OUT, fname)
    with open(path, "w") as fh:
        fh.write(text)
    before = set(a.get_path_name() for a in eas.get_all_level_actors())
    task = unreal.AssetImportTask()
    for key, value in (("filename", path), ("destination_path", "/Game/TirImport"), ("automated", True),
                       ("save", False), ("factory", unreal.LevelFactory())):
        task.set_editor_property(key, value)
    KEEP.append(task)  # alive until exit: a freed task's element handle crashed the editor at frame end
    unreal.AssetToolsHelpers.get_asset_tools().import_asset_tasks([task])
    eas.select_nothing()  # the import selects what it made; a selected actor deleted later crashes the editor
    made = [a for a in eas.get_all_level_actors() if a.get_path_name() not in before]
    R.setdefault("imports", []).append({
        "file": fname, "made": [a.get_path_name() for a in made],
        "imported_object_paths": [str(p) for p in task.get_editor_property("imported_object_paths")],
        "editor_world": world().get_path_name(),
        "level_editor_world": unreal.EditorLevelLibrary.get_editor_world().get_path_name()})
    L("import %s" % json.dumps(R["imports"][-1]))
    return made


def spline_objects(actor):
    """Control points and segments under the actor's splines component, found by name (Python cannot read the
    component's ControlPoints / Segments arrays)."""
    comp = actor.get_components_by_class(unreal.LandscapeSplinesComponent)[0]
    cps, segs, i = [], [], 0
    while True:
        o = unreal.find_object(None, "%s.TirCP_%d" % (comp.get_path_name(), i))
        if o is None:
            break
        cps.append(o)
        i += 1
    i = 0
    while True:
        o = unreal.find_object(None, "%s.TirSeg_%d" % (comp.get_path_name(), i))
        if o is None:
            break
        segs.append(o)
        i += 1
    return comp, cps, segs


def describe(actor):
    comp, cps, segs = spline_objects(actor)
    d = {"label": actor.get_actor_label(), "tags": [str(t) for t in actor.tags],
         "landscape_actor": (lambda l: l.get_name() if l else None)(actor.get_editor_property("landscape_actor")),
         "component": comp.get_name(), "control_points": [], "segments": [],
         "spline_meshes": len(comp.get_spline_mesh_components())}
    for cp in cps:
        loc = cp.get_editor_property("location")
        d["control_points"].append({"name": cp.get_name(), "loc_m": [round(loc.x / 100, 1), round(loc.y / 100, 1),
                                                                   round(loc.z / 100, 1)],
                                    "half_width_cm": cp.get_editor_property("width"),
                                    "side_falloff_cm": cp.get_editor_property("side_falloff"),
                                    "yaw": round(cp.get_editor_property("rotation").yaw, 2),
                                    "layer_name": str(cp.get_editor_property("layer_name"))})
    for s in segs:
        conns = s.get_editor_property("connections")
        d["segments"].append({"name": s.get_name(),
                              "connections": [c.export_text() for c in list(conns)],
                              "meshes": len(s.get_editor_property("spline_meshes"))})
    return d


def mesh_report(actor):
    comp = actor.get_components_by_class(unreal.LandscapeSplinesComponent)[0]
    out = []
    for m in comp.get_spline_mesh_components():
        s, e = m.get_start_position(), m.get_end_position()
        st, et = m.get_start_tangent(), m.get_end_tangent()
        out.append({"mesh": m.get_editor_property("static_mesh").get_name() if m.get_editor_property("static_mesh") else None,
                    "start_m": [round(s.x / 100, 1), round(s.y / 100, 1), round(s.z / 100, 1)],
                    "end_m": [round(e.x / 100, 1), round(e.y / 100, 1), round(e.z / 100, 1)],
                    "start_tangent_dir": [round(v, 2) for v in (st.normal().x, st.normal().y)],
                    "end_tangent_dir": [round(v, 2) for v in (et.normal().x, et.normal().y)]})
    return out


def touch(actor):
    """Set each control point's location to itself: set_editor_property runs PostEditChangeProperty, which is
    what rebuilds the spline points, meshes and the landscape's splines layer."""
    _, cps, segs = spline_objects(actor)
    for cp in cps:
        cp.set_editor_property("location", cp.get_editor_property("location"))
    for s in segs:
        s.set_editor_property("raise_terrain", True)


def add_spline_component(actor):
    sds = unreal.get_engine_subsystem(unreal.SubobjectDataSubsystem)
    handles = sds.k2_gather_subobject_data_for_instance(actor)
    params = unreal.AddNewSubobjectParams(parent_handle=handles[0], new_class=unreal.SplineComponent,
                                          blueprint_context=None)
    handle, fail = sds.add_new_subobject(params)
    if str(fail):
        raise RuntimeError("add_new_subobject: %s" % fail)
    return unreal.SubobjectDataBlueprintFunctionLibrary.get_object(sds.k2_find_subobject_data_from_handle(handle))


# ------------------------------------------------------------------------------------------------ the probe
COMP_NAME = "RootComponent0"
PATCH_LAYER, BASE_LAYER = "Patches", "Layer"  # replaced by what the survey finds
VIEWS = []
IMPORTS = [0]
KEEP = []


def setup():
    """Open the scene setup_scene.py saved. At the top level of the script, not from the tick callback, as
    run_material_e2e.py does."""
    rec("setup", "load_copy", les.load_level(MAP))
    rec("setup", "working_world", world().get_path_name())
    if not world().get_path_name().startswith(MAP + "."):
        raise RuntimeError("not working on the /Game copy; stopping before any change")


def probe():
    global COMP_NAME, PATCH_LAYER, BASE_LAYER
    if "error" in R:
        return
    land = landscape()
    o, e = land.get_actor_bounds(False)
    rec("survey", "landscape", {"name": land.get_name(), "label": land.get_actor_label(),
                                "bounds_m": [round(e.x / 50, 1), round(e.y / 50, 1)],
                                "centre_m": [round(o.x / 100, 1), round(o.y / 100, 1)],
                                "scale": str(land.get_actor_transform().scale3d)})
    rec("survey", "landscape_package_external (World Partition, one file per actor)", land.is_package_external())
    layers = edit_layers()
    rec("survey", "edit_layers", layers)
    PATCH_LAYER = [l["name"] for l in layers if l.get("class") == "LandscapePatchEditLayer"][0]
    BASE_LAYER = [l["name"] for l in layers if l.get("class") == "LandscapeEditLayer"][0]
    rec("survey", "landscape libraries and subsystems in the Python module", [
        n for n in dir(unreal) if "andscape" in n and any(k in n for k in ("Library", "Subsystem", "Blueprint"))])
    for fn in ("CreateLayer", "CreateEditLayer", "AddEditLayer", "CreateDefaultLayer", "ClearEditLayer",
               "ReorderLayer", "RequestSplineLayerUpdate"):
        attempt("survey", "landscape.call_method(%s)" % fn, lambda fn=fn: str(land.call_method(fn)))
    targets = [str(n) for n in land.get_target_layer_names()]
    rec("survey", "target_layers", targets)
    rec("survey", "existing_spline_actors", [a.get_actor_label() for a in eas.get_all_level_actors()
                                             if isinstance(a, unreal.LandscapeSplineActor)])
    rec("survey", "landscape_create_add_clear", [m for m in dir(land) if any(
        k in m for k in ("create", "add_", "clear", "delete", "spline", "edit_layer", "reserve"))])
    rec("survey", "editor_apply_spline_doc", (unreal.Landscape.editor_apply_spline.__doc__ or "").strip()[:1500])
    for prop in ("spline_component", "landscape_guid", "edit_layers", "landscape_splines_target_layer_guid"):
        attempt("survey", "landscape.get_editor_property(%s)" % prop, lambda p=prop: str(land.get_editor_property(p))[:300])

    # ---- paths (as Tir would send them) and where to measure
    path_a = make_path("Ridge Road", -0.15, 0.06, 16.0, 12.0, -5.0)
    path_a2 = make_path("Ridge Road", -0.35, 0.06, 16.0, 12.0, -5.0)  # the same path moved, for q5
    path_b = make_path("Valley Track", 0.2, -0.05, 16.0, 12.0, -5.0)
    path_b2 = make_path("Valley Track", 0.38, -0.05, 16.0, 12.0, -5.0)
    R["paths"] = {"A": path_a, "A_moved": path_a2, "B": path_b, "B_moved": path_b2}
    on = {k: samples(p)[0] for k, p in (("A", path_a), ("A2", path_a2), ("B", path_b), ("B2", path_b2))}
    off = {k: samples(p)[1] for k, p in (("A", path_a), ("B", path_b))}
    # Paint the target layer that is weakest along the paths, so a painted stripe would show.
    weak = sorted(targets, key=lambda n: sum(paint_weight(n, x, y) for x, y in on["A"] + on["B"]))
    layer = weak[0] if weak else "None"
    R["paint_layer"] = layer

    def snap(keys=("A", "A2", "B", "B2")):
        d = {k + "_on": heights(on[k]) for k in keys}
        if targets:
            d.update({k + "_paint_" + layer: [paint_weight(layer, x, y) for x, y in on[k]] for k in keys})
        return d

    def under_patch(out, keys=("A", "A2", "B", "B2")):
        """Measure with Tir's patch layer hidden, i.e. what the layers under it hold."""
        lay = edit_layer(PATCH_LAYER)
        lay.set_editor_property("visible", False)
        settle()
        yield 20
        settle()
        yield 10
        out.update(snap(keys))
        lay.set_editor_property("visible", True)
        settle()
        yield 20

    hidden = {}
    rec("q2", "before (heights m, paint weights)", snap())
    yield from under_patch(hidden)
    rec("q2", "before, patch layer hidden", hidden)
    R["off_before"] = {k: heights(v) for k, v in off.items()}

    # ---- q1_t3d: path A as Landscape Splines
    z_a = [ground_cm(p) + p["z_offset_m"] * 100.0 for p in path_a["points"]]
    rec("q1_t3d", "control point z (m): ground + z_offset", [round(z / 100.0, 2) for z in z_a])
    made = attempt("q1_t3d", "level import", lambda: [a.get_actor_label() for a in import_t3d(
        path_t3d(path_a, z_a, "TirPath_RidgeRoad", land, layer), "path-a.t3d")])
    actor_a = spline_actor("TirPath_RidgeRoad")
    rec("q1_t3d", "actor found", actor_a is not None)
    if actor_a is None:
        return
    attempt("q1_t3d", "set landscape_actor", lambda: actor_a.set_editor_property("landscape_actor", land))
    attempt("q1_t3d", "touch control points", lambda: touch(actor_a) or "ok")
    rec("q1_t3d", "read back", describe(actor_a))
    # ---- q4: a spline mesh on each segment, from Python
    attempt("q4", "assign Plane to segments", lambda: set_meshes(actor_a))
    settle()
    yield 60
    settle()
    yield 30
    attempt("q4", "spline mesh components", lambda: len(actor_a.get_components_by_class(
        unreal.LandscapeSplinesComponent)[0].get_spline_mesh_components()))
    attempt("q4", "first meshes (local start/end, tangent directions)", lambda: mesh_report(actor_a)[:4])
    attempt("q4", "spline mesh world bounds vs path", lambda: mesh_bounds(actor_a))
    rec("q2", "after landscape splines (A)", snap(("A",)))
    hidden = {}
    yield from under_patch(hidden, ("A",))
    rec("q2", "after landscape splines (A), patch layer hidden", hidden)
    rec("q2", "edit layers after landscape splines", edit_layers())

    # ---- q2_apply: path B through Landscape.editor_apply_spline with an ordinary SplineComponent
    holder = eas.spawn_actor_from_class(unreal.Actor, unreal.Vector(0, 0, 0))
    holder.set_actor_label("TirPath_ValleyTrack")
    holder.tags = [TAG]
    sc = attempt("q2_apply", "add SplineComponent", lambda: add_spline_component(holder))
    info = None
    tl = land.get_editor_property("target_layers")
    for k in tl.keys():
        if str(k) == layer:
            info = tl[k].get_editor_property("layer_info_obj")
    rec("q2_apply", "paint_layer_info", info.get_path_name() if info else None)
    span = eas.spawn_actor_from_class(unreal.Actor, unreal.Vector(0, 0, 0))
    span_sc = add_spline_component(span)
    lower = BASE_LAYER

    def apply_path(path, edit_layer, keep=None):
        """One editor_apply_spline call per span, so each point keeps its own width; tangents from the whole
        path's spline so the spans join smoothly. keep: a SplineComponent to hold the whole path."""
        z = [ground_cm(p) + p["z_offset_m"] * 100.0 for p in path["points"]]
        full = keep or span_sc
        full.clear_spline_points(True)
        for p, zz in zip(path["points"], z):
            full.add_spline_point(unreal.Vector(p["pos_m"][0] * 100, p["pos_m"][1] * 100, zz),
                                  unreal.SplineCoordinateSpace.WORLD, False)
        full.update_spline()
        n = full.get_number_of_spline_points()
        tangents = [full.get_tangent_at_spline_point(i, unreal.SplineCoordinateSpace.WORLD) for i in range(n)]
        locs = [full.get_location_at_spline_point(i, unreal.SplineCoordinateSpace.WORLD) for i in range(n)]
        for i in range(n - 1):
            span_sc.clear_spline_points(True)
            span_sc.add_spline_point(locs[i], unreal.SplineCoordinateSpace.WORLD, False)
            span_sc.add_spline_point(locs[i + 1], unreal.SplineCoordinateSpace.WORLD, False)
            span_sc.set_tangents_at_spline_point(0, tangents[i], tangents[i], unreal.SplineCoordinateSpace.WORLD, False)
            span_sc.set_tangents_at_spline_point(1, tangents[i + 1], tangents[i + 1], unreal.SplineCoordinateSpace.WORLD,
                                                 False)
            span_sc.update_spline()
            pa, pb = path["points"][i], path["points"][i + 1]
            land.editor_apply_spline(span_sc, pa["width_m"] * 50.0, pb["width_m"] * 50.0,
                                     pa["side_falloff_m"] * 100.0, pb["side_falloff_m"] * 100.0,
                                     0.0, 0.0, 20, True, True, info, edit_layer)
        return {"spans": n - 1, "target_z_m": [round(v / 100.0, 2) for v in z], "edit_layer": edit_layer}
    if sc:
        attempt("q2_apply", "editor_apply_spline per span into %r" % lower, lambda: apply_path(path_b, lower, sc))
        settle()
        yield 30
        settle()
        yield 10
        rec("q2_apply", "after apply (B)", snap(("B",)))
        hidden = {}
        yield from under_patch(hidden, ("B",))
        rec("q2_apply", "after apply (B), patch layer hidden", hidden)
        attempt("q2_apply", "apply the same path again", lambda: apply_path(path_b, lower))
        settle()
        yield 30
        hidden = {}
        yield from under_patch(hidden, ("B",))
        rec("q2_apply", "after second apply (B), patch layer hidden", hidden)
        attempt("q2_apply", "editor_apply_spline into Tir's patch layer %r" % PATCH_LAYER,
                lambda: apply_path(path_b, PATCH_LAYER))
        attempt("q2_apply", "editor_apply_spline into a missing edit layer 'TirPaths'",
                lambda: apply_path(path_b, "TirPaths"))
        rec("q2_apply", "edit layers after", edit_layers())

    # ---- q5: re-push
    attempt("q5", "import path A again without deleting", lambda: [a.get_actor_label() for a in import_t3d(
        path_t3d(path_a, z_a, "TirPath_RidgeRoad", land, layer), "path-a-again.t3d")])
    rec("q5", "Landscape spline actors tagged TirPath, after the second import",
        [a.get_actor_label() + " (" + a.get_name() + ")" for a in tagged() if isinstance(a, unreal.LandscapeSplineActor)])

    def replace():
        gone = []
        for a in tagged():
            if isinstance(a, unreal.LandscapeSplineActor) and a.get_actor_label() == "TirPath_RidgeRoad":
                gone.append(a.get_name())
                eas.destroy_actor(a)
        z2 = [ground_cm(p) + p["z_offset_m"] * 100.0 for p in path_a2["points"]]
        made = import_t3d(path_t3d(path_a2, z2, "TirPath_RidgeRoad", land, layer), "path-a-moved.t3d")
        for a in made:
            a.set_editor_property("landscape_actor", land)
            touch(a)
            set_meshes(a)
        return {"deleted": gone, "imported": [a.get_name() for a in made]}
    attempt("q5", "delete by label and tag, import the moved path", replace)
    rec("q5", "Landscape spline actors tagged TirPath, after replace",
        [a.get_actor_label() + " (" + a.get_name() + ")" for a in tagged() if isinstance(a, unreal.LandscapeSplineActor)])
    if sc:
        attempt("q5", "apply the moved path B", lambda: apply_path(path_b2, lower, sc))
    settle()
    yield 60
    settle()
    yield 20
    hidden = {}
    yield from under_patch(hidden)
    rec("q5", "after replace and moved apply, patch layer hidden", hidden)
    actor_a = spline_actor("TirPath_RidgeRoad")
    if actor_a:
        rec("q5", "read back", describe(actor_a))
    eas.destroy_actor(span)

    # ---- q3: save /Game only
    wp = world().get_path_name()
    if not wp.startswith(MAP + "."):
        raise RuntimeError("refusing to save: the world is %s" % wp)
    rec("q3", "save_map", unreal.EditorLoadingAndSavingUtils.save_map(world(), MAP))
    rec("q3", "save_directory /Game/", unreal.EditorAssetLibrary.save_directory("/Game/", True, True))
    saved = {"with_patch": snap(), "on": on}
    hidden = {}
    yield from under_patch(hidden)
    saved["patch_hidden"] = hidden
    saved["actor"] = describe(actor_a) if actor_a else None
    saved["spline_points_B"] = sc.get_number_of_spline_points() if sc else None
    R["saved"] = saved
    with open(os.path.join(OUT, "saved.json"), "w") as fh:
        json.dump(saved, fh, indent=1, default=str)
    VIEWS.extend([("a-landscape-splines", on["A2"][1], on["A2"][2], False),
                  ("b-apply-spline", on["B2"][1], on["B2"][2], True)])

    # ---- q1_python (after the save, so its test actor is never saved)
    sa = attempt("q1_python", "spawn LandscapeSplineActor",
                 lambda: eas.spawn_actor_from_class(unreal.LandscapeSplineActor, unreal.Vector(0, 0, 0)))
    if sa:
        comps = sa.get_components_by_class(unreal.LandscapeSplinesComponent)
        rec("q1_python", "components", [c.get_name() for c in comps])
        if comps:
            COMP_NAME = comps[0].get_name()
            comp = comps[0]
            attempt("q1_python", "set landscape_actor", lambda: sa.set_editor_property("landscape_actor", land))
            cp = attempt("q1_python", "new_object ControlPoint", lambda: unreal.new_object(
                unreal.LandscapeSplineControlPoint, outer=comp, name="PyCP_0"))
            cp1 = unreal.new_object(unreal.LandscapeSplineControlPoint, outer=comp, name="PyCP_1") if cp else None
            if cp:
                attempt("q1_python", "cp.set location/width/side_falloff/rotation", lambda: [
                    cp.set_editor_property("location", unreal.Vector(o.x, o.y, o.z)),
                    cp.set_editor_property("width", 500.0), cp.set_editor_property("side_falloff", 1000.0),
                    cp.set_editor_property("rotation", unreal.Rotator(roll=0, pitch=0, yaw=30))] and "set")
            for prop in ("control_points", "segments"):
                attempt("q1_python", "comp.get_editor_property(%s)" % prop,
                        lambda p=prop: str(comp.get_editor_property(p)))
                attempt("q1_python", "comp.set_editor_property(%s)" % prop,
                        lambda p=prop: comp.set_editor_property(p, [cp]))
            attempt("q1_python", "cp.get_editor_property(connected_segments)",
                    lambda: str(cp.get_editor_property("connected_segments")))
            seg = attempt("q1_python", "new_object Segment", lambda: unreal.new_object(
                unreal.LandscapeSplineSegment, outer=comp, name="PySeg_0"))
            conn = unreal.LandscapeSplineSegmentConnection()
            attempt("q1_python", "connection.set_editor_property(control_point)",
                    lambda: conn.set_editor_property("control_point", cp))
            attempt("q1_python", "connection.import_text(ControlPoint=...)", lambda: (
                conn.import_text("(ControlPoint=%s,TangentLen=1000.0)" % cp.get_path_name()), conn.export_text())[1])
            if seg:
                attempt("q1_python", "segment.get_editor_property(connections)",
                        lambda: str(seg.get_editor_property("connections")))
                c1 = unreal.LandscapeSplineSegmentConnection()
                c1.import_text("(ControlPoint=%s,TangentLen=-1000.0)" % cp1.get_path_name())
                attempt("q1_python", "segment.set_editor_property(connections, [c0, c1])",
                        lambda: (seg.set_editor_property("connections", [conn, c1]),
                                 [c.export_text() for c in seg.get_editor_property("connections")])[1])
            attempt("q1_python", "spline meshes after pure-Python build", lambda: len(comp.get_spline_mesh_components()))
        attempt("q1_python", "destroy test actor", lambda: eas.destroy_actor(sa))




def edit_layer(name):
    for lay in landscape().get_edit_layers_bp() or []:
        if (str(lay.get_name_bp()) if hasattr(lay, "get_name_bp") else lay.get_name()) == name:
            return lay
    raise RuntimeError("no edit layer %s" % name)


def spline_actor(label):
    found = [a for a in tagged() if isinstance(a, unreal.LandscapeSplineActor) and a.get_actor_label() == label]
    return found[0] if found else None


def set_meshes(actor):
    plane = unreal.EditorAssetLibrary.load_asset("/Engine/BasicShapes/Plane")
    _, cps, segs = spline_objects(actor)
    for cp in cps:
        # The spline is 5 m under the ground (a cut) and nothing deforms the landscape, so lift the meshes
        # 5.5 m to show them on the surface.
        cp.set_editor_property("segment_mesh_offset", 550.0)
    for s in segs:
        entry = unreal.LandscapeSplineMeshEntry()
        entry.set_editor_property("mesh", plane)
        entry.set_editor_property("scale_to_width", True)
        entry.set_editor_property("forward_axis", unreal.SplineMeshAxis.X)
        entry.set_editor_property("up_axis", unreal.SplineMeshAxis.Z)
        s.set_editor_property("place_spline_meshes_in_streaming_levels", False)
        s.set_editor_property("spline_meshes", [entry])
    return len(segs)


def mesh_bounds(actor):
    comp = actor.get_components_by_class(unreal.LandscapeSplinesComponent)[0]
    xs, ys, zs = [], [], []
    for m in comp.get_spline_mesh_components():
        c = m.get_world_location()
        xs.append(c.x)
        ys.append(c.y)
        zs.append(c.z)
    if not xs:
        return None
    return {"meshes": len(xs), "x_m": [round(min(xs) / 100, 1), round(max(xs) / 100, 1)],
            "y_m": [round(min(ys) / 100, 1), round(max(ys) / 100, 1)],
            "z_m": [round(min(zs) / 100, 1), round(max(zs) / 100, 1)]}


# ------------------------------------------------------------------------------------------------ render
def capture_setup():
    actor = eas.spawn_actor_from_class(unreal.SceneCapture2D, unreal.Vector(0, 0, 0), unreal.Rotator(0, 0, 0))
    comp = actor.get_editor_property("capture_component2d")
    rt = unreal.RenderingLibrary.create_render_target2d(world(), 1280, 720, unreal.TextureRenderTargetFormat.RTF_RGBA8)
    comp.set_editor_property("texture_target", rt)
    comp.set_editor_property("capture_source", unreal.SceneCaptureSource.SCS_FINAL_COLOR_LDR)
    comp.set_editor_property("capture_every_frame", False)
    comp.set_editor_property("capture_on_movement", False)
    comp.set_editor_property("show_flag_settings", [unreal.EngineShowFlagsSetting(show_flag_name=f, enabled=False)
                                                    for f in ("DepthOfField", "MotionBlur")])
    pps = comp.get_editor_property("post_process_settings")
    for k, v in (("depth_of_field_fstop", 32.0), ("motion_blur_amount", 0.0), ("auto_exposure_bias", 1.0)):
        pps.set_editor_property("override_" + k, True)
        pps.set_editor_property(k, v)
    comp.set_editor_property("post_process_settings", pps)
    # Daylight, in memory only (the level was saved before the render and is not saved again).
    for a in eas.get_all_level_actors():
        if a.get_components_by_class(unreal.DirectionalLightComponent):
            a.set_actor_rotation(unreal.Rotator(roll=0.0, pitch=-40.0, yaw=-60.0), False)
    return actor, comp, rt


def render():
    actor, comp, rt = capture_setup()
    files = []
    for name, (x0, y0), (x1, y1), hide_patch in VIEWS:
        if hide_patch:
            # editor_apply_spline wrote into the layer under Tir's patch; show that layer.
            edit_layer(PATCH_LAYER).set_editor_property("visible", False)
            settle()
            yield 30
        x, y = (x0 + x1) / 2, (y0 + y1) / 2
        g = (trace_z(x, y) or 0.0) * 100.0
        for suffix, eye in (("oblique", unreal.Vector(x - 9000.0, y - 12000.0, g + 9000.0)),
                            ("top", unreal.Vector(x, y - 1.0, g + 30000.0))):
            tgt = unreal.Vector(x, y, g)
            actor.set_actor_location_and_rotation(eye, unreal.MathLibrary.find_look_at_rotation(eye, tgt), False, False)
            comp.set_editor_property("fov_angle", 60.0)
            unreal.AutomationLibrary.finish_loading_before_screenshot()
            for _ in range(40):
                comp.capture_scene()
                yield 1
            fname = "%s-%s.png" % (name, suffix)
            unreal.RenderingLibrary.export_render_target(world(), rt, OUT, fname)
            files.append(fname)
            L("render wrote %s" % os.path.join(OUT, fname))
        if hide_patch:
            edit_layer(PATCH_LAYER).set_editor_property("visible", True)
    eas.destroy_actor(actor)
    R["renders"] = files


def flow():
    try:
        yield from probe()
        yield 10
        yield from render()
    except Exception:
        R["error"] = traceback.format_exc()
        L("FAILED %s" % R["error"])
    with open(os.path.join(OUT, "probe.json"), "w") as fh:
        json.dump(R, fh, indent=1, default=str)
    L("done")


try:
    setup()
except Exception:
    R["error"] = traceback.format_exc()
    L("FAILED %s" % R["error"])
GEN = flow()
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
