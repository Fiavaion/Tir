# Dunes: how the Dunes node shapes sand

Why it changed (7 Nov 2026, round 4): after three rounds of Werner's slab simulation the owner
judged the dune Scenes "a complete fail" next to aerial photographs. The simulation never
matured at Scene scale: the big dunes came out low and lumpy, and the small-dune layers the
Scenes added everywhere (a slab-simulated transverse layer with 6 m of sand on the Erg, blurred
slab barchans on the Seif and Star fields) pitted the whole surface. Colour was a pale, flat
off-white. A preview took 13–60 s. The node now draws each dune form from what real fields
look like, as a function of world position, and the Scenes and colours were rebuilt with it.

## What real dune fields look like from above

- **Profile.** A gentle windward (stoss) back, about 5–15°, convex near the top, a sharp brink,
  and a lee slip face at the angle of repose of dry sand, 32–34°. Under a low sun this gives a
  clear light/dark split.
- **Pattern.** Crests are long, continuous and sinuous, regularly spaced. They fork (Y-junctions),
  end and merge: the defects of Werner & Kocurek (1999, "Bedform spacing from defect dynamics",
  *Geology* 27) and Ewing & Kocurek (2010). Interdunes are smooth, not pitted. Small dunes sit on
  the backs of big ones, aligned with them.
- **Form follows wind and sand supply** (Wasson & Hyde 1983):
  - **Barchans:** crescents with horns pointing downwind, on bare ground, where sand is scarce.
  - **Transverse and crescentic ridges:** height about 1/15–1/20 of spacing for big ones.
  - **Linear (seif) ridges:** along the resultant of two winds more than 90° apart (Rubin &
    Hunter 1987), kilometres long with flat, often gravelly corridors.
  - **Star dunes:** pyramidal peaks with 3–5 sharp radiating arms, where winds come from all
    round.
  - **Parabolic dunes** (coasts, Hesp 2002): U shapes whose arms trail upwind, nose inland,
    round a blowout; vegetation holds the arms.
- **Colour.** Desert sand is warm ochre to orange-tan, darker and redder in troughs and on lee
  faces; interdune corridors darker where the floor shows. Coastal sand is paler beige;
  vegetation dull olive and grey-green, not bright green.

## Methods considered

| Method | Look | Cost | Notes |
|---|---|---|---|
| Procedural sawtooth (before 5 Nov) | Combed, periodic | Instant | No defects; pinwheel stars; no bare ground. |
| Werner (1995) slab model (5–6 Nov) | Right in a small box | 13–60 s a preview | At Scene scale it did not mature: low, lumpy dunes. Dropped. |
| Paris et al. (2019), *CGF* 38(7) | Werner at terrain scale | GPU, minutes | Too slow for a node. |
| **Shaped crest fields (now)** | Sharp brinks, sinuous crests, defects, every form | Under a second at 1024 | Each form drawn from field observations; avalanche pass at repose. |

## How Tír draws them

- **Profile.** Every dune uses one profile: a windward back of 9° mean slope (a cubic that
  leaves the brink at 0.6 of the mean and arrives flat at its toe) and a slip face at 33°.
- **Transverse.** Crest lines are the whole-number lines of a phase field along the wind.
  Low-frequency noise makes them wander and close up or spread apart; a folded term
  (|noise|) bows each segment into a crescent with cusps pointing downwind; pairs of phase
  dislocations (a winding of +1 and −1 a spacing or two apart across the wind, whole turns
  inside and faded out beyond) end one crest and fork its neighbours in Y-junctions. Brink
  heights vary along and between crests with *Variation*; crests taper to nothing at their ends.
- **Linear.** The same phase field across the wind. Each ridge is a triangle about eight times
  as wide as it is high: slightly concave flanks (about 19° under the crest, 14° on average)
  rising to one sharp crest that snakes gently. The top 30% of one flank is a 33° slip face,
  swapping sides gradually along the crest. Dislocation pairs along the wind, 3.5–7 spacings
  apart, make occasional Y-junctions.
- **Barchan.** One crescent per occupied cell of a jittered grid: brink bowed downwind into the
  horns (one a little longer), height falling towards them, about twelve times as wide as high.
- **Star.** A massive pyramid with concave flanks takes most of the footprint, and 3–5 arms
  rise out of it: unequal in length (0.45–1.35 spacings, so they reach and join neighbouring
  stars), curving and snaking, each a sharp crest with a slip face on one side and 26° then 13°
  flanks on the other.
- **Parabolic.** A U per occupied cell: half circle downwind (steep nose), arms 2–5 times the
  width trailing upwind as low rounded ridges, a shallow blowout floor inside; neighbours
  overlap and nest. The *Sand* output marks bare sand: noses and blowouts, patchy at their
  edges; arms and some whole dunes are grassed over. Sand supply raises density and bareness.
- **Wind variability** sets crest wander, the crescent folding and how many defects there are
  (and barchan/parabolic scatter, star arm curvature). It replaced the 0–1 Sinuosity
  (migration: 5° + 50° × sinuosity).
- **Area** (optional mask input) confines the dunes and the Sand mask.
- **Settling.** One avalanche pass lays back any face steeper than 33° where shapes meet.
- **Determinism and scale.** Everything is a pure function of world coordinates and the seed:
  previews and builds draw the same dunes, tiles join, and threads do not matter. A 4096 build
  of a dune Scene takes 12–22 s end to end on the development PC (Star Dune Field the slowest).

## Scenes

- **Erg Sand Sea:** big crescentic ridges (1.5 km, 110 m) with small transverse dunes multiplied
  by the big dunes' height and kept off their slip faces, so they climb the windward backs only.
- **Seif Corridors:** linear ridges 100 m high, 1.3 km apart; the corridors take Surface
  Colour's wear mask, so they show as darker gravel. (The small corridor barchans were removed:
  they read as specks.)
- **Star Dune Field:** star dunes, with small crescentic dunes only on the low sand between them
  (Area from a Height Select).
- **Coastal Dunes**, going inland: beach; a hummocky foredune ridge whose seaward face is bare;
  an open zone of hummocky bare sand; an active belt of dense parabolic dunes; older, sparser and
  greener parabolics inland. Bare sand is the maximum of the foredune face, the open zone's
  patches and both Dunes nodes' Sand outputs (each made a height with Layer With Mask, combined
  with Blend max, then a Normalize mask). The grass is mottled with brown patches (a noise mask
  into Wear) and darker in damp hollows (Curvature, valleys, into Flow). Colours from the new
  *coastal* biome: dull olive grass, beige sand.
- The Sand Sea Recipe matches the Erg Scene, less the slow undulation (a starter Recipe has at
  most eight nodes).
- Surface Colour's bare sand is now per biome (desert warm ochre, coastal pale beige) and turns
  darker and redder on slip faces and low ground.

## Known limits

- Seif Y-junctions come in pairs (one opening upwind, one downwind, a few kilometres apart);
  real ones mostly open upwind. Where the slip face swaps sides the flank changes shape over a
  few hundred metres, which shows faintly as panels from above.
- Coastal parabolic noses read a little flat-topped, and the open zone's bare sand is even in
  tone.
- The forms are drawn, not grown: no dune interactions or migration, and no dunes climbing
  terrain. Wire a mask into Area and add the result to the ground.
