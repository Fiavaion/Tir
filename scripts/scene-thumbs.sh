#!/usr/bin/env bash
# Render the start-up picker thumbnails: one 480x300 JPEG per shipped Scene, Recipe and
# Advanced lesson, written to scenes/thumbs/<slug>.jpg (Scenes), scenes/thumbs/recipe-<slug>.jpg
# (Recipes) and scenes/thumbs/lesson-<slug>.jpg (lessons/advanced/).
# tir-ui compiles these files in (crates/tir-ui/src/picker.rs), so rebuild the app afterwards.
#
# Regenerate after any change that alters how a scene looks (nodes, kernels, colour, viewport):
#   scripts/scene-thumbs.sh              every Scene and Recipe
#   scripts/scene-thumbs.sh caldera      just the named slugs (Scene or Recipe)
#
# Each project is rendered from its own saved view ([view] in project.toml, which mkscene.py
# fills from the scene spec's camera). Needs macOS (sips does the JPEG encode).
set -euo pipefail
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
cd "$(dirname "$0")/.."

QUALITY="${TIR_THUMB_QUALITY:-72}"
OUT="scenes/thumbs"
TIR="target/release/tir"
cargo build --release -p tir-cli
mkdir -p "$OUT"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

WANTED=" $* "

render() { # kind slug outfile
  local kind="$1" slug="$2" out="$3"
  if [ "$WANTED" != "  " ] && [[ "$WANTED" != *" $slug "* ]]; then return 0; fi
  if [ "$kind" = lesson ]; then
    # Advanced lessons are plain folders: render a copy so the shipped one is never written.
    cp -R "lessons/advanced/$slug.tir" "$WORK/$slug.tir"
  else
    "$TIR" new "$WORK/$slug.tir" "--$kind" "$slug" >/dev/null
  fi
  if ! "$TIR" snapshot "$WORK/$slug.tir" --res 505 --width 480 --height 300 \
      --out "$WORK/$slug.png" >/dev/null 2>"$WORK/err"; then
    echo "$slug: FAILED"
    cat "$WORK/err"
    return 0
  fi
  sips -s format jpeg -s formatOptions "$QUALITY" "$WORK/$slug.png" --out "$out" >/dev/null
  echo "$slug: $(wc -c <"$out" | tr -d ' ') bytes"
}

for s in $("$TIR" scenes | awk '{print $1}'); do
  render scene "$s" "$OUT/$s.jpg"
done
for r in $("$TIR" recipes | awk '{print $1}'); do
  render recipe "$r" "$OUT/recipe-$r.jpg"
done
for d in lessons/advanced/*.tir; do
  l="$(basename "$d" .tir)"
  render lesson "$l" "$OUT/lesson-$l.jpg"
done
du -sh "$OUT"
