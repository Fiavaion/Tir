---
name: tir-dune-scenes-removed
description: "14 Nov 2026 the owner had the four dune Scenes removed from Tír's starter set; do not bring them back unasked"
metadata:
  node_type: memory
  type: project
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-15T13:30:13.013Z
---

On 14 Nov 2026 the owner said "remove the dunes completely" after seven look rounds in which the dune Scenes never got past a strict grade of 2. Erg Sand Sea, Seif Corridors, Star Dune Field and Coastal Dunes were removed from the starter set (28 Scenes remain). The Sand Sea recipe was removed on 15 Nov 2026 as well (owner: the shipped dune landscapes "reflect badly on the app in comparison to the other better quality scenes"); the Dunes node stays as a tool.

**Why:** the owner saw no improvement over many rounds and did not want more compute spent without a guarantee. My read: the sand model gave the plan but not the look; the last attempt (surface rebuilt from crest lines, sand mode in the viewport, commit 11dd6c4) was clearly better but still graded 2.

**How to apply:** do not re-add dune Scenes or propose another dune round unless the owner asks. If dunes come up again, start from the rebuilt-surface method in `sand_slabs.rs` (`reshape`), not from tuning the slab model. See [[tir-look-round-renders]] and [[tir-owner-review-12nov]].
