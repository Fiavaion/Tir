---
name: tir-owner-review-round6
description: "11 Nov owner review of look round 5 (mean 3.21): dunes need a full rethink, \"refs more detailed\" on 12 Scenes, noise-driven cover reads CG"
metadata:
  node_type: memory
  type: project
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-11T11:41:52.462Z
---

The owner reviewed round 5 on 11 Nov 2026. Their mean was **3.21**; the strict AI grade was 2.22, so the grader is now harsher than the owner. Plan: `docs/build/ROUND6-PLAN.md`. Feedback export: scratchpad `review/owner_r5/`.

- **Dunes (all four):** "the way you are approaching the sand is not working… reworked completely… something is broken". Tuning the analytic forms has failed twice; rethink the method.
- **"The ref images look more detailed":** said of 12 Scenes. This is the most common complaint, so a fix that lifts many Scenes at once pays most.
- **Noise-driven cover reads as CG:** grass, marsh and terrace cover must follow the landform, with no dithered edges. Mountain Lakes and Estuary Marsh both dropped from 4 to 3 for this reason.
- **Approved:** Alpine Massif (5), Crater Field (5), Icecap Nunataks. Tundra Lakes was rejected.
- **Don't regress:** anything graded 4 or 5.

**Why:** the owner judges against real photos and rejects random noise as a placement driver.

**How to apply:** each look slice compares against the references, re-renders the 4–5 Scenes before merging, and reports the root cause rather than describing tuning. Builds on [[tir-owner-review-round5]] and [[tir-realism-pass]].
