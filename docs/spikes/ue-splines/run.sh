#!/bin/zsh
# Headless probe of UE 5.8's Python support for Landscape Splines. Logged, not gating.
# Builds a scratch project (a copy of docs/spikes/ue-headless/TirProbe.uproject and its Config) under
# ue-test/splines/SplineProbe, never the owner's TirViewer project, and runs one editor at a time:
#   api     api_surface.py   (-ExecutePythonScript): lists the spline classes, properties and functions.
#   setup   `tir push` of rolling-hills into ue-test/splines/out/bridge (never ~/Documents/Tir/Bridge), then
#           setup_scene.py (-ExecutePythonScript): saves the PCG sample map AS /Game/TirSplines/SplineMap,
#           imports the push onto it and saves /Game only.
#   probe   probe_splines.py (-ExecCmds, so it ticks): builds splines on that Landscape both ways, applies them,
#           assigns a mesh, re-pushes, saves /Game only, renders with a SceneCapture2D.
#   reload  probe_reload.py  (-ExecCmds): reopens the saved copy and checks the splines came back.
#   (t3d_name_rule.py, run by hand with `run.sh exec t3d_name_rule.py`, checks which actor names import.)
# Usage: docs/spikes/ue-splines/run.sh [all|api|setup|probe|reload]
#        docs/spikes/ue-splines/run.sh exec <script.py>   one more ticking run of any script on the same project
# Env: TIR_SPLINE_OUT (default ue-test/splines/out)
# Safety: refuses to start while another Unreal editor runs; the scripts save only /Game; an alarm stops a
# hung editor.
set -e
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
UE="/Users/Shared/Epic Games/UE_5.8/Engine/Binaries/Mac/UnrealEditor-Cmd"
[ -x "$UE" ] || { echo "UE 5.8 not found at $UE (logged, not gating)"; exit 0; }
if pgrep -f "Binaries/Mac/UnrealEditor" >/dev/null; then
  echo "another Unreal editor is running; not starting a second one:"
  pgrep -fl "Binaries/Mac/UnrealEditor"
  exit 1
fi
SPIKE="$ROOT/docs/spikes/ue-splines"
PROJ_DIR="$ROOT/ue-test/splines/SplineProbe"
PROJ="$PROJ_DIR/SplineProbe.uproject"
OUT="${TIR_SPLINE_OUT:-$ROOT/ue-test/splines/out}"
export TIR_SPLINE_OUT="$OUT"
mkdir -p "$OUT" "$PROJ_DIR"
cp "$ROOT/docs/spikes/ue-headless/TirProbe.uproject" "$PROJ"
rm -rf "$PROJ_DIR/Config"
cp -R "$ROOT/docs/spikes/ue-headless/Config" "$PROJ_DIR/Config"
STEP="${1:-all}"
# A crashed editor must not leave a crash-reporter window on the desktop: with unattended bug reports off the
# editor does not start CrashReportClient (-nocrashreports alone does not stop it on Mac). Crashes are still
# logged ("Critical error"). run() closes any reporter that names this test project anyway, never others.
FLAGS=('-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False' -unattended -nopause -nosplash -stdout -FullStdOutLogOutput)

run() {  # name, mode (script|exec), script (in this folder, or an absolute path), timeout in seconds
  local log="$OUT/ue-$1.log" t0=$SECONDS py="$3"
  [[ "$py" = /* ]] || py="$SPIKE/$py"
  if [ "$2" = exec ]; then
    perl -e 'alarm shift; exec @ARGV' "$4" "$UE" "$PROJ" -ExecCmds="py $py" "${FLAGS[@]}" > "$log" 2>&1 || true
  else
    perl -e 'alarm shift; exec @ARGV' "$4" "$UE" "$PROJ" -ExecutePythonScript="$py" "${FLAGS[@]}" > "$log" 2>&1 || true
  fi
  pkill -f "CrashReportClient.*SplineProbe" || true
  echo "--- $1: $((SECONDS - t0)) s (log: $log)"
  grep -E "TIRSP" "$log" | sed 's/^.*LogPython: //' | awk '!seen[$0]++' | cut -c1-400 | tail -80
  # Importing a Tir push can crash the editor at the end of a later frame (SIGSEGV in
  # FTypedElementInternalData::LogExternalReferencesOnDestruction); after the script's "done" (its saves are
  # complete) that is logged, before it the step failed.
  if grep -qE "Assertion failed|Fatal error|Critical error" "$log"; then
    if grep -qE "TIRSP[A-Z]* done" "$log" && [ "$(grep -nE 'TIRSP[A-Z]* done' "$log" | head -1 | cut -d: -f1)" -lt \
         "$(grep -nE 'Assertion failed|Fatal error|Critical error' "$log" | head -1 | cut -d: -f1)" ]; then
      echo "WARNING: the editor crashed after $1 finished: $(grep -A1 'Critical error' "$log" | tail -1)"
    else
      echo "editor asserted or crashed in $1"
      return 1
    fi
  fi
}

if [ "$STEP" = all ] || [ "$STEP" = api ]; then
  run api script api_surface.py 600
fi
if [ "$STEP" = all ] || [ "$STEP" = setup ]; then
  rm -rf "$PROJ_DIR/Content"
  export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
  cargo build --release -p tir-cli --manifest-path "$ROOT/Cargo.toml" >/dev/null
  rm -rf "$OUT/bridge"; mkdir -p "$OUT/bridge"
  export TIR_BRIDGE_DIR="$OUT/bridge"
  "$ROOT/target/release/tir" new "$OUT/bridge/proj.tir" --recipe rolling-hills >/dev/null
  "$ROOT/target/release/tir" push "$OUT/bridge/proj.tir" --res 505 --layer Tir --fit
  export TIR_BRIDGE="$OUT/bridge/Tir"
  run setup script setup_scene.py 900
fi
if [ "$STEP" = all ] || [ "$STEP" = probe ]; then
  run probe exec probe_splines.py 1200
fi
if [ "$STEP" = all ] || [ "$STEP" = reload ]; then
  run reload exec probe_reload.py 600
fi
if [ "$STEP" = exec ]; then
  run "$(basename "$2" .py)" exec "$2" 600
fi
echo "--- results in $OUT"
ls "$OUT"
