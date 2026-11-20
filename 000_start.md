# 000_start: pick up Tír on a new machine

> **Out of date (written 1 Nov 2026).** For the current state and next steps read [000_switchMA.md](000_switchMA.md) (20 Nov 2026). The toolchain table and the memory-restore steps below still hold.

**How to use:** on the new machine, tell Claude: "Read 000_start.md and get this project running." Then Claude follows this file top to bottom. Written 1 Nov 2026 on the Mac, at the end of the final Mac pass. From now on the main development machine is a Windows PC.

## 1. Where things stand

- One branch: `main`, pushed to https://github.com/Fiavaion/Tir (private). There are no other branches, worktrees or stashes.
- Hand-over commit: see `git log -1` after cloning. The last Mac merges were the soak test (`c0eef7c`) and the Unreal bridge pull fix (`451078e`).
- Milestone: M6 hardening. The soak test and the node-controls redesign (settings panel, node flags, Freeze, Effect mask) are done and merged (2 Nov).
- Nothing is paused. The next step is the owner's manual test.
- Full status, deferrals and references: `docs/build/STATUS.md`. Windows specifics and backlog: `docs/build/WINDOWS.md`.

## 2. Toolchain

| Tool | Version on the Mac | Windows install |
|---|---|---|
| Rust (stable, via `rust-toolchain.toml`) | rustc 1.99.1 | `winget install Rustlang.Rustup` |
| MSVC linker + Windows SDK | (n/a on Mac) | `winget install Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"` |
| PowerShell 7 | (n/a) | `winget install Microsoft.PowerShell` |
| Git | 2.54 | `winget install Git.Git` |
| GitHub CLI | 2.101 | `winget install GitHub.cli` |
| Python 3 (Unreal script tests) | 3.15 | `winget install Python.Python.3.12` (3.12 or newer is fine) |
| cargo-deny (optional, licence check) | 0.20.2 | `cargo install cargo-deny` |
| Unreal Engine 5.8 (optional) | `/Users/Shared/Epic Games/UE_5.8` | Epic Games Launcher, `C:\Program Files\Epic Games\UE_5.8` |
| Ollama (optional, local assistant) | | `winget install Ollama.Ollama` |

- Key dependencies: wgpu 30 (DX12/Vulkan on Windows), egui/eframe 0.36.
- Environment: none required. `TIR_HOME` sandboxes the app (see CLAUDE.md). The GPU is an NVIDIA card through wgpu; there is no CUDA yet.

## 3. Clone, build, test

```powershell
gh auth login
gh repo clone Fiavaion/Tir $HOME\Projects\Tir
cd $HOME\Projects\Tir
pwsh scripts/ci.ps1            # fmt, clippy, deny, all tests; last line "ci: N passed, F failed, I ignored"
pwsh scripts/ci.ps1 -SkipSlow  # without the ~20 min river_guide suite
cargo run -p tir-app --release
```

- Expected on the Mac (Metal): `ci: 604 passed, 0 failed, 11 ignored`. Windows has **never** been run, so expect some first-run failures; they are backlog item 1 in WINDOWS.md. Path-string assertions and GPU parity are the likely ones.
- Known slow or flaky: `river_guide` (~18 min in debug); `tests/water.rs` guide test is very slow if a soak shares the GPU; `soak::short_soak` (90 s, 300 MB limit) could flake under heavy load.
- Read the totals from the `ci:` line, never by summing a merged `2>&1` log.

## 4. Restore Claude's setup

1. If `~/.claude` is not yet a Rassel clone, follow Rassel's README "First-time setup".
2. Copy the project memory: `notes/claude-memory/*.md` go into `~/.claude/projects/<key>/memory/`. The key is the clone path with `:`, `\` and `/` replaced by `-`. For `C:\Users\<you>\Projects\Tir` that is `C--Users-<you>-Projects-Tir`.
   ```powershell
   $key = ((Resolve-Path .).Path -replace '[:\\/]', '-')
   $dst = Join-Path $HOME ".claude\projects\$key\memory"
   New-Item -ItemType Directory -Force $dst | Out-Null
   Copy-Item notes\claude-memory\*.md $dst
   ```

## 5. Standing rules not in CLAUDE.md

- Pushing `main` to Fiavaion/Tir is approved by the owner (1 Nov 2026). Never force-push.
- Commits end with the `Co-Authored-By: Claude ...` line, and CI runs before every commit.
- The rest (agent safety, Unreal limits, questions as HTML forms, routing) is in CLAUDE.md and the memory files.

## 6. Next work, in order

1. Run the arrive checks above: install, clone, memory, `pwsh scripts/ci.ps1`. Fix first-run Windows failures (WINDOWS.md backlog 1, 4).
2. The owner's manual test of the app, on the Mac build or a Windows `cargo run`.
3. Fix what the owner's manual test finds, then the small Freeze gaps listed in STATUS.md.
4. Accessibility pass.
5. The rest of the WINDOWS.md backlog: GPU parity on DX12/NVIDIA, PowerShell twins of the `ue-*.sh` scripts, Credential Manager for the API key, packaging.

## 7. Open owner decisions

All are in `docs/build/STATUS.md`:
- the cook-cache budget (2 GiB, about 3 GB of memory while editing);
- the soak gate headroom (198 MB against 200 MB);
- the Scene tweaks with no answer yet.
