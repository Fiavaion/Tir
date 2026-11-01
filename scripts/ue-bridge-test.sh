#!/bin/zsh
# End-to-end check of the Unreal file bridge, headless. Needs UE 5.8 at /Users/Shared/Epic Games/UE_5.8.
# 1. `tir push` a Recipe into a temporary bridge folder.
# 2. Run the editor with run_bridge.py: it imports the push (height and material layers) onto a
#    texture-patch layer, reads the paint layers back, answers a pull, and saves the level to a
#    scratch map in the probe project.
# 3. Run the editor again with run_reload.py: it reopens that map from disk and checks the patch
#    still carries the layers and the same heights (the student saves and reopens their level), answers a
#    pull, then rescales the landscape (TIR_RESCALE, 2x across and 4x up) and answers another pull.
# 4. Run the editor a third time with run_material.py on two hand-made pushes that carry a textured
#    material (make_material_push.py): base material, instance, textures imported once, a changed tiling
#    updates the instance, a value the student changed in between is kept and warned.
# 5. Delete the probe project's Content/ (the scratch map and Tir's assets).
# TIR_UE_SCALE=0.25 pushes at that "Size in Unreal" and also checks the pull comes back at real size. At any
# size the rescaled pull must come back at real size (the push's scale is recorded at 1x too).
# Exit 0 when both acks, the layer check, the reload check, heights before/after reload (traced, and the reopened
# pull's min/max/mean against the pull before saving), the rescaled pull and
# the material check agree, and no editor run hit an assertion or crashed.
set -e
export PATH="$HOME/.cargo/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UE="/Users/Shared/Epic Games/UE_5.8/Engine/Binaries/Mac/UnrealEditor-Cmd"
[ -x "$UE" ] || { echo "UE 5.8 not found at $UE (logged, not gating)"; exit 0; }
SPIKE="$ROOT/docs/spikes/ue-headless"
WORK="${TIR_UE_WORK:-$ROOT/ue-test/bridge}"
rm -rf "$WORK" "$SPIKE/Content"; mkdir -p "$WORK"
trap 'rm -rf "$SPIKE/Content"' EXIT
export TIR_BRIDGE_DIR="$WORK"
export TIR_SAVE_MAP="/Game/TirScratch/BridgeReload"
cargo build --release -p tir-cli >/dev/null
TIR="$ROOT/target/release/tir"
PROJ="$WORK/proj.tir"
"$TIR" new "$PROJ" --recipe rolling-hills >/dev/null
SCALE_ARGS=()
if [ -n "$TIR_UE_SCALE" ]; then SCALE_ARGS=(--scale "$TIR_UE_SCALE"); fi
"$TIR" push "$PROJ" --res 505 --layer Tir --fit "${SCALE_ARGS[@]}"
"$TIR" pull --layer Tir --res 505
export TIR_BRIDGE="$WORK/Tir"
# Real size across X, from the project (a fitted push makes the landscape this size times its "Size in Unreal").
REAL_M="$(awk '/^size_m/ {getline; gsub(/[ ,]/, ""); print; exit}' "$PROJ/project.toml")"
REAL_M="${REAL_M%.*}"
[ -n "$REAL_M" ] || { echo "FAILED: no size_m in $PROJ/project.toml"; exit 1; }
# Gates. Never `grep -q a && grep -q b` on a line of its own: under `set -e` only the last command of an && list
# stops the script, so a failing first grep would pass silently.
need() { grep -q "$1" "$2" || { echo "FAILED: $2 has no $1"; exit 1; }; }
# `pull-show` output $1 must be back at real size and contain $2; $3 names the pull.
at_real_size() {
  case "$1" in *"scaled back to real size"*) ;; *) echo "FAILED: $3 is not scaled back to real size"; exit 1;; esac
  case "$1" in *"over $REAL_M m"*) ;; *) echo "FAILED: $3 is not $REAL_M m across"; exit 1;; esac
  case "$1" in *"$2"*) ;; *) echo "FAILED: $3 does not say \"$2\""; exit 1;; esac
}
# "lo hi mean" from a `pull-show` output's "heights LO..HI m (mean M)".
heights_of() { print -r -- "$1" | sed -nE 's/.*heights (-?[0-9.]+)\.\.(-?[0-9.]+) m \(mean (-?[0-9.]+)\).*/\1 \2 \3/p'; }
# The pull $2 (named $3) must have the heights of the pull $1: min, max and mean within HEIGHT_TOL metres. A flat
# export (every height the same) decodes to one value everywhere, so the pull $1 must also have some relief.
HEIGHT_TOL=1.0
same_heights() {
  awk -v a="$(heights_of "$1")" -v b="$(heights_of "$2")" -v tol="$HEIGHT_TOL" 'BEGIN {
    if (split(a, x, " ") != 3 || split(b, y, " ") != 3 || x[2] - x[1] < 1.0) exit 1
    for (i = 1; i <= 3; i++) { d = x[i] - y[i]; if (d < 0) d = -d; if (d > tol) exit 1 }
  }' || { echo "FAILED: $3 has heights $(heights_of "$2") (min max mean), not $(heights_of "$1") within $HEIGHT_TOL m"; exit 1; }
}
# Each editor run is stopped after 15 minutes if it hangs.
# A crashed editor must not leave a crash-reporter window on the desktop: with unattended bug reports off the
# editor does not start CrashReportClient (-nocrashreports alone does not stop it on Mac). Crashes are still
# logged ("Critical error"). no_crc closes any reporter that names a test project anyway, never others.
NOCRC='-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False'
no_crc() { pkill -f "CrashReportClient.*(TirProbe|SplineProbe)" || true; }
perl -e 'alarm shift; exec @ARGV' 900 "$UE" "$SPIKE/TirProbe.uproject" -ExecutePythonScript="$SPIKE/run_bridge.py" \
  "$NOCRC" -unattended -nopause -nosplash -stdout -FullStdOutLogOutput > "$WORK/ue.log" 2>&1 || true
