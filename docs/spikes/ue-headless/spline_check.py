# Checks the Landscape Splines tir_import.py made against the push in a bridge folder (used by run_splines.py and
# run_splines_reload.py). Expected positions are worked out here from the raw sidecar, not by tir_import's own
# parser: the landscape's first vertex plus the point in centimetres at the push's Size in Unreal.
import json
import os

import unreal

import tir_import

# Control points must be where the sidecar puts them to within this, centimetres.
POS_TOL_CM = 1.0
# The ground under each control point (line traces against the landscape) against the point's height. Tir samples
# its own build; Unreal keeps only its landscape's vertices (the probe level's 255 x 382 stretched over 12 km: cells
# of 31 x 47 m), and the paths run along crests, so a couple of metres is expected (2.1 m measured with the
# half-cell correction, 4.6 m without it). The median must be within this many metres (times Size in Unreal) ...
GROUND_MEDIAN_TOL_M = 4.0
# ... and under this share of the median at the mirrored points (x and y flipped across the terrain), which shows
# the frame is the right way round: a flipped or offset frame lands the points on unrelated ground.
MIRROR_SHARE = 0.25
# Road meshes: every control point must be the start or end of one of the spline's meshes, to within this many
# centimetres across. The meshes then follow the spline, which sits on the ground.
MESH_END_TOL_CM = 2.0
# ... and the mesh must not stand more than this many metres above the point.
MESH_TOP_TOL_M = 1.5


def expected(folder):
    latest = json.load(open(os.path.join(folder, "latest.json")))
    meta = json.load(open(tir_import.inside(folder, latest["sidecar"])))
    ue = meta["ue"]
    s = float(ue.get("scale", 1.0))
    return ue.get("paths") or [], s, [float(v) * 100.0 * s for v in meta["extent"]["size_m"]]


def trace_z_m(world, x, y, ignore):
    hit = unreal.SystemLibrary.line_trace_single(
        world, unreal.Vector(x, y, 1.0e7), unreal.Vector(x, y, -1.0e7),
        unreal.TraceTypeQuery.TRACE_TYPE_QUERY1, False, ignore, unreal.DrawDebugTrace.NONE, True)
    hit = hit[0] if isinstance(hit, tuple) else hit
    t = hit.to_tuple() if hit is not None else None
    return t[4].z / 100.0 if t and t[0] else None


def median(v):
    v = sorted(v)
    return v[len(v) // 2] if v else None


def check(folder, want_meshes=False):
    paths, s, ext = expected(folder)
    land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
    world = tir_import.get_world()
    cx, cy = tir_import.terrain_corner(land)
    actors = tir_import.tir_spline_actors()
    res = {"want_paths": len(paths), "actors": len(actors), "paths": [], "ok": len(actors) == len(paths)}
    for p in paths:
        tag = "TirPathId:%s" % p["id"]
        mine = [a for a in actors if a.actor_has_tag(tag)]
        r = {"id": p["id"], "want_points": len(p["points"]), "actors": len(mine)}
        res["paths"].append(r)
        if len(mine) != 1:
            res["ok"] = False
            continue
        a = mine[0]
        comp, cps, segs = tir_import.spline_objects(a)
        r["points"], r["segments"] = len(cps), len(segs)
        r["landscape"] = (lambda l: l.get_name() if l else None)(a.get_editor_property("landscape_actor"))
        # The label carries the path's name as typed, accents and all.
        r["label"] = a.get_actor_label()
        r["label_ok"] = r["label"] == "TirPath " + p["name"]
        worst, ground, mirror, lift = 0.0, [], [], []
        # The ground alone: every spline actor (and its meshes) is ignored, the student's copies included.
        splines = [x for x in tir_import.all_actors() if isinstance(x, unreal.LandscapeSplineActor)]
        others = [x for x in splines if x != a]
        for cp, q in zip(cps, p["points"]):
            loc = cp.get_editor_property("location")
            want = (cx + q["pos_m"][0] * 100.0 * s, cy + q["pos_m"][1] * 100.0 * s, q["z_m"] * 100.0 * s)
            worst = max(worst, abs(loc.x - want[0]), abs(loc.y - want[1]), abs(loc.z - want[2]))
            # Ignore the spline actor so a mesh along it is not hit instead of the ground.
            g = trace_z_m(world, loc.x, loc.y, splines)
            if g is not None:
                ground.append(abs(g - loc.z / 100.0))
            m = trace_z_m(world, 2.0 * cx + ext[0] - loc.x, 2.0 * cy + ext[1] - loc.y, splines)
            if want_meshes:
                # The top of this spline's own road mesh (its collision) above the point. Scale to width grows the
                # plane's thin collision box with the path's width: unflattened it stood 29 m up on the 3 km wide
                # paths here; tir_import flattens it (ROAD_MESH_FLATTEN), so it stays within a metre or so.
                h = trace_z_m(world, loc.x, loc.y, others)
                if h is not None:
                    lift.append(h - loc.z / 100.0)
            if m is not None:
                mirror.append(abs(m - loc.z / 100.0))
        r["worst_pos_cm"] = round(worst, 3)
        r["ground_traced"] = len(ground)
        r["ground_median_m"] = round(median(ground), 2) if ground else None
        r["ground_max_m"] = round(max(ground), 2) if ground else None
        r["mirrored_median_m"] = round(median(mirror), 2) if mirror else None
        r["mesh_collision_top_median_m"] = round(median(lift), 2) if lift else None
        ends = []
        for m in comp.get_spline_mesh_components():
            # The ends are in the mesh component's own space.
            t = m.get_world_transform()
            ends += [unreal.MathLibrary.transform_location(t, m.get_start_position()),
                     unreal.MathLibrary.transform_location(t, m.get_end_position())]
        r["mesh_ends_off_cm"] = round(max(
            min(((e.x - c.get_editor_property("location").x) ** 2 + (e.y - c.get_editor_property("location").y) ** 2)
                ** 0.5 for e in ends) for c in cps), 3) if ends and cps else None
        # Meshes the student would see in game: the segments' own mesh entries (with none, the editor draws its
        # own editor-only ribbon, which also shows up as spline mesh components).
        r["segment_meshes"] = sum(len(sg.get_editor_property("spline_meshes")) for sg in segs)
        r["mesh_components"] = len(comp.get_spline_mesh_components())
        r["raise_or_lower"] = any(o.get_editor_property("raise_terrain") or o.get_editor_property("lower_terrain")
                                  for o in cps + segs)
        r["ok"] = (len(cps) == len(p["points"]) and len(segs) == len(p["points"]) - 1
                   and r["landscape"] == land.get_name() and worst <= POS_TOL_CM and r["label_ok"]
                   and len(ground) == len(cps) and r["mirrored_median_m"] is not None
                   and r["ground_median_m"] <= GROUND_MEDIAN_TOL_M * s
                   and r["ground_median_m"] < MIRROR_SHARE * r["mirrored_median_m"]
                   and (not want_meshes or (r["mesh_ends_off_cm"] is not None
                                            and r["mesh_ends_off_cm"] <= MESH_END_TOL_CM
                                            and r["mesh_collision_top_median_m"] is not None
                                            and r["mesh_collision_top_median_m"] <= MESH_TOP_TOL_M))
                   and (r["segment_meshes"] > 0) == want_meshes and not r["raise_or_lower"])
        res["ok"] = res["ok"] and r["ok"]
    return res
