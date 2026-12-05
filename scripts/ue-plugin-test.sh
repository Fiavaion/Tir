#!/bin/zsh
# Headless check of the Tir Bridge editor plugin (unreal/TirBridge) on the Mac: the twin of ue-plugin-test.ps1, with
# the same stages and checks. Needs UE 5.8 at /Users/Shared/Epic Games/UE_5.8 and Xcode. Probe project only, and
# only a copy of it: nothing in docs/ changes.
# 1. Build the plugin with RunUAT BuildPlugin -TargetPlatforms=Mac into ue-test/plugin/TirBridgePkg (log:
#    build.log). Warnings from the plugin's own sources are listed and fail the run.
# 2. Copy the probe project (its .uproject and Config) to ue-test/plugin/TirProbe and put the built plugin in its
#    Plugins folder.
# 3. `tir push` Rolling Hills (with a Foliage Scatter planting its Surface Colour's woods) with --fit into a scratch
#    bridge folder (TIR_HOME and TIR_BRIDGE_DIR both point into ue-test/plugin, never ~/Documents/Tir), and
#    `tir pull`.
# 4. Run the editor on the copy with run_plugin.py (-TirBridgeNoWatch: the script drives the plugin's steps itself).
# 5. `tir pull-show` must decode the plugin's pull at the project's real size with some relief.
# 6. The Python bridge's spline and material end-to-end checks (ue-spline-test.sh, ue-material-e2e.sh), run through
#    the plugin's C++ ports on the copy (TIR_VIA_PLUGIN=1).
# 7. Set-up (run_plugin_setup.py, -TirBridgeNoWatch): see ue-plugin-test.ps1.
# 8. Live: the watcher ON in a ticking editor (run_plugin_live.py), with the five pushes it asks for.
# TIR_PLUGIN_STAGES=splines,material,setup,live picks the stages after 5 (default all).
# Missing UE prints SKIPPED (exit 0; TIR_UE_REQUIRED=1 makes it exit 1). Exit 0 with "plugin test: PASS" only when
# the build, every check and the ack agree and no editor run asserted or crashed. TIR_PLUGIN_SKIP_BUILD=1 reuses
# the last build in ue-test/plugin/TirBridgePkg. TIR_PLUGIN_PKG=<folder> tests that built plugin folder instead (no
# build), such as the signed TirBridge from the DMG; it is copied as Finder copies, keeping its extended attributes
# (a quarantine flag on a downloaded copy included).
set -e
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UE="/Users/Shared/Epic Games/UE_5.8/Engine/Binaries/Mac/UnrealEditor-Cmd"
UAT="/Users/Shared/Epic Games/UE_5.8/Engine/Build/BatchFiles/RunUAT.sh"
SPIKE="$ROOT/docs/spikes/ue-headless"
. "$ROOT/scripts/ue-lib.sh"
ue_require "$UE"

WORK="${TIR_UE_WORK:-$ROOT/ue-test/plugin}"
PKG="${TIR_PLUGIN_PKG:-$WORK/TirBridgePkg}"
PROBE="$WORK/TirProbe"
BRIDGE_ROOT="$WORK/bridge"
failed=0
fail() { echo "FAILED: $1"; failed=1; }
# A check file's top-level key must be true (a nested "ok": true must not pass a failed step).
json_ok() {
  python3 -c 'import json, sys; sys.exit(0 if json.load(open(sys.argv[1])).get(sys.argv[2]) is True else 1)' \
    "$1" "${2:-ok}" 2>/dev/null
}
CRASH='Assertion failed|Fatal error|Caught signal|Critical error|SIGSEGV'
crashed() { grep -E "$CRASH" "$@" 2>/dev/null | head -3 | grep -q . ; }
NOCRC='-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False'
no_crc() { pkill -f "CrashReportClient.*(TirProbe|SplineProbe)" || true; }
# One headless editor run of a probe script on the copy, stopped after 15 minutes: ue_run <script> <log> [args].
ue_run() {
  local script="$1" log="$2"; shift 2
  perl -e 'alarm shift; exec @ARGV' 900 "$UE" "$PROBE/TirProbe.uproject" -ExecutePythonScript="$SPIKE/$script" \
    "$NOCRC" -unattended -nopause -nosplash -stdout -FullStdOutLogOutput "$@" > "$log" 2>&1 || true
  no_crc
}

