# Tír film hook: protocol 1

How a driver talks to `tir-app --film` (built with `--features film`). The contract is
FiavaionTuts' `projects/tir/film-hook-contract.md`; why and how the hook is built is in
`docs/build/ADR-film-hook.md`, and every place it differs from the contract is listed at the end
of this page. A driver refuses a hook whose `protocol` is not the number it was written for.

## Starting a take

```
TIR_HOME=<the take's own empty folder> TIR_FILM_SIZE=2560x1440 TIR_FILM_SCALE=1.5 \
TIR_FILM_FPS=30 TIR_FILM_THEME=dark TIR_RECIPE=rolling-hills tir-app --film
```

| Value | Meaning |
|---|---|
| `TIR_HOME` | Required: without it the hook exits 2 before drawing anything. |
| `TIR_MODE`, `TIR_RECIPE`, `TIR_START`, `TIR_ASSISTANT` | As for the window (`docs/build/ENV.md`). |
| `TIR_FILM_SIZE` | The frame in physical pixels, `WxH`, both even. Default `2560x1440`. |
| `TIR_FILM_SCALE` | Pixels per point. Default `1.5`. |
| `TIR_FILM_FPS` | Whole frames per second of the film clock. Default `30`. |
| `TIR_FILM_THEME` | `dark` or `light`. Default `dark`. |

A bad value exits 2, with the reason on stderr.

Exit codes: 0 after `quit`, a Close from the app or stdin's end; 2 for bad start-up values;
3 when the app cannot start (no hardware graphics adapter, for one) or stops on an error, with
the message on stderr. No window or message box is ever shown.

## The hello

The first line on stdout, before any request is read:

```json
{"hello": "tir-film", "protocol": 1, "commit": "2025e5d", "size": [2560, 1440], "scale": 1.5, "fps": 30}
```

`commit` is the short hash `git archive` wrote into `crates/tir-ui/src/film/commit.txt` (an
`export-subst` file), else the hash given in `TIR_FILM_COMMIT` when the hook was built, else
`"unknown"`. stdout carries only the protocol; everything else the app prints goes to stderr.

## Requests

One JSON object with one key per line on stdin. Each is answered with one JSON line on stdout,
except `quit`. The app does nothing between requests: no frame is drawn unless asked for.

| Request | Does | Reply |
|---|---|---|
| `{"frame": {"events": [...], "grab": true}}` | Advances the clock one frame, runs one frame of the app with these events and draws it. `events` and `grab` may be left out (none, false). | The frame reply (below). With `grab`, the line is followed by exactly width × height × 4 bytes of RGBA, opaque, top row first. |
| `{"dialog": {"files": ["..."]}}` | Answers an `open_file` (exactly one path) or `open_files` (one or more) dialog. | `{"ok": true}` or `{"error": "..."}` |
| `{"dialog": {"folder": "..."}}` | Answers a `folder` dialog. | as above |
| `{"dialog": {"save": "..."}}` | Answers a `save` dialog. | as above |
| `{"dialog": {"cancel": true}}` | Cancels whichever dialog is waiting. | as above |
| `{"project": [[east_m, north_m], ...]}` | Each ground point (metres east and north, the frame of `state.extent`) to the pixel it is drawn at in the last frame, through the viewport camera. | `{"project": [[x, y] \| null, ...]}`: `null` for a point behind the camera or outside the viewport |
| `{"unproject": [[x, y], ...]}` | Each pixel of the last frame to the ground under it, on the terrain as now cooked. | `{"unproject": [[east, north, height] \| null, ...]}` in metres: `null` outside the viewport or off the terrain |
| `{"quit": true}` | Ends the take at once: no unsaved-changes question, no recovery copy, exit 0. | none |

Closing stdin ends the take in the same way.

## Events

Each event is an object with one key, its name. Positions are physical pixels; the hook divides
them by the scale.

