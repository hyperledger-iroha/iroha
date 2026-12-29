#!/bin/bash
# Lean 4.30.0 with Std. Read the polynomial and root-count modules from gap.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd "$(dirname "$0")" && pwd -P)
gap=$(cd "${1:-$here/../../gap/formal}" && pwd -P)
bin="$(lean --print-prefix)/bin"
"$bin/lean" --version | grep -F 'version 4.30.0,'
scratch=$(mktemp -d "${TMPDIR:-/tmp}/quotient.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
export TMPDIR="$PWD" LEAN_PATH="$PWD" LEAN_NUM_THREADS=1
for module in Gap Roots Degree Division Shifted Divider Batch Tests AuthAudit; do
    case "$module" in
        Gap|Roots) cp "$gap/$module.lean" . ;;
        *) cp "$here/$module.lean" . ;;
    esac
    "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
    if grep -q 'sorryAx' "$module.log"; then exit 1; fi
    "$bin/leanchecker" -v "$module"
done
echo 'Replayed shifted division and the two independent triple counts'
