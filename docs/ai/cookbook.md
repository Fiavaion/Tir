# Tír terrain cookbook

What works when building landscapes from Tír's nodes, learned by building the thirty shipped
Scenes and eleven Recipes and judging every one in the lit viewport. This file is compiled into
the assistant's prompt, so keep it dense and factual. Units are metres, degrees and years.

**Compass.** North is the top of the map: the top of the 2D view, the first row of an
exported heightmap, and Unreal's −Y once imported (east is +x, to the right). In a graph,
north is −y. Every direction setting is a compass bearing in degrees, clockwise from north:
0 north, 90 east, 180 south, 270 west (`direction` on dunes and thaw_lakes, `tilt_direction`
on strata, `bearing` on aspect, `sun_bearing` on hillshade and foliage_layer, `fin_bearing`
on hoodoos, the view's `sun_bearing`).

## The shape of every good graph

1. **Base shape, low detail.** One generator (fractal_noise, ridged_noise, cells, mountain,
   dome, ridge_line, plateau, dunes) plus at most a warp and a remap. Keep octaves at 4–6; fine
   detail added here is destroyed by erosion anyway.
2. **Drainage and relief.** `erosion` is what makes land read as real. Feed `strata` hardness
   into its second input for layered cliffs and benches. Erosion drains closed basins itself:
   their water runs out over the lowest sill (or the map edge) and cuts it down, and the
   slopes inside are eroded like any other. A basin a few hundred metres deep behind a long
   gentle river still needs a few hundred thousand years; a tilt or `dome` drains it sooner.
   To keep a basin (a crater, a caldera, a salt pan), keep the age short or flatten it after.
3. **Fine detail after erosion.** `blend add` a `fractal_noise` of height 4–8 m, scale 120–200
   m, octaves 4, after erosion and before rivers.
4. **Water, last.** `rivers` is the last node that changes the height: nothing that changes the
   ground (noise, blend, strata, erosion, terrace) goes between it and the output. Rivers lays
   its water on the ground it is given; change the ground afterwards and the water floats,
   sinks or runs uphill (the app shows a warning in the status bar). To cut canyons and still
   dress their walls, use a first `rivers` to cut, then strata/erosion, then a second `rivers`
   last for the water. `sea` floods below a level and merges the rivers' water (it does not
   change the height, so it may follow rivers). The viewport draws the last node with a
   `water` output, so the sea or rivers node must be in the graph even if the output node is
   elsewhere.
5. **Colour.** `surface_colour` takes height (in 0), erosion `flow` (out 1 → in 1) and
   `deposit` (out 3 → in 2). Set `sea_level` to the sea node's level so beaches appear and
   height bands are measured from the shore. `snow_line` 9000 means no snow.
6. **Light and camera.** Save a `[view]` (`sun_altitude`, `sun_bearing`, haze, camera) with
   the project. A low sun (16–24°) across the wind is what makes dunes read; mountains like 24–32°.

## Extents and heights that look right

| Landscape | Extent | Relief | Notes |
|---|---|---|---|
| Alpine range | 8–10 km | 1600–2600 m | ridged_noise scale ≈ 0.4 × extent, warp 450–600 at scale 2800–3500 |
| Alpine massif | 10 km | 2200 m + 1300 m dome | ridged_noise 2800 + `dome` radius 6500 so valleys drain outwards; erosion 500k, smoothing 0.1; no fill_sinks |
| River gorge | 9 km | uplands 650–1260 m, cut 200–550 m | a carved cutter (see gorge below), then fill_sinks → erosion → rivers min_area 2.5 |
| Coastal dunes | 3 km | 30–36 m dunes on a 40 m ramp | ridged_noise 420 m warped 200 at 650, masked to 0.5–15 m above sea; sand mask (see colour) |
| Rice terraces | 2 km | 460 m | fractal_noise scale 750, terrace step 9, sharpness 0.5–0.6, min_slope 6 |
| Rolling hills, farmland | 5–6 km | 200–300 m | fractal_noise scale 1500, warp 300, heavy smoothing (0.5), fields via variation 2 |
| Mesa / butte desert | 6 km | 300–450 m | cells or warped noise → height_select → plateau; strata 20–45 m thick |
| Canyon / wadi | 7–8 km | plateau 500–700 m, cut 90–260 m | rivers (cuts the gorge, fill 0.05) → strata → erosion → fine detail → a second rivers last (depth 3–4) for the water |
| Sand sea | 8–9 km | 100–260 m dunes | dunes wavelength 1500–1700; small barchans 320 m / 18 m on top |
| Delta, estuary, tundra | 8 km | 60–120 m | shallow slope_ramp + noise, erosion deposition 0.8–0.9, sea 2–5 m above floor |
| Island / atoll | 7–9 km | – | plane below sea + crater or dome; sea at 0 |
| Volcano | 7–9 km | 1300–1900 m | mountain sharpness 0.4–0.7 + crater + ridged ribs (amount 0.6–0.7) + warp |

