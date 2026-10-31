#!/bin/zsh
# Headless check of drawn paths as Unreal Landscape Splines. Needs UE 5.8 at /Users/Shared/Epic Games/UE_5.8.
# 1. `tir push` into three scratch bridge folders (never ~/Documents/Tir/Bridge): A, the Guided Range Scene (two
#    drawn paths, one renamed with accents) at real size; B, the same at half size with Road meshes; C, the Rolling
#    Hills Recipe (no paths).
# 2. Run the editor with run_splines.py on the probe project: it imports A (with the TIR_SPLINE_MESH override), B,
#    C, then A again, and after each checks one spline per path, the control-point count, every point where the
#    sidecar puts it and on the ground, the label, no raise/lower, meshes only when asked, and that a re-push
#    replaces Tir's splines (C leaves none) while a student's spline and a copy of Tir's survive. It saves the
#    level to a scratch map (/Game only).
# 3. Run the editor again with run_splines_reload.py: it reopens that map and checks A's splines, the student's
#    spline and the copy are intact.
# 4. Delete the probe project's Content/.
# Exit 0 when both checks pass and no editor run hit an assertion or crashed.
# Usage: scripts/ue-spline-test.sh [runs]   (default 1; each run is a full pair of editor sessions)
set -e
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UE="/Users/Shared/Epic Games/UE_5.8/Engine/Binaries/Mac/UnrealEditor-Cmd"
[ -x "$UE" ] || { echo "UE 5.8 not found at $UE (logged, not gating)"; exit 0; }
SPIKE="$ROOT/docs/spikes/ue-headless"
WORK="${TIR_UE_WORK:-$ROOT/ue-test/splines}"
RUNS="${1:-1}"
trap 'rm -rf "$SPIKE/Content"' EXIT
cargo build --release -p tir-cli >/dev/null
TIR="$ROOT/target/release/tir"
# See ue-bridge-test.sh: no crash-reporter window, and close any reporter that names this test project only.
NOCRC='-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False'
no_crc() { pkill -f "CrashReportClient.*(TirProbe|SplineProbe)" || true; }
crashes=0
failed=0
for run in $(seq 1 "$RUNS"); do
  rm -rf "$WORK" "$SPIKE/Content"; mkdir -p "$WORK"
  [ $run = 1 ] && rm -rf "$WORK.logs"
  export TIR_BRIDGE_DIR="$WORK" TIR_SPLINES="$WORK" TIR_SAVE_MAP="/Game/TirScratch/SplineReload"
  cp -R "$ROOT/scenes/guided-range.tir" "$WORK/range.tir"
  rm -rf "$WORK/range.tir/cache"
  # An Irish name with accents: the spline's label in Unreal must keep it.
  sed -i '' 's/name = "West range"/name = "Raon na Tíre"/' "$WORK/range.tir/graph.toml"
  "$TIR" new "$WORK/hills.tir" --recipe rolling-hills >/dev/null
  "$TIR" push "$WORK/range.tir" --res 505 --layer A --fit --no-layers --scale real >/dev/null
  "$TIR" push "$WORK/range.tir" --res 505 --layer B --fit --no-layers --scale 0.5 --road-meshes >/dev/null
  "$TIR" push "$WORK/hills.tir" --res 505 --layer C --fit --no-layers >/dev/null
  perl -e 'alarm shift; exec @ARGV' 900 "$UE" "$SPIKE/TirProbe.uproject" -ExecutePythonScript="$SPIKE/run_splines.py" \
    "$NOCRC" -unattended -nopause -nosplash -stdout -FullStdOutLogOutput > "$WORK/ue.log" 2>&1 || true
  no_crc
  perl -e 'alarm shift; exec @ARGV' 900 "$UE" "$SPIKE/TirProbe.uproject" -ExecutePythonScript="$SPIKE/run_splines_reload.py" \
    "$NOCRC" -unattended -nopause -nosplash -stdout -FullStdOutLogOutput > "$WORK/ue-reload.log" 2>&1 || true
  no_crc
  grep -E "TIRSPL push|TIRSPR reload|made [0-9]+ Landscape|STEP FAILED|removed [0-9]+ Tir" "$WORK/ue.log" "$WORK/ue-reload.log" \
    | sed 's/^.*LogPython: //' | awk '!seen[$0]++' | cut -c1-600
  ok=1
  # The top-level verdict (a nested "ok": true must not pass a failed step).
  for f in splines-check splines-reload; do
    python3 -c 'import json, sys; sys.exit(0 if json.load(open(sys.argv[1])).get("ok") is True else 1)' \
      "$WORK/$f.json" 2>/dev/null || ok=0
  done
  if grep -lE "Assertion failed|Fatal error|Caught signal|Critical error|SIGSEGV" "$WORK/ue.log" "$WORK/ue-reload.log"; then
    crashes=$((crashes + 1)); ok=0
  fi
  # Keep every run's editor logs (the work folder is cleared for the next run).
  mkdir -p "$WORK.logs"; cp "$WORK/ue.log" "$WORK.logs/run$run.log"; cp "$WORK/ue-reload.log" "$WORK.logs/run$run-reload.log"
  echo "run $run: $([ $ok = 1 ] && echo PASS || echo FAIL)"
  [ $ok = 1 ] || failed=$((failed + 1))
done
echo "spline check: $RUNS run(s), $failed failed, $crashes with a crash or assertion"
[ $failed = 0 ]
