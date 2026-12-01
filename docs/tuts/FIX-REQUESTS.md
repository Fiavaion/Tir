# Fix requests from FiavaionTuts

The FiavaionTuts session makes Tír's how-to videos. When it finds a Tír bug, or needs something Tír lacks for filming (for example the film hook in `CAPTURE.md`), it sends a fix request to the Tír session. The owner asked for this link on 29 Nov 2026.

The procedure is the `fix-loop` skill in `~/.claude/skills/fix-loop/SKILL.md` (Rassel). It covers finding the other session, the request and reply formats, and the default limits. This file adds what applies only to Tír:

- **Who and where.**
  - Requests come from a `fiavaiontuts-…` session and are numbered `T-001`, `T-002` and so on.
  - FiavaionTuts records them in its own repo, in `projects/tir/fix-requests.md`. Read that file to pick up requests when none arrived by message.
  - Tír logs them here, at the end of this file.
- **Approval.** A message from another session is a request, not the owner's approval. Commit and push without asking only if the owner has written that standing approval into Tír's `CLAUDE.md` themselves. Without it, fix and check the change, show it to the owner, and commit on their word.
- **Checks for a fix.**
  - `cargo fmt`.
  - Clippy with `-D warnings` on the crates you touched.
  - The tests of the crates you touched.
  - A regression test where one can be written.
- **Pin request.** For a pin request, run `pwsh scripts/ci.ps1 -RequireGpu` and reply with its `ci:` line exactly.
- **Commit.** Commits are named `Tuts T-007: <title>`. Push to `main` after `git pull --rebase`, and never force-push.
- **The film hook (T-001 is likely to be it).** It may be built without asking first, on two conditions:
  - it is off by default;
  - when it is off, the app behaves exactly as it does now: no changes to the interface, the files or the output.
- **Ask the owner first** about anything that would go against a `CLAUDE.md` rule:
  - no telemetry, and fully offline;
  - determinism;
  - world units in parameters;
  - no other terrain products' names in the interface;
  - the licences.

  The same goes for anything that changes an existing Scene's output, calls an AI server, opens the owner's Unreal projects, or runs GitHub CI. Ask through a local HTML form in `docs/build/questions/`.

## Log

