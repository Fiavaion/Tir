# Headless check of the textured landscape material (sidecar ue.material). Loads a level with a Landscape and
# imports three hand-made pushes from the bridge folder TIR_BRIDGE (mat-1, mat-2, mat-3 without a material, written by
# make_material_push.py). Between them it plays the student: changes Rock Tiling (m) on the instance.
# Writes material-check.json: {ok, checks: {name: bool}, ...}.
import os, sys, json
import unreal
folder = os.environ["TIR_BRIDGE"]
sys.path.insert(0, folder)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tir_bridge
import tir_import

L = lambda s: unreal.log("TIRMAT " + str(s))
mel, eal = unreal.MaterialEditingLibrary, unreal.EditorAssetLibrary
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
L("load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
tir_import.SAVE_ASSETS = True
latest = json.load(open(os.path.join(folder, "latest.json")))
side = os.path.basename(latest["sidecar"])
checks, out = {}, {}


def push(k):
    latest.update({"seq": 100 + k, "dir": "mat-%d" % k, "sidecar": "mat-%d/%s" % (k, side), "fit": True})
    with open(os.path.join(folder, "latest.json"), "w") as fh:
        json.dump(latest, fh)
    ack = tir_bridge.process_once(folder, force=True)
    L("ack %d: %s" % (k, json.dumps(ack)))
    return ack, list(tir_import.LOG)


def assets(path, prefix):
    return sorted(p.rsplit("/", 1)[-1].split(".")[0] for p in eal.list_assets(path, False, False)
                  if p.rsplit("/", 1)[-1].startswith(prefix))


def scalar(mi, n):
    return round(mel.get_material_instance_scalar_parameter_value(mi, n), 4)


land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
mi_path = "%s/%s" % (tir_import.MAT_DIR, tir_import.instance_name(land))
try:
    ack1, log1 = push(1)
    checks["push 1 ok"] = bool(ack1 and ack1.get("ok"))
    bases = assets(tir_import.MAT_DIR, "M_TirLandscape_")
    tex1 = assets(tir_import.TEX_DIR, "T_tex_")
    out["bases"], out["textures"] = bases, tex1
    # The project may already hold a base and textures from an earlier push that carried Tir's starter material.
    spec1 = tir_import.parse_material(json.load(open(os.path.join(folder, "mat-1", side)))["ue"]["material"],
                                      os.path.join(folder, "mat-1"))
    base_name = "M_TirLandscape_" + tir_import.material_sig(spec1)
    checks["the push's base material"] = base_name in bases
    # Six files; Rock's colour file is also its roughness, so it is two assets (one per role).
    want_tex = set(l[r][1] for l in spec1["layers"] for r in tir_import.ROLES if l[r] is not None)
    out["push1_textures"] = sorted(want_tex)
    checks["seven textures imported"] = len(want_tex) == 7 and want_tex <= set(tex1) and         sum(1 for line in log1 if "imported texture" in line) == 7
    checks["instance exists"] = eal.does_asset_exist(mi_path)
    mi = eal.load_asset(mi_path)
    base = eal.load_asset("%s/%s" % (tir_import.MAT_DIR, base_name)) if base_name in bases else None
    checks["instance parent is the base"] = base is not None and mi.get_editor_property("parent") == base
    mat = land.get_editor_property("landscape_material")
    out["landscape_material"] = mat.get_path_name() if mat else None
    checks["landscape material is the instance"] = mat == mi
    out["texture_params"] = sorted(str(n) for n in mel.get_texture_parameter_names(mi))
    out["scalar_params"] = sorted(str(n) for n in mel.get_scalar_parameter_names(mi))
    out["vector_params"] = sorted(str(n) for n in mel.get_vector_parameter_names(mi))
    checks["texture params"] = out["texture_params"] == sorted(
        ["Grass Albedo", "Grass Normal", "Grass Roughness Map", "Rock Albedo", "Rock Normal", "Rock Roughness Map",
         "Rock Height Map"])
    r_alb = mel.get_material_instance_texture_parameter_value(mi, "Rock Albedo")
    r_rgh = mel.get_material_instance_texture_parameter_value(mi, "Rock Roughness Map")
    checks["one file as colour and roughness: two assets, each set for its role"] = \
        r_alb is not None and r_rgh is not None and r_alb != r_rgh and r_alb.get_editor_property("srgb") and \
        not r_rgh.get_editor_property("srgb")
    checks["scalar params"] = set(["Grass Tiling (m)", "Rock Tiling (m)", "Soil Tiling (m)", "Grass Roughness",
                                   "Rock Roughness", "Soil Roughness", "Rock Sharpness", "Rock Height Centre"]) <=         set(out["scalar_params"])
    checks["vector params"] = set(["Grass Tint", "Rock Tint", "Soil Tint", "Soil Colour", "Grass Roughness Channel",
                                   "Rock Roughness Channel", tir_import.QUAD_PARAM]) <= set(out["vector_params"])
    ch = {n: mel.get_material_instance_vector_parameter_value(mi, "%s Roughness Channel" % n) for n in ("Grass", "Rock")}
    out["roughness_channels"] = {n: [round(c.r, 3), round(c.g, 3)] for n, c in ch.items()}
    checks["roughness channels (Grass an ORM map)"] = out["roughness_channels"] == {"Grass": [0.0, 1.0], "Rock": [1.0, 0.0]}
    r_h = mel.get_material_instance_texture_parameter_value(mi, "Rock Height Map")
    checks["height map is linear"] = r_h is not None and not r_h.get_editor_property("srgb")
    out["rock_height_centre"] = scalar(mi, "Rock Height Centre")
    checks["height centre in (0, 1)"] = 0.0 < out["rock_height_centre"] < 1.0
    g_alb = mel.get_material_instance_texture_parameter_value(mi, "Grass Albedo")
    checks["Grass Albedo texture set"] = g_alb is not None and g_alb.get_path_name().startswith(tir_import.TEX_DIR)
    g_nrm = mel.get_material_instance_texture_parameter_value(mi, "Grass Normal")
    checks["normal map settings"] = g_nrm is not None and not g_nrm.get_editor_property("srgb") and \
        g_nrm.get_editor_property("compression_settings") == unreal.TextureCompressionSettings.TC_NORMALMAP and \
        g_nrm.get_editor_property("flip_green_channel")
    g_rgh = mel.get_material_instance_texture_parameter_value(mi, "Grass Roughness Map")
    checks["roughness map settings"] = g_rgh is not None and not g_rgh.get_editor_property("srgb") and \
        g_rgh.get_editor_property("compression_settings") == unreal.TextureCompressionSettings.TC_MASKS
    checks["albedo is sRGB"] = g_alb is not None and g_alb.get_editor_property("srgb")
    out["push1_tiling"] = {n: scalar(mi, "%s Tiling (m)" % n) for n in ("Grass", "Rock", "Soil")}
    checks["push 1 tiling"] = out["push1_tiling"] == {"Grass": 4.0, "Rock": 6.0, "Soil": 3.0}
    out["rock_sharpness"] = scalar(mi, "Rock Sharpness")
    checks["sharpness"] = abs(out["rock_sharpness"] - 0.6) < 1e-3
    out["tags"] = {t: eal.get_metadata_tag(mi, "TirSent.%s" % t) for t in ("Grass Tiling (m)", "Rock Tint")}
    checks["last-sent tags"] = out["tags"]["Grass Tiling (m)"] == "4.0" and bool(out["tags"]["Rock Tint"])
    # The student changes a value in Unreal between pushes.
    mel.set_material_instance_scalar_parameter_value(mi, "Rock Tiling (m)", 12.0)
    mel.update_material_instance(mi)
    ack2, log2 = push(2)
    checks["push 2 ok"] = bool(ack2 and ack2.get("ok"))
    checks["textures not re-imported"] = assets(tir_import.TEX_DIR, "T_tex_") == tex1 and not any(
        "imported texture" in line for line in log2)
    checks["base reused"] = assets(tir_import.MAT_DIR, "M_TirLandscape_") == bases and not any(
        "created base material" in line for line in log2)
    out["push2_tiling"] = {n: scalar(mi, "%s Tiling (m)" % n) for n in ("Grass", "Rock", "Soil")}
    checks["changed tiling updates the instance"] = out["push2_tiling"]["Grass"] == 8.0
    checks["student value kept"] = out["push2_tiling"]["Rock"] == 12.0
    out["push2_warnings"] = ack2.get("warnings", []) if ack2 else []
    checks["kept value warned"] = any("kept your Rock Tiling (m) = 12" in w for w in out["push2_warnings"])
    checks["no warning for untouched values"] = not any("Grass" in w and "kept your" in w
                                                        for w in out["push2_warnings"])
    mat = land.get_editor_property("landscape_material")
    checks["landscape material still the instance"] = mat == mi
    out["tags_after"] = eal.get_metadata_tag(mi, "TirSent.Rock Tiling (m)")
    checks["tag holds what Tir sent"] = out["tags_after"] == "9.0"
    stats = mel.get_statistics(base)
    out["base_stats"] = str(stats)
    checks["base material compiles"] = stats.get_editor_property("num_pixel_shader_instructions") > 0
    # The student stops using a material in Tir: the next push switches back to the simple material.
    ack3, log3 = push(3)
    checks["push 3 ok"] = bool(ack3 and ack3.get("ok"))
    mat = land.get_editor_property("landscape_material")
    out["push3_material"] = mat.get_path_name() if mat else None
    checks["no material block: back to M_TirLayers"] = bool(mat) and \
        mat.get_path_name().split(".")[0] == tir_import.MATERIAL_PATH
    out["push3_warnings"] = ack3.get("warnings", []) if ack3 else []
    checks["the ack says it switched back"] = any("switched back" in w for w in out["push3_warnings"])
    checks["no weightmap still building"] = not any("still building" in w for a in (ack1, ack2, ack3) if a
                                                   for w in a.get("warnings", []))
    # The heaviest base Tir can ask for: 8 layers, every one triplanar with colour, normal, roughness and height
    # (each 6 + 6 + 3 samples, and 3 more on a height-blend layer, through the shared wrap sampler). It must
    # compile: a material that does not has no shader, so 0 pixel-shader instructions (num_samplers is not filled
    # in on Metal; it reads 0 for any material).
    push_dir = os.path.join(folder, "mat-1")
    gold = json.load(open(os.path.join(push_dir, side)))["ue"]["material"]["layers"]
    # With a height map too (Rock), so the height-blend layers sample it as well.
    full = [l for l in gold if l.get("albedo") and l.get("normal") and l.get("roughness") and l.get("height")][0]
    raw = {"version": 1, "layers": [dict(full, name="Heavy%d" % i, triplanar=True, blend="height" if i % 2 else
                                         "weight") for i in range(tir_import.MAX_MATERIAL_LAYERS)]}
    heavy = tir_import.parse_material(raw, push_dir)
    htex = {(l["name"], r): tir_import.import_material_texture(l[r][0], l[r][1], r, heavy["normal_convention"])
            for l in heavy["layers"] for r in tir_import.ROLES if l[r] is not None}
    hpath = "%s/M_TirLandscape_%s" % (tir_import.MAT_DIR, tir_import.material_sig(heavy))
    hbase = tir_import.ensure_base_material(hpath, heavy, htex)
    tir_import.finish_compiling()
    hs = mel.get_statistics(hbase)
    out["heavy_base"] = {k: hs.get_editor_property(k) for k in (
        "num_pixel_shader_instructions", "num_pixel_texture_samples", "num_samplers", "num_vertex_shader_instructions")}
    L("8-layer triplanar base: %s" % out["heavy_base"])
    checks["8 triplanar layers compile"] = out["heavy_base"]["num_pixel_shader_instructions"] > 0 and \
        out["heavy_base"]["num_pixel_texture_samples"] > 0
except Exception:
    import traceback
    out["error"] = traceback.format_exc()
    L("failed: %s" % out["error"])
result = {"ok": bool(checks) and all(checks.values()) and "error" not in out, "checks": checks}
result.update(out)
with open(os.path.join(folder, "material-check.json"), "w") as fh:
    json.dump(result, fh, indent=1)
L("material check: %s" % json.dumps(result))
L("done")
