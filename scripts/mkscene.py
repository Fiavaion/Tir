#!/usr/bin/env python3
"""mkscene.py <spec.json> [<out.tir>]: write a Tír project folder from a compact scene spec.

spec = {
  "name": "Erg",                     # shown in the app
  "description": "...",              # the plain-language brief the scene answers
  "extent": 6000,                    # metres, square
  "output": "node-name",
  "nodes": {"name": ["type", {param: value, ...}], ...},   # in creation order
  "wires": [["from", out_pin, "to", in_pin], ...],
  "camera": {"pitch": 24, "yaw": 40, "distance": 0.9},     # optional: saved as [view] (the app and snapshots use it)
  "sun": {"altitude": 30, "azimuth": 300, "haze": 1.0}       # optional: likewise
}
With no output path the folder is scenes/<spec file stem>.tir next to the specs folder."""
import json, os, sys

spec_path = sys.argv[1]
spec = json.load(open(spec_path))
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
    # Lay nodes out in columns by creation order, three to a column.
    x, y = 40 + 260 * ((i - 1) // 3), 100 + 220 * ((i - 1) % 3)
    g.append(f'[[nodes]]\nid = {i}\ntype = "{ty}"\npos = [{x}.0, {y}.0]\n')
    if params:
        g.append("[nodes.params]")
        for k, v in params.items():
            if isinstance(v, str): g.append(f'{k} = "{v}"')
            elif isinstance(v, bool): g.append(f'{k} = {str(v).lower()}')
            elif isinstance(v, int): g.append(f'{k} = {v}')
            else: g.append(f'{k} = {float(v)!r}')
        g.append("")
for a, ap, b, bp in spec["wires"]:
    g.append(f'[[wires]]\n[wires.from]\nnode = {ids[a]}\npin = {ap}\n[wires.to]\nnode = {ids[b]}\npin = {bp}\n')
head = f'next_id = {len(ids) + 1}\noutput = {ids[spec["output"]]}\n\n'
open(os.path.join(out, "graph.toml"), "w").write(head + "\n".join(g))
ext = spec.get("extent", 6000)
desc = json.dumps(spec.get("description", ""))
name = json.dumps(spec.get("name", slug))
open(os.path.join(out, "project.toml"), "w").write(f'''format = 1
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
cam, sun = spec.get("camera", {}), spec.get("sun", {})
view = {"yaw": cam.get("yaw"), "pitch": cam.get("pitch"), "distance": cam.get("distance"),
        "sun_altitude": sun.get("altitude"), "sun_azimuth": sun.get("azimuth"), "haze": sun.get("haze")}
view = {k: v for k, v in view.items() if v is not None}
if view:
    with open(os.path.join(out, "project.toml"), "a") as f:
        f.write("\n[view]\n" + "".join(f"{k} = {float(v)!r}\n" for k, v in view.items()))
open(os.path.join(out, "promoted.toml"), "w").write("sliders = []\n")
print(out)
