# Tir -> Unreal import fallback. Runs inside the UE 5.8 editor (Python plugin enabled).
# Usage: UnrealEditor-Cmd Proj.uproject -ExecutePythonScript="tir_import.py <sidecar.json> [--probe]"
# Or from the editor Python console with env var TIR_SIDECAR set.
# Primary: LandscapeTexturePatch (own edit layer). Fallback: render-target import. Every step is guarded and logged.
# Material layers: the sidecar's ue.layers (8-bit weightmaps) become weight patches on the same patch, painting
# landscape target layers of the same names (see apply_layers).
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
    tex.set_editor_property("srgb", False)
    tex.set_editor_property("compression_settings", pick(unreal.TextureCompressionSettings, "TC_GRAYSCALE", "TC_HDR"))
    tex.set_editor_property("mip_gen_settings", unreal.TextureMipGenSettings.TMGS_NO_MIPMAPS)
    save_asset(tex)
    return tex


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
    warnings = []
    infos = ensure_layer_infos(land, layers, folder)
    current = land.get_editor_property("landscape_material")
    if current is None or current.get_path_name().split(".")[0] == MATERIAL_PATH:
        material = ensure_material()
    else:
        material = current
        warnings.append("kept your landscape material %s; for the layers to show, it needs a Landscape Layer "
                        "Blend with layers named %s" % (current.get_name(), ", ".join(
                            l["name"] for l in layers if l.get("weight_blend", True))))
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
    step("texture srgb off", lambda: tex.set_editor_property("srgb", False))
    step("texture compression", lambda: tex.set_editor_property(
        "compression_settings", pick(unreal.TextureCompressionSettings, "TC_GRAYSCALE", "TC_HDR")))
    step("texture no mips", lambda: tex.set_editor_property(
        "mip_gen_settings", unreal.TextureMipGenSettings.TMGS_NO_MIPMAPS))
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


def do_import(sidecar, log_path, fit=False):
    """Import one sidecar+png (and its weightmaps). Returns {ok, message, warnings, layers, paint_layers}."""
    info = {"ok": False, "message": "", "warnings": [], "layers": [], "paint_layers": []}
    with open(sidecar) as fh:
        meta = json.load(fh)
    ue = meta["ue"]
    size = int(ue["layout"]["vertices"])
    png = os.path.splitext(sidecar)[0] + ".png"
    log("sidecar=%s png=%s size=%d" % (sidecar, png, size))
    if not os.path.exists(png):
        info["message"] = "png not found: %s" % png
        log("FAILED: " + info["message"])
        return info
    lands = [l for l in step("find landscapes", find_landscapes, []) if isinstance(l, unreal.Landscape)]
    if not lands:
        info["message"] = "no Landscape actor in the level; create one first (Landscape mode > Manage > New)"
        log("FAILED: " + info["message"])
        return info
    land = lands[0]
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
    verify(land, world)
    info["layers"] = step("layer names", lambda: layer_names(land), [])
    return info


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
