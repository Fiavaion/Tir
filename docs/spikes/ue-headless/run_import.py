# Loads a sample level that contains a Landscape, then runs the Tír fallback importer.
import unreal, os, sys, runpy
here = os.path.dirname(os.path.abspath(__file__))
unreal.log("TIRRUN loading level")
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
ok = les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest")
unreal.log(f"TIRRUN load_level -> {ok}")
sub = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
ls = [a for a in sub.get_all_level_actors() if isinstance(a, unreal.LandscapeProxy)]
unreal.log(f"TIRRUN landscapes: {[a.get_name() for a in ls]}")
for a in ls:
    try:
        comps = a.get_components_by_class(unreal.LandscapeComponent)
        unreal.log(f"TIRRUN {a.get_name()} components={len(comps)} transform={a.get_actor_transform()}")
        if isinstance(a, unreal.Landscape):
            layers = a.get_edit_layers_bp()
            unreal.log(f"TIRRUN edit layers: {[(str(l), [m for m in dir(l) if 'name' in m.lower()]) for l in layers]}")
            for l in layers:
                for m in ("get_name", "get_fname"):
                    try: unreal.log(f"TIRRUN layer {m}: {getattr(l, m)()}")
                    except Exception as e: unreal.log(f"TIRRUN layer {m} failed: {e}")
    except Exception as e:
        unreal.log(f"TIRRUN inspect failed: {e}")
sidecar = os.path.join(here, "out", "alpine-range.json")
if os.environ.get("TIR_FIT"):  # test only: fit the sample landscape to the sidecar's recommended import transform
    import json
    _u = json.load(open(sidecar))["ue"]
    for a in ls:
        if isinstance(a, unreal.Landscape):
            a.set_actor_transform(unreal.Transform(unreal.Vector(0, 0, _u["location_z_cm"]), unreal.Rotator(0, 0, 0),
                unreal.Vector(_u["xy_scale"], _u["xy_scale"], _u["z_scale"])), False, False)
            unreal.log(f"TIRRUN fitted landscape {a.get_actor_transform()}")
mode = os.environ.get("TIR_MODE", "probe")
sys.argv = ["tir_import.py", sidecar] + (["--probe"] if mode == "probe" else [])
os.environ["TIR_SIDECAR"] = sidecar
unreal.log(f"TIRRUN running tir_import.py argv={sys.argv}")
try:
    runpy.run_path(os.path.join(here, "out", "tir_import.py"), run_name="__main__")
except SystemExit as e:
    unreal.log(f"TIRRUN importer exit {e}")
except Exception as e:
    import traceback; unreal.log(f"TIRRUN importer exception: {traceback.format_exc()}")
unreal.log("TIRRUN done")
