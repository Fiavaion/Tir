# Look round 6: plan from the owner's review (11 Nov 2026)

The owner reviewed round 5 on the review page. Owner mean: **3.21** (29 graded), up from 2.53. The strict AI grade was 2.22, so the AI grader is now harsher than the owner.

## What the owner said, in short

- **Dunes are broken.** "All the dunes need work, the way you are approaching the sand is not working and needs to be reworked completely, something is broken with these, there is no natural look to any of them."
  - Grades: Erg 2, Seif 2, Star 2, Coastal Dunes 1.
  - This is a full rethink, not tuning.
- **"The ref images look more detailed"** on 12 Scenes:
  - Appalachian, Drawn River, Karst, River Gorge, Rolling Farmland, Shield, Wadi;
  - Caldera, Chalk Cliffs, Meteor, Glacial Trough, Monument ("more detail").
  - The renders lack fine detail at the scale a photo shows it.
- **Noise-driven cover looks CG:**
  - Mountain Lakes grass placed by random noise;
  - Estuary Marsh beige random noise;
  - River Gorge dark green noisy at the edges;
  - Terraced Hills random variation;
  - Table Mountain green unnatural.
- **Specific:**
  - Shield Volcano Coast: a straight line at the bottom right of the frame.
  - Tundra Lakes: rejected.
  - Salt Flat Ranges texture: match the Death Valley aerial and tool1.jpg.
  - Meteor Crater: match the USGS oblique photo.
  - River Delta "still looks off": get more detailed references.
  - Scottish Glen: hard to judge at 720p, the owner will check it in the app.
- **Approved:** Alpine Massif (5), Icecap Nunataks, Crater Field (5).

## Owner verdicts

| Scene | Verdict | Owner | Comment (condensed) |
|---|---|---|---|
| Coastal Dunes | needs work | 1 | (dunes broken) |
| Erg Sand Sea | needs work | 2 | (dunes broken) |
| Seif Corridors | needs work | 2 | (dunes broken) |
| Star Dune Field | needs work | 2 | (dunes broken) |
| Drawn River | needs work | 2 | refs more detailed |
| Table Mountain | needs work | 2 | green unnatural, nothing like refs |
| Dolomite Towers | needs work | 2 | |
| Hoodoo Badlands | needs work | 2 | |
| Tundra Lakes | reject | – | |
| Karst Towers | needs work | 3 | refs more detailed |
| River Gorge | – | 3 | refs more detailed; dark green noisy at edges |
| Wadi Canyon | – | 3 | refs more detailed |
| Meteor Crater | needs work | 3 | match USGS oblique |
| Salt Flat Ranges | needs work | 3 | texture; Death Valley aerial, tool1 |
| Terraced Hills | needs work | 3 | too CG, random variation |
| Estuary Marsh | – | 3 | beige random noise CG |
| Mountain Lakes | needs work | 3 | grass by random noise |
| Shield Volcano Coast | – | – | refs more detailed; straight line bottom right |
| Atoll Lagoon | needs work | 4 | |
| Monument Buttes | needs work | 4 | getting there, more detail |
| Rainforest Hills | needs work | 4 | |
| River Delta | needs work | 4 | still off; more detailed refs |
| Appalachian Folds | needs work | 4 | refs more detailed |
| Rolling Farmland | needs work | 4 | refs more detailed |
| Caldera | needs work | 4 | refs more detailed |
| Chalk Sea Cliffs | needs work | 4 | refs more detailed |
| Scottish Glen | needs work | 4 | check in app |
| Guided Range | needs work | 4 | right direction |
| Glacial Trough | needs work | 4 | refs more detailed |
| Alpine Massif | approve | 5 | |
| Crater Field | approve | 5 | |
| Icecap Nunataks | approve | – | |

**Do not regress:** every Scene graded 4 or 5 and the three approved ones. Each wave re-renders and compares them before merge.

## Waves

**Wave A (parallel, disjoint files, worktrees)**
1. **Dunes from first principles** (`simulate/aeolian.rs`, the four dune specs, the sand part of `colour.rs` only):
   - diagnose what is broken (shape, slip faces, shading, colour, scale);
   - rebuild the approach from references;
   - prove it on close and far renders.
2. **Cover from the land, not noise** (`colour.rs` outside sand):
   - alpine and temperate grass, marsh and terrace cover placed by landform, wetness and exposure;
   - no dithered edges;
   - Table Mountain fynbos instead of green.
3. **Detail you can see** (`tir-viewport` shader and snapshot path):
   - find why photos read more detailed (resolution, normals, sub-cell detail, colour frequency);
   - add detail that holds at 720p.

**Wave B:**
- Tundra Lakes rebuild;
- Salt Flat texture;
- Meteor Crater oblique;
- Shield straight line;
- River Delta with new references;
- Dolomite and Hoodoo.

**Wave C:** re-render, strict re-grade, review page, phase gate, STATUS.