| Event | Fields |
|---|---|
| `{"pointer_moved": {"x": 1200, "y": 640}}` | |
| `{"pointer_button": {"x", "y", "button", "pressed", "modifiers"}}` | `button`: `Primary`, `Secondary` or `Middle`; `pressed`: true or false |
| `{"wheel": {"dx": 0, "dy": 1, "unit": "Line", "modifiers"}}` | One wheel click is `dy` ±1 in `Line` units, positive zooming in (scroll up). `unit` may also be `Point` (pixels, divided by the scale) or `Page`. |
| `{"mouse_moved": {"dx", "dy"}}` | Play mode's look: raw mouse counts, not divided by the scale. Sent only for a move with no button held. |
| `{"key": {"key": "Escape", "pressed": true, "modifiers"}}` | `key`: egui's `Key` variant name (`Escape`, `Enter`, `ArrowUp`, `Num0`, `F5`, `A`, `Plus`). A key press of `C` or `X` with `command` also copies or cuts, as from the keyboard. A key step sends key events only, never `text`. |
| `{"text": {"text": "rain"}}` | Typed text. |
| `{"paste": {"text": ".."}}` | Pasted text (there is no clipboard: a `V` key with `command` pastes nothing). |
| `{"modifiers": {"alt", "ctrl", "shift", "mac_cmd", "command"}}` | Only the keys held change, as when Shift goes down before a click. Send it a frame or more before a press or drag that holds a modifier, and again (all false) after letting go. |

`modifiers` is `{"alt", "ctrl", "shift", "mac_cmd", "command"}`, booleans (a key left out is not
held); Ctrl sets both `ctrl` and `command`. `pointer_button`, `wheel` and `key` carry it, and
the `modifiers` event sets it on its own. The hook keeps the last modifiers it saw for the
frames between (an Alt-held drag).

egui checks a press against the widgets of the frame before, so a widget that only exists while
a modifier is held needs it held a frame early. The canvas's box selection is one: Shift must
already be held, by a `modifiers` event, on the frame before the press, or the drag selects
nothing.

## Errors

A request or event that is unknown or does not parse gets `{"error": "..."}` and changes
nothing: a frame with a bad event is not drawn and the clock does not move. The next good line
works as usual. A line that is not UTF-8, or is empty, is an error too.

## The frame reply

```json
{"frame": 412, "t": 13.733333333333333,
 "a11y": [{"id": 17, "role": "Button", "name": "How is this made?", "value": null,
           "toggled": null, "disabled": false, "rect": [x0, y0, x1, y1], "window": null}],
 "texts": [{"text": "Preparing view…", "rect": [...], "clip": [...], "cut": false}],
 "state": {...},
 "dialog": null, "opened": [], "copied": null, "commands": []}
```

Every rect is `[x0, y0, x1, y1]` and every point `[x, y]`, in physical pixels of the frame.

| Key | Meaning |
|---|---|
| `frame` | The frame's number, from 0. |
| `t` | Its time on the film clock: exactly `frame / fps` seconds. Every time the app reads (tooltips, animations, status timers, autosave, Replay, lessons, Play mode) is on this clock; cooking runs on its own threads in wall time. |
| `a11y` | Every accessibility node of the frame (below). |
| `texts` | Every text drawn (below). |
| `state` | The app's own facts, read only (below). |
| `dialog` | The dialog the app is waiting on, from the frame that asked for it until it is answered (`null` on the frame after an answer): `{"kind": "open_file" \| "open_files" \| "folder" \| "save", "title": "...", "filters": [{"name": "Pictures", "extensions": ["png", "jpg", "jpeg", "tga"]}], "folder": null}`. `folder` (a starting folder) is always `null`: no dialog in the app sets one. The app keeps drawing frames while it waits. |
| `opened` | What the app asked to open this frame, never opened: folders (Open folder) as paths, links as URLs. |
| `copied` | The text the app put on the clipboard this frame (the last, if several), never the system clipboard; else `null`. |
| `commands` | The window commands the app sent this frame, never acted on, as egui's `ViewportCommand` prints them: `"Close"`, `"CursorGrab(Confined)"`, `"CursorVisible(false)"`, `"CursorPosition([x y])"` (points). A `"Close"` ends the take after this reply, as `quit` does. |

## Dialog answers

A path must be absolute, inside `TIR_HOME` and have no `..` in it; anything else is refused
with an error and the dialog keeps waiting. The answer must fit the dialog waiting (`files` for
`open_file`/`open_files`, `folder` for `folder`, `save` for `save`; `cancel` for any). An answer
with no dialog waiting is an error.

