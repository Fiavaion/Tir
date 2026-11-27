# Tir -> Unreal import fallback. Runs inside the UE 5.8 editor (Python plugin enabled).
# Usage: UnrealEditor-Cmd Proj.uproject -ExecutePythonScript="tir_import.py <sidecar.json> [--probe]"
# Or from the editor Python console with env var TIR_SIDECAR set.
# Primary: LandscapeTexturePatch (own edit layer). Fallback: render-target import. Every step is guarded and logged.
# Material layers: the sidecar's ue.layers (8-bit weightmaps) become weight patches on the same patch, painting
# landscape target layers of the same names (see apply_layers).
# Drawn paths: the sidecar's ue.paths become Landscape Splines on the landscape, as guides only (see apply_splines).
import json
import os
import sys

try:
    import unreal
except ImportError:  # allows syntax checks outside the editor
    unreal = None

LOG = []
PATCH_LABEL = "TirPatch"
LAYER_DIR = "/Game/Tir/Layers"
MATERIAL_PATH = "/Game/Tir/M_TirLayers"
PATCH_TEX_DIR = "/Game/Tir/Patches"
SEED_LABEL = "TirLayerSeed"
# Save the layer infos and the material Tir creates, so the student's level never points at unsaved assets.
# The headless test turns this off to leave the probe project untouched.
SAVE_ASSETS = True
# Tir's surface layers and their preview colours (sRGB, as in Tir's colour model) for the simple material.
LAYER_COLOURS = [
    ("Grass", (0.22, 0.36, 0.12)), ("Soil", (0.40, 0.41, 0.19)), ("Scree", (0.47, 0.44, 0.38)),
    ("Rock", (0.34, 0.31, 0.28)), ("Riverbed", (0.18, 0.22, 0.14)), ("Snow", (0.85, 0.87, 0.92)),
    ("Sand", (0.80, 0.72, 0.56)),
]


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
        with open(path, "w", encoding="utf-8") as fh:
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


def landscape_label(land):
    try:
        return str(land.get_actor_label())
    except Exception:
        return str(land.get_name())


def select_landscape(name=None):
    """(landscape, warnings) for a push or pull. `name` is the manifest's `landscape` (actor name or label); without
    one the level's only landscape, or, with several, the first plus a warning that says so. Raises ValueError
    with a message for the ack when there is no landscape or none by that name."""
    lands = [l for l in step("find landscapes", find_landscapes, []) if isinstance(l, unreal.Landscape)]
    if not lands:
        raise ValueError("no Landscape actor in the level; create one first (Landscape mode > Manage > New)")
    if name:
        for land in lands:
            if name in (str(land.get_name()), landscape_label(land)):
                return land, []
        raise ValueError("no Landscape named %r in the level (it has: %s)" % (
            name, ", ".join(sorted(str(l.get_name()) for l in lands))))
    if len(lands) > 1:
        return lands[0], [
            "the level has %d landscapes (%s) and the push named none, so %s was used; name one in Tir "
            "(push --landscape NAME) to choose" % (
                len(lands), ", ".join(sorted(str(l.get_name()) for l in lands)), lands[0].get_name())]
    return lands[0], []


def layer_names(landscape):
    names = []
    for layer in landscape.get_edit_layers_bp() or []:
        try:
            names.append(str(layer.get_name()))
        except Exception:
            names.append(str(layer))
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
    for en in ("LandscapeTexturePatchSourceMode", "LandscapeTextureHeightPatchEncoding",
               "LandscapeTextureHeightPatchZeroHeightMeaning", "LandscapeTexturePatchBlendMode",
               "LandscapeTexturePatchFalloffMode"):
        step("enum " + en, lambda en=en: log("%s: %s" % (en, enum_names(getattr(unreal, en)))))
    step("encoding struct", lambda: log("EncodingSettings fields: %s" % [
        m for m in dir(unreal.LandscapeTexturePatchEncodingSettings()) if not m.startswith("_") and not callable(
            getattr(unreal.LandscapeTexturePatchEncodingSettings(), m, None))]))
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


def vec2(x, y):
    try:
        return unreal.Vector2D(x, y)
    except Exception:
        return unreal.Vector2D(x=x, y=y)


def enum_names(cls):
    return [m for m in dir(cls) if m.isupper()]


def pick(cls, *wanted):
    for w in wanted:
        if hasattr(cls, w):
            return getattr(cls, w)
    raise RuntimeError("none of %s in %s" % (wanted, enum_names(cls)))


def make_patch_component(actor):
    sds = unreal.get_engine_subsystem(unreal.SubobjectDataSubsystem)
    handles = sds.k2_gather_subobject_data_for_instance(actor)
    params = unreal.AddNewSubobjectParams(
        parent_handle=handles[0], new_class=unreal.LandscapeTexturePatch, blueprint_context=None)
    handle, fail = sds.add_new_subobject(params)
    if str(fail):
        raise RuntimeError("add_new_subobject: %s" % fail)
    data = sds.k2_find_subobject_data_from_handle(handle)
    return unreal.SubobjectDataBlueprintFunctionLibrary.get_object(data)


def find_patch(label):
    for a in all_actors():
        if a.get_actor_label() == label:
            comps = a.get_components_by_class(unreal.LandscapeTexturePatch)
            if comps:
                return a, comps[0]
    return None, None


def warn_z_range(land, meta):
    """The patch writes absolute metres; warn when the landscape's Z range cannot hold them.
    A landscape at Z scale S and location z0 spans z0 - 2.56 m*S .. z0 + 2.56 m*S.
    Returns the warning text, or None."""
    try:
        lo, hi = float(meta["height_min_m"]), float(meta["height_max_m"])
        t = land.get_actor_transform()
        z0 = t.translation.z / 100.0
        half = 256.0 * t.scale3d.z / 100.0
        if lo < z0 - half or hi > z0 + half:
            need = (hi - lo) * 100.0 / 512.0 * 1.0001
            msg = ("landscape Z range %.0f..%.0f m cannot hold the terrain %.0f..%.0f m; heights will clamp. "
                   "Tick 'Fit the landscape' in Tir, or set Location Z to %.0f cm and Scale Z to %.2f."
                   % (z0 - half, z0 + half, lo, hi, (lo + hi) / 2.0 * 100.0, need))
            log("WARNING: " + msg)
            return msg
    except Exception as e:
        log("z-range check skipped: %s" % e)
    return None


def landscape_quads(land):
    """Quads per side (X, Y) of the landscape, from its bounds and scale. Student landscapes are
    often not the push size and not square."""
    _, ext = land.get_actor_bounds(False)
    s = land.get_actor_transform().scale3d
    return max(1, int(round(ext.x * 2.0 / s.x))), max(1, int(round(ext.y * 2.0 / s.y)))


def terrain_corner(land):
    """World XY (cm) where the landscape's vertices start, which is where the terrain goes. Not the actor
    location: a landscape's components can start many quads away from it (the PCG sample's start 381 x 127
    quads in), and fitting scales that offset too."""
    o, e = land.get_actor_bounds(False)
    return o.x - e.x, o.y - e.y


# "Size in Unreal" (sidecar ue.scale, absent = 1): the factor Tir accepts (tir_project::MIN_UE_SCALE, MAX_UE_SCALE).
# Tir's float32 0.01 widens to 0.0099999998 in the JSON, so the bounds allow float32 rounding (one part in a
# million, far more than float32's 6e-8 and far less than any factor a student would pick).
MIN_SCALE, MAX_SCALE = 0.01 * (1.0 - 1e-6), 10.0 * (1.0 + 1e-6)


def world_meta(meta):
    """The sidecar as Unreal builds it: a push with ue.scale s != 1 becomes the sidecar of a terrain s times the
    size, across and up (extent, heights, Z location, scales), with scale 1. Material tiling is left alone: it is
    applied in Unreal metres on the landscape as it stands, so textures keep their real size on a smaller
    landscape. Applying it twice changes nothing. Raises ValueError for a scale Tir never sends."""
    import copy
    ue = meta["ue"]
    s = _number(ue.get("scale", 1.0), "ue.scale", MIN_SCALE, MAX_SCALE)
    if s == 1.0:
        return meta
    m = copy.deepcopy(meta)
    m["extent"]["size_m"] = [float(v) * s for v in m["extent"]["size_m"]]
    for k in ("height_min_m", "height_max_m"):
        m[k] = float(m[k]) * s
    for k in ("xy_scale", "z_scale", "location_z_cm", "height_min_m", "height_max_m", "raw_zero_m"):
        if k in m["ue"]:
            m["ue"][k] = float(m["ue"][k]) * s
    m["ue"]["scale"] = 1.0
    m["ue"]["size_in_unreal"] = s
    return m


def fit_landscape(land, meta):
    """Move and scale the landscape so it covers exactly the terrain's extent and Z range (explicit
    choice). Each axis is scaled from the landscape's own vertex count, since the patch is sampled
    in world space. Returns warnings for the ack."""
    ue = meta["ue"]
    size = [float(v) * 100.0 for v in meta["extent"]["size_m"]]
    qx, qy = landscape_quads(land)
    loc = land.get_actor_location()
    land.set_actor_transform(unreal.Transform(
        unreal.Vector(loc.x, loc.y, float(ue["location_z_cm"])), unreal.Rotator(0, 0, 0),
        unreal.Vector(size[0] / qx, size[1] / qy, float(ue["z_scale"]))), False, False)
    log("fitted landscape (%d x %d quads) to the terrain: %s" % (qx, qy, land.get_actor_transform()))
    warnings = []
    push = int(ue["layout"]["vertices"]) - 1
    if qx != qy:
        warnings.append("the landscape is %d x %d vertices, not square; it was stretched to cover the "
                        "terrain (cells %.1f x %.1f m)" % (qx + 1, qy + 1, size[0] / qx / 100.0, size[1] / qy / 100.0))
    if min(qx, qy) < push:
        warnings.append("the landscape has %d x %d vertices but the terrain was sent at %d x %d; Unreal keeps "
                        "only its own vertices, so detail is lost. Make a %d x %d landscape for full detail"
                        % (qx + 1, qy + 1, push + 1, push + 1, push + 1, push + 1))
    for w in warnings:
        log("WARNING: " + w)
    return warnings


def frame_camera(land, meta):
    """Point the editor camera at the fitted terrain from a high oblique corner, since a fitted
    landscape is usually kilometres from wherever the camera was."""
    size = [float(v) * 100.0 for v in meta["extent"]["size_m"]]
    lo, hi = float(meta["height_min_m"]) * 100.0, float(meta["height_max_m"]) * 100.0
    x0, y0 = terrain_corner(land)
    centre = unreal.Vector(x0 + size[0] / 2.0, y0 + size[1] / 2.0, (lo + hi) / 2.0)
    d = max(size[0], size[1])
    eye = unreal.Vector(centre.x - d * 0.75, centre.y - d * 0.75, hi + d * 0.45)
    rot = unreal.MathLibrary.find_look_at_rotation(eye, centre)
    unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).set_level_viewport_camera_info(eye, rot)
    log("framed the camera on the terrain")


