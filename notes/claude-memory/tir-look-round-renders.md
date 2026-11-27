---
name: tir-look-round-renders
description: "How to render and compare Tír Scenes in a look round (res 2048, saved view); pitfalls found in round 7"
metadata:
  node_type: memory
  type: feedback
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-12T23:37:44.844Z
---

Look-round review renders are `tir snapshot scenes/<slug>.tir --res 2048 --width 1280 --height 720` with **no** camera arguments (the Scene's saved view). Round 6 and 7 pictures were made this way.

**Why:** in round 7 (12 Nov 2026) I tuned and compared at `--res 1009` with the spec camera. Unchanged Scenes then looked "regressed" against round 6 (Alpine, Glacial Trough, Icecap), and an agent "fixed" Estuary Marsh for a fault that only existed at the lower mesh; three graders called its rework worse and it was reverted. My interpretation: dunes tuned at 1009 also looked better there than in the final 2048 pictures.

**How to apply:**
- Tune, grade and compare at the review settings from the start, and tell agents the exact command.
- Before grading, diff every Scene nobody touched against last round's render (mean pixel difference); it should be about 0.
- Agent worktrees start from `main`, not the working branch: tell each agent to reset to the working branch first.
- The strict graders (three scan-sonnet, median) are worth running before the page: they caught two Scenes made worse. See [[tir-owner-review-12nov]].

**Round 8 (15 Nov 2026), grading lessons:**
- Graders lose photos when a session opens too many images ("media removed"). Cap each Scene at two renders and two photos (20 Scenes = 80 images loaded fine).
- Keep the grader brief's scale and wording the same between passes. My second-pass brief used a harsher 1 to 4 scale and nearly everything came back 2, so it could only answer "worse or not"; the grades were not comparable with the earlier 1 to 5 medians.
- Round 8 worked on shared causes (tree-crown cover, per-Scene haze, rock fracture) and the strict mean stayed 2.39: graders still read every Scene as computer-generated. Meteor Crater, Dolomite Towers and Hoodoo Badlands hit the stop rule (two rebuilds, still 2) and were put to the owner.

**Owner zooms in (15 Nov 2026).** After round 8 the owner marked Hoodoo Badlands, Dolomite Towers and Wadi Canyon "needs work": "zooming in on the walls looks terrible, like the surface is inverted in places and heavy straight lines, this is a regression", and asked for 4K renders to zoom into. The 720p review renders and the graders had not shown it.

**Why:** the owner judges cliff faces close up, not only the whole picture. My read: any Scene with steep walls should be checked this way before it goes on the review page.

**How to apply:** before presenting a round, render cliff Scenes at `--width 3840 --height 2160` and look at wall crops at full size. Faults to look for: vertical streaks, sawtooth rims, ledges broken into knobs. A `--res 4096` cook does not sharpen walls (viewport mesh stops at 2048 cells).
