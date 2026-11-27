# Checks of tir_import.py's material logic against a stub `unreal` module, under plain python3 (no editor).
# Usage: python3 -B tir_import_stub.py <folder holding tir_import.py>
# Run by tests/python.rs. The headless editor run (scripts/ue-bridge-test.sh) checks the real thing.
import json
import sys
import types

sys.path.insert(0, sys.argv[1])
import tir_import as t  # noqa: E402


class Colour:
    def __init__(self, r, g, b, a=1.0):
        self.r, self.g, self.b, self.a = r, g, b, a


class Asset:
    def __init__(self, path, **props):
        self.path, self.props = path, dict(props)

    def get_name(self):
        return self.path.rsplit("/", 1)[-1]

    def get_path_name(self):
        return "%s.%s" % (self.path, self.get_name())

    def get_editor_property(self, k):
        return self.props.get(k)


class Base(Asset):
    """A parent material: parameter defaults."""
    def __init__(self, path, scalars, vectors):
        Asset.__init__(self, path)
        self.scalars, self.vectors = scalars, vectors


class Instance(Asset):
    """A material instance: its own overrides on top of the parent's defaults."""
    def __init__(self, path, parent):
        Asset.__init__(self, path, parent=parent)
        self.overrides = {}


class Library:
    assets, tags = {}, {}

    # EditorAssetLibrary
    @classmethod
    def does_asset_exist(cls, p):
        return p in cls.assets

    @classmethod
    def load_asset(cls, p):
        return cls.assets.get(p)

    @classmethod
    def delete_asset(cls, p):
        return cls.assets.pop(p, None) is not None

    @classmethod
    def duplicate_asset(cls, src, dst):
        old = cls.assets[src]
        new = Instance(dst, old.props["parent"])
        new.overrides = dict(old.overrides)
        cls.assets[dst] = new
        return new

    @classmethod
    def get_metadata_tag(cls, obj, tag):
        return cls.tags.get((obj.path, tag))

    @classmethod
    def set_metadata_tag(cls, obj, tag, value):
        cls.tags[(obj.path, tag)] = value

    @classmethod
    def get_metadata_tag_values(cls, obj):
        return {k: v for (p, k), v in cls.tags.items() if p == obj.path}

    # MaterialEditingLibrary
    @staticmethod
    def get_scalar_parameter_names(mi):
        return list(mi.props["parent"].scalars)

    @staticmethod
    def get_vector_parameter_names(mi):
        return list(mi.props["parent"].vectors)

    @staticmethod
    def get_material_instance_scalar_parameter_value(mi, p):
        return mi.overrides.get(p, mi.props["parent"].scalars.get(p, 0.0))

    @staticmethod
    def get_material_instance_vector_parameter_value(mi, p):
        v = mi.overrides.get(p, mi.props["parent"].vectors.get(p, [0.0, 0.0, 0.0]))
        return Colour(*v[:3])

    @staticmethod
    def set_material_instance_scalar_parameter_value(mi, p, v):
        mi.overrides[p] = float(v)

    @staticmethod
    def set_material_instance_vector_parameter_value(mi, p, c):
        mi.overrides[p] = [c.r, c.g, c.b]


unreal = types.SimpleNamespace(EditorAssetLibrary=Library, MaterialEditingLibrary=Library, LinearColor=Colour,
                               log=lambda s: None)
t.unreal = unreal

checks = {}


def check(name, ok):
    checks[name] = bool(ok)


# 3. Tir always writes the instance's own override, so a later parent swap cannot strand a value.
def layer(**kw):
    l = {"name": "Grass", "tiling_m": 4.0, "tint": [1.0, 1.0, 1.0], "roughness_scale": 1.0, "blend": "weight",
         "sharpness": 0.5}
    l.update(kw)
    return l


params = {"Grass Tiling (m)": 4.0, "Grass Roughness": 1.0}
old_base = Base("/Game/Tir/Materials/M_TirLandscape_a", dict(params), {"Grass Tint": [1.0, 1.0, 1.0]})
new_base = Base("/Game/Tir/Materials/M_TirLandscape_b", {"Grass Tiling (m)": 8.0, "Grass Roughness": 0.5},
                {"Grass Tint": [0.5, 0.5, 0.5]})
mi = Instance("/Game/Tir/Materials/MI_Tir_Land_abcdef", old_base)
warnings = t.set_student_params(mi, {"layers": [layer()]})
check("first send has no warnings", warnings == [])
check("values equal to the parent's default are written as overrides",
      mi.overrides.get("Grass Tiling (m)") == 4.0 and mi.overrides.get("Grass Tint") == [1.0, 1.0, 1.0])
