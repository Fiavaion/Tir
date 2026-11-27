#!/usr/bin/env bash
# Render the start-up picker thumbnails: one 480x300 JPEG per shipped Scene, Recipe and
# Advanced lesson, written to scenes/thumbs/<slug>.jpg (Scenes), scenes/thumbs/recipe-<slug>.jpg
# (Recipes) and scenes/thumbs/lesson-<slug>.jpg (lessons/advanced/).
# tir-ui compiles these files in (crates/tir-ui/src/picker.rs), so rebuild the app afterwards.
#
# Regenerate after any change that alters how a scene looks (nodes, kernels, colour, viewport):
#   scripts/scene-thumbs.sh              every Scene, Recipe and Advanced lesson
#   scripts/scene-thumbs.sh caldera      just the named slugs (Scene, Recipe or lesson)
#
# `tir thumbs` renders each project from its own saved view ([view] in project.toml, which
# mkscene.py fills from the scene spec's camera) and encodes the JPEG itself (quality 72,
# TIR_THUMB_QUALITY to change), so macOS and Windows write the same bytes for the same build.
# Windows twin: scripts/scene-thumbs.ps1.
set -euo pipefail
if [ -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]; then
  export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
fi
cd "$(dirname "$0")/.."

cargo build --release -p tir-cli
target/release/tir thumbs --out scenes/thumbs --quality "${TIR_THUMB_QUALITY:-72}" "$@"
du -sh scenes/thumbs
