# Tír — AI plan: sketches, reference images and a smarter assistant

Status: planned 31 Oct 2026, not started. Builds after the Advanced phases and the 31 Oct answers are merged; slices start only when the owner's open choices (form below) are answered. Extends PLAN.md amendment A7 (the assistant) and A8 (Scenes as the assistant's library).

**Owner request (31 Oct):** "feed in sketches and reference images and, using local or cloud AI, let the system build a network and masks to give an output; any other AI features that might help; is this a job for an MCP?"

**Owner request (2 Nov):** "a natural language description with optional reference image input can build a network for us; local (with RAG) and cloud inference should be options for the user." Covered by AI-2 and AI-3, with two additions:
- **Build from an empty canvas.** A description (plus an optional image) must produce a whole new network, not only edit an open graph. Start from the nearest retrieved Scenes or Recipes, then assemble and validate. Test: a fixed set of briefs → graphs that cook, pass the water check and the lints.
- **Cloud is a first-class choice, not just a fallback.** The user picks Local (Ollama + local RAG index) or Cloud (Claude) in the Assistant settings. Both use the same retrieval context and the same validation. On Windows the API key needs Credential Manager storage first (WINDOWS.md backlog 5). The cloud-for-student-images choice below still applies.

**Owner answers (2 Nov, [questions/tir-overnight-2026-11-02.json](questions/tir-overnight-2026-11-02.json)):**
- Providers: Spark (college gateway, default where reachable), Ollama and Claude, chosen in settings, never an automatic fallback.
- Spark models: assistant/building `agent`, quick answers/tutor `chat`, image judging `chat` (one image per request), RAG `embed` + `rerank`. Each is configurable.
- **Claude is for testing and benchmarking only.** The goal is local (Spark/Ollama) quality as close to cloud as possible. Add a benchmark harness: a fixed set of briefs (text and image) scored on the same checks (cooks, water check, lints, signature distance to the target), run on Claude as the reference and on local models with RAG and the validation harness, to measure the gap and track it.
- Small local vision model; fixed sketch colour key with a printable sheet; student images may go to Spark, and to Claude only if a teacher turns it on; photo → graph may add and remove nodes.
- Overnight 2–3 Nov: the Spark client, connection test and settings, plus AI-2 retrieval on Spark `embed`/`rerank`.

**Spark facts (gateway admin, 2 Nov):**

| Model | Runs | Images | Max answer | Context | Notes |
|---|---|---|---|---|---|
| `chat` | Qwen3.6-35B, reasoning off | yes (1.3 s) | 8k | 131k | default |
| `chat-think` | Qwen3.6-35B, reasoning on | yes (5.7 s) | 8k | 131k | |
| `agent` | Qwen3.8-27B, reasoning on | yes (25 s) | 8k | 131k | tools |
| `code` | Qwen3.6-35B, reasoning on | — | 12k | 131k | |
| `chat-balanced` | Nemotron-3.5-Lightning-30B | no (400) | 8k | 131k | open weights |
| `code-lightning` | same as chat-balanced | no | 8k incl. reasoning | 131k | give it ≥1–2k tokens or it returns empty |
| `chat-open` | Olmo-3.1-32B FP8 | no (400) | 4k | 65k | fully open; slow when busy |
| `image` | FLUX.2-klein-4B | — | — | — | generation; one at a time, queue it |
| `embed` / `rerank` | Nemotron-3.5-Embed-1B (1024-d) / bge-reranker-v2-m3 | | | | |

- The "tir" key allows all ten models. The key has no limits of its own; servers are shared (chat/think/code 16 at once, balanced+lightning 8 total, chat-open 8, agent 16, image 1). The owner has exclusive use of Spark (2 Nov), so concurrency is a setting (`spark_max_parallel`) bounded by each server's capacity: 16 for chat/think/code/agent, 8 for balanced+lightning combined, 8 for chat-open, and image queued one at a time. Default 8 for benchmarks and development. In a classroom, where many students share the servers, the teacher setting should lower it (2–4 per student). Always retry 429/502/503 with a short wait. Gateway timeouts are 600–900 s.
- Image input works on `chat` (fast), `chat-think` and `agent`, one image per request. So Spark covers vision; the small Ollama vision model is only for offline use.

**Spark large models (3 Nov, client done, preflight NOT run):** `large-deepseek`, `large-glm`, `large-180b` (context 65,536, answer 12,000) are selectable (`--model large-deepseek`). The client sends `chat_template_kwargs {"enable_thinking": false}` unless `SPARK_REASONING=1` or the `spark_reasoning` setting is on, allows 900 s, at most 2 requests at once, and says "model not loaded on the Spark server" when the gateway lists models but the model answers 500/502/503 or not at all. While a large model is loaded retrieval falls back to word overlap with a note. Preflight on 3 Nov 15:00-15:15: every model, `large-deepseek` included, answered HTTP 500 (vLLM "Connect call failed"), so nothing was loaded and the table below is still to fill in.

Preflight run 3 Nov (evening), `large-deepseek` (DeepSeek-V4-Flash, vLLM), one request each:

