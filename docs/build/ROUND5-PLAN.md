# Look round 5: plan from the owner's review (8 Nov 2026)

The owner reviewed all 32 Scenes on the review page (verdict, own grade, comment per Scene). Owner's mean grade: **2.53** (30 graded, two rejects ungraded); the AI graders said 2.75. The owner's ceiling today is about 2.5: **grade strictly; a Scene that reads as CG is a 2 at best.**

## What the owner said, in short

- **Fields are opt-in.** "We should have the ability to turn on fields if we want to or just leave [it] not spoiled by man." Fields hide the subject in Drawn River, Chalk Sea Cliffs, River Delta and River Gorge. Where fields stay on (Rolling Farmland, Terraced Hills), they must be irregular and detailed, not a brick texture.
- **Priorities on the shared problems:** high for smooth uniform surfaces, land cover ignoring landform, regular patterns, and cliffs without caprock and talus; medium for water and default light.
- **Rock texture can't be seen** on walls: Glacial Trough, Chalk Sea Cliffs, River Gorge, Caldera, Rainforest Hills, Dolomite Towers.
- **Monochrome** (one flat green or grey): Karst Towers, Rainforest Hills, Shield Volcano Coast.
- **CG giveaways:** parallel lines on every ridge (Guided Range), an "eraser" straight line through the reef (Atoll Lagoon), a texture stretched over the land (Hoodoo Badlands), a delta like an Illustrator stroke (River Delta), illustration-like dunes (Seif Corridors, Erg Sand Sea).
- **Do not regress:** Glacial Trough (5), Mountain Lakes (4), Estuary Marsh (4), Crater Field (4), Guided Range (4).
- **Requests:** Star Dune Field needs a way to scale the arms down. Shield Volcano Coast wants a curved (concave) caldera wall profile. Icecap Nunataks should read like the New Zealand Southern Alps snowfields (real photos of the Mt Cook and Southern Alps region as references).

## Owner verdicts

| Scene | Verdict | Owner | Graders now | Comment (condensed) |
|---|---|---|---|---|
| Monument Buttes | reject | 1 | 2 | nothing like the references |
| Atoll Lagoon | reject | 1 | 3 | straight eraser line across the reef |
| Erg Sand Sea | reject | – | 3 | not natural at all |
| Seif Corridors | reject | – | 3 | illustration; find more references and match |
| Rainforest Hills | – | 1 | 3 | flat green, no rock |
| River Delta | needs work | 1 | 3 | Illustrator stroke; fields? |
| Appalachian Folds | needs work | 2 | 2 | ridges CG; fields like brick |
| Drawn River | needs work | 2 | 2 | fields hide the river |
| Karst Towers | needs work | 2 | 3 | monochrome green, little detail |
| River Gorge | needs work | 2 | 3 | fields? no rock texture; gorge detail |
| Rolling Farmland | needs work | 2 | 3 | fields more random, more detail |
| Shield Volcano Coast | needs work | 2 | 3 | monochrome; curved caldera walls |
| Star Dune Field | needs work | 2 | 3 | far off; scale the arms down |
| Table Mountain | needs work | 2 | 3 | far from the references |
| Wadi Canyon | needs work | 2 | 3 | far from the references |
| Alpine Massif | needs work | 3 | 3 | far from the references |
| Caldera | needs work | 3 | 3 | grass and rock variation on walls and floor |
| Chalk Sea Cliffs | needs work | 3 | 3 | cliff texture not visible; fields again |
| Coastal Dunes | needs work | 3 | 3 | far from the references |
| Dolomite Towers | needs work | 3 | 2 | grass unnatural; walls need variation |
| Hoodoo Badlands | needs work | 3 | 2 | looks like a stretched texture |
| Icecap Nunataks | needs work | 3 | 3 | Southern Alps look |
| Meteor Crater | – | 3 | 3 | texture can improve |
| Salt Flat Ranges | needs work | 3 | 2 | better, far from the references |
| Scottish Glen | needs work | 3 | 3 | more detail |
| Terraced Hills | needs work | 3 | 3 | far from the references |
| Tundra Lakes | needs work | 3 | 3 | land needs more detail |
| Crater Field | needs work | 4 | 3 | room for improvement |
| Estuary Marsh | needs work | 4 | 2 | getting there |
| Guided Range | needs work | 4 | 3 | parallel lines on every ridge |
| Mountain Lakes | needs work | 4 | 2 | good; do not regress |
| Glacial Trough | needs work | 5 | 3 | like it; rock on the walls not visible |

## Waves

**Wave A (parallel, disjoint files, worktrees)**
1. **Fields opt-in and natural fields** (`colour.rs`, Scene specs): a Surface Colour "Fields" switch, off by default; on only in Rolling Farmland, Terraced Hills and Appalachian Folds. Parcels of varied size and shape that follow the land, with per-parcel tone and crop-row detail. Not a grid.
2. **Rock you can see** (new height-detail work in `modify.rs` or a new node, wall Scenes): crags, ledges, gullies and talus on steep faces at a scale that reads in the 1024 view; break up the parallel ridge lines in Guided Range.
3. **Rejected water shapes** (`simulate/channels.rs`, `rivers.rs`, Atoll and Delta specs): remove the straight reef cut in Atoll Lagoon; make the delta channels irregular (varying width, bars, splays, vegetated islands) rather than one smooth stroke.

**Wave B:** rock and vegetation colour variation (monochrome Scenes; Dolomite grass), Hoodoo stretched texture, Monument Buttes rebuilt from references, dunes (Erg, Seif, Star with an arm-scale control, Coastal) rebuilt from new references.

**Wave C:** Shield Volcano concave caldera walls, Icecap in a Southern Alps style, water and light (medium priority), then re-render, re-grade strictly and update the review page.

Every wave: the protected Scenes (Glacial Trough, Mountain Lakes, Estuary Marsh, Crater Field, Guided Range) are re-rendered and compared before merge.