def no_layer_dialog():
    """In the windowed editor, creating the patch's edit layer opens a modal "Insert New Landscape
    Edit Layer" dialog that blocks the bridge until someone clicks Complete. Switch the setting off
    for the import and return a function that restores the user's value."""
    try:
        # LandscapeSettings is not a Python class and the property only answers to its C++ name.
        cdo = unreal.find_object(None, "/Script/Landscape.Default__LandscapeSettings")
        key = "bShowDialogForAutomaticLayerCreation"
        was = cdo.get_editor_property(key)
        cdo.set_editor_property(key, False)
        return lambda: cdo.set_editor_property(key, was)
    except Exception as e:
        log("could not switch off the edit-layer dialog: %s" % e)
        return lambda: None


def inside(folder, rel):
    """`rel` resolved under `folder`, refusing anything that escapes it (`..`, absolute paths, symlinks out).
    File names in latest.json and the sidecar are untrusted input."""
    base = os.path.realpath(folder)
    path = os.path.realpath(os.path.join(base, rel))
    if not rel or os.path.isabs(rel) or os.path.commonpath([base, path]) != base or path == base:
        raise ValueError("refusing a file outside the push folder: %r" % rel)
    return path


def layer_name_ok(name):
    """Layer names go into asset paths and T3D text, so only plain names are accepted."""
    return isinstance(name, str) and 0 < len(name) <= 64 and name.replace("_", "").isalnum() and name.isascii()


def patch_texture_dir(ue):
    layer = ue.get("edit_layer")
    return "%s/%s" % (PATCH_TEX_DIR, layer if layer_name_ok(layer) else "Tir")


def patch_texture(png, name, ue):
    """The patch's texture as a real asset, /Game/Tir/Patches/<edit layer>/<name>, re-imported over the same
    asset on every push. A texture from RenderingLibrary.import_file_as_texture2d lives in /Engine/Transient
    and is gone when the level is saved and reopened, taking the Tir layer with it."""
    task = unreal.AssetImportTask()
    for key, value in (("filename", png), ("destination_path", patch_texture_dir(ue)), ("destination_name", name),
                       ("replace_existing", True), ("automated", True), ("save", False)):
        task.set_editor_property(key, value)
    unreal.AssetToolsHelpers.get_asset_tools().import_asset_tasks([task])
    paths = list(task.get_editor_property("imported_object_paths") or [])
    tex = unreal.EditorAssetLibrary.load_asset(paths[0]) if paths else None
    if not isinstance(tex, unreal.Texture2D):
        raise RuntimeError("importing %s gave %s" % (png, tex))
    patch_texture_settings(tex)
    save_asset(tex)
    return tex


def patch_texture_settings(tex):
    """Linear, grayscale, no mips: set only what differs (each change rebuilds the texture), then wait until
    the texture is built."""
    for key, value in (("srgb", False),
                       ("compression_settings", pick(unreal.TextureCompressionSettings, "TC_GRAYSCALE", "TC_HDR")),
                       ("mip_gen_settings", unreal.TextureMipGenSettings.TMGS_NO_MIPMAPS)):
        if tex.get_editor_property(key) != value:
            tex.set_editor_property(key, value)
    wait_texture_ready(tex)


# How long a push waits for one patch texture to build before going ahead with a warning.
TEXTURE_WAIT_S = 120


def texture_built(tex):
    """True once the texture's platform data is its real size. While it builds, the editor serves a small
    placeholder (32 x 32, no real mips); a landscape patch that reads it then paints nothing."""
    built = tex.blueprint_get_built_texture_size()
    return tex.blueprint_get_size_x() == int(built.x) and tex.blueprint_get_size_y() == int(built.y)


def wait_texture_ready(tex, timeout=None):
    """Finish compiling and wait until `tex` is built, up to `timeout` seconds. True when it is."""
    import time
    deadline = time.time() + (TEXTURE_WAIT_S if timeout is None else timeout)
    while True:
        finish_compiling()
        if step("texture built", lambda: texture_built(tex), True):
            return True
        if time.time() > deadline:
            log("WARNING: %s is still building" % tex.get_name())
            return False
        time.sleep(0.1)


def finish_compiling():
    """Wait for textures still compiling, so a landscape update does not merge a black patch texture.
    The library comes from the Automation Utils plugin; without it the editor's own ticks catch up."""
    lib = getattr(unreal, "AutomationUtilsBlueprintLibrary", None)
    if lib is not None:
        step("finish asset compilation", lib.finish_all_asset_compilation)


def prune_weight_textures(ue, keep):
    """Delete weightmap textures of layers the current push no longer has (no longer referenced)."""
    keep = set("Weight_" + n for n in keep)
    for path in step("list patch textures", lambda: unreal.EditorAssetLibrary.list_assets(
            patch_texture_dir(ue), False, False), []) or []:
        name = path.rsplit("/", 1)[-1].split(".")[0]
        if name.startswith("Weight_") and name not in keep:
            step("delete stale " + name, lambda path=path: unreal.EditorAssetLibrary.delete_asset(path))


def set_notify(obj, name, value):
    """set_editor_property that always runs the owner's post-edit-change, even for an unchanged value."""
    try:
        obj.set_editor_property(name, value, unreal.PropertyAccessChangeNotifyMode.ALWAYS)
    except TypeError:
        obj.set_editor_property(name, value)


def save_asset(asset):
    if SAVE_ASSETS:
        step("save " + asset.get_path_name(), lambda: unreal.EditorAssetLibrary.save_loaded_asset(asset, False))


def deselect_objects_in(prefix):
    """Take objects whose path starts with `prefix` out of the editor's object selection (GEditor's
    SelectedObjects). AssetTools.duplicate_asset selects its source object there (ObjectTools::DuplicateSingleObject
    ends with Select(source)); the selection then holds a typed-element reference to the seed's layer infos. When
    the seed is garbage collected (at the latest on the next level save-as or load) the element is destroyed while
    still referenced, and the editor logs "still externally referenced when being destroyed" for it at the end of
    the frame, reading the freed object: an intermittent SIGSEGV in LogExternalReferencesOnDestruction.
    The whole object selection is cleared (actors stay selected): UE 5.8's Python cannot deselect single elements
    (every handle it passes back reads as "not a valid handle"), and acquiring a handle would add a reference.
    It only happens when the seed is in it, that is on the push that creates the layer infos."""
    for sel in unreal.ObjectIterator(unreal.TypedElementSelectionSet):
        outer = sel.get_outer()
        if outer is None or outer.get_path_name() != "/Engine/Transient.SelectedObjects":
            continue  # never the class default object, which has no element list
        if any(o.get_path_name().startswith(prefix) for o in sel.get_selected_objects()):
            sel.clear_selection(unreal.TypedElementSelectionOptions())
            if any(o.get_path_name().startswith(prefix) for o in sel.get_selected_objects()):
                log("WARNING: the layer-info seed is still selected; Unreal may crash when it is cleaned up")


def create_layer_infos(names, folder):
    """Make LandscapeLayerInfoObject assets LI_<name> in LAYER_DIR whose layer name is <name>.
    Python cannot set a layer info's name (read-only, and no factory is exposed), but a level import of
    T3D text can: it creates an actor holding named layer infos as subobjects, which are duplicated into
    assets before the actor is removed."""
    body = "".join(
        '         Begin Object Class=/Script/Landscape.LandscapeLayerInfoObject Name="TirLI_%s"\n'
        '         End Object\n'
        '         Begin Object Name="TirLI_%s"\n'
        '            LayerName="%s"\n'
        '         End Object\n' % (n, n, n) for n in names)
    text = ("Begin Map\n   Begin Level\n      Begin Actor Class=/Script/Engine.Actor Name=%s\n%s"
            '         ActorLabel="%s"\n      End Actor\n   End Level\nEnd Map\n' % (SEED_LABEL, body, SEED_LABEL))
    path = os.path.join(folder, "tir_layer_seed.t3d")
    with open(path, "w") as fh:
        fh.write(text)
    task = unreal.AssetImportTask()
    for key, value in (("filename", path), ("destination_path", "/Game/Tir"), ("automated", True),
                       ("save", False), ("factory", unreal.LevelFactory())):
        task.set_editor_property(key, value)
    tools = unreal.AssetToolsHelpers.get_asset_tools()
    tools.import_asset_tasks([task])
    sub = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
    seeds = [a for a in all_actors() if a.get_actor_label().startswith(SEED_LABEL)]
    if not seeds:
        raise RuntimeError("the layer-info seed did not import")
    made = {}
    try:
        for n in names:
            src = unreal.find_object(None, seeds[0].get_path_name() + ".TirLI_" + n)
            if src is None:
                raise RuntimeError("layer info %s missing from the seed" % n)
            made[n] = tools.duplicate_asset("LI_" + n, LAYER_DIR, src)
    finally:
        for s in seeds:
            step("deselect the seed's layer infos", lambda s=s: deselect_objects_in(s.get_path_name() + "."))
            sub.destroy_actor(s)
        try:
            os.remove(path)
        except OSError:
            pass
    return made


def ensure_layer_infos(land, layers, folder):
    """Layer info per Tir layer: the landscape's own one when it already has a target layer of that name,
    else Tir's asset in LAYER_DIR (created on first use). Returns {name: info}."""
    eal = unreal.EditorAssetLibrary
    targets = land.get_editor_property("target_layers")
    have = {str(k): targets[k].get_editor_property("layer_info_obj") for k in targets.keys()}
    infos, missing = {}, []
    for l in layers:
        n = l["name"]
        own = have.get(n)
        if own is not None and str(own.get_editor_property("layer_name")) == n:
            infos[n] = own
            continue
        path = "%s/LI_%s" % (LAYER_DIR, n)
        if eal.does_asset_exist(path):
            info = eal.load_asset(path)
            if str(info.get_editor_property("layer_name")) == n:
                infos[n] = info
                continue
            raise RuntimeError("%s exists but its layer is named %s" % (path, info.get_editor_property("layer_name")))
        missing.append(n)
    if missing:
        made = create_layer_infos(missing, folder)
        log("created layer infos %s in %s" % (sorted(made), LAYER_DIR))
        infos.update(made)
    for l in layers:
        info = infos[l["name"]]
        if info.get_path_name().startswith(LAYER_DIR + "/"):
            method = "FINAL_WEIGHT_BLENDING" if l.get("weight_blend", True) else "NONE"
            step("blend method %s" % l["name"], lambda info=info, method=method: info.set_editor_property(
                "blend_method", getattr(unreal.LandscapeTargetLayerBlendMethod, method)))
            if l["name"] in missing:
                save_asset(info)
    return infos


