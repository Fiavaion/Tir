---
name: tir-realism-pass
description: "Owner verdicts 29 Oct 2026 on look (must be Gaea-grade, be 'excited'); what gave the look (erosion, strata/plateau, rivers+sea water, surface colour, lit viewport, per-scene low sun); the 30 Scenes + cookbook that feed the assistant; the snapshot/contact-sheet loop; 1024² preview; assistant design (Ollama default, Claude opt-in)"
metadata:
  node_type: memory
  type: project
  originSessionId: 6c3099e8-bafa-4c09-8bbf-38f14a8920d8
  modified: 2026-10-29T14:19:17.946Z
---

Owner verdicts on 29 Oct 2026, in order: Recipes "like an abstract graphical representation" (morning); mesa and volcano "still bad", more presets, Gaea gallery/playlist as the bar, AI embedded with local + cloud (midday); "sand sea repetitive, the others not good enough, we have to be good on these before UE integration" (afternoon); "dunes are still bad, we should be able to use over 512 on this laptop, I want to be excited … make 30 scene files and use this phase to learn how the application works; this feeds the AI" (evening). Gate before UE work: presets must look right at the preview the app shows.

**Why:** the look is the product's credibility; the owner judges by the in-app preview, not by 1009² snapshots.

**How to apply:**
- Judge by rendering: `tir snapshot <proj.tir> --out x.png --res 505` (app preview was 512; now 1024 default) and `scripts/scene-shots.py [slugs]` → contact sheet via `tir contact` (six to nine scenes per image saves context). Scenes live in `scenes/specs/*.json` → `scripts/mkscene.py` → `scenes/<slug>.tir` (compiled into tir-learn; File → Open Scene). Use `/opt/homebrew/bin/python3` (3.15) for tomllib; system python is 3.9 without PIL.
- What fixed the look: stream-power erosion (per-drainage-tree parallel, routed over sink-filled surface, channels cut gorges), strata hardness, plateau, rivers/sea water drawn by the viewport, surface_colour (bands from the shore, relief-scaled beach, barren biome), and above all a **low sun per scene** (dunes need 16–24° across the wind): projects carry `[view]` (sun, haze, camera) that app and snapshot apply.
- Dunes: `form` transverse/barchan/linear/star; big transverse + small barchans on top + sand-sheet noise + thermal 33°; star dunes must skip thermal settling. Still slope-discontinuity dotted crests at 505.
- Known traps: ridged noise makes deep closed basins → lakes or (with fill_sinks) flat floors; tilt with slope_ramp. Beach band on flat plains; sea scenes need `sea_level` on surface_colour. Explicit diffusion must never cap sub-steps (NaN).
- Assistant (`tir-ai`): prompt = node library + `docs/ai/cookbook.md` (field guide, keep it updated when learning something) + 3 nearest Scenes/Recipes by word overlap + graph; `tir corpus` exports 41 brief→edit-list examples. Ollama on this Mac: `qwen3.6:35b` (think:false, ~2.5 min first load) builds a star-dune scene from an empty project correctly. Claude provider is opt-in (PLAN A7 exception to offline).
- Status/plan: `docs/build/STATUS.md` evening section, PLAN amendment A8. Next: GPU erosion for 4k builds, then UE integration. See [[tir-overnight-build-decisions]].
- 30 Oct 2026 Unreal verdict: starter grass is fine. Real-size Scenes (River Gorge 9 km) are too big to walk around in Unreal; scale options sent to the owner in docs/build/questions/2026-10-30-decisions.html.
