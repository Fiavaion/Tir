#!/usr/bin/env bash
# Local CI: fmt, clippy, deny (if installed), tests.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cd "$(dirname "$0")/.."
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
# What was left out goes on the last line with the totals, where a gate record is read from.
# TIR_REQUIRE_GPU=1 makes a GPU test that finds no graphics card fail instead of skipping.
notes=""
[ -n "${TIR_REQUIRE_GPU:-}" ] || notes="; GPU tests skip without a graphics card"
if command -v cargo-deny >/dev/null 2>&1; then cargo deny check advisories licenses bans sources; else echo "cargo-deny not installed; skipping"; notes="$notes; cargo-deny NOT RUN (not installed)"; fi
# Test results go to stdout and build progress to stderr; summing stdout alone gives a total that a
# merged `2>&1` log cannot.
results=$(mktemp)
trap 'rm -f "$results"' EXIT
cargo test --workspace "$@" | tee "$results"
awk '/^test result:/ { p += $4; f += $6; i += $8; n++ }
  END { printf "ci: %d passed, %d failed, %d ignored (%d test runs)%s\n", p, f, i, n, notes }' notes="$notes" "$results"
