#!/bin/zsh
# End to end: a real Scene pushed with the starter landscape material, imported into Unreal 5.8 headless,
# checked, and rendered to PNGs. Logged, not gating (needs UE 5.8 at /Users/Shared/Epic Games/UE_5.8).
# 1. `tir push <scene> --starter-material --fit` into a scratch bridge folder (never ~/Documents/Tir/Bridge).
# 2. One editor run (-ExecCmds, so the editor ticks) of docs/spikes/ue-headless/run_material_e2e.py on the
#    probe project: imports the push twice, checks heights, paint layers, MI_Tir_<label> and its parent
#    M_TirLandscape_<sig>, textures imported once, instance parameters and the ack; then renders an overview,
#    a mid view and a grass/rock close-up with a SceneCapture2D, first with the textured material and then
#    with the flat M_TirLayers, into <out>/{textured,flat}-{overview,mid,closeup}.png.
# 3. Delete the probe project's Content/.
# Usage: scripts/ue-material-e2e.sh [scene.tir]   (default scenes/river-gorge.tir)
# Env: TIR_E2E_OUT (default ue-test/material-e2e), TIR_E2E_SUN=0 keeps the level's own sun angle.
# Exit 0 when every check in e2e-check.json passed and the editor did not assert; look at the PNGs yourself.
set -e
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UE="/Users/Shared/Epic Games/UE_5.8/Engine/Binaries/Mac/UnrealEditor-Cmd"
[ -x "$UE" ] || { echo "UE 5.8 not found at $UE (logged, not gating)"; exit 0; }
SCENE="${1:-$ROOT/scenes/river-gorge.tir}"
SPIKE="$ROOT/docs/spikes/ue-headless"
OUT="${TIR_E2E_OUT:-$ROOT/ue-test/material-e2e}"
rm -rf "$OUT" "$SPIKE/Content"; mkdir -p "$OUT"
trap 'rm -rf "$SPIKE/Content"' EXIT
export TIR_E2E_OUT="$OUT" TIR_E2E_SUN="${TIR_E2E_SUN:-1}"
export TIR_BRIDGE_DIR="$OUT/bridge" TIR_BRIDGE="$OUT/bridge/Tir"
t0=$SECONDS
cargo build --release -p tir-cli >/dev/null
"$ROOT/target/release/tir" push "$SCENE" --starter-material --fit
echo "push: $((SECONDS - t0)) s"
t1=$SECONDS
# -ExecCmds keeps the editor running so the script can tick it; the script quits the editor itself.
# The alarm stops a hung editor after 15 minutes.
perl -e 'alarm shift; exec @ARGV' 900 "$UE" "$SPIKE/TirProbe.uproject" -ExecCmds="py $SPIKE/run_material_e2e.py" \
  -unattended -nopause -nosplash -stdout -FullStdOutLogOutput > "$OUT/ue.log" 2>&1 || true
echo "editor: $((SECONDS - t1)) s (log: $OUT/ue.log)"
grep -E "TIRE2E (load|wrote|switched|light|render failed|failed|done)|\[tir\] (WARNING|STEP FAILED)" "$OUT/ue.log" \
  | sed 's/^.*LogPython: //' | awk '!seen[$0]++' | cut -c1-300
# A weight texture the landscape merged before it had any mips paints nothing (seen with a warm DDC).
grep -E "Weight_.* contains no miplevels" "$OUT/ue.log" | sed 's/^.*LogTexture: //' | awk '!seen[$0]++' | cut -c1-160 || true
echo "--- checks ($OUT/e2e-check.json)"
python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
for k, v in d["checks"].items():
    print("  %-4s %s" % ("ok" if v else "FAIL", k))
print("  heights: mean %s m, max %s m off the push" % (d.get("height_mean_abs_diff_m"), d.get("height_max_abs_diff_m")))
print("  material: %s (parent %s)" % (d.get("landscape_material"), d.get("instance_parent")))
for w in d.get("ack_warnings", []):
    print("  ack warning: " + w)
print("  images: " + ", ".join(d.get("images", [])))
if "error" in d:
    print(d["error"])
sys.exit(0 if d["ok"] else 1)
' "$OUT/e2e-check.json"
! grep -qE "Assertion failed|Fatal error" "$OUT/ue.log"
