# Tír — project guidance

Open-source node-based terrain generator in Rust. Apple Silicon Macs and Windows PCs. See `PRD.md`, `RESEARCH.md`, and `docs/build/PLAN.md` (the one-shot build plan with amendments A1–A4 that override the PRD for the current build).

## Build and test
Development is on both macOS (Apple Silicon) and Windows (x86_64, NVIDIA). `main` is the shared branch on GitHub (`Fiavaion/Tir`, public since 3 Dec 2026): pull before starting and push when done. Windows setup, status and backlog: `docs/build/WINDOWS.md`.

**Both**
- `rust-toolchain.toml` pins stable plus rustfmt and clippy. Run the CI script before committing; it ends with `ci: N passed, F failed, I ignored`. Read totals from that line, never by summing a merged `2>&1` log.
- GPU parity tests skip when no hardware wgpu adapter is found (a software adapter counts as none). They must pass on the developer machine's real GPU. Run the gate there with `-RequireGpu` (`TIR_REQUIRE_GPU=1` with `ci.sh`), so a missing adapter fails instead of skipping; the `ci:` line says what a run left out.
- `TIR_HOME` (if set) is the Tír folder itself and wins everywhere. Use it to sandbox the app or any agent run.

**macOS**
- Toolchain: `export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"` (rustup is installed via Homebrew; `~/.cargo/bin` does not exist on the Mac).
- `scripts/ci.sh` runs fmt, clippy -D warnings, cargo deny and tests.
- Mac-only jobs: notarised app/DMG via `scripts/package-mac.sh` (`TIR_NOTARY_PROFILE=tir-notary`), Metal parity, and the `scripts/ue-*.sh` Unreal scripts (UE 5.8 at `/Users/Shared/Epic Games/UE_5.8`; logged, not gating).

**Windows**
- PowerShell 7: `pwsh scripts/ci.ps1` (`-SkipSlow` leaves out river_guide). Needs Visual Studio Build Tools (MSVC). Quote `'--'` when passing arguments through PowerShell.
- Tír's folder is `Documents\Tir` (OneDrive-aware); `HOME` is ignored on Windows.
- Unreal 5.8 at `C:\Program Files\Epic Games\UE_5.8`; the headless editor is `Engine\Binaries\Win64\UnrealEditor-Cmd.exe`. The Unreal test scripts still need PowerShell twins (WINDOWS.md backlog).
- No GitHub testing: the Actions workflow was removed and disabled on 27 Nov (owner: out of scope). Never run or re-add GitHub CI without the owner's permission. The gate is `ci.ps1` on the developer PC.

## Rules
- Licence MIT OR Apache-2.0. No GPL code (Hesiod is reference only), no Gaea2Unreal code. Algorithms from papers; MIT references (Lague erosion, psrdnoise) may be adapted with attribution in the file header.
- No competitor trademarks or node names in UI strings (docs only).
- Parameters are world units: metres, degrees, years. Never pixels or iterations in a schema.
- Random streams are seeded by world coordinate + node seed, never by tile or thread index.
- Every node: schema, CPU reference, unit test, one-line plain-language help, synonyms.
- The UI thread never blocks on a cook.
- Determinism: same graph + inputs + backend → byte-identical output.
- No telemetry, no accounts, fully offline.

## Agent safety (both machines)
- Never take desktop screenshots. Viewing PNG snapshots Tír writes is fine.
- Never launch the GUI app from an agent without `TIR_HOME` (or `HOME` on the Mac) pointed at a temp folder. Tests never touch the real Tír folder or the Trash/Recycle Bin.
- Unreal: probe projects only. Never open the owner's own projects or kill the owner's editor. Every run passes `-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False` and fails on `Assertion failed|Fatal error|Caught signal`. Python saves only `/Game` (`EditorAssetLibrary.save_directory("/Game/", …)` + `save_map`), never `save_dirty_packages` or engine files.
- Questions for the owner go in a local HTML form (`docs/build/questions/<date>-<topic>.html`) with Export and mic dictation, not in chat.

## Status
- Morning hand-off: `docs/build/STATUS.md`. Session scorecard: `docs/build/SCORECARD.md`.
