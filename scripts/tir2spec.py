#!/usr/bin/env python3
"""tir2spec.py <project.tir>: print a project's graph as a compact scene spec (JSON)."""
import json, sys, os, tomllib
d = sys.argv[1]
g = tomllib.load(open(os.path.join(d, "graph.toml"), "rb"))
p = tomllib.load(open(os.path.join(d, "project.toml"), "rb"))
names = {}
nodes = {}
for n in g.get("nodes", []):
    base = n["type"]
    name = base
    k = 2
    while name in nodes:
        name = f"{base}{k}"; k += 1
    names[n["id"]] = name
    nodes[name] = [n["type"], n.get("params", {})]
wires = [[names[w["from"]["node"]], w["from"]["pin"], names[w["to"]["node"]], w["to"]["pin"]] for w in g.get("wires", [])]
spec = {"name": p.get("name", ""), "description": p.get("description", ""),
        "extent": p["extent"]["size_m"][0], "output": names.get(g.get("output")), "nodes": nodes, "wires": wires}
print(json.dumps(spec, indent=1))
