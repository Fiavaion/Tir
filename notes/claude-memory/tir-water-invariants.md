---
name: tir-water-invariants
description: "Owner-mandated water rules for Tír (29 Oct 2026): water never runs uphill or along hillsides; route on true ground with breaching, not filled lids; Rivers last; enforced by tests/water.rs"
metadata:
  node_type: memory
  type: project
  originSessionId: 6c3099e8-bafa-4c09-8bbf-38f14a8920d8
  modified: 2026-10-29T22:16:52.434Z
---

Water in Tír must obey gravity on the ground the viewport draws: never rises downstream, never stands above its banks, never traverses a valley side. Rivers route on the true ground (Priority-Flood *breaching*, `breached_surface` in simulate/flow.rs), shallow hollows (≤ `lake_depth`) become flat lakes, deeper ones are breached. Rivers is the last height-changing node (lint in tir-core/src/lint.rs). `crates/tir-cli/tests/water.rs` checks every Scene and Recipe; `--example water_check` / `river_lines` measure uphill and straightness.

**Why:** the owner saw rivers flowing uphill / along contours ("gravity defying") after several rounds of cosmetic fixes and called it foundational. Root causes were filled-lid routing (epsilon priority-flood → straight D8 lines and lid-crossing paths), a non-monotone level, and nodes changing the ground after Rivers. Also: the app's wgpu device used default limits (8 storage buffers) so GPU erosion silently failed in the app only — now requests adapter limits.

**How to apply:** never reintroduce routing over a filled surface for drawn water; judge rivers on CLI snapshots plus the water_check numbers, not by eye alone; erosion breached routing was the overnight follow-up (deep basins in ridged-noise bases otherwise force artificial gorges). See [[tir-realism-pass]].


**River Guide (31 Oct 2026):** the Guide input only steers between downhill receivers, never carves (owner decision). The bench guard (`keep_off_benches`) reverts steering above any perched cell, which is all or nothing: the guided river vanishes on plains above about 19%. The lake clamp `.max(hmin - 50.0)` must stay. Gates: tests/river_guide.rs, which must use the LAST non-bypassed Rivers node.

**Straight rivers (4 Nov 2026):** D8 grid bias makes ruled straight courses. Fix it in the routing (a seeded D-infinity draw for receivers, strictly lower neighbours only, as in Erosion, Rivers `wandering_receivers` 82c077a, and Landscape Erosion work in progress) and in erodibility variation. Adding noise to the finished height does not work: rivers stay in the wide upstream swale, and large noise makes lumps and perched water.
