# End-to-end check of a real `tir push --starter-material` in Unreal, headless, plus rendered views.
# Run with -ExecCmds="py run_material_e2e.py" (not -ExecutePythonScript): the renders need editor ticks.
# Env: TIR_BRIDGE (bridge folder with the push), TIR_E2E_OUT (folder for PNGs and e2e-check.json).
# 1. Load the PCG sample level (it has a Landscape) and import the latest push twice (the second must reuse
#    the base material and textures).
# 2. Checks: heights (line traces vs the pushed 16-bit PNG), paint layers, material instance and parent,
#    textures imported once, instance parameters (roughness channel, height centre: the colour texture's mean
#    luminance), ack. Written to <out>/e2e-check.json.
#    Through the plugin (TIR_VIA_PLUGIN=1) also its set-up slots: a probe surface material (an engine-texture
#    material instance under /Game/TirProbeSurface) checked into the Grass and Rock slots of /Game/Tir/TirSetup gives
#    those layers its textures, kept on a second push; then Grass as a guess and Rock empty give Tir's back.
# 3. Render: a SceneCapture2D from an overview, a mid view of the gorge wall and a close-up where grass meets
#    rock, waiting for shaders between captures; then the same views with the flat M_TirLayers material.
#    PNGs go to <out>/<material>-<view>.png. The editor quits when done.
import os, sys, json, struct, zlib
import unreal

folder = os.environ["TIR_BRIDGE"]
out_dir = os.environ["TIR_E2E_OUT"]
os.makedirs(out_dir, exist_ok=True)
sys.path.insert(0, folder)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tir_bridge
import plugin_shim  # noqa: E402
via_plugin = plugin_shim.install(tir_bridge)
import tir_import
import layer_check

L = lambda s: unreal.log("TIRE2E " + str(s))
mel, eal = unreal.MaterialEditingLibrary, unreal.EditorAssetLibrary
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
L("load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
tir_import.SAVE_ASSETS = True
checks, out = {}, {}


def png_gray(path):
    """Greyscale PNG (8 or 16 bit) -> (w, h, values 0..1 row-major). Pure Python, Paeth etc."""
    d = open(path, "rb").read()
    pos, idat, w, h, depth = 8, b"", 0, 0, 8
    while pos < len(d):
        ln = struct.unpack(">I", d[pos:pos + 4])[0]
        typ, body = d[pos + 4:pos + 8], d[pos + 8:pos + 8 + ln]
        if typ == b"IHDR":
            w, h = struct.unpack(">II", body[:8])
            depth, ctype = body[8], body[9]
            if ctype != 0:
                raise ValueError("%s: colour type %d, want greyscale" % (path, ctype))
        elif typ == b"IDAT":
            idat += body
        pos += 12 + ln
    bpp = depth // 8
    stride = w * bpp
    raw, prev, vals = zlib.decompress(idat), bytearray(stride), []
    for y in range(h):
        f = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - bpp] if i >= bpp else 0
            b = prev[i]
            c = prev[i - bpp] if i >= bpp else 0
            if f == 1:
                line[i] = (line[i] + a) & 255
            elif f == 2:
                line[i] = (line[i] + b) & 255
            elif f == 3:
                line[i] = (line[i] + (a + b) // 2) & 255
            elif f == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else (b if pb <= pc else c))) & 255
        if bpp == 2:
            vals.extend((line[2 * i] << 8 | line[2 * i + 1]) / 65535.0 for i in range(w))
        else:
            vals.extend(v / 255.0 for v in line)
        prev = line
    return w, h, vals


def trace_z(world, x, y):
    hit = unreal.SystemLibrary.line_trace_single(
        world, unreal.Vector(x, y, 1.0e7), unreal.Vector(x, y, -1.0e7),
        unreal.TraceTypeQuery.TRACE_TYPE_QUERY1, False, [], unreal.DrawDebugTrace.NONE, True)
    hit = hit[0] if isinstance(hit, tuple) else hit
    t = hit.to_tuple() if hit is not None else None
    return t[4].z if t and t[0] else None