def ensure_material():
    """A simple landscape material: one Weight Blend layer per Tir surface layer, each a colour parameter
    (Grass colour, Rock colour, ...) so a material instance can retint it. Created once, then reused."""
    eal = unreal.EditorAssetLibrary
    if eal.does_asset_exist(MATERIAL_PATH):
        return eal.load_asset(MATERIAL_PATH)
    folder, name = MATERIAL_PATH.rsplit("/", 1)
    mat = unreal.AssetToolsHelpers.get_asset_tools().create_asset(
        name, folder, unreal.Material, unreal.MaterialFactoryNew())
    mel = unreal.MaterialEditingLibrary
    blend = mel.create_material_expression(mat, unreal.MaterialExpressionLandscapeLayerBlend, -300, 0)
    inputs = []
    for n, _ in LAYER_COLOURS:
        bi = unreal.LayerBlendInput()
        bi.set_editor_property("layer_name", n)
        bi.set_editor_property("blend_type", unreal.LandscapeLayerBlendType.LB_WEIGHT_BLEND)
        inputs.append(bi)
    blend.set_editor_property("layers", inputs)
    for i, (n, rgb) in enumerate(LAYER_COLOURS):
        p = mel.create_material_expression(mat, unreal.MaterialExpressionVectorParameter, -700, i * 160)
        p.set_editor_property("parameter_name", "%s colour" % n)
        p.set_editor_property("default_value", unreal.LinearColor(rgb[0] ** 2.2, rgb[1] ** 2.2, rgb[2] ** 2.2, 1.0))
        mel.connect_material_expressions(p, "", blend, "Layer " + n)
    mel.connect_material_property(blend, "", unreal.MaterialProperty.MP_BASE_COLOR)
    rough = mel.create_material_expression(mat, unreal.MaterialExpressionConstant, -300, 300)
    rough.set_editor_property("r", 0.9)
    mel.connect_material_property(rough, "", unreal.MaterialProperty.MP_ROUGHNESS)
    mel.recompile_material(mat)
    save_asset(mat)
    log("created material %s" % MATERIAL_PATH)
    return mat


# Textured landscape material (sidecar ue.material, version 1). Tir owns a base material per structure,
# M_TirLandscape_<sig>; the student tweaks MI_Tir_<landscape>, and those tweaks survive re-sends.
TIR_ROOT = "/Game/Tir/"
MAT_DIR = "/Game/Tir/Materials"
TEX_DIR = "/Game/Tir/Materials/Textures"
# Bump when the base material's graph changes, so existing projects get a new base, not a stale one.
# 3: triplanar layers, a second larger tiling blended in with distance, macro colour variation.
# 4: roughness through "<L> Roughness Channel" (ORM maps), height maps, height centred on "<L> Height Centre".
GRAPH_VERSION = 4
# Each layer's far tiling, as a multiple of its tiling: "<L> Far Tiling (m)" starts at this many times "<L> Tiling (m)".
FAR_TILING_FACTOR = 8.0
# Material-wide parameters (group "Tir Distance"), in Unreal metres, with Tir's defaults. Tir sets them on the
# instance under the keep-the-student's-value rule, like the per-layer values.
#   Far Start/End (m): camera distance over which each layer fades from its tiling to its far tiling.
#   Macro Size (m): size of the large patches of lighter and darker ground that break up repeats.
#   Macro Strength: how much lighter or darker those patches are (0 = none, 0.5 = +-50 %).
DISTANCE_PARAMS = [("Far Start (m)", 15.0), ("Far End (m)", 90.0), ("Macro Size (m)", 120.0),
                   ("Macro Strength", 0.25)]
# Triplanar blend sharpness: weights are |normal| to this power, so walls take the side projections and flats
# the top one with a short blend between.
TRIPLANAR_POWER = 4.0
MAX_MATERIAL_LAYERS = 8
TEXTURE_EXTS = (".png", ".jpg", ".jpeg", ".tga")
# Name of the derived parameter Tir always sets: one landscape quad in metres (X, Y), so tiling is in metres.
QUAD_PARAM = "Tir Quad Size (m)"
SENT_TAG = "TirSent"
# The smallest tiling Tir sends (tir_core::material::MIN_TILING_M); a float32 0.05 widens to just above it.
MIN_TILING_M = 0.05
# Texture asset suffix per role: one file used as albedo and as roughness becomes two assets, each with the
# right sRGB and compression settings.
ROLES = ("albedo", "normal", "roughness", "height")
ROLE_SUFFIX = {"albedo": "C", "normal": "N", "roughness": "R", "height": "H"}
# Rec. 709 luminance of a linear colour, as the graph's height blend computes it.
LUM_WEIGHTS = (0.2126, 0.7152, 0.0722)


def _number(v, what, lo=None, hi=None):
    if isinstance(v, bool) or not isinstance(v, (int, float)) or v != v or v in (float("inf"), float("-inf")):
        raise ValueError("%s must be a finite number, got %r" % (what, v))
    v = float(v)
    if (lo is not None and v < lo) or (hi is not None and v > hi):
        raise ValueError("%s = %g is out of range" % (what, v))
    return v


def _rgb(v, what):
    if not isinstance(v, (list, tuple)) or len(v) != 3:
        raise ValueError("%s must be three numbers, got %r" % (what, v))
    return [_number(c, what, 0.0, 64.0) for c in v]


def parse_material(spec, folder):
    """Validate the sidecar's ue.material (untrusted input). Returns {normal_convention, layers: [...]}
    with texture paths resolved inside the push folder, or raises ValueError."""
    if not isinstance(spec, dict):
        raise ValueError("material must be an object")
    version = spec.get("version")
    # type(), not isinstance(): True is an int in Python, and 1.0 is not what Tir writes.
    if type(version) is int and version > 1:
        raise ValueError("material version %r is newer than this tir_import.py; update the bridge scripts"
                         % version)
    if type(version) is not int or version != 1:
        raise ValueError("material version must be the integer 1, got %r" % (version,))
    conv = spec.get("normal_convention", "directx")
    if conv not in ("directx", "opengl"):
        raise ValueError("normal_convention must be directx or opengl, got %r" % conv)
    raw = spec.get("layers")
    if not isinstance(raw, list) or not 1 <= len(raw) <= MAX_MATERIAL_LAYERS:
        raise ValueError("a material needs 1 to %d layers" % MAX_MATERIAL_LAYERS)
    layers, seen = [], set()
    for l in raw:
        if not isinstance(l, dict) or not layer_name_ok(l.get("name")):
            raise ValueError("refusing a material layer name that is not a plain name: %r"
                             % (l.get("name") if isinstance(l, dict) else l))
        n = l["name"]
        if n in seen:
            raise ValueError("material layer %s appears twice" % n)
        seen.add(n)
        out = {"name": n}
        for role in ROLES:
            f = l.get(role)
            if f is None:
                out[role] = None
                continue
            if not isinstance(f, str) or "/" in f or "\\" in f or f != os.path.basename(f):
                raise ValueError("%s %s must be a plain file name in the push folder, got %r" % (n, role, f))
            stem, ext = os.path.splitext(f)
            if ext.lower() not in TEXTURE_EXTS or not layer_name_ok(stem.replace("-", "_")):
                raise ValueError("%s %s: unsupported texture file %r" % (n, role, f))
            path = inside(folder, f)
            if not os.path.isfile(path):
                raise ValueError("%s %s: %s is missing from the push" % (n, role, f))
            out[role] = (path, "T_%s_%s" % (stem.replace("-", "_"), ROLE_SUFFIX[role]))
        out["tiling_m"] = _number(l.get("tiling_m", 4.0), n + " tiling_m", MIN_TILING_M, 100000.0)
        out["tint"] = _rgb(l.get("tint", [1.0, 1.0, 1.0]), n + " tint")
        out["roughness_scale"] = _number(l.get("roughness_scale", 1.0), n + " roughness_scale", 0.0, 4.0)
        out["blend"] = l.get("blend", "weight")
        if out["blend"] not in ("weight", "height"):
            raise ValueError("%s blend must be weight or height, got %r" % (n, out["blend"]))
        out["sharpness"] = _number(l.get("sharpness", 0.5), n + " sharpness", 0.0, 1.0)
        out["fallback"] = _rgb(l.get("fallback", [0.5, 0.5, 0.5]), n + " fallback")
        out["triplanar"] = l.get("triplanar", False)
        if not isinstance(out["triplanar"], bool):
            raise ValueError("%s triplanar must be true or false, got %r" % (n, out["triplanar"]))
        out["roughness_channel"] = l.get("roughness_channel", "r")
        if out["roughness_channel"] not in ("r", "g"):
            raise ValueError("%s roughness_channel must be r or g, got %r" % (n, out["roughness_channel"]))
        layers.append(out)
    return {"normal_convention": conv, "layers": layers}


def material_sig(spec):
    """Short hash of the base material's structure: layer names, which maps exist, blend types, triplanar, whether a
    height map exists and the roughness channel. (The plugin adds a slot texture's own sampler types; slots are
    plugin-only.)"""
    import hashlib
    shape = [GRAPH_VERSION] + [[l["name"], l["albedo"] is not None, l["normal"] is not None,
                                l["roughness"] is not None, l["blend"], l["triplanar"], l["height"] is not None,
                                l["roughness_channel"]] for l in spec["layers"]]
    return hashlib.sha1(json.dumps(shape).encode()).hexdigest()[:10]


def uses(l, role):
    """The base material samples this role: a height map only for a height-blend layer."""
    return l[role] is not None and (role != "height" or l["blend"] == "height")


def _srgb_to_linear(c):
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def height_centre(l):
    """The layer's "<L> Height Centre": the mean of what its height blend reads, so a dark or a light texture still
    averages 0.5 and a 50/50 edge between two height layers stays theirs. The plugin measures the texture's source
    image; here the colour map's mean is the sidecar's fallback (Tir writes the colour texture's mean there, in sRGB),
    and a height map's mean is taken as 0.5."""
    if l["blend"] != "height" or uses(l, "height") or l["albedo"] is None:
        return 0.5
    lin = [_srgb_to_linear(c) for c in l["fallback"]]
    return min(1.0, max(0.0, sum(w * c for w, c in zip(LUM_WEIGHTS, lin))))


def import_material_texture(path, name, role, convention):
    """/Game/Tir/Materials/Textures/<name>, imported once per content hash and role (T_tex_<hash>_<C|N|R|H>) and
    reused after that. Albedo is sRGB; normal maps get normal-map compression (green flipped for OpenGL-convention files);
    roughness and height are linear."""
    eal = unreal.EditorAssetLibrary
    asset = "%s/%s" % (TEX_DIR, name)
    fresh = False
    if eal.does_asset_exist(asset):
        tex = eal.load_asset(asset)
    else:
        task = unreal.AssetImportTask()
        for key, value in (("filename", path), ("destination_path", TEX_DIR), ("destination_name", name),
                           ("replace_existing", False), ("automated", True), ("save", False)):
            task.set_editor_property(key, value)
        unreal.AssetToolsHelpers.get_asset_tools().import_asset_tasks([task])
        paths = list(task.get_editor_property("imported_object_paths") or [])
        tex = eal.load_asset(paths[0]) if paths else None
        fresh = True
        log("imported texture %s (%s)" % (asset, role))
    if not isinstance(tex, unreal.Texture2D):
        raise RuntimeError("importing %s gave %s" % (os.path.basename(path), tex))
    want = {"albedo": (("srgb", True), ("compression_settings", unreal.TextureCompressionSettings.TC_DEFAULT)),
            "normal": (("srgb", False), ("compression_settings", unreal.TextureCompressionSettings.TC_NORMALMAP),
                       ("flip_green_channel", convention == "opengl")),
            "roughness": (("srgb", False), ("compression_settings", unreal.TextureCompressionSettings.TC_MASKS)),
            "height": (("srgb", False), ("compression_settings", unreal.TextureCompressionSettings.TC_MASKS))}[role]
    changed = False
    for key, value in want:
        if tex.get_editor_property(key) != value:
            tex.set_editor_property(key, value)
            changed = True
    if fresh or changed:
        save_asset(tex)
    return tex


