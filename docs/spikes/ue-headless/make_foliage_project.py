# Add foliage to a Tir project made by `tir new --recipe rolling-hills` (scripts/ue-plugin-test.ps1): two Foliage
# Layers (conifer "Pines", rocks) fed by the terrain, into a Foliage Scatter with wide spacing and a low instance
# ceiling, so `tir push` sends a foliage bundle of a few thousand instances.
# Usage: python make_foliage_project.py <project.tir> [--pines-only | --woods]   (--pines-only: the Pines layer
# alone, for the layer-removal check; --woods: a Foliage Scatter planting the Surface Colour's Conifers and
# Broadleaves outputs, as the starter Scenes do, so a push sends a Conifers and Broadleaves bundle)
import re
import sys

proj = sys.argv[1]
pines_only = "--pines-only" in sys.argv[2:]
woods = "--woods" in sys.argv[2:]
path = proj + "/graph.toml"
text = open(path, encoding="utf-8").read()
height = int(re.search(r"^output = (\d+)", text, re.M).group(1))
next_id = int(re.search(r"^next_id = (\d+)", text, re.M).group(1))
pines, rocks, scatter = next_id, next_id + 1, next_id + 2


def node(nid, kind, params):
    body = "\n".join("%s = %s" % (k, v) for k, v in params)
    return '\n[[nodes]]\nid = %d\ntype = "%s"\npos = [\n    900.0,\n    %d.0,\n]\n\n[nodes.params]\n%s\n' % (
        nid, kind, 120 * (nid - next_id), body)


def wire(a, ap, b, bp):
    return "\n[[wires]]\n\n[wires.from]\nnode = %d\npin = %d\n\n[wires.to]\nnode = %d\npin = %d\n" % (a, ap, b, bp)


nodes =(node(pines, "foliage_layer", [("kind", '"conifer"'), ("name", '"Pines"')])
         + node(rocks, "foliage_layer", [("kind", '"rocks"'), ("name", '"Boulders"')])
         + node(scatter, "foliage_scatter", [("spacing_1", "60.0"), ("spacing_2", "90.0"), ("max_instances", "20000"),
                                             ("seed", "7")]))
wires = (wire(height, 0, pines, 0) + wire(height, 0, rocks, 0) + wire(height, 0, scatter, 0)
         + wire(pines, 0, scatter, 1) + ("" if pines_only else wire(rocks, 0, scatter, 2)))
if woods:
    colour = int(re.search(r'^id = (\d+)\ntype = "surface_colour"', text, re.M).group(1))
    scatter = next_id
    nodes = node(scatter,"foliage_scatter", [("spacing_1", "6.0"), ("clearance_1", "3.0"), ("spacing_2", "8.0"),
                                              ("clearance_2", "4.0"), ("max_instances", "400000")])
    wires = wire(height, 0, scatter, 0) + wire(colour, 1, scatter, 1) + wire(colour, 2, scatter, 2)
text = re.sub(r"^next_id = \d+", "next_id = %d" % (scatter + 1), text, count=1, flags=re.M)
# Nodes go before the first [[wires]] table, wires at the end.
first_wire = text.index("[[wires]]")
text = text[:first_wire] + nodes.lstrip("\n") + "\n" + text[first_wire:] + wires
open(path, "w", encoding="utf-8", newline="\n").write(text)
if woods:
    print("added a woods scatter %d (height from node %d, woods from Surface Colour %d)" % (scatter, height, colour))
else:
    print("added foliage nodes %d, %d, %d (height from node %d)" % (pines, rocks, scatter, height))
