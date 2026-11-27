# Research: UE 5.8 foliage and PCG (UE tools persona), 4 Nov

## Options

**PCG graph (recommended).** Production-ready since 5.7, runs on CPU or GPU, works with World Partition, artists can edit it. Nanite Foliage (experimental since 5.7) is fed by PCG.
- Route A: Texture Sampler on a Texture2D saved as linear, no mips, uncompressed R16/R8.
- Route B: Get Landscape Data with Get Layer Weights.
- Then: Surface Sampler, Density Filter, Static Mesh Spawner.
- "Get Texture Data" is a PCGEx plugin node, not core. Use Texture Sampler.
- Risk: a 5.8 forum report says the GPU path reads 0 for layer weights with multiple edit layers, which is our setup. Test early, or use the texture route.
- 5.8 lets manual edits sit on top of generated PCG content, and adds embedded subgraphs. Unconfirmed in detail.
- Repeat pushes: Tír overwrites the texture at a stable path and regenerates. It never touches the graph.

**Other routes.**
- **Landscape Grass Type:** nearly free from our existing weight patches. Only for small plants.
- **Procedural Foliage Spawner:** cannot take external maps. No good.
- **Foliage instances placed directly:** exact, but heavy at scale and mixes with manual edits.

## Python versus C++

Python, per community reports for 5.4 and later:
- create a graph with `create_asset(name, path, unreal.PCGGraph, unreal.PCGGraphFactory())`;
- add nodes with `graph.add_node_of_type(unreal.PCGSurfaceSamplerSettings)`, which returns `(node, settings)`;
- connect with `graph.add_edge(a, "Out", b, "Surface")`, which can time out;
- `PCGComponent.generate(force)`, `cleanup`, `set_graph`;
- spawn a PCGVolume.

The Static Mesh Spawner's mesh entries cannot be set from Python, so use a hand-made template graph asset with exposed parameters (density texture, meshes, spacing, scale).

C++ is needed for spawner entries, custom PCG nodes, a socket live link, and creating edit layers.

## Other tools
- **World Creator bridge 2.0:** sync folder, then a scene asset, with World Partition. Scatter goes through PCG automatically. It is a push, not a live link.
- **Houdini Engine:** wraps HDAs. Not researched.

## Feature ranking
1. PCG foliage.
2. Grass Types from weight patches.
3. Water plugin rivers from splines (unverified).
4. World Partition import.
5. Nanite landscape and runtime virtual textures.
6. Edit layers (blocked in Python).

5.8 also adds Mesh Terrain (experimental); skip it.

## Plan
1. Ship a template `PCG_TirForest` graph `.uasset`.
2. Tír exports `foliage/<class>_density` maps (R16, linear) plus a JSON sidecar.
3. `tir_import.py` imports them to `/Game/Tir/Foliage/`, binds them to a copy of the template, and generates on a volume.
4. Grass Type fallback.
5. Check the GPU layer-weight bug.
6. Partitioned, hierarchical generation.
7. C++ only when needed.

## Headless test
- `UnrealEditor-Cmd` on `TirProbe.uproject` only, running `run_foliage.py`.
- Import, generate, poll the async completion in a tick, then count HISM instances with `get_instance_count()` against the expected density.
- Fail on crash lines; save only `/Game`.