no_crc
grep -E "TIRBR|\[tir\]" "$WORK/ue.log" | sed 's/^.*LogPython: //' | awk '!seen[$0]++' | tail -30
echo "--- ack.json"
cat "$TIR_BRIDGE/ack.json"
echo "--- layer-check.json (material layers read back from the landscape)"
cat "$TIR_BRIDGE/layer-check.json"
echo "--- pull-ack.json"
cat "$TIR_BRIDGE/pull-ack.json"
echo "--- pulled landscape, decoded by Tir (expecting real size: $REAL_M m)"
BEFORE="$("$TIR" pull-show --layer Tir)"
echo "$BEFORE"
need '"ok": true' "$TIR_BRIDGE/ack.json"
need '"ok": true' "$TIR_BRIDGE/pull-ack.json"
need '"ok": true' "$TIR_BRIDGE/layer-check.json"
# Pulled back at the project's real width at any size (pushed smaller, also scaled back and said so).
case "$BEFORE" in *"over $REAL_M m"*) ;; *) echo "FAILED: the pull before saving is not $REAL_M m across"; exit 1;; esac
if [ -n "$TIR_UE_SCALE" ]; then at_real_size "$BEFORE" "sent at" "the pull before saving"; fi
rm -f "$TIR_BRIDGE/pull-ack.json"
rm -rf "$TIR_BRIDGE/pull-reopened"
export TIR_RESCALE="2,2,4"
perl -e 'alarm shift; exec @ARGV' 900 "$UE" "$SPIKE/TirProbe.uproject" -ExecutePythonScript="$SPIKE/run_reload.py" \
  "$NOCRC" -unattended -nopause -nosplash -stdout -FullStdOutLogOutput > "$WORK/ue-reload.log" 2>&1 || true
no_crc
grep -E "TIRRL (load|reload|pull|rescaled)" "$WORK/ue-reload.log" | sed 's/^.*LogPython: //' | awk '!seen[$0]++' | cut -c1-400
echo "--- reload-check.json"
cat "$TIR_BRIDGE/reload-check.json"
# The extent comes from the actor's bounds, so the real-size checks hold. The rescaled pull's heights are not
# compared: rescaling re-merges the edit layers, and Tir's texture patch (its own actor, in world metres) does not
# follow the landscape's scale, so Unreal's terrain itself changes.
echo "--- pulled after reopening and rescaling the landscape ($TIR_RESCALE), decoded by Tir"
need '"ok": true' "$TIR_BRIDGE/pull-ack.json"
[ -d "$TIR_BRIDGE/pull-reopened" ] || { echo "FAILED: run_reload.py did not answer the rescaled pull"; exit 1; }
RESCALED="$("$TIR" pull-show --layer Tir)"
echo "$RESCALED"
at_real_size "$RESCALED" "rescaled in Unreal" "the pull after rescaling"
echo "--- pulled after reopening the saved level (before the rescale), decoded by Tir"
rm -rf "$TIR_BRIDGE/pull"
mv "$TIR_BRIDGE/pull-reopened" "$TIR_BRIDGE/pull"
AFTER="$("$TIR" pull-show --layer Tir)" || { echo "FAILED: the pull after reopening could not be decoded"; exit 1; }
echo "$AFTER"
# The size record is saved with the level: the reopened landscape still pulls back at real size, at any size.
case "$AFTER" in *"over $REAL_M m"*) ;; *) echo "FAILED: the pull after reopening is not $REAL_M m across"; exit 1;; esac
if [ -n "$TIR_UE_SCALE" ]; then at_real_size "$AFTER" "sent at" "the pull after reopening"; fi
# The reopened level pulls the same heights as before saving (an empty export after a reopen comes back flat).
same_heights "$BEFORE" "$AFTER" "the pull after reopening"
# Heights are checked by line traces against the landscape collision, before saving and after reopening.
need '"layers_ok": true' "$TIR_BRIDGE/reload-check.json"
need '"heights_ok": true' "$TIR_BRIDGE/reload-check.json"
# Textured landscape material, from hand-made pushes in the same bridge folder.
python3 "$SPIKE/make_material_push.py" "$TIR_BRIDGE"
perl -e 'alarm shift; exec @ARGV' 900 "$UE" "$SPIKE/TirProbe.uproject" -ExecutePythonScript="$SPIKE/run_material.py" \
  "$NOCRC" -unattended -nopause -nosplash -stdout -FullStdOutLogOutput > "$WORK/ue-material.log" 2>&1 || true
no_crc
grep -E "TIRMAT|\[tir\]" "$WORK/ue-material.log" | sed 's/^.*LogPython: //' | awk '!seen[$0]++' | cut -c1-400 | tail -40
echo "--- material-check.json (log: $WORK/ue-material.log)"
cat "$TIR_BRIDGE/material-check.json"
need '"ok": true' "$TIR_BRIDGE/material-check.json"
# The editor must shut down cleanly after every run (an unnamed layer info, for one, asserts at exit), and must
# not crash after the work is done (a crash after the save leaves every ack and check passing). Explicit, not
# `! grep`: a negated command never trips `set -e`, so it would only gate while it stayed the last line.
CRASH='Assertion failed|Fatal error|Caught signal|Critical error|SIGSEGV'
if grep -lE "$CRASH" "$WORK/ue.log" "$WORK/ue-reload.log" "$WORK/ue-material.log"; then
  echo "FAILED: an editor run asserted or crashed (logs above)"; exit 1
fi
echo "bridge test: PASS"
