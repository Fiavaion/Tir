---
name: tir-seeds-everywhere
description: Owner wants a user-facing Seed param on every Tír node that uses randomness (30 Oct 2026), default seed must reproduce existing output
metadata:
  type: feedback
---

Every node with any randomness (noise, routing tie-breaks, bank roughness, scatter) gets a `ParamSchema::seed` param with the "New seed" button; no hidden fixed seed constants. Scenes get a promoted "Pattern" seed slider.

**Why:** the owner (30 Oct 2026): "we should have seed sliders and/or fields for as many parts of the application we can" so students get a different pattern from the same settings.

**How to apply:** when adding a node or new random stream, expose a seed; map seed → internal constant so the default seed keeps saved projects byte-identical. See [[tir-water-invariants]] for routing seeds (DRAINAGE_SEED).
