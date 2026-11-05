# Session scorecard (CEM, Fable 5.1 orchestrator — owner override of the Opus-lead rule for this project)

| task | handled_by | why | effort | outcome | notes |
|---|---|---|---|---|---|
| Front-load owner decisions | self | judgement | med | done | scope, kernels, UE, repo, bridge depth, routing |
| API cheat-sheets (snarl/eframe/wgpu; UE headless) | delegated-research, Sonnet 5.5, med | reading-heavy, parallel | — | pending | |
| tir-core (graph, cook engine, undo/log, schema) | self | architecture; shapes everything downstream | high | passed first run; 3 clippy fixes | content-addressed cache keys replace explicit dirty flags |
| tir-nodes 42 CPU nodes + simulate | self | judgement on algorithms/params in world units | high | 1 test tolerance fix (blur) | generic every-node test caught nothing after that |
| WGSL kernels + HAL session | self | GPU/CPU parity needs one mind | high | 2 corrections (reserved word `pass`; 8-storage-buffer limit → 4 kernels) | |
| tir-io | delegated-implement, Sonnet 5.5, med | bounded, fully specified | — | passed first try | |
| tir-ue + Python fallback | delegated-implement, Sonnet 5.5, med | bounded, fully specified | — | passed; 1 deviation (nearest size snaps to common sizes) accepted; top-of-range clamp fixed by lead | |
| API cheat-sheets (egui/snarl/wgpu; UE headless) | delegated-research, Sonnet 5.5, med | reading-heavy | — | useful; caught the egui 0.36 pin | |
| tir-project, tir-learn (5 Recipes, lesson checker) | self | content + semantics | med | passed first run | |
| tir-cli + integration tests | self | — | med | passed first run | determinism test GPU vs GPU byte-identical |
| tir-viewport | self | wgpu specifics | high | 3 corrections (glam camera module; non-filterable R32F; wgpu clip space y-up reported by owner) | |
| tir-ui (egui app) | self | ambiguous scope, many moving parts | high | compiled with 3 errors; canvas empty until snarl state keyed per load; replay fallback node | screenshots used as smoke test |
| UE 5.8 headless verification | self | mixed research + scripting | med | import call succeeds; height change evidenced by export size; layer creation not possible from Python; texture patch component creatable | see ue-test/ logs |
| Fresh-context review of core/nodes | delegated-verify, Opus 5.5, high | second opinion | — | 20 findings, 1 blocker; 13 fixed by lead the same night, 7 recorded | scratch tests made the findings actionable |
| UE Python importer → texture patch | delegated-implement, Sonnet 5.5, med | bounded, needed UE runs | — | passed; 1 scale bug of the first script found and removed | left landscape untouched; lead added Z-range warning |
| Hydraulic spikes diagnosis | self | judgement (measured, not guessed) | high | 2 attempts: neighbour limiter did nothing; bank slippage fixed it; also found two GPU dispatch edits had silently missed | |

## Debrief
1. **Self vs delegated:** lead wrote core, nodes, kernels, HAL, project, learn, CLI, viewport, UI (≈85 % of code); Sonnet took io, ue, UE-script upgrade and two research briefs; Opus verify reviewed. Right in hindsight: the delegated slices were the fully specifiable ones and all passed first try.
2. **Hardest parts:** cook-engine cache-key design (confident); hydraulic erosion stability and GPU/CPU parity (confident after measurement); egui 0.36 + snarl integration and viewport clip space (the two owner-visible bugs came from here).
3. **Corrections:** text-replacement patches silently missing after `cargo fmt` (twice; cost GPU dispatch for noise/hydraulic until the bench exposed it); vulkan vs directx projection; snarl initial view state; reserved WGSL word; storage-buffer limit.
4. **Friction:** no Python API to create a UE landscape or edit layer; egui-snarl pinning egui 0.36; glam 0.34 moving camera helpers; owner was asleep so no decision could be checked mid-run (all taken under the amendments in PLAN.md).
5. **Routing flag:** Fable 5.1 was the lead by owner instruction for this project (global rule suspended); no Fable fallback call was needed; all agents ran at their defined tiers.

