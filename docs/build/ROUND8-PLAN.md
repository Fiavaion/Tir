# Look round 8: plan (15 Nov 2026)

The owner asked for round 8 without leaving verdicts on the round 7 page, so this round is planned from the strict graders' notes and the owner's standing remarks: "there is always room for improvement", references are "more detailed" (said of 12 Scenes in round 6), noise-driven cover reads as computer-generated, and weak Scenes "reflect badly on the app in comparison to the other better quality scenes".

## Where the 28 Scenes stand

Strict grades (median of three graders, round 7 for the 9 reworked Scenes still shipped, round 6 for the rest): mean 2.39. Seventeen Scenes are at 2, eleven at 3, none at 4.

The graders' faults repeat across Scenes, so the round works on causes, not on Scenes one at a time:

1. **Ground cover is flat colour.** Forest has no canopy, grass is one green, plains look smeared. Named on Rainforest Hills, Dolomite Towers, Estuary Marsh, Table Mountain, Appalachian Folds, Karst Towers, Terraced Hills, River Gorge, Shield Volcano Coast.
2. **Rock repeats.** Grooves comb evenly, bands stripe evenly, pebbles speckle evenly. Named on Dolomite Towers, Hoodoo Badlands, Meteor Crater, Monument Buttes, Wadi Canyon.
3. **No air.** Photos fade to blue-grey with distance and hold mist in valleys; the renders are equally clear front to back.
4. **Shapes that are wrong on their own:** Meteor Crater (no raised rim, blobby bowl, no blocks of ejecta), Estuary Marsh (no creek network), Table Mountain's plain.

## Slices (parallel, disjoint files, one worktree each with its own `target`)

| Slice | Who | Work | Files |
|---|---|---|---|
| Cover | implement agent (Opus) | Forest canopy, grass and scrub that hold up at the review distance, in the viewport's surface detail and Surface Colour | `terrain.wgsl`, `colour.rs`, tir-viewport |
| Rock and crater | implement agent (Opus) | Meteor Crater rebuilt to the owner's two photos; uneven fracture in place of combed grooves and ruled bands (Dolomite Towers, Hoodoo Badlands) | `craters.rs`, `shapes.rs`, `landforms.rs`, `crags.rs`, `geology.rs`, three specs |
| Air and Scenes | lead | Distance haze and valley mist per Scene; Estuary Marsh creeks; Table Mountain's plain; the remaining grade 2 Scenes by their notes | scene specs, view settings |

Rules, as in round 7:
- A node change goes behind a new setting whose default reproduces today's output. A viewport change that touches every Scene is checked on all 28 before it is kept.
- No Scene may get worse: all 28 are re-rendered and compared with the baseline in `.scratch/r8before/` (res 2048, saved view), and the graders say "worse" or not for each.
- Channel code is avoided; if it changes, river_guide runs before the gate.
- Targeted tests while editing; the lead runs the gate once at the end.
- No new dune Scenes (owner, 14 Nov).

## Stop rule

A Scene that was rebuilt in round 7 and again here and still grades 2 from all three graders is put to the owner as a candidate for removal, as the dunes were.

## Close

Merge, re-render all 28, strict re-grade (three graders, every photo viewed), gate, review page, STATUS.