## Node notes

- **seed** (every node that draws random numbers: fractal_noise, ridged_noise, billow, cells,
  warp, dunes, strata, erosion, rivers, flow_wetness, surface_colour): another whole number
  gives another version of the same landform with the same character. erosion's seed moves the
  gullies, not how much the land wears down; rivers' seed moves the course across flats and the
  bank wobble, not the river's size. Leave seeds alone unless asked for "another version" or
  "a different pattern"; the defaults reproduce the shipped Scenes and Recipes exactly.
- **fractal_noise / ridged_noise / billow**: `scale` is the largest feature; `height` is the
  peak-to-trough span. ridged_noise makes sharp crests and deep closed basins: tilt it with a
  slope_ramp (700–1200 m rise) or add fill_sinks so basins drain.
- **dem_in**: a real place from a `.hgt` (SRTM), single-band GeoTIFF or `.asc` file in the project folder, heights in metres, voids filled, north up; it is stretched over the whole map, and the log line gives the file's true size.
- **warp**: strength 250–700 m at scale ≈ 0.3 × extent turns noise into geography. More than
  that smears cliffs.
- **remap**: `low`/`high` set the output range; `curve` > 1 sharpens peaks and deepens basins,
  < 1 flattens tops.
- **cells**: `centres` mode gives rounded cones per cell (karst, buttes); `inverted` gives pits.
- **height_select → plateau**: the standard way to make flat-topped forms. `cliff` is the share
  of the rise that is vertical (0.35 mesa, 0.6 massif, 0.9 sea cliff); `apron` is the scree
  slope angle (15° beach platform, 30–34° desert, 50° karst).
- **ridge_line**: a straight ridge; `offset` ±36% places it off centre. Three with the same
  angle = folded Appalachian ridges. Heights below 0 are clamped to 0: for a straight valley
  (estuary) `blend subtract` a ridge_line from the land.
- **crater**: `depth` and `rim` in metres, `radius` the bowl. A plane at −25..−42 plus a crater
  with rim 45–50 and the sea at 0 is an atoll.
- **dunes**: `form` transverse (linked sinuous ridges), barchan (isolated crescents), linear
  (seif ridges along the wind), star (pyramids with arms). Height ≈ wavelength / 8–15. Add a
  second small dunes node (barchan, wavelength 260–420, height 9–18) on top, a sand-sheet
  fractal_noise (40–60 m at 3500–4000 m) and `thermal_erode` angle 33°, age 60, rate 0.5.
  Star dunes: skip the thermal step or keep age ≤ 10, it flattens the arms. `direction` is
  the compass bearing the wind blows towards: 0 north, 90 east; the slip faces are on that
  side.
- **erosion**: `age` 40k (young, soft) – 300k (old, dissected). `strength` 0.3 chalk/soft hills,
  0.5–0.8 mountains, 1.0 badlands. `smoothing` 0.03–0.12 keeps cliffs and ridges sharp,
  0.3–0.6 rounds hills and moors. `talus` 33 sand, 36–42 rock, 50–60 limestone towers.
  `deposition` 0.3 mountains, 0.5 desert plains, 0.8–0.9 deltas and tundra. `detail` 0.6–0.9.