SAMPLER = {"albedo": "SAMPLERTYPE_COLOR", "normal": "SAMPLERTYPE_NORMAL", "roughness": "SAMPLERTYPE_MASKS",
           "height": "SAMPLERTYPE_MASKS"}


def texture_param_name(layer, role):
    # The roughness texture is "<L> Roughness Map": "<L> Roughness" is the scalar that scales it.
    return "%s %s" % (layer, {"albedo": "Albedo", "normal": "Normal", "roughness": "Roughness Map",
                              "height": "Height Map"}[role])


def channel_colour(channel):
    """The layer's "<L> Roughness Channel": which channel of its roughness map is roughness (G of an ORM map)."""
    return unreal.LinearColor(0.0, 1.0, 0.0, 0.0) if channel == "g" else unreal.LinearColor(1.0, 0.0, 0.0, 0.0)


def _out(expr, *wanted):
    """Output pin name: the first of `wanted` the expression has, else its default output."""
    names = [str(n) for n in unreal.MaterialEditingLibrary.get_material_expression_output_names(expr)]
    for w in wanted:
        if w in names:
            return w
    return ""


def build_base_material(path, spec, textures):
    """M_TirLandscape_<sig>. Per layer: its textures (texture object parameters "<L> Albedo", "<L> Normal",
    "<L> Roughness Map") sampled at "<L> Tiling (m)" up close and at "<L> Far Tiling (m)" far away, faded between
    by camera distance ("Far Start (m)" to "Far End (m)") so repeats do not show from 100 m up; a triplanar layer
    (rock) is projected from the sides as well as from above, so walls do not streak. Colour times "<L> Tint";
    roughness map's channel "<L> Roughness Channel" picks (R, or G of an ORM map) times "<L> Roughness". Three
    Landscape Layer Blends (base colour, normal, roughness), weight or height blend; height blend uses
    "<L> Height Map", else the colour's luminance, centred on "<L> Height Centre" (that texture's mean, set by Tir)
    and sharpened by "<L> Sharpness". Missing maps fall back to
    the layer's colour, a flat normal and a constant roughness. The blended colour is then lightened and darkened
    in large patches ("Macro Size (m)", "Macro Strength"). All samples use the shared wrap sampler, so 8 layers fit
    the sampler limit. Where the paint layers' weights add up to less than 1 (an import gap), the first layer fills
    the rest, so no pixel renders black."""
    mel = unreal.MaterialEditingLibrary
    folder, name = path.rsplit("/", 1)
    mat = unreal.AssetToolsHelpers.get_asset_tools().create_asset(
        name, folder, unreal.Material, unreal.MaterialFactoryNew())

    def node(cls, x, y, **props):
        e = mel.create_material_expression(mat, getattr(unreal, cls), x, y)
        for k, v in props.items():
            e.set_editor_property(k, v)
        return e

    def link(a, b, pin, out=""):
        if not mel.connect_material_expressions(a, out, b, pin):
            raise RuntimeError("could not connect %s.%s -> %s.%s" % (a.get_name(), out, b.get_name(), pin))

    def op(cls, a, b, x, y, out_a="", out_b=""):
        m = node(cls, x, y)
        link(a, m, "A", out_a)
        link(b, m, "B", out_b)
        return m

    def mul(a, b, x, y, out_a="", out_b=""):
        return op("MaterialExpressionMultiply", a, b, x, y, out_a, out_b)

    def add(a, b, x, y, out_a="", out_b=""):
        return op("MaterialExpressionAdd", a, b, x, y, out_a, out_b)

    def mask(src, x, y, out="", **channels):
        m = node("MaterialExpressionComponentMask", x, y, r=channels.get("r", False), g=channels.get("g", False),
                 b=channels.get("b", False), a=False)
        link(src, m, "", out)
        return m

    def scalar(name, default, x, y, group):
        return node("MaterialExpressionScalarParameter", x, y, parameter_name=name, default_value=default,
                    group=group)

    def blend_inputs():
        out = []
        for l in spec["layers"]:
            bi = unreal.LayerBlendInput()
            bi.set_editor_property("layer_name", l["name"])
            bi.set_editor_property("blend_type", unreal.LandscapeLayerBlendType.LB_HEIGHT_BLEND
                                   if l["blend"] == "height" else unreal.LandscapeLayerBlendType.LB_WEIGHT_BLEND)
            bi.set_editor_property("const_height_input", 0.5)
            out.append(bi)
        return out

    wrap = unreal.SamplerSourceMode.SSM_WRAP_WORLD_GROUP_SETTINGS
    X = -4200  # left edge of the shared inputs
    # Landscape-plane metres: landscape coordinates (quads) times one quad in metres, set by Tir per landscape.
    coords = node("MaterialExpressionLandscapeLayerCoords", X, -900, mapping_scale=1.0)
    quad = node("MaterialExpressionVectorParameter", X, -750, parameter_name=QUAD_PARAM,
                default_value=unreal.LinearColor(1.0, 1.0, 0.0, 0.0), group="Tir")
    metres = mul(coords, mask(quad, X + 200, -750, _out(quad, "RGB"), r=True, g=True), X + 400, -850)
    # World position in metres, for the side projections; world normal weights for the triplanar blend.
    any_tri = any(l["triplanar"] for l in spec["layers"])
    if any_tri:
        wp = node("MaterialExpressionWorldPosition", X, -600)
        wpm = node("MaterialExpressionDivide", X + 200, -600, const_b=100.0)
        link(wp, wpm, "A")
        side_x = mask(wpm, X + 400, -650, g=True, b=True)  # seen along X: Y, Z
        side_y = mask(wpm, X + 400, -550, r=True, b=True)  # seen along Y: X, Z
        vn = node("MaterialExpressionVertexNormalWS", X, -450)
        an = node("MaterialExpressionAbs", X + 200, -450)
        link(vn, an, "")
        pw = node("MaterialExpressionPower", X + 350, -450, const_exponent=TRIPLANAR_POWER)
        link(an, pw, "Base")
        ones = node("MaterialExpressionConstant3Vector", X + 350, -350, constant=unreal.LinearColor(1, 1, 1, 1))
        total_w = op("MaterialExpressionDotProduct", pw, ones, X + 500, -400)
        wn = op("MaterialExpressionDivide", pw, total_w, X + 650, -450)
        tri_w = [mask(wn, X + 800, -500 + 60 * k, **{c: True}) for k, c in enumerate("rgb")]
    # Camera distance in metres -> far fade 0..1.
    group_d = "Tir Distance"
    params = {n: scalar(n, v, X, -1500 + 100 * k, group_d) for k, (n, v) in enumerate(DISTANCE_PARAMS)}
    cam = node("MaterialExpressionCameraPositionWS", X + 200, -1300)
    wpos = node("MaterialExpressionWorldPosition", X + 200, -1200)
    dist = op("MaterialExpressionDistance", wpos, cam, X + 400, -1250)
    dist_m = node("MaterialExpressionDivide", X + 550, -1250, const_b=100.0)
    link(dist, dist_m, "A")
    past = op("MaterialExpressionSubtract", dist_m, params["Far Start (m)"], X + 700, -1250)
    span = op("MaterialExpressionSubtract", params["Far End (m)"], params["Far Start (m)"], X + 700, -1150)
    span1 = node("MaterialExpressionMax", X + 850, -1150, const_b=1.0)
    link(span, span1, "A")
    fade = node("MaterialExpressionSaturate", X + 1150, -1250)
    link(op("MaterialExpressionDivide", past, span1, X + 1000, -1250), fade, "")
    # Macro variation: value noise over the landscape plane, 0..1 -> 1 -+ strength.
    size = params["Macro Size (m)"]
    macro_uv = op("MaterialExpressionDivide", metres, size, X + 700, -1000)
    macro_pos = node("MaterialExpressionAppendVector", X + 850, -1000)
    link(macro_uv, macro_pos, "A")
    link(node("MaterialExpressionConstant", X + 700, -900, r=0.0), macro_pos, "B")
    noise = node("MaterialExpressionNoise", X + 1000, -1000, scale=1.0, levels=4, output_min=-1.0,
                 output_max=1.0, turbulence=False,
                 noise_function=pick(unreal.NoiseFunction, "NOISEFUNCTION_VALUE_ALU", "NOISEFUNCTION_GRADIENT_ALU"))
    link(macro_pos, noise, "World Position")
    swing = mul(noise, params["Macro Strength"], X + 1200, -1000)
    macro = node("MaterialExpressionAdd", X + 1350, -1000, const_b=1.0)
    link(swing, macro, "A")

    blends = {}
    for k, prop in enumerate(("base", "normal", "rough")):
        blends[prop] = node("MaterialExpressionLandscapeLayerBlend", 0, k * 400)
        blends[prop].set_editor_property("layers", blend_inputs())
    lum_w = node("MaterialExpressionConstant3Vector", -2000, -300, constant=unreal.LinearColor(0.2126, 0.7152, 0.0722, 1))
    first = {}  # the first layer's (expression, output) per blend: it fills weight gaps
    for i, l in enumerate(spec["layers"]):
        n, y = l["name"], i * 1200
        group = n
        tiling = scalar("%s Tiling (m)" % n, l["tiling_m"], -3400, y, group)
        far_tiling = scalar("%s Far Tiling (m)" % n, l["tiling_m"] * FAR_TILING_FACTOR, -3400, y + 100, group)
        objs = {}
        for k, role in enumerate(ROLES):
            if uses(l, role):
                objs[role] = node("MaterialExpressionTextureObjectParameter", -3400, y + 250 + k * 120,
                                  parameter_name=texture_param_name(n, role), texture=textures[(n, role)],
                                  group=group, sampler_type=getattr(unreal.MaterialSamplerType, SAMPLER[role]))
        uvs = {}

        def plane_uvs(tile, key, x, yy):
            """UVs per projection at this tiling: (top,) or (top, side X, side Y) for a triplanar layer."""
            if key not in uvs:
                planes = [metres] + ([side_x, side_y] if l["triplanar"] else [])
                uvs[key] = [op("MaterialExpressionDivide", p, tile, x, yy + 60 * j) for j, p in enumerate(planes)]
            return uvs[key]

        def sample(role, tile, key, out, x, yy):
            """(expression, output) of this layer's `role` at one tiling, triplanar-blended when the layer is."""
            got = []
            for j, uv in enumerate(plane_uvs(tile, key, x - 300, yy)):
                t = node("MaterialExpressionTextureSample", x, yy + 160 * j, sampler_source=wrap,
                         sampler_type=getattr(unreal.MaterialSamplerType, SAMPLER[role]))
                link(objs[role], t, "Tex")
                link(uv, t, "UVs")
                got.append(t)
            if len(got) == 1:
                return got[0], out
            # top weight is the normal's Z; side X its X; side Y its Y.
            acc = mul(got[0], tri_w[2], x + 200, yy, out)
            for t, w in ((got[1], tri_w[0]), (got[2], tri_w[1])):
                acc = add(acc, mul(t, w, x + 200, yy + 80, out), x + 350, yy)
            return acc, ""

        def near_far(role, out, x, yy):
            a, ao = sample(role, tiling, "near", out, x, yy)
            b, bo = sample(role, far_tiling, "far", out, x, yy + 500)
            lp = node("MaterialExpressionLinearInterpolate", x + 550, yy)
            link(a, lp, "A", ao)
            link(b, lp, "B", bo)
            link(fade, lp, "Alpha")
            return lp, ""

        tint = node("MaterialExpressionVectorParameter", -1200, y, parameter_name="%s Tint" % n,
                    default_value=unreal.LinearColor(l["tint"][0], l["tint"][1], l["tint"][2], 1.0), group=group)
        if "albedo" in objs:
            colour, colour_out = near_far("albedo", "RGB", -2800, y)
        else:
            # The sidecar's fallback is the mean albedo in sRGB, as in Tir's colour model.
            fb = [c ** 2.2 for c in l["fallback"]]
            colour = node("MaterialExpressionVectorParameter", -1500, y, parameter_name="%s Colour" % n,
                          default_value=unreal.LinearColor(fb[0], fb[1], fb[2], 1.0), group=group)
            colour_out = _out(colour, "RGB")
        base = mul(colour, tint, -1000, y, colour_out, _out(tint, "RGB"))
        link(base, blends["base"], "Layer " + n)
        if "normal" in objs:
            normal = near_far("normal", "RGB", -2800, y + 300)
        else:
            normal = (node("MaterialExpressionConstant3Vector", -1000, y + 200,
                           constant=unreal.LinearColor(0, 0, 1, 1)), "")
        link(normal[0], blends["normal"], "Layer " + n, normal[1])
        rscale = scalar("%s Roughness" % n, l["roughness_scale"], -1200, y + 400, group)
        if "roughness" in objs:
            # roughness = the map's channel "<L> Roughness Channel" picks * "<L> Roughness"
            rmap, rout = sample("roughness", tiling, "near", "RGB", -2800, y + 900)
            channel = node("MaterialExpressionVectorParameter", -1500, y + 450, parameter_name="%s Roughness Channel" % n,
                           default_value=channel_colour(l["roughness_channel"]), group=group)
            rvalue = op("MaterialExpressionDotProduct", rmap, channel, -1200, y + 450, rout, _out(channel, "RGB"))
            rough = mul(rvalue, rscale, -1000, y + 400)
        else:
            rough = node("MaterialExpressionMultiply", -1000, y + 400, const_a=0.85)
            link(rscale, rough, "B")
        link(rough, blends["rough"], "Layer " + n)
        if i == 0:
            first = {"base": (base, ""), "normal": normal, "rough": (rough, "")}
        if l["blend"] == "height":
            # height = saturate((h - "<L> Height Centre") * (1 + 15 * sharpness) + 0.5), h the height map or the
            # colour's luminance, the centre that texture's mean (set by Tir every push).
            sharp = scalar("%s Sharpness" % n, l["sharpness"], -1200, y + 550, group)
            h_out = ""
            if "height" in objs:
                h0, h_out = sample("height", tiling, "near", "R", -2400, y + 900)
            elif "albedo" in objs:
                h0 = node("MaterialExpressionDotProduct", -1000, y + 550)
                link(colour, h0, "A", colour_out)
                link(lum_w, h0, "B")
            else:
                h0 = node("MaterialExpressionConstant", -1000, y + 550, r=0.5)
            centre = scalar("%s Height Centre" % n, height_centre(l), -1200, y + 700, group)
            centred = op("MaterialExpressionSubtract", h0, centre, -850, y + 550, h_out)
            gain = node("MaterialExpressionMultiply", -850, y + 650, const_a=15.0)
            link(sharp, gain, "B")
            gain1 = node("MaterialExpressionAdd", -700, y + 650, const_b=1.0)
            link(gain, gain1, "A")
            h = mul(centred, gain1, -600, y + 550)
            h5 = node("MaterialExpressionAdd", -450, y + 550, const_b=0.5)
            link(h, h5, "A")
            hs = node("MaterialExpressionSaturate", -300, y + 550)
            link(h5, hs, "")
            for b in blends.values():
                link(hs, b, "Height " + n)
    # gap = saturate(1 - the layers' weights summed); each output = blend + gap * the first layer's value.
    total = None
    for i, l in enumerate(spec["layers"]):
        w = node("MaterialExpressionLandscapeLayerSample", 0, -800 - i * 100, parameter_name=l["name"],
                 preview_weight=0.0)
        if total is not None:
            s = node("MaterialExpressionAdd", 200, -800 - i * 100)
            link(total, s, "A")
            link(w, s, "B")
            w = s
        total = w
    one_minus = node("MaterialExpressionOneMinus", 400, -800)
    link(total, one_minus, "")
    gap = node("MaterialExpressionSaturate", 550, -800)
    link(one_minus, gap, "")
    for k, (prop, pin) in enumerate((("base", unreal.MaterialProperty.MP_BASE_COLOR),
                                     ("normal", unreal.MaterialProperty.MP_NORMAL),
                                     ("rough", unreal.MaterialProperty.MP_ROUGHNESS))):
        src, out = first[prop]
        fill = mul(src, gap, 400, k * 400 + 200, out)
        filled = add(blends[prop], fill, 600, k * 400)
        if prop == "base":
            filled = mul(filled, macro, 800, 0)
        mel.connect_material_property(filled, "", pin)
    mel.recompile_material(mat)
    save_asset(mat)
    log("created base material %s" % path)
    return mat


