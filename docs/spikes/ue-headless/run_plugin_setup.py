# Headless check of the Tir Bridge plugin's set-up steps (scripts/ue-plugin-test.ps1 stage "setup"), on the plugin's
# probe copy with -TirBridgeNoWatch and -unattended. Probe content under /Game/Fab stands in for Fab surfaces, Fab
# rocks and plant packs: engine meshes duplicated under keyword folders, a skinned engine mesh as /Game/Fab/Megaplants/
# Cypress_A, material instances under /Game/Fab/Megascans/Surfaces/<Name>_<code>/MI_<code>, and a decoy whose words
# hide "ash" and "ice" inside other words. Checks:
#  1. The first push with no set-up searches the folders: slots guessed into the right material layers and kinds,
#     with bGuess and each kind's ground defaults; the decoy goes nowhere. The window does not open in this run (a
#     script drives the push, the editor is unattended): the layers are logged instead.
#  2. Search folders never touches a slot that is set and not a guess.
#  3. Settings: a probe DefaultEngine.ini (a "!D3D12TargetedShaderFormats=ClearArray" line, duplicate keys, an
#     unrelated section) checks false; Fix writes the keys into the probe copy's Config/DefaultEngine.ini, every
#     original line survives byte for byte (only the last plain line of a key changes; the +/- lines come after the
#     section's own), the check then reads true and a second Fix changes nothing. DefaultGraphicsRHI_Default counts as
#     DirectX 12.
#  4. Apply to level puts a newly checked material slot on the landscape's material without a push.
#  5. Use a separate set-up for this landscape: a copy under /Game/Tir/Setups and the landscape's TirSetup= tag.
#  6. Decided slots: Use these (its Python twin use_setup_choices) decides every listed layer, "none" included (Tir's
#     textures, a foliage layer left out), skips a layer decided meanwhile and says so; the next push asks about
#     nothing and leaves the decided-out layer out without a warning. A slot edited through the property system (as
#     the Tir tab's details view does) is marked decided, and the folder search leaves a decided empty slot alone.
#  7. Apply to level with the push folder gone (pruned): the material is rebuilt from the textures imported earlier.
# Writes setup-check.json into TIR_BRIDGE.
import json
import os
import sys

import unreal

folder = os.environ["TIR_BRIDGE"]
sys.path.insert(0, folder)
lib = unreal.TirBridgeLibrary
eal = unreal.EditorAssetLibrary
mel = unreal.MaterialEditingLibrary
at = unreal.AssetToolsHelpers.get_asset_tools()
out = {"ok": False, "checks": {}, "untested": []}
checks = out["checks"]
SKINNED_CANDIDATES = ["/Engine/EngineMeshes/SkeletalCube", "/AnimatorKit/Meshes/SKM_PhysCube"]
GRID = "/Engine/EngineMaterials/DefaultWhiteGrid"


def log(msg):
    unreal.log("TIRSETUP " + str(msg))


def dup(src, dst):
    return eal.load_asset(dst) if eal.does_asset_exist(dst) else eal.duplicate_asset(src, dst)


def path_of(obj):
    return obj.get_path_name() if obj else None


def make_parent():
    """A parent material with texture parameters "Diffuse" (DefaultDiffuse) and "Tex_N" (a normal map)."""
    mat = at.create_asset("M_ProbeParent", "/Game/TirProbeParent", unreal.Material, unreal.MaterialFactoryNew())
    params = (("Diffuse", "/Engine/EngineMaterials/DefaultDiffuse", unreal.MaterialProperty.MP_BASE_COLOR,
               unreal.MaterialSamplerType.SAMPLERTYPE_COLOR),
              ("Tex_N", "/Engine/EngineMaterials/DefaultNormal", unreal.MaterialProperty.MP_NORMAL,
               unreal.MaterialSamplerType.SAMPLERTYPE_NORMAL))
    for i, (name, tex, prop, sampler) in enumerate(params):
        e = mel.create_material_expression(mat, unreal.MaterialExpressionTextureSampleParameter2D, -400, i * 250)
        e.set_editor_property("parameter_name", name)
        e.set_editor_property("texture", eal.load_asset(tex))
        e.set_editor_property("sampler_type", sampler)
        mel.connect_material_property(e, "RGB", prop)
    mel.recompile_material(mat)
    return mat


