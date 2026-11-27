---
name: tir-audit-2026-11
description: 11 Nov 2026 unattended audit of Tír — how to draw the UI headless, what was learned, what the owner asked for
metadata:
  type: project
---

On 11 Nov 2026 the owner asked for an unattended audit of the code and UI/UX ("see what you can find and improve, without input, show me the results artifact when done"), and said they did **not** want to be shown the round-6 review page after that round. See [[tir-owner-review-round6]].

**Why:** the owner wanted to judge what the lead model finds on its own; a review page they did not ask for is noise.

**How to apply:**
- To see the interface without a desktop screenshot (see [[tir-agent-safety]]): `TIR_UI_SHOTS=<abs folder> cargo test -p tir-ui --lib ui_shots -- --ignored --nocapture` writes 27 PNGs. `crates/tir-ui/src/window_tests.rs` clicks and types in the real window. Enlarge crops 4x before trusting small text in a picture.
- Measure an agent's performance claim before fixing it: "Rivers is quadratic at wide mouths" measured 33 s against 35 s, so the rewrite was dropped.
- Bash-tool heredocs collapse a double backslash to one. For scripts that need literal backslashes use the Write tool or `chr(92)`.
- Open audit decisions (north convention, frozen nodes not saved, channel nodes seeded by grid, graph legibility, Blend normalising B, 8-bit gamma, recipe layout, old worktrees) are in `docs/build/STATUS.md`.
- Build only a review page the owner asks for; round-6 renders are kept in `.scratch/review-r6/`.
- Never point a worktree's build at the main `target` folder (`CARGO_TARGET_DIR`): cargo's dep-info paths are relative, so the main tree then reuses artifacts built from the worktree's sources. It made the gate run a test binary holding old `tir_bridge.py`. Cure: `cargo clean -p <every workspace crate>` and re-run.
- 12 Nov 2026 follow-up ("do both"): cook-engine fix landed at `af7fe5d` (a cook stops at a cached result; cached results carry upstream warnings). Round 6 review page rebuilt at the usual address (https://claude.ai/artifact/GYZjSmScsotDAFiwzXwRVQ, collection `feedback_r6`); strict grade mean 2.31. Audit decisions wait in `docs/build/questions/2026-11-12-audit-decisions.html`.
- Review page recipe: scratchpad `review/make_page_r6.py NOW LAST notes.json` plus `page_r6_template.html`; graders are three `scan-sonnet` agents writing `grade_r6_*.json`. Tell graders to view every real photo: one viewed only `real1.jpg`.
- 14-15 Nov 2026: the owner answered the form (recommended option on seven; Blend and node-title legibility skipped, so unchanged). All seven carried out on `mvp/night-1` at `14c4b51`; details and known limits in `docs/build/STATUS.md`. North is +y for node settings; channel nodes plan on a fixed 1024-cell grid; frozen results live in `<project>.tir/frozen/`. The worktree-removal rule the owner chose: remove merged and clean, list the rest.
- 15 Nov 2026 correction: "north is +y" (my recommendation on the form) was wrong against the screen, export and Unreal. Owner's rule: the app follows standard apps and above all Unreal, minimal friction between apps. Final convention (`33930b1`): north is the top of the map (row 0, Unreal -Y), bearings clockwise from north. Check a convention against Unreal and the screen before recommending one.