## 30 Oct 2026 (CEM, Opus 5.5 high lead)

| task | handled_by | why | effort | outcome | notes |
|---|---|---|---|---|---|
| River line / bank artefacts | self | non-obvious, needed measurement | high | 5 iterations (bluff → toe → reach cap → slope limiter) | first theory (bluff) was wrong; measuring the rmask fade band found it |
| Hoodoo grid grooves | self | debugging | high | fixed first try after diagnosis | receiver scatter, GPU parity kept |
| Seeds everywhere | delegated-implement, Opus 5.5, med | bounded, parallel | — | passed | default seed byte-identical |
| Advanced plan + phase 2–3 design | self | architecture | high | revised once after review | |
| Advanced phases 1, 2A, 2B, 3 | delegated-implement, Opus 5.5, med | multi-file slices | — | each needed one verify-fix round | undo traps recurred (slider clamp, box move, tint) |
| Materials M1 / M2 | delegated-implement, Opus 5.5, med, in parallel | disjoint sides of one contract | — | passed; 20 verify findings fixed in one round | M1 merged main itself |
| Unreal material e2e | delegated-implement | needed UE runs | — | passed 13/13 | agent saved an engine package; script fixed to save /Game only |

**Debrief.** Lead kept diagnosis, plans and synthesis; implement agents built every slice and verify reviewed each one. Each review found real defects, mostly undo traps and Unreal edge cases, so keep verify on every slice. Two agent-safety incidents (a desktop screenshot of another app; an engine file overwritten), both now forbidden in briefs. No Fable calls.

## 31 Oct 2026

| task | handled_by | why | effort | outcome | notes |
|---|---|---|---|---|---|
| Paths 5C River Guide | delegated-implement, Opus 5.5, med | multi-file slice | — | 5 verify rounds; merged after a lead lesson-text fix | carving replaced by steering only; bench guard, lake clamp |
| 5C final review | delegated-verify, Opus 5.5, high | merge gate | high | FAIL on lesson honesty only | 487-case whole-map probe, 0 water failures |
| Lesson cap + plan scope | self | 2-line fix | low | passed lesson-check and lesson test | max 1500 m |
| Merge, CI, notarise | self | | low | CI 499 passed; notarised | |

**Debrief.** The water rules were the hard part: four reviews in a row found real breaches (contour runs, perched benches, lake rises), and each fix needed a new gate case. Keep the whole-map water probe in reviews of anything touching routing. No Fable calls.

## 31 Oct 2026 (evening) – 1 Nov

| task | handled_by | why | effort | outcome | notes |
|---|---|---|---|---|---|
| Unreal crash diagnosis | self | needed judgement across logs | high | all dialogs predated the 07:19 fix; 0 crashes since | viewer script now passes the no-crash-report flag |
| Drawn River bends | delegated-implement, Opus 5.5, med | bounded slice | — | passed verify, merged 5b658a6 | |
| Reach 1500 m, lessons in picker, pull at real size | delegated-implement, Opus 5.5, med | three small owner answers, one slice | — | verify FAIL (5 findings), fixed in one round | `TirScaleAtPush` tag added for rescale in Unreal |
| Unreal splines + road meshes | delegated-implement, Opus 5.5, med | multi-file plus UE runs | — | 2 verify rounds; lead fixed the half-cell grid (`height.w`) | actor names ≥20 chars fail silently in UE; agent's CI total (437) came from a truncated log, real 506 |
| AI plan | self | architecture decision | high | written to docs/build/AI-PLAN.md | tir-ai home, MCP last, local by default |
| Final gate + notarise | self | | low | CI 524 passed; UE bridge and spline tests pass; notarised from 0fc9f6a | one flaky materials test, passed on rerun |
| Soak test harness (M6) | delegated-implement, Opus 5.5, med | bounded slice, long runs | — | passed; 2-hour soak 198 MB against 200 MB limit | 2 corrections: harness-only Metal autorelease leak (pool per frame), sampling metric |
| Hand-over docs (STATUS, WINDOWS, README, SOAK) | delegated-implement, Sonnet 5.5, low | prose only, facts specified | — | done | |
| Final merge + CI (1 Nov) | self | | low | merged to main; totals in STATUS.md | |