def _same(a, b):
    if isinstance(a, (list, tuple)):
        return isinstance(b, (list, tuple)) and len(a) == len(b) and all(_same(x, y) for x, y in zip(a, b))
    try:
        return abs(float(a) - float(b)) <= 1e-4 * max(1.0, abs(float(a)))
    except (TypeError, ValueError):
        return False


def _fmt(v):
    return "(%s)" % ", ".join("%g" % c for c in v) if isinstance(v, (list, tuple)) else "%g" % v


def set_student_params(mi, spec):
    """Tiling, far tiling, tint, roughness, sharpness and the distance and macro values: set each only when the
    instance still holds what Tir sent last time (stored as asset metadata tags), or on the first send. A value the
    student changed is kept.
    Tir always writes the instance's own override, even when it equals the parent's default: a value left to
    the parent would change under the student when a later push swaps the parent for another base.
    Returns warnings."""
    mel, eal = unreal.MaterialEditingLibrary, unreal.EditorAssetLibrary
    scalars = set(str(n) for n in mel.get_scalar_parameter_names(mi))
    vectors = set(str(n) for n in mel.get_vector_parameter_names(mi))
    warnings = []
    wanted = list(DISTANCE_PARAMS)
    for l in spec["layers"]:
        n = l["name"]
        wanted += [("%s Tiling (m)" % n, l["tiling_m"]), ("%s Far Tiling (m)" % n, l["tiling_m"] * FAR_TILING_FACTOR),
                   ("%s Tint" % n, l["tint"]), ("%s Roughness" % n, l["roughness_scale"])]
        if l["blend"] == "height":
            wanted.append(("%s Sharpness" % n, l["sharpness"]))
    for param, value in wanted:
        vector = isinstance(value, list)
        if param not in (vectors if vector else scalars):
            continue
        if vector:
            c = mel.get_material_instance_vector_parameter_value(mi, param)
            have = [c.r, c.g, c.b]
        else:
            have = mel.get_material_instance_scalar_parameter_value(mi, param)
        tag = "%s.%s" % (SENT_TAG, param)
        last = eal.get_metadata_tag(mi, tag)
        try:
            last = json.loads(last) if last else None
        except ValueError:
            last = None
        if last is None or _same(have, last):
            if vector:
                mel.set_material_instance_vector_parameter_value(
                    mi, param, unreal.LinearColor(value[0], value[1], value[2], 1.0))
            else:
                mel.set_material_instance_scalar_parameter_value(mi, param, value)
        elif not _same(have, value):
            warnings.append("kept your %s = %s in %s (Tir sent %s)" % (param, _fmt(have), mi.get_name(),
                                                                     _fmt(value)))
        eal.set_metadata_tag(mi, tag, json.dumps(value))
    return warnings


def _label(land):
    label = step("landscape label", land.get_actor_label, "") or land.get_name()
    return "".join(c if c.isascii() and c.isalnum() else "_" for c in str(label)).strip("_")[:40] or "Landscape"


def instance_name(land):
    """MI_Tir_<label>_<6 hex of the actor's path>: two landscapes with the same label get their own instance."""
    import hashlib
    tag = hashlib.sha1(str(land.get_path_name()).encode()).hexdigest()[:6]
    return "MI_Tir_%s_%s" % (_label(land), tag)


def ensure_base_material(base_path, spec, textures):
    """The base material at base_path, built when missing. A build that fails part-way is deleted, so a
    half-built base is never reused by the next push."""
    eal = unreal.EditorAssetLibrary
    if eal.does_asset_exist(base_path):
        return eal.load_asset(base_path)
    try:
        return build_base_material(base_path, spec, textures)
    except Exception:
        if eal.does_asset_exist(base_path):
            step("delete the half-built %s" % base_path, lambda: eal.delete_asset(base_path))
        raise


def adopt_old_instance(land, mi_path):
    """Instances made before the name carried the actor's path were MI_Tir_<label>. When this landscape still
    uses one, its copy becomes this landscape's instance, with the student's values and Tir's last-sent tags,
    so updating the bridge does not undo the student's tweaks. Returns the copy, or None."""
    eal = unreal.EditorAssetLibrary
    current = land.get_editor_property("landscape_material")
    old_path = "%s/MI_Tir_%s" % (MAT_DIR, _label(land))
    if current is None or current.get_path_name().split(".")[0] != old_path:
        return None
    mi = eal.duplicate_asset(old_path, mi_path)
    if mi is None:
        return None
    for k, v in (eal.get_metadata_tag_values(current) or {}).items():
        if str(k).startswith(SENT_TAG + "."):
            eal.set_metadata_tag(mi, str(k), v)
    log("copied %s to %s" % (old_path, mi_path))
    return mi


def ensure_landscape_material(land, raw, folder):
    """Build (or reuse) the textured base material for this structure and the landscape's instance of it,
    with textures always set and the student's tweaks kept. Returns (instance, layer names, warnings)."""
    spec = parse_material(raw, folder)
    conv = spec["normal_convention"]
    textures = {}
    for l in spec["layers"]:
        for role in ROLES:
            if l[role] is not None:
                textures[(l["name"], role)] = import_material_texture(l[role][0], l[role][1], role, conv)
    finish_compiling()
    eal, mel = unreal.EditorAssetLibrary, unreal.MaterialEditingLibrary
    base = ensure_base_material("%s/M_TirLandscape_%s" % (MAT_DIR, material_sig(spec)), spec, textures)
    name = instance_name(land)
    mi_path = "%s/%s" % (MAT_DIR, name)
    if eal.does_asset_exist(mi_path):
        mi = eal.load_asset(mi_path)
    elif step("adopt the old instance", lambda: adopt_old_instance(land, mi_path)) is not None:
        mi = eal.load_asset(mi_path)
    else:
        mi = unreal.AssetToolsHelpers.get_asset_tools().create_asset(
            name, MAT_DIR, unreal.MaterialInstanceConstant, unreal.MaterialInstanceConstantFactoryNew())
        log("created material instance %s" % mi_path)
    if mi.get_editor_property("parent") != base:
        mel.set_material_instance_parent(mi, base)
        log("%s now uses %s" % (name, base.get_name()))
    layer_of = {l["name"]: l for l in spec["layers"]}
    for (n, role), tex in textures.items():
        if uses(layer_of[n], role):
            mel.set_material_instance_texture_parameter_value(mi, texture_param_name(n, role), tex)
    for l in spec["layers"]:
        # Not student values: set every push.
        if l["roughness"] is not None:
            mel.set_material_instance_vector_parameter_value(mi, "%s Roughness Channel" % l["name"],
                                                             channel_colour(l["roughness_channel"]))
        if l["blend"] == "height":
            mel.set_material_instance_scalar_parameter_value(mi, "%s Height Centre" % l["name"], height_centre(l))
    for l in spec["layers"]:
        if l["albedo"] is None:
            fb = [c ** 2.2 for c in l["fallback"]]
            mel.set_material_instance_vector_parameter_value(
                mi, "%s Colour" % l["name"], unreal.LinearColor(fb[0], fb[1], fb[2], 1.0))
    s = land.get_actor_transform().scale3d
    mel.set_material_instance_vector_parameter_value(
        mi, QUAD_PARAM, unreal.LinearColor(s.x / 100.0, s.y / 100.0, 0.0, 0.0))
    warnings = set_student_params(mi, spec)
    mel.update_material_instance(mi)
    save_asset(mi)
    return mi, [l["name"] for l in spec["layers"]], warnings