- **rivers**: `min_area` in km² (0.3 dense streams, 1–3 rivers, 5–12 one trunk).
  `start_width` (m, default 2) is a stream's width where it begins and `mouth_width` (m,
  default 50) the width of the biggest river on the map; rivers widen from one to the other as
  streams join, and steep reaches are narrower. Never use `width`. `depth` grows with
  catchment. `valley` 0 narrow gorge … 1 flat valley floor (glacial trough,
  glen). `fill` 0.05 dry wadi, 0.7–0.95 full. Courses follow the real ground downhill.
  `lake_depth` (m): hollows a river passes through fill as lakes up to this depth (default
  30); a deeper hollow keeps a lake that deep on its floor and the river cuts a gorge through
  the rim down to it. 2–6 for streams with small ponds, 200–300 for a loch or ribbon lake in a
  deep glacial basin. In 1 `guide` takes a Mask only (a path's out 1, a paint_mask; never a
  height): water within `guide_width`/2 m of it is steered along it wherever that is still
  downhill; nothing is carved but the river's own channel. "A river here": path mask → rivers
  guide, on land whose fall line the line can follow (a tilted plain, gentle hills); where
  the land along the line rises, the river leaves it.
- **sea**: `level` in metres; `shore` is the beach width mask. Wire rivers' `water` (out 1)
  into its second input so river and sea water join.
- **strata**: `thickness` 9–12 badlands, 22–45 mesas, 50–60 dolomite walls; `contrast` 0.8–0.9
  for strong benches. Wire the hardness (out 0) into erosion in 1.
- **terrace**: rice terraces step 9–10 m, sharpness 0.5–0.6, min_slope 6°, on a 2 km extent so
  a step spans several cells. Steps narrower than about two cells are left smooth (anti-aliasing),
  so a finer preview shows more of them. Feed surface_colour the height *before* terrace
  (erosion out 0 → colour in 0): the steps then show by light alone, without the pale scree
  stripe on every riser that flickers into a hatch pattern in the distance.
- **gorge** (no gorge node; `rivers` depth stops at 100 m): cutter = `plane` (floor + depth) +
  `slope_ramp` falling downstream − `remap`(`ridge_line` depth/width 650/800, curve 0.8 for steep
  walls) → `warp` strength 2200 at scale 2600 for meanders; `blend min` of uplands and cutter.
  Give the uplands the same slope_ramp as the cutter so the gorge is equally deep along its length.
- **warp** moves points by only about a third of `strength`; to bend a straight shape into
  meanders use 2000+ m at a 9 km extent.
- **layer_with_mask**: A where the mask is black, B where it is white. `strength` 0–1 scales
  how much of B shows (1 default); `soften_m` blurs the mask's edge over that many metres
  (0 default, 50–300 for a natural fade). The mask input (2) is optional: left empty it counts
  as white everywhere, so B covers A (scaled by `strength`; `invert` then shows only A). Mask
  land before `rivers`, never after it.
- **change_mask** (in 0 `before`, in 1 `after`): white where the two heights differ by more
  than `threshold_m`, fading in over `edge_m` more. Wire a step's input and output into it to
  get that step's footprint ("where did the erosion or the crater change the land?"), then
  use it as a mask elsewhere, inverted to keep another step out of that area.
- **groups** label nodes for the student and never change the terrain. `entry` is the input
  the land underneath feeds, `exit` the group's result. To mask a group, put a
  layer_with_mask after its exit: entry's land into A, the exit into B.
- **path** is drawn by the student (a plan cannot draw one). Out 0 height (its `profile`
  Ridge, Valley, Plateau or Channel), out 1 mask, out 2 direction: which way the paths run,
  fading out `falloff_m` beyond their edge. A direction goes only into a `direction` input:
  fractal_noise, ridged_noise, billow and cells (in 0) stretch their features along it by
  `stretch` (4: four times longer than wide); warp (in 1) combs the land into streaks along
  it; mountain (in 0) draws out into a ridge along it. "Make the range run along my line":
  path Ridge height + ridged_noise steered by the path's direction, then erosion as usual.