**Debrief.** Lead kept the crash diagnosis, the AI plan and the grid fix; implement agents built each slice and verify reviewed each. Verify kept finding real defects, including one the agent's own fix introduced (wrong grid size), so keep a mutant check on coordinate fixes. Never trust an agent's summed test count; re-read the log. No Fable calls.

## 4–5 Nov 2026 MVP night 1 (CEM, Opus 5.5 high lead)

| task | handled_by | why | effort | outcome | notes |
|---|---|---|---|---|---|
| Questions form, plan, decisions | self | judgement | med | done | 19 questions; owner answered before bed |
| Research (5 personas) | delegated-research, Sonnet, med ×5 | reading-heavy, parallel | — | done | one earlier research agent answered from memory; lead re-ran web searches |
| Audit (7 areas + UI pass 2) | delegated-scan-sonnet ×7 | rubric scans | — | done | Sonnet passes were shallow (skipped files); pass 2 needed for UI |
| Schema metadata (sections, levels, soft range, conditions, File kind) | self | shapes the details panel | med | passed; 1 clippy fix | |
| Audit fixes ×9 slices | delegated-implement, Opus/Sonnet | disjoint files, parallel worktrees | — | all merged | lead routed cross-slice follow-ups; merges mostly clean |
| Details panel + menus | delegated-implement, Opus | big UI slice, spec by lead | — | passed; 3 follow-ups | label-text merge marker rejected → explicit field |
| Play here | delegated-implement, Opus | bounded, research-backed | — | passed; 1 follow-up round | 3.7–4.2 ms frame at 1080p |
| Foliage nodes + export | delegated-implement, Opus | new module | — | passed; 1 follow-up | yaw sign corrected by the UE live test |
| UE plugin (3 slices) | delegated-implement, Opus | needed UE runs, probe projects only | — | passed | owner's editor never touched |
| Straight rivers (graded floors, mesh routing, round 3) | delegated-implement, Opus | long simulation work | — | passed; river_guide 25 → 0 failing | |
| Phase-gate reviews | delegated-verify, Opus high ×7 | fresh eyes on data safety | — | 5 FAIL → fixed; final PASS WITH FIXES → fixed | recovery needed a redesign (ownership model) after 4 patch rounds |
| Parallel test hang | delegated-implement, Opus | debugging | — | root cause: NVIDIA driver vs concurrent devices; shared device + watchdog | second cause: wgpu `std` feature |
| Scene re-baseline + Table Mountain + Strata ripples | delegated-implement, Sonnet | rendering/inspection | — | done | thumbnail tool made cross-platform |

**Debrief.**
1. **Self vs delegated:** about 10% self (schema, all routing and merges, decisions, notes), 90% delegated. That was right for throughput: up to 10 parallel worktrees. In hindsight, the lead should have prescribed the recovery ownership model on the first failed review, not after four patch rounds.
2. **Hardest parts:** the recovery data-safety design (now confident: ownership + liveness locks, reviewed); merging about 20 branches without breakage (confident: workspace check plus targeted tests after each); deciding which "owner questions" were really engineering calls (moderate).
3. **Corrections:**
   - Recovery: 6 review rounds.
   - Lesson take-back: 3 rounds.
   - Details-panel merge marker: label text → field.
   - One commit pushed with a clippy error, fixed straight away (pipe masked the exit code).
4. **Friction:**
   - The owner's own UE editor loaded the CPU all night, so timings were inflated.
   - The missing .NET SDK.
   - Python on Windows wrote CRLF.
   - Bash heredocs with apostrophes failed in the tool.
5. **Routing flag:** none above the ceiling; verify on Opus high, others on Opus/Sonnet medium.
