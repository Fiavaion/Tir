---
name: tir-overnight-build-decisions
description: "Owner decisions for the Tír one-shot build on 2026-10-28 (scope, kernels, UE, routing override) and toolchain quirks on this Mac"
metadata:
  node_type: memory
  type: project
  originSessionId: 6c3099e8-bafa-4c09-8bbf-38f14a8920d8
  modified: 2026-10-28T23:20:46.451Z
---

Tír one-shot build, night of 2026-10-28 (owner asleep, decisions taken via AskUserQuestion beforehand):
- Scope "Core demo": engine, canvas, viewport, ~30 nodes incl. erosion, undo+log, .tir format, export+sidecar, 5 Recipes with Simple view/reveal/Replay, headless CLI, Python UE fallback. Plugin is skeleton only.
- Kernels: WGSL via wgpu now (amendment A1 to PRD T5/T6); CPU canonical data with upload/readback (A2); canvas is egui-snarl (A3). Recorded in docs/build/PLAN.md.
- Repo: local git only, no GitHub push. All Proposed PRD decisions treated as ratified for this build.
- Routing override for THIS project only: Fable 5.1 orchestrates and writes core code (CEM posture); Sonnet agents for bounded slices/research; Opus `verify` for review. The global "Fable last resort" rule is suspended here by owner instruction.
- UE 5.8 installed at /Users/Shared/Epic Games/UE_5.8 during the night; headless `UnrealEditor-Cmd proj.uproject -ExecutePythonScript=... -unattended -nopause -nosplash` works on macOS 26 / Xcode 27.1 (about 25 s per run). No Python API creates a Landscape; PCG sample map `/PCG/SampleContent/SimpleForest/SimpleForest` contains one (needs PCG plugin enabled in the .uproject).

**Why:** the PRD is a multi-month M0–M6 plan; the owner wanted a testable demo in one night and explicitly revoked the milestone-by-milestone standing order and the model-routing rule for this project.

**How to apply:** keep the amendments visible when planning follow-ups (Metal 4/Slang/CUDA are deferred, not dropped); do not push to GitHub without asking; keep Fable-as-lead only while the owner says so for Tír.

Toolchain quirks: cargo is not on PATH; use `export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"`. egui-snarl 0.12 pins egui/eframe/egui-wgpu to 0.36 (wgpu 30). glam 0.34 projections live in `glam::camera::rh::proj::directx` (wgpu clip space; the vulkan variant renders upside down). wgpu default limit is 8 storage buffers per stage. See [[tir-ue-bridge-findings]] when written.