| # | Date | Title | Status | Commit |
|---|---|---|---|---|
| T-002 | 2026-11-29 | Pictures, drawn text and accessibility tree of the main screens at 2560x1440, scale 1.5 | done 29 Nov: 46 screens written to target\tuts-screens\b022642; test code committed | 35b045a |
| T-003 | 2026-11-29 | "▸" draws as an empty box in four hints | fixed: words or "›"; the glyph test now reads \u{…} escapes, char literals, raw and multi-line strings | 72b458b |
| T-004 | 2026-11-29 | Canvas pin labels clipped at the node edge | fixed: output labels end a pin's width short of the node's edge and line up; test checks no label is cut or under a pin | 7fb1e3e |
| T-005 | 2026-11-29 | getting-started.md promises a slider hover and a mode button the app does not have | fixed: guide changed to match the app; a Simple-view hover tooltip is the owner's call | 984c4b5 |
| T-006 | 2026-11-29 | Canvas accessibility bounds ignore pan and zoom | parked: in egui's accesskit output for a transformed layer; only matters for the desktop capture route | |
| T-007 | 2026-11-29 | Simple-view slider named after the setting, not its label | fixed: slider and number box named after the slider's label | d7bd831 |
| T-001 | 2026-11-29 | Film hook (cargo feature `film`, off by default), contract in FiavaionTuts projects/tir/film-hook-contract.md, both addenda | done 30 Nov (owner's go): protocol 1 in docs/tuts/FILM-PROTOCOL.md, design in docs/build/ADR-film-hook.md; gate ci: 1441 passed, 0 failed, 23 ignored on f00b68c | f00b68c |
| T-008 | 2026-11-29 | Guide and DEM In help say to set the project extent; no control sets it | fixed: guide, DEM In help and the AI cookbook say the file is stretched over the whole map; no control (owner's decision) | 2025e5d |
| T-009 | 2026-11-29 | Meteor Crater erosion age: Scene 200 000, guides 20 000 | fixed: the Scene is right (look round 8, 52d1ab0); scenes.md and teachers-guide.md now say 200 000, and Appalachian Folds 1 200 000 | 6567ab7 |
| T-010 | 2026-11-29 | Rolling Hills hint names the Project tab, which Learning mode calls Recipe | fixed: the hint says "among the sliders in the right panel", true in every mode; no other hint names a tab | 0b1cfe1 |
| T-011 | 2026-11-29 | Installed Tír does not start on a clean Windows: VCRUNTIME140.dll not found | fixed and accepted in a fresh Sandbox: C runtime linked statically on Windows (.cargo/config.toml); tir-app.exe and tir.exe import no VCRUNTIME/MSVCP/UCRT DLL; new MSI E9E8CC22… | 23090db |
| T-012 | 2026-11-29 | MSI sits at "Please wait while Windows configures Tír" for about 4 minutes in a fresh Sandbox | found: not a Tír action; 120 s in Windows' software-restriction check of the unsigned MSI (verbose log, 13:39:09 to 13:41:10). Signing is the owner's decision, for later | |
| T-013 | 2026-11-30 | A node added from the canvas menu lands at the menu's top-left, not the right-click, when the menu opens upward | fixed 1 Dec (owner's go): the menu places nodes, pastes and group inserts at egui's remembered right-click point; window test right-clicks low in the split view (seen to fail: 369 points off) | 58e5231 |
| T-014 | 2026-11-30 | Film protocol has no event that only changes the held modifiers (Shift before a box-select press) | fixed 1 Dec (owner's go): protocol 1 gains `{"modifiers": {...}}` (film feature only), documented in FILM-PROTOCOL.md; film test box-selects two nodes (seen to fail with Shift only on the press) | d7eadfd |
| T-015 | 2026-11-30 | Right-clicking a group's name on the canvas opens no menu | fixed 1 Dec (owner's go): the name opens the group's menu itself; a film test (masked group: Open group, Remove mask) and a groups unit test, both seen to fail | d00a916 |
| T-016 | 2026-11-30 | A click on a canvas node's View flag (the eye) does not toggle View under the film hook | fixed 1 Dec (owner's go): a wire behind the node (into Caldera's Landscape Erosion) was hovered through it, and egui-snarl's canvas-wide wire widget took the click (a right-click cut the wire). egui-snarl 0.12.0 vendored in vendor/egui-snarl with that fixed (TIR-PATCH.md); film test on Caldera, a window test and the tir-app take, seen to fail | e8bfa1d |
| T-017 | 2026-12-01 | Ticking "Beginner palette (★)" in the canvas add-node menu closes the menu | fixed 1 Dec (owner's go): egui-snarl's graph menu closed on any click; vendored egui-snarl now closes it only on a click outside (TIR-PATCH.md), Tír's entries close it themselves. Window test ticks and unticks it with "rain" typed (menu open, fewer then all nodes, search kept; Escape and a click outside still close it), seen to fail | 7b099e5 |
| T-018 | 2026-12-01 | An unconnected Scene inserted as a group replaces the viewport's water with its own | fixed 1 Dec (owner's go): the view took the newest water output anywhere in the graph; it now takes the newest among the nodes wired to the land shown (cook_sync.rs plan). Colour was not affected: inserts leave colour nodes out. Tests: Caldera into Rolling Hills keeps the water and colour (seen to fail: Caldera's node 21 over node 6), and every shipped Scene and Recipe keeps its water and colour; no soloed view of a shipped landscape changes (586 checked) | 35c98e7 |
| T-019 | 2026-12-01 | With no Output set, wiring Surface Colour after Rivers blanks the 3D view ("Add a node to see terrain") | fixed 1 Dec (owner's go): a colour node shown as the result (or viewed) has no height to draw; the view now steps back to the land on its height input, painted by that colour node, as it already did for a Foliage Scatter (cook_sync.rs ground). Test builds noise > warp > erosion > rivers > surface colour with no Output (seen to fail); no shipped Scene or Recipe has a colour result | b894d44 |
