#!/bin/bash
# Rebuild the interleaving and fixed-view lemmas without checkout artifacts.
set -euo pipefail
umask 077
cd "$(dirname "$0")"
lean --version | grep -F 'version 4.30.0,'
work=$(mktemp -d "${TMPDIR:-/tmp}/packed-check.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
for m in Series Radix Uniform Quadratic; do cp "../../proof/$m.lean" "$work"; done
cp ./*.lean "$work/"
cd "$work"
export LEAN_PATH="$work" LEAN_NUM_THREADS=2
modules=(Series Radix Synthetic Packing Geometric Consequences Uniform Quadratic Base Nodes Payload Aggregate Cancellation Construction Factors)
for module in "${modules[@]}"; do
    lean -j2 -DwarningAsError=true -o "$module.olean" "$module.lean"
done
leanchecker -v "${modules[@]}"
lean -j2 -DwarningAsError=true Axioms.lean | tee axioms.log
test "$(grep -c '^#print axioms ' Axioms.lean)" -eq 96
test "$(wc -l < axioms.log)" -eq 96
if grep -Ev "^'[.a-zA-Z0-9_]*' (does not depend on any axioms|depends on axioms: \\[(propext|Classical\\.choice|Quot\\.sound)(, (propext|Classical\\.choice|Quot\\.sound))*\\])$" axioms.log; then
    exit 1
fi
echo 'PASS 15 modules and 96 axiom reports'
