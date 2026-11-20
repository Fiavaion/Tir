# 000_switchMA: pick up Tír on the work desktop

**How to use:** on the work desktop, tell Claude: "Read 000_switchMA.md and carry on from where we left off." Claude then follows this file top to bottom. Written 20 Nov 2026 on the home Windows PC, in the middle of Phase A of the walkthrough fixes. The older `000_start.md` (1 Nov, the move from the Mac) is out of date; use this file.

> **Update, 20 Nov, work desktop: Phase A is finished** (sections 7 steps 1 to 6 done, gate `ci: 1339 passed, 0 failed, 19 ignored` at `ce6a9d5`). The current state is in `docs/build/STATUS.md`. The next step is Phase B (rivers), on the owner's word only. The rest of this file is the hand-off as written.

## 1. Where things stand

- **Branch:** `mvp/night-1`, pushed to https://github.com/Fiavaion/Tir (private). Nothing merges to `main` without the owner's approval. Pushing `mvp/night-1` is approved.
- **Phase A work is committed as work in progress** on top of `60b4f4f` (seven commits, `0fb748c` to `71a06c5`, then the hand-off commit). **The full gate has not been run on this tree.** What has been run is in section 4.
- **What Phase A is.** On 20 Nov the owner walked all 28 starter Scenes in the app, flying close in Play mode, and exported notes and grabs. Their form answers and the phase order (A to E) are in `notes/claude-memory/tir-walkthrough-20nov.md`. Phase A: no lines, no jagged rims, Maya navigation, Alt+L sun.
- **Done in Phase A:**
  - `0fb748c` The 3D view draws no lines (bed bands, joints, ledges, creases, rills, flushes gone; soft grain kept), so the view shows what the export holds.
  - `97ad46d` Alt + left/middle/right mouse orbits, pans and dollies beside the old controls; Alt+L held moves the sun (also in Play mode). Not yet tried in the real app.
  - `be204fd` Crags rework: cracks are a warped network with no fixed axes, nothing is one cell wide, carving only from 40° ("Rock from", `rock_slope`). No parameter was renamed or removed.
  - `e7c53ab` Edges at least about 2.5 cells wide in Strata, Delta, Hoodoos (Cracks layout) and Rivers (a channel inside a cut through a rim).
  - `13198a8` Ice Cap sheds thin ice by the slope of the whole face (the bed smoothed over 60 m), which removed the spikes along the ice edge.
  - `42d04b2` Crest Sharpen: the crest edge is rounded over 2.5 cells and the outer part of the cut fades without a step. **Only partly fixes the sawtooth crests** (section 7, item 1).
  - `71a06c5` Scenes: Crags removed from Alpine Massif, Caldera, Rainforest Hills, Guided Range and Glacial Trough. Monument Buttes and River Gorge re-tuned for the new Crags (ledge 0, fracture, crack spacing, bed, face layout 50, steepest face 78 to 80), because their walls went smooth and bland.
- **Paused:** nothing is running. The two agent branches whose work is merged (`worktree-agent-a8419305df872f45a`, `worktree-agent-ad31f7d6cc9418828`) and the superseded navigation one (`worktree-agent-a70023ffbc242933b`) can be deleted.
- **Stale because of Phase A:** the picker thumbnails in `scenes/thumbs`, and any look or soak baseline that hashes a changed Scene.
- Full history and older open points: `docs/build/STATUS.md`.

## 2. What is in the zip

`Tir-switchMA-2026-11-20.zip` is the whole working folder with its `.git`, so it works without a clone. Left out: `target/` (build output), `.claude/worktrees/`, old scratch renders, and **`.env`** (secrets; carry it by hand, see section 6).