mi.props["parent"] = new_base  # a structure change, then back to a base whose defaults differ
warnings = t.set_student_params(mi, {"layers": [layer()]})
check("a parent swap gives no false kept warning", warnings == [])
check("the value Tir sent stays", Library.get_material_instance_scalar_parameter_value(mi, "Grass Tiling (m)") == 4.0)
mi.overrides["Grass Tiling (m)"] = 12.0  # the student's own value
warnings = t.set_student_params(mi, {"layers": [layer(tiling_m=6.0)]})
check("a student's value is kept and warned", mi.overrides["Grass Tiling (m)"] == 12.0 and len(warnings) == 1)
check("Tir's new values still go where the student left them",
      t.set_student_params(mi, {"layers": [layer(tiling_m=6.0, roughness_scale=0.7)]}) and
      mi.overrides["Grass Roughness"] == 0.7)

# The far tiling and the distance and macro values follow the same rule.
far_base = Base("/Game/Tir/Materials/M_TirLandscape_d", dict(params, **{"Grass Far Tiling (m)": 32.0},
                **dict(t.DISTANCE_PARAMS)), {"Grass Tint": [1.0, 1.0, 1.0]})
mi2 = Instance("/Game/Tir/Materials/MI_Tir_Far_abcdef", far_base)
check("far tiling and distance values are sent", t.set_student_params(mi2, {"layers": [layer()]}) == [] and
      mi2.overrides["Grass Far Tiling (m)"] == 4.0 * t.FAR_TILING_FACTOR and
      all(mi2.overrides[n] == v for n, v in t.DISTANCE_PARAMS))
mi2.overrides["Macro Strength"] = 0.6
mi2.overrides["Grass Far Tiling (m)"] = 100.0
warnings = t.set_student_params(mi2, {"layers": [layer(tiling_m=5.0)]})
check("the student's macro strength and far tiling are kept, and warned",
      mi2.overrides["Macro Strength"] == 0.6 and mi2.overrides["Grass Far Tiling (m)"] == 100.0 and
      len(warnings) == 2 and mi2.overrides["Grass Tiling (m)"] == 5.0)

# "Size in Unreal": the sidecar at Unreal's size, heights included, applied once only.
side = {"extent": {"origin_m": [0, 0], "size_m": [9000.0, 9000.0]}, "height_min_m": 100.0, "height_max_m": 1200.0,
        "ue": {"xy_scale": 446.4, "z_scale": 214.9, "location_z_cm": 65000.0, "height_min_m": 100.0,
               "height_max_m": 1200.0, "raw_zero_m": 650.0, "scale": 0.25,
               "material": {"layers": [{"tiling_m": 4.0}]}}}
w = t.world_meta(side)
check("scaled across and up", w["extent"]["size_m"] == [2250.0, 2250.0] and w["height_max_m"] == 300.0 and
      w["ue"]["z_scale"] == 214.9 * 0.25 and w["ue"]["location_z_cm"] == 16250.0 and w["ue"]["xy_scale"] == 111.6)
check("tiling stays in real metres", w["ue"]["material"]["layers"][0]["tiling_m"] == 4.0)
check("the sidecar itself is untouched", side["extent"]["size_m"] == [9000.0, 9000.0])
check("applying it twice changes nothing", t.world_meta(w) == w)
real = {"extent": {"size_m": [10.0, 10.0]}, "height_min_m": 0.0, "height_max_m": 1.0, "ue": {}}
check("no scale is real size", t.world_meta(real) is real)
for bad in (0.0, -1.0, float("nan"), True, "0.5", 100.0):
    try:
        t.world_meta(dict(real, ue={"scale": bad}))
        check("refuses scale %r" % (bad,), False)
    except ValueError:
        check("refuses scale %r" % (bad,), True)

# 4. A push without a material switches a Tir-owned textured material back to the simple one, with a note.
t.ensure_material = lambda: "SIMPLE"


class Land:
    def __init__(self, label, path, material=None):
        self.label, self.path, self.material = label, path, material

    def get_actor_label(self):
        return self.label

    def get_name(self):
        return "Landscape"

    def get_path_name(self):
        return self.path

    def get_editor_property(self, k):
        return {"landscape_material": self.material}[k]


land = Land("Land", "/Game/Map.Map:PersistentLevel.Landscape_1", mi)
mat, warnings = t.choose_material(land, {"ue": {}}, [], "/nowhere")
check("no material block: Tir's instance is swapped for the simple material", mat == "SIMPLE")
check("and the ack says so", len(warnings) == 1 and "switched back to Tir's simple material" in warnings[0])
mine = Asset("/Game/Student/M_Mine")
mat, warnings = t.choose_material(Land("Land", "/x", mine), {"ue": {}}, [{"name": "Grass"}], "/nowhere")
check("a student's own material is kept", mat is mine)
mat, warnings = t.choose_material(Land("Land", "/x", None), {"ue": {}}, [], "/nowhere")
check("no material at all: the simple one, quietly", mat == "SIMPLE" and warnings == [])

# 6. A base material whose build fails part-way is deleted, never reused.
path = "/Game/Tir/Materials/M_TirLandscape_c"


def failing_build(p, spec, textures):
    Library.assets[p] = Asset(p)  # created, then the graph fails
    raise RuntimeError("node wiring failed")


