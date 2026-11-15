#!/usr/bin/env python3
"""mkscene.py <spec.json> [<out.tir>]: write a Tír project folder from a compact scene spec.

spec = {
  "name": "Erg",                     # shown in the app
  "description": "...",              # the plain-language brief the scene answers
  "extent": 6000,                    # metres, square
  "output": "node-name",
  "nodes": {"name": ["type", {param: value, ...}], ...},   # in creation order
                                     # a Path's drawn paths: "paths": [{"name": "Ridge",
                                     #   "points": [[x, y, width, height], ...]}, ...] (metres)
  "wires": [["from", out_pin, "to", in_pin], ...],
  "camera": {"pitch": 24, "yaw": 40, "distance": 0.9},     # optional: saved as [view] (the app and snapshots use it)
  "sun": {"altitude": 30, "bearing": 150, "haze": 1.0},      # optional: likewise (bearing clockwise from north,
                                     #   the top of the map; older specs give "azimuth", 90 - bearing); also
                                     #   "valley_fog": metres of low mist, "visibility": metres you can see through
                                     #   the haze (land that far off fades into the sky; overrides haze's density),
                                     #   "airless": true (a moon), "dry": true (a sand sea: no rills)
  "water": {"colour": [0.1, 0.24, 0.27], "clarity": 4, "surf": 0.3},  # optional: deep water's
                                     #   sRGB colour, metres the bottom stays visible, surf 0..1
  "promoted": [                                              # Simple-view sliders -> promoted.toml
    {"node": "cone", "param": "height", "label": "Volcano height", "min": 800, "max": 3000,
     "unit": "Metres", "help": "..."}, ...],                 # unit: Metres, Degrees or Years
                                                             # (None for the one "Pattern" seed slider)
                                                             # optional "section": Shape, Erosion,
                                                             # Water or Surface, where the node type
                                                             # would list it in the wrong one
  "lesson": {"title": "...", "steps": [                      # -> lessons/01-lesson.toml
    {"kind": "predict", "prompt": "...", "options": ["right", "wrong", ...], "answer": 0,
     "explain": "...", "bypass": "node"},                    # or "set": [node, param, value]
                                                             # or "disconnect": [from, out_pin, to, in_pin]
    {"kind": "modify", "prompt": "...", "hints": ["..."],
     "check": [node, param, min or null, max or null], "solution": value}]}
}
Node names in promoted and lesson are the spec's names; they become node ids here.
With no output path the folder is scenes/<spec file stem>.tir next to the specs folder."""
import json, os, sys


def write(path, text, mode="w"):
    """UTF-8 with LF line ends on every machine: Python's defaults on Windows are the ANSI
    code page and CRLF, which Tír reads as broken text and git as a changed file."""
    with open(path, mode, encoding="utf-8", newline="\n") as f:
        f.write(text)


spec_path = sys.argv[1]
with open(spec_path, encoding="utf-8") as f:
    spec = json.load(f)
slug = os.path.splitext(os.path.basename(spec_path))[0]
out = sys.argv[2] if len(sys.argv) > 2 else os.path.join(
    os.path.dirname(os.path.dirname(os.path.abspath(spec_path))), f"{slug}.tir")
os.makedirs(out, exist_ok=True)
for d in ("assets", "cache", "lessons"):
    os.makedirs(os.path.join(out, d), exist_ok=True)

