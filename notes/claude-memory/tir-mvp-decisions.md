---
name: tir-mvp-decisions
description: "Owner's MVP definition and night-1 decisions (4 Nov 2026) — student loop + pro tool, no tech debt, details panel, Play here, foliage via PCG, C++ UE plugin"
metadata:
  node_type: memory
  type: project
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-04T20:10:59.690Z
---

Owner decisions, 4 Nov 2026. The answers are in `docs/build/questions/tir-mvp-2026-11-04.json` and the plan in `docs/build/MVP-PLAN.md`.

**The MVP has two parts:**
- **Student loop.** A student goes from a Scene to the node settings, walks the result in first person, then pushes it to UE 5.8 with materials and foliage, in under an hour and without help.
- **Professional tool.** It must also be good enough for professional work, Gaea or World Machine class.

Learning, Standard and Advanced modes bridge the two, and student quality should come as close as possible to professional.

**"No technical debt ever":** fix every audit finding, and never label anything "deferred".

**Branch:** work goes on `mvp/night-1`, stacked on `overnight/structural-pass`. Nothing goes to main without the owner's approval.

**Feature choices:**
- **Details panel:** Unreal-style, with every setting in folding categories, a filter, and reset buttons.
- **On-node sliders:** off by default.
- **Learning mode:** Recipe sliders on the first tab.
- **Play here:**
  - Controls: WASD or the arrow keys move, the mouse looks, Space jumps, G toggles fly mode, Esc exits.
  - The walker: 1.8 m tall, 1.4 m/s walking, 6 m/s running, a 45° slope limit, wades and swims in water, stopped at the map edge.
  - Entry points: right-click on the 3D or 2D view, right-click on a node, F5, and a Play button.
- **Foliage:**
  - Named layers, each a density map, sent to UE through a PCG template.
  - Placeholder meshes that can be swapped in one place per layer.
  - Previewed in Tír.
- **UE integration:** a C++ editor plugin, with the Python bridge kept as a fallback.

**Re-baselining:** after the overhaul, re-baseline the AI bench and the look scorecards. The invariants stay as hard tests.

**Spark GLM:** waits for the owner. Make no Spark calls overnight.

**Why:** the owner judged the app "a good starting point, not an MVP".

**How to apply:** judge every change against both halves of the MVP. See [[tir-ai-graph-goal]] and [[tir-unreal-bridge]].
