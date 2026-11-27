#!/bin/zsh
# Make an Unreal project to open and look at: a Scene pushed with the starter landscape material, imported into
# a copy of the probe project and saved as a level that opens on start. Headless; never opens the GUI editor.
# A crash fails the run without opening a crash-report dialog.
# Usage: scripts/ue-viewer-project.sh [scene.tir]   (default scenes/river-gorge.tir)
# Env: TIR_VIEWER (default ~/Documents/Tir/Unreal/TirViewer, outside the repo), TIR_VIEWER_MAP
# (default /Game/Tir/RiverGorge_Materials). Rebuilds the folder's Content/ and Push/ each time.
set -e
export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UE="/Users/Shared/Epic Games/UE_5.8/Engine/Binaries/Mac/UnrealEditor-Cmd"
[ -x "$UE" ] || { echo "UE 5.8 not found at $UE"; exit 1; }
SCENE="${1:-$ROOT/scenes/river-gorge.tir}"
SPIKE="$ROOT/docs/spikes/ue-headless"
VIEW="${TIR_VIEWER:-$HOME/Documents/Tir/Unreal/TirViewer}"
export TIR_SAVE_MAP="${TIR_VIEWER_MAP:-/Game/Tir/RiverGorge_Materials}"
# This script rebuilds Content/ and Push/ in $VIEW: only a folder named TirViewer may be emptied.
case "$VIEW" in *..*) echo "refusing TIR_VIEWER=$VIEW (contains ..)"; exit 1;; esac
case "$VIEW" in */TirViewer|*/TirViewer/) ;; *) echo "refusing TIR_VIEWER=$VIEW (the folder must be named TirViewer)"; exit 1;; esac
mkdir -p "$VIEW/Config"
rm -rf "$VIEW/Content" "$VIEW/Push"
sed 's/"Tir headless import test"/"Tir viewer: a Scene imported with its landscape material"/' \
  "$SPIKE/TirProbe.uproject" > "$VIEW/TirViewer.uproject"
cp "$SPIKE/Config/"*.ini "$VIEW/Config/"
MAPNAME="${TIR_SAVE_MAP##*/}"
cat >> "$VIEW/Config/DefaultEngine.ini" <<EOF

[/Script/EngineSettings.GameMapsSettings]
EditorStartupMap=$TIR_SAVE_MAP.$MAPNAME
GameDefaultMap=$TIR_SAVE_MAP.$MAPNAME
EOF
export TIR_BRIDGE_DIR="$VIEW/Push" TIR_BRIDGE="$VIEW/Push/Tir"
cargo build --release -p tir-cli >/dev/null
"$ROOT/target/release/tir" push "$SCENE" --starter-material --fit
# Crash lines fail the run. Explicit, not `! grep`: a negated command never trips `set -e`. No crash reporter is
# ever closed here: TirViewer is the owner's own project, and the -ini flag below already stops new dialogs.
CRASH='Assertion failed|Fatal error|Caught signal|Critical error|SIGSEGV'
for step in save check; do
  perl -e 'alarm shift; exec @ARGV' 900 "$UE" "$VIEW/TirViewer.uproject" \
    -ExecutePythonScript="$SPIKE/run_viewer_$step.py" \
    '-ini:EditorSettings:[/Script/UnrealEd.CrashReportsPrivacySettings]:bSendUnattendedBugReports=False' -unattended -nopause -nosplash -stdout -FullStdOutLogOutput \
    > "$VIEW/Push/ue-$step.log" 2>&1 || true
  grep -E "TIRV[WC] (load|import|save|check|done)|\[tir\] (WARNING|STEP FAILED)" "$VIEW/Push/ue-$step.log" \
    | sed 's/^.*LogPython: //' | awk '!seen[$0]++' | cut -c1-400
  grep -E "Weight_.* contains no miplevels" "$VIEW/Push/ue-$step.log" | sed 's/^.*LogTexture: //' \
    | awk '!seen[$0]++' | cut -c1-160 || true
  if grep -lE "$CRASH" "$VIEW/Push/ue-$step.log"; then
    echo "FAILED: the $step editor run asserted or crashed (log above)"; exit 1
  fi
done
python3 -c '
import json, sys
s, c = (json.load(open(sys.argv[1] + f)) for f in ("/viewer-save.json", "/viewer-check.json"))
print("save: ok=%s tries=%s camera=%s" % (s["ok"], s["tries"], s.get("camera")))
for k, v in c["checks"].items():
    print("  %-4s %s" % ("ok" if v else "FAIL", k))
print("  material: %s (parent %s)" % (c.get("landscape_material"), c.get("parent")))
sys.exit(0 if s["ok"] and c["ok"] else 1)
' "$TIR_BRIDGE"
echo "open: $VIEW/TirViewer.uproject (starts in $TIR_SAVE_MAP)"