def probe_surface():
    """MI_ProbeSurface under /Game/TirProbeSurface, standing in for a Fab surface: a parent material with texture
    parameters "Diffuse" (DefaultDiffuse), "Tex_N" (a normal map whose name says nothing, found by its settings) and
    "ORM" (a Masks texture, roughness in green); the instance overrides Diffuse with DefaultWhiteGrid. Returns the
    instance and the textures the plugin should take, by Tir role."""
    at = unreal.AssetToolsHelpers.get_asset_tools()
    folder_p = "/Game/TirProbeSurface"
    tex = {k: eal.load_asset(p) for k, p in (("diffuse", "/Engine/EngineMaterials/DefaultDiffuse"),
                                              ("grid", "/Engine/EngineMaterials/DefaultWhiteGrid"),
                                              ("normal", "/Engine/EngineMaterials/DefaultNormal"),
                                              ("orm", "/Engine/EngineMaterials/DefaultDiffuse_TC_Masks"))}
    out["probe_surface_textures"] = {k: [t.get_path_name(), str(t.get_editor_property("compression_settings")),
                                         t.get_editor_property("srgb")] for k, t in tex.items()}
    mat = at.create_asset("M_ProbeSurface", folder_p, unreal.Material, unreal.MaterialFactoryNew())

    def sampler(t):
        cs = t.get_editor_property("compression_settings")
        if cs == unreal.TextureCompressionSettings.TC_NORMALMAP:
            return unreal.MaterialSamplerType.SAMPLERTYPE_NORMAL
        if cs == unreal.TextureCompressionSettings.TC_MASKS:
            return unreal.MaterialSamplerType.SAMPLERTYPE_MASKS
        return unreal.MaterialSamplerType.SAMPLERTYPE_COLOR if t.get_editor_property("srgb") else \
            unreal.MaterialSamplerType.SAMPLERTYPE_LINEAR_COLOR

    for i, (name, t, out_pin, prop) in enumerate((
            ("Diffuse", tex["diffuse"], "RGB", unreal.MaterialProperty.MP_BASE_COLOR),
            ("Tex_N", tex["normal"], "RGB", unreal.MaterialProperty.MP_NORMAL),
            ("ORM", tex["orm"], "G", unreal.MaterialProperty.MP_ROUGHNESS))):
        e = mel.create_material_expression(mat, unreal.MaterialExpressionTextureSampleParameter2D, -400, i * 250)
        e.set_editor_property("parameter_name", name)
        e.set_editor_property("texture", t)
        e.set_editor_property("sampler_type", sampler(t))
        mel.connect_material_property(e, out_pin, prop)
    mel.recompile_material(mat)
    mi = at.create_asset("MI_ProbeSurface", folder_p, unreal.MaterialInstanceConstant,
                         unreal.MaterialInstanceConstantFactoryNew())
    mel.set_material_instance_parent(mi, mat)
    mel.set_material_instance_texture_parameter_value(mi, "Diffuse", tex["grid"])
    mel.update_material_instance(mi)
    eal.save_directory(folder_p + "/", only_if_is_dirty=False, recursive=True)
    return mi, {"albedo": tex["grid"], "normal": tex["normal"], "roughness": tex["orm"]}


