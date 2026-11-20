---
name: tir-claude-bench-models
description: Tír Claude benchmarks use Haiku 5.5 and Sonnet 5.5 only; ask the owner before using Opus 5.5
metadata:
  node_type: memory
  type: feedback
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-03T12:38:54.187Z
---

Claude benchmark runs for Tír's assistant use only `claude-haiku-5-5` and `claude-sonnet-5-5`. If a benchmark would benefit from `claude-opus-5-5`, ask the owner first and don't run it until they say yes.

**Why:** the owner stopped an Opus run on 3 Nov 2026 (API cost; the key is theirs).

**How to apply:** pass `--model` explicitly on every `tir ask --provider claude` call and in every benchmark harness and agent brief. The key is `ANTHROPIC_API_KEY` in the git-ignored `.env`. Related: [[tir-ai-providers]], [[tir-ai-graph-goal]].
