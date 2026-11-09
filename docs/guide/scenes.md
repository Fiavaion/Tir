# Scene gallery

Every Recipe and Scene in Tír, with its picture. Each entry has a line on what to notice or try.

Open any of them from the start picker, or with `tir new my.tir --recipe <name>` or `tir new my.tir --scene <name>`. The name in code style after each title is the one the command line uses.

Back to: [Getting started](getting-started.md) · [Teacher's guide](teachers-guide.md)

The tips use node and parameter names as they appear in the graph. Select a node to see its parameters in the panel on the right. Every Scene also opens in the Simple view with three to five sliders (in metres, degrees or years) for the things that matter most in that landform, and has one short lesson on how it formed. The [Teacher's guide](teachers-guide.md#scene-lessons) lists them.

## Recipes

Recipes come with lessons. The level (starter, explorer or builder) is a guide to how many ideas are in the graph.

### Rolling Hills (`rolling-hills`, starter)

![Rolling Hills](../../scenes/thumbs/recipe-rolling-hills.jpg)

Gentle green hills: noise, a warp and a little erosion.

**Try this:** Bypass `warp`: the noise grid shows through. Bypass `erosion`: the stream valleys vanish.

### Desert Mesas (`desert-mesas`, explorer)

![Desert Mesas](../../scenes/thumbs/recipe-desert-mesas.jpg)

Flat-topped mesas: caprock cliffs over scree aprons, layered rock, washes across the plain.

**Try this:** Raise the `strata` thickness to 60 m or more and watch the benches in the cliffs get wider.

### Volcanic Island (`volcanic-island`, explorer)

![Volcanic Island](../../scenes/thumbs/recipe-volcanic-island.jpg)

A stratovolcano with parasitic cones and a crater, standing on a green coastal plain in a shallow sea.

**Try this:** Widen the `crater` to 800 m or more, then raise erosion `age` to 200 000 years and see the cone wear down.

### Alpine Range (`alpine-range`, explorer)

![Alpine Range](../../scenes/thumbs/recipe-alpine-range.jpg)

Ridged peaks carved by rivers, snow above the snow line.

**Try this:** Lower the snow line on `surface_colour` to 1000 m, then bypass `erosion` to see raw noise.

### River Valley (`river-valley`, builder)

![River Valley](../../scenes/thumbs/recipe-river-valley.jpg)

A tilted plain carved by long rain, with a river and lakes in the valley floor.

**Try this:** Raise the `slope_ramp` drop to 1000 m or more. Steeper land makes rivers cut harder.

### Archipelago (`archipelago`, starter)

![Archipelago](../../scenes/thumbs/recipe-archipelago.jpg)

A scatter of green islands with beaches in a shallow sea.

**Try this:** Bypass `remap` to see how it lifts the peaks and sinks the lowlands. Then move the `sea` level.

### Sand Sea (`sand-sea`, starter)

![Sand Sea](../../scenes/thumbs/recipe-sand-sea.jpg)

Big dunes with smaller dunes riding on them, all lined up with the wind.

**Try this:** Make the big dunes 200 m tall. Then bypass the small `dunes` node to see what the little ones add.

### Highland Moor (`highland-moor`, starter)

![Highland Moor](../../scenes/thumbs/recipe-highland-moor.jpg)

Rounded upland, dark wet hollows, becks running off the tops.

**Try this:** Bypass `rivers`: the becks disappear. Raise the roundness of the tops with `erosion` slope softening.

### Canyonlands (`canyonlands`, explorer)

![Canyonlands](../../scenes/thumbs/recipe-canyonlands.jpg)

A high desert plateau cut by deep gorges, with layered walls and a river at the bottom.

**Try this:** Make the first `rivers` node's depth 100 m or more to cut the canyons deeper. Notice the water sits at the bottom.

### Badlands (`badlands`, explorer)

![Badlands](../../scenes/thumbs/recipe-badlands.jpg)

Soft striped rock gullied into knife-edge ridges by heavy rain.

**Try this:** Raise erosion `age` to 450 000 years. Then bypass `strata` to lose the stripes.

### Fjord Coast (`fjord-coast`, builder)

![Fjord Coast](../../scenes/thumbs/recipe-fjord-coast.jpg)

Glacier-cut valleys drowned by the sea, snow on the tops.

**Try this:** Raise the mountains to 2500 m or more, then move the `sea` level and see which valleys flood.

## Scenes

### Mountains

#### Alpine Massif (`alpine-massif`)

![Alpine Massif](../../scenes/thumbs/alpine-massif.jpg)

A high alpine massif: sharp ridged peaks to 2600 m, deep river-cut valleys with scree, snow above 2000 m, streams in the valley floors.

**Notice / try this:** The `dome` makes valleys drain outwards. Bypass it and look for the lakes and flat floor that appear.

#### Glacial Trough (`glacial-trough`)

![Glacial Trough](../../scenes/thumbs/glacial-trough.jpg)

A U-shaped glacial valley: a wide flat valley floor with a braided river, steep rock walls, hanging side valleys and snowy peaks above.

**Notice / try this:** Set the `rivers` Valley floor to 0. The wide flat U-shaped floor becomes a narrow V.

#### Dolomite Towers (`dolomite-towers`)

![Dolomite Towers](../../scenes/thumbs/dolomite-towers.jpg)

Dolomite-style massifs: sheer pale limestone walls and towers rising from green alpine meadows and scree, flat benches in the cliffs.

**Notice / try this:** Change the `strata` thickness. Thin layers give small steps in the walls; thick layers give big benches.

#### Icecap Nunataks (`icecap-nunataks`)

![Icecap Nunataks](../../scenes/thumbs/icecap-nunataks.jpg)

A snowbound range like the Southern Alps of New Zealand: sharp ridges and horn peaks with dark rock buttresses breaking through thick snow, broad snowfields high in the basins feeding crevassed glacier tongues down the valleys, lit by a low evening sun.

**Notice / try this:** Raise the `ice_cap` Ice edge height from 2000 m to 2800 m and watch the glaciers melt back up the valleys to uncover the troughs under them.

#### Mountain Lakes (`mountain-lakes`)

![Mountain Lakes](../../scenes/thumbs/mountain-lakes.jpg)

A lake district: steep wooded mountains with snow on the highest tops, long lakes filling the valleys between them.

**Notice / try this:** Move the `sea` level. Valleys flood from the bottom up. A flat water level means every lake is at the same height.

#### Scottish Glen (`scottish-glen`)

![Scottish Glen](../../scenes/thumbs/scottish-glen.jpg)

A Highland glen: a long flat-floored valley with a loch, bare rounded mountains of grey rock and heather either side, becks running down the slopes.

**Notice / try this:** Change the `rivers` setting Lakes up to from 300 m to 20 m and compare the loch.

#### Appalachian Folds (`appalachian-folds`)

![Appalachian Folds](../../scenes/thumbs/appalachian-folds.jpg)

Long parallel forested ridges and valleys, like the folded Appalachians: three even ridges running diagonally across the land, cut by water gaps.

**Notice / try this:** Change the three `ridge_line` angles. Parallel ridges give the folded look; mixed angles break it.

#### Guided Range (`guided-range`)

![Guided Range](../../scenes/thumbs/guided-range.jpg)

Two mountain ranges drawn as paths, meeting at a low pass: ridged peaks to 2300 m that run along the drawn lines, eroded valleys between the spurs, snow on the high crests.

**Notice / try this:** Select the `path` and drag its points: both ranges follow. Then set the `ridged_noise` Stretch to 1. The ranges stay where they are, but their ridges no longer run along the lines.

### Volcanic and craters

#### Caldera (`caldera`)

![Caldera](../../scenes/thumbs/caldera.jpg)

A collapsed volcano: a broad cone with a wide flat-floored caldera, a small resurgent cone inside it, radial gullies down the outer flanks, dark volcanic ground.

**Notice / try this:** Make the `crater` shallower. Notice the little cone inside is a second `mountain` node.

#### Shield Volcano Coast (`shield-volcano-coast`)

![Shield Volcano Coast](../../scenes/thumbs/shield-volcano-coast.jpg)

A broad, gently sloping shield volcano meeting the sea, its flanks scored by deep radial gullies, black rock and green ridges, a rough coast.

**Notice / try this:** Lower erosion `River cutting` from 1 to 0.3. The radial gullies on the flanks fade.

#### Crater Field (`crater-field`)

![Crater Field](../../scenes/thumbs/crater-field.jpg)

An airless cratered plain like the Moon: craters of every size from a few tens of metres to kilometres, many small and few big, young ones overprinting old ones softened by billions of years of creeping dust, with no water and no vegetation.

**Notice / try this:** On the `crater_field` node, raise Size falloff from 2 to 3: the big craters thin out and the small ones take over. Then lower Surface age to 100 million years and every crater turns crisp.

#### Meteor Crater (`meteor-crater`)

![Meteor Crater](../../scenes/thumbs/meteor-crater.jpg)

A single fresh impact crater in a flat desert: a deep bowl with a raised, broken rim and a skirt of ejecta, gullies down the inner walls.

**Notice / try this:** Look at the erosion `age`: only 20 000 years, so the rim is still sharp. Raise it and watch the rim soften.

### Desert

#### Erg Sand Sea (`erg-sand-sea`)

![Erg Sand Sea](../../scenes/thumbs/erg-sand-sea.jpg)

A vast sand sea: big transverse dunes over a kilometre apart with small crescent dunes climbing their backs, on a gently undulating sand sheet. No rock, no water.

**Notice / try this:** Switch the big `dunes` form from transverse to linear, then back. The wind stays the same, but the shape of the dunes changes.

#### Seif Corridors (`seif-corridors`)

![Seif Corridors](../../scenes/thumbs/seif-corridors.jpg)

Long linear seif dunes running with the wind, kilometres long with sharp crests, separated by flat gravel corridors; small barchans drift along the corridors.

**Notice / try this:** Turn the sun low (View ▸ Sun height, 16 to 24 degrees) and across the wind. The long ridges stand out.

#### Star Dune Field (`star-dune-field`)

![Star Dune Field](../../scenes/thumbs/star-dune-field.jpg)

A field of huge star dunes: pyramid-shaped sand mountains with three or more sharp arms, where the wind comes from several directions; small dunes in between.

**Notice / try this:** Change the `thermal_erode` age from 8 to 60. The sharp arms slump. Star dunes need little settling.

#### Monument Buttes (`monument-buttes`)

![Monument Buttes](../../scenes/thumbs/monument-buttes.jpg)

Isolated buttes and towers of red layered rock standing on a flat desert plain, each with a vertical caprock cliff over a scree skirt.

**Notice / try this:** Raise the `plateau` cliff share from 0.45 to 0.8. The caprock gets sheerer and the scree skirt smaller.

#### Wadi Canyon (`wadi-canyon`)

![Wadi Canyon](../../scenes/thumbs/wadi-canyon.jpg)

A dry desert canyon: a deep winding gorge with a flat sandy dry riverbed, layered rock walls and a gravel plateau above.

**Notice / try this:** Two `rivers` nodes are used: one cuts the gorge, one lays the dry riverbed. Bypass the first to see the plain.

#### Hoodoo Badlands (`hoodoo-badlands`)

![Hoodoo Badlands](../../scenes/thumbs/hoodoo-badlands.jpg)

Soft striped badlands eroded into dense knife-edge gullies and rows of hoodoo spires, bare pink and grey rock, no vegetation.

**Notice / try this:** Set `strata` thickness to 9 m, then 40 m. Thin layers give dense spires; thick layers give broad ridges.

#### Salt Flat and Ranges (`salt-flat-ranges`)

![Salt Flat and Ranges](../../scenes/thumbs/salt-flat-ranges.jpg)

Basin and range: a dead-flat white salt pan filling a desert basin, bare rocky mountain ranges rising abruptly along both sides with alluvial fans at their feet.

**Notice / try this:** Raise the `sea` level a few metres. The flat pan floods at once, because its floor is dead level.

### Coast and water

#### Chalk Sea Cliffs (`chalk-sea-cliffs`)

![Chalk Sea Cliffs](../../scenes/thumbs/chalk-sea-cliffs.jpg)

Rolling green downland ending in sheer white chalk cliffs above a calm sea, with a narrow wave-cut beach at their foot.

**Notice / try this:** Look at the `plateau` cliff share (0.9, almost vertical) and apron angle (15 degrees). Change them to see how a sheer cliff over a gentle beach is built.

#### River Delta (`river-delta`)

![River Delta](../../scenes/thumbs/river-delta.jpg)

A low, flat river delta: many shallow channels fanning out across a green floodplain into a calm sea, with sandbars and marshy ground between them.

**Notice / try this:** Lower erosion `Deposition` from 0.9 to 0.2. Less sediment is laid down, so the land is less flat and the channels cut deeper.

#### Estuary Marsh (`estuary-marsh`)

![Estuary Marsh](../../scenes/thumbs/estuary-marsh.jpg)

A wide tidal estuary: a broad river widening into the sea between flat salt marshes cut by winding creeks, low wooded hills on either side.

**Notice / try this:** Move the `sea` level up by a few metres. The valley floods and the estuary widens.

#### Atoll Lagoon (`atoll-lagoon`)

![Atoll Lagoon](../../scenes/thumbs/atoll-lagoon.jpg)

A coral atoll: a thin ring of low sandy land around a shallow turquoise lagoon, open ocean outside.

**Notice / try this:** Change the `crater` radius. The ring of land is a crater rim standing just above the sea.

#### Coastal Dunes (`coastal-dunes`)

![Coastal Dunes](../../scenes/thumbs/coastal-dunes.jpg)

A sandy coast: a wide beach, a belt of grassy foredunes and taller blown dunes behind it, flat marshy pasture inland, the sea along one side.

**Notice / try this:** Solo the `remap` node. It is the mask that decides where sand sits and where grass grows.

#### River Gorge (`river-gorge`)

![River Gorge](../../scenes/thumbs/river-gorge.jpg)

A big river in a deep gorge through forested uplands: a wide green river at the bottom of steep wooded walls, side streams joining it, rolling country above.

**Notice / try this:** Solo the nodes one by one. The gorge is carved by a cutter shape, not by the river, so it is deep along its length.

#### Drawn River (`drawn-river`)

![Drawn River](../../scenes/thumbs/drawn-river.jpg)

A river drawn as a line down a gently tilted plain: the water is steered along the line wherever it can still run downhill, and winds down it in its own channel.

**Notice / try this:** Select the `path` and drag its points: the river follows. Then drag a point so the line runs across the slope or up it. The river never runs uphill. It follows your line where the land lets water flow along it and finds its own way where it cannot. Raise Hill height and watch it leave the line more often.

### Temperate and tropical

#### Rolling Farmland (`rolling-farmland`)

![Rolling Farmland](../../scenes/thumbs/rolling-farmland.jpg)

Gentle rolling farmland: low green hills in a patchwork of fields and woods, small streams in the valley bottoms, nothing steep.

**Notice / try this:** Raise `surface_colour` variation from 2 to 0.5. The patchwork of fields and woods fades.

#### Karst Towers (`karst-towers`)

![Karst Towers](../../scenes/thumbs/karst-towers.jpg)

Tower karst: a forest of steep, rounded limestone towers rising from a flat green plain, like Guilin, with narrow gaps between them.

**Notice / try this:** Lower erosion `Scree angle` from 60 to 35. Steep limestone stays steep; at a lower angle the towers slump.

#### Table Mountain (`table-mountain`)

![Table Mountain](../../scenes/thumbs/table-mountain.jpg)

One huge flat-topped tepui: a sheer-walled table mountain rising a kilometre above forested lowlands, waterfalls of gullies down its cliffs.

**Notice / try this:** Lower the `plateau` top. The tepui shrinks into the forest while its cliffs stay sheer.

#### Terraced Hills (`terraced-hills`)

![Terraced Hills](../../scenes/thumbs/terraced-hills.jpg)

Steep green hills cut into rice terraces: narrow flat steps following the contours all the way up, a stream and a small pond in the valley.

**Notice / try this:** Change the `terrace` step from 9 m to 20 m. Fewer, bigger steps follow the contours.

#### Rainforest Hills (`rainforest-hills`)

![Rainforest Hills](../../scenes/thumbs/rainforest-hills.jpg)

Dense tropical hill country: steep, closely packed forested ridges and knife-edge spurs, deep narrow valleys with streams, everything green under haze.

**Notice / try this:** Lower erosion `Slope softening`. The ridges grow knife-edged. Raise it and they round off.

#### Tundra Lakes (`tundra-lakes`)

![Tundra Lakes](../../scenes/thumbs/tundra-lakes.jpg)

Flat arctic tundra scattered with hundreds of shallow lakes and ponds, low rounded rises between them, no trees, pale ground under a low sun.

**Notice / try this:** Move the `sea` level up and down by 5 m. The hundreds of lakes are shallow hollows that flood together.