t.build_base_material = failing_build
try:
    t.ensure_base_material(path, {}, {})
    check("a failed build raises", False)
except RuntimeError:
    check("a failed build raises", True)
check("the half-built base is gone", not Library.does_asset_exist(path))
built = []
t.build_base_material = lambda p, s, x: built.append(p) or Library.assets.setdefault(p, Asset(p))
first = t.ensure_base_material(path, {}, {})
again = t.ensure_base_material(path, {}, {})
check("the next push builds it again, then reuses it", built == [path] and first is again)

# 16. Two landscapes with the same label get their own instance; one landscape keeps its name.
a = Land("Hills", "/Game/A.A:PersistentLevel.Landscape_1")
b = Land("Hills", "/Game/B.B:PersistentLevel.Landscape_1")
na, nb = t.instance_name(a), t.instance_name(b)
check("same label, different instances", na != nb and na.startswith("MI_Tir_Hills_"))
check("stable name", t.instance_name(a) == na)
check("plain asset name", all(c.isascii() and (c.isalnum() or c == "_") for c in na + nb))
# An instance from before the hash keeps its values and tags: this landscape adopts a copy.
old = Instance("/Game/Tir/Materials/MI_Tir_Hills", old_base)
old.overrides["Grass Tiling (m)"] = 12.0
Library.assets[old.path] = old
Library.set_metadata_tag(old, "TirSent.Grass Tiling (m)", "4.0")
a.material = old
copy = t.adopt_old_instance(a, "%s/%s" % (t.MAT_DIR, na))
check("old instance adopted with the student's values", copy is not None and
      copy.overrides.get("Grass Tiling (m)") == 12.0)
check("and Tir's last-sent tags", Library.get_metadata_tag(copy, "TirSent.Grass Tiling (m)") == "4.0")
check("another landscape's old instance is left alone", t.adopt_old_instance(b, "/Game/Tir/Materials/x") is None)

# Graph 4: optional height maps and ORM roughness (spec fields `height` and `roughness_channel`), and the height
# blend centred on the colour texture's mean.
import os  # noqa: E402

folder = sys.argv[1]
for f in ("tex-a.png", "tex-h.png"):
    open(os.path.join(folder, f), "wb").write(b"x")


def mat_layer(**kw):
    l = {"name": "Rock", "albedo": "tex-a.png", "blend": "height", "fallback": [0.2, 0.2, 0.2]}
    l.update(kw)
    return {"version": 1, "layers": [l]}


plain = t.parse_material(mat_layer(), folder)["layers"][0]
check("no height map and roughness channel r by default", plain["height"] is None and plain["roughness_channel"] == "r")
hm = t.parse_material(mat_layer(height="tex-h.png", roughness="tex-a.png", roughness_channel="g"), folder)["layers"][0]
check("a height map is a texture role of its own", hm["height"][1] == "T_tex_h_H" and hm["roughness"][1] == "T_tex_a_R")
check("roughness channel g", hm["roughness_channel"] == "g")
check("unknown fields are ignored", t.parse_material(mat_layer(future_field=3), folder)["layers"][0]["name"] == "Rock")
for bad in ({"roughness_channel": "b"}, {"roughness_channel": None}, {"roughness_channel": 1}, {"height": "../x.png"},
            {"height": "missing.png"}):
    try:
        t.parse_material(mat_layer(**bad), folder)
        check("refuses %r" % bad, False)
    except ValueError:
        check("refuses %r" % bad, True)
sig = t.material_sig
check("a height map is structure", sig({"layers": [plain]}) != sig({"layers": [dict(plain, height=hm["height"])]}))
check("the roughness channel is structure", sig({"layers": [plain]}) != sig({"layers": [dict(plain, roughness_channel="g")]}))
# The plugin's C++ MaterialSig builds this exact text (GraphVersion 4, one list per layer).
import hashlib  # noqa: E402
shape = '[4, ["Rock", true, false, false, "height", false, false, "r"]]'
check("signature text as the plugin writes it", sig({"layers": [plain]}) == hashlib.sha1(shape.encode()).hexdigest()[:10])
check("a height map is sampled only by a height-blend layer",
      t.uses(hm, "height") and not t.uses(dict(hm, blend="weight"), "height"))
# Height centre: the mean colour's linear luminance (fallback is the colour texture's mean in sRGB).
lin = ((0.2 + 0.055) / 1.055) ** 2.4
check("height centre is the colour's mean luminance", abs(t.height_centre(plain) - lin) < 1e-9 and 0.0 < lin < 0.1)
check("height centre 0.5 without a colour texture or with a height map",
      t.height_centre(dict(plain, albedo=None)) == 0.5 and t.height_centre(hm) == 0.5)

print(json.dumps(checks, indent=1))
failed = [k for k, v in checks.items() if not v]
if failed:
    sys.exit("failed: %s" % ", ".join(failed))
print("ok")
