# Which actor object names a level T3D import accepts. Run after probe_splines.py (it reads that run's
# path-a.t3d): docs/spikes/ue-splines/run.sh exec t3d_name_rule.py
# Opens /Game/TirSplines/SplineMap, imports the same LandscapeSplineActor T3D under different Name= values from
# a tick, and logs which ones made an actor ("TIRSPN" lines). Saves nothing.
import os, re
import unreal

OUT = os.environ["TIR_SPLINE_OUT"]
eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
L = lambda s: unreal.log("TIRSPN " + str(s))
L("load %s" % unreal.get_editor_subsystem(unreal.LevelEditorSubsystem).load_level("/Game/TirSplines/SplineMap"))
TEXT = open(os.path.join(OUT, "path-a.t3d")).read()
NAMES = ["TirPath_RidgeRoad_T1", "TirPathRidgeRoad8", "TirPath_RidgeRoad", "TirPath_RidgeRoad_7", "TirRoadT1",
         "Tir_Path_Road", "TirPath_RidgeRoad"]
KEEP = []  # import tasks stay referenced until exit


def imp(name, i):
    path = os.path.join(OUT, "name-rule-%d.t3d" % i)
    with open(path, "w") as fh:
        fh.write(re.sub(r"(Begin Actor Class=\S+ Name=)\S+", r"\g<1>" + name, TEXT, count=1))
    before = set(a.get_path_name() for a in eas.get_all_level_actors())
    task = unreal.AssetImportTask()
    KEEP.append(task)
    for key, value in (("filename", path), ("destination_path", "/Game/TirImport"), ("automated", True),
                       ("save", False), ("factory", unreal.LevelFactory())):
        task.set_editor_property(key, value)
    unreal.AssetToolsHelpers.get_asset_tools().import_asset_tasks([task])
    eas.select_nothing()
    made = [a.get_name() for a in eas.get_all_level_actors() if a.get_path_name() not in before]
    L("Name=%s: made %s" % (name, made))


st = {"t": 0, "i": 0, "busy": False}


def tick(dt):
    # An import pumps Slate, which calls this callback again from inside itself.
    if st["busy"]:
        return
    st["t"] += 1
    if st["t"] % 5:
        return
    st["busy"] = True
    try:
        if st["i"] < len(NAMES):
            imp(NAMES[st["i"]], st["i"])
            st["i"] += 1
        else:
            L("done")
            unreal.unregister_slate_post_tick_callback(handle)
            unreal.SystemLibrary.quit_editor()
    finally:
        st["busy"] = False


handle = unreal.register_slate_post_tick_callback(tick)
