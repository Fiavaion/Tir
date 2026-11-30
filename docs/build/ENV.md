# Environment variables

None of these is needed to use Tír. They exist for scripted runs, smoke tests and sandboxing.
The app reads its own set once, at start-up, in `crates/tir-ui/src/dev.rs`.

| Variable | Read by | What it does |
|---|---|---|
| `TIR_HOME` | every crate (`tir_core::folders`) | The Tír folder itself (settings, Recipes, Scenes, Lessons, Presets, Bridge, Recovery). Wins over `Documents\Tir`. Point it at a temp folder to sandbox the app or any agent run. |
| `TIR_MODE` | app | `learning`, `standard` or `advanced`: start in that mode, whatever the settings file says. |
| `TIR_RECIPE` | app | A Recipe slug (`rolling-hills`): open it at start instead of the last project. |
| `TIR_START` | app | `graph`, `replay` or `lessons`: open that view at launch (unattended smoke tests). |
| `TIR_ASSISTANT` | app | Set to anything: open the Assistant panel at launch. |
| `TIR_BRIDGE_DIR` | `tir-ue` | The Unreal bridge folder, instead of `<Tír folder>/Bridge`. |
| `TIR_UI_SHOTS` | `tir-ui` interface pictures (`ui_shots` test) | A folder: `cargo test -p tir-ui ui_shots -- --ignored` draws the app's own window off-screen (picker, Simple view, graph, menus, dialogs, a small window) and writes one PNG per screen there, for reviewing the interface without a desktop screenshot. Unset, the test does nothing. |
| `TIR_TUTS_SCREENS` | `tir-ui` tutorial screens (`tuts_screens` test) | A folder: `cargo test -p tir-ui tuts_screens -- --ignored` draws every screen the how-to videos show at the filming size (2560×1440 pixels, 1.5 pixels per point, dark theme) and writes `<name>.png`, `<name>.texts.json` (every text drawn, its rect and clip, and whether it is cut off) and `<name>.a11y.json` (the accessibility tree) per screen there, all rects in the PNG's pixels. Unset, the test does nothing. |
| `TIR_SOAK_MINUTES` | `tir-ui` soak test | Length of the full soak run (default 120); see `SOAK.md`. |
| `TIR_REQUIRE_GPU` | GPU tests (`tir_hal::test_support`) | Set to anything but 0: a GPU test that finds no hardware graphics adapter fails instead of skipping. Unset, such a test returns early and counts as passed, which is right on a machine with no graphics card and hides a driver fault on one that has it. `pwsh scripts/ci.ps1 -RequireGpu` sets it; with `ci.sh`, set it in the environment. |
| `TIR_TEST_WATCHDOG_SECS` | GPU and app tests (`tir_hal::test_support`) | How long one GPU or app test may stay at one step before the test watchdog prints every running test with its step and aborts the run (default 1200). |
| `ANTHROPIC_API_KEY` | `tir-ai` | The Claude API key where no Keychain can hold it (Windows). |
