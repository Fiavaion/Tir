# Phase 1a audit: findings (2 Nov 2026)

Read-only audit of all 43 landscapes (32 Scenes, 11 Recipes) at 4096², with 9 Copernicus GLO-30 references. The full data, gallery and tools are in `target/audit/` (not committed). Reference pack and attribution: the scratchpad `audit/reference/README.md` ("Copernicus DEM © DLR e.V. / Airbus, provided under COPERNICUS by the EU and ESA"; comparison only).

The audit binary predates the Rivers `taper_carving` fix. Wall numbers are pre-fix; the other faults are independent of it.

## Root causes

1. **Rivers carves from one nearest course cell (node bug, high confidence).** In `rivers()` (~L784–935), each cell takes its floor level, depth, half-width, "lowered" test, wall slope and cut from a single nearest course cell. These jump on the Voronoi edges of a staircase D8 course. `limit_bank_slope` and `taper_carving` are 8-neighbour chamfer sweeps.
   - Result: combed stripes across corridors, radial wedge and scalloped floors, wall ribbing, box-cut hanging tributaries, and 286–523 m walls before the fix.
   - Evidence: river-gorge axis-lock 1.56 → 1.76 at Rivers; canyonlands' first Rivers on uneroded ground gives axis-lock 2.71, rib 4.08, straight kinks 2.1%; valley=0 is worse.
   - Fix: continuous fields. Smooth course attributes along the course, blend from the k nearest course points (or a Gaussian splat), and take the cross-section from a smoothed signed distance to the centre-line polyline. Replace the chamfer sweeps with a Euclidean slope-limited min-convolution (or Eikonal).
   - Test: a straight sloping valley at 45° and 17° gives axis-lock ≤ 1.15 and straight kinks ≤ 0.05% after Rivers.
2. **Erosion is a single-receiver surface scorer, not a landscape former (node bug plus missing stage, high).**
   - Axis-lock is 0.99 before Erosion and 1.57 / 1.43 / 1.28 after it at 1024 / 2048 / 4096. With talus 0 it is 1.17, so most of the lock comes from `thermal_step` (8 neighbours, talus × per-neighbour distance → 8-direction facets). The rest is one-receiver one-cell grooves whose spacing is set by cell size.
   - Combing on planes: salt-flat aniso 0.48 against 0.08 real.
   - No landscape-scale effect: alpine-massif mean slope 50° (Bernese Alps 29°); drainage density 0.02–0.06 against 0.67 real.
   - 1b fix: an isotropic talus step, MFD routing on hillslopes, a 9-point Laplacian.
   - 1c fix: split into Landscape Erosion (fixed coarse 30–60 m cell, uplift plus stream power to steady state, upsampled) and Surface Erosion (native resolution, rill spacing in metres).
3. **Hard-shape assembly is the final surface (graph design, high).**
   - river-gorge = Ridge Line subtracted from Plane + Ramp, then min-blended. It already has rib 4.40 and kinks 0.25% before Erosion, and its rim seams survive.
   - Same pattern: estuary (Ridge Line subtract), appalachian-folds (three identical Ridge Lines; facets 5.4% against 0.4% real), volcano coast (Dome + Ramp + Plane).
   - **Graph bug:** salt-flat-ranges has its output on Clamp (node 7), so Erosion is never used.
4. **Plateau, Dunes, Crater (node bug/design, high).**
   - Plateau (`geology.rs` L286–309): the mask is thresholded at 0.5, turned into a distance field, then given a cliff_h drop in one cell and a linear cone apron. Out of Plateau, desert-mesas has axis-lock 6.1 and rib 7.7; table-mountain has 6% of cells over 75°.
     Fix: soft signed distance, a cliff several cells wide, a concave talus apron; better, use Plateau as an uplift/hardness guide.
   - Dunes: star arms are planar (facets 9.9%); erg and seif are combed (aniso 0.85 against 0.13).
   - Crater: identical bowls (crater-field rib 4.7).
5. **Water placed on an unfinished landform (graph design, medium).**
   - Lakes perch in uneroded hollows: scottish-glen 248 ha in 4 lakes, alpine-massif 161 ha in 9.
   - mountain-lakes and tundra-lakes flood every hollow with one Sea level. Glacial-trough is cut by Rivers at width 500.
   - Thin sheets are rare; the "flat water sheet" look is lake placement.
   - Fix: Landscape Erosion removes most closed hollows, then lakes become explicit (a mask or a breach-depth test).

