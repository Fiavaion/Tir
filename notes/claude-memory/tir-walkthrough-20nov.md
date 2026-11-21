---
name: tir-walkthrough-20nov
description: "20 Nov owner walkthrough of all 28 Scenes in the app: their answers, the A–E phase order, and how they now review (flying close in Play mode)"
metadata:
  node_type: memory
  type: project
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-21T12:00:00.000Z
---

On 20 Nov 2026 the owner stopped the automated render-and-grade loop ("we're going nowhere with this") and walked all 28 starter Scenes in the app themselves, mostly in Play mode, flying close to the ground. Their export (notes + 33 grabs) and form answers set the work that follows.

**Answers (all the recommended options):**
- Crags: rework the node and take it out of Scenes where cliffs are not the point.
- 3D view: no drawn lines (beds, joints, creases); soft grain only, "so the view shows what the export holds".
- River width: the slider is the width where the river is biggest; it narrows upstream with flow.
- River bends: inside bank and cut bank on flat floors; the river winds round spurs in valleys.
- Forest for Unreal: one greyscale map per kind of tree, written by every build and Send to Unreal, no extra node.
- Navigation: add Maya/Unreal Alt + left/middle/right alongside the current controls; Alt+L hold-and-drag moves the sun.

**Phase order, each starting only on the owner's word:** A lines, jagged rims, navigation, Alt+L; B rivers; C forest maps for Unreal; D start shapes (primitives that erosion then works on); E bake to an image, then paint, liquify-style push/pull and strokes.

**Why:** the graders and far review renders never showed what the owner sees up close: one-cell lines, sawtooth rims and crests, shadows with teeth.

**How to apply:**
- Assume a line or jagged-edge fault applies to every Scene unless the owner says otherwise.
- Check Scenes close up (a low, near camera or wall crops at full size), not only from the saved view. See [[tir-look-round-renders]].
- Judge the bare heights too: a hillshade of the built height map and a count of cells standing proud of both neighbours find faults the coloured view hides.
- Fix one-cell faults in the node that makes them, by making the edge at least about 2.5 cells wide; do not blur the output.
- Close looks without the app: `tir snapshot <scene> --at x,y --distance 0.05 --ground` orbits a point (metres from the north-west corner) and draws as Play mode does. Phase A finished 20 Nov (gate at `ce6a9d5`). Phase B (rivers) finished 21 Nov (gate at `33e2966`): smooth channels and shores, width varying along a river, bend banks, creeks that taper and end level with the low-tide water; tributary joins (plan slice 3) were not done. Still open after B: Table Mountain's straight plateau river, Scottish Glen's crease streams, Caldera wall striping. Phase C (forest maps) waits for the owner.
- Related: [[tir-owner-review-12nov]], [[tir-water-invariants]] (rivers phase), [[tir-dune-scenes-removed]].
