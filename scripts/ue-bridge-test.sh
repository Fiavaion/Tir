#!/bin/zsh
# End-to-end check of the Unreal file bridge, headless. Needs UE 5.8 at /Users/Shared/Epic Games/UE_5.8.
# 1. `tir push` a Recipe into a temporary bridge folder.
# 2. Run the editor once with run_bridge.py, which imports the push (height and material layers)
#    onto a texture-patch layer and reads the paint layers back.
# 3. Print ack.json and layer-check.json. Exit 0 when both acks and the layer check say ok.
set -e
export PATH="$HOME/.cargo/bin:$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
UE="/Users/Shared/Epic Games/UE_5.8/Engine/Binaries/Mac/UnrealEditor-Cmd"
[ -x "$UE" ] || { echo "UE 5.8 not found at $UE (logged, not gating)"; exit 0; }
WORK="${TIR_UE_WORK:-$ROOT/ue-test/bridge}"
rm -rf "$WORK"; mkdir -p "$WORK"
export TIR_BRIDGE_DIR="$WORK"
cargo build --release -p tir-cli >/dev/null
PROJ="$WORK/proj.tir"
"$ROOT/target/release/tir" new "$PROJ" --recipe rolling-hills >/dev/null
"$ROOT/target/release/tir" push "$PROJ" --res 505 --layer Tir --fit
"$ROOT/target/release/tir" pull --layer Tir --res 505
export TIR_BRIDGE="$WORK/Tir"
"$UE" "$ROOT/docs/spikes/ue-headless/TirProbe.uproject" \
  -ExecutePythonScript="$ROOT/docs/spikes/ue-headless/run_bridge.py" \
  -unattended -nopause -nosplash -stdout -FullStdOutLogOutput > "$WORK/ue.log" 2>&1 || true
grep -E "TIRBR|\[tir\]" "$WORK/ue.log" | sed 's/^.*LogPython: //' | tail -40
echo "--- ack.json"
cat "$TIR_BRIDGE/ack.json"
echo "--- layer-check.json (material layers read back from the landscape)"
cat "$TIR_BRIDGE/layer-check.json"
echo "--- pull-ack.json"
cat "$TIR_BRIDGE/pull-ack.json"
echo "--- pulled landscape, decoded by Tir"
"$ROOT/target/release/tir" pull-show --layer Tir
grep -q '"ok": true' "$TIR_BRIDGE/ack.json" && grep -q '"ok": true' "$TIR_BRIDGE/pull-ack.json" \
  && grep -q '"ok": true' "$TIR_BRIDGE/layer-check.json"
