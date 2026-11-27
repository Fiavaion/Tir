# Research notes, 4 Nov

## Foliage (ecologist persona)
The numeric defaults below are judgement calls, to be tuned with the snapshot loop.

### Rules
- **Treeline:** a `treeline_height_m` parameter (default 1800, or a fraction of the terrain's relief).
  - Tree density fades from 100% at treeline − 300 m to 0 at the treeline.
  - Krummholz (stunted shrub) runs 100–200 m above it.
  - Alpine grass and flowers run up to the snowline.
- **Aspect shift:** ±100 m by cos(aspect − sun azimuth).
  - A climate toggle: humid-cold (the warm side is favoured) or dry (the cool side is favoured for broadleaf).
  - Snow gullies can lower the timberline by about 400 m.
- **Slope** (full density below the first figure, zero by the second):

  | Layer | Full below | Zero by |
  |---|---|---|
  | Conifer | 25° | 40° |
  | Broadleaf | 20° | 35° |
  | Shrub | 30° | 45° |
  | Grass | 35° | 50° |
  | Flowers | 30° | 45° |
  | Rocks/debris | — | — (dense above 20°) |

- **Moisture:** flow accumulation, height above nearest drainage (HAND) and distance to water.
  - Riparian broadleaf within about 30 m of water and less than 10 m above the channel.
  - Conifers on ridges.
  - Dry south-facing slopes lean to grass and shrub.
- **Soil:** deposition stands in for soil depth and raises tree density. Bare rock or wear means no trees, with rocks and lichen instead.
- **Curvature:** concave ground is wetter and deeper; convex ground is wind-scoured and thin.
- **Snow:** snow over 0.3 removes trees and shrubs.
- **Water:** zero density in water, with a 5–10 m fringe of reeds at the shore.

### How other tools expose foliage
A layer is a stack of masks, each with a range and a soft falloff. The masks are multiplied together, then a density curve and a priority are applied. Students need a heat-map preview of each layer's suitability, range sliders in metres and degrees, and a priority list.

### Scatter
- A world-anchored jittered or hashed lattice: cell ≈ 0.5 × minimum radius, keep a point when its hash is below the density.
- Prune by rank within the radius, checking adjacent cells only.
- Clustering: Neyman-Scott (Thomas) clusters, or density modulated by low-frequency noise.
- Competition: `crown_radius_m` per layer, higher-priority layers placed first.

### Getting it into Unreal
- **Exact match:** export the instance list (position, yaw, scale, species) as CSV, JSON or a data table.
- **Close match:** PCG re-scatters from the density maps.

### Proposed nodes
- **Suitability:** per layer or preset, with world-unit parameters.
- **TreeLine:** treeline height, aspect shift and krummholz band.
- **Competition:** N maps in priority order with crown radii.
- **Scatter:** spacing, clustering, scale range, maximum count, seed. Outputs the instance list and a preview.
- **Export:** density maps plus instances.

### Encoding
- One 16-bit greyscale PNG or R16 file per layer, at 1–2× the heightmap resolution.
- Linear (not sRGB), no mipmaps.
- A JSON sidecar with layer names, world size, origin, max height and Z scale.

### Sources
UE PCG Biome Core and Sample docs; PCG node reference (Self Pruning); Körner (treeline); Bridson 2007; Scatter5 docs; World Creator filters docs.

## Terrain tools (tech-artist persona)

### Open source
- **Hesiod** (GPL, reference only): built on the HighMap library, disk cache.
- **Kosmos** (Rust + WebGPU): every node is a compute shader. Early-stage, but our closest peer.
- **Terrain3D** (MIT, Godot): a renderer, not a generator. Up to 65 km, clipmap LODs, foliage instancing. It takes a 16-bit heightmap plus splat maps.
- **Fastscape** (Braun & Willett, implicit O(n)): the same family as Tír's stream-power erosion.

### Commercial
- **Gaea:**
  - .NET SIMD, with the GPU used for erosion (Erosion 2 is GPU and up to 10× faster).
  - Tiled builds, either split or tiled with blending.
  - Data maps (flow, sediment, wear) drive masks and colour.
  - Primitives, then Landscapes, then Surfaces, with multi-scale erosion. Tír's GAEA-PLAN already copies this.
- **World Machine:** device graph, tiled builds with a margin and edge blend, CPU, robust.
- **World Creator:** a GPU filter stack, real-time erosion, biomes (filters + materials + palette), bridges to Unreal and other engines.
- **Houdini:** Heightfield Erode, multi-pass at several scales with different masks; Houdini Engine has a 16-bit conversion loss into Unreal.
- **Instant Terra:** CPU+GPU graph, erosion not aligned to the world axes, multi-scale, Python and GPU script nodes, very large terrains.

### Where Tír stands
- **Ahead:**
  - a live two-way Unreal bridge;
  - Replay and the construction log;
  - offline and free;
  - CPU reference with GPU parity and determinism.
- **Behind:**
  - realism close up;
  - tiled builds beyond 8K;
  - biomes and foliage;
  - erosion look.

### Recommended order
1. Finish the structural pass, gated on the 4K close-up scorecard.
2. Expose erosion data-map outputs: flow, sediment, wear, deposition.
3. Auto-material from data maps, so weightmaps come out right.
4. Biomes and foliage, as density maps sent to Unreal PCG.
5. Region and tiled builds with a margin.
6. Real-time low-resolution erosion preview, then bake.
7. One-click Recipes that look good.

### Anti-patterns
- Chasing feature count.
- Hard shapes plus a single erosion pass.
- Pixel or iteration parameters.
- Screen-space nodes that break tiling.
- 16-bit precision loss on export.
- GPL code.
- Trademarked names.
