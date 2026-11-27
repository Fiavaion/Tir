# Look round 7: plan from the owner's review (12 Nov 2026)

The owner reviewed round 6 on the review page. Verdicts: 18 approved, 7 needs work, 6 rejected, 1 with no verdict. Only six Scenes carry a grade this round, so there is no mean to compare with last round's 3.21. The five Scenes graded in both rounds did not move.

"Approve" does not mean finished. The owner: "there is always room for improvement". Approved Scenes must not get worse, and stay open to improvement in later rounds.

## What the owner said

| Scene | Verdict | Grade | Comment |
|---|---|---|---|
| Coastal Dunes | reject | – | |
| Erg Sand Sea | reject | – | |
| Seif Corridors | reject | – | |
| Star Dune Field | reject | – | |
| Drawn River | reject | – | |
| Hoodoo Badlands | reject | 2 | "Tool Gaea viewport - thats what I want, not this mess" |
| Tundra Lakes | needs work | 2 | |
| Dolomite Towers | needs work | – | "no texture at all on the sides of the dolomites" |
| Estuary Marsh | needs work | 3 | |
| Meteor Crater | needs work | 3 | "Photo USGS oblique photo and Photo Oblique aerial (wing at bottom) is what I want" |
| Mountain Lakes | needs work | 3 | "I see very little difference between this and the last try" |
| Salt Flat Ranges | needs work | 3 | |
| Rainforest Hills | needs work | – | |
| Icecap Nunataks | none | – | approved the round before; left alone |

Approved: Shield Volcano Coast, Table Mountain, Karst Towers, River Gorge, Terraced Hills, Wadi Canyon, Appalachian Folds, Atoll Lagoon, Caldera, Chalk Sea Cliffs, Glacial Trough, Guided Range, Monument Buttes, River Delta, Rolling Farmland, Scottish Glen, Alpine Massif, Crater Field.

## Slices (parallel, disjoint files, one worktree each with its own `target`)

| Slice | Who | Scenes | Files |
|---|---|---|---|
| Dunes | lead | Erg Sand Sea, Seif Corridors, Star Dune Field, Coastal Dunes | `simulate/aeolian.rs`, `simulate/sand_slabs.rs`, sand colour, four specs |
| Steep rock | implement agent (Opus) | Hoodoo Badlands, Dolomite Towers | `landforms.rs`, `geology.rs`, `crags.rs`, viewport steep-face shading, two specs |
| Reworks | implement agent (Opus) | Meteor Crater, Drawn River | `shapes.rs`, `craters.rs`, `path.rs`, two specs |
| Water and cover | implement agent (Sonnet) | Mountain Lakes, Tundra Lakes, Salt Flat Ranges, Estuary Marsh, Rainforest Hills | `colour.rs` outside sand, `thaw_lakes.rs`, `fans.rs`, five specs |

Rules for every slice:
- Change the method where the method failed (dunes, hoodoos); do not tune it again.
- A node change goes behind a new parameter whose default reproduces today's output, so the 18 approved Scenes do not change.
- Channel code is avoided; if it changes, river_guide runs before the gate.
- Targeted tests while editing; the lead runs the gate once at the end.

## Stop rule for dunes

This is the fourth attempt. If the owner still rejects the dune Scenes after this round, the starter set drops to one dune Scene or none rather than spending a fifth round.

## Close

Merge the slices, re-render all 32 Scenes, check the approved ones against round 6, strict re-grade, gate, review page, STATUS.