def make_mi(path, parent, diffuse=None):
    folder_p, name = path.rsplit("/", 1)
    mi = at.create_asset(name, folder_p, unreal.MaterialInstanceConstant, unreal.MaterialInstanceConstantFactoryNew())
    mel.set_material_instance_parent(mi, parent)
    if diffuse:
        mel.set_material_instance_texture_parameter_value(mi, "Diffuse", eal.load_asset(diffuse))
    mel.update_material_instance(mi)
    return mi


def setup():
    return lib.get_setup(False)


def material_slot(name):
    m = setup().get_editor_property("materials")
    s = m[name] if name in m else None
    return (path_of(s.get_editor_property("material")), s.get_editor_property("guess")) if s else (None, None)


def kind_slot(kind):
    k = setup().get_editor_property("kinds")
    return k[kind] if kind in k else None


def kind_meshes(kind):
    s = kind_slot(kind)
    return [path_of(m.get_editor_property("mesh")) for m in s.get_editor_property("meshes")] if s else None


def import_log():
    try:
        with open(os.path.join(folder, "tir_import.log"), encoding="utf-8") as fh:
            return fh.read()
    except OSError:
        return ""


def ask_line(text):
    lines = [l for l in text.splitlines() if "layers without a confirmed choice" in l]
    return lines[-1] if lines else ""


def is_subsequence(small, big):
    it = iter(big)
    return all(any(x == y for y in it) for x in small)


def ini_sections(text):
    """{section: [lines]} of an ini file's text, in order."""
    secs, cur = {}, None
    for line in text.splitlines():
        t = line.strip()
        if t.startswith("[") and t.endswith("]"):
            cur = t[1:-1]
            secs.setdefault(cur, [])
        elif cur is not None and t:
            secs[cur].append(t)
    return secs


