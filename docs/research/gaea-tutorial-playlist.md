# QuadSpinner Gaea tutorial playlist: what it teaches (research notes, 29 Oct 2026)

Playlist PLEimej2Avz9nHENniI_mEoMV5yS85CMjK, 21 videos; 14 transcripts read (auto-captions), 7 unavailable (YouTube rate limiting): the two Gaea2Unreal demos, Masked Area Effect, High Mountain, 6-minute Introduction, Deep Dive: Snowy Peaks, Repeat/Seamless/Bomber. Reference only.

## Core logic as taught
- Standard flow: primitive/shape → shaping (Shaper, Thermal Shaper, Warp, Transform) → Choke Point "base shape" → simulation (Erosion2, Thermal2, Rivers, Snow, Sediments) → Choke Point "final shape" → data (Slope, Flow, Soil, Trees, Texture Base) → colour (SatMap, Mixer, Color Erosion, Weathering, Dusting) → Export/LightX.
- Choke Point: a pass-through node used as a single reconnect point. "Underlay" shows one node's output under the current preview. Lock Preview (F) lets you tweak upstream while watching downstream.
- Layered erosion: several Erosion2 nodes at different Erosion Scales (valleys, then creeks). Locked-shape sediment pass: Erosion2 in Max blend, low downcutting, high bed load. Min blend keeps exposed strata.
- Every node has multiple outputs (Erosion2 four; Sandstone layers; Rivers depth; Thermal2 wear) reused as masks elsewhere; Portals carry them across the graph.
- Duration, Erosion Scale (largest gully size, world units), Downcutting, Seed and Resolution are the main dials. Work at 1–2K, switch to 4K for detail; high shape-control erosion changes between resolutions, so "bake" it.
- Modifiers: a per-node stack (mask by height, distortion, falloff, min/max mode) that is cheaper than a full reprocess.
- Blend modes: Max adds only (sediment, rock detail); Min preserves cliffs; Screen combines snow with colour.
- Engine: square 32-bit float heightfields, power-of-two sizes; C#/.NET with a Unity viewport; Map class with SPMD kernels and pooled buffers.

## Concrete chains mentioned
- Sandstone mesa: Slump → Erosion (high downcutting, low detail, large scale) → Fractal Terraces → Erosion → Sandstone (3 passes) → Erosion → Sandstone rotated 45°; sand from a Sediments output as an underlay mask.
- Volcano: Radial Gradient + Warp → Sandstone (high spacing, convexity, chaos) → Outcrops → Erosion → Shaper (masked to the top) → Erosion (zero downcutting, max duration, coarse sediments, Min mode) → Crater (off-centre) → Sandstone masked to the top → Erosion with orographic precipitation on the top 8% → Flow mask as precipitation into another Erosion (bed load and coarse, no downcutting) → Sediments → Graphic EQ. Texturing: two Texture Bases, dead soil / dull growth / rich growth in a Mixer, Color Erosion, a green-channel inversion as tree inhibitor, "dead flow" reused for lava; LightX with a high sun and soft shadows.
- Mountain range with rivers: Mountain Range → Erosion (long duration, coarse sediment at a low angle) → Thermal2 → Erosion (very high scale, lots of downcutting) → Rivers → Texture Base ×2 → SatMaps → Mixer → Color Erosion.
- Rolling hills: Voronoi (Manhattan) + Mountain Range through a blurred mask → Hydro Fix → Rivers (downcutting 0.2, headwaters 1000) → Shaper → Warp → Erosion2 (duration 5, downcutting 0.05, scale 250, bed load 0.5, angle 35) → Thermal2 → Rivers → Snow. Trees from a Flow mask inhibition.
- Highland: Mountain → Erosion2 (low duration, downcutting ~1, scale 1000, shape 0.5) → Shaper → Warp (max) → smaller Erosion2 → Erosion2 Max mode for debris; Perlin + Fractal Terraces under a slope mask for sedimentary detail; Dusting; Color Erosion; Screen-blended snow.
- Snowy peak: Erosion2 duration 25, downcutting 0.1, bed load 0.1, shape 0.6, detail scale 0.05, bake; Thermal2 for snow; Snowfield (6 cascades).
- Thermal2 + Erosion2 talus: Thermal2 wear output as the precipitation mask for an Erosion2 in Max mode with high bed load and coarse sediment.

## UI ideas worth taking
- Right-click and type to add nodes, learned suggestions (frequency, not AI), short-codes on Tab, comma-separated chains that create several nodes at once.
- Select nodes and press a key to combine them into a Mixer (first is the base, others masked layers).
- Lock preview, use-as-underlay, insert choke point, groups, notes, accumulators, a one-click engine export.
- Variables panel: one variable bound to many properties with expressions; driven from the command line.

## Pain points a competitor can do better
- Erosion2 is hard to control; small changes have big effects. Results differ between resolutions, so people bake.
- Full 4K reprocess takes about a minute. Mask edits reprocess whole nodes unless done as modifiers.
- Sediment strengths are not individually normalised. Precipitation masks block new rain but not downstream flow.
- Parameters are unitless scale numbers (250/500/1000), unlike Tír's metres, degrees and years.
- The Houdini bridge is file-based, licence-gated, power-of-two only.