mkdir -p "$WORK"
if [ -z "$TIR_PLUGIN_SKIP_BUILD" ] && [ -z "$TIR_PLUGIN_PKG" ]; then
  safe_rm "$PKG"
  echo "building the plugin (log: $WORK/build.log)"
  if ! "$UAT" BuildPlugin -Plugin="$ROOT/unreal/TirBridge/TirBridge.uplugin" -Package="$PKG" -TargetPlatforms=Mac \
      > "$WORK/build.log" 2>&1; then
    grep -i 'error' "$WORK/build.log" | head -20
    echo 'FAILED: the plugin did not build'
    echo 'plugin test: FAIL'
    exit 1
  fi
fi
# Warnings from the plugin's own sources (UBT runs at the engine's default warning level).
if [ -z "$TIR_PLUGIN_PKG" ] && grep -E 'TirBridge/.*: warning' "$WORK/build.log" | head -20 | grep . ; then fail 'the plugin built with warnings'; fi
if [ ! -f "$PKG/Binaries/Mac/libUnrealEditor-TirBridge.dylib" ]; then
  fail "no plugin binary in $PKG"; echo 'plugin test: FAIL'; exit 1
fi

# A fresh copy of the probe project with the plugin in it.
safe_rm "$PROBE" "$BRIDGE_ROOT" "$WORK/home"
mkdir -p "$PROBE/Plugins"
cp "$SPIKE/TirProbe.uproject" "$PROBE/"
cp -R "$SPIKE/Config" "$PROBE/Config"
ditto "$PKG" "$PROBE/Plugins/TirBridge"
safe_rm "$PROBE/Plugins/TirBridge/HostProject" "$PROBE/Plugins/TirBridge/Intermediate"

export TIR_HOME="$WORK/home" TIR_BRIDGE_DIR="$BRIDGE_ROOT" TIR_SAVE_MAP="/Game/TirScratch/PluginTest"
mkdir -p "$TIR_HOME" "$BRIDGE_ROOT"

cargo build --release -p tir-cli >/dev/null
TIR="$ROOT/target/release/tir"
PROJ="$WORK/proj.tir"
safe_rm "$PROJ"
"$TIR" new "$PROJ" --recipe rolling-hills >/dev/null
python3 "$SPIKE/make_foliage_project.py" "$PROJ" --woods >/dev/null
"$TIR" push "$PROJ" --res 505 --layer Tir --fit
"$TIR" pull --layer Tir --res 505
BRIDGE="$BRIDGE_ROOT/Tir"
export TIR_BRIDGE="$BRIDGE"
REAL_M="$(awk '/^size_m/ {getline; gsub(/[ ,]/, ""); print; exit}' "$PROJ/project.toml")"
REAL_M="${REAL_M%.*}"
[ -n "$REAL_M" ] && [ "$REAL_M" -gt 0 ] || { echo "no size_m in $PROJ/project.toml"; exit 1; }

ue_run run_plugin.py "$WORK/ue.log" -TirBridgeNoWatch
grep -E 'TIRPL (ack|pull|check|heights)|LogTirBridge: .*(FAILED|WARNING|STEP)' "$WORK/ue.log" \
  | sed -E 's/^.*(TIRPL|LogTirBridge)/\1/' | cut -c1-400 | awk '!seen[$0]++' || true
grep -q 'LogTirBridge' "$WORK/ue.log" || fail 'the plugin wrote nothing to the log (did it load?)'
for f in ack.json pull-ack.json plugin-check.json; do
  json_ok "$BRIDGE/$f" || fail "$BRIDGE/$f is not ok"
done
if [ -f "$BRIDGE/plugin-check.json" ]; then
  python3 -c '
import json, sys
c = json.load(open(sys.argv[1]))
lc = c.get("layer_check") or {}
print("--- plugin-check.json: ok=%s layers=%s material=%s heights_changed=%s relief=%s m patch=%s tags=%s saved=%s" % (
    c.get("ok"), lc.get("ok"), lc.get("material"), c.get("heights_changed"), c.get("heights_relief_m"),
    c.get("patch_actor"), " ".join(c.get("size_tags") or []), c.get("saved_map")))