try:
    les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
    log("load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
    import tir_import
    land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]

    # Probe content in the default search folder /Game/Fab.
    parent = make_parent()
    grass = make_mi("/Game/Fab/Megascans/Surfaces/Wild_Grass_x/MI_x", parent, GRID)
    rock = make_mi("/Game/Fab/Megascans/Surfaces/Rough_Rock_y/MI_y", parent)
    snow = make_mi("/Game/Fab/Megascans/Surfaces/Fresh_Snow_z/MI_z", parent)
    other = make_mi("/Game/TirProbeParent/MI_Other", parent)
    boulder = dup("/Engine/BasicShapes/Cube", "/Game/Fab/Megascans/3D/Mossy_Forest_Boulder_x/SM_x")
    oak = dup("/Engine/BasicShapes/Cone", "/Game/Fab/Megascans/3D/Old_Oak_q/SM_q")
    decoy = dup("/Engine/BasicShapes/Cylinder", "/Game/Fab/Megascans/3D/Splash_Device_k/SM_k")
    cypress = None
    for src in SKINNED_CANDIDATES:
        if eal.does_asset_exist(src) and isinstance(eal.load_asset(src), unreal.SkeletalMesh):
            cypress = dup(src, "/Game/Fab/Megaplants/Cypress_A")
            break
    if cypress is None:
        out["untested"].append("skinned search guess: no engine SkeletalMesh loads (%s)" % ", ".join(SKINNED_CANDIDATES))
    out["probe_assets"] = [path_of(a) for a in (grass, rock, snow, boulder, oak, decoy, cypress)]
    checks["no set-up before the first push"] = setup() is None

    # 1. The first push: the folder search guesses, the window does not open (logged instead).
    ack = json.loads(lib.process_push(folder, True) or "null") or {}
    out["ack1"] = ack
    text = import_log()
    checks["first push ok"] = ack.get("ok") is True
    checks["first push with an empty set-up searches the folders"] = "has no choices yet: searching /Game/Fab" in text
    got = {n: material_slot(n) for n in ("Grass", "Rock", "Snow")}
    out["guessed_materials"] = got
    checks["surfaces guessed into Grass, Rock and Snow (bGuess)"] = got == {
        "Grass": (path_of(grass), True), "Rock": (path_of(rock), True), "Snow": (path_of(snow), True)}
    meshes = {k: kind_meshes(k) for k in ("rocks", "broadleaf", "conifer", "shrubs", "grass")}
    out["guessed_kinds"] = meshes
    checks["meshes guessed into rocks and broadleaf (bGuess)"] = (
        meshes["rocks"] == [path_of(boulder)] and meshes["broadleaf"] == [path_of(oak)]
        and kind_slot("rocks").get_editor_property("guess") and kind_slot("broadleaf").get_editor_property("guess"))
    if cypress:
        checks["the skinned Cypress_A guessed as a conifer"] = meshes["conifer"] == [path_of(cypress)] and kind_slot(
            "conifer").get_editor_property("guess")
    checks["the decoy (Splash_Device) goes nowhere"] = all(path_of(decoy) not in (v or []) for v in meshes.values())
    r = kind_slot("rocks")
    size = r.get_editor_property("size_m")
    checks["a new rocks slot starts from the rocks defaults"] = (
        (size.x, size.y) == (1.5, 4.0) and abs(r.get_editor_property("sink_fraction") - 0.3) < 1e-6
        and abs(r.get_editor_property("tilt_deg") - 12.0) < 1e-6)
    checks["a new broadleaf slot starts from the tree defaults"] = abs(kind_slot("broadleaf").get_editor_property("sink_m") - 0.25) < 1e-6
    ask = [l for l in text.splitlines() if "layers without a confirmed choice" in l]
    out["ask_line"] = ask
    checks["window not opened in this run; the layers are logged"] = (
        len(ask) == 1 and "the set-up window was not opened" in ask[0] and "Grass (material, guess)" in ask[0]
        and "Rock (material, guess)" in ask[0] and "opened the set-up window" not in ask[0])
    checks["guesses are not used: the push leaves guessed foliage layers out"] = all(
        n in ask[0] for n in ack.get("foliage_empty", [])) if ask else False

    # 2. A slot set and not a guess is never touched by a search.
    lib.set_material_slot("Snow", other, False)
    s = setup()
    kinds = s.get_editor_property("kinds")
    sphere = eal.load_asset("/Engine/BasicShapes/Sphere")
    kinds["rocks"] = unreal.TirFoliageSlot(meshes=[unreal.TirFoliageMesh(mesh=sphere, weight=2)], guess=False,
                                           size_m=unreal.Vector2D(1.5, 4.0), sink_m=0.0, sink_fraction=0.3, tilt_deg=12.0)
    s.set_editor_property("kinds", kinds)
    eal.save_loaded_asset(s, False)
    granite = dup("/Engine/BasicShapes/Sphere", "/Game/Fab/Megascans/3D/Granite_Rock_r/SM_r")
    search = json.loads(lib.search_setup_folders())
    out["search2"] = search
    checks["search keeps a checked material slot"] = material_slot("Snow") == (path_of(other), False) and "Snow" not in search["changed"]
    checks["search keeps a checked kind slot"] = (kind_meshes("rocks") == [path_of(sphere)] and not kind_slot("rocks").get_editor_property("guess")
                                                  and "kind rocks" not in search["changed"] and path_of(granite) is not None)
    checks["search keeps guessing the other slots"] = material_slot("Grass") == (path_of(grass), True)

    # 3. Project settings: false, Fix, file content, true, a second Fix changes nothing. The probe copy's ini gets lines
    # Fix must keep (scripts/ue-plugin-test.ps1 restores the file afterwards).
    ini = os.path.join(unreal.Paths.convert_relative_path_to_full(unreal.Paths.project_config_dir()), "DefaultEngine.ini")
    with open(ini, "rb") as fh:
        probe = fh.read().replace(b"\r\n", b"\n").rstrip(b"\n") + (
            b"\n\n[/Script/Engine.RendererSettings]\nr.Nanite.Foliage=False\nr.ProbeKeep=1\nr.Nanite.Foliage=False\n"
            b"\n[/Script/TirProbe.Unrelated]\nFoo=Bar\n+Items=One\n"
            b"\n[/Script/WindowsTargetPlatform.WindowsTargetSettings]\nDefaultGraphicsRHI=DefaultGraphicsRHI_DX11\n"
            b"DefaultGraphicsRHI=DefaultGraphicsRHI_Vulkan\n!D3D12TargetedShaderFormats=ClearArray\n"
            b"+D3D12TargetedShaderFormats=PCD3D_SM5\n-D3D12TargetedShaderFormats=PCD3D_SM6\n")
    with open(ini, "wb") as fh:
        fh.write(probe)
    before_lines = probe.split(b"\n")[:-1]
    c1 = json.loads(lib.check_project_settings())
    out["settings_before"] = c1
    checks["settings check false before Fix"] = c1["ok"] is False and not c1["nanite_foliage"] and not c1["sm6"] and not c1["dx12"]
    if cypress:
        checks["settings needed: a skinned asset is in the set-up"] = c1["needed"] is True
    fix = json.loads(lib.fix_project_settings())
    out["fix"] = fix
    with open(ini, "rb") as fh:
        after_bytes = fh.read()
    after_text = after_bytes.decode("utf-8")
    secs = ini_sections(after_text)
    out["ini_after"] = after_text
    win = secs.get("/Script/WindowsTargetPlatform.WindowsTargetSettings", [])
    checks["Fix writes the keys into DefaultEngine.ini"] = (
        fix["ok"] and fix["restart"]
        and secs.get("/Script/Engine.RendererSettings", [])[-1:] == ["r.Nanite.Foliage=True"]
        and win[-5:] == ["!D3D12TargetedShaderFormats=ClearArray", "+D3D12TargetedShaderFormats=PCD3D_SM5",
                         "-D3D12TargetedShaderFormats=PCD3D_SM6", "-D3D12TargetedShaderFormats=PCD3D_SM5",
                         "+D3D12TargetedShaderFormats=PCD3D_SM6"]
        and "DefaultGraphicsRHI=DefaultGraphicsRHI_DX12" in win)
    # Byte for byte: the original lines, with only the last plain line of each key Fix sets changed, in order.
    after_lines = after_bytes.split(b"\n")[:-1]
    want = list(before_lines)
    for key, new in ((b"r.Nanite.Foliage=", b"r.Nanite.Foliage=True"), (b"DefaultGraphicsRHI=", b"DefaultGraphicsRHI=DefaultGraphicsRHI_DX12")):
        last = max(i for i, l in enumerate(want) if l.startswith(key))
        want[last] = new
    extra = list(after_lines)
    for l in want:
        if l in extra:
            extra.remove(l)
    out["ini_extra_lines"] = [l.decode() for l in extra]
    checks["Fix keeps every original line byte for byte, removes none"] = (
        is_subsequence(want, after_lines) and len(after_lines) == len(want) + 2
        and sorted(extra) == [b"+D3D12TargetedShaderFormats=PCD3D_SM6", b"-D3D12TargetedShaderFormats=PCD3D_SM5"]
        and b"DefaultGraphicsRHI=DefaultGraphicsRHI_DX11" in after_lines and after_lines.count(b"r.Nanite.Foliage=False") == 1)
    c2 = json.loads(lib.check_project_settings())
    out["settings_after"] = c2
    checks["settings check true after Fix"] = c2["ok"] is True and c2["nanite_foliage"] and c2["dx12"] and c2["sm6"]
    fix2 = json.loads(lib.fix_project_settings())
    with open(ini, "rb") as fh:
        checks["a second Fix adds nothing"] = fix2["ok"] and fix2["changed"] == [] and fh.read() == after_bytes
    # DefaultGraphicsRHI_Default is DirectX 12 on Windows 10 and later: no DX12 line is written for it.
    with open(ini, "wb") as fh:
        fh.write(probe.replace(b"DefaultGraphicsRHI=DefaultGraphicsRHI_Vulkan", b"DefaultGraphicsRHI=DefaultGraphicsRHI_Default"))
    c3 = json.loads(lib.check_project_settings())
    fix3 = json.loads(lib.fix_project_settings())
    out["settings_default_rhi"] = [c3, fix3]
    checks["DefaultGraphicsRHI_Default counts as DirectX 12"] = (
        c3["dx12"] and c3["dx12_by_default"] and fix3["ok"] and not any("DefaultGraphicsRHI" in l for l in fix3["changed"]))

    # 4. Apply to level: a newly checked Grass slot reaches the landscape's material without a push.
    mi = land.get_editor_property("landscape_material")
    out["landscape_material"] = path_of(mi)
    before = path_of(mel.get_material_instance_texture_parameter_value(mi, "Grass Albedo")) if mi else None
    ack_time = os.path.getmtime(os.path.join(folder, "ack.json"))
    lib.set_material_slot("Grass", grass, False)
    applied = json.loads(lib.apply_to_level())
    out["apply"] = applied
    mi2 = land.get_editor_property("landscape_material")
    after = path_of(mel.get_material_instance_texture_parameter_value(mi2, "Grass Albedo")) if mi2 else None
    out["grass_albedo"] = [before, after]
    checks["Apply to level re-applies a changed slot without a push"] = (
        applied["ok"] and bool(applied["landscapes"]) and before != after and after == path_of(eal.load_asset(GRID))
        and os.path.getmtime(os.path.join(folder, "ack.json")) == ack_time)

    # 5. A separate set-up for this landscape.
    own = lib.use_separate_setup(land)
    out["separate_setup"] = own
    tags = [str(t) for t in land.get_editor_property("tags")]
    got_slot, guess = lib.resolve_material_slot(land, "Grass")
    checks["separate set-up: a copy under /Game/Tir/Setups, tagged on the landscape"] = (
        own.startswith("/Game/Tir/Setups/TirSetup_") and eal.does_asset_exist(own) and ("TirSetup=" + own) in tags
        and path_of(got_slot) == path_of(grass) and not guess and lib.use_separate_setup(land) == own)

    # 6. Decided slots. The push asks about the guessed Rock and the woods layers (guesses), not the decided Grass/Snow.
    own_setup = eal.load_asset(own)
    ack6 = json.loads(lib.process_push(folder, True) or "null") or {}
    a6 = ask_line(import_log())
    out["ask6"] = a6
    checks["a push asks about undecided or guessed layers only"] = (
        ack6.get("ok") is True and "Rock (material, guess)" in a6 and "Conifers (" in a6 and "Broadleaves (" in a6
        and "Grass (" not in a6 and "Snow (" not in a6)
    # Use these: Rock with an empty picker, Conifers left out, Broadleaves with the oak, and Snow (decided meanwhile:
    # in the window's list but set in the tab since) with another material.
    choices = [
        {"layer": "Rock", "material": True, "choices": []},
        {"layer": "Snow", "material": True, "choices": [path_of(grass)]},
        {"layer": "Conifers", "material": False, "kind": "conifer", "choices": [path_of(cypress or boulder)], "leave_empty": True},
        {"layer": "Broadleaves", "material": False, "kind": "broadleaf", "choices": [path_of(oak)]},
    ]
    used = json.loads(lib.use_setup_choices(land, json.dumps(choices)) or "null") or {}
    out["use_these"] = used
    mats = own_setup.get_editor_property("materials")
    own_layers = own_setup.get_editor_property("layers")
    own_kinds = own_setup.get_editor_property("kinds")
    rock_s = mats["Rock"]
    con = own_layers["Conifers"] if "Conifers" in own_layers else None
    bl = own_kinds["broadleaf"]
    checks["Use these decides every listed layer, none included"] = (
        used.get("ok") is True and rock_s.get_editor_property("decided") and not rock_s.get_editor_property("guess")
        and rock_s.get_editor_property("material") is None
        and con is not None and con.get_editor_property("decided") and not con.get_editor_property("meshes")
        and abs(con.get_editor_property("sink_m") - 0.25) < 1e-6
        and bl.get_editor_property("decided") and not bl.get_editor_property("guess")
        and [path_of(m.get_editor_property("mesh")) for m in bl.get_editor_property("meshes")] == [path_of(oak)])
    checks["Use these skips a slot decided meanwhile and reports it"] = (
        used.get("skipped") == ["Snow"] and path_of(mats["Snow"].get_editor_property("material")) == path_of(other)
        and any("decided meanwhile" in l and "Snow" in l for l in used.get("log", [])))
    ack7 = json.loads(lib.process_push(folder, True) or "null") or {}
    out["ack7"] = ack7
    t7 = import_log()
    checks["the next push asks about nothing; the decided-out layer is left out quietly"] = (
        ack7.get("ok") is True and ask_line(t7) == "" and ack7.get("foliage") == ["Broadleaves"]
        and ack7.get("foliage_empty") == ["Conifers"] and not any("Conifers" in w for w in ack7.get("warnings", []))
        and "left out (chosen in the set-up)" in t7)
    # The Tir tab's details view edits through the property system: the edited slot is marked decided, and a search
    # leaves a decided empty slot alone.
    ps = setup()
    # A new dict, not the map get_editor_property gives (that one can be the asset's own, already changed before the
    # pre-change notice, unlike a details-view edit).
    live = ps.get_editor_property("materials")
    pm = {k: live[k] for k in live}
    pm["Rock"] = unreal.TirMaterialSlot(material=None, guess=False)
    ps.set_editor_property("materials", pm, unreal.PropertyAccessChangeNotifyMode.ALWAYS)
    edited = setup().get_editor_property("materials")["Rock"]
    out["edited_rock"] = [path_of(edited.get_editor_property("material")), edited.get_editor_property("guess"),
                          edited.get_editor_property("decided")]
    search7 = json.loads(lib.search_setup_folders())
    out["search7"] = search7
    checks["a slot edited in the details view is marked decided; the search keeps it empty"] = (
        edited.get_editor_property("decided") and "Rock" not in search7["changed"] and material_slot("Rock") == (None, False))

    # 7. Apply to level after the push folder is pruned: Tir's textures come from their imported assets.
    latest = json.load(open(os.path.join(folder, "latest.json"), encoding="utf-8"))
    push_dir = os.path.dirname(os.path.join(folder, latest["sidecar"]))
    os.replace(push_dir, push_dir + ".away")
    try:
        applied2 = json.loads(lib.apply_to_level())
    finally:
        os.replace(push_dir + ".away", push_dir)
    out["apply_pruned"] = applied2
    mi3 = land.get_editor_property("landscape_material")
    rock_tex = path_of(mel.get_material_instance_texture_parameter_value(mi3, "Rock Albedo")) if mi3 else None
    out["rock_albedo_pruned"] = rock_tex
    checks["Apply to level works with the push folder gone (imported textures)"] = (
        applied2["ok"] and bool(applied2["landscapes"]) and not applied2["warnings"]
        and (rock_tex or "").startswith("/Game/Tir/Materials/Textures/T_"))

    out["ok"] = bool(checks) and all(checks.values())
except Exception:
    import traceback
    out["error"] = traceback.format_exc()
    log("failed: %s" % out["error"])
with open(os.path.join(folder, "setup-check.json"), "w") as fh:
    json.dump(out, fh, indent=1)
for k, v in checks.items():
    log("check %s %s" % ("ok  " if v else "FAIL", k))
log("check ok=%s" % out["ok"])
log("done")