def is_tir_material(mat):
    return mat is not None and mat.get_path_name().startswith(TIR_ROOT)


def choose_material(land, meta, layers, folder):
    """The material the landscape should carry, and warnings. With a sidecar material, a landscape with no
    material or a Tir one gets Tir's instance; without one, today's simple colour material. A student's own
    material is always kept."""
    current = land.get_editor_property("landscape_material")
    raw = meta["ue"].get("material")
    if current is not None and not is_tir_material(current):
        names = [l["name"] for l in layers if l.get("weight_blend", True)]
        if raw is not None:
            names = step("material layer names", lambda: [l["name"] for l in parse_material(raw, folder)["layers"]],
                         names)
        return current, ["kept your landscape material %s; for the layers to show, it needs a Landscape Layer "
                         "Blend with layers named %s" % (current.get_name(), ", ".join(names))]
    if raw is None:
        if current is None or current.get_path_name().split(".")[0] == MATERIAL_PATH:
            return ensure_material(), []
        # A Tir material from an earlier push that had one. This push has none (the student stopped using it
        # in Tir), so its layers are the surface colours, which only the simple material shows.
        return ensure_material(), ["switched back to Tir's simple material: this push has no landscape material "
                                   "(%s is kept in %s)" % (current.get_name(), MAT_DIR)]
    try:
        mi, names, warnings = ensure_landscape_material(land, raw, folder)
    except Exception as exc:
        log("STEP FAILED: landscape material: %s" % exc)
        return ensure_material(), ["the textured material was not built (%s); using the simple colour material"
                                   % exc]
    painted = set(l["name"] for l in layers)
    missing = [n for n in names if n not in painted]
    if missing:
        warnings.append("material layers %s have no paint layer in this push, so they will not show"
                        % ", ".join(missing))
    return mi, warnings


def apply_layers(land, comp, meta, folder, world):
    """Material layers: each weightmap in the sidecar becomes a weight patch on Tir's texture patch, painting
    the landscape target layer of the same name (created with a layer info if the landscape lacks it).
    The landscape gets Tir's simple material only when it has none. Returns (layer names, warnings)."""
    layers = meta["ue"].get("layers") or []
    bad = [l.get("name") for l in layers if not layer_name_ok(l.get("name"))]
    if bad:
        raise ValueError("refusing layer names that are not plain names: %r" % bad)
    if not layers:
        step("clear weight patches", comp.remove_all_weight_patches)
        prune_weight_textures(meta["ue"], [])
        return [], []
    infos = ensure_layer_infos(land, layers, folder)
    material, warnings = choose_material(land, meta, layers, folder)
    # The map wrapper aliases the actor's TargetLayers (the property itself is read-only to Python);
    # re-setting the material afterwards runs the landscape's post-edit-change, which registers them.
    targets = land.get_editor_property("target_layers")
    keys = {str(k): k for k in targets.keys()}
    for n, info in infos.items():
        if n in keys and targets[keys[n]].get_editor_property("layer_info_obj") == info:
            continue
        s = unreal.LandscapeTargetLayerSettings()
        s.set_editor_property("layer_info_obj", info)
        targets[keys.get(n, n)] = s
    set_notify(land, "landscape_material", material)
    have = [str(n) for n in land.get_target_layer_names()]
    lost = [n for n in infos if n not in have]
    if lost:
        warnings.append("the landscape did not take target layers %s" % ", ".join(lost))
    tex_mode = pick(unreal.LandscapeTexturePatchSourceMode, "TEXTURE_ASSET")
    no_alpha = pick(unreal.LandscapeTexturePatchAlphaSourceMode, "NONE")
    comp.remove_all_weight_patches()
    applied = []
    for l in layers:
        n = l["name"]
        if n in lost:
            continue
        tex = step("import %s weightmap" % n, lambda: patch_texture(
            inside(folder, str(l.get("file", ""))), "Weight_" + n, meta["ue"]))
        if tex is None:
            warnings.append("could not read the %s weightmap" % n)
            continue
        if not wait_texture_ready(tex, timeout=5):
            warnings.append("the %s weightmap was still building in Unreal after %d s, so that paint layer may be "
                            "empty; send again" % (n, TEXTURE_WAIT_S))
        comp.create_weight_patch(n, tex_mode, no_alpha)
        comp.set_weight_patch_texture_asset(n, tex)
        applied.append(n)
    log("weight patches: %s" % applied)
    prune_weight_textures(meta["ue"], applied)
    for w in warnings:
        log("WARNING: " + w)
    return applied, warnings


def sample_paint_layers(land, meta, names, n=5):
    """Paint-layer weights (0..1) on an n x n grid over the pushed terrain, row-major from its
    origin corner: {name: [weights]}. For checks; slow on big landscapes."""
    meta = world_meta(meta)
    ext_cm = [float(v) * 100.0 for v in meta["extent"]["size_m"]]
    x0, y0 = terrain_corner(land)
    z = land.get_actor_location().z
    comps = land.get_components_by_class(unreal.LandscapeComponent)
    out = {name: [] for name in names}
    for j in range(n):
        for i in range(n):
            u, v = (i + 0.5) / n, (j + 0.5) / n
            loc = unreal.Vector(x0 + u * ext_cm[0], y0 + v * ext_cm[1], z)
            for name in names:
                out[name].append(round(max(
                    [c.editor_get_paint_layer_weight_by_name_at_location(loc, name) or 0.0 for c in comps]), 3))
    return out


def apply_patch(land, tex, meta, world, folder=None):
    """Primary path: a LandscapeTexturePatch on its own edit layer (non-destructive).
    Returns (paint layers applied, warnings)."""
    restore = no_layer_dialog()
    try:
        return _apply_patch(land, tex, meta, world, folder)
    finally:
        restore()


def _apply_patch(land, tex, meta, world, folder):
    ext_cm = [float(v) * 100.0 for v in meta["extent"]["size_m"]]
    lo, hi = float(meta["height_min_m"]), float(meta["height_max_m"])
    span = max(hi - lo, 1e-6)
    x0, y0 = terrain_corner(land)
    centre = unreal.Vector(x0 + ext_cm[0] / 2.0, y0 + ext_cm[1] / 2.0, land.get_actor_location().z)

    actor, comp = find_patch(PATCH_LABEL)
    if comp is None:
        actor = unreal.get_editor_subsystem(unreal.EditorActorSubsystem).spawn_actor_from_class(
            unreal.Actor, centre)
        actor.set_actor_label(PATCH_LABEL)
        comp = make_patch_component(actor)
        log("created patch actor %s" % PATCH_LABEL)
    else:
        log("reusing patch actor %s" % PATCH_LABEL)
    step("move patch actor", lambda: actor.set_actor_location(centre, False, False))
    step("patch set_landscape", lambda: comp.set_landscape(land))

    src = pick(unreal.LandscapeTexturePatchSourceMode, "TEXTURE_ASSET")
    step("patch source mode", lambda: comp.set_height_source_mode(src))
    step("height texture settings", lambda: patch_texture_settings(tex))
    comp.set_height_texture_asset(tex)

    # ZERO_TO_ONE: world_cm = (v - zero_in_encoding) * world_space_encoding_scale
    # v=0 -> lo*100 cm, v=1 -> hi*100 cm  =>  scale = span*100, zero_in_encoding = -lo/span
    enc = pick(unreal.LandscapeTextureHeightPatchEncoding, "ZERO_TO_ONE")
    settings = unreal.LandscapeTexturePatchEncodingSettings()
    settings.set_editor_property("world_space_encoding_scale", span * 100.0)
    settings.set_editor_property("zero_in_encoding", -lo / span)
    log("encoding ZERO_TO_ONE scale_cm=%.3f zero_in_encoding=%.6f" % (span * 100.0, -lo / span))
    comp.set_height_encoding_mode(enc)
    comp.set_height_encoding_settings(settings)
    step("zero height meaning", lambda: comp.set_editor_property(
        "zero_height_meaning", pick(unreal.LandscapeTextureHeightPatchZeroHeightMeaning, "WORLD_ZERO")))
    step("blend mode", lambda: comp.set_blend_mode(pick(unreal.LandscapeTexturePatchBlendMode, "ALPHA_BLEND")))
    step("falloff", lambda: comp.set_falloff_mode(pick(unreal.LandscapeTexturePatchFalloffMode, "ROUNDED_RECTANGLE")))
    step("patch coverage", lambda: comp.set_unscaled_coverage(vec2(ext_cm[0], ext_cm[1])))
    log("patch unscaled coverage=%s full world size=%s" % (
        step("get coverage", comp.get_unscaled_coverage), step("get world size", comp.get_full_unscaled_world_size)))
    try:
        painted, warnings = apply_layers(land, comp, meta, folder, world)
    except Exception as exc:
        log("STEP FAILED: material layers: %s" % exc)
        painted, warnings = [], ["material layers were not applied: %s" % exc]
    finish_compiling()
    comp.request_landscape_update()
    step("force_layers_full_update", land.force_layers_full_update)
    return painted, warnings


def apply_render_target(land, tex, size, ue, world):
    """Fallback: destructive-ish render-target import into the named layer, else index 0."""
    wanted = ue.get("edit_layer", "Tir")
    names = step("list edit layers", lambda: layer_names(land), [])
    index = names.index(wanted) if wanted in names else 0
    log("fallback edit layer index: %d" % index)
    step("set Z location", lambda: land.set_actor_location(
        unreal.Vector(*(list(land.get_actor_location().to_tuple()[:2]) + [float(ue["location_z_cm"])])), False, False))
    step("texture compression", lambda: tex.set_editor_property(
        "compression_settings", unreal.TextureCompressionSettings.TC_GRAYSCALE))
    step("texture srgb off", lambda: tex.set_editor_property("srgb", False))
    rt = make_render_target(world, size)
    mat = build_material(tex)
    unreal.RenderingLibrary.draw_material_to_render_target(world, rt, mat)
    if not land.landscape_import_heightmap_from_render_target(rt, False, index):
        raise RuntimeError("landscape_import_heightmap_from_render_target returned False")