ids, g = {}, []
col = {}
for i, (name, (ty, params)) in enumerate(spec["nodes"].items(), 1):
    ids[name] = i
    # Lay nodes out in columns by creation order, three to a column. A node is up to about 260
    # wide: the 320 between columns (the app's Auto-arrange uses the same) leaves the wires
    # visible; at 260 the nodes touched.
    x, y = 40 + 320 * ((i - 1) // 3), 100 + 220 * ((i - 1) % 3)
    g.append(f'[[nodes]]\nid = {i}\ntype = "{ty}"\npos = [{x}.0, {y}.0]\n')
    if params:
        g.append("[nodes.params]")
        drawn = []
        for k, v in params.items():
            if isinstance(v, list): drawn.append((k, v))
            elif isinstance(v, str): g.append(f'{k} = "{v}"')
            elif isinstance(v, bool): g.append(f'{k} = {str(v).lower()}')
            elif isinstance(v, int): g.append(f'{k} = {v}')
            else: g.append(f'{k} = {float(v)!r}')
        g.append("")
        # Drawn paths, as Tír saves them: a table of paths, each point "x,y,width,height".
        for k, paths in drawn:
            for path in paths:
                pts = " ".join(",".join(f"{c:g}" for c in pt) for pt in path["points"])
                g.append(f'[[nodes.params.{k}.path]]\nname = {json.dumps(path["name"])}\npoints = "{pts}"\n')
for a, ap, b, bp in spec["wires"]:
    g.append(f'[[wires]]\n[wires.from]\nnode = {ids[a]}\npin = {ap}\n[wires.to]\nnode = {ids[b]}\npin = {bp}\n')
head = f'next_id = {len(ids) + 1}\noutput = {ids[spec["output"]]}\n\n'
write(os.path.join(out, "graph.toml"), head + "\n".join(g))
ext = spec.get("extent", 6000)
desc = json.dumps(spec.get("description", ""))
name = json.dumps(spec.get("name", slug))
write(os.path.join(out, "project.toml"), f'''format = 2
name = {name}
units = "m"
preview_res = 1024
build_res = 2017
attribution = []
description = {desc}
grade = "scene"

[extent]
origin_m = [0.0, 0.0]
size_m = [{ext}.0, {ext}.0]

[ue]
edit_layer = "Tir"
landscape_size = 2017
''')
cam, sun, water = spec.get("camera", {}), spec.get("sun", {}), spec.get("water", {})
# The sun's compass bearing (clockwise from north, the top of the map). Specs written before
# 15 Nov 2026 give `azimuth` instead, an angle from east turning towards north: 90 - azimuth.
bearing = sun.get("bearing")
if bearing is None and sun.get("azimuth") is not None:
    bearing = (90.0 - float(sun["azimuth"])) % 360.0
view = {"yaw": cam.get("yaw"), "pitch": cam.get("pitch"), "distance": cam.get("distance"),
        "sun_altitude": sun.get("altitude"), "sun_bearing": bearing, "haze": sun.get("haze"),
        "valley_fog": sun.get("valley_fog"), "visibility": sun.get("visibility"),
        "airless": sun.get("airless"), "dry": sun.get("dry"),
        "water_colour": water.get("colour"), "water_clarity": water.get("clarity"),
        "surf": water.get("surf")}
view = {k: v for k, v in view.items() if v is not None}
def view_value(v):
    if isinstance(v, bool): return str(v).lower()
    if isinstance(v, list): return "[" + ", ".join(repr(float(x)) for x in v) + "]"
    return repr(float(v))
if view:
    write(os.path.join(out, "project.toml"),
          "\n[view]\n" + "".join(f"{k} = {view_value(v)}\n" for k, v in view.items()), "a")


def toml_value(v):
    if isinstance(v, str): return json.dumps(v, ensure_ascii=False)
    if isinstance(v, bool): return str(v).lower()
    if isinstance(v, int): return str(v)
    if isinstance(v, list): return "[\n" + "".join(f"    {toml_value(x)},\n" for x in v) + "]"
    return repr(float(v))


def toml_float(v):
    return repr(float(v))


def graph_value(node, param):
    """The value the graph holds, as graph.toml writes it (undo puts it back)."""
    params = spec["nodes"][node][1]
    if param not in params:
        sys.exit(f"{slug}: the lesson changes {node}.{param}, which the spec does not set")
    return toml_value(params[param])


SECTIONS = ("Pattern", "Shape", "Erosion", "Water", "Surface")


def section_line(p):
    """`section = "shape"` when the spec chooses one; nothing otherwise, so the other
    promoted.toml files stay byte-identical."""
    s = p.get("section")
    if s is None:
        return ""
    if s not in SECTIONS:
        sys.exit(f"{slug}: slider {p['label']!r} has section {s!r}; use one of {', '.join(SECTIONS)}")
    return f"section = {toml_value(s.lower())}\n"


sliders = []
# The Pattern slider comes first in the Simple view.
for p in sorted(spec.get("promoted", []), key=lambda p: p["label"] != "Pattern"):
    sliders.append("[[sliders]]\n"
                   f"node = {ids[p['node']]}\nparam = {toml_value(p['param'])}\n"
                   f"label = {toml_value(p['label'])}\nmin = {toml_float(p['min'])}\n"
                   f"max = {toml_float(p['max'])}\nunit = {toml_value(p['unit'])}\n"
                   f"help = {toml_value(p['help'])}\n"
                   + section_line(p))
write(os.path.join(out, "promoted.toml"), "\n".join(sliders) if sliders else "sliders = []\n")

lesson_path = os.path.join(out, "lessons", "01-lesson.toml")
lesson = spec.get("lesson")
if lesson:
    t = [f"title = {toml_value(lesson['title'])}\n"]
    for st in lesson["steps"]:
        t.append(f"[[steps]]\nkind = {toml_value(st['kind'])}\nprompt = {toml_value(st['prompt'])}")
        if st["kind"] == "predict":
            t.append(f"options = {toml_value(st['options'])}\nanswer = {st['answer']}")
            t.append(f"explain = {toml_value(st['explain'])}\n\n[steps.action]")
            if "bypass" in st:
                t.append(f'op = "set_bypass"\nnode = {ids[st["bypass"]]}\nold = false\nnew = true\n')
            elif "set" in st:
                node, param, value = st["set"]
                new = toml_value(value) if isinstance(value, str) else toml_float(value)
                t.append(f'op = "set_param"\nnode = {ids[node]}\nname = {toml_value(param)}\n'
                         f"old = {graph_value(node, param)}\nnew = {new}\n")
            else:
                a, ap, b, bp = st["disconnect"]
                if [a, ap, b, bp] not in spec["wires"]:
                    sys.exit(f"{slug}: the lesson disconnects a wire the spec does not have")
                t.append(f'op = "disconnect"\n\n[steps.action.wire.from]\nnode = {ids[a]}\npin = {ap}\n\n'
                         f"[steps.action.wire.to]\nnode = {ids[b]}\npin = {bp}\n")
        else:
            node, param, lo, hi = st["check"]
            t.append(f"hints = {toml_value(st['hints'])}\n\n[steps.check]\nnode = {ids[node]}\n"
                     f"param = {toml_value(param)}")
            if lo is not None: t.append(f"min = {toml_float(lo)}")
            if hi is not None: t.append(f"max = {toml_float(hi)}")
            t.append(f"\n[steps.solution]\nnode = {ids[node]}\nparam = {toml_value(param)}\n"
                     f"value = {toml_float(st['solution'])}\n")
    write(lesson_path, "\n".join(t))
elif os.path.exists(lesson_path):
    os.remove(lesson_path)
print(out)
