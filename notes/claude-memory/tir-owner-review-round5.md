---
name: tir-owner-review-round5
description: "8 Nov owner review of all 32 Scenes - graders too generous (owner mean 2.53), fields opt-in, protected Scenes, review page has feedback store"
metadata:
  node_type: memory
  type: feedback
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-08T20:25:03.396Z
---

Owner reviewed every Scene on the review page (https://claude.ai/artifact/GYZjSmScsotDAFiwzXwRVQ, feedback in its db collection `feedback`, readable with ArtifactData). Plan and full verdict table: docs/build/ROUND5-PLAN.md.

- AI graders over-score: they said 2.75, owner says ≤2.5. Grade strictly; anything that reads as CG is 2 at most.
- Fields must be opt-in ("leave it not spoiled by man"); when on, irregular and detailed, never a brick/grid texture.
- Owner likes Glacial Trough (5), Mountain Lakes, Estuary Marsh, Crater Field, Guided Range (4): never regress these.
- Straight lines, stretched textures, stroked-path deltas and illustration-like dunes are the CG giveaways the owner rejects.

**Why:** the owner judges against real photos and found the self-grading optimistic.
**How to apply:** check protected Scenes before every merge; calibrate grader prompts stricter; ask for owner verdicts via the review page rather than chat. Related: [[tir-realism-pass]], [[tir-mvp-decisions]].
