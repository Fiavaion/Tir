# Scene re-baseline, 5 Nov 2026

Every shipped Scene (33), Recipe (10) and Advanced lesson (2) rendered from the old base `3fe125e` and from `mvp/night-1` (`2b4be8e`), on the GPU (RTX 3080 Laptop). Two views each: the picker thumbnail view (480x300, res 505, project's saved camera) and a 1024x1024 top-down at res 1009. A 505-cell height build gave the numbers.

Checks on the new render: height range above 5 m, finite range, no cell more than 200 m off its 8-neighbour median, water visible where the graph has Sea/Rivers/Lakes (blue pixels in the top-down), colour not uniform.

Result: 45 rendered, 0 render errors, 0 NaN, 0 spikes, 0 flat, 0 uniform colour. Six water flags, all checked by eye and all false alarms (thin rivers, or a dry wadi / salt pan by design).

What changed everywhere: less haze, deeper sea blue, more saturated greens and strata, crisper ridges and shadows, clearer river networks, small ponds where Fill Sinks closes hollows, smooth lake surfaces.

## Update, 5 Nov 2026 (after straight-rivers round 3, `mvp/night-1` at `80aa444`)

All 45 picker thumbnails in `scenes/thumbs/` were regenerated with `scripts/scene-thumbs.ps1` (`tir thumbs`, 480x300, JPEG quality 72, GPU) and looked through by eye. The "after" column above describes `2b4be8e`; what changed visibly since:

- `table-mountain`: now a single tepui standing in lowlands with its cliffs well inside the tile, and no ripples at the cliff foot (Strata Exposure wired to the Plateau). The odd-slab note above no longer applies.
- Mountain Scenes and Recipes (`alpine-massif`, `glacial-trough`, `guided-range`, `mountain-lakes`, `recipe-alpine-range`, the `draw-a-range` lesson): sharper ridges and deeper valleys from the new noise gradients and straighter river valleys.
- `dolomite-towers`, `hoodoo-badlands`, `recipe-badlands`, `recipe-canyonlands`: more defined cliff steps and gullies.
- Rivers on `river-delta`, `river-gorge`, `rolling-farmland`, `terraced-hills`, `recipe-river-valley`: straighter, graded courses.
- Flat-form Scenes (dunes, craters, buttes, atoll, tundra lakes): same forms as before.

Nothing looks broken. Slightly odd but acceptable: `recipe-fjord-coast` shows fjord walls running off the tile edge in the near corner.

