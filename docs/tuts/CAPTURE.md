# Filming Tír: facts for the FiavaionTuts session

This file is for the FiavaionTuts session that makes Tír's how-to videos. That session only reads this repo. When it needs something changed in Tír, it sends a fix request (see `FIX-REQUESTS.md`).

## What to film

- **Version.** Film release `v0.1.0`, which is commit `b022642`. Pin it in `project.json`. Later fixes land on `main`, and each fix reply gives the new commit to pin.
- **The product.** Tír is an offline, node-based terrain generator for Windows PCs and Apple Silicon Macs. It needs a real graphics card and does not run on a software adapter. Users start from a Recipe or a Scene, then shape the land and export it to Unreal Engine 5.8 or as heightmaps.
- **What users already read.** The user guides are in `docs/guide/`: `getting-started.md`, `scenes.md`, `advanced-mode.md` and `teachers-guide.md`. The release notes are `docs/RELEASE-NOTES-0.1.0.md`. Use these for the survey: they name the features the way users see them.
- **Modes.** Tír has three modes: Learning, Standard and Advanced. Each one shows more of the app than the one before.
- **Main areas.**
  - Simple view and the node graph.
  - Recipes, Scenes, Lessons and Replay.
  - Paint, Path and Sculpt strokes, and Bake.
  - Play mode ("Play here").
  - Build / Export.
  - The Unreal tab and Unreal kit.
  - The Assistant.
- **Built-in Recipe slugs.** `start-shapes`, `rolling-hills`, `desert-mesas`, `volcanic-island`, `alpine-range`, `river-valley`, `archipelago`, `highland-moor`, `canyonlands`, `badlands` and `fjord-coast`.
- **Scenes.** Example projects are in `scenes/*.tir`, for example `caldera.tir`, `river-gorge.tir` and `scottish-glen.tir`. They are the demo data. Copy them into the sandbox. Never film the owner's own projects.

## Saying it

- **Pronunciation.** Tír is said "Teer", like "beer", with a long *ee*. Always spell it with the accent: Tír.
- **Units.** Every parameter is in world units: metres, degrees and years. Narration says "a 200 metre cliff", never pixels or iterations.
- **Other products.** Don't name other terrain products in videos or on-screen text.

## Running it for capture

- **Build.** Build the pinned commit from a copy, for example with `git archive b022642`. The build command is `cargo build --release -p tir-app`, and the program is `target\release\tir-app.exe`. The Windows installer made from that commit is `target\package\Tir-0.1.0-x64.msi`.
- **Sandbox.** Always set `TIR_HOME` to an empty folder that belongs to the take. Tír then keeps settings, Recipes, Scenes, Lessons, autosaves and the Unreal bridge folder only there. Never run Tír against the real `Documents\Tir`. A fresh `TIR_HOME` also means no "recover your work?" offer at launch.
- **Start-up variables.** These are read once at start-up and documented in `docs/build/ENV.md`:

  | Variable | What it does |
  |---|---|
  | `TIR_MODE=learning\|standard\|advanced` | Starts in that mode. |
  | `TIR_RECIPE=<slug>` | Opens that Recipe at launch. |
  | `TIR_START=graph\|replay\|lessons` | Opens that view at launch. |
  | `TIR_ASSISTANT=1` | Opens the Assistant panel. |
- **Same result every time.** The same graph and the same inputs give byte-identical terrain. A take that resets `TIR_HOME` and the project gets the same picture every run.
- **Cook timing.** Cooking runs in the background, and the window never waits for it. A shot that changes a parameter must wait until the viewport has finished updating; the "Preparing view…" text disappears when it is done. Large sizes (4K) take seconds, not frames.

## Driving the interface

Two ways to drive it are open today. Choosing between them is a tuts Decision.

1. **On the desk, through UI Automation** (the `desktop` kind). Tír is built with eframe's `accesskit` feature, so on Windows its widgets show up in the UI Automation tree: buttons, labels, sliders and text boxes, by their visible text. It has not yet been tested with tuts's UIA reader. Node bodies on the graph canvas are drawn by egui-snarl and may not all be named. Check the tree at the capture size before writing shot lists. This way uses the real mouse and screen.
2. **Without a window, through a film hook in Tír** (like the `imgui` kind; recommended). Tír can already run its whole window without showing it:
   - `crates/tir-ui/src/ui_shots.rs` draws the app on the GPU;
   - tests feed it key presses and clicks;
   - it writes PNG frames.

   A film hook would build on that. It would read a take script, find widgets by label, advance a film clock 1/fps per frame, write frames at a fixed size, answer file dialogs itself, and quit cleanly, with no desk input. Tír does not have it yet. Write the hook's contract as a fix request, and the Tír session builds it.

To see what the interface looks like without a desktop screenshot, run:

```
TIR_UI_SHOTS=<folder> cargo test -p tir-ui ui_shots -- --ignored
```

It draws each main screen off-screen and writes one PNG per screen to `<folder>`.

## Never press

| What | Why |
|---|---|
| **Assistant: Ask, and Settings: Test connection** | They call an AI server. Calls to the owner's server are not approved, and Tír makes no calls to outside AI services in videos. Show the panel, but never send. |
| **Settings → AI keys** | No key may ever be on screen. |
| **Unreal tab: Send now, Pull landscape from Unreal** | These only run against a probe Unreal project, never the owner's projects. Film them only with a probe project the owner has approved. |
| **Open folder** (Build / Export, `crates/tir-ui/src/panels/build.rs:272`) | They open File Explorer. |
| **File dialogs** (Open project, Save project folder, picking an image or file) | They open the operating system's dialog. The film hook answers them itself; on the desk, keep them off camera. |
| **Paths with a personal name** | On the desk, keep any path that shows a personal user or folder name out of frame. A sandbox path under the user's profile does that. |

## When something is wrong in Tír

Don't work around a Tír bug in the video, and don't edit this repo. Send a fix request (`FIX-REQUESTS.md`).
