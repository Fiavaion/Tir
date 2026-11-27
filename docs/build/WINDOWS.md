# Tír on Windows: setup and hand-over

Written 1 Nov 2026, at the end of the final Mac pass. From here, day-to-day development happens on a Windows PC: x86_64, an NVIDIA GPU, Windows 11 and Unreal 5.8. The Mac is only needed for the jobs listed under "Mac-only jobs".

## Where Windows support stands

- The whole workspace compiles and passes clippy for `x86_64-pc-windows-msvc`. This was checked by cross-compiling from the Mac with `cargo clippy --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings`.
- **Nothing has been linked or run on Windows yet.** The first `pwsh scripts/ci.ps1` on the PC is the first real Windows test run.
- Done for Windows already:
  - Home folder: `crates/tir-core/src/folders.rs` uses the Documents known folder, which follows a OneDrive redirect.
  - Memory guard: `GlobalMemoryStatusEx`.
  - wgpu DX12 and Vulkan backends.
  - No console window for the app.
  - Reserved file names (CON, NUL, COM1 …) are made safe.
  - Wording: Ctrl in place of ⌘, Recycle Bin, File Explorer (`crates/tir-ui/src/platform.rs`).
  - Line endings pinned (`.gitattributes`).
  - A GitHub Actions job (`.github/workflows/windows.yml`) and `scripts/ci.ps1`.

## Setting up a fresh PC

Run these in PowerShell 7 unless a step says otherwise.

1. **Tools** (winget):
   ```powershell
   winget install Git.Git Microsoft.PowerShell GitHub.cli Microsoft.VisualStudioCode Rustlang.Rustup Python.Python.3.12
   winget install Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
   ```
   - The Build Tools provide the MSVC linker and the Windows SDK; Rust on Windows needs them.
   - Python is used by the tests that compile the Unreal Python scripts.
   - Open a new PowerShell 7 window afterwards, so PATH picks everything up.
   - `scripts/ci.ps1` needs PowerShell 7 (`pwsh`), not the built-in Windows PowerShell 5.1.
2. **Optional:**
   - `cargo install cargo-deny`, for the licence check in `ci.ps1`. It is skipped if missing.
   - Ollama, for the local assistant.
   - The latest NVIDIA Studio or Game Ready driver.
3. **Clone:**
   ```powershell
   gh auth login
   gh repo clone Fiavaion/Tir $HOME\Projects\Tir
   cd $HOME\Projects\Tir
   ```
   - The repository is private.
   - Keep Git's default line-ending setting. `.gitattributes` decides line endings per file type, which keeps byte-hashed data (scenes, goldens, shaders, the Unreal Python) identical on both machines.
4. **VS Code:**
   - Open the folder and accept the recommended extensions: rust-analyzer, Even Better TOML, PowerShell and EditorConfig.
   - `rust-toolchain.toml` makes rustup install stable plus rustfmt and clippy on first build.
5. **First full check:**
   ```powershell
   pwsh scripts/ci.ps1            # fmt, clippy, deny, every test; ends with "ci: N passed, F failed, I ignored"
   pwsh scripts/ci.ps1 -SkipSlow  # the same without the ~20 min river_guide suite
   ```
   - The GPU parity tests run on the NVIDIA card here; on GitHub's runners they skip.
   - Expect a few first-run failures that only a real Windows run can show. See the backlog below.
6. **Run the app:**
   ```powershell
   cargo run -p tir-app --release
   cargo run -p tir-cli --release -- --help    # the `tir` tool
   ```
7. **Unreal 5.8:**
   - Install it from the Epic Games Launcher. The default path is `C:\Program Files\Epic Games\UE_5.8`, and the headless editor is `Engine\Binaries\Win64\UnrealEditor-Cmd.exe`.
   - In the Unreal project, enable the Python Editor Script Plugin, then follow the bridge steps in `docs/guide/getting-started.md`.

## Where Tír keeps files on Windows

- **App folder:** `Documents\Tir`, in the real Documents folder. If OneDrive has redirected it, that is `OneDrive\Documents\Tir`. It holds settings.toml, Recipes, Scenes, Lessons, My Presets and the Unreal hand-over folder `Bridge`.
- **`TIR_HOME`:** if set, it is the Tír folder itself and wins on every platform. On Windows, `HOME` is ignored, because Git Bash sets it.
- **Sandboxing for agents and tests:** set `TIR_HOME` to a temporary folder before launching the app or anything that writes settings:
  ```powershell
  $env:TIR_HOME = Join-Path $env:TEMP "tir-sandbox"; cargo run -p tir-app --release
  ```
- The test suite already uses its own temporary folder and never touches `Documents\Tir`.

## Mac-only jobs (the only reasons to use the Mac again)

- **Signed and notarised macOS app and DMG:** `scripts/package-mac.sh`, with `TIR_NOTARY_PROFILE=tir-notary`. Needs the Mac's keychain profile.
- **Metal GPU parity:** `scripts/ci.sh` on the Mac.
- **The Unreal headless scripts as written:** `scripts/ue-*.sh` point at the Mac Unreal install. On Windows they need PowerShell twins (backlog item 3).