Ruled out: Strata (rib unchanged at contrast 0), Warp (no combing without a Direction input), and Thermal Erode on dunes (< 5%). Some horizontal wall bands in the viewport are Strata colour bands plus texture smear.

## Family ranking (worst first, visual; accepted by the orchestrator)
1. gorges-canyons
2. alpine
3. glacial-glens
4. mesas-towers-badlands
5. dunes
6. hills-folds
7. volcanic-craters
8. coast-delta
9. lowlands-rivers

Worst single landscapes by the defect index: alpine-massif, guided-range, dolomite-towers, table-mountain, hoodoo-badlands.

## Gates for the rebuild (`target/audit/tools/metrics.py`)

Thresholds are measured native at 4096, and at 30 m against the family reference.

| Gate | Threshold | Passing today |
|---|---|---|
| Max neighbour drop | ≤ cell × tan 80°, never a one-cell wall | — |
| Designed cliffs (mesas, chalk, towers) | at least 3 cells wide; ≤ 1% of cells over 75° | — |
| Cells > 75° | ≤ 0.05% (cliff scenes ≤ 1%) | 27/43 |
| Fine axis-lock | ≤ 1.15 | 18/43 |
| Aniso (30 m) | ≤ ref + 0.10 (dunes ≤ ref + 0.30) | 35/43 |
| Rib p90 | ≤ 2.0 (the five dune landscapes and terraced-hills exempt) | 13/43 |
| Straight kinks | ≤ 0.05% (dune crests ≤ 0.5%; terraced-hills, crater-field and meteor-crater exempt: designed terraces and crisp crater rims) | 21/43 |
| Flat facets | ≤ ref + 1 point | 37/43 |
| Slope histogram L1 | ≤ 40 vs ref, mean slope within ±25% | 5/43 |
| Drainage density | ×0.5 to ×2 of ref | 20/43 |
| Hypsometric integral | ref ± 0.15 | 22/43 |
| Thin water sheets | ≤ 0.1% | — |
| **All gates together** | | **0/43** |

Exemptions are implemented in `target/audit/tools/scorecard.py` (`gates()`): an exempt landscape counts the gate as passed and is marked in the scorecard. The "Passing today" counts above predate the exemptions.

## References (3 Nov)

Eight more Copernicus GLO-30 crops (same download, 30 m processing and attribution as the first nine; comparison only, sizes matched to the Tír map extent) replace references that did not fit. Sea cells (z ≤ 0.5 m, plus one cell) are left out of the slope statistics for geirangerfjord and pilat-landes. Bboxes are in the pack's `sites.json` and `README.md`.

| Landscape | Reference site |
|---|---|
| coastal-dunes | pilat-landes (Dune du Pilat / Landes coast, France; 5 km) |
| crater-field, meteor-crater | meteor-crater-az (Meteor Crater and plain, Arizona; 7 km) |
| fjord-coast | geirangerfjord (Geirangerfjord / Sunnylvsfjord, Norway; 9 km) |
| monument-buttes, desert-mesas | monument-valley (Arizona/Utah; 6 km) |
| hoodoo-badlands, badlands | badlands-sd (Badlands NP, South Dakota; 5 km) |
| karst-towers | yangshuo-karst (Guilin / Yangshuo, China; 5 km) |
| wadi-canyon, canyonlands | canyonlands-np (Green and Colorado canyons, Utah; 8 km, 576 m relief) |
| appalachian-folds | valley-ridge-pa (Valley and Ridge, central Pennsylvania; 9 km) |

All other landscapes keep their first-nine references (terraced-hills still uses glen-coe). meteor-crater-az holds one crater, so crater-field is only partly matched.

## Layered structure (1c)

`guides → Uplift (guides become uplift rate and hardness) → Landscape Erosion (coarse, steady state) → Surface Erosion + isotropic Scree + Sediment → Rivers (reworked; last height stage) → Sea/Lakes (explicit) → colour`

Also needed:
- Glacial Carve: a U-profile along a Path or the coarse flow, for glacial-trough, fjord-coast and scottish-glen.
- Plateau as a caprock guide.
- Dunes with per-dune variation (±20%) and curved crests and arms.

Templates:
- **Gorges:** block uplift with Strata hardness, so Landscape Erosion incises the gorge; a Path guide for the main course.
- **Alpine:** Ridged noise as an uplift *rate* plus Dome → Landscape Erosion about 500 kyr (target drainage density 0.5–0.8) → Glacial Carve above about 1800 m → Surface Erosion and Scree → Rivers.