def slot_checks(tir_mi):
    """The plugin's set-up slots (D3, D4): a checked material in a slot gives that layer its textures, referenced as
    they are, on this push and the next; a guess or an empty slot gives Tir's own textures back."""
    lib = unreal.TirBridgeLibrary
    surface, want = probe_surface()
    setup = lib.get_setup(True)
    checks["set-up asset /Game/Tir/TirSetup with Grass, Rock and Snow slots"] = setup is not None and \
        eal.does_asset_exist("/Game/Tir/TirSetup") and \
        set(["Grass", "Rock", "Snow"]) <= set(str(k) for k in setup.get_editor_property("materials").keys())
    tir_tex = {(l, r): mel.get_material_instance_texture_parameter_value(tir_mi, tir_import.texture_param_name(l, r))
               for l in ("Grass", "Rock") for r in ("albedo", "normal", "roughness")}
    for layer in ("Grass", "Rock"):
        checks["set the %s slot" % layer] = lib.set_material_slot(layer, surface, False)
    got, gl = lib.resolve_material_slot(land, "Grass")
    checks["the Grass slot resolves to the probe surface"] = got == surface and not gl

    def slot_textures():
        return {(l, r): mel.get_material_instance_texture_parameter_value(tir_mi, tir_import.texture_param_name(l, r))
                for l in ("Grass", "Rock") for r in ("albedo", "normal", "roughness")}

    def channel(l):
        c = mel.get_material_instance_vector_parameter_value(tir_mi, "%s Roughness Channel" % l)
        return [round(c.r, 3), round(c.g, 3)]

    n0 = len(tir_import.LOG)
    ack3 = tir_bridge.process_once(folder, force=True)
    log3 = list(tir_import.LOG)[n0:]
    checks["slot push ok"] = bool(ack3 and ack3.get("ok"))
    have = slot_textures()
    out["slot_textures"] = {"%s %s" % k: (v.get_path_name() if v else None) for k, v in have.items()}
    checks["Grass and Rock take the slot's textures (colour by name, normal by settings, ORM by name)"] = all(
        have[(l, r)] == want[r] for l in ("Grass", "Rock") for r in ("albedo", "normal", "roughness"))
    checks["an ORM map's roughness is its green channel"] = channel("Grass") == [0.0, 1.0] and channel("Rock") == [0.0, 1.0]
    checks["the log says where the textures come from"] = any("Grass takes its textures from" in x for x in log3)
    checks["the slot's textures are not copied"] = not any("imported texture" in x for x in log3)
    centre = mel.get_material_instance_scalar_parameter_value(tir_mi, "Rock Height Centre")
    out["slot_rock_height_centre"] = round(centre, 4)
    L("Rock Height Centre from the slot's colour texture: %s" % out["slot_rock_height_centre"])
    checks["Rock Height Centre from the slot's colour texture in (0, 1)"] = 0.0 < centre < 1.0
    # A second push of the same files: the slot's textures stay; nothing is imported or built.
    n0 = len(tir_import.LOG)
    ack4 = tir_bridge.process_once(folder, force=True)
    log4 = list(tir_import.LOG)[n0:]
    checks["second slot push ok"] = bool(ack4 and ack4.get("ok"))
    checks["the slot's textures survive a second push"] = slot_textures() == have
    checks["the second slot push imports and builds nothing"] = not any(
        "imported texture" in x or "created base material" in x for x in log4)
    # A guessed slot is not used, and an empty one falls through: Tir's own textures come back.
    lib.set_material_slot("Grass", surface, True)
    lib.set_material_slot("Rock", None, False)
    ack5 = tir_bridge.process_once(folder, force=True)
    checks["push with a guessed and an empty slot ok"] = bool(ack5 and ack5.get("ok"))
    checks["a guessed or empty slot gives Tir's textures back"] = slot_textures() == tir_tex
    checks["and Tir's roughness channel"] = channel("Grass") == [1.0, 0.0] and channel("Rock") == [1.0, 0.0]


latest = json.load(open(os.path.join(folder, "latest.json")))
sidecar = tir_import.inside(folder, latest["sidecar"])
push_dir = os.path.dirname(sidecar)
meta = json.load(open(sidecar))
spec = meta["ue"]["material"]
# The height blend is where the white stroke was (a dark texture's height 0 everywhere). When the push has no
# height-blend layer, Rock (else the second layer) becomes one in this scratch copy of the push, so the height
# centre is checked and the renders show a height-blended edge.
if not any(l.get("blend") == "height" for l in spec["layers"]) and len(spec["layers"]) > 1:
    hl = next((l for l in spec["layers"] if l["name"] == "Rock"), spec["layers"][1])
    hl["blend"] = "height"
    with open(sidecar, "w") as fh:
        json.dump(meta, fh, indent=1)
    L("made %s a height-blend layer for the height-centre check" % hl["name"])