if c.get("error"):
    print(c["error"])
' "$BRIDGE/plugin-check.json"
fi
SHOW="$("$TIR" pull-show --layer Tir 2>&1)" || true
echo "$SHOW"
case "$SHOW" in *"over $REAL_M m"*) ;; *) fail "the plugin's pull is not $REAL_M m across";; esac
RANGE="$(print -r -- "$SHOW" | sed -nE 's/.*heights (-?[0-9.]+)\.\.(-?[0-9.]+) m.*/\1 \2/p' | head -1)"
if [ -n "$RANGE" ]; then
  awk -v r="$RANGE" 'BEGIN { split(r, x, " "); exit (x[2] - x[1] < 1.0) }' || fail 'the plugin pulled a flat landscape'
else
  fail 'pull-show printed no heights'
fi
[ -f "$PROBE/Content/TirScratch/PluginTest.umap" ] || fail 'the level was not saved under /Game/TirScratch'
if crashed "$WORK/ue.log"; then grep -E "$CRASH" "$WORK/ue.log" | head -3; fail 'the editor asserted or crashed (log above)'; fi

# The Python bridge's own end-to-end checks, run through the plugin's C++ material and spline ports
# (TIR_VIA_PLUGIN: docs/spikes/ue-headless/plugin_shim.py), on the plugin's probe copy.
twin() {
  local name="$1"; shift
  safe_rm "$PROBE/Content"
  local code=0
  env TIR_VIA_PLUGIN=1 TIR_UE_PROJECT="$PROBE/TirProbe.uproject" TIR_UE_EXTRA=-TirBridgeNoWatch "$@" \
    zsh "$ROOT/scripts/$name" > "$WORK/$name.txt" 2>&1 || code=$?
  grep -E 'run [0-9]|spline check|^ +(ok|FAIL) |FAILED|TIRPLUGIN|exit' "$WORK/$name.txt" | awk '!seen[$0]++' | head -40 \
    | sed 's/^/  /' || true
  if [ $code != 0 ]; then fail "$name through the plugin (log: $WORK/$name.txt)"; else echo "$name through the plugin: PASS"; fi
}
STAGES=",${TIR_PLUGIN_STAGES:-splines,material,setup,live},"
case "$STAGES" in *,splines,*) twin ue-spline-test.sh TIR_UE_WORK="$WORK/splines";; esac
case "$STAGES" in *,material,*) twin ue-material-e2e.sh TIR_E2E_OUT="$WORK/material-e2e";; esac

# Set-up: the folder search, the window, the project settings check and Fix, Apply to level, a separate set-up, on a
# push of its own into the Setup layer folder.
case "$STAGES" in *,setup,*)
  safe_rm "$PROBE/Content"
  export TIR_BRIDGE_DIR="$BRIDGE_ROOT"
  "$TIR" push "$PROJ" --res 505 --layer Setup --fit | grep -E 'push [0-9]' | sed 's/^/setup: /' || true
  SETUP_DIR="$BRIDGE_ROOT/Setup"
  export TIR_BRIDGE="$SETUP_DIR"
  ue_run run_plugin_setup.py "$WORK/ue-setup.log" -TirBridgeNoWatch
  # The stages after this one run with the probe's own settings.
  cp "$SPIKE/Config/DefaultEngine.ini" "$PROBE/Config/DefaultEngine.ini"
  export TIR_BRIDGE="$BRIDGE"
  grep -E 'TIRSETUP (check|failed)' "$WORK/ue-setup.log" | sed -E 's/^.*TIRSETUP/TIRSETUP/' | cut -c1-400 || true
  if [ -f "$SETUP_DIR/setup-check.json" ]; then
    python3 -c '
import json, sys
c = json.load(open(sys.argv[1]))
for u in c.get("untested") or []:
    print("  UNTESTED: " + u)
if c.get("error"):
    print(c["error"])
' "$SETUP_DIR/setup-check.json"
  fi
  json_ok "$SETUP_DIR/setup-check.json" || fail "the set-up check (log: $WORK/ue-setup.log)"
  if crashed "$WORK/ue-setup.log"; then grep -E "$CRASH" "$WORK/ue-setup.log" | head -3; fail 'the set-up editor run asserted or crashed (log above)'; fi
