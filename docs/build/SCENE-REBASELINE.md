# Scene re-baseline, 5 Nov 2026

Every shipped Scene (33), Recipe (10) and Advanced lesson (2) rendered from the old base `3fe125e` and from `mvp/night-1` (`2b4be8e`), on the GPU (RTX 3080 Laptop). Two views each: the picker thumbnail view (480x300, res 505, project's saved camera) and a 1024x1024 top-down at res 1009. A 505-cell height build gave the numbers.

Checks on the new render: height range above 5 m, finite range, no cell more than 200 m off its 8-neighbour median, water visible where the graph has Sea/Rivers/Lakes (blue pixels in the top-down), colour not uniform.

Result: 45 rendered, 0 render errors, 0 NaN, 0 spikes, 0 flat, 0 uniform colour. Six water flags, all checked by eye and all false alarms (thin rivers, or a dry wadi / salt pan by design).

What changed everywhere: less haze, deeper sea blue, more saturated greens and strata, crisper ridges and shadows, clearer river networks, small ponds where Fill Sinks closes hollows, smooth lake surfaces.

One to look at: `table-mountain`. Its picker view shows an odd tilted slab with a sagging underside. The old render looks the same, so it is not a regression; the saved camera suits it poorly.

Shipped thumbnails (`scenes/thumbs/`) still show the old look. `scripts/scene-thumbs.sh` needs macOS (`sips`), so they were not regenerated on Windows. The new 480x300 renders are ready to re-encode.