def verify(land, world):
    names = step("layer names", lambda: layer_names(land), [])
    log("edit layers after import: %s" % names)
    def sample():
        log("landscape transform=%s" % land.get_actor_transform())
        # the layer stack settles over a couple of updates; re-export until something non-zero shows up
        for attempt in range(4):
            step("force_layers_full_update", land.force_layers_full_update)
            rt = unreal.RenderingLibrary.create_render_target2d(
                world, 512, 512, unreal.TextureRenderTargetFormat.RTF_RGBA16F)
            ok = land.landscape_export_heightmap_to_render_target(rt, True)
            vals = []
            for y in range(5):
                for x in range(5):
                    c = unreal.RenderingLibrary.read_render_target_raw_uv(world, rt, x / 4.0, y / 4.0)
                    vals.append((round(c.r, 4), round(c.g, 4)))
            if any(v != (0.0, 0.0) for v in vals):
                break
        log("export attempt %d" % (attempt + 1))
        log("heightmap export ok=%s samples(rg, row-major 5x5)=%s" % (ok, vals))
        t = land.get_actor_transform()
        metres = [round((t.translation.z + ((r * 255 * 256 + g * 255) - 32768) / 128.0 * t.scale3d.z) / 100.0, 1)
                  for r, g in vals]
        log("decoded world height (m), 5x5 row-major=%s" % metres)
    step("verify export", sample)


def do_import(sidecar, log_path, fit=False, landscape=None):
    """Import one sidecar+png (and its weightmaps and drawn paths) onto the named landscape (see select_landscape).
    Returns {ok, message, warnings, layers, paint_layers, splines, landscape}."""
    info = {"ok": False, "message": "", "warnings": [], "layers": [], "paint_layers": [], "splines": [],
            "landscape": None}
    with open(sidecar, encoding="utf-8") as fh:
        meta = json.load(fh)
    try:
        meta = world_meta(meta)
    except ValueError as exc:
        info["message"] = str(exc)
        log("FAILED: " + info["message"])
        return info
    ue = meta["ue"]
    if "size_in_unreal" in ue:
        log("size in Unreal: %g x real size" % ue["size_in_unreal"])
    size = int(ue["layout"]["vertices"])
    png = os.path.splitext(sidecar)[0] + ".png"
    log("sidecar=%s png=%s size=%d" % (sidecar, png, size))
    if not os.path.exists(png):
        info["message"] = "png not found: %s" % png
        log("FAILED: " + info["message"])
        return info
    try:
        land, pick_warnings = select_landscape(landscape)
    except ValueError as exc:
        info["message"] = str(exc)
        log("FAILED: " + info["message"])
        return info
    info["warnings"] += pick_warnings
    info["landscape"] = str(land.get_name())
    log("using landscape %s" % land.get_name())
    if fit:
        info["warnings"] += step("fit landscape", lambda: fit_landscape(land, meta), []) or []
        step("frame camera", lambda: frame_camera(land, meta))
    w = warn_z_range(land, meta)
    if w:
        info["warnings"].append(w)
    world = get_world()
    tex = step("import png", lambda: patch_texture(png, "Height", ue))
    if tex is None:
        info["message"] = "could not import the png as a texture"
        log("FAILED: " + info["message"])
        return info

    try:
        painted, layer_warnings = apply_patch(land, tex, meta, world, os.path.dirname(os.path.abspath(sidecar)))
        info["paint_layers"] = painted
        info["warnings"] += layer_warnings
        info["message"] = "imported %d x %d onto the texture-patch edit layer" % (size, size)
        if painted:
            info["message"] += " with %d material layers" % len(painted)
        info["ok"] = True
        log("import via TEXTURE PATCH (non-destructive edit layer) SUCCEEDED")
    except Exception as exc:
        log("STEP FAILED: texture patch path: %s" % exc)
        try:
            apply_render_target(land, tex, size, ue, world)
            info["message"] = "imported %d x %d via the render-target fallback (into an existing layer)" % (size, size)
            info["ok"] = True
            if meta["ue"].get("layers"):
                info["warnings"].append("material layers need the texture patch; they were not applied")
            log("import via RENDER TARGET fallback SUCCEEDED")
        except Exception as exc2:
            info["message"] = "texture patch failed (%s); render target fallback failed (%s)" % (exc, exc2)
            log("STEP FAILED: render target fallback: %s" % exc2)
    if info["ok"]:
        made, spline_warnings = step("drawn paths as splines", lambda: apply_splines(
            land, meta, os.path.dirname(os.path.abspath(sidecar))), ([], ["drawn paths were not sent as splines"]))
        info["splines"] = made
        info["warnings"] += spline_warnings
        if made:
            info["message"] += "; %d drawn path(s) as Landscape Splines (guides only)" % len(made)
    verify(land, world)
    info["layers"] = step("layer names", lambda: layer_names(land), [])
    return info


# ------------------------------------------------------------------------------------------- drawn paths
# Tir's drawn paths become Landscape Splines on the landscape (docs/spikes/ue-splines/FINDINGS.md). They are guides:
# raise/lower are off and no paint layer is set, because Tir's heightfield already carries each path's shape, and
# Python cannot put a splines edit layer above Tir's patch. Python cannot fill a spline's hidden control-point and
# segment arrays either, so the splines go in as T3D text through one level import per push, as the landscape
# spline tool's own copy and paste does.
SPLINE_TAG = "TirPath"
# Each spline actor Tir makes also carries "TirPathActor:<its own object name>". Only an actor whose tag matches its
# name is Tir's to replace: a copy the student made (duplicate, copy and paste) has a new name and is left alone.
OWNER_TAG = "TirPathActor:"
# The mesh "Road meshes" lays along each spline (the sidecar's ue.spline_meshes).
ROAD_MESH = "/Engine/BasicShapes/Plane"
# A mesh to lay along every spline whatever the push says, e.g. "/Engine/BasicShapes/Plane"; empty (the default)
# follows the push. Set it in the editor's Python console (tir_import.SPLINE_MESH = "...") or with the
# TIR_SPLINE_MESH environment variable, which wins over both.
SPLINE_MESH = ""
# How far above the spline a mesh sits, centimetres, so a flat mesh does not flicker against the ground.
SPLINE_MESH_LIFT_CM = 30.0
# The road mesh's height scale (see spline_mesh_entry).
ROAD_MESH_FLATTEN = 0.01
MAX_PATHS = 256
# Control points in one push, all paths together (tir_ue::MAX_SPLINE_POINTS, which Tir never exceeds).
MAX_TOTAL_POINTS = 20000
MAX_COORD_M = 1.0e7
MAX_NAME_CHARS = 64
# Import tasks stay alive until the editor quits: a freed task's element handle crashed the editor at frame end.
# One task per push.
_KEEP = []
_SPLINE_IMPORTS = [0]


def _name(v, what):
    """A path's name as the student typed it, for the label, the ack and warnings: text, control characters
    dropped, at most MAX_NAME_CHARS."""
    if not isinstance(v, str):
        raise ValueError("%s must be text, got %r" % (what, v))
    import unicodedata
    out = "".join(c for c in v[:MAX_NAME_CHARS] if not unicodedata.category(c).startswith("C")).strip()
    return out or "Path"


def t3d_text(v):
    """`v` made safe for a quoted T3D value: accents taken off (NFKD: "T\u00edr" -> "Tir", "Rivi\u00e8re" -> "Riviere"), then
    ASCII letters, digits, spaces and hyphens only, so nothing can end the quoted value."""
    import unicodedata
    plain = unicodedata.normalize("NFKD", v).encode("ascii", "ignore").decode("ascii")
    out = "".join(c if c.isalnum() or c in " -" else " " for c in plain).strip()
    return out or "Path"


def parse_paths(raw, scale=1.0):
    """Validate the sidecar's ue.paths (untrusted input) and apply Size in Unreal: positions, heights, widths and
    falloffs times `scale`, directions unchanged. Returns a list of {id, name, t3d_name, falloff_m, points:
    [{pos_m, z_m, width_m, dir}]}, or raises ValueError. Absent means no paths."""
    if raw is None:
        return []
    if not isinstance(raw, list) or len(raw) > MAX_PATHS:
        raise ValueError("paths must be a list of at most %d paths" % MAX_PATHS)
    s = _number(scale, "scale", MIN_SCALE, MAX_SCALE)
    out, total = [], 0
    for i, p in enumerate(raw):
        what = "path %d" % i
        if not isinstance(p, dict):
            raise ValueError("%s must be an object" % what)
        pts = p.get("points")
        if not isinstance(pts, list) or len(pts) < 2:
            raise ValueError("%s needs at least 2 points" % what)
        total += len(pts)
        if total > MAX_TOTAL_POINTS:
            raise ValueError("more than %d control points in all" % MAX_TOTAL_POINTS)
        parsed = []
        for k, q in enumerate(pts):
            w = "%s point %d" % (what, k)
            if not isinstance(q, dict):
                raise ValueError("%s must be an object" % w)
            pos, d = q.get("pos_m"), q.get("dir")
            if not isinstance(pos, list) or len(pos) != 2 or not isinstance(d, list) or len(d) != 3:
                raise ValueError("%s needs pos_m [x, y] and dir [x, y, z]" % w)
            parsed.append({
                "pos_m": [_number(v, w + " pos_m", -MAX_COORD_M, MAX_COORD_M) * s for v in pos],
                "z_m": _number(q.get("z_m"), w + " z_m", -MAX_COORD_M, MAX_COORD_M) * s,
                "width_m": _number(q.get("width_m"), w + " width_m", 0.0, 1.0e5) * s,
                "dir": [_number(v, w + " dir", -1.0001, 1.0001) for v in d],
            })
        name = _name(p.get("name"), what + " name")
        out.append({"id": t3d_text(_name(p.get("id"), what + " id")[:32]).replace(" ", ""),
                    "name": name, "t3d_name": t3d_text(name),
                    "falloff_m": _number(p.get("falloff_m"), what + " falloff_m", 0.0, 1.0e5) * s,
                    "points": parsed})
    return out