;; esac

# Live: the watcher ON in a ticking editor; pushes are dropped into the bridge folder while it runs
# (docs/spikes/ue-headless/run_plugin_live.py drives the stages and quits the editor).
case "$STAGES" in *,live,*)
  LIVE="$WORK/live"
  safe_rm "$PROBE/Content" "$LIVE"
  mkdir -p "$LIVE"
  FOL="$WORK/foliage.tir"; PINES="$WORK/pines.tir"
  safe_rm "$FOL" "$PINES"
  "$TIR" new "$FOL" --recipe rolling-hills >/dev/null
  python3 "$SPIKE/make_foliage_project.py" "$FOL"
  "$TIR" new "$PINES" --recipe rolling-hills >/dev/null
  python3 "$SPIKE/make_foliage_project.py" "$PINES" --pines-only
  export TIR_BRIDGE_DIR="$LIVE" TIR_BRIDGE_SRC="$ROOT/crates/tir-ue/src" TIR_SAVE_MAP="/Game/TirScratch/LiveTest"
  # -ExecCmds keeps the editor ticking; the script quits it. Stopped after 40 minutes.
  perl -e 'alarm shift; exec @ARGV' 2400 "$UE" "$PROBE/TirProbe.uproject" -ExecCmds="py $SPIKE/run_plugin_live.py" \
    "$NOCRC" -unattended -nopause -nosplash -stdout -FullStdOutLogOutput > "$WORK/ue-live.log" 2>&1 &
  ue_pid=$!
  # The pushes the live script asks for, in order: the ground; foliage (plugin); foliage again (Python bridge,
  # after the toggle); Pines only (plugin again, a layer removed); foliage at Size in Unreal 0.5.
  plan_p=("$PROJ" "$FOL" "$FOL" "$PINES" "$FOL")
  plan_a=("" "" "" "" "--scale 0.5")
  pushed=0
  deadline=$((SECONDS + 2400))
  while kill -0 $ue_pid 2>/dev/null && [ $SECONDS -lt $deadline ] && [ $pushed -lt ${#plan_p} ]; do
    ready="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("stage", ""))' "$LIVE/live-ready.json" 2>/dev/null || true)"
    if [ "$ready" = "$((pushed + 1))" ]; then
      i=$((pushed + 1))
      "$TIR" push "${plan_p[$i]}" --res 505 --layer Tir --fit ${=plan_a[$i]} | grep -E 'push [0-9]|foliage' | sed 's/^/live: /' || true
      pushed=$i
    else
      sleep 2
    fi
  done
  wait $ue_pid 2>/dev/null || true
  no_crc
  grep -E 'TIRLIVE (phase|check|failed|ready)' "$WORK/ue-live.log" | sed -E 's/^.*TIRLIVE/TIRLIVE/' | cut -c1-500 || true
  if [ -f "$LIVE/live-check.json" ]; then
    python3 -c '
import json, sys
c = json.load(open(sys.argv[1]))
for k, v in (c.get("checks") or {}).items():
    print("  %-4s %s" % ("ok" if v else "FAIL", k))
for k, v in (c.get("counts") or {}).items():
    print("  %s: instances.bin %s, placed %s" % (k, v.get("instances_bin"), v.get("ism")))
if c.get("placement"):
    print("  placement: " + json.dumps(c["placement"], separators=(",", ":")))
if c.get("skinned_asset"):
    print("  skinned asset: %s" % c["skinned_asset"])
for u in c.get("untested") or []:
    print("  UNTESTED: " + u)
if c.get("error"):
    print(c["error"])
' "$LIVE/live-check.json"
  fi
  json_ok "$LIVE/live-check.json" || fail "the live watcher and foliage check (log: $WORK/ue-live.log)"
  if crashed "$WORK/ue-live.log"; then grep -E "$CRASH" "$WORK/ue-live.log" | head -3; fail 'the live editor run asserted or crashed (log above)'; fi
;; esac

if [ $failed != 0 ]; then echo 'plugin test: FAIL'; exit 1; fi
echo 'plugin test: PASS'
