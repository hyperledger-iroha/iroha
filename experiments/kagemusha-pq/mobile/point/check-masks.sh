#!/bin/bash
# Test the right inverse without constructing any wallet records.
set -euo pipefail
umask 077
ulimit -c 0
cd "$(dirname "$0")"
work=$(mktemp -d "${TMPDIR:-/tmp}/point-mask.XXXXXXXX")
work=$(cd "$work" && pwd -P)
export TMPDIR="$work" LEAN_PATH="$work" LEAN_NUM_THREADS=1
rustfmt --check --edition 2024 reference.rs inverse.rs
cat reference.rs inverse.rs >"$work/arithmetic.rs"
rustc -O -D warnings --edition 2024 --test "$work/arithmetic.rs" -o "$work/tests"
"$work/tests" --test-threads=1
cp formal/Anchor.lean formal/Support.lean formal/Projection.lean "$work"
cd "$work"
lean --version | grep 'version 4.30.0,'
for module in Anchor Support Projection; do
    lean -j1 -DwarningAsError=true -o "$module.olean" "$module.lean"
    leanchecker -v "$module"
done
