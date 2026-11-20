---
name: tir-ai-providers
description: "Tír AI providers (2 Nov 2026): Spark college gateway default, Ollama, Claude only for benchmarking; aim for local parity with cloud"
metadata:
  node_type: memory
  type: project
  originSessionId: 49d73aa6-1f16-4238-9799-b10a66449671
  modified: 2026-11-04T14:20:29.696Z
---

Owner decision 2 Nov 2026: Tír offers three AI providers, chosen in settings, with no automatic fallback. They are Spark (the college's OpenAI-compatible LiteLLM/vLLM gateway on the tailnet, key in `SPARK_API_KEY` via the git-ignored `.env`), Ollama, and Claude. Claude (Anthropic API) is for testing and benchmarking only. The goal is local quality as close to cloud as possible, reached with RAG and the validation harness, and measured by a benchmark of fixed briefs.

**Why:** school data stays on college servers; the Spark brief forbids cloud fallbacks and telemetry.

**How to apply:** never hard-code or log keys; never ask the owner to paste keys into chat (they set env vars or `.env` themselves). Spark limits: about 8k output tokens (12k for `code`), under 60k context, parallel requests configurable up to server capacity (owner has exclusive Spark use, 2 Nov; lower it for classrooms), 120 s timeouts (300 s for `agent`/`chat-think`), retry 429/502/503, "query: "/"passage: " prefixes for `embed`. The owner runs the Spark servers; changes to the key go through their Spark Claude Code instance (give them a prompt). The "tir" key allows 10 models, including chat-balanced, chat-open, code-lightning and image. The model table, image support and limits are in docs/build/AI-PLAN.md. See [[tir-agent-safety]].

**Large models (3 Nov 2026):** the same key and gateway (port 8443, not 8000) also cover `large-deepseek` (DeepSeek-V4-Flash), `large-glm` (GLM-5.3-Flash) and `large-180b` (Qwen3.8-Flash-Next 180B). They have a 65k context, 12k max answer, and keep prompt plus answer under 60k. Only one loads at a time, across both Sparks, and while it is loaded every everyday model is down (chat…code-lightning, embed, rerank, image), so RAG search fails. The owner arranges swaps (5–30 min); check with a one-line request, since GET /v1/models lists names whether loaded or not. Send `chat_template_kwargs: {"enable_thinking": false}` unless reasoning is wanted. Send at most 1–2 requests at once, with timeouts of 900 s or more, and retry 429/502/503 with backoff. Hardware is shared with the Lasair benchmark. DeepSeek ignores `enable_thinking`; also send `thinking: false` (spark.rs). 3–4 Nov: the DeepSeek hangs came from speculative decoding (draft-ahead), not structured output; the owner now loads it from `recipes/kbcad-deepseek-v4-flash-nospec.yaml` (slower, about 30 s per brief). Tool calling was verified on DeepSeek; json_object, image input, GLM and 180B are unverified, so preflight them and record the result.