land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
world = tir_import.get_world()
# Sizes as Unreal builds them ("Size in Unreal", ue.scale): extent and heights scaled together.
scale = float(meta["ue"].get("scale", 1.0))
wmeta = tir_import.world_meta(meta)
size_cm = [float(v) * 100.0 for v in wmeta["extent"]["size_m"]]
lo_m, hi_m = float(wmeta["height_min_m"]), float(wmeta["height_max_m"])
out["size_in_unreal"] = scale
x0 = y0 = 0.0
try:
    ack1 = tir_bridge.process_once(folder, force=True)
    log1 = list(tir_import.LOG)
    L("ack 1: %s" % json.dumps(ack1))
    out["ack"] = ack1
    checks["ack ok"] = bool(ack1 and ack1.get("ok"))
    out["ack_warnings"] = ack1.get("warnings", []) if ack1 else []
    x0, y0 = tir_import.terrain_corner(land)
    # The fitted landscape spans the terrain at its size in Unreal.
    _, ext = land.get_actor_bounds(False)
    out["landscape_extent_m"] = [round(ext.x * 2.0 / 100.0, 1), round(ext.y * 2.0 / 100.0, 1)]
    want_m = [c / 100.0 for c in size_cm]
    checks["landscape spans %.0f m (%g x real size)" % (want_m[0], scale)] = all(
        abs(a - b) <= 0.01 * b for a, b in zip(out["landscape_extent_m"], want_m))
    # Heights: n x n line traces against the landscape collision vs the pushed 16-bit PNG.
    w, h, hv = png_gray(os.path.splitext(sidecar)[0] + ".png")
    n, diffs, samples = 7, [], []
    for j in range(n):
        for i in range(n):
            u, v = (i + 0.5) / n, (j + 0.5) / n
            want = lo_m + hv[min(h - 1, int(v * h)) * w + min(w - 1, int(u * w))] * (hi_m - lo_m)
            z = trace_z(world, x0 + u * size_cm[0], y0 + v * size_cm[1])
            got = None if z is None else z / 100.0
            samples.append([round(want, 1), None if got is None else round(got, 1)])
            diffs.append(abs(want - got) if got is not None else 1e9)
    out["heights_png_vs_traced_m"] = samples
    out["height_mean_abs_diff_m"] = round(sum(diffs) / len(diffs), 2)
    out["height_max_abs_diff_m"] = round(max(diffs), 2)
    checks["heights match the push (mean < 8 m)"] = out["height_mean_abs_diff_m"] < 8.0
    # Paint layers.
    names = [l["name"] for l in meta["ue"]["layers"]]
    out["target_layers"] = [str(x) for x in land.get_target_layer_names()]
    checks["paint layers Grass/Rock/Snow/Flow/Deposit on the landscape"] = \
        set(["Grass", "Rock", "Snow", "Flow", "Deposit"]) <= set(out["target_layers"])
    lc = layer_check.check(folder, ack1.get("paint_layers", []), tag="TIRE2E")
    out["layer_check"] = lc
    checks["paint-layer weights match the weightmaps"] = bool(lc.get("ok"))
    # Material.
    mi_name = tir_import.instance_name(land)
    mi_path = "%s/%s" % (tir_import.MAT_DIR, mi_name)
    bases = sorted(p.rsplit("/", 1)[-1].split(".")[0] for p in eal.list_assets(tir_import.MAT_DIR, False, False)
                   if p.rsplit("/", 1)[-1].startswith("M_TirLandscape_"))
    out["bases"] = bases
    mat = land.get_editor_property("landscape_material")
    out["landscape_material"] = mat.get_path_name() if mat else None
    mi = eal.load_asset(mi_path) if eal.does_asset_exist(mi_path) else None
    checks["landscape material is MI_Tir_<label>"] = mi is not None and mat == mi
    parent = mi.get_editor_property("parent") if mi else None
    out["instance_parent"] = parent.get_path_name() if parent else None
    checks["parent is M_TirLandscape_<sig>"] = len(bases) == 1 and parent is not None and \
        parent.get_name() == bases[0] and bases[0] == "M_TirLandscape_" + tir_import.material_sig(
            tir_import.parse_material(spec, push_dir))
    tex = sorted(p.rsplit("/", 1)[-1].split(".")[0] for p in eal.list_assets(tir_import.TEX_DIR, False, False))
    out["textures"] = tex
    n_tex = sum(1 for l in spec["layers"] for r in tir_import.ROLES if l.get(r))
    checks["each texture imported once (%d)" % n_tex] = len(tex) == n_tex and \
        sum(1 for line in log1 if "imported texture" in line) == n_tex
    pspec = tir_import.parse_material(spec, push_dir)
    params = {}
    for l in pspec["layers"]:
        nm = l["name"]
        params["%s Tiling (m)" % nm] = (mel.get_material_instance_scalar_parameter_value(mi, "%s Tiling (m)" % nm),
                                        l["tiling_m"])
        params["%s Roughness" % nm] = (mel.get_material_instance_scalar_parameter_value(mi, "%s Roughness" % nm),
                                       l["roughness_scale"])
        for role in tir_import.ROLES:
            pn = tir_import.texture_param_name(nm, role)
            t = mel.get_material_instance_texture_parameter_value(mi, pn) if tir_import.uses(l, role) else None
            params[pn] = (t.get_name() if t else None, l[role][1] if tir_import.uses(l, role) else None)
        if l["roughness"] is not None:
            c = mel.get_material_instance_vector_parameter_value(mi, "%s Roughness Channel" % nm)
            w = tir_import.channel_colour(l["roughness_channel"])
            params["%s Roughness Channel" % nm] = ([round(c.r, 3), round(c.g, 3)], [w.r, w.g])
    # Height centre: set by Tir on each height-blend layer to the mean of the texture it blends on. Through the
    # plugin it is measured from the texture's source image; the Python bridge takes the sidecar's fallback (Tir's
    # mean of the same file), so the two agree to within the colour model's rounding.
    centres = {}
    for l in pspec["layers"]:
        if l["blend"] == "height":
            centres[l["name"]] = [round(mel.get_material_instance_scalar_parameter_value(
                mi, "%s Height Centre" % l["name"]), 4), round(tir_import.height_centre(l), 4)]
    out["height_centre_have_tir_mean"] = centres
    L("height centres (instance, Tir's mean): %s" % centres)
    checks["height centre of every height layer in (0, 1), near Tir's mean"] = bool(centres) and all(
        0.0 < h < 1.0 and abs(h - m) < 0.05 for h, m in centres.values())
    q = mel.get_material_instance_vector_parameter_value(mi, tir_import.QUAD_PARAM)
    s = land.get_actor_transform().scale3d
    params[tir_import.QUAD_PARAM] = ([round(q.r, 4), round(q.g, 4)], [round(s.x / 100.0, 4), round(s.y / 100.0, 4)])
    out["params_have_want"] = {k: list(v) for k, v in params.items()}
    checks["instance parameters match the sidecar"] = all(
        (abs(a - b) < 1e-3 if isinstance(a, float) else a == b) for a, b in params.values())
    norm = mel.get_material_instance_texture_parameter_value(mi, "Rock Normal")
    out["normal_flip_green"] = norm.get_editor_property("flip_green_channel") if norm else None
    checks["normal maps not green-flipped (directx)"] = spec.get("normal_convention") == "directx" and \
        out["normal_flip_green"] is False
    stats = mel.get_statistics(parent)
    out["base_ps_instructions"] = stats.get_editor_property("num_pixel_shader_instructions")
    # num_samplers is not filled in on Metal (0 for any material); texture samples per pixel is what it reports.
    out["base_texture_samples"] = stats.get_editor_property("num_pixel_texture_samples")
    checks["base material compiles"] = out["base_ps_instructions"] > 0
    # A second push of the same files reuses everything.
    ack2 = tir_bridge.process_once(folder, force=True)
    log2 = list(tir_import.LOG)[len(log1):] if tir_import.LOG[:len(log1)] == log1 else list(tir_import.LOG)
    checks["re-push ok"] = bool(ack2 and ack2.get("ok"))
    checks["re-push imports no texture and builds no base"] = not any(
        "imported texture" in x or "created base material" in x for x in log2)
    out["repush_warnings"] = ack2.get("warnings", []) if ack2 else []
    if via_plugin:
        slot_checks(mi)
