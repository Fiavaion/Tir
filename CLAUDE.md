# Tír — project guidance

Open-source node-based terrain generator in Rust. Apple Silicon first. See `PRD.md`, `RESEARCH.md`, and `docs/build/PLAN.md` (the one-shot build plan with amendments A1–A4 that override the PRD for the current build).

## Build and test
- Rust toolchain: `export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"` (rustup is installed via Homebrew; `~/.cargo/bin` does not exist on this machine).
- `scripts/ci.sh` runs fmt, clippy -D warnings, cargo deny and tests. Run it before committing.
- GPU parity tests skip when no wgpu adapter is found; they must pass on this Mac (M5 Pro).
- The UE headless test needs UE 5.8 at `/Users/Shared/Epic Games/UE_5.8`; it is logged, not gating.

## Rules
- Licence MIT OR Apache-2.0. No GPL code (Hesiod is reference only), no Gaea2Unreal code. Algorithms from papers; MIT references (Lague erosion, psrdnoise) may be adapted with attribution in the file header.
- No competitor trademarks or node names in UI strings (docs only).
- Parameters are world units: metres, degrees, years. Never pixels or iterations in a schema.
- Random streams are seeded by world coordinate + node seed, never by tile or thread index.
- Every node: schema, CPU reference, unit test, one-line plain-language help, synonyms.
- The UI thread never blocks on a cook.
- Determinism: same graph + inputs + backend → byte-identical output.
- No telemetry, no accounts, fully offline.

## Status
- Morning hand-off: `docs/build/STATUS.md`. Session scorecard: `docs/build/SCORECARD.md`.
