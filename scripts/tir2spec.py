#!/usr/bin/env python3
"""tir2spec.py <project.tir>: print a project's graph as a compact scene spec (JSON)."""
import json
import os
import sys
import tomllib


def fail(msg):
    sys.exit("tir2spec: " + msg)


def load(path):
    try:
        with open(path, "rb") as fh:
            return tomllib.load(fh)
    except OSError as exc:
        fail("cannot read %s: %s" % (path, exc))
    except tomllib.TOMLDecodeError as exc:
        fail("%s is not valid TOML: %s" % (path, exc))


def main(argv):
    if len(argv) != 2:
        fail("usage: tir2spec.py <project.tir>")
    d = argv[1]
    g = load(os.path.join(d, "graph.toml"))
    p = load(os.path.join(d, "project.toml"))
    names = {}
    nodes = {}
    for n in g.get("nodes", []):
        if "id" not in n or "type" not in n:
            fail("a node in graph.toml has no id or type: %r" % (n,))
        base = n["type"]
        name = base
        k = 2
        while name in nodes:
            name = f"{base}{k}"
            k += 1
        names[n["id"]] = name
        nodes[name] = [n["type"], n.get("params", {})]
    wires = []
    for w in g.get("wires", []):
        try:
            src, dst = w["from"], w["to"]
            wires.append([names[src["node"]], src["pin"], names[dst["node"]], dst["pin"]])
        except KeyError as exc:
            fail("a wire in graph.toml names a missing node or field %s: %r" % (exc, w))
    try:
        extent = p["extent"]["size_m"][0]
    except (KeyError, IndexError, TypeError):
        fail("project.toml has no extent.size_m")
    spec = {"name": p.get("name", ""), "description": p.get("description", ""),
            "extent": extent, "output": names.get(g.get("output")), "nodes": nodes, "wires": wires}
    print(json.dumps(spec, indent=1))


if __name__ == "__main__":
    main(sys.argv)
