# Tír status

**5 Dec 2026: the Mac build is done; back to the PC.** The v0.5.0 release now has `Tir-0.5.0-arm64.dmg` and `Tir-arm64.dmg` (signed, notarised, stapled; SHA-256 `9a4018f2…d50d`), holding Tír.app and the `TirBridge` Unreal plugin prebuilt for Mac. The plugin passed every stage of the new Mac twin `scripts/ue-plugin-test.sh` in UE 5.8.4, and again from the DMG's signed copy marked as downloaded. The Mac gate at `2055fec` was 1447 passed, 1 failed, 24 ignored: the colour test's paint hash was pinned on Windows, and `2f1dfa3` now pins one per platform. Owner decisions: `docs/build/questions/2026-12-04-mac-gate.html` and `2026-12-05-mac-plugin.html`. On the PC: pull, then run the gate once to confirm the Windows side of `2f1dfa3`.

**Last updated:** 27 Nov 2026 (work desktop). **Release 0.1.0 is being made ready** on the owner's word ("move on … I want this to be release ready ASAP"): plan [RELEASE-PLAN.md](RELEASE-PLAN.md). Phases D and E are done and committed (the 20 Nov walkthrough list is finished); E's design choices are open to the owner's review. The Unreal kit was committed in `1e3c1b1` and still waits for the owner's hands-on try in TirViewer.

## Where things stand