except Exception:
    import traceback
    out["error"] = traceback.format_exc()
    L("failed: %s" % out["error"])
result = {"ok": bool(checks) and all(checks.values()) and "error" not in out, "checks": checks}
result.update(out)
with open(os.path.join(out_dir, "e2e-check.json"), "w") as fh:
    json.dump(result, fh, indent=1)
L("check: %s" % json.dumps(checks))


# ---- Views ----
def ground(u, v):
    z = trace_z(world, x0 + u * size_cm[0], y0 + v * size_cm[1])
    return z if z is not None else (lo_m + hi_m) * 50.0


def mix_spot():
    """(u, v) of a grass/rock edge away from the terrain borders: a cell about half rock with mostly-grass and
    mostly-rock cells within ~50 m, so the close-up shows both layers and the blend between them."""
    by = {}
    for nm in ("Grass", "Rock"):
        by[nm] = png_gray(os.path.join(push_dir, "terrain.layer-%s.png" % nm))
    lw, lh, rock = by["Rock"]
    grass = by["Grass"][2]
    r, best, spot = 3, -9.0, (0.5, 0.5)
    for j in range(lh // 6, lh - lh // 6, 2):
        for i in range(lw // 6, lw - lw // 6, 2):
            ks = [(j + dj) * lw + i + di for dj in range(-r, r + 1, r) for di in range(-r, r + 1, r)]
            score = min(max(grass[k] for k in ks), max(rock[k] for k in ks)) - abs(rock[j * lw + i] - 0.5)
            if score > best:
                best, spot = score, ((i + 0.5) / lw, (j + 0.5) / lh)
    return spot


def views():
    c = unreal.Vector(x0 + size_cm[0] / 2, y0 + size_cm[1] / 2, (lo_m + hi_m) * 50.0)
    d = max(size_cm)
    eye = unreal.Vector(c.x - d * 0.75, c.y - d * 0.75, hi_m * 100.0 + d * 0.45)
    vs = [("overview", eye, c, 60.0)]
    u, v = mix_spot()
    out["closeup_uv"] = [round(u, 3), round(v, 3)]
    tgt = unreal.Vector(x0 + u * size_cm[0], y0 + v * size_cm[1], ground(u, v))
    # Mid: 900 m back and 400 m up (at most a quarter of the terrain back), looking at the transition;
    # close: 60 m back, 35 m up, in Unreal metres at any size, as a walker sees the tiling.
    mid = min(90000.0, 0.25 * max(size_cm))
    for name, back, up, fov in (("mid", mid, mid * 0.45, 50.0), ("closeup", 6000.0, 3500.0, 60.0)):
        e = unreal.Vector(tgt.x - back * 0.7071, tgt.y - back * 0.7071, 0.0)
        e.z = max(tgt.z, ground((e.x - x0) / size_cm[0], (e.y - y0) / size_cm[1])) + up
        vs.append((name, e, tgt, fov))
    return vs


state = {"tick": 0, "phase": "wait", "queue": [], "rt": None, "cap": None, "frames": 0, "files": []}
WARM = 45  # ticks of capture per view: eye adaptation, landscape LODs and texture streaming settle


def setup_capture():
    eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
    actor = eas.spawn_actor_from_class(unreal.SceneCapture2D, unreal.Vector(0, 0, 0), unreal.Rotator(0, 0, 0))
    comp = actor.get_editor_property("capture_component2d")
    rt = unreal.RenderingLibrary.create_render_target2d(world, 1280, 720, unreal.TextureRenderTargetFormat.RTF_RGBA8)
    comp.set_editor_property("texture_target", rt)
    comp.set_editor_property("capture_source", unreal.SceneCaptureSource.SCS_FINAL_COLOR_LDR)
    comp.set_editor_property("capture_every_frame", False)
    comp.set_editor_property("capture_on_movement", False)
    # No depth of field or motion blur: the views are for judging the material, not the camera.
    comp.set_editor_property("show_flag_settings", [unreal.EngineShowFlagsSetting(show_flag_name=f, enabled=False)
                                                    for f in ("DepthOfField", "MotionBlur")])
    pps = comp.get_editor_property("post_process_settings")
    for k, v in (("depth_of_field_fstop", 32.0), ("depth_of_field_focal_distance", 0.0),
                 ("motion_blur_amount", 0.0), ("auto_exposure_bias", 1.0)):
        pps.set_editor_property("override_" + k, True)
        pps.set_editor_property(k, v)
    comp.set_editor_property("post_process_settings", pps)
    daylight()
    state["rt"], state["cap"], state["actor"] = rt, comp, actor


def daylight():
    """Log the level's lights; with TIR_E2E_SUN=1 put the sun at a neutral mid-afternoon angle (in memory only,
    the level is not saved) so the material is judged in daylight rather than the sample level's own mood."""
    eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
    seen, suns = set(), 0
    for a in eas.get_all_level_actors():
        if a.get_path_name() in seen:
            continue
        seen.add(a.get_path_name())
        for cls in (unreal.DirectionalLightComponent, unreal.SkyLightComponent, unreal.ExponentialHeightFogComponent,
                    unreal.SkyAtmosphereComponent, unreal.PostProcessComponent):
            for c in a.get_components_by_class(cls):
                info = {"actor": a.get_actor_label(), "class": cls.__name__}
                for prop in ("intensity", "fog_density", "unbound"):
                    try:
                        info[prop] = c.get_editor_property(prop)
                    except Exception:
                        pass
                if cls is unreal.DirectionalLightComponent:
                    suns += 1
                    info["rotation"] = str(a.get_actor_rotation())
                    if os.environ.get("TIR_E2E_SUN") == "1":
                        a.set_actor_rotation(unreal.Rotator(roll=0.0, pitch=-40.0, yaw=-60.0), False)
                        info["rotation_set"] = "pitch -40, yaw -60"
                if cls is not unreal.DirectionalLightComponent or suns == 1:
                    L("light %s" % info)
    L("directional lights in the level: %d" % suns)


def aim(eye, tgt, fov):
    rot = unreal.MathLibrary.find_look_at_rotation(eye, tgt)
    state["actor"].set_actor_location_and_rotation(eye, rot, False, False)
    state["cap"].set_editor_property("fov_angle", fov)


def finish_shaders():
    unreal.AutomationLibrary.finish_loading_before_screenshot()


def tick(dt):
    st = state
    # finish_loading_before_screenshot() pumps Slate, which calls this callback again from inside itself.
    if st.get("busy"):
        return
    st["tick"] += 1
    st["busy"] = True
    try:
        if st["phase"] == "wait":
            if st["tick"] < 10:
                return
            finish_shaders()
            setup_capture()
            vs = views()
            st["queue"] = [("textured", v) for v in vs] + [("flat", v) for v in vs]
            # Weights again after the editor has ticked: tells a slow merge from a layer that never arrived.
            lc2 = layer_check.check(folder, out.get("ack", {}).get("paint_layers", []), tag="TIRE2E-after")
            out["layer_check_after_ticks"] = lc2
            checks["paint-layer weights match after ticks"] = bool(lc2.get("ok"))
            st["material"] = "textured"
            st["phase"] = "next"
        elif st["phase"] == "next":
            if not st["queue"]:
                st["phase"] = "quit"
                return
            mat, (name, eye, tgt, fov) = st["queue"][0]
            if mat != st["material"]:
                tir_import.set_notify(land, "landscape_material", tir_import.ensure_material())
                st["material"] = mat
                L("switched the landscape to %s" % tir_import.MATERIAL_PATH)
                st["phase"], st["hold"] = "settle", 0
                return
            aim(eye, tgt, fov)
            finish_shaders()
            st["frames"], st["phase"] = 0, "capture"
        elif st["phase"] == "settle":
            st["hold"] += 1
            if st["hold"] >= 10:
                finish_shaders()
                st["phase"] = "next"
        elif st["phase"] == "capture":
            st["cap"].capture_scene()
            st["frames"] += 1
            if st["frames"] == WARM // 2:
                finish_shaders()
            if st["frames"] >= WARM:
                mat, (name, eye, tgt, fov) = st["queue"].pop(0)
                fname = "%s-%s.png" % (mat, name)
                unreal.RenderingLibrary.export_render_target(world, st["rt"], out_dir, fname)
                st["files"].append(fname)
                L("wrote %s (eye %s)" % (os.path.join(out_dir, fname), [round(eye.x), round(eye.y), round(eye.z)]))
                st["phase"] = "next"
        elif st["phase"] == "quit":
            res = json.load(open(os.path.join(out_dir, "e2e-check.json")))
            res["images"], res["closeup_uv"] = st["files"], out.get("closeup_uv")
            res["layer_check_after_ticks"] = out.get("layer_check_after_ticks")
            res["checks"] = checks
            res["ok"] = all(checks.values()) and "error" not in out
            with open(os.path.join(out_dir, "e2e-check.json"), "w") as fh:
                json.dump(res, fh, indent=1)
            L("done")
            unreal.unregister_slate_post_tick_callback(handle)
            unreal.SystemLibrary.quit_editor()
    except Exception:
        import traceback
        L("render failed: %s" % traceback.format_exc())
        unreal.unregister_slate_post_tick_callback(handle)
        unreal.SystemLibrary.quit_editor()
    finally:
        st["busy"] = False


handle = unreal.register_slate_post_tick_callback(tick)