Git-ignored extras that are in the zip because the next phases need them:
- `.scratch/tir-walkthrough-2026-11-20/`: the owner's export (`walkthrough.md`, `walkthrough.json`, `shots/` with 33 grabs) and `answers.json` (their form answers). **Source for Phases B to E.**
- `.scratch/tools/`: `hillshade.py`, `grooves.py`, `teeth.py` (need numpy and Pillow; run plain `python`), `drop_crags.py`, and `walkthrough-page/index.html` (source of the owner's walkthrough page).
- `.scratch/r9now/` (all 28 Scenes at review settings) and `.scratch/wallcheck/` (the cliff Scenes at 4K): renders from **before** Phase A, for before-and-after comparison.
- `.scratch/worktree-archive/`: the patch files of old uncommitted edits that `STATUS.md` mentions.

If you clone from GitHub instead, everything except those two folders and `.env` is there.

## 3. Toolchain

| Tool | Version on the home PC | Install (Windows / Mac) |
|---|---|---|
| Rust stable (pinned by `rust-toolchain.toml`, with rustfmt and clippy) | rustc 1.99.1, cargo 1.99.1 | `winget install Rustlang.Rustup` / `brew install rustup` |
| MSVC linker and Windows SDK (Windows only) | Visual Studio Build Tools | `winget install Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"` |
| PowerShell 7 (Windows) | 7.7.0 | `winget install Microsoft.PowerShell` |
| Git | 2.46.0 | `winget install Git.Git` / `brew install git` |
| GitHub CLI | 2.81.0 | `winget install GitHub.cli` / `brew install gh` |
| Python 3 with numpy and Pillow (scene scripts, diagnosis tools) | 3.11.9 | `winget install Python.Python.3.12` / `brew install python`, then `pip install numpy pillow` |
| cargo-deny | 0.20.2 | `cargo install cargo-deny` |
| Unreal Engine 5.8 (optional) | `C:\Program Files\Epic Games\UE_5.8` | Epic Games Launcher |

- A real GPU is needed for the gate (`-RequireGpu`); a software adapter counts as none. The home PC has an NVIDIA card.
- Per-machine build commands (Mac PATH line, `ci.sh` against `ci.ps1`, the Tír folder) are in `CLAUDE.md`.

## 4. Build, test, and what has been run

```powershell
pwsh scripts/ci.ps1 -RequireGpu            # the full gate, with river_guide (about 20 min more)
pwsh scripts/ci.ps1 -SkipSlow -RequireGpu  # without river_guide
cargo build --release -p tir-cli           # the CLI used for builds and renders (tir.exe)
cargo build --release -p tir-app           # the app for the owner's next manual pass
```

Read totals from the last line, `ci: N passed, F failed, I ignored`.

Gate records (command | tree | result):
- Last full gate, before Phase A: `pwsh scripts/ci.ps1 -SkipSlow -RequireGpu | 4283957 | ci: 1310 passed, 0 failed, 18 ignored (52 test runs); river_guide left out`.
- `cargo fmt --check | 71a06c5 | clean`.
- `cargo clippy --workspace --all-targets -- -D warnings | tree before the last Crest Sharpen edit | clean`, then `cargo clippy -p tir-nodes --all-targets -- -D warnings | 71a06c5 | clean`.
- `cargo test -p tir-nodes --lib -- modify:: | 71a06c5 | 5 passed, 0 failed`; `cargo test -p tir-nodes --test node_behaviour | 71a06c5 | 22 passed, 0 failed`; `cargo test -p tir-nodes --lib -- icecap:: | 13198a8 | 4 passed, 0 failed`.
- `cargo test -p tir-ui --lib -- viewport:: play:: | tree of 97ad46d | 15 passed, 0 failed`.
- `cargo test -p tir-viewport | first pass of 0fb748c, before the grain was made even in all directions | 77 passed, 0 failed, 4 ignored`.
- By the agents, in their own worktrees: `cargo test -p tir-nodes | 8bf6c32 (edges) | 411 passed, 0 failed, 6 ignored`; `cargo test -p tir-cli --test water | 8bf6c32 | 4 passed, 0 failed`; `cargo test -p tir-nodes | 8acdee6 (Crags) | 411 passed, 0 failed, 6 ignored`.

Not run since the merges: the whole `tir-nodes` suite on the combined tree, `tir-cli --test water`, `tir-learn` (every Scene loads, cooks and passes its lesson check), the GPU tests, river_guide. Expect some Scene-dependent tests to shift; `tir-learn` is the likely one, since five Scenes lost a node and Crags now changes nothing below 40°.

## 5. Restore Claude's setup

1. If `~/.claude` is not yet a Rassel clone, follow Rassel's README "First-time setup". Note: on the home PC `~/.claude` has one uncommitted change (`commands/release.md`) that is **not pushed**.
2. Copy the project memory into the new machine's memory folder. The key is the project path with `:`, `\` and `/` replaced by `-`:
   ```powershell
   $key = ((Resolve-Path .).Path -replace '[:\\/]', '-')
   $dst = Join-Path $HOME ".claude\projects\$key\memory"
   New-Item -ItemType Directory -Force $dst | Out-Null
   Copy-Item notes\claude-memory\*.md $dst
   ```
3. Read `CLAUDE.md`, then `docs/build/STATUS.md`, then the memory index.

## 6. Standing rules that are not in CLAUDE.md

- **Secrets.** `.env` in the repo root holds `SPARK_BASE_URL`, `SPARK_API_KEY` and `ANTHROPIC_API_KEY`. It is git-ignored and not in the zip: the owner carries it by hand. Never print, log or commit a key. `ANTHROPIC_API_KEY` is for benchmarking only (Haiku 5.5 or Sonnet 5.5; ask before Opus).
- **Spark:** no fallback to any cloud AI service; if the server cannot be reached, say "AI server unavailable". One model at a time, 1 to 2 requests in flight, timeout at least 900 s, and no Spark calls until the owner says large-glm is ready.
- No telemetry or outside calls with prompts, documents or outputs. Test data and examples are fictional. The owner's email is private.
- Reference photos stay out of the repo; artifacts stay private.
- No dune Scenes: do not re-add them or propose a dune round.
- Step 4 of the wall plan (a cliff mask exported for Unreal) is not approved.
- Commits end with `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>` (or the line the session gives). Commit or push only when asked; never force-push.
- Agents: named agents only (implement, verify, research, chore, scan-sonnet). **An agent worktree starts from `main`, not the working branch: tell every agent to reset to `mvp/night-1` first.** One navigation agent was not told and built on a 2 Nov tree; its work had to be ported by hand.
- At the end of a phase: stop, say what was done, give a time and usage estimate for the next phase, and start it only on the owner's word.

## 7. Next work, in order

**To finish Phase A:**

1. **Crest Sharpen, the rest of the sawtooth crests** (`crates/tir-nodes/src/modify.rs`, in eight Scenes: Alpine Massif, Appalachian Folds, Glacial Trough, Guided Range, Icecap Nunataks, Mountain Lakes, Rainforest Hills, Salt Flat Ranges). This is the owner's "jagged end edge on the ridge" on Icecap Nunataks.
   - Measure: share of cells standing more than 3 m above both neighbours on Icecap Nunataks at 2017: 0.54% before, **0.36% now**, 0.18% with Crest Sharpen bypassed. The worst cell went from 24 m to 19.5 m.
   - What is left: dotted one-cell lines along some crests. My reading, not yet tested: the "is this a real crest" flag flips from cell to cell near the crest line (a ratio of two near-zero slopes). A cell judged not real takes the fade, which pulls it to its neighbours' depth, while real cells beside it are held shallower.
   - Two ways to try: smooth that decision over a couple of cells before the threshold, or count cells within one cell of the crest line as real. `crest_sharpen_leaves_a_bend_in_a_long_flank_alone` must still pass.
2. **Shadows with teeth in the 3D view.** Monument Buttes ("jagged, especially in shadows") and Meteor Crater's rim, whose heights are smooth. Not investigated beyond reading the code: `wall_shadow` and `near_shadow` in `terrain.wgsl`, `fs_shadow` in `bake.wgsl` (the baked shadow is at most 2048 on a side). Render close up first: the edge fixes may already have cured part of it.
3. **Check the other Scenes close up**, not only from the saved view: a low, near camera with `tir snapshot --yaw --pitch --distance`, and wall crops at full size from 4K renders. Checked so far at 4K from the saved view: Table Mountain, Wadi Canyon, Dolomite Towers, Hoodoo Badlands, Chalk Sea Cliffs (clean, no lines or sawtooth rims), Monument Buttes and River Gorge (after the re-tune). Not looked at since the fixes: the other 21.
4. **One full gate** on the GPU with river_guide, recorded as `command | commit | counts`. Fix what shifts.
5. **One verify pass** (Opus, high) on `git diff 60b4f4f..HEAD`, findings fixed in a single pass. Worth its attention: the new Crags (1,000 changed lines), the Rivers change against the water rules (`crates/tir-cli/tests/water.rs`), and determinism.
6. Regenerate thumbnails (`scripts/scene-thumbs.ps1`), render all 28 Scenes at 4K for the owner, rebuild `tir-app`, refresh the walkthrough page for the next manual pass, update `STATUS.md`, push.
7. **Stop.** Report to the owner and give the estimate for Phase B.

**Known and left alone in Phase A:**
- Hoodoo Badlands still looks blocky: its fins run along the grid and its slot walls are near-sheer by design. A Scene choice, not an edge fault.
- Caldera's outlet has a zigzag course and a serrated edge where the cut meets the rim; River Delta's banks still read as a crisp wiggly line (the node roughens them on purpose). Both belong to Phase B.
- Crags: ledges still crease at the foot of each step (no Scene uses ledges now); faint fall-line striation inside some bands on Table Mountain; the `rock` mask still follows `min_slope`, not `rock_slope`.
- A Rivers oddity seen in a test setup: two parallel side courses with the land between them carved about 60 m below both. Phase B.

**Then, each only on the owner's word:** B rivers (curves, width growing downstream, banks, water climbing banks, tributaries marking the river surface), C forest maps per tree kind for Unreal, D start shapes, E bake to an image with paint, liquify and strokes. The owner's notes per Scene are in `.scratch/tir-walkthrough-2026-11-20/walkthrough.md`.

**How the faults were found** (use the same method):
```powershell
$env:TIR_HOME = "$PWD\.scratch\cli-home"   # never the real Tír folder
target\release\tir.exe build <copy of a Scene>.tir --res 2017 --out <dir> --no-layers
python .scratch\tools\hillshade.py <dir>\<slug>.png <dir>\<slug>.json out.png 1500,0,1900,300
python .scratch\tools\teeth.py   <dir>\<slug>.png <dir>\<slug>.json   # cells proud of both neighbours
python .scratch\tools\grooves.py <dir>\<slug>.png <dir>\<slug>.json   # one-cell grooves
```
To find the node at fault, add `bypass = true` under the `id = N` line of a node in a **copy** of the Scene's `graph.toml` and build again. Scenes are generated: edit `scenes/specs/<slug>.json`, then `python scripts/mkscene.py scenes/specs/<slug>.json scenes/<slug>.tir`. Review renders: `tir snapshot scenes/<slug>.tir --res 2048 --width 3840 --height 2160 --out <png>` with no camera arguments.

## 8. For the owner at the Phase A report

- Navigation speeds are first guesses to tune by feel: dolly 0.5% per point, sun 0.4° per point sideways and 0.25° per point up and down.
- Alt+L and its hint have not been tried in the real app. Moving the sun is not an undo step (the same as the View-menu sliders). The paint and path hints still say "Alt + drag orbits".
- Crest Sharpen now rounds the very top of a crest over about 2.5 cells, so on a coarse preview a ridge is a little less sharp than in the final build.
- Open decisions from before are in `docs/build/STATUS.md`: step 4, the chrono/trash cargo-deny ignore, face detail from 40°.
- Pages (private): Scene Walkthrough https://claude.ai/artifact/HwjRwf9Zs7oyuffqoA6G2q, Scene Review https://claude.ai/artifact/GYZjSmScsotDAFiwzXwRVQ.
- Local branches with commits that are on neither `mvp/night-1` nor GitHub (they travel in the zip's `.git`): `fix/erosion-straight-grooves`, `fix/rivers-straight-channels`, `archive/agent-a09ad8fa29fb4332a`, `archive/agent-aefbf0d4c6d39e274`. `wip/rivers-rework` is worth a look before Phase B.
