#!/bin/bash
# Rebuild the prerequisites and all monetary lemmas in fresh directories.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd -P)
lean --version | grep -F 'version 4.30.0,'
work=$(mktemp -d "${TMPDIR:-/tmp}/monetary.XXXXXXXX")
work=$(cd "$work" && pwd -P)
export TMPDIR="$work" LEAN_NUM_THREADS=1
echo "Writing proof objects to $work"
bash "$here/../power/replay.sh" "$here/../line"
p=("$work"/power-replay.*)
l=("${p[0]}"/line-replay.*)
[[ ${#p[@]} == 1 && ${#l[@]} == 1 ]]
test -f "${p[0]}/JointQuery.olean"
test -f "${l[0]}/RoundCount.olean"
check_group() (
    local path=$1
    shift
    mkdir -p "$work/$path"
    cd "$work/$path"
    export LEAN_PATH="$PWD:$work/fullproof:${p[0]}:${l[0]}"
    for m in "$@"; do
        cp "$here/$path/$m.lean" .
        lean -j1 -DwarningAsError=true -o "$m.olean" "$m.lean" | tee "$m.log"
        if grep -q sorryAx "$m.log"; then exit 1; fi
        leanchecker -v "$m"
        echo "checked $path/$m"
    done
)
check_group correspondence Money Selector Spend MoneyGuards MoneyBits
check_group accumulation HistoryRoute HistoryLoop HistoryPath
check_group lattice Money Counts Hide Columns Pair Batch
check_group fullproof GateRows WireGame TraceGame GateDegree Guarded TwoChecks
check_group correspondence/weighted Weighted WeightedCube WeightedView WeightedWires WeightedDegree WeightedGame WeightedCount WeightedGuards WeightedRead
python3 -B "$here/correspondence/weighted/toy.py"
