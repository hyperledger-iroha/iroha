#!/bin/bash
# Lean 4.30.0 with Std, plus the original coefficient and root lemmas.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd "$(dirname "$0")" && pwd -P)
gap=$(cd "${1:-$here/../../gap/formal}" && pwd -P)
bin="$(lean --print-prefix)/bin"
"$bin/lean" --version | grep -F 'version 4.30.0,'
scratch=$(mktemp -d "${TMPDIR:-/tmp}/tensor.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
export TMPDIR="$PWD" LEAN_PATH="$PWD" LEAN_NUM_THREADS=1
for module in Gap Roots Weights Pivot Separable TensorAudit; do
    case "$module" in
        Gap|Roots|Weights) cp "$gap/$module.lean" . ;;
        *) cp "$here/$module.lean" . ;;
    esac
    "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
    if grep -q 'sorryAx' "$module.log"; then exit 1; fi
    "$bin/leanchecker" -v "$module"
done
echo 'Replayed four-block coefficient, tensor and counting proofs'