## `a11y`

The whole accessibility tree, every frame, root first and each node before its children:

| Key | Meaning |
|---|---|
| `id` | accesskit's node id, a number (from the widget's egui id). |
| `role` | accesskit's `Role` as `Debug` prints it: `Button`, `CheckBox`, `Slider`, `SpinButton`, `TextInput`, `Label`, `Window`, ... |
| `name` | Its label, or `null`. |
| `value` | Its text value, else its number (a slider's or a number box's), else `null`. |
| `toggled` | `true`, `false`, `"mixed"`, or `null` for a widget that is not a toggle. |
| `disabled` | true or false. |
| `rect` | Its bounds, every transform from the root down applied; `null` for a node with none. |
| `window` | The title of the egui window the node is in, a `Window` node's own title for itself, else `null` (side and bottom panels have no title). The root node (the whole screen, also a `Window`) has `null`. |

The canvas's nodes are in this list too, but their bounds leave out the canvas's pan and zoom
(fix request T-006): aim at the canvas with `state.canvas` instead.

## `texts`

Every text drawn, in drawing order: `{"text", "rect", "clip", "cut"}`. `clip` is the rect the
text is clipped to, cut to the screen; `cut` is true when the text reaches past its clip by more
than half a point (part of it is not shown). Texts of only white space are included.

## `state`

| Key | Meaning |
|---|---|
| `mode` | `"Learning"`, `"Standard"` or `"Advanced"`. |
| `project` | `{"name", "unsaved"}`. |
| `view` | `"simple"` or `"graph"`. |
| `panels` | The panels and windows open, by Tír's own names: any of `"assistant"`, `"outliner"`, `"lesson"`, `"build"`, `"unreal"`, `"material"`, `"keys"`. |
| `windows` | The titles of every egui window on screen (as the `a11y` `Window` nodes give them), dialogs included. |
| `picker` | Whether the picker (the start screen of Recipes and Scenes) is open. |
| `cook` | `{"busy", "refining"}`. `busy`: an open or save is running, or the cook has not caught up with the project (or shows only its quick pass); `refining`: the quick low-resolution pass is on show and the full one is cooking. |
| `status` | The status line's text (`""` when it says nothing). |
| `canvas` | The graph canvas (below); `null` in the Simple view. |
| `extent` | `{"origin_m": [east, north], "size_m": [width, height]}`, metres, as in `project.toml`. `project` and `unproject` use the same metres. |
| `viewport` | `{"rect", "camera": "3D" \| "2D", "shading": "Colour" \| "Shade" \| "Slope" \| "Mask", "tool", "play"}`. `tool` is the palette's active tool as its button says (`"Select"`, `"Paint"`, `"Path"`, `"Shapes"`, `"Raise"`, ...), `null` when there is no palette (outside Advanced, or in Replay); `play` is whether Play mode is on. |
| `editing` | `{"points", "shapes", "handles", "brush"}` (below). |
| `lesson` | `{"file", "step", "kind", "passes"}` for the open lesson panel, else `null`. `step` counts from 1, as the panel says "Step 1 of 3"; `kind` is `"Predict"`, `"Modify"` or `"Wire"`; `passes` is whether a Modify step's check is met, `null` for the other kinds. |
| `replay` | `{"playing", "step"}` in Replay (`step`: the position in the project's history), else `null`. |

### `state.canvas`

```json
{"rect": [...], "path": ["Graph", "River Gorge"],
 "nodes": [{"id": 3, "type": "erosion", "title": "★ Erosion", "rect": [...],
            "flags": {"view": false, "bypass": false, "output": false, "freeze": false, "lock": false},
            "selected": false,
            "pins": [{"index": 0, "name": "Height", "kind": "Height", "side": "input", "centre": [x, y]}],
            "parts": {"title": [...], "thumbnail": [...], "view": [...], "bypass": [...]}}],
 "groups": [{"name": "Banks", "rect": [...], "collapsed": true, "title": [...], "collapse": [...]}]}
```

- `rect`: the canvas on screen. `path`: the levels shown at the top of the canvas inside a group,
  from `"Graph"` down; `null` at the top level.
- `nodes`: every node shown at this level (also those panned out of the canvas's rect: compare
  with `rect`). `id` is the node's id in the project, `type` its type id, `title` the title as
  drawn (with `★ ` on a beginner node and `  (hidden)` in a hidden group). `flags` are the
  node's states, whether or not their buttons are drawn. `selected`: the node is the one
  selected, or in the canvas's shift-selection.
- `pins`: `index` within its side, `name` (the pin's plain name), `kind` (the data it carries:
  `Height`, `Mask`, `Colour`, `Direction`, ...), `side` (`"input"` or `"output"`) and `centre`.
- `parts`: the rects of what is drawn on the node, each present only when it is drawn: `title`,
  `thumbnail`, and the flag buttons `view`, `bypass`, `output` (not in Learning), `freeze`
  (Learning: only on a frozen node) and `lock` (the badge on a locked node). Click a part's
  centre to press it.
- `groups`: every group shown at this level, as a collapsed box (`collapsed`: true; `rect` the
  box) or an expanded frame (`rect` the frame round its members). `title` is the title bar's
  contents (its buttons and name), `collapse` its collapse or expand button (`null` in Replay,
  where it is not drawn).

### `state.editing`

```json
{"points": [{"path": "Ridge", "index": 0, "ground": [east, north], "pixel": [x, y]}],
 "shapes": [{"index": 0, "pixel": [x, y], "selected": true}],
 "handles": [{"kind": "Body", "pixel": [x, y]}, {"kind": "Length", "pixel": [x, y]}],
 "brush": {"radius_m": 120.0, "radius_px": 64.5}}
```

- `points`: every point of every path of the selected Path node, while its editor is on
  (Advanced): its path's name, its index in that path, where it is (metres) and its pixel.
- `shapes`: every shape of the selected Shapes node, while its editor is on: its centre's pixel
  and whether it is the selected shape. `handles`: the selected shape's grips, `Body` (its
  centre, drag to move), `Length`, `Width`, `Height` and `Turn`.
