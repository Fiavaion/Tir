# Gaea 2.0 → 3.0: Features, Optimisations & Functionality

Nov 2, 2026 · @Mark Jones

Gaea has gone from a rewritten engine (2.0, August 2024) through four feature releases to 3.0, now in Early Access. The current production build is 2.3.1.0; 2.4 and 3.0 have not shipped publicly as of this date.

- **2.0** rewrote the engine for large speed gains, added GPU (XPU) processing and Erosion 2 (up to 10x faster), and introduced the Primitives + Landscapes + Surfaces workflow.
- **2.1 and 2.2** made it production-solid: Build Regions, a mesh workflow, Variables and Expressions, Selective Precipitation erosion, glacier and snowfield simulation, and large memory and cache optimisations.
- **2.3** added Macros and 16K baking. **2.4** is meant to bring God Mode for large worlds.
- **3.0** adds world-space terrain, sand, snow and river physics, vector drawing, a custom 8K viewport, up to 20% faster builds, USD, a C# SDK and plugins for Blender, Maya, 3ds Max and Unity.

## Release timeline

| Date | Version | Status | Headline |
| --- | --- | --- | --- |
| Est. Oct 2026 or later | 3.0 | Early Access since summer 2026; Public Beta pending | World Space, new sims, custom viewport, USD, SDK |
| Not yet released | 2.4 | Planned (originally Q1 2026) | God Mode Phase 1, network rendering |
| 30 Sep 2026 | 2.3.1.0 | Released | Current production build |
| 20 May 2026 | 2.3 | Released | Macros, 16K baking, CUDA 12.8 / HIP 6.4 |
| 24 Dec 2025 | 2.2.7 | Released | Stability release |
| 24 Nov 2025 | 3.0 announced | Pre-order opens | CyberWeek Early Access offer |
| 14 Jul 2025 | 2.2 | Released | Erosion\_2 Selective Precipitation, Glacier, Snowfield |
| 11 Feb 2025 | 2.1 | Public preview, then production | Build Regions, mesh workflow, 9 new nodes |
| 1 Aug 2024 | 2.0 | Released | Engine rewrite, XPU, Erosion 2 |

## Gaea 2.0 (1 August 2024)

2.0 was a ground-up rewrite of Gaea's engine and core, released as production-ready on 1 August 2024 after a public beta from 19 June ([release post](https://blog.quadspinner.com/gaea-2-0-now-available/), [CG Channel](https://www.cgchannel.com/2024/08/quadspinner-releases-gaea-2-0/)). QuadSpinner claimed overall performance gains of "several magnitudes".

**Engine and optimisation**

