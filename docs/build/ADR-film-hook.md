# ADR: Film hook for the how-to pipeline

**Status:** accepted, built (fix request T-001; owner's go 30 Nov 2026). Part 1: the hook, its
clock, its guards and the protocol's frame loop. Part 2: the frame reply's `a11y`, `texts` and
`state`, `project`/`unproject`, the film clock for the two remaining date reads, and the
`tir-app` smoke test.

**Contract:** FiavaionTuts `projects/tir/film-hook-contract.md` (read only, in that repo), with
its two addenda. The protocol as built: `docs/tuts/FILM-PROTOCOL.md`.

## What

`tir-app --film` runs the whole app with no window. A driver in another process (FiavaionTuts,
`pipeline/capture/egui/`) writes one JSON request per line on the hook's stdin; the hook draws
one frame per request off-screen on the GPU and answers with one JSON line on stdout, followed
by the frame's RGBA pixels when asked. The app has its own clock, opens no dialog or window, and
nothing leaves the machine.

## Why

FiavaionTuts films Tír's how-to videos with nobody at the desk. Driving the real window would
need the desk's mouse and keyboard, the wall clock and the system's dialogs, none of which
repeat. Drawing the app off-screen (as `ui_shots.rs` already does for the interface pictures)
and feeding it input frame by frame makes every take exact and repeatable.

## The feature gate

- A cargo feature `film` on `tir-ui` and `tir-app` (`tir-app/film` turns on `tir-ui/film`,
  which turns on `tir-ai/film`). Off by default. No release, installer or CI script passes it
  (`scripts/ci.ps1`, `scripts/ci.sh`, `scripts/package-windows.ps1`; `packaging/` builds what
  `package-windows.ps1` built). No new dependency.
- Built without the feature, the app is exactly as before: the same interface, files and
  output, no `--film` flag, and no film code in the binary (the `film` module, the guards and
  the `--film` check are all `#[cfg(feature = "film")]`).
- FiavaionTuts builds a `git archive` copy of a pinned commit with
  `cargo build --release -p tir-app --features film` (the archive carries its own commit hash).

## The clock seam (the one always-compiled change)

`crate::clock::now()` in `crates/tir-ui/src/clock.rs` is the one clock the app's own timers
read, with `crate::clock::since(t)` beside it for "time since". **With the feature off,
`now()` is exactly `std::time::Instant::now()` and `since(t)` is exactly `t.elapsed()`
(`now().saturating_duration_since(t)`): release behaviour is identical.** Under the hook,
`now()` is the film clock: the take's start plus frame n / fps.

Timers routed through it: the status line's cook seconds (`cook_sync.rs`, `panels/status.rs`),
Bake to image's seconds (`bake.rs`) and the My Presets rescan (`groups_ui/view.rs`). Everything
else the app times already runs on egui's frame time (`RawInput::time`), which the hook sets to
n / fps with `predicted_dt` = 1 / fps: tooltips and animations, the status line's clearing,
autosave, the heartbeat's frame wake-up, Replay's pacing, the lesson panel and Play mode's
movement. `tir-learn` times nothing.

Left on the wall clock on purpose: cooking (its own threads, as the contract says), file
timestamps (recovery copies, heartbeats, the crash log), the heartbeat's write throttle (a
liveness signal other Tír processes read), and test-only waits. The two date reads that change
what a take shows or writes, the "New seeds" salt (`core_state.rs`) and a preset's staging
folder name (`presets.rs`), take `film::stamp()` (the film clock's nanoseconds) under the hook,
so two takes match; off the hook they read `SystemTime` as before.

## What is guarded, and how

Every guard is a `#[cfg(feature = "film")]` block that does nothing unless the hook is running
(`film::RUNNING`, set only by `tir-app --film` or the hook's own tests).

| Reached | Under the hook |
|---|---|
| OS window | None is made: no eframe, no winit. The device is a high-performance hardware adapter made without a surface (`film::device`), never a software one; the app is drawn by `ui_shots::Shots` with Tír's paint callbacks (3D viewport, thumbnails, Play). |
| File dialogs (`jobs::pick_folder`, `pick_file`, `save_file`; `materials_ui::start_pick`) | Asked of the driver: the frame reply's `dialog` names it from the frame that asked, the worker waits for a `dialog` answer, and the app keeps drawing. A path outside `TIR_HOME` is refused. No `rfd` dialog is made. |
| Message dialog (`crash::launch`) | The message goes to stderr and the app exits 3. |
| Open folder (`platform::open_folder`) | Not run; reported in the frame's `opened`. |
| Links (`OpenUrl`), clipboard (`CopyText`) | egui's platform output is never acted on (there is no eframe); reported in `opened` and `copied`. |
| `ViewportCommand`s | Not acted on; reported in `commands`. Close ends the take. |
| Network and keys (`tir-ai`) | `tir_ai::offline::set(true)` before the app is made. Every request (Ollama chat, models and embeddings, the Claude API, Spark) fails at once as a refused connection does, with its usual words (`... connection failed`); Spark's key is never read (`SparkConfig::discover_in` answers "not set up"); the key store's helpers (PowerShell DPAPI, `security`) are never started and answer with their "no key store" words. So Ask and Test connection fail at once with their normal error text. |
| stdout | Only the protocol: no `println!` is reachable from the app (checked: library code prints with `eprintln!` only). |
| Quit | `{"quit": true}`, a Close from the app, or stdin's end: the loop returns at once, no unsaved-changes question, no recovery copy, exit 0. |
| Unreal bridge | Confirmed: it writes only under `TIR_HOME/Bridge` (or `TIR_BRIDGE_DIR`), `tir_ue::bridge::bridge_dir`. |

`tir-ai` got its own `film` feature with a runtime switch because it is the least code: one
flag tir-ui sets, checked at the six request sites and two key-store helpers, rather than
threading an "offline" setting through every provider.

The commit in the hello comes from `film/commit.txt`, which holds `$Format:%h$` and is marked
`export-subst` in `.gitattributes`: `git archive` (how FiavaionTuts builds, with no repository
for a build script to ask) writes the short hash into it. In a checkout the placeholder stays
and `TIR_FILM_COMMIT` at build time (`option_env!`) stands in, then "unknown". No build script.

## The frame reply's contents (part 2)

`film/report.rs` builds `a11y`, `texts` and `state` from `Shots` and the app after each frame.

- **`a11y` and `texts`** reuse what the tutorial screens (`tuts_screens.rs`) already wrote:
  the tree walk that applies every accesskit transform from the root down (egui's root scales
  points to pixels) moved into `Shots::a11y_nodes`, which also carries each node's window title
  down the tree; the half-point cut test moved to `ui_shots::cut`. `tuts_screens` uses both, so
  its JSON is unchanged.
- **The canvas** is drawn on egui-snarl's own layer, panned and zoomed, and its accesskit bounds
  leave that transform out (T-006). So its parts are marked where Tír draws them: the flag
  buttons, title and lock badge (`Viewer::flags`, `show_header`), the thumbnail (`show_body`),
  each pin's row (`Viewer::pin`) and a group's title bar and collapse button (`group_header`)
  call `film::mark_*` (film-only blocks), which moves the rect onto the screen with the layer's
  own transform (`Context::layer_transform_to_global`, set by snarl before any node is drawn)
  and keeps it for the frame. Node and group rects come from the canvas's own
  `CanvasView::rects`/`frames` through `shown_at` (as the tutorial screens do). The marks are
  cleared before each frame and only kept while the hook runs.
- **Pin centres:** egui-snarl 0.12 keeps its pin positions private (`PinResponse` in its draw
  loop), so a pin's centre is the circle drawn on its row nearest the node's edge on its side
  (`Shots::circles`, shapes already on screen), else that edge at the row's middle. snarl
  centres the pin on the row, so the two agree.
- **`state`** reads the app's fields directly (mode, project, view, panels, picker, cook as
  `Shots::settle` judges it, status, extent, viewport, the Path, Shapes, Paint and Sculpt
  editors, the lesson, Replay). The lesson's Modify check is worked out once per (revision,
  lesson, step), as the lesson panel does.