- `brush`: the selected Paint Mask's or Sculpt node's brush, while its tool is on: its radius in
  metres, and in pixels where it is drawn (under the pointer, else at the middle of the view;
  `null` off the terrain). Otherwise `null`.
- A pixel is `null` where the point is not on the screen.

## `project` and `unproject`

- `project` takes ground points `[east_m, north_m]` and places each on the terrain as now
  cooked (its height there), then through the viewport camera onto the last frame.
- `unproject` takes pixels and gives the first ground the viewport camera sees through each:
  `[east, north, height]`, metres, the height as on the map (the view's exaggeration taken out).
  A hill in front of a point hides it, so `project` then `unproject` can land on the hill.
- Both use the viewport's own camera, also while Play mode is on (its walking view is not used).
- Asked before the first frame, or with a list that is not of `[a, b]` numbers, either answers
  `{"error": "..."}`.

## Differences from the contract

Where the hook as built differs from FiavaionTuts' contract, or fills in what it leaves open:

1. **Commit:** a build from `git archive` names its commit by itself: the archive fills in
   `crates/tir-ui/src/film/commit.txt` (git's `export-subst`, set in `.gitattributes`). In a
   build from a checkout that file still holds its placeholder, so set `TIR_FILM_COMMIT` when
   building; with neither, the hello says `"commit": "unknown"`.
2. **Modifiers:** egui 0.36's `RawInput` has no `modifiers` field. The hook sends
   `Event::ModifiersChanged` when an event's modifiers differ from the last ones seen, and egui
   keeps them for the frames between. Same effect as the contract.
3. **Copy and cut keys:** a `key` press of `C` or `X` with `command` also sends egui's `Copy`
   or `Cut`, as the window's keyboard does. `V` does not paste (there is no clipboard): send
   `paste`.
4. **Scales:** `pointer_moved`, `pointer_button` and `wheel` in `Point` units are divided by the
   scale; `wheel` in `Line` or `Page` units and `mouse_moved` (raw mouse counts, as the window
   gets them) are not.
5. **Close:** the frame in which the app sends Close is answered (reply, then pixels if grabbed)
   and then the process exits 0 without reading more.
6. **Shapes the contract leaves open (platform):** `commands` are egui's `ViewportCommand`s as
   `Debug` prints them; `opened` holds folder paths and URLs as strings; `copied` is the frame's
   last copied text or `null`; a dialog's `filters` are `[{"name", "extensions"}]` and its
   `folder` is always `null`. `open_files` is accepted but never asked.
7. **Dialog answers:** `files` answers `open_file` (exactly one path) and `open_files` (one or
   more), `folder` answers `folder`, `save` answers `save`, `cancel` answers any. A path must be
   absolute, inside `TIR_HOME` and free of `..`; a mismatch or an answer with nothing waiting is
   an error reply, and the dialog keeps waiting.
8. **Defaults and exits:** unset `TIR_FILM_SIZE`, `SCALE`, `FPS`, `THEME` are `2560x1440`,
   `1.5`, `30`, `dark`; FPS is whole frames per second. A bad value or no `TIR_HOME` exits 2;
   no hardware adapter, a start-up error or a panic exits 3.
9. **Autosave keeps running** on the film clock: a take with unsaved changes longer than 60
   film seconds writes a recovery copy under `TIR_HOME/Recovery`. Nothing is written at quit.
10. **Windows:** a release `tir-app.exe` is a GUI-subsystem program; the driver must hand it
    pipes for stdin, stdout and stderr (Python's `subprocess` with `PIPE` does).
11. **`a11y`:** `value` is a widget's text value, else its number (sliders and number boxes
    carry only a number); `toggled` is `true`, `false` or `"mixed"`; `rect` is `null` for a
    node without finite bounds. The root node (role `Window`, the whole screen) has `window`
    `null`, and nodes in side or bottom panels have `null` too (panels have no title). The
    canvas's nodes have wrong bounds (T-006): use `state.canvas`.
12. **`texts`:** `clip` is cut to the screen (egui may clip to an unbounded rect); texts of only
    white space are included.
13. **`state` keys the contract leaves open:** `panels` uses Tír's own names (list above) and
    `windows` lists the open egui windows' titles; `picker` is a boolean; `canvas` is `null` in
    the Simple view; `viewport.camera` says `"3D"` or `"2D"`, `viewport.tool` is `null` when
    there is no palette; `lesson` and `replay` are `null` when there is none; `lesson.step`
    counts from 1 and `lesson.passes` is `null` except on a Modify step; `replay.step` is the
    position in the history.
14. **`state.canvas`:** as the contract's block, plus: `path` is `null` at the top level and
    starts with `"Graph"` inside a group; pin `side` is `"input"` or `"output"` and `kind` the
    data type's name; `parts` holds only what is drawn (Learning has no `output` flag, and
    `freeze` only on a frozen node); a collapsed group box's own pins are not listed; a group's
    `title` is its title bar's contents and `collapse` is `null` in Replay.
15. **`state.editing`:** as the contract's block, plus `ground` on each point (section 7 asks
    for it; the block leaves it out), `brush` (section 7's brush radius in metres and pixels,
    which the block leaves out), and a `Body` handle at the selected shape's centre.
16. **`project` / `unproject`:** through the viewport's orbit camera even in Play mode;
    `unproject` gives the first ground along the ray (a hill in front hides what is behind);
    asked before the first frame, they are an error.
17. **Determinism:** under the hook Edit ▸ New seeds for everything and a preset's staging
    folder take their number from the film clock instead of the date, so two takes match.
18. **Dialog paths** are compared in canonical form (the file system's own case, links and
    junctions settled), so `C:\take\HOME\a.png` is inside `C:\Take\home` on Windows, while a
    sibling such as `C:\Take\home2` is not.
19. **Bad requests change nothing:** a `frame` whose body is not an object or has a key other
    than `events` and `grab` is an error (the clock does not move), and `quit` ends the take
    only as `{"quit": true}`; any other value is an error.
20. **Delete preset** (My Presets) removes the folder outright under the hook instead of
    sending it to the Recycle Bin, so a take never reaches the real bin.
21. **Undo-history timestamps** (`tir-core`, `action.rs`) stay on the wall clock. They are not
    visible in frames, but the history files a take saves differ between takes.
