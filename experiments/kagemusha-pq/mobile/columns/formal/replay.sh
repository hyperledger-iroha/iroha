#!/bin/bash
# Rebuild the standalone modules and replay their proofs with Lean's kernel checker.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd "$(dirname "$0")" && pwd -P)
bin="$(lean --print-prefix)/bin"
"$bin/lean" --version | grep -F 'version 4.30.0,'
scratch=$(mktemp -d "${TMPDIR:-/tmp}/column.XXXXXXXX")
scratch=$(cd "$scratch" && pwd -P)
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
export TMPDIR="$PWD" LEAN_PATH="$PWD" LEAN_NUM_THREADS=1
for module in ColumnFold Radix TwoCoins ResponseBox Accepted Residual Seven Capacity Counts Kernel Centered Hybrid Bounds Translation; do
    cp "$here/$module.lean" .
    "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
    if grep -q 'sorryAx' "$module.log"; then exit 1; fi
    "$bin/leanchecker" -v "$module"
done
echo 'Replayed the arithmetic, response and size models'
