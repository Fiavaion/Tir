# Headless check of the Tir Bridge editor plugin (unreal/TirBridge), run by scripts/ue-plugin-test.ps1 on a copy of
# the probe project with the built plugin in its Plugins folder. Loads a level with a Landscape, runs the plugin's
# own push step (unreal.TirBridgeLibrary.process_push, what its watcher runs each tick) on the bridge folder in
# TIR_BRIDGE, then the same checks as run_bridge.py: the paint layers read back against the pushed weightmaps
# (layer_check), ground heights by line traces before and after the push, and a pull. Writes plugin-check.json.
# With TIR_SAVE_MAP set the level is saved under that /Game name (assets under /Game/Tir are saved by the plugin).
import os, sys, json
import unreal

folder = os.environ["TIR_BRIDGE"]
save_map = os.environ.get("TIR_SAVE_MAP")
sys.path.insert(0, folder)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
out = {"ok": False}


def log(msg):
    unreal.log("TIRPL " + msg)


try:
    les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
    log("load_level -> %s" % les.load_level("/PCG/SampleContent/SimpleForest/SimpleForest"))
    lib = getattr(unreal, "TirBridgeLibrary", None)
    out["plugin_loaded"] = lib is not None
    if lib is None:
        raise RuntimeError("unreal.TirBridgeLibrary is missing: the plugin did not load")
    out["watching"] = lib.is_watching()
    out["bridge_root"] = lib.get_bridge_root()
    import tir_import
    import layer_check
    before = layer_check.heights(folder)
    log("heights before (m): %s" % before)
    ack = json.loads(lib.process_push(folder, True) or "null")
    log("ack: %s" % json.dumps(ack))
    # A second push in the same session reuses the layer infos, material and target layers.
    again = json.loads(lib.process_push(folder, True) or "null")
    log("ack again: %s" % json.dumps(again))
    out["ack"] = ack
    out["ack_again_ok"] = bool(again and again.get("ok")) and again.get("paint_layers") == ack.get("paint_layers")
    check = layer_check.check(folder, ack.get("paint_layers", []), tag="TIRPL")
    out["layer_check"] = check
    after = layer_check.heights(folder)
    log("heights after (m): %s" % after)
    out["heights_before"], out["heights_after"] = before, after
    # Before the push (and its fit) most of the terrain's area may have no landscape under it: no hit there.
    out["heights_changed"] = all(a is not None for a in after) and any(
        b is None or abs(a - b) > 1.0 for b, a in zip(before, after))
    seen = [h for h in after if h is not None]
    out["heights_relief_m"] = (max(seen) - min(seen)) if seen else 0.0
    patch = [a for a in tir_import.all_actors() if a.get_actor_label() == "TirPatch"]
    out["patch_actor"] = bool(patch) and bool(patch[0].get_components_by_class(unreal.LandscapeTexturePatch))
    land = [l for l in tir_import.find_landscapes() if isinstance(l, unreal.Landscape)][0]
    out["size_tags"] = [str(t) for t in land.get_editor_property("tags") if str(t).startswith("Tir")]
    pull = json.loads(lib.process_pull(folder, True) or "null")
    log("pull: %s" % json.dumps(pull))
    out["pull"] = pull
    # Spline names as the T3D import gets them: the C++ port against tir_import.t3d_text, one character at a time over
    # Latin-1, Extended-A and -B, IPA, Extended Additional, ligatures and fullwidth forms, and some whole names.
    singles = [chr(c) for r in ((0xA0, 0x2B0), (0x1E00, 0x1F00), (0xFB00, 0xFB07), (0xFF01, 0xFF5F)) for c in range(*r)]
    names = ["x%sy" % c for c in singles] + ["Đường Hồ Chí Minh", "Ǧǩ Ơ Ạ",
                                             "Raon na Tíre", "Æsir Øst", "Ｔｉｒ", ""]
    bad = [n for n in names if lib.spline_t3d_text(n) != tir_import.t3d_text(n)]
    out["spline_names_checked"] = len(names)
    out["spline_names_differing"] = [(n, lib.spline_t3d_text(n), tir_import.t3d_text(n)) for n in bad[:10]]
    out["spline_names_ok"] = not bad
    # The material version: 1.0 is not the integer 1, as tir_import.parse_material says; the plugin must agree.
    latest = json.load(open(os.path.join(folder, "latest.json")))
    sidecar = tir_import.inside(folder, latest["sidecar"])
    original = open(sidecar, encoding="utf-8").read()
    versions = {}
    try:
        for raw in ("1.0", "2", '"1"', "1e0"):
            meta = json.loads(original)
            meta["ue"]["material"] = json.loads('{"version": %s, "layers": []}' % raw)
            with open(sidecar, "w", encoding="utf-8") as fh:
                fh.write(json.dumps(meta).replace('"version": %s' % json.dumps(json.loads(raw)), '"version": %s' % raw))
            try:
                tir_import.parse_material(meta["ue"]["material"], os.path.dirname(sidecar))
                want = None
            except ValueError as exc:
                want = str(exc)
            got = json.loads(lib.process_push(folder, True) or "null") or {}
            versions[raw] = {"python": want, "plugin": [w for w in got.get("warnings", []) if "material" in w]}
    finally:
        with open(sidecar, "w", encoding="utf-8") as fh:
            fh.write(original)
    out["material_versions"] = versions
    out["material_versions_ok"] = all(v["python"] and any(v["python"] in w for w in v["plugin"]) for v in versions.values())
    if save_map:
        world = tir_import.get_world()
        out["saved_map"] = bool(unreal.EditorLoadingAndSavingUtils.save_map(world, save_map))
        log("save_map %s -> %s" % (save_map, out["saved_map"]))
    out["ok"] = bool(
        ack and ack.get("ok") and out["ack_again_ok"] and check.get("ok") and out["heights_changed"]
        and out["heights_relief_m"] > 1.0 and out["patch_actor"] and pull and pull.get("ok")
        and str(check.get("material") or "").startswith("/Game/Tir/")
        and any(t.startswith("TirSizeInUnreal=") for t in out["size_tags"])
        and (not save_map or out.get("saved_map")) and out["spline_names_ok"] and out["material_versions_ok"])
except Exception:
    import traceback
    out["error"] = traceback.format_exc()
    log("failed: %s" % traceback.format_exc())
with open(os.path.join(folder, "plugin-check.json"), "w") as fh:
    json.dump(out, fh, indent=1)
log("check ok=%s" % out["ok"])
log("done")
