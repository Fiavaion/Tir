# After tir_import.py: read the landscape heights back and compare with the PNG; probe texture patches.
import unreal, os, sys, json, runpy, struct, zlib
here = os.path.dirname(os.path.abspath(__file__))
L = lambda s: unreal.log("TIRVER " + str(s))
les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest")
sub = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
land = [a for a in sub.get_all_level_actors() if isinstance(a, unreal.Landscape)][0]
world = unreal.EditorLevelLibrary.get_editor_world()
sidecar = os.path.join(here, "out", "alpine-range.json")
side = json.load(open(sidecar))
# 1. Before: export current heightmap to a RT and sample.
def sample(tag):
    try: land.force_layers_full_update()
    except Exception as e: L(f"force_layers_full_update failed: {e}")
    rt = unreal.RenderingLibrary.create_render_target2d(world, 512, 512, unreal.TextureRenderTargetFormat.RTF_RGBA16F)
    ok = land.landscape_export_heightmap_to_render_target(rt, True)
    try:
        unreal.RenderingLibrary.export_render_target(world, rt, here, f"export_{tag}.exr")
    except Exception as e: L(f"export_render_target failed: {e}")
    vals = []
    for (u, v) in [(x/4, y/4) for y in range(5) for x in range(5)]:
        c = unreal.RenderingLibrary.read_render_target_raw_uv(world, rt, u, v)
        vals.append((round(c.r,4), round(c.g,4)))
    L(f"{tag}: export_ok={ok} samples(rg)={vals}")
    return vals
before = sample("before")
# 2. Run the importer.
sys.argv = ["tir_import.py", sidecar]; os.environ["TIR_SIDECAR"] = sidecar
try: runpy.run_path(os.path.join(here, "out", "tir_import.py"), run_name="__main__")
except SystemExit: pass
after = sample("after")
L(f"changed={before != after}")
# 3. Decode a few PNG16 pixels for comparison (pure python, no deps).
def png16(path):
    d = open(path, "rb").read(); pos = 8; idat = b""; w = h = 0
    while pos < len(d):
        ln = struct.unpack(">I", d[pos:pos+4])[0]; typ = d[pos+4:pos+8]; body = d[pos+8:pos+8+ln]
        if typ == b"IHDR": w, h = struct.unpack(">II", body[:8])
        if typ == b"IDAT": idat += body
        pos += 12 + ln
    raw = zlib.decompress(idat); stride = w * 2 + 1; rows = []
    prev = bytearray(w * 2)
    for y in range(h):
        f = raw[y*stride]; line = bytearray(raw[y*stride+1:(y+1)*stride])
        if f == 1:
            for i in range(2, len(line)): line[i] = (line[i] + line[i-2]) & 255
        elif f == 2:
            for i in range(len(line)): line[i] = (line[i] + prev[i]) & 255
        elif f == 3:
            for i in range(len(line)): line[i] = (line[i] + ((line[i-2] if i >= 2 else 0) + prev[i]) // 2) & 255
        elif f == 4:
            for i in range(len(line)):
                a = line[i-2] if i >= 2 else 0; b = prev[i]; c = prev[i-2] if i >= 2 else 0
                p = a + b - c; pa, pb, pc = abs(p-a), abs(p-b), abs(p-c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 255
        prev = line; rows.append(line)
    return w, h, rows
w, h, rows = png16(os.path.join(here, "out", "alpine-range.png"))
pix = lambda u, v: struct.unpack(">H", rows[int(v*(h-1))][int(u*(w-1))*2:int(u*(w-1))*2+2])[0]
L(f"png16 {w}x{h} samples={[pix(u,v) for (u,v) in [(0.1,0.1),(0.5,0.5),(0.9,0.9),(0.25,0.75),(0.75,0.25)]]}")
# 4. Texture patch classes available?
L("patch classes: " + str([n for n in dir(unreal) if "Patch" in n and "Landscape" in n]))
try:
    actor = sub.spawn_actor_from_class(unreal.Actor, unreal.Vector(0, 0, 0))
    sds = unreal.get_engine_subsystem(unreal.SubobjectDataSubsystem)
    handles = sds.k2_gather_subobject_data_for_instance(actor)
    params = unreal.AddNewSubobjectParams(parent_handle=handles[0], new_class=unreal.LandscapeTexturePatch, blueprint_context=None)
    handle, fail = sds.add_new_subobject(params)
    L(f"add_new_subobject fail='{fail}'")
    data = sds.k2_find_subobject_data_from_handle(handle)
    comp = unreal.SubobjectDataBlueprintFunctionLibrary.get_object(data)
    L(f"spawned patch component: {comp}")
    comp.set_landscape(land)
    L(f"patch landscape set; edit layer guid={comp.get_edit_layer_guid()} landscape={comp.get_landscape()}")
    tex = unreal.RenderingLibrary.import_file_as_texture2d(world, os.path.join(here, "out", "alpine-range.png"))
    L(f"texture {tex} {tex.blueprint_get_size_x()}x{tex.blueprint_get_size_y()}")
    try:
        tex.set_editor_property("srgb", False)
        tex.set_editor_property("compression_settings", unreal.TextureCompressionSettings.TC_GRAYSCALE)
    except Exception as e: L(f"texture settings: {e}")
    comp.set_height_texture_asset(tex)
    for name, val in [("height_encoding", None)]:
        pass
    try:
        comp.set_editor_property("height_encoding", unreal.LandscapeTextureHeightPatchEncoding.ZERO_TO_ONE)
        comp.set_editor_property("zero_height_meaning", unreal.LandscapeTextureHeightPatchZeroHeightMeaning.LANDSCAPE_Z)
    except Exception as e: L(f"patch encoding props: {e}")
    try:
        comp.set_editor_property("blend_mode", unreal.LandscapeTexturePatchBlendMode.ADDITIVE)
    except Exception as e: L(f"patch blend: {e}")
    L("patch props: " + str([m for m in dir(comp) if not m.startswith('_') and not m.startswith('get_') and not m.startswith('set_')]))
    comp.request_landscape_update()
    land.force_layers_full_update()
    sample("after_patch")
    L("patch: set texture + requested update OK")
    L(f"edit layers now: {[str(l) for l in land.get_edit_layers_bp()]}")
    L("patch members with 'encoding' or 'source' or 'mode': " + str([m for m in dir(comp) if any(k in m.lower() for k in ('encoding','source','mode','enum','extent','size'))]))
except Exception as e:
    import traceback; L("patch path failed: " + traceback.format_exc())
L("done")
