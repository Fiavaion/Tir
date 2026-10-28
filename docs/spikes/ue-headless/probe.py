import unreal, os
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "tir_probe.log")
lines = []
def log(s):
    lines.append(str(s)); unreal.log("TIRPROBE " + str(s))
log("engine " + unreal.SystemLibrary.get_engine_version())
for cls_name in ["Landscape", "LandscapeProxy", "RenderingLibrary", "LandscapeTexturePatch", "LandscapePatchEditLayer", "LandscapeEditLayerBase", "LandscapeEditorSubsystem", "LandscapeSubsystem", "EditorLevelLibrary", "EditorActorSubsystem", "LevelEditorSubsystem", "LandscapeImportHelper", "LandscapeEditLayer"]:
    cls = getattr(unreal, cls_name, None)
    if cls is None:
        log(f"{cls_name}: MISSING"); continue
    members = [m for m in dir(cls) if any(k in m.lower() for k in ("layer","import","heightmap","render_target","texture","create","spawn","patch","landscape"))]
    log(f"{cls_name}: {members}")
try:
    sub = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
    actors = sub.get_all_level_actors()
    log(f"actors in level: {len(actors)}")
except Exception as e:
    log(f"actor listing failed: {e}")
open(out, "w").write("\n".join(lines) + "\n")
log("done")
