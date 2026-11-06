# Dunes: how the Dunes node grows sand

Why it changed (5 Nov 2026): the owner judged the dune Scenes "still not natural looking"
next to top-down aerial photographs of dune fields. The old node drew dunes as a function of
world position: a sawtooth profile along warped, noise-shifted lines. From above that read as
combed stripes with even spacing, pinwheel "stars", and no bare ground between the dunes.

## What real dune fields look like from above

- **Profile.** A gentle windward (stoss) back, about 5–15°, a sharp brink, and a lee slip face
  at the angle of repose of dry sand, 32–34°.
- **Pattern.** Crests are sinuous. They fork (Y-junctions), end, merge and change spacing; none
  of this is periodic. The defects move and interact: Kocurek & Ewing (2005), Ewing & Kocurek
  (2010), "Aeolian dune interactions and dune-field pattern formation".
- **Form follows wind and sand supply** (Wasson & Hyde 1983):
  - **Barchans:** crescents with horns pointing downwind, on bare ground, where sand is scarce.
  - **Transverse and barchanoid ridges:** where sand is plentiful.
  - **Linear (seif) ridges:** along the resultant of two winds that diverge by more than 90°
    (Rubin & Hunter 1987).
  - **Star dunes:** where winds come from all round.
- **Interdune flats** are firmer and often darker, and are vegetated or wet near coasts.

## Methods considered

| Method | Look | Cost | Notes |
|---|---|---|---|
| Procedural (the old node) | Combed, periodic | Instant | No defect dynamics; the profile is a drawing. |
| Werner (1995) cellular slab model, *Geology* 23(12) | Barchans, transverse ridges with defects, linear and star dunes all emerge | One grid pass per step | Three rules: wind-driven slab hops, a 15° wind shadow, avalanching at the angle of repose. Implemented from the paper. |
| Paris et al. (2019), "Desertscape Simulation", *Computer Graphics Forum* 38(7) | Werner at terrain scale, with bedrock, vegetation and a wind field | GPU, minutes | Shows that the slab model scales to landscapes. |
| Pelletier (2009), *JGR* 114 | Physically based flow over dunes | Slow (a flow solve per step) | Too slow for a node at 2048. |
| Momiji et al. (2000), *ESPL* 25 | Werner with wind speed-up over high sand | Like Werner | Tried. Even a small speed-up starved the slip faces, so it was dropped. |

**Chosen: Werner's slab model** on a grid aligned with the mean wind (Paris et al. take the same
approach at terrain scale). Werner's own values are kept:

- deposition chance 0.6 on sand and 0.4 on bare ground;
- a hop of 5 cells;
- a 15° shadow;
- avalanching at three slabs a cell, which is 33°.

All the code is written from the papers. No GPL code is used.

## How Tír runs it

- **Grid and seeding.** The grid is anchored to world coordinates and laid out along the mean
  wind. Its cell size comes from the dune spacing only: 40 cells a spacing, or 80 for barchans,
  whose horns need about 30 cells across. Previews and builds therefore simulate the same sand
  and only sample it differently.
- **Wrapping.** The grid wraps at its edges, so there is no seam. Above 1024 cells a side it
  repeats a patch instead of coarsening past 24 (barchans: 56) cells a spacing.
- **Slab thickness.** Each slab is about 1/14 of the dune height. On a coarse grid it is
  thinner than Werner's third of a repose rise, so small dunes stay smooth.
- **Determinism.** Each random choice hashes the cell's world index, the step and the seed.
  The hashes are nested: XOR-combined hashes drew a straight artefact line on one seed. Slabs
  move as integer counts, and avalanching gathers what each neighbour sends, so the result is
  byte-identical on any number of threads.
- **Wind regimes per form:**
  - **Transverse:** one wind, plenty of sand.
  - **Barchan:** one wind, scarce sand in patches.
  - **Linear:** two winds alternating at ±65°.
  - **Star:** four winds 90° apart, shifting every 3 steps, over tall mounds of sand.

  *Wind variability* swings each wind by up to that many degrees. It replaces the old 0–1
  Sinuosity (migration: 5° + 50° × sinuosity).
- **Grainfall.** A grain carried over a brink drops at the first lee cell it crosses, not where
  its hop ends, so sand piles at the top of the lee and avalanches into a face at repose.
  Without it the shadow-zone deposits spread the lee into a 20–25° apron.
- **Run length.** 320 steps, about three turnovers of a dune's sand. A lift carries a third
  of a repose rise whatever the slab thickness, so thin slabs mature as fast.
- **Sand supply** (metres of mean sand depth; 0 = the form's own) sets how much sand there is.
- **Output.**
  - Piles under 0.15 spacing across or 0.5 m high are levelled away.
  - The slabs' roughness is diffused along the crest lines only (across the wind for
    transverse dunes and barchans, along it for linear ones), so the profile across a crest
    keeps its shape.
  - The land is sampled with a cubic B-spline, which rounds the brinks. Each brink is found
    on the grid where its face starts, looking down each wind of the regime along its true
    direction, and rebuilt at the output's resolution: the windward slope and a 33° face meet
    in a sharp edge, their heights and distances interpolated between cells so the edge follows
    the crest smoothly, one or two output cells wide at any resolution. Brink positions are
    averaged along the crest so they do not step cell by cell.
  - Any face over 33° (one oblique to the grid) is laid back.
- **Scenes.** The dune Scenes wire the summed dune height (over 1 m) into Surface Colour's
  bare-sand mask, so slip faces are painted as sand rather than as scree and rock. The Erg's
  small dunes get 6 m of sand supply and no blur, so they form a coherent field of ridgelets.

## Known limits

- Windward backs average about 16° on small transverse dunes, at the steep end of real ones,
  and some windward toes on bare ground stand steeper still.
- Star dunes' faces still show faint cell-sized striations where four winds rebuild
  overlapping faces.
- Large extents of small dunes repeat a patch of 1024 cells.
- Coastal foredunes and blowouts need vegetation (Baas 2002, the DECAL model), which is not in
  the model yet. The Coastal Dunes Scene masks a transverse field to its dune belt.
- Tiles do not agree: the simulation domain is the cook's extent, as for every other
  simulation node.