- **Release 0.1.0 readiness (27 Nov).** Plan and progress: [RELEASE-PLAN.md](RELEASE-PLAN.md).
  - **Windows package:** `pwsh scripts/package-windows.ps1` makes `target\package\Tir-0.1.0-x64.msi` (26 MB) and `.zip` (31 MB):
    - the exes carry an icon and a version resource;
    - THIRD-PARTY-NOTICES credits 242 crates, and the build fails on an unaccepted licence;
    - TirBridge is prebuilt for Win64 and UE 5.8, with its source alongside;
    - the installer is per-user with no UI, puts `tir` on the user's PATH, and passes ICE validation (checked by the script);
    - a rebuild of the same version replaces the first install;
    - it is unsigned. Signing is optional; the script signs when `TIR_SIGN_CERT`/`TIR_SIGN_PASSWORD` are set.
  - **Docs:** README and getting-started install for Windows; the Unreal section rewritten for the plugin; the assistant's three providers; the teachers' guide's Windows classroom setup; [RELEASE-NOTES-0.1.0.md](../RELEASE-NOTES-0.1.0.md).
  - **The pale sea at the map's edge is fixed.**
    - The sea beyond the map drew its own reflection under the map's water; it now continues the border's sea floor and depth, blended as the map's water is.
    - GPU test `the_sea_beyond_the_map_meets_the_map_s_sea_without_a_seam`, seen to fail before the fix.
  - **Gate:** `pwsh scripts/ci.ps1 -RequireGpu | uncommitted on 670cc2c | ci: 1437 passed, 0 failed, 22 ignored` (real GPU, river_guide included).
  - **Verify pass, fixed in one pass:**
    - MSI components keyed on HKCU, a RemoveFolder for every folder, and `wix msi validate` in the script;
    - same-version upgrades;
    - the sea floor's own colour slot;
    - doc corrections.
    - After the fixes: viewport 71+7 passed, window tests 9 passed, clippy clean, the package rebuilt and validated.
  - **GitHub testing cancelled (owner, 27 Nov: out of scope; never run it without the owner's permission).** Its three runs failed only because GitHub's machine has no graphics card and too little capacity for the whole-Scene suites. The workflow is removed and disabled on GitHub. Five tests that draw (two window, three `tir-cli`) now skip without a hardware GPU and still fail under `-RequireGpu`.
  - **2-hour Windows memory soak passed** on 75d97aa (RTX 5070 Ti): 120 min, 412 073 frames, 77 471 edits, 116 Scene opens; 0 cook-thread panics; longest wait for a cook 16.7 s. Memory after the warm-up: first-quarter median 2542 MB, last-quarter 2234 MB, peak 2785 MB, growth −308 MB (limit 200 MB); the cook cache held at its 2048 MB cap.
  - **Merged to `main`** on the owner's word as `a1a86c5` (pushed). Tag `v0.1.0` is on the gate-fix commit that follows it (pushed).
  - **Pre-release gate (`/release`), 27 Nov: PASS.** Security, behavioural-slop and production-readiness scans, a stylistic pass (nothing to change), one fresh-context review (its four findings fixed in one pass), then the full gate:
    - `pwsh scripts/ci.ps1 -RequireGpu | uncommitted on a1a86c5 (the gate's fixes) | ci: 1439 passed, 0 failed, 22 ignored (50 test runs)` (real GPU, river_guide included).
    - Security: no critical or high findings; no secret ever committed.
    - Fixed: a crash or start-up failure now writes `crash.log` in the Tír folder and shows a message box (the window used to vanish); no usable graphics card gives the driver advice; Export Height's File name and Format did nothing and are removed (Build / Export chooses both); the viewport says when a view could not be prepared; an unreadable lesson file is a warning; a Replay step that fails keeps the graph; the Unreal pull number cannot restart at 1; the key store's helper is waited for at most 20 s; the Claude client follows no redirects; hover text on the Replay and assistant icon buttons; the installer's About link (private repo) removed; dead code and unused dependencies removed; the owner's email out of a morning note.
    - Left as they are: Spark limits (the owner's 2 Nov decision); Escape on Build / Export and Send to Unreal (Escape belongs to Paint, Path and Play); a software-only graphics adapter runs slowly rather than refusing. On the Mac a panic while drawing (live resize) still ends in the system's crash report, after `crash.log` is written.
    - Before the repo goes public: `repository` in Cargo.toml points at the private repo; `/Users/mark` paths in `docs/spikes/ue-splines/evidence/log-lines.txt`; the email is still in older commits.
  - **Not done:**
    - a real install and uninstall (the owner's hands-on try);
    - the Mac DMG (on the Mac);
    - sea-Scene thumbnails still show the old sea beyond.

- **Walkthrough fixes, Phase E: bake, then sculpt (27 Nov, done).** Plan, with the design choices for the owner's review: [PHASEE-PLAN.md](PHASEE-PLAN.md). Owner answers (26 Nov, all recommended): build it overnight; height edits are strokes in world metres kept by a node; Bake freezes the graph above to a 16-bit image.
  - **Sculpt node** (`sculpt`, Modify): a list of brush strokes in world metres applied in order to the height wired in. Five tools: Raise, Lower (by an amount in metres at the centre), Smooth (towards three exact integer box blurs, sigma a quarter of the radius), Flatten (towards the height under the press) and Push (liquify: the ground under the brush is carried along the drag, at most a radius). Saved in `graph.toml` as `[[nodes.params.strokes.sculpt]]`. Tiles match the whole map exactly with the halo `tir_nodes::sculpt::halo_m`; the same bytes at any thread count. A 2048² cook with 50 strokes takes 92 ms.
  - **3D-view editor** (Advanced mode, a Sculpt node selected): the tool strip shows Select plus the five tools (R, L, M, F, U). `[`/`]` size the brush; Ctrl swaps Raise and Lower, Shift smooths; Esc cancels a stroke. Low-resolution live cooks while dragging; each stroke is one undo step. The brush's settings live in the editor, not in the project.
  - **Bake to image** (node menu and details button, for a node with a height output; not in Learning mode): cooks the node at the build size on a worker and writes `assets/baked-<node>-<n>.png` (16 bits over the field's own range), then, as one undo step, an Image In and an empty Sculpt node take over the node's height wires (and the output, if it was the output) and Sculpt is selected. Refused for a node in a group, a field outside Image In's −5000..9000 m, and a step that would touch a locked node.
  - **Look pass (Rolling Hills):** Raise and Lower exact at the centre, Flatten exact at its level, Push carries a hilltop about one radius; close looks clean. The brush's default softness changed from 0.3 to 0: 0.3 raised flat-topped ramparts with a crease at each shoulder.
  - **Gate:** `pwsh scripts/ci.ps1 -RequireGpu | uncommitted on 9f80e16 | ci: 1431 passed, 0 failed, 22 ignored` (real GPU, river_guide included). One verify pass; its findings were fixed in one pass, then `cargo test -p tir-ui --lib bake` 10/0 and `cargo test -p tir-nodes --lib sculpt` 12/0 (1 timing test ignored), clippy clean on both crates:
    - a bake that finishes after the graph above the node changed is dropped ("bake it again") instead of undoing that edit;
    - a first save or Save As during a bake moves the picture into the project's new folder (and a bake waits for a running save before it lands);
    - Esc stops a bake only when nothing else wants it (not while typing, in a menu or question, in Play, or during a stroke or drag), and the Bake menu entry is off while one runs;
    - Push clips its line to the area being cooked and keeps sparse buckets, so a drag thousands of kilometres long costs only what reaches the map;
    - the tile test uses the halo `halo_m` gives.
  - **For the owner to review:** the five tools and their keys (Push covers pull; Raise and Lower cover up and down); the default brush (200 m, 20 m amount, softness 0); Bake's placement of Image In and Sculpt below and to the right of the baked node; Bake being refused inside groups.
  - **Not done:** Smooth in Paint Mask and Sculpt holds its sums in 64-bit integers, twice the temporary memory of 32-bit (no change to the output). The baked picture stays in `assets` after an undo; nothing removes pictures no longer used. No GPU kernel: Sculpt cooks on the CPU path (92 ms for 50 strokes at 2048²). Not yet tried by a person in the window.

- **Walkthrough fixes, Phase D: start from shapes (26–27 Nov, done).** Plan: [PHASED-PLAN.md](PHASED-PLAN.md). Owner answers: [form](questions/2026-11-26-start-shapes.html), all recommended.
  - **Shapes node** (`shapes`, Generate): sphere, cone (optional crater), box, cylinder, wedge and ring, laid in order on the ground wired into it (flat 0 m when nothing is wired). Each shape has its own size, height (negative digs), turn, soft edge, form, irregularity and seed, and a mode for meeting the ground: Add, Raise to, Lower to or Flatten.
  - **3D-view editor** (Advanced mode, the Shapes tool in the tool strip): a toolbar picks the kind; click the terrain to add one; drag to move; handles change the size, height and turn; Alt+click or Delete removes it. Each change is one undo step, with low-resolution live cooks while dragging. The details panel has the selected shape's fields, East/North position and an Add shape button, so everything works without a pointer.
  - **Recipe "Start from Shapes"** (`start-shapes`, starter, first in the picker): a flat plain with one sphere, eroded, with rivers, colour and the woods planted. It uses the Erosion node: Landscape Erosion wore the sphere down to a small cone inside a ring.
  - **Look pass:** all six kinds raw and eroded, the four modes on noise ground, and close looks. Two faults fixed, each with a test. A cone's or wedge's foot had a band 1.7 times as steep as its flank (Add now uses `min(profile, edge ramp)`). A box's corners were cut off by a round bound.
  - **Gate:** `pwsh scripts/ci.ps1 -RequireGpu | uncommitted on 1e3c1b1 | ci: 1392 passed, 0 failed, 20 ignored` (real GPU, river_guide included). One verify pass; its findings were fixed in one pass (box corners, position fields and Add shape for keyboard users, the height handle over the sky, the guide section). Targeted tests passed after the fixes.
  - **Not done:** footprint outlines leave out the irregularity bend (at most about 30 m at the defaults), and the turn ring is a little skewed on tall shapes in 3D. Moving a Raise, Lower or Flatten shape with the East/North sliders does not make its foot follow the ground, as a drag does (set Foot level by hand). The height knob can sit under the toolbar overlay on a small map.

- **Unreal kit: materials and foliage from the user's own assets, with Phase C (24 Nov, committed `1e3c1b1`).**
  - **Plan:** [UEKIT-PLAN.md](UEKIT-PLAN.md). Owner answers: [form](questions/2026-11-24-landscape-material.html).
  - **Tír:**
    - Trees and rocks are optional and come from a node (amended 26 Nov). Surface Colour has Conifers, Broadleaves and Scree outputs; wired into a Foliage Scatter they become the layers Conifers, Broadleaves and Rocks. The 20 wooded starter Scenes ship with that scatter. A push without a Foliage Scatter sends the ground only.
    - `forest-conifer.png` and `forest-broadleaf.png` are written when the graph plants the Conifers or Broadleaves output.
    - With no `materials.toml`, builds and pushes use Tír's default grass, rock and snow materials.
    - Materials gain a `height` texture and an ORM roughness channel.
  - **Unreal plugin:**
    - A setup asset `/Game/Tir/TirSetup` holds the Grass, Rock and Snow material slots and per-layer mesh lists (static meshes and skinned Megaplants, weighted). Each slot has guess and decided states. A landscape can have its own override.
    - The folder search (default `/Game/Fab`) fills slots with guesses.
    - The Tír tab gains a details view and the buttons Search folders, Apply to level, Use a separate set-up and Check settings (with Fix).
    - A non-modal window lists layers still to decide after a push.
    - Instanced static and skinned foliage replaces PCG and the placeholders. Rocks are sized from their bounds and set into the ground.
    - The height-blend white stroke is fixed (GraphVersion 4: each height is centred on the texture's mean, or uses a height map).
  - **Gates:**
    - After the 26 Nov woods-as-nodes amendment: `pwsh scripts/ci.ps1 -RequireGpu | uncommitted on 864402f | ci: 1360 passed, 0 failed, 19 ignored` (river_guide included, real GPU; three woods-only tests removed, one Surface Colour outputs test added).
    - `TIR_UE_REQUIRED=1 pwsh scripts/ue-plugin-test.ps1 | uncommitted on 864402f | build 0 warnings, run_plugin ok, splines PASS, material 31/31, setup 29/29, live 38/38, PASS` (26 Nov; push 1 now through a Foliage Scatter planting the colour's woods).
    - One verify pass; its findings were fixed in one pass: the ini Fix keeps every line, the decided state, the window never overwrites, Apply works without the push folder, foliage is keyed per landscape, and the strings are fixed.
  - **In the app (owner's choice, 26 Nov):** a scatter's planted trees show only while the Foliage Scatter node itself is viewed, and in Play. Viewing the terrain shows the ground alone, so the wooded Scenes look as reviewed. Snapshots and thumbnails do not draw foliage.
  - **Not yet seen by a person:**
    - the window and the details-view editing (headless tests drive the same code through Python);
    - Megaplants rendering through the plugin;
    - the Fix in a real restart.
  - **Gaps:**
    - The eight Scenes without woods (deserts, craters, ice, tundra) ship without a scatter, so they send no rocks.
    - The recipes behind `tir new --recipe` have no scatter either.
    - The viewport preview does not show the default materials until the first edit, so "Show on terrain" is greyed out until then.
    - The Python bridge has the material graph only: no slots and no foliage.

- **Walkthrough fixes, Phase B: rivers (21 Nov, done).** Plan and progress: [PHASEB-PLAN.md](PHASEB-PLAN.md).
  - Done: channels and shores follow a smoothed centre line (no grid stair-steps or one-cell teeth); width variation along a river, spreading only across its floor; Tidal Creeks widen from head to mouth, wind across the mud and cut no lower than the low-tide water; Delta banks run in bays and points; Terraced Hills, Tundra Lakes, Scottish Glen and Drawn River re-tuned. Caldera's outlet and Table Mountain's bank are clean in close looks.
  - **Not done:** slice 3's joins. Where a side stream runs into a river, the river's surface moves by about a metre over the side stream's last cells. Five fixes each broke an approved guard; the fix needs two fully smoothed profile sets per cell (PHASEB-PLAN, Progress).
  - **Open, seen in close looks:** Table Mountain's plateau-top river runs a straight line at a true angle (the top is a smooth plane); the Glen's thin streams run along the crease where hillside meets floor; Estuary Marsh's dry creeks on the upper marsh still read as dark, ragged lines; Caldera's walls show fine vertical striping. Review nits left: no test for the winding mud walk; the Delta rag may step where the nearest branch changes at a fork.
  - `water_check --all`: no uphill or sea-above cells; perched no worse than the baseline at `410812e` (Terraced Hills 1.25% to 0, Table Mountain 0.04% to 0, Scottish Glen 0.08%, Alpine Range 0.12%); sheets at most 3 cells.
  - **Gate:** `pwsh scripts/ci.ps1 -RequireGpu | 33e2966 | ci: 1348 passed, 0 failed, 19 ignored` (river_guide included, real GPU). One verify pass on `410812e..5ed54ec`; its findings fixed in `33e2966`.
  - The walkthrough page (private) https://claude.ai/artifact/HwjRwf9Zs7oyuffqoA6G2q now shows each river Scene's Phase B changes and close looks rendered after Phase B; notes still save to `pass2`.

- **Walkthrough fixes, Phase A (20 Nov, done).** The owner walked all 28 Scenes in the app and exported notes and grabs; their answers and the phase order (A lines, rims and navigation; B rivers; C forest maps; D start shapes; E paint) are in `notes/claude-memory/tir-walkthrough-20nov.md`.
  - Done: the 3D view draws no lines; Alt navigation and Alt+L sun; Crags rework; edges at least about 2.5 cells wide in Strata, Delta, Hoodoos and Rivers; Ice Cap edge spikes; Crags out of five Scenes; Monument Buttes and River Gorge re-tuned.
  - **Crest Sharpen sawtooth** (`15170a8`): a held crest cell no longer stands proud of its cut neighbours (the fade carries a rise per cell and repeats until nothing changes). Icecap cells over 3 m proud 0.36% to 0.21% (0.18% with the node bypassed), worst 18.8 m to 10.5 m; the other seven Crest Sharpen Scenes the same or better.
  - **Shadow teeth** (`40a5731`, `ce6a9d5`): the baked shadow steps at least a quarter cell where a ray passes close (it hopped over sharp rims), and the near-eye shadow steps by the cell size. Shadow edges along rims are a smooth fade. The owner's Monument Buttes teeth did not reproduce on the current tree.
  - `tir snapshot --at x,y --ground` orbits a point (metres from the north-west corner) and draws as Play mode does: close looks without the app.
  - **Gate:** `pwsh scripts/ci.ps1 -RequireGpu | ce6a9d5 | ci: 1339 passed, 0 failed, 19 ignored` (river_guide included). One verify pass on `60b4f4f..HEAD`; its findings fixed in `ce6a9d5`.
  - **Open, seen in close looks:** Meteor Crater's inner wall shows faint dashes like ladder rungs; not in the heights, textures or colour field and not from Crater ledges or gullies; likely the view's slope read on the 34° talus just below the 40° wall read. Phase B: Shield Volcano Coast's stream is a grid staircase; Estuary Marsh's creeks are one-cell grooves; Table Mountain's river bank is ragged; Caldera's walls show fine vertical striping. Hoodoo Badlands still blocky.
  - **Question for the owner:** sand ripples in the view are drawn along six fixed directions (view only, stretched 7×); keep, or follow the wind?
  - For the owner's second pass: 4K renders of all 28 in `.scratch/phaseA-4k/` (git-ignored, work desktop); the walkthrough page (private) https://claude.ai/artifact/HwjRwf9Zs7oyuffqoA6G2q shows each Scene's Phase A changes and the 20 Nov verdict, and saves the new pass to its `pass2` collection (the 20 Nov notes stay in `scenes`).
  - The question form the owner answered: [questions/2026-11-20-walkthrough.html](questions/2026-11-20-walkthrough.html).

- **Branch:** `mvp/night-1` is pushed. Nothing is on `main`; merging needs the owner's approval.
- **Round 7** (from the owner's 12 Nov verdicts: 18 approved, 7 needs work, 6 rejected) is complete, pushed and **ready for the owner's review**. Plan and rules: [ROUND7-PLAN.md](ROUND7-PLAN.md).
  - Review page (private, same address): https://claude.ai/artifact/GYZjSmScsotDAFiwzXwRVQ. Feedback saves to its `feedback_r7` collection.
  - Strict re-grade (three graders, median, 13 reworked Scenes; every photo viewed): mean **2.38** (2.31 last round). Up: Drawn River, Mountain Lakes (each 2 to 3). No change: Hoodoo Badlands, Dolomite Towers, Meteor Crater, Tundra Lakes, Salt Flat Ranges, Rainforest Hills and all four dune Scenes.
  - **Dunes:** all four are now grown by moving sand (one, two or three winds) with no rain marks on the sand. The graders still call all four computer-generated and all three say the Star Dune Field is worse than round 6 (pile shapes, no arms). Seif and Star were retuned after the grading; the Star arms are not fixed. The stop rule in the plan applies: if the owner still rejects them, cut the starter set to one dune Scene or none.
  - **Estuary Marsh:** a rework lost the creek network (all three graders: worse), so the spec is back to its round 6 form; its picture matches round 6 exactly.
  - **The 19 Scenes not reworked** render the same as round 6: 12 are pixel-identical or nearly so, the rest differ only by the new rock detail on faces steeper than about 52 degrees (largest mean difference 0.64 of 255, Glacial Trough).
  - Compare renders at the same settings: the review renders use `--res 2048` and each Scene's saved view. A render at `--res 1009` differs visibly (this caused a false "Estuary Marsh regressed" report during the round).
  - Renders: `.scratch/r7final/` (round 7) and `.scratch/review-r6/` (round 6), both git-ignored. Page sources, notes and grader files: the session scratchpad, `review/`.
- **Round 8 (15 Nov, owner: "move on to round 8") is complete, pushed and ready for the owner's review.** Plan: [ROUND8-PLAN.md](ROUND8-PLAN.md). No owner verdicts were left on round 7, so it worked on the faults the graders named across many Scenes.
  - Review page (private, same address): https://claude.ai/artifact/GYZjSmScsotDAFiwzXwRVQ. Feedback saves to its `feedback_r8` collection. "Last round" on the page is round 7.
  - **Ground cover** (`c404aaf`, `8bffd35`): woods and forest are drawn as tree crowns in the viewport (the woods share travels with the colour field; exported colours are unchanged). Woods among fields are lighter, with ragged edges.
  - **Air** (`ab1d8e1`): a visibility distance per Scene (spec `sun.visibility`, project `[view] visibility`), and valley mist that stays thin.
  - **Rock and crater** (`52d1ab0`): Crater has `flank`, `ledges`, `gullies`, `blocks` and "bedrock" and "floor" outputs; Crags has `fracture`, `joint_spacing`, `bed`; Hoodoos has a `layout` of rows or cracks. Every new setting defaults to the old output.
  - **Scenes:** Estuary Marsh rebuilt with winding tidal creeks (Tidal Creeks gained `winding`, `mouth_spacing`, `mudflat`); Table Mountain stands on a plain with trees and rivers; Meteor Crater, Dolomite Towers and Hoodoo Badlands rebuilt with the new rock settings.
  - **23 of 28 pictures changed**; Crater Field, Icecap Nunataks, Monument Buttes, Salt Flat Ranges and Wadi Canyon are byte-identical to the baseline.
  - **Strict grade (three graders, median, 23 changed Scenes): mean 2.39, the same as before.** Up: Rainforest Hills and Table Mountain (2 to 3). Down on paper: Drawn River (3 to 2, since fixed) and Tundra Lakes (3 to 2 for a picture that looks the same; treat as 3). Eleven Scenes at 3, none at 4.
  - **Fixed after that pass:** Estuary Marsh's platform was painted as mud (Surface Colour `sea_level` 2 to 0); Glacial Trough had too much haze (visibility 35 km to 90 km); farmland woods were dark rectangles with a squiggly texture (`8bffd35`). A second pass by three graders on the 20 pictures that changed afterwards found **none worse than round 7**. That pass used a harsher 1 to 4 scale and gave almost everything 2, so its grades are not comparable with the 2.39; it was used only for "worse or not".
  - **Stop rule:** Meteor Crater, Dolomite Towers and Hoodoo Badlands were rebuilt in round 7 and again here and still have a median of 2. They are put to the owner: keep working, or remove.
  - **Graders and pictures:** in the first pass the image viewer dropped some photos (a limit on images per session). The second pass capped each Scene at two renders and two photos (80 images) and every image loaded. Use that cap from now on.
  - Renders: `.scratch/r8before/` (baseline) and `.scratch/r8final/`, git-ignored. Page sources, notes and grader files: the session scratchpad, `review/`.
- **Wall fix after the owner's round 8 review (15 Nov, `0025924`, `a5bb408`).** The owner marked Hoodoo Badlands, Dolomite Towers and Wadi Canyon "needs work": "zooming in on the walls looks terrible, like the surface is inverted in places and heavy straight lines, this is a regression", and asked for 4K renders of the three to zoom into. No verdict on the other 25.
  - **Cause of the straight lines:** a wall of 80 degrees or more is one to three height cells wide however tall it is, and the viewport read slope, colour, shade and shadow by ground position, so each cell column carried one value down the whole wall. Fix: on faces steeper than 43 to 60 degrees these are averaged along the contour, and face detail and bedding use the drawn height (`terrain.wgsl`, "walls" section). Rain rills fade out on bare rock steeper than about 40 degrees.
  - **Cause of the sawtooth rims:** the slope bake's sharpening rang beside a step, so the flat cell behind a rim read as a steep slope facing away. It is now capped (`bake.wgsl`; GPU test `the_flat_beside_a_cliff_is_shaded_flat_not_turned_away`).
  - **Cause of the "inverted" look:** not a sign error. On Wadi Canyon, gullies and crag notches cut the rock ledges into knobs that read as dents (Fine Relief depth 8 to 0, Crags depth 15 to 5; ledges now run unbroken). On Dolomite Towers, the round 8 fracture and thin beds made one-cell steps and flat-lit panels (Crags fracture 35 to 25, bed 55 to 300). This walks back part of round 8's blockiness there.
  - **Still there at 4K:** a few serrated block tops on Dolomite Towers, and its faces are a little soft; short stripe patches on some Hoodoo Badlands cliff bands; Wadi Canyon's ledges read as rounded rolls more than cliff and bench, with a fringe of fall-line hairs at the plateau rim.
  - **Other Scenes:** all 28 re-rendered against `.scratch/r8final/`. Nine are identical or nearly so; the rest differ only on steep faces (largest: Glacial Trough and Alpine Massif, about 14% of pixels, slightly less streaky). None looks worse.
  - **A 4096 cook does not help:** the viewport mesh stops at 2048 cells (`MESH_MAX`), and the nodes cook a different shape at that size. Sharper walls from more cells would need the mesh limit raised.
  - Wadi Canyon's picture was identical in rounds 7 and 8, so its fault was older than round 8; Dolomite Towers and Hoodoo Badlands were rebuilt in round 8.
  - 4K renders for the owner: `.scratch/walls-4k/after/` and `before/` (git-ignored, this machine).
- **Second wall pass (19 Nov, owner's "go" on steps 1 to 3; `9cff3f4`, `68f9249`, `cf7687a`, `8ac5cbd`, thumbnails `de5f902`).** The owner judged the 4K renders after the first fix: still not enough, and the cause is in the nodes and the view, not one Scene. A UV unwrap was considered and rejected (an Unreal Landscape has no custom UVs, an unwrap swims with every edit and size, and it does not fix the geometry); the face's own coordinates (height up it, distance along it) do the job.
  - **Nodes:** Crags has `face_angle` ("Face layout": above this slope, gullies, buttresses, crags and Fracture's joints are laid out up and along the face from 3D noise, `solid.rs`; thin beds fade into whole columns) and `max_face` ("Steepest face": block and ledge edges steeper than this are cut back, so a wall spans a few cells). Fine Relief has `face_angle` for its rubble. All default to 90 (off): two untouched Scenes cook byte-identical heights, and each node has a default-equals-old test.
  - **Viewport:** no tree crowns on bare faces steeper than 40 to 50 degrees; each bed its own shade, changing up the face; crisper ledges, open joints, broken partings and grain; face detail from 40 degrees (was 52); rills fade on pale ground and steep slopes; shadow on walls marched from the drawn point (the baked shadow ran a rim's shadow down the whole wall as a stain), and a wall turned from the sun stays in its own shadow (without that, the face detail caught the sun in specks on Glacial Trough). GPU test `no_tree_crowns_on_faces_too_steep_to_hold_trees`.
  - **Scenes:** Dolomite Towers, Hoodoo Badlands, Wadi Canyon and Table Mountain use Face layout and Steepest face 78. Table Mountain and Dolomite Towers have wider joints (220 m); Dolomite keeps its massif's steepest face at 72 so the towers stay sheer and flat-topped.
  - **Checked at 4K, wall crops at full size against `.scratch/wallcheck/now/` (c712995):** Table Mountain reads as bedded, jointed sandstone with no crowns on the face (was smeared and hairy); Dolomite Towers lost its wedge teeth and plaster panels and shows columns and beds; Hoodoo Badlands' upper cliffs are bedded blocks instead of streaks and waffle. Wadi Canyon has less rim fur and more stepped ledges, but its hard beds are one or two cells tall, so benches stay soft. Monument Buttes, Chalk Sea Cliffs, Karst Towers, River Gorge and Meteor Crater are about equal (faint joints and bedding added).
  - **All 28 at review settings against `.scratch/r8final/`:** none worse. Unchanged or nearly (mean under 0.3 of 255): 14. Alpine Massif, Icecap Nunataks, Guided Range and Mountain Lakes change on their 40 to 56 degree slopes (more rock texture; Icecap's shaded faces a little lighter). Renders: `.scratch/r9now/` and `.scratch/wallcheck/new/` (git-ignored).
  - **Still wrong:** fall-line streaks in the colour field itself (Surface Colour) on rims and scree: the remaining hair on Table Mountain's rim, Dolomite's scree and Meteor Crater's inner wall; a soft dark buttress shadow on Table Mountain; bed partings a little line-like on Table Mountain and Monument Buttes; a few saw-toothed edges on Dolomite; level beds show as curves on Glacial Trough's polished U-wall. The colour field also puts woods on cliff feet (it tests a smoothed slope), which the viewport now hides.
- **One compass convention (15 Nov, owner: match standard apps and above all Unreal), `33930b1`:** north is the top of the map: the top of the 2D view, the first row of an exported image, Unreal's -Y; east is +x; every direction setting is a bearing clockwise from north.
  - Thaw Lakes, Dunes and Strata are back on their original keys and values; Surface Colour's setting is `midday_sun` (missing = the old look). Aspect (`bearing`), Hillshade (`sun_bearing`), Foliage Layer (`sun_bearing`), Hoodoos (`fin_bearing`), Image In (`offset_north`) and the view sun (`sun_bearing`, `--sun-bearing`) moved to compass bearings with migrations. Seven Scenes rendered byte-identical before and after.
  - **DEM In no longer flips rows**, so an imported DEM shows north up. A project that already uses DEM In is mirrored north-south against how it looked before; this is the one change that is not identical.
  - To check by hand in Unreal: the heightmap's top row lands on the landscape's -Y edge (in a 5.6+ Top view that edge is at the side); a Georeferencing actor's north is -Y; a SunSky or Sun Position actor needs its North Offset set (-90) to agree.
  - For the owner: Foliage Layer presets light north-facing slopes (bearing 0; recommend 180 for new nodes); Hillshade's default is 45 (the usual standard is 315); specs still write `sun.azimuth` (mkscene converts).
- **Sand Sea recipe removed (15 Nov, owner)** (`f088b7f`): 10 Recipes remain. The Dunes node stays as a tool. The teachers' guide and the AI retrieval list no longer name dune Scenes.
- **Old worktrees: all removed (15 Nov).** The owner said "merge all"; all five unmerged ones conflicted. Four had already landed under other hashes. Kept as branches, not merged: `wip/rivers-rework` (marked not mergeable by its author) and `fix/erosion-straight-grooves` (would change every Scene with Landscape Erosion), plus `archive/agent-a09ad8fa29fb4332a` and `archive/agent-aefbf0d4c6d39e274`. The 20 sets of uncommitted edits from 2-4 Nov are patch files in `.scratch/worktree-archive/` (git-ignored, this machine only).
- **Audit decisions carried out (14-15 Nov, from the owner's exported form):**
  - **North (superseded on 15 Nov, see below):** `94a2cf4` made node settings count from +y. That turned out to be the opposite of the screen, the export and Unreal, and `33930b1` turned it round.
  - **Channel nodes follow the map** (`efc595b`). Delta, Braided River, Meanders and Tidal Creeks plan their channels on a fixed 1024-cell grid over the map and draw at the cooked size. Agreement between a 512 and a 1024 cook went from 0.3-0.7 to 0.95-1.0. River Delta re-tuned (spacing 400, split angle 50, seed 5); Estuary Marsh, Scottish Glen and Drawn River needed none. Before and after (private): https://claude.ai/artifact/WPGGNhH7mbUL5b3zBLyd56
  - **Frozen results are saved with the project** (`59abf4e`, fixes `c52bbb5`), in `<project>.tir/frozen/<node id>.bin`, lossless, about 64 MB per output at 4096. A build at a size that was never saved cooks again and says so, naming the node.
  - **8-bit colour export uses the sRGB curve** (`7b65f15`).
  - **Recipes use the Scenes' 320-point columns** (`2462b43`); a test checks that no two Recipe nodes touch.
  - **Worktrees:** 65 merged, clean ones removed (including `D:\AIprojects\Tir-rg`). 25 kept for the owner: 5 with commits not on `mvp/night-1` (`fix/rivers-straight-channels`, `wip/rivers-rework`, `fix/erosion-straight-grooves` and two detached) and 20 with uncommitted edits from 2-4 Nov (19 under `.claude/worktrees/` and `D:\AIprojects\Tir-before-wt`).
  - **Scratch folder:** 9.5 GB down to 176 MB; reference photos, review page files and audit page files kept.
  - **Skipped by the owner, so unchanged:** Blend's stretch of input B; node titles at low zoom.
  - **One review pass** (fresh context) found four ways frozen saving could lose or misreport a result (crash recovery, a failed cook, a re-cooked result stored as frozen, a failed memory check); all fixed in `c52bbb5` with tests.
  - **Known costs and limits:**
    - Channel nodes: a small cook (thumbnail, coarse preview) still plans on 1024 cells, so River Delta takes 3-6 s at 129-257 against 9 s at 1024. Minimum channel width follows the planning cell, so on a map wider than about 40 km narrow channels are widened even in a full build. Channels still move between sizes when the terrain fed to them differs between sizes (Estuary Marsh at 1024 against 2048 differs upstream of the creeks; this predates the change).
    - Frozen: a frozen node from a project saved before this change stores nothing until it is unfrozen and frozen again (it warns until then). A save can take long when a frozen node's upstream must cook at build size. Recovery and preset copies carry no stored results. `frozen/*.bin` is not git-ignored.
- **Dune Scenes removed (14 Nov, owner: "remove the dunes completely"):** Erg Sand Sea, Seif Corridors, Star Dune Field and Coastal Dunes are gone from the Scene list, the picker, the guide, `scenes/` and the thumbnails. The soak test turns through Atoll Lagoon in place of Coastal Dunes. Still in the tool, pending the owner's answer: the Dunes node and the Sand Sea recipe.
  - Tests after the removal: `cargo test --release -p tir-learn -p tir-ui` | uncommitted at the time, committed next | 422 passed, 0 failed, 4 ignored. The full gate and river_guide have not been run since `a8c8058` and `35badb3`.
- **Before that, Erg Sand Sea's last attempt (13 Nov, owner's go-ahead):** dunes under one wind keep the sand model only for their plan; the surface is rebuilt (smooth backs up to 11 degrees, crest between cells, slip faces at 33 degrees, feathered feet) and the viewport has a sand mode in a dry view. Commit `11dd6c4`. Three strict graders: 2 (was 2), all three "clearly better"; remaining faults they name are flat colour, flat shadows and dunes of one size. **Waiting for the owner's verdict:** below a 3 from the owner, Erg is dropped with Seif, Star and Coastal Dunes. The same change also runs under Coastal Dunes and the small dunes of Seif and Star (pictures nearly unchanged).
  - Tests after it: `cargo test --release -p tir-viewport -p tir-learn -p tir-nodes` | `11dd6c4` (uncommitted at the time) | 457 passed, 0 failed, 9 ignored. Clippy `-D warnings` clean on tir-nodes and tir-viewport. The full gate and river_guide have not been run on this commit.
- **Owner's call:** the shipped Drawn River keeps its cut-off bends. A river that a student re-draws across one can pond there for a few cells, as an oxbow lake does. If that should count as a fault, set Oxbows to 0 in the Scene.
- **Known costs from round 7:** a dune field takes about 5 to 15 s on its first cook (cached after); the `dry` view flag (no rain rills, used by the dune Scenes) has no checkbox in the app yet; `tir snapshot --set` on a Strata `hard_steepen` and `--mask` on the hoodoos node seemed to do nothing (seen by an agent, not investigated).
- **Audit decision form:** answered 14 Nov (see above). New questions it raised: move the Play compass, 2D top view and AI bench to +y north (flips every map on screen)? Remove the Dunes node and the Sand Sea recipe too?
- **Audit:** results page (private): https://claude.ai/artifact/NLACeu7RakhsyD4AyfUCr5
  - 10 interface bugs fixed, each with a test that drives the real app window.
  - The AI crate hardened against the project's own rules (key, address, one model at a time).
  - 11 smaller fixes in the command line, the core and the Unreal bridge.
  - Two test tools added: interface pictures without a desktop screenshot, and window tests.

## Build and test status

- **Second wall pass gate:** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `4283957` | ci: 1310 passed, 0 failed, 18 ignored (52 test runs); river_guide left out (no channel or water code changed). The first run stopped at `cargo deny` on the new chrono advisory (see Decisions).
- **Wall fix gate:** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `a5bb408` | ci: 1300 passed, 0 failed, 18 ignored (52 test runs); river_guide left out (no channel or water code changed).
- **Round 8 gate:** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `7fd037f` | ci: 1299 passed, 0 failed, 18 ignored (52 test runs); river_guide left out.
  - Before the farmland woods fix, on the merged slices: `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `797055d` | ci: 1298 passed, 0 failed, 18 ignored (52 test runs); river_guide left out.
  - **river_guide:** `cargo test --release -p tir-cli --test river_guide` | `6dc86c6` | 13 passed, 0 failed, 1 ignored (3682 s). It covers the Tidal Creeks change. `8bffd35` after it touched only the colour field's cover and the viewport, no channel or water code.
- **Audit decisions gate:** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `3194d02` | ci: 1272 passed, 0 failed, 17 ignored (52 test runs); river_guide left out.
  - After it, `c52bbb5` (frozen-saving fixes, by the agent in its worktree on the same base): `cargo test --release -p tir-core -p tir-project` 177 passed; `-p tir-cli --test frozen` 1 passed; `-p tir-ui --lib` 406 passed, 4 ignored; clippy `-D warnings` and fmt clean.
  - **river_guide:** `cargo test --release -p tir-cli --test river_guide` | `c52bbb5` | 13 passed, 0 failed, 1 ignored (2655 s).
- **Round 7 gate:** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `a8c8058` | ci: 1248 passed, 0 failed, 17 ignored (51 test runs); river_guide left out.
  - After it, `35badb3` changed three Scene specs and thumbnails only (Estuary Marsh, Seif Corridors, Star Dune Field): `cargo test --release -p tir-learn` | `35badb3` (uncommitted at the time) | 18 passed, 0 failed.
  - **river_guide:** `cargo test --release -p tir-cli --test river_guide` | `35badb3` | 12 passed, 1 failed, 1 ignored (3235 s). The failure was `guides_on_every_shipped_landscape_keep_the_water_on_the_ground`, on the Drawn River only: with the test's own guide lines, 2 to 4 cells of sheet water appeared in the cut-off bends the new Meanders node leaves (closed hollows). The test now gives its foreign guides a landscape without cut-off bends (reason in `guided_copy`). Re-run of the cases it touches, on the commit after `35badb3`: `TIR_GATE=drawn-river` 1 passed, `TIR_GATE=scottish-glen` 1 passed. The whole file has not been run again since; run it before any merge to `main`.
- **Earlier gate (cook-engine fix):** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `af7fe5d` | ci: 1245 passed, 0 failed, 17 ignored (51 test runs); river_guide left out.
- **Audit gate:** `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu` | `c0ab346` | ci: 1242 passed, 0 failed, 17 ignored (51 test runs); river_guide left out.
  - fmt, clippy `-D warnings` and cargo-deny ran inside it.
  - `-RequireGpu` is new: a GPU test that finds no graphics card now fails instead of skipping.
  - This was the second run. The first failed one Unreal bridge test because a worktree built for "before" pictures shared `target/`, so a test binary held the old bridge script. The workspace crates were cleaned (`cargo clean -p` for each, debug and release) and the gate was run again from nothing. Never share `target/` between a worktree and the main tree.
- **river_guide before round 7:** last full pass at `d480723` (below).
- **Round 6 gate:**
  - `pwsh scripts/ci.ps1 -SkipSlow` | `d480723` | ci: 1221 passed, 0 failed, 16 ignored.
  - `cargo test --release -p tir-cli --test river_guide` | `d480723` | 13 passed, 0 failed, 1 ignored (4340 s; other builds were running beside it).
- **Soak and app build:** not re-run. The last soak was at `7afa92a`, which passed. The release build output was removed by the clean above; the next release build takes the full time.
- **Quarantined test:** `paint::tests::the_largest_smooth_brush_costs_about_what_a_small_one_does` stays `#[ignore]` (a timing test; passes alone).

## What landed in round 7

- **Dunes:** linear and star dunes are grown like the others (two winds, three winds); wind speeds up over a dune's back; the field is grown on a grid refined twice; the `arm_length` setting is gone (old projects migrate); the viewport can turn rain rills off (`dry`).
- **Hoodoo Badlands** rebuilt as a layered, fluted cliff (spec only). **Dolomite Towers:** rock detail projected from the side on steep faces (viewport shader).
- **Meteor Crater:** Crater node gains `squareness`, `joint_angle` and an `ejecta` mask output; closer oblique view.
- **Drawn River:** a Meanders node led by the Path in front of Rivers, fields, gentler tilt. The river_guide tests take Meanders out to measure the Guide alone.
- **Mountain Lakes, Tundra Lakes, Salt Flat Ranges, Rainforest Hills:** Surface Colour gains `conifer`, `rock_zone`, `crown_size` and `pattern`; Thaw Lakes gains `shelf`, `shelf_depth` and `clustering`.

## What landed in round 6

- **Detail you can see:** surface detail fixed to the world and faded by pixel footprint, rills in the terrain shader, sharper baked slopes.
- **Cover from the land, not noise:** marsh zones, terraces, upland turf and pavement, crisp wood edges, landform meadow.
- **Dunes rethought:** transverse dunes, barchans and small dunes grown by a slab model that moves sand; laid backs; muted desert sand; coastal cover placed by landform.
- **New nodes:** Thaw Lakes, Alluvial Fans, Fine Relief (hillside gullies from a channel-start rule, rubble on gentle ground; in seven Scenes).
- **Scenes rebuilt from references:** Tundra Lakes, Salt Flat Ranges.
- **Scene fixes:** River Delta branches and fans out, the straight line at the edge of Shield Volcano Coast is gone, Dolomite Towers have snow tops, Hoodoo Badlands beds are coloured.

## What the audit changed

**Interface bugs (each has a test in `crates/tir-ui/src/window_tests.rs` or beside the code):**
1. Backspace and Delete did nothing in any text box, and Ctrl+Z there undid a graph edit: the app took the keys first.
2. Deleting every node left the old terrain on show with "cooking…" spinning for ever and the window redrawing 30 times a second.
3. Opening another project kept the last project's pan and zoom, so its graph could be off screen.
4. A wide graph opened with its last column cut off.
5. Auto-arrange changed the saved positions but nothing moved on screen, and its columns left no room for wires.
6. A long node name pushed the Outliner's Lock button out of the panel.
7. Save As "island v1.2" saved as "island v1.tir".
8. "1000000 yr" did not fit its box: ages now read "850 yr", "25 kyr", "1 Myr".
9. A slider removed after a damaged slider file had been replaced came back on reopen; and after Save As from a project whose history could not be read, the history was never written again.
10. "Ctrl++F" in a hint, stray spaces in a tooltip.

**Interface additions:** Help menu with a Keys and mouse list (the key handler, the menus and the list read one table); Ctrl+N, Ctrl+O, Ctrl+Shift+S, Ctrl+Y; shortcuts right-aligned in menus; File ▸ Exit; tidier status bar (no GPU or cook time in Learning); setting names left-aligned in Details; slider help at body size in Learning; the 32 Scenes regenerated so nodes no longer touch (positions only).

**AI rules:** the Spark address and key are only ever taken together from one file; Spark calls do not follow redirects; a large Spark model plans alone (no second model to look); the Claude key cannot reach a log through debug output; the default Claude model is Sonnet, and `ai-bench --provider claude` needs `--model`.

**Command line, core, Unreal:** `--set` refuses a mistyped setting, node or value; `--provider` refuses a mistyped name; an aborted benchmark exits with an error; graph errors read "node 7 not found" instead of Rust debug forms; a lesson file with no steps fails `lesson-check`; the Unreal bridge reads names outside ASCII correctly on Windows.

**Tools:**
- `TIR_UI_SHOTS=<folder> cargo test -p tir-ui --lib ui_shots -- --ignored` draws 27 screens of the app off screen and writes PNGs (see `ENV.md`).
- `scripts/mkscene.py` writes UTF-8 with LF line ends on every machine.
- The `ci:` line now says what a run left out (river_guide, GPU tests, cargo-deny).

## What changed on 12 Nov

- **Cook engine:** a cook now walks back from the node asked for and stops at the first result the cache still has. Before, every ancestor was visited, so one whose own result had been evicted cooked again although nothing needed it (it bit once a graph outgrew the 2 GB cache).
  - A cached result now carries what the nodes behind it said, so their warnings still show when they are not visited.
  - The progress count is the nodes a cook visits, not every ancestor.
  - Tests: `a_node_behind_a_cached_result_does_not_cook_again_when_its_own_result_is_evicted`, `a_node_not_visited_because_a_later_result_is_cached_still_says_what_it_said`, `a_warning_from_two_nodes_back_is_carried_by_each_result_made_from_it`.
- **Round 6 review page** rebuilt at the usual address with this round's renders, last round's, the references and the strict grader's note per Scene.
- **Decision form** written for the eight audit decisions plus the scratch folder.

## Decisions for the owner

**From the second wall pass (19 Nov):**
- **The ten cliff Scenes at 4K** (review page): do the walls hold up now? If not, the next causes in line are the colour field's fall-line streaks (Surface Colour) and the viewport mesh limit of 2048 cells.
- **Face detail from 40 degrees everywhere:** needed to remove the rim fur, but Alpine Massif, Icecap Nunataks, Guided Range and Mountain Lakes look a little more rocky on their 40 to 56 degree slopes. Keep?
- **Crowns on faces green all the way up** (Karst Towers, Rainforest Hills) are kept: stripping them left flat green sheets.
- **Step 4, a cliff mask exported for Unreal** (so an Unreal material can put rock on the same faces): not started, waiting for a go.
- **cargo deny:** a new advisory marks `chrono` unmaintained (no vulnerability). It comes only through `trash` (the Recycle Bin) and is ignored in `deny.toml` like the earlier ones. Replace `trash` later?
- **Wall shadow cost** in the live view is not measured (up to 40 lookups per wall pixel); the ignored `lit_frame_cost_at_1009` benchmark would show it.

**From round 8:**
- **Dolomite Towers:** the blocky fracture is back with the face-space Crags (thin beds now fade into whole columns).
- **Meteor Crater, Dolomite Towers, Hoodoo Badlands:** two rebuilds each, still a strict 2. Keep working on them or remove them?
- **Drawn River:** keep the cut-off bends, or set Oxbows to 0?
- **Appalachian Folds:** distant forest is a little softer after the woods fix (it lost some crisp speckle). Acceptable?
- Still open from 15 Nov: Foliage Layer preset bearing (0 or 180), Hillshade default (45 or 315), the DEM In orientation change, and whether to merge `fix/erosion-straight-grooves`.

All of the audit's decisions below are in the form linked above, with a recommendation each.

**From the audit:**
1. **North:** Dunes, Strata, Thaw Lakes and Surface Colour take north as -y; DEM, Aspect, Hillshade, Foliage Layer, Hoodoos and Image In take +y. Pick one.
2. **Frozen nodes:** a frozen result lives only in memory, so a reopened project or `tir build` cooks it afresh and can differ from what was on screen. Save the held result, or warn on Build and Send?
3. **Preview and build differ in channel nodes:** Delta, Braided River, Meanders and Tidal Channels draw their random numbers by grid position. Fix to world position (changes their look), or document?
4. **Graph legibility:** a Scene opens at about half size and node titles cannot be read. Options: a larger minimum zoom with scrolling, bigger titles at low zoom, or a left-to-right flow layout (up to 17 columns wide).
5. **Blend, Multiply and Screen:** B is stretched to its own lowest and highest value in the cooked field, so a constant B gives A × 0. Two Scenes (Appalachian Folds, Guided Range) rely on it.
6. **8-bit colour export** uses gamma 2.2, not the sRGB curve.
7. **Recipe graphs** still have touching nodes (they are not made by `mkscene.py`).
8. **89 agent worktrees** are on disk, 87 under `.claude/worktrees/` and two beside the project (`D:\AIprojects\Tir-before-wt`, `D:\AIprojects\Tir-rg`). Remove the ones whose branches are merged?

**From round 6:**
9. Surface detail: strength, and a switch to turn it off?
10. Estuary Marsh: Fields on, or opt-in like the rest?
11. Table Mountain cliff colour; River Delta plain and islands.
12. Dunes: height against spacing; multi-wind Seif and Star dunes later?
13. Salt pan rock islands, paler washes; tundra polygon size.
14. Dolomite snow tops; Dolomite meadow reads too blue-green.
15. Remove the old `fine` layer in the seven Scenes that now have Fine Relief?
16. Meteor Crater ejecta mask.
17. Remake thumbnails and baselines (every Scene changed this round).

**Carried from round 5:** Icecap Nunataks rock colour and name; Crags in Scottish Glen; Chalk Sea Cliffs scrub.

## Gaps

**Real defects, found by the audit and not fixed:**
- **The frame and sea beyond the map showed pale under water** in the 3D view: fixed 27 Nov (release slice R3, [RELEASE-PLAN.md](RELEASE-PLAN.md)).
- **A white stroke where grass meets rock in Unreal** (found 24 Nov): fixed in the Unreal kit phase (GraphVersion 4 height centre; uncommitted). The workaround of setting Snow to LB Weight Blend is no longer needed after the new plugin and a push.

**Checked and left alone:**
- Rivers' level averaging across a channel was reported as slow at wide rivers. Measured: River Gorge at 2049 builds in 33 s at 150 m and 35 s at 1000 m. Not a problem.
- Crater Field has no population cap, but the count is bounded by the grid and the cook can be cancelled.

**Agent findings not verified:** listed on the results page, with file and line.

**Known limits:** as before (device loss needs a restart; panel widths do not survive a restart; hoodoo caps cannot overhang; Rivers builds at 4096 take 210–260 s).

## Next, in order

1. **The owner zooms into the ten cliff Scenes at 4K** on the review page and says whether the walls hold up, and decides on the three stop-rule Scenes.
2. **Round 9** from that review, only when the owner asks.
3. Before any merge to `main`: one full gate and one river_guide run on the final commit, and the owner's approval.
4. **Release 0.1.0, the owner's end:** install the MSI and open Tír once; try Sculpt and Bake and the Unreal kit; build the Mac DMG on the Mac. The merge and the `v0.1.0` tag are pushed; the MSI and zip in `target\package\` are rebuilt from the tagged commit. Signing is optional (see RELEASE-PLAN.md).

Carried over, not started: re-baseline the AI benchmark; DX12 or Vulkan for cooking on Windows; the .NET Framework 4.8 SDK.

## Blockers

None. Merging to `main` waits for the owner.

## References

- Plans and history: [ROUND6-PLAN.md](ROUND6-PLAN.md), [MVP-PLAN.md](MVP-PLAN.md), [CHANGES-2026-11-06.md](CHANGES-2026-11-06.md)
- Tracking: [SCORECARD.md](SCORECARD.md), [SOAK.md](SOAK.md), [SCENE-REBASELINE.md](SCENE-REBASELINE.md)
- Setup: [WINDOWS.md](WINDOWS.md), [ENV.md](ENV.md)
- Guides: [../guide/scenes.md](../guide/scenes.md), [../guide/teachers-guide.md](../guide/teachers-guide.md)
- Unreal: [../ue/plugin.md](../ue/plugin.md)
