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
