# Phase B: rivers

Started 20 Nov 2026 on the owner's word ("move on to Phase B"). Source: the owner's 20 Nov walkthrough notes (`.scratch/tir-walkthrough-2026-11-20/walkthrough.md`), their form answers (`notes/claude-memory/tir-walkthrough-20nov.md`) and the Phase A close looks.

## What the owner saw

- Ragged, jagged banks: Caldera ("jaggy raising of the riverbanks"), River Delta, Shield Volcano Coast ("weird artifacts on the side of the river"), Table Mountain.
- Rivers as straight lines or zigzags: Drawn River ("I've never seen straight lines in a natural river"), Scottish Glen, River Gorge.
- Width: "needs more variation in the width" (Scottish Glen, Shield Volcano Coast, Tundra Lakes, River Delta). Answer: the width slider is the width where the river is biggest; it narrows upstream with flow.
- Bends: "a reason for the river to bend" (Scottish Glen). Answer: inside bank and cut bank on flat floors; the river winds round spurs in valleys.
- Estuary Marsh: creeks the same width from head to mouth (they should start thin and widen), and creeks running on into the river, marking its surface.
- River Delta: water rising up the banks in places; channel shapes unnatural.
- Terraced Hills: the river starts and stops at random. Tundra Lakes: does not flow correctly.

## Slices

1. **Smooth channels and shores (Rivers).** Channels drawn round a smoothed centre line through the courses, at sub-cell distance, not round the course cells; narrow streams carved at least 0.71 cells either side of the line so they have no gaps, masked as what they cover; the water surface off the channel starts just under the ground, so the view's shore follows the bank, not the cells.
2. **Width along a river.** Width set by flow (exists), plus slow variation along the course (pools and narrows) and wider water on bends; on flat floors a steep cut bank outside a bend and a low point bar inside.
3. **Joins and the water surface.** A tributary ends at the main river's edge with no groove or step on its surface; water never stands on a bank above the channel.
4. **Channel nodes.** Tidal Creeks narrow at their heads and widen towards the mouth, ending at the main channel; Delta banks without one-cell roughness, with varied channel widths.
5. **Scenes.** Terraced Hills (the river that starts and stops; its perched cells), Tundra Lakes, Scottish Glen (straight reaches; bends round spurs), Caldera's outlet, Table Mountain's bank, and the rest of the river Scenes re-tuned where the new channels need it.

Then: one full GPU gate with river_guide, one verify pass on the phase's diff, the close-ups re-rendered and the walkthrough page updated, report and stop.

## How it is judged

- The water rules hold: `water_check --all` shows no uphill cells and no sea above, sheets within the test's share, and perched cells no worse than before the phase (baseline at `410812e`: Terraced Hills 1.25%, Alpine Range 0.12%, Scottish Glen 0.08%, Table Mountain 0.04%, the rest 0).
- Close looks at the same camera before and after (`.scratch/tools/closeups/spots.json`), from above and from Play height, for every river Scene.
- Each node change has a unit test of the behaviour (for example, a course that steps east, south-east, east… has a straight centre line).

## Progress

- **Slice 1 (smooth channels and shores)** and **slice 2 (width along a river)**: done. Width variation spreads a river only across its floor: where the ground across the wider channel rises more than a channel's depth, it keeps the width its flow gives (widened into a gorge's sides at a bend, River Gorge's river left a side stream on a terrace above it perched).
- **Slice 3 (joins), Rivers part: not changed.** Where a side stream runs on into a river's channel, the river's surface moves by about a metre over the side stream's last cells (measured: a 0.01 km² side stream into a 90 m river moved the surface 1.15 m and raised the bed 2.5 m, under 8.5 m of water). Five fixes were tried and each broke a guard the owner had already approved:
  1. Ending the side stream's line at the river's bank left its end at bank height above the river, and the banks stepped (steep-valley bank test 74°, rim teeth).
  2. Choosing each cell's channel by which cuts lowest made the distance jump where the choice switched between streams (floor-step test, steep-valley bank 59°).
  3. A union of the nearest channel and the bigger one, from unsmoothed settings, creased the smoothed beds (five tests).
  4. The same union with the bigger channel's banks included was no better (six tests).
  5. Giving the side stream's last cells the river's level and depth read as a cut through a rim on steep valley sides (bank 54°), and dropped one stream below a lake.
  
  A fix needs the carving to take the lower of two fully smoothed profiles per cell (two sets of profile settings), a larger change than this phase. The owner's own report, Estuary Marsh creeks marking the river, is the Tidal Creeks node: slice 4.
- **Slice 4 (channel nodes)**: done. Tidal Creeks: a creek's width grows with the length of creek draining through it, so every creek starts as a thin gully and widens to its mouth; across the mudflat its cut fades out as the mud falls to low tide, so it ends at the channel instead of grooving the floor under the water; its way across the mud winds instead of running straight. Delta: bank raggedness is two octaves a few channel widths long, read along the channel's line, so banks run in bays and points instead of a fringe of teeth (turns of 10 m or more along the first channel: 9 a km, from 19).
- **Slice 5 (Scenes)**: done.
  - Terraced Hills: streams start at 0.5 km² (from 0.16) and 4 m wide; the hillside streams that ran along terrace treads, started mid-hill and doubled back are gone (perched cells 1.25% → 0).
  - Tundra Lakes: the streams' mouth width 18 m (from 10), so the width visibly grows down a course.
  - Scottish Glen: the Rivers node no longer follows the drawn glen line; Meanders still does, so the main river is unchanged and the side streams wind down their own fall lines instead of running along the guide in straight reaches with a V corner.
  - Drawn River: the low hills are 25 m high (from 15), so side streams bend round them instead of running straight down the tilt (river cells on a 24-cell grid line: 9.6%, from 18%); the drawn river keeps its one course.
  - Caldera's outlet and Table Mountain's bank: clean in close-ups after slices 1–2; no Scene change.
  - Still open: Table Mountain's plateau-top river runs a straight line at a true angle (the plateau top is a smooth plane); the Glen's thin streams run along the crease where its hillsides meet the floor.
  - `water_check --all`: no uphill or sea-above cells; perched no worse than the baseline anywhere (Terraced Hills 0, Table Mountain 0, Scottish Glen 0.08%, Alpine Range 0.12%); sheets at most 3 cells.
- **Review (one verify pass, fixed in `33e2966`)**: Tidal Creeks cut a bed no lower than the low-tide water instead of fading its depth (the fade left big creeks as closed basins at low tide); Rivers gives no width spread on a reach too steep to measure across (a V valley falling 5–8.7% spread into its sides); a test for the steep bank outside a bend and the bar inside.
