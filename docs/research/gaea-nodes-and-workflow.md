# QuadSpinner Gaea 2: node taxonomy and workflow (research notes, 29 Oct 2026)

Source: the official Gaea 2 docs repository (github.com/QuadSpinner/Gaea2-Docs, `source/reference/nodes/<family>/<node>.md` and `.flubs/<Node>.json`) and docs.gaea.app. Reference only: no Gaea code or trademarks go into Tír's UI. Summarised by a research agent; node pages are thin, so port lists and recipes are partly inferred.

## Families and the most-used nodes
- **Primitive**: Noise, Perlin, Multifractal, Cellular, Voronoi, Gabor, Cracks, Gradient, Shape, Draw, File.
- **Terrain**: Mountain (Scale, Height, Style, Bulk), MountainRange, Ridge, Canyon (Style, Slot, Valley, Depth, Structural Warp), Island (draw a shape, Size, Chaos), Volcano (Height, Mouth, Bulk, Surface), DuneSea (Dune Type, Direction, Undulation, Sharpness), Rugged, Uplift, Plates, Slump, CraterField, Mountainside.
- **Modify**: Fold (early, before erosion), Warp, Shaper and ThermalShaper (lock the base shape), Transform, AutoLevel, Clamp, Curve, Blur, SlopeWarp, Origami, Aperture, Heal.
- **Surface**: Stratify (Spacing, Octaves, Intensity, Shape, Tilt, Direction), Shear, Sandstone (Passes, Spacing, Convexity, Tilt, Chipping), FractalTerraces, Terraces, Outcrops, Shatter, Craggy, Rockscape, Stones, Sand, Steps.
- **Simulate**: Erosion2 (Duration, Downcutting, Erosion Scale, Suspended Load, Bed Load, Coarse Sediments each with a discharge angle, Shape, Shape Sharpness, orographic rain; ports Out, Flow, Wear, Deposits), Erosion, Wizard, EasyErosion, Thermal2 (Angle, Anisotropy, Sediment Removal), Crumble, Rivers (Water, Width, Depth, Downcutting, River Valley Width, Headwaters mask; depth output), Anastomosis, Lake, Sea (Coastal Erosion, Shore), Snow (Duration, Intensity, Settle, Melt, Direction, Snow Line, Slip-off), Snowfield, Dusting, Glacier, IceFloe, Debris, Scree, Sediments, Hillify, Trees, Shrubs.
- **Derive**: FlowMap, Soil, RockMap, Occlusion, Curvature, Slope, Angle, Height, Peaks, Normals, TextureBase, Texturizer.
- **Colorize**: SatMap (1400+ satellite palettes), CLUTer, Synth, SuperColor, Weathering, ColorErosion, WaterColor, Splat/RGBMerge.
- **Utility / Output**: Combine, Mixer (15 layers, built-in masks), Mask, Accumulator, Route/Gate, Chokepoint, Var, Repeat, Seamless; Sunlight, Shade, AO, TextureBaker, Mesher, Unreal, Unity, Export, Cartography.

## Build order and idioms
1. Readable base form, low detail ("macro first, micro later"). Fold before erosion.
2. Erosion early enough to define identity; several Erosion2 passes with the largest Erosion Scale first; short durations rather than one long one; a Max-blend sediment pass with low downcutting locks the shape; Min-blend keeps exposed strata.
3. Surface nodes (strata, outcrops, roughness) after erosion.
4. Data maps (flow, wear, deposits, soil, slope, curvature, texture base) drive colour: SatMap through masks, Mixer layers, Weathering, ColorErosion last.
5. Suspended load travels far over gentle slopes (0–24°); bed load gives gravel and talus; coarse sediment gives scree and fans and only deposits on steep slopes (24°+).
6. Rivers can run early (carve a valley later erosion respects) or late (water). Low sedimentation gives well-defined drainage (badlands).
7. Plan width, height range and resolution first (4096 px over 4096 m is 1 m per sample).

## What makes the gallery photoreal, and where Tír stood on 29 Oct
| Gaea ingredient | Tír after this pass |
|---|---|
| Stratified cliffs (Stratify, Sandstone, Shear, Outcrops) | `strata` hardness into `erosion`; `plateau` caprock/apron profile |
| Talus aprons and fans (sediment tiers, Thermal2, Scree, Debris, Crumble) | erosion talus + deposition; no separate sediment classes yet |
| Rivers and lakes with depth (Rivers, Lake, Sea) | `rivers` (carve + water surface), `sea`; viewport draws water at its own height |
| Directional snow, melt, glaciers | snow line by height and slope only |
| Satellite palettes mixed by data maps | `surface_colour` per biome; no SatMap library |
| Sun shadow + ambient + AO | done in the viewport |
| Orographic rain shadow | not yet |

## Scene recipes (inferred)
- Badlands or mesa: badlands primitive or plates → Stratify/Sandstone → Erosion2 with low sediment → canyon cuts; then Thermal2/Scree, TextureBase into a red-orange SatMap, Weathering.
- Volcanic island: Volcano + Island → several Erosion2 passes, vegetation that respects dead flows → Sea coastal erosion → Rivers → SatMap by height and flow.
- Canyon: Canyon → Stratify, Shear, Erosion2 → Rivers. Dunes: DuneSea + Sand. Glacial: Mountain → Erosion2 → Glacier, Snowfield. Coast/archipelago: Island + Sea + Lake. Moor: Slump/Hillify → Erosion2 → Trees. Karst/craters: CraterField, Rugged, Shatter.