def spline_actor_name():
    """A T3D actor's object name: new on every import (a taken name fails the import), never the label plus
    "_..." (such names import nothing, silently; see docs/spikes/ue-splines/t3d_name_rule.py), and short: in UE 5.8
    names of 17 characters imported and names of 20 or more imported nothing, silently. So: TirS, the time in
    milliseconds as 7 letters (repeats after 93 days) and this session's actor count as 3 letters: 14 characters."""
    import time

    def letters(n, width):
        return "".join(chr(ord("a") + (n // 26 ** k) % 26) for k in reversed(range(width)))
    _SPLINE_IMPORTS[0] += 1
    return "TirS%s%s" % (letters(int(time.time() * 1000), 7), letters(_SPLINE_IMPORTS[0], 3))


def spline_actor_t3d(path, corner_cm, land_path, name):
    """T3D text of one LandscapeSplineActor holding `path` (already at Unreal's size) on the landscape whose first
    vertex is at `corner_cm`. Location is the actor's local space; the actor imports at the origin, so it is world
    centimetres. Width is the half-width; the end connection's tangent length is negative."""
    import math
    pts = path["points"]
    loc = [(corner_cm[0] + q["pos_m"][0] * 100.0, corner_cm[1] + q["pos_m"][1] * 100.0, q["z_m"] * 100.0)
           for q in pts]
    fall = path["falloff_m"] * 100.0
    decl, body = [], []
    for i, q in enumerate(pts):
        d = q["dir"]
        yaw = math.degrees(math.atan2(d[1], d[0]))
        pitch = math.degrees(math.atan2(d[2], math.hypot(d[0], d[1])))
        segs = []
        if i > 0:
            segs.append("(Segment=LandscapeSplineSegment'TirSeg_%d',End=True)" % (i - 1))
        if i < len(pts) - 1:
            segs.append("(Segment=LandscapeSplineSegment'TirSeg_%d',End=False)" % i)
        decl.append('            Begin Object Class=/Script/Landscape.LandscapeSplineControlPoint Name="TirCP_%d"\n'
                    '            End Object\n' % i)
        body.append(
            '            Begin Object Name="TirCP_%d"\n'
            '               Location=(X=%.2f,Y=%.2f,Z=%.2f)\n'
            '               Rotation=(Pitch=%.4f,Yaw=%.4f,Roll=0.0)\n'
            '               Width=%.2f\n'
            '               SideFalloff=%.2f\n'
            '               EndFalloff=%.2f\n'
            '               bRaiseTerrain=False\n'
            '               bLowerTerrain=False\n'
            '%s'
            '            End Object\n' % (
                i, loc[i][0], loc[i][1], loc[i][2], pitch, yaw, q["width_m"] * 50.0, fall, fall,
                "".join("               ConnectedSegments(%d)=%s\n" % (k, sg) for k, sg in enumerate(segs))))
    for i in range(len(pts) - 1):
        a, b = loc[i], loc[i + 1]
        ln = max(math.sqrt(sum((b[k] - a[k]) ** 2 for k in range(3))), 1.0)
        decl.append('            Begin Object Class=/Script/Landscape.LandscapeSplineSegment Name="TirSeg_%d"\n'
                    '            End Object\n' % i)
        body.append(
            '            Begin Object Name="TirSeg_%d"\n'
            "               Connections(0)=(ControlPoint=LandscapeSplineControlPoint'TirCP_%d',TangentLen=%.2f)\n"
            "               Connections(1)=(ControlPoint=LandscapeSplineControlPoint'TirCP_%d',TangentLen=%.2f)\n"
            '               bRaiseTerrain=False\n'
            '               bLowerTerrain=False\n'
            '            End Object\n' % (i, i, ln, i + 1, -ln))
    arrays = "".join("            ControlPoints(%d)=LandscapeSplineControlPoint'TirCP_%d'\n" % (i, i)
                     for i in range(len(pts)))
    arrays += "".join("            Segments(%d)=LandscapeSplineSegment'TirSeg_%d'\n" % (i, i)
                      for i in range(len(pts) - 1))
    comp = "RootComponent0"
    return ("      Begin Actor Class=/Script/Landscape.LandscapeSplineActor Name=%s\n"
            '         Begin Object Class=/Script/Landscape.LandscapeSplinesComponent Name="%s"\n%s'
            "         End Object\n"
            '         Begin Object Name="%s"\n%s%s'
            "         End Object\n"
            "         LandscapeActor=Landscape'%s'\n"
            '         Tags(0)="%s"\n'
            '         Tags(1)="TirPathId:%s"\n'
            '         ActorLabel="TirPath %s"\n'
            "      End Actor\n") % (
        name, comp, "".join(decl), comp, "".join(body), arrays, land_path, SPLINE_TAG, path["id"], path["t3d_name"])


def splines_t3d(paths, corner_cm, land_path):
    """T3D text of one level holding a LandscapeSplineActor per path, each under a new name."""
    return ("Begin Map\n   Begin Level\n%s   End Level\nEnd Map\n"
            % "".join(spline_actor_t3d(p, corner_cm, land_path, spline_actor_name()) for p in paths))


def _has_tag(actor, tag):
    return any(str(t) == tag for t in actor.get_editor_property("tags"))


def is_tir_spline(actor):
    """True for a Landscape Spline actor Tir made and may replace: tagged TirPath and owning its own name."""
    return (isinstance(actor, unreal.LandscapeSplineActor) and _has_tag(actor, SPLINE_TAG)
            and _has_tag(actor, OWNER_TAG + actor.get_name()))


def tir_spline_actors():
    return [a for a in all_actors() if is_tir_spline(a)]


def spline_objects(actor):
    """The control points and segments under the actor's splines component, found by name (Python cannot read
    the component's ControlPoints / Segments arrays)."""
    comp = actor.get_components_by_class(unreal.LandscapeSplinesComponent)[0]
    found = {"TirCP_%d": [], "TirSeg_%d": []}
    for pattern, out in found.items():
        while True:
            o = unreal.find_object(None, "%s.%s" % (comp.get_path_name(), pattern % len(out)))
            if o is None:
                break
            out.append(o)
    return comp, found["TirCP_%d"], found["TirSeg_%d"]


def remove_tir_splines():
    """Delete the Landscape Spline actors Tir made (is_tir_spline); the student's own splines, and copies of Tir's,
    stay. The selection is cleared first (a selected actor destroyed here crashes the editor later), but only when
    there is something to delete."""
    mine = tir_spline_actors()
    if not mine:
        return 0
    sub = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
    sub.select_nothing()
    for a in mine:
        sub.destroy_actor(a)
    return len(mine)


def spline_mesh_entry(mesh):
    entry = unreal.LandscapeSplineMeshEntry()
    entry.set_editor_property("mesh", mesh)
    entry.set_editor_property("scale_to_width", True)
    entry.set_editor_property("forward_axis", unreal.SplineMeshAxis.X)
    entry.set_editor_property("up_axis", unreal.SplineMeshAxis.Z)
    # Scale to width grows the mesh's height with the path's width as well. The flat plane has no height to show,
    # but its thin collision box does: on a path a kilometre wide it would stand metres up. Flatten it.
    entry.set_editor_property("scale", unreal.Vector(1.0, 1.0, ROAD_MESH_FLATTEN))
    return entry


def finish_spline(actor, path, land, mesh):
    """Give an imported spline actor its landscape, its owner tag, the path's own name as its label, rebuild it from
    the imported data, and lay `mesh` along it (None for none)."""
    actor.set_editor_property("landscape_actor", land)
    tags = list(actor.get_editor_property("tags")) + [unreal.Name(OWNER_TAG + actor.get_name())]
    actor.set_editor_property("tags", tags)
    if not is_tir_spline(actor):
        raise RuntimeError("could not tag the spline as Tir's")
    # An API call, not T3D text: the label carries the name exactly as typed, accents and all.
    actor.set_actor_label("TirPath " + path["name"])
    _, cps, segs = spline_objects(actor)
    if len(cps) != len(path["points"]):
        raise RuntimeError("%d of %d control points imported" % (len(cps), len(path["points"])))
    # Setting a control point property runs its post-edit change, which rebuilds the spline from the imported data.
    for cp in cps:
        cp.set_editor_property("location", cp.get_editor_property("location"))
        if mesh is not None:
            cp.set_editor_property("segment_mesh_offset", SPLINE_MESH_LIFT_CM)
    if mesh is not None:
        for sg in segs:
            sg.set_editor_property("place_spline_meshes_in_streaming_levels", False)
            sg.set_editor_property("spline_meshes", [spline_mesh_entry(mesh)])


def import_splines(paths, corner_cm, land, folder):
    """Import every path as a LandscapeSplineActor on `land` in one level import. Returns {path id: actor}."""
    sub = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
    t3d = os.path.join(folder, "tir_splines.t3d")
    with open(t3d, "w") as fh:
        fh.write(splines_t3d(paths, corner_cm, land.get_path_name()))
    before = set(a.get_path_name() for a in all_actors())
    task = unreal.AssetImportTask()
    for key, value in (("filename", t3d), ("destination_path", "/Game/Tir"), ("automated", True),
                       ("save", False), ("factory", unreal.LevelFactory())):
        task.set_editor_property(key, value)
    _KEEP.append(task)
    try:
        unreal.AssetToolsHelpers.get_asset_tools().import_asset_tasks([task])
    finally:
        sub.select_nothing()  # the import selects what it made
        try:
            os.remove(t3d)
        except OSError:
            pass
    made = {}
    for a in all_actors():
        if a.get_path_name() in before or not isinstance(a, unreal.LandscapeSplineActor):
            continue
        for p in paths:
            if _has_tag(a, "TirPathId:" + p["id"]):
                made[p["id"]] = a
    return made


def spline_mesh(ue):
    """The mesh to lay along the splines, or None: TIR_SPLINE_MESH, else SPLINE_MESH, else the road mesh when the
    push asks for road meshes. Returns (mesh or None, warnings)."""
    wanted = os.environ.get("TIR_SPLINE_MESH") or SPLINE_MESH or (ROAD_MESH if ue.get("spline_meshes") is True else "")
    if not wanted:
        return None, []
    mesh = step("load spline mesh", lambda: unreal.EditorAssetLibrary.load_asset(wanted))
    if not isinstance(mesh, unreal.StaticMesh):
        return None, ["the road mesh %s is not a static mesh; the splines have no mesh" % wanted]
    return mesh, []


def apply_splines(land, meta, folder):
    """Replace Tir's Landscape Splines with the push's paths (a push without paths removes them).
    Returns (names made, warnings); names are as the student typed them."""
    ue = meta["ue"]
    try:
        paths = parse_paths(ue.get("paths"), ue.get("size_in_unreal", 1.0))
    except ValueError as exc:
        log("WARNING: drawn paths left out, the splines from the last push were kept: %s" % exc)
        return [], ["drawn paths were not sent as splines (the splines from the last push were kept): %s" % exc]
    gone = remove_tir_splines()
    if gone:
        log("removed %d Tir spline(s) from the last push" % gone)
    if not paths:
        return [], []
    mesh, warnings = spline_mesh(ue)
    try:
        made = import_splines(paths, terrain_corner(land), land, folder)
    except Exception as exc:
        log("STEP FAILED: splines import: %s" % exc)
        return [], warnings + ["the drawn paths were not made as splines: %s" % exc]
    names = []
    for p in paths:
        a = made.get(p["id"])
        try:
            if a is None:
                raise RuntimeError("the spline did not import")
            finish_spline(a, p, land, mesh)
            names.append(p["name"])
        except Exception as exc:
            if a is not None and not is_tir_spline(a):
                # Untagged, the next push could never replace it.
                step("remove the untagged spline", lambda a=a: unreal.get_editor_subsystem(
                    unreal.EditorActorSubsystem).destroy_actor(a))
            log("STEP FAILED: spline %s: %s" % (p["name"], exc))
            warnings.append("path %s was not made as a spline: %s" % (p["name"], exc))
    log("made %d Landscape Spline(s) as guides (they do not shape the ground): %s" % (len(names), ", ".join(names)))
    return names, warnings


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
        ok = do_import(sidecar, path, fit=bool(os.environ.get("TIR_FIT")))["ok"]
    except Exception as exc:
        log("FAILED: %s" % exc)
    flush(path)
    return 0 if ok else 1


if __name__ == "__main__":
    main()
