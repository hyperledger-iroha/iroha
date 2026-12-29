#!/bin/bash
# Use Lean 4.30.0 and the Std library bundled with it.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd "$(dirname "$0")" && pwd -P)
bin="$(lean --print-prefix)/bin"
"$bin/lean" --version | grep -F 'version 4.30.0,'
scratch=$(mktemp -d "${TMPDIR:-/tmp}/gap.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
export TMPDIR="$PWD" LEAN_PATH="$PWD" LEAN_NUM_THREADS=1
for module in Gap Weights Roots PrefixCount Scale Cubic View Audit; do
    cp "$here/$module.lean" .
    "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
    if grep -q 'sorryAx' "$module.log"; then exit 1; fi
    "$bin/leanchecker" -v "$module"
done
echo 'Replayed coefficient, root count and fixed-point masking identities'
