---
name: tir-ai-graph-goal
description: "Owner's goal for Tír AI generation — brief in plain language → a full node network that matches it (layout + materials)"
metadata:
  node_type: memory
  type: project
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-03T12:30:57.634Z
---

Owner (3 Nov 2026): the assistant's job is to build a node network that gets close to the user's description, including spatial layout and materials. Benchmark brief: "mountain ranges around the edges, a massive fresh impact crater in the centre, lava-like textures inside the crater." The owner expects e.g. a square Path → mountain height for the edge ranges, plus a separate Crater node in the centre.

**Why:** generation from a brief is the product's AI value, not just editing existing graphs.

**How to apply:** judge assistant work by whether the cooked result matches the brief's layout and materials. Gaps found on 3 Nov: the assistant cannot set Path points ("drawn by the student"), Blend takes only two inputs (the model dropped the crater while rewiring), the plan validator allowed a colour node as output ("no height"), there is no masked lava material (the volcanic biome is global), and there are no Recipe examples of edge-ring layouts. Related: [[tir-ai-providers]].
