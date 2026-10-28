#!/usr/bin/env bash
# Local CI: fmt, clippy, deny (if installed), tests.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cd "$(dirname "$0")/.."
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
if command -v cargo-deny >/dev/null 2>&1; then cargo deny check licenses; else echo "cargo-deny not installed; skipping"; fi
cargo test --workspace "$@"
