#!/bin/bash
# Compile and kernel-check the models without leaving artifacts in the experiment.
set -euo pipefail
umask 077
cd "$(dirname "$0")"
lean --version | grep -F 'version 4.30.0,'
work=$(mktemp -d "${TMPDIR:-/tmp}/kagemusha-lean.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
modules=(Terminal Basis Selector Identity Wallet Injectivity Uniform Quadratic Adaptive Paths Example Series Radix Interpolation Closed Ancestry)
cp ../Terminal.lean ./*.lean "$work/"
cd "$work"
export LEAN_PATH="$work" LEAN_NUM_THREADS=2
for module in "${modules[@]}"; do
    lean -j2 -DwarningAsError=true -o "$module.olean" "$module.lean"
done
leanchecker -v "${modules[@]}"
lean -j2 -DwarningAsError=true Axioms.lean | tee axioms.log
count=$(grep -c '^#print axioms ' Axioms.lean)
test "$count" -eq "$(wc -l < axioms.log)"
if grep -Ev "^'[.a-zA-Z0-9_]*' (does not depend on any axioms|depends on axioms: \\[(propext|Classical\\.choice|Quot\\.sound)(, (propext|Classical\\.choice|Quot\\.sound))*\\])$" axioms.log; then
    exit 1
fi
printf 'Replayed %d modules and checked %d axiom reports.\n' "${#modules[@]}" "$count"
