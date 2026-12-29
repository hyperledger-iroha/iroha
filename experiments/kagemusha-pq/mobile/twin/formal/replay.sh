#!/bin/bash
# Lean 4.30.0 with Std and the original tensor definitions.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd "$(dirname "$0")" && pwd -P)
gap=$(cd "${1:-$here/../../gap/formal}" && pwd -P)
tensor=$(cd "${2:-$here/../../quotient/tensor}" && pwd -P)
bin="$(lean --print-prefix)/bin"
"$bin/lean" --version | grep -F 'version 4.30.0,'
scratch=$(mktemp -d "${TMPDIR:-/tmp}/twin.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
export TMPDIR="$PWD" LEAN_PATH="$PWD" LEAN_NUM_THREADS=1
for module in Gap Roots Weights Pivot Separable QuadraticPair HornerCoefficients LinearRead TwinAudit; do
    case "$module" in
        Gap|Roots|Weights) cp "$gap/$module.lean" . ;;
        Pivot|Separable) cp "$tensor/$module.lean" . ;;
        *) cp "$here/$module.lean" . ;;
    esac
    "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
    if grep -q 'sorryAx' "$module.log"; then exit 1; fi
    "$bin/leanchecker" -v "$module"
done
echo 'Replayed both field evaluations and the quadratic algebra read'