- **`project` / `unproject`** are the paint and path tools' own camera maths:
  `tool_ui::screen_of_world` (the ground point at its cooked height, through the viewport
  camera) and `ViewportWidget::pick` (the ray marched against the cooked height field), on the
  viewport rect the last frame drew (`viewport_panel::VIEWPORT_RECT`, now kept for the film
  feature as well as for tests).

Always-compiled changes part 2 needed, all behaviour-neutral: `canvas.rs` keeps each flag
button's `Response` in a variable before testing `clicked()` (it was tested inline) and
`badge` returns its `Response`; `presets.rs` names the process id in a variable before the
staging name is made. Everything else is in `#[cfg(feature = "film")]` blocks.

## Where this differs from the contract (for the driver)

The full list is in `docs/tuts/FILM-PROTOCOL.md` ("Differences from the contract"), the page
the driver keeps a copy of. Part 1's were the commit, modifiers, copy and cut keys, scales,
Close, the platform shapes, dialog answers, defaults and exits, autosave, and the Windows
pipes. Part 2 added the `a11y` and `texts` details, the `state` keys the contract leaves open,
`state.canvas` and `state.editing` beside the contract's block (where the block and section 7
differ the block wins, and the extras section 7 asks for are added), `project`/`unproject`
through the orbit camera, and the film clock for the seed salt and preset staging names.

## Consequences

- One always-compiled function (`clock::now`, with `since`) in the app's timer path; identical
  behaviour without the feature.
- `ui_shots.rs` compiles for the `film` feature as well as for tests; its test helpers are
  unchanged.
- The hook's tests run with `cargo test -p tir-ui --features film --lib film::`; the smoke test
  that drives the real `tir-app --film` over its pipes with
  `cargo test -p tir-app --features film --test film` (`serde_json` and `tempfile` are its
  dev-dependencies, both already in the workspace).
