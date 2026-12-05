# Shared by the ue-*.sh scripts (sourced by zsh). Needs ROOT and SPIKE set first.

# The project the editor runs: the probe itself, or a copy of it named by TIR_UE_PROJECT (ue-plugin-test.sh runs the
# spline and material checks on a copy that has the Tir Bridge plugin). UE_CONTENT is that project's Content folder,
# which the scripts clear. TIR_UE_EXTRA adds editor arguments to every run (e.g. -TirBridgeNoWatch).
UE_PROJECT="${TIR_UE_PROJECT:-$SPIKE/TirProbe.uproject}"
UE_CONTENT="${UE_PROJECT:h}/Content"
UE_EXTRA=(${=TIR_UE_EXTRA})

# UE missing is a SKIP, said in capitals, never "ok": nothing was checked. TIR_UE_REQUIRED=1 makes it a failure.
ue_require() {
  if [ ! -x "$1" ]; then
    echo "SKIPPED: UE 5.8 not found at $1 (nothing was checked; this is not a pass)"
    [ -n "$TIR_UE_REQUIRED" ] && exit 1
    exit 0
  fi
}

# rm -rf only inside the repo's ue-test/ folder, a temp folder or the probe project's Content/.
# TIR_UE_WORK and friends come from the environment: a typo there must not delete anything else.
safe_rm() {
  for p in "$@"; do
    case "$p" in *..*) echo "refusing to delete $p (contains ..)"; exit 1;; esac
    case "$p" in
      "$ROOT/ue-test/"?*|"${TMPDIR%/}/"?*|/tmp/?*|"$SPIKE/Content") rm -rf "$p";;
      *) echo "refusing to delete $p (not under $ROOT/ue-test/ or a temp folder)"; exit 1;;
    esac
  done
}
