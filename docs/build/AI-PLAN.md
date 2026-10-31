# Tír — AI plan: sketches, reference images and a smarter assistant

Status: planned 31 Oct 2026, not started. Builds after the Advanced phases and the 31 Oct answers are merged; slices start only when the owner's open choices (form below) are answered. Extends PLAN.md amendment A7 (the assistant) and A8 (Scenes as the assistant's library).

**Owner request (31 Oct):** "feed in sketches and reference images and, using local or cloud AI, let the system build a network and masks to give an output; any other AI features that might help; is this a job for an MCP?"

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