Pull before working on either machine and push when done; `main` is the shared branch.

## Windows backlog, most important first

1. **First real run.**
   - Run `pwsh scripts/ci.ps1` and trigger one GitHub Actions run of `windows.yml` (Actions tab → windows → Run workflow).
   - Neither has ever been run; fix what they show.
2. **GPU parity on DX12/Vulkan and NVIDIA.**
   - Files: `crates/tir-hal/src/lib.rs`, `crates/tir-nodes/src/gpu.rs` and the WGSL kernels in `crates/tir-kernels`.
   - Tolerances and byte-identical results were only ever proven on Metal; fused multiply-add can differ.
   - Check `required_limits: adapter.limits()` on the NVIDIA card against the app GPU limits bug noted in the water notes.
   - Determinism is per backend: the same graph, inputs and backend give identical bytes.
3. **PowerShell twins of the Unreal scripts:** `scripts/ue-bridge-test.ps1` (with `ue-lib.ps1`) is done; `ue-spline-test.sh`, `ue-material-e2e.sh` and `ue-viewer-project.sh` still need twins. A missing editor now prints SKIPPED (`TIR_UE_REQUIRED=1` makes it fail).
   - They must keep the same safety rules: probe projects only; pass `-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False`; fail on `Assertion failed|Fatal error|Caught signal`; save only `/Game`.
   - Then smoke-test push and pull through `Documents\Tir\Bridge`, including with a OneDrive-redirected Documents.
4. **Path strings in test assertions:** a few tests compare `display()` strings against `/` paths, e.g. the expected preset key in `crates/tir-ui/src/recent.rs`. Fix any that the first run trips on.
5. **Claude API key storage:**
   - `secrets::Keychain` in `crates/tir-ai/src/lib.rs` is the platform store (macOS Keychain, Windows DPAPI).
   - Done: on Windows the key is kept in a DPAPI-protected file (`%LOCALAPPDATA%\Tir\claude-key.dpapi`, or `TIR_HOME`); the UI text still says "macOS Keychain".
6. **Packaging (FR-H2 in PRD.md):**
   - Done: `pwsh scripts/package-windows.ps1` makes `target\package\Tir-<version>-x64.msi` and a portable `Tir-<version>-x64.zip` with the same files: `tir-app.exe`, `tir.exe`, the two licences, `THIRD-PARTY-NOTICES.txt`, `README.md` and the `TirBridge` Unreal plugin, prebuilt for Win64 with RunUAT BuildPlugin (`-SourcePlugin`, or no Unreal 5.8 found, ships its source instead).
   - The msi is a per-user install (no admin): `%LOCALAPPDATA%\Programs\Tir`, a "Tír" Start-menu shortcut, and the folder on the user's PATH so `tir` runs in a new terminal. Its UpgradeCode is fixed in `packaging/windows/tir.wxs`, so a later version replaces an earlier one. Check one without installing: `msiexec /a <msi> /qn TARGETDIR=<empty temp folder>`.
   - Both exes carry the icon and a version resource (`build.rs` in `crates/tir-app` and `crates/tir-cli`, crate `winresource`). `packaging/windows/tir.ico` is made from the Mac's 1024 icon by `packaging/windows/make-icon.ps1`.
   - The notices are generated by cargo-about from the binaries' dependency tree (`packaging/windows/about.toml`, `notices.hbs`); a licence not on its accepted list (the same list as `deny.toml`) stops the package.
   - Needs WiX 5 (`dotnet tool install --global wix --version 5.0.2`) and cargo-about (`cargo install cargo-about --locked --features cli`).
   - Signing: set `TIR_SIGN_CERT` (a .pfx) and `TIR_SIGN_PASSWORD` and the script signs both exes and the msi with a timestamp (`TIR_SIGN_TIMESTAMP` to change the server); otherwise it says "unsigned". Unsigned installers show a SmartScreen warning; a code-signing certificate is the owner's to buy if the college needs it.
7. **Unix-only tests:** the symlink-escape and permissions tests are `cfg(unix)` (`crates/tir-nodes/src/util.rs`, `crates/tir-cli/src/materials.rs`, `crates/tir-ui/src/presets.rs`). Add Windows equivalents, using junctions or `std::os::windows::fs::symlink_file` with Developer Mode on.
8. **Soak test:** the 2-hour memory soak is in [SOAK.md](SOAK.md) (PowerShell command under "Windows"). `pwsh scripts/ci.ps1` already runs the short 90 s version. The 200 MB gate was only proven on Metal (198 MB); expect different numbers on Windows and check them.
9. **Later, from the PRD:**
   - the CUDA backend (M5): optional, since wgpu already runs on NVIDIA;
   - the Mac → Windows LAN push for Unreal (FR-U10).

## Rules that carry over unchanged

- Everything in `CLAUDE.md`: licence, world units, determinism, node checklist, a UI that never blocks, offline.
- Agent safety:
  - never take desktop screenshots;
  - sandbox the GUI with `TIR_HOME`;
  - tests never touch `Documents\Tir` or the Recycle Bin;
  - Unreal scripts save only `/Game`;
  - never kill the owner's editor or touch the owner's own Unreal projects.