| Check on `large-deepseek` | Result |
|---|---|
| plain answer | HTTP 200, 4.7 s. With only `enable_thinking: false` the model STILL reasons (`reasoning_content` filled, 400 of 400 tokens spent on it, no answer). Adding `thinking: false` to `chat_template_kwargs` stops it ("Hi there!", 4 tokens). The client now sends both keys. |
| `response_format` json_object | pass, 4.2 s (`{"ok": true}`) |
| `response_format` json_schema (guided decoding) | pass, 5.9 s (schema-conforming object) |
| image input | pass, 9.4 s (described a 1x1 pink PNG correctly). `IMAGE_MODELS` not changed. |
| recheck 4 Nov, after the reload without speculative decoding | plain 0.6 s; json_object pass 4.2 s; strict json_schema with an enum array and `additionalProperties: false` pass 4.9 s (only enum values, no extra keys). Structured output did not hang, which supports the owner's diagnosis that speculative decoding caused the 3 Nov hang. |


## Decisions (orchestrator, 31 Oct)

1. **Home is `tir-ai`, not MCP.** The app must work offline for students without other AI apps, and the assistant already turns model output into validated, undoable `Action`s. An MCP server (`tir mcp`) comes last, as a thin wrapper over the same edit surface, so Claude Desktop / Claude Code can drive Tír too.
2. **The AI authors; it never generates terrain.** Every AI result is ordinary nodes, wires, Path strokes and Paint Mask layers saved in the project. Cooks stay deterministic, the water invariants still hold, and a student can open and change what the AI built.
3. **Plain code first, model only where judgement is needed.** Tracing a sketch into paths and masks is image processing; a vision model only labels ambiguous strokes.
4. **Local by default.** Ollama provides text, vision and embedding models. Claude stays opt-in (A7). A student's sketch or photo leaves the machine only if a teacher has turned cloud on for images, with a clear notice. This is children's data in schools.
5. **Every AI plan is checked before it is shown.** The water check and lints run on the planned graph, and the assistant fixes its own violations first.

## Phases

### AI-1: sketch → Paths and masks
- Input: an image dropped on the viewport or opened from a file (a drawing, or a photo of a paper sketch), placed over the terrain with corner handles; its extent is set in metres.
- A colour key (see the open choices) maps strokes: ridges and valleys become Path strokes with a profile; rivers become a Path into the Rivers Guide (steering only); lakes, forest and "mask here" fills become Paint Mask layers.
- Deterministic tracing: colour segmentation, then thinning and simplification into polylines in world metres, then Path points; region fill into mask strokes. The same image and settings always give the same strokes.
- Optional: a vision model labels unkeyed strokes ("probably a ridge"). These are shown as suggestions the student accepts.
- One undo step for the whole import. A new node `Sketch` (or an import action) keeps the source image in the project for re-tracing.
- Tests: synthetic sketches with known geometry give paths within a tolerance; determinism; nothing leaves the machine.

### AI-2: retrieval upgrade (the RAG part)
**Status (2 Nov, overnight):** text retrieval on Spark is built. `retrieve.rs` embeds Scenes and Recipes (the `tir corpus` examples) with `embed` (`query: ` / `passage: ` prefixes), reranks the best 8 with `rerank`, and keeps a hash-keyed index file in `cache/` that refills itself when the library changes (`tir ai-index` does it on demand and drops stale entries). Word overlap stays as the path when no provider is configured or the embedder fails. The fixed eval is `docs/ai/retrieval-eval.json` (32 query → Scene pairs), run live with `tir ai-eval`: hit@3 100% for embed and embed + rerank against 81% for word overlap (hit@1 88% / 91% against 62%). Not done: node help in the index, image embeddings, terrain signatures.
- Text embeddings (local Ollama embedding model) over Scenes, Recipes, the cookbook, node help and `tir corpus` examples, replacing word overlap in `retrieve.rs`. Kept as a cached index file that is rebuilt when the library changes.
- Image embeddings of every Scene's thumbnail and heightmap, so a reference photo retrieves similar Scenes directly.
- Terrain signatures per Scene, all deterministic and cheap: slope histogram, hypsometric curve, drainage density, relief, roughness by scale.
- Tests: retrieval quality on a fixed set of query → expected Scene pairs ("fjord" → glacial trough), with no regressions against word overlap.

### AI-3: reference photo → graph
- A vision model describes the reference (landform, rock, climate, season), then retrieval finds the nearest Scenes, then the assistant adapts that graph.
- Loop: cook, then compare signatures and `look.rs` vision judgement against the reference, then tweak parameters. Up to N rounds; each round is one undo step, and the student can stop at any round.
- Parameter tuning uses signature distance (deterministic) first; vision only judges the overall look.
- A reference heightmap or DEM needs no AI: it is the existing image input path.

### AI-4: tutor and plain-language masks
- Learning-mode tutor: "why is my river here?", "what does Erosion do?", answered from the graph, node help and the cook's water check, never invented.
- Plain-language masks: "north-facing slopes above 1500 m" becomes slope, aspect and height selector nodes the student can open.
- Teacher lesson drafting: "a lesson on how deltas form" drafts a lesson project that must pass `tir lesson-check`.

### AI-5: `tir mcp`
- A stdio MCP server exposing: read graph, list nodes and help, plan edits (the same JSON as the assistant), apply, cook a snapshot, and water check. Same validation and undo as the app; the project must be open or named explicitly.

## Open choices for the owner (ask by HTML form before AI-1)
- Local vision model to standardise on (size versus quality on school Macs).
- Sketch colour key: fixed (printed sheet for students) or teacher-defined.
- Cloud for student images: never, teacher opt-in, or per project.
- Should AI-3 change only parameters of a retrieved Scene, or also add and remove nodes?

## Fit with the rest of the work
After: the 31 Oct answers (in progress), the next notarised build, and the M6 hardening items (soak test, accessibility). AI-1 can run beside hardening because it touches separate files (`tir-ai`, a new import path, the viewport overlay). Each phase gets implement slices plus a verify pass, as before.
