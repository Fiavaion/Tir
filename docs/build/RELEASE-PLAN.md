# Release 0.1.0: ready to hand out

On 27 Nov, after Phase E, the owner said: "move on, I'll handle my end, you do yours, I want this to be release ready ASAP". This plan is my end. The owner's end is listed at the bottom.

The Scenes, Recipes, lessons and Unreal scripts are compiled into the binaries (`include_str!`/`include_bytes!`), so the app needs no data folder beside it. On Windows, a release is the two exes, the Unreal plugin, the licences and the notices.

## Slices

| Slice | What | Files | Who |
|---|---|---|---|
| R1 | **Windows package.** The exe gets an icon and a version resource. `scripts/package-windows.ps1` builds the release binaries and makes `Tir-<version>-x64.msi` (WiX 5: a per-user install, a Start-menu shortcut, the `tir` command-line tool, the licences, `THIRD-PARTY-NOTICES.txt` and the TirBridge plugin) plus a portable zip of the same files. It signs them when a certificate is given in the environment, and otherwise says that they are unsigned. The notices are generated from the dependency tree, so every MIT, Apache or BSD crate in the binaries is credited | `crates/tir-app` (build.rs, Cargo.toml), Cargo.lock, `packaging/windows/`, `scripts/package-windows.ps1`, `about.toml`/`deny.toml` if needed, WINDOWS.md (the packaging item) | implement, opus |
| R2 | **Release docs.** README: install on Windows. The getting-started guide's Unreal section is made to match the Unreal kit as built (plugin, setup asset, Tír tab), not the "no plugin" text. Release notes for 0.1.0: what a student and a professional get, the known limits, the system needs | README.md, `docs/guide/*.md`, `docs/RELEASE-NOTES-0.1.0.md` | implement |
| R3 | **The one open real defect:** the frame and sea beyond the map show pale under water in the 3D view | `crates/tir-viewport` | main session |
| R4 | **Release checks on the final commit:** the full gate (river_guide included, real GPU); the 2-hour memory soak on Windows (SOAK.md); one `windows.yml` run on the branch (a clean machine); the MSI extracted with `msiexec /a` and its files and version checked; the packaged app started once with `TIR_HOME` in a temp folder and seen to run | — | main session |

## The owner's end (not mine)

- Hands-on tries: Sculpt and Bake in the window; the Unreal kit in TirViewer.
- The open decisions in STATUS.md ("Decisions for the owner"), the ten cliff Scenes at 4K among them.
- Optional: signing. Unsigned, SmartScreen asks once (More info ▸ Run anyway). College IT may already hold a code-signing certificate; `package-windows.ps1` uses one from the environment.
- The Mac DMG: `scripts/package-mac.sh` on the Mac with the notary profile.
- Approval to merge `mvp/night-1` into `main` (397 commits ahead, none behind), and the release tag.

## Progress

- **R1 done (27 Nov).** `pwsh scripts/package-windows.ps1` makes `target\package\Tir-0.1.0-x64.msi` (26 MB) and `.zip` (31 MB):
  - Both exes carry the icon and a version resource.
  - The notices credit 242 crates and fail on an unaccepted licence.
  - The TirBridge plugin is prebuilt for Win64 and UE 5.8, with its source alongside.
  - The installer is per-user, with no UI (a progress bar only), and puts the install folder on the user's PATH.
  - Keep its UpgradeCode for every later release.
  - An `msiexec /a` extract and the packaged `tir` (version, scenes, new and build of a Scene in a sandboxed Tír folder) checked out.
  - Unsigned until the owner supplies a certificate.
- **R2 done (27 Nov).**
  - README install for Windows.
  - getting-started: install for both systems; section 11 rewritten for the plugin; the assistant's three providers.
  - teachers-guide: Windows classroom setup and the plugin.
  - New `docs/RELEASE-NOTES-0.1.0.md`.
- **R3 done (27 Nov).**
  - **Cause:** where the map's border is under the sea, a line of sight through the map's water near its far edge reached the sea beyond under the map. That sea was drawn with its own sky reflection, and the map's water laid a second one over it: a pale band along the far edges.
  - **A second fault:** the sea beyond was bottomless and blended before the tone map, so a shallow-floored map read as a paler or darker square.
  - **Fix:** the sea beyond now continues the border's own floor colour and depth and deepens away from the map. Under the map's water only the water below is drawn, and the surface is laid on as the water pass lays the map's.
  - **Test:** GPU test `the_sea_beyond_the_map_meets_the_map_s_sea_without_a_seam`, seen to fail on the old shader.
  - Scene thumbnails of sea Scenes were not remade. They show the old sea beyond, a small difference at their angles.
- **R4 (27 Nov):** full gate `pwsh scripts/ci.ps1 -RequireGpu | uncommitted on 670cc2c | ci: 1437 passed, 0 failed, 22 ignored`. The verify pass's findings were fixed in one pass (see STATUS.md). GitHub `windows.yml` on the branch failed two cook-waiting window tests on the runner's software adapter; they now skip there. The packaged `tir` was smoke-tested.
- **R4, after commit `75d97aa`:**
  - **2-hour soak passed:** 120 min, 0 cook-thread panics, memory growth −308 MB (limit 200 MB), cook cache at its cap. Details in STATUS.md.
  - **`windows.yml` failed three `tir-cli` GPU drawing tests** (`snapshot`, `thumbs`) on the software adapter. They now skip there as well, and still pass on the real GPU.
  - **The next run lost its runner** in tir-cli's whole-Scene suites, which are too heavy for a hosted machine. The workflow now leaves them to the developer-PC gate (`ci.ps1 -HostedRunner`).