- Rewritten core in .NET using SIMD+SPMD processing and custom memory management ([technical deep dive](https://blog.quadspinner.com/terrain-app1/)).
- **XPU processing:** key nodes GPU-enabled, with CPU fallback.
- **Erosion 2:** a new algorithm alongside Erosion 1. It is up to 10x faster, reaches shapes Erosion 1 could not, and better preserves the original terrain character. It became GPU-accelerated in the first general release.

**New workflow**

- **Primitives + Landscapes + Surfaces** replaced Gaea 1's Primitive + LookDev. Surface nodes apply smaller-scale erosion to parts of a terrain after generation, making design multi-stage and multi-scale.
- Redesigned node graph with **node modifiers**, so lighter graphs can produce the same terrain.
- **Hybrid Builds**, the precursor to Regions and God Mode.
- New Undo and Recovery tools.
- **ColorErosion**, a rebuilt **Mixer**, and the **Aperture** node.
- Launch nodes included Snow 2.0 with directional melt, Snow Dusting, Contours, Cartography and TileInput.

**Bridges at launch:** Gaea2Unreal for UE5, and Gaea2Houdini via SideFX Labs.

**Deferred items:** Macros and God Mode were shown in the 2.0 preview but slipped. Macros landed in 2.3; God Mode moved to 2.4.

## Gaea 2.1 (preview 11 February 2025) and 2.1.1

2.1 focused on stability and pipeline: Build Regions, a mesh workflow overhaul, nine new nodes and 100+ fixes ([2.1 preview post](https://blog.quadspinner.com/gaea-2-1-preview/)). It entered public preview in February 2025 and was later declared production-ready. Files saved in 2.1 do not open in 2.0.

**Headline features**

- **Build Regions:** isolate part of a terrain and build it at an arbitrary, higher resolution; Build Profiles save settings per scope.
- **Mesh workflow overhaul:** import meshes as heightfields and export heightfields as meshes, with FBX, glTF and other formats.
- **Turntable Animator**, Sky Editor image overlays and custom overlays.
- **Readout Data View** panel for per-node stats; 2D viewport RGB pixel readout and measurement tools.
- **Batch Build and Mutations**; Build Swarm UI overhauled for Windows Terminal and Command Prompt; build logs saved to the build folder.
- Tangent-space normals; more accurate viewport display of sub-pixel micro-detail.

**New nodes:** AB Compare, Lichtenberg (branching flow patterns), Object (3D import), Transform3D, WaterColor, Loop, MathX, Uplift (primitive), MeshWarp.

**Node upgrades:** Sediments overhauled for physically accurate multi-pass sedimentation; Weathering rewritten; Synth gains manual gradient synthesis; Curve gains Fit to Curve; Bomber gains Grid and Jitter; Mesher reduces sharp artifacts.

**2.1.1 power-user features** ([post](https://blog.quadspinner.com/advanced-features-variables-compute-and-expressions/)): Variables, Compute and Expressions let a project be driven parametrically. This is the system the 2.2 Var node and the Houdini TOR Processor build on.

## Gaea 2.2 (14 July 2025)

2.2 was QuadSpinner's biggest 2.x update: a reworked Erosion\_2, new ice and snow nodes, 10 new nodes, 20+ node upgrades and 150+ fixes ([release post](https://blog.quadspinner.com/gaea-2-2-released/)). It also laid the groundwork for the Houdini TOR Processor and later bridges.

**Simulation and terrain**

- **Erosion\_2 Selective Precipitation:** ported from Gaea 1 Classic Erosion to the GPU algorithm. Orographic controls (rain shadows, slope and altitude limits) or a mask drive where rain falls. Adds Direction Bias and more deterministic output.
- **Glacier:** turns snow or custom input into thick ice sheets with grooved, fluvial or substructure surfaces.
- **Snowfield:** cascaded snow simulation for heavy snowfall on large peaks, layering old and new snow.
- **Trees + Shrubs:** Trees overhauled to match Gaea 1 Arboreal; layered biotopes that respond to freshwater data.
- **Crater** can place single craters with a viewport gizmo; Craterfield gets a performance boost.
- **New nodes:** BlobRemover, Distress, Glacier, IceFloe, Shape, Scree, Snowfield, Var, Shrubs, Heal (from Gaea 1).
- **Node updates:** ThermalShaper rewritten for faster GPU execution; Debris gets a Scale control; Sediments gets a Fine mode; Mixer accepts Height/Slope inputs; MeshWarp renamed TextureBaker.

**Workflow**

- Examples Browser with 60 curated production setups.
- Regions with independent resolutions; colourised mask previews; double-key render-mode shortcuts.
- CLI gains `--silent`, build path and resolution switches, plus **SwarmHost** middleware for building custom bridges.
- Floating licences support offline Fortress Server deployments.

**Optimisations**

- Cache/Bake/Freeze rewritten for reliability and speed.
- Better memory handling for 8K and 16K builds, aggressive memory recovery above 4K, and Smart Cache offloading unused cache to disk.
- Faster render modes with fewer memory allocations; faster undo stack.
- Baked-data loading makes better use of SSDs.

**Bridges:** Gaea2Unreal (open source) updated for UE 5.6; Gaea2Houdini rewritten, shipping in SideFX Labs from August 2025 with 180+ Gaea nodes available as Houdini nodes ([Gaea2Houdini post](https://blog.quadspinner.com/gaea2houdini-now-available/)).

**Breaking changes:** Trees, Cellular3D, Debris and ThermalShaper may not match 2.1 output. 2.2.7 (24 December 2025) was a stability-focused point release ([2.2.7 post](https://blog.quadspinner.com/gaea-2-2-7-christmas-release/)).

## Gaea 2.3 (20 May 2026)

2.3 added Macros, 16K baking and better Region support, plus backported stability fixes from the 3.0 engine ([release post](https://blog.quadspinner.com/gaea-2-3-now-available/)). 2.2 projects should move across without issues.

**New features**

- **Macros:** package a whole graph as one reusable node and choose which parameters to expose ([macro docs](https://docs.gaea.app/developers/extensibility/macros/)).
- **16K baking** (16,384 × 16,384 px), with a warning before 16K builds.
- **Lake** gets a fast Simple mode and depth-focused preview colours.
- **ColorThreshold** node for masks from colour values.
- New 2D viewport gizmos (3D gizmos can be turned off); Swap in Compare; progress dialog for Bake, Export and Cache.
- Command to create Bridge or Macro connector nodes; Input/Output variables can be optional for bridges.

**Node improvements:** Erosion2 adds Extra Deposits and a No Erosion mode; Median gets an Advanced 2 mode; Debris gets a removal input; Snowfield gets experimental Taper; texture nodes use new Slope code.

**Optimisations and platform**

- Faster viewport rendering during Draw, Transform and other interactive operations.
- Caching reworked for stability around baked data; tiled-build fixes.
- Some VRAM usage reduced.
- CUDA 12.8 and HIP 6.4; expanded AMD support including Radeon RX 9070/9060 series, Radeon AI PRO R9700 and Ryzen AI Max APUs.
- Security fixes for advisories GHSA-6hjr-v6g4-3fm8 and GHSA-98cp-rj9f-6v5g.
- Gaea2Houdini: Create Bridge command and diagnostics checks.

## Gaea 2.4 (not yet released)

2.4 is the last planned 2.x release, and as of 2 November 2026 it has not shipped publicly. The most recent public build is 2.3.1.0, posted 30 September 2026 ([Gaea forum releases](https://talk.gaea.app/c/official/releases/12)).

- **Planned scope:** God Mode Phase 1 for very large worlds, plus network rendering. It was originally slated for Q1 2026 ([QuadSpinner roadmap](https://quadspinner.com/Gaea/Roadmap)).
- **June 2026 status:** God Mode was described as a few weeks away, with Bleeding Edge builds to come on the forums. More XPU optimisations from the 3.0 engine are to be backported ([3.0 development update](https://blog.quadspinner.com/gaea-3-0-development-update/)).
- **Relationship to 3.0:** God Mode in 2.4 and 3.0 will be very similar. Gaea 3.0's codebase is built on the 2.4 framework, and 3.1 and 3.2 are slated to add major God Mode tools.

Open question: whether 2.4 still ships as a separate release, or is absorbed into 3.0 now that 3.0 Early Access is running.

## Gaea 3.0 (Early Access; official release estimated October 2026)

3.0 rebuilds the engine, viewport and graph on top of the 2.4 codebase, and adds world-scale terrain, new physics simulations and a proper pipeline layer ([Gaea 3 page](https://quadspinner.com/Gaea3), [now-in-development post](https://blog.quadspinner.com/gaea-3-0-now-in-development/)). It was announced in November 2025.

**Status:** Early Access opened in summer 2026 for CyberWeek 2025 pre-orderers ([EA preview video](https://www.youtube.com/watch?v=je5x9gXE7mA)). A Public Beta is due closer to release, estimated for October 2026. No production release has been announced as of 2 November 2026. QuadSpinner says it will not call 3.0 production-ready until the community agrees ([What happens to Gaea 2.0?](https://blog.quadspinner.com/what-happens-to-gaea-2-0/)).

### Engine and performance

- **TOR Engine 3.0:** a rework of internal terrain handling that underpins world space and the new physics systems.
- **Swarm + SCV build engine:** up to 20% faster processing from an updated tech stack. The portable SCV (Standalone Construction Vehicle) engine allows faster builds and simpler custom pipeline bridges ([3.0 development update](https://blog.quadspinner.com/gaea-3-0-development-update/)).
- **Custom viewport** replacing Unity: 8K previews at high framerates, 16K experimental, plus terrain clipping in viewport and mesh export.
- **Graph core rewrite:** about 50% of the graph overhauled for responsiveness and fewer errors.
- **Progressive Previews:** a near-instant low-resolution preview that refines as you work.
- **Mixer 3.0:** colour generators (SatMaps, Synth) live inside Mixer. QuadSpinner's example cuts a 15-node setup from 3.8 GB of RAM to under 1 GB.
- 125+ improvements across UI, search and customisation.

### Terrain tools

- **World Space:** terrains are no longer one square tile; new and reworked world-space nodes build infinite worlds on God Mode (Professional and Enterprise only).
- **Vector Tools:** precise drawing of shapes, envelopes, rivers, lakes and roads.
- **Draw Tools 3.0:** vector and brush modes combined, with a transparent reference-image overlay.
- **New primitives** (including a Mountain primitive) and **new surfaces** for non-sedimentary terrain and meltwater streams.
- **2.7D / Triplanar Displacement:** detail beyond strict 2.5D, still exportable as standard heightfields.

### Simulations

- **Sand:** a wind-driven aeolian solver from fine ripples to dunes several kilometres across.
- **Snow:** a new physics engine for advanced snow tools.
- **Rivers:** draw a guide; the solver generates realistic meanders and a meander history.
- **Thermal Erosion:** a new model for more natural patterns and better sediment transport.
- **EcoSystems:** layered Trees and Shrubs interacting with water, sand, snow and multiple Dead Zones; exportable as masks, point clouds or data.

### Rendering and colour

- **Renderer 3.0:** a large-scale GI model for 2.5D terrain that bakes or exports very fine GI detail.
- **OCIO colour management:** ACES and LUTs (Professional and Enterprise only).
- **Mask visualisation:** overlay several masks at once; micro-data mode shows very subtle values.

### Workflow and UI

- Command Bar for commands, node search, portals, variables and preferences.
- Context-sensitive toolbar; customisable and Compact UI; HUD mode for dual monitors.
- Start screen with templates and file search.
- Localised into Chinese (Simplified), French, German, Japanese, Korean and Spanish.
- **Built-in versioning** in the `.terrain` format, with multiple terrains and versions per file (Professional and Enterprise only).
- **Build Stack** to save, compare and switch build configurations (Professional and Enterprise only).

### Pipeline and extensibility

- **USD** import and export, preserving heightmaps and masks (Professional and Enterprise only).
- **Gaea SDK** in C# for custom nodes and tools on CPU and GPU, with C++ for custom solvers (Professional and Enterprise only).
- **Snap-Ins:** extensions that hook into a node's internal data mid-algorithm, unlike post-process modifiers.
- **New plugins** for 3ds Max, Blender, Maya and Unity; upgraded Unreal and Houdini bridges.

### Compatibility

- Gaea 2 projects open in 3.0; files saved in 3.0 do not open in 2.x.
- Node versioning preserves legacy behaviour in migrated projects.
- 2.x and 3.0 install side by side; Gaea 2 is maintained through the end of 2027.

## Integrations, editions and hardware

Pricing and licensing have stayed the same from 2.0 to 3.0: perpetual licences, no subscription, and Gaea 3 is free with Gaea 2 purchases ([Gaea 3 FAQ](https://quadspinner.com/Gaea3)).

| Edition | Price (USD) | Resolution cap | Notes |
| --- | --- | --- | --- |
| Community | Free | 1K export | Non-commercial; most key tools |
| Indie | $99 | 8K | For earnings under $100,000 a year |
| Professional | $199 | 256K | Unlocks USD, SDK, versioning, OCIO, Build Stack and World Space in 3.0 |
| Enterprise | $299 | 256K | As Professional; floating licences available |

Prices from [CG Channel's 2.0 coverage](https://www.cgchannel.com/2024/08/quadspinner-releases-gaea-2-0/); check the [order page](https://quadspinner.com/Order) for current figures. Existing users get a 30% loyalty discount on eligible upgrades.

**Bridges by version**

| Version | Unreal | Houdini | Other |
| --- | --- | --- | --- |
| 2.0 | Gaea2Unreal (UE5) | Gaea2Houdini via SideFX Labs | — |
| 2.2 | Open source, UE 5.6 | Rewritten; 180+ nodes as Houdini nodes; SwarmHost for custom bridges | — |
| 2.3 | — | Create Bridge command, diagnostics | — |
| 3.0 | Upgraded | Upgraded | New 3ds Max, Blender, Maya, Unity plugins; USD; C# SDK |

**Hardware (Gaea 3)**

|  | Minimum | Recommended |
| --- | --- | --- |
| OS | Windows 10 1803 | Windows 11 23H2 |
| CPU | Core i5-4200H / FX-8370 (AVX2 required) | Core i7-4770K / Ryzen 5 1500X |
| RAM | 16 GB | 32 GB; 64–128 GB for high-res |
| GPU | GTX 1080 / RX Vega 64 | RTX 3070 Ti / RX 6800 XT or better |
| Storage | 10 GB | 50 GB |

GPU compute needs CUDA 12.5+ or HIP 6.0+, with CPU fallback. 2.3 already ships CUDA 12.8 and HIP 6.4. Gaea remains Windows-only.

## Implications for NCAD labs and teaching

Stay on 2.3.1 for teaching this term, and pilot 3.0 on one or two machines once the Public Beta is out.

- **Golden image:** 3.0 installs side by side with 2.x, so both can sit in the image during the transition. Check every lab CPU supports AVX2 and GPU drivers meet CUDA 12.5+ (or HIP 6.0+).
- **RAM:** 16 GB is the floor. Student builds at 8K and above will want 32 GB or more.
- **File compatibility:** files saved in 3.0 will not open in 2.x. Students moving between lab machines need everyone on the same major version.
- **Edition matters:** USD, the SDK, versioning, OCIO, Build Stack and World Space are Professional/Enterprise only. Community and Indie seats won't get them. Ask QuadSpinner about their [education licensing](https://quadspinner.com/Order/Education).
- **Pipeline fit:** the new Blender and Maya plugins and USD support suit the Fine Art Media and Interaction workflows. Gaea2Unreal is open source, which helps Unreal Engine teaching.
- **Eiscir:** Gaea 3's World Space, Vector Tools for roads and rivers, and SDK set the bar for an open-source UE5 terrain tool. The open-source Gaea2Unreal plugin is a useful reference for the UE side.

## Sources

- [QuadSpinner – Coming in Gaea 3](https://quadspinner.com/Gaea3)
- [QuadSpinner Blog – Gaea 3.0 Development Update (4 Jun 2026)](https://blog.quadspinner.com/gaea-3-0-development-update/)
- [QuadSpinner Blog – Gaea 3.0 Now in Development (24 Nov 2025)](https://blog.quadspinner.com/gaea-3-0-now-in-development/)
- [QuadSpinner Blog – What happens to Gaea 2.0?](https://blog.quadspinner.com/what-happens-to-gaea-2-0/)
- [QuadSpinner Blog – Gaea 2.3 now available](https://blog.quadspinner.com/gaea-2-3-now-available/)
- [QuadSpinner Blog – Gaea 2.2 released!](https://blog.quadspinner.com/gaea-2-2-released/)
- [QuadSpinner Blog – Gaea 2.1 Preview](https://blog.quadspinner.com/gaea-2-1-preview/)
- [QuadSpinner Blog – Gaea 2.0 now available!](https://blog.quadspinner.com/gaea-2-0-now-available/)
- [CG Channel – QuadSpinner releases Gaea 2.0](https://www.cgchannel.com/2024/08/quadspinner-releases-gaea-2-0/)
- [CG Channel – QuadSpinner releases Gaea 2.3](https://www.cgchannel.com/2026/06/quadspinner-releases-gaea-2-3/)
- [CG Channel – QuadSpinner unveils Gaea 3.0](https://www.cgchannel.com/2025/12/quadspinner-unveils-gaea-3-0/)
- [Gaea Community – Releases](https://talk.gaea.app/c/official/releases/12)
- [Gaea 3.0 Early Access Preview (YouTube)](https://www.youtube.com/watch?v=je5x9gXE7mA)
