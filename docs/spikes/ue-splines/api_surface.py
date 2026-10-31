# Lists the Landscape-spline API that UE 5.8's Python exposes, headless, without changing anything.
# Run with -ExecutePythonScript. Writes <TIR_SPLINE_OUT>/api-surface.json and logs "TIRSPA" lines.
import os, json
import unreal

out_dir = os.environ["TIR_SPLINE_OUT"]
L = lambda s: unreal.log("TIRSPA " + str(s))
KEYS = ("spline", "segment", "control", "layer", "edit")


def members(cls, keys=None):
    names = [m for m in dir(cls) if not m.startswith("_")]
    return [m for m in names if not keys or any(k in m.lower() for k in keys)]


def props(cls):
    """Editor properties from the class docstring (the 'Editor Properties:' block)."""
    doc = getattr(cls, "__doc__", "") or ""
    if "Editor Properties:" not in doc:
        return []
    lines = doc.split("Editor Properties:")[-1].splitlines()
    return [l.strip() for l in lines if l.strip().startswith("- ``")]


res = {"engine": unreal.SystemLibrary.get_engine_version(), "classes": {}}
for name in ("LandscapeSplinesComponent", "LandscapeSplineControlPoint", "LandscapeSplineSegment",
             "LandscapeSplineActor", "LandscapeSplineConnection", "LandscapeSplineSegmentConnection",
             "LandscapeSplineMeshEntry", "LandscapeSplineInterpPoint", "LandscapeSplineMeshComponent",
             "LandscapeSplineCookedPoint", "LandscapeSplineSubsystem", "LandscapeEditorLibrary",
             "LandscapeSplineMeshOrientation", "LandscapeEditLayerSplines", "LandscapeSplinesEditLayer",
             "LandscapeEditLayerBase", "LandscapeEditLayer", "LandscapeEditLayerPersistent",
             "LandscapeLayerInfoObject", "LandscapeSubsystem", "LandscapeEditorSubsystem",
             "SplineMeshComponent", "ControlPointMeshComponent"):
    c = getattr(unreal, name, None)
    if c is None:
        res["classes"][name] = None
        L("%s: MISSING" % name)
        continue
    res["classes"][name] = {"members": members(c), "editor_properties": props(c)}
    L("%s members: %s" % (name, ", ".join(members(c))))
    L("%s editor properties: %s" % (name, " | ".join(props(c))))
for name in ("Landscape", "LandscapeProxy"):
    c = getattr(unreal, name)
    res["classes"][name] = {"members": members(c, KEYS),
                            "editor_properties": [p for p in props(c) if any(k in p.lower() for k in KEYS)]}
    L("%s spline/layer members: %s" % (name, ", ".join(res["classes"][name]["members"])))
    L("%s spline/layer properties: %s" % (name, " | ".join(res["classes"][name]["editor_properties"])))
res["module_spline_names"] = [n for n in dir(unreal) if "spline" in n.lower() and "landscape" in n.lower()]
L("module landscape-spline names: %s" % res["module_spline_names"])
res["module_editlayer_names"] = [n for n in dir(unreal) if "editlayer" in n.lower()]
L("module edit-layer names: %s" % res["module_editlayer_names"])
os.makedirs(out_dir, exist_ok=True)
with open(os.path.join(out_dir, "api-surface.json"), "w") as fh:
    json.dump(res, fh, indent=1)
L("done")
