#!/bin/bash
set -euo pipefail
umask 077
cd "$(dirname "$0")"
lean --version | grep -F 'version 4.30.0,'
out=$(mktemp -d "${TMPDIR:-/tmp}/residue.XXXXXXXX")
cleanup_residue() {
    for item in Residue.olean axioms.log; do
        if test -f "$out/$item"; then unlink "$out/$item"; fi
    done
    rmdir "$out"
}
trap cleanup_residue EXIT
export LEAN_PATH="$out"
lean -j2 -DwarningAsError=true -o "$out/Residue.olean" Residue.lean
leanchecker -v Residue
lean -j2 -DwarningAsError=true Axioms.lean | tee "$out/axioms.log"
test "$(grep -c "^'Residue" "$out/axioms.log")" = "$(grep -c '^#print axioms' Axioms.lean)"
if grep -Ev "^'Residue[.a-zA-Z_]*' (does not depend on any axioms|depends on axioms: \[(propext|Classical\.choice|Quot\.sound)(, (propext|Classical\.choice|Quot\.sound))*\])$" "$out/axioms.log"; then exit 1; fi