- **shapes** holds simple shapes (sphere, cone, box, cylinder, wedge, ring) the student places
  in the 3D view (a plan cannot place them). In 0 the ground they sit on (none: flat at 0 m),
  out 0 height. Wire it into erosion to wear the shapes into landforms.
- **thermal_erode**: settles slopes to `angle`; use after dunes and craters, not instead of
  erosion.
- **surface_colour** biomes: temperate (green, fields), alpine (grey rock, meadows, snow),
  desert (sand, red rock), volcanic (dark rock, green flanks), arctic (pale), barren (grey
  regolith, no life: moon, ash). `variation` 0.3–0.6 for deserts and uniform ground, 1–2 for
  farmland patchwork. Input 4 `sand` paints bare sand wherever a mask is white, in any biome.
  `midday_sun` is the side of the midday sun: south (the default) shades the north-facing
  slopes, so snow lies lower and the tree line drops there; north the other way round.
  Masks cannot be blended, but heights can, and a height becomes a mask through `normalize`
  out 1 (the height scaled to 0–1 over its own range: lowest black, highest white): for
  coastal dunes, `blend multiply` a `slope_ramp` (rise 1, rising towards the sea) by the dune
  height, then `remap` low −1.3 high 1.25, then `normalize` out 1 → sand on the seaward
  crests, marram in the hollows, pasture inland.
- **A height into a mask input**: wire it through `normalize` and take its out 1. A plan that
  wires a height straight into a mask input gets a `normalize` put in between (with a note);
  a height in metres used directly would be white wherever the land is above 1 m.

## Pitfalls seen

- Giant lakes in mountains = closed basins erosion has not yet drained. Older erosion, a
  tilt or dome, lower `curve`, or lower the rivers' `lake_depth`. Erosion fills a basin's
  floor with sediment, so it is flat: a lake on it covers the whole floor whatever its depth.
- Deep cuts through rims = rivers leaving closed basins deeper than `lake_depth`; the cut's
  walls are as steep as the land around (soft in hills, cliffs in mountains). Give erosion
  more age or a tilt so it cuts the outlet itself.
- A crater or caldera breached by a valley: erosion drains it through its rim. Shorter age
  (caldera 40k years) keeps it closed.
- A salt pan or playa with gullies: erosion cuts into it. Put the `clamp` last, after erosion
  and fine detail (Salt Flat: clamp 275 m, sea 275 m, surface_colour sea_level 274 for a white
  pan). Water only a metre deep over a flat floor draws as stripes; keep a pan dry.
- Water floating above the ground or running uphill = a height-changing node after rivers.
  Move rivers last.
- Everything white on a flat coastal plain = the beach band; keep the plain's relief above
  60 m or the sea a few metres below it.
- A sea scene with no green: colour bands span the sea floor; set `sea_level` on surface_colour.
- Dunes that look like plough lines: too high a sun, too steady a wind (raise Wind variability); use sun 18–22°.
  Small barchans (260 m) seen across 5 km also read as furrows: shrink the extent or use
  warped ridged_noise for hummocky coastal dunes.
- A flat featureless basin floor in mountains: `fill_sinks` (max_depth 9000) before erosion on a
  ridged base with basins kilometres wide. Leave it out and let erosion drain the basins
  (a `dome` helps); a few lakes are better than a flat floor.
- Green dunes or green everything near a sea: relief is too small for the beach band; paint
  sand with the `sand` mask instead.
- A feature that is in the graph but not in the picture (a 100 m gorge under 9 km of view): make
  it at least a fifth of the relief and point the camera along it.
- Lit from behind the camera's far side (sun opposite the view) mountains go near-black; try
  three sun bearings with `tir snapshot --sun-bearing` before saving the view.
- Erosion and snow differ between 505 and 1009 (more snow at 1009 on the massif); check both.
- Rills on every cliff: erosion too strong with smoothing 0; raise talus or lower strength.
- Preview is 1024² (set in View); features under 2 cells (12–18 m at 505) vanish in the
  preview and come back in the build.
