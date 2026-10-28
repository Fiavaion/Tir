# Tir -> Unreal import fallback. Runs inside the UE 5.8 editor (Python plugin enabled).
# Usage: UnrealEditor-Cmd Proj.uproject -ExecutePythonScript="tir_import.py <sidecar.json> [--probe]"
# Or from the editor Python console with env var TIR_SIDECAR set.
# Not verified against a live editor: every step is guarded and logged.
import json
import os
import sys

try:
    import unreal
except ImportError:  # allows syntax checks outside the editor
    unreal = None

LOG = []


def log(msg):
    line = "[tir] " + str(msg)
    LOG.append(line)
    print(line)
    if unreal is not None:
        try:
            unreal.log(line)
        except Exception:
            pass


def flush(path):
    try:
        with open(path, "w") as fh:
            fh.write("\n".join(LOG) + "\n")
    except Exception as exc:
        print("[tir] could not write log %s: %s" % (path, exc))


def step(name, fn, default=None):
    try:
        return fn()
    except Exception as exc:
        log("STEP FAILED: %s: %s" % (name, exc))
        return default


def get_world():
    for lib, fn in (("UnrealEditorSubsystem", None), ("EditorLevelLibrary", "get_editor_world")):
        try:
            if fn is None:
                sub = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem)
                return sub.get_editor_world()
            return getattr(getattr(unreal, lib), fn)()
        except Exception:
            continue
    return None


def all_actors():
    try:
        return list(unreal.get_editor_subsystem(unreal.EditorActorSubsystem).get_all_level_actors())
    except Exception:
        return list(unreal.EditorLevelLibrary.get_all_level_actors())


def find_landscapes():
    out = []
    for a in all_actors():
        if isinstance(a, (unreal.Landscape, unreal.LandscapeProxy)):
            out.append(a)
    return out


def layer_names(landscape):
    names = []
    for layer in landscape.get_edit_layers_bp() or []:
        n = None
        try:
            n = str(layer.get_editor_property("name"))
        except Exception:
            n = str(layer)
        names.append(n)
    return names


def probe(log_path):
    log("engine version: %s" % step("version", unreal.SystemLibrary.get_engine_version))
    keys = ("layer", "import", "heightmap", "render_target", "texture")
    for cls in ("Landscape", "LandscapeProxy", "RenderingLibrary"):
        c = getattr(unreal, cls, None)
        if c is None:
            log("%s: missing" % cls)
            continue
        hits = [m for m in dir(c) if any(k in m.lower() for k in keys)]
        log("%s members: %s" % (cls, ", ".join(hits)))
    for ls in step("find landscapes", find_landscapes, []):
        log("landscape actor: %s" % ls.get_name())
        if hasattr(ls, "get_edit_layers_bp"):
            log("  edit layers: %s" % step("layer names", lambda: layer_names(ls), []))
    flush(log_path)


def make_render_target(world, size):
    rt = unreal.RenderingLibrary.create_render_target2d(
        world, size, size, unreal.TextureRenderTargetFormat.RTF_RGBA16F
    )
    return rt


def build_material(texture):
    tools = unreal.AssetToolsHelpers.get_asset_tools()
    mat = tools.create_asset("M_TirHeight", "/Game/Tir", unreal.Material, unreal.MaterialFactoryNew())
    mel = unreal.MaterialEditingLibrary
    node = mel.create_material_expression(mat, unreal.MaterialExpressionTextureSample, -400, 0)
    node.set_editor_property("texture", texture)
    mel.connect_material_property(node, "RGB", unreal.MaterialProperty.MP_EMISSIVE_COLOR)
    mat.set_editor_property("shading_model", unreal.MaterialShadingModel.MSM_UNLIT)
    mel.recompile_material(mat)
    return mat


def do_import(sidecar, log_path):
    with open(sidecar) as fh:
        meta = json.load(fh)
    ue = meta["ue"]
    size = int(ue["layout"]["vertices"])
    png = os.path.splitext(sidecar)[0] + ".png"
    log("sidecar=%s png=%s size=%d z_scale=%s" % (sidecar, png, size, ue.get("z_scale")))
    if not os.path.exists(png):
        log("FAILED: png not found")
        return False

    lands = step("find landscapes", find_landscapes, [])
    if not lands:
        log("FAILED: no Landscape actor in the level; create one first")
        return False
    landscape = lands[0]
    log("using landscape %s" % landscape.get_name())

    step("set Z location", lambda: landscape.set_actor_location(
        unreal.Vector(*(list(landscape.get_actor_location().to_tuple()[:2]) + [float(ue["location_z_cm"])])), False, False))
    step("set scale", lambda: landscape.set_actor_scale3d(
        unreal.Vector(float(ue["xy_scale"]) / 100.0, float(ue["xy_scale"]) / 100.0, float(ue["z_scale"]) / 100.0)))

    wanted = ue.get("edit_layer", "Tir")
    names = step("list edit layers", lambda: layer_names(landscape), [])
    log("edit layers: %s" % names)
    if wanted not in names:
        step("create edit layer", lambda: landscape.call_method("CreateLayer", args=(wanted,)))
        names = step("re-list edit layers", lambda: layer_names(landscape), [])
    index = names.index(wanted) if wanted in names else 0
    log("edit layer index: %d" % index)

    world = get_world()
    tex = step("import png", lambda: unreal.RenderingLibrary.import_file_as_texture2d(world, png))
    if tex is None:
        log("FAILED: could not import png as texture")
        return False
    step("texture compression", lambda: tex.set_editor_property(
        "compression_settings", unreal.TextureCompressionSettings.TC_GRAYSCALE))
    step("texture srgb off", lambda: tex.set_editor_property("srgb", False))

    rt = step("create render target", lambda: make_render_target(world, size))
    mat = step("build material", lambda: build_material(tex))
    if rt is None or mat is None:
        log("FAILED: render target or material missing")
        return False
    step("draw to render target", lambda: unreal.RenderingLibrary.draw_material_to_render_target(world, rt, mat))

    ok = step("landscape_import_heightmap_from_render_target",
              lambda: landscape.landscape_import_heightmap_from_render_target(rt, False, index), False)
    log("import %s" % ("SUCCEEDED" if ok else "FAILED (see steps above; run with --probe and share tir_probe.log)"))
    return bool(ok)


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    sidecar = args[0] if args else os.environ.get("TIR_SIDECAR")
    if unreal is None:
        print("[tir] this script must run inside the Unreal editor")
        return 1
    if not sidecar:
        log("usage: tir_import.py <sidecar.json> [--probe] (or set TIR_SIDECAR)")
        return 1
    folder = os.path.dirname(os.path.abspath(sidecar))
    if "--probe" in sys.argv:
        probe(os.path.join(folder, "tir_probe.log"))
        return 0
    path = os.path.join(folder, "tir_import.log")
    ok = False
    try:
        ok = do_import(sidecar, path)
    except Exception as exc:
        log("FAILED: %s" % exc)
    flush(path)
    return 0 if ok else 1


main()
