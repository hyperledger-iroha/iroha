#!/bin/bash
# Reuse the checked imports and the exact point-reduction dependency manifest.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
mobile=$(cd -- "${1:-$here/../..}" && pwd -P)
log=$(mktemp "${TMPDIR:-/tmp}/packed-log.XXXXXXXX")
trap 'rm -f "$log"' EXIT
bash "$mobile/point/formal/replay.sh" "$mobile" | tee "$log"
stage=$(sed -n 's/^Replay directory //p' "$log")
test -d "$stage" && test -f "$stage/TerminalJoint.olean"
cd "$stage"
export LEAN_PATH="$PWD" LEAN_NUM_THREADS=1
bin="$(lean --print-prefix)/bin"
for module in Gap Roots Weights Cubic View Packed Boundary Transcript JointMask BlockMask \
    IndependentMask DetachedMask FixedCubics JointView Aligned; do
    case "$module" in
        Gap|Roots|Weights|Cubic|View) cp "$mobile/gap/formal/$module.lean" . ;;
        *) cp "$here/$module.lean" . ;;
    esac
    "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
    if grep -q 'sorryAx' "$module.log"; then exit 1; fi
    "$bin/leanchecker" -v "$module"
done
echo 'Replayed the conditional transcript counts for the earlier pair and the joint three-point view'
