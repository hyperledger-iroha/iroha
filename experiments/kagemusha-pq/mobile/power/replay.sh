#!/bin/bash
# Replay with Lean 4.30.0. Pass a line source directory or --oleans DIR.
set -euo pipefail
umask 077
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
version=$(lean --version)
printf '%s\n' "$version"
case "$version" in
  'Lean (version 4.30.0,'*) ;;
  *) printf 'Use Lean 4.30.0 with leanchecker.\n' >&2; exit 2 ;;
esac
bin="$(lean --print-prefix)/bin"
work=$(mktemp -d "${TMPDIR:-/tmp}/power-replay.XXXXXXXX")
work=$(cd "$work" && pwd -P)
printf 'Replay directory %s\n' "$work"
if [[ ${1:-} == --oleans ]]; then
  [[ $# == 2 ]]
  deps=$(cd "$2" && pwd -P)
  test -f "$deps/FullDomain.olean"
  test -f "$deps/RoundCount.olean"
else
  [[ $# -le 1 ]]
  line=$(cd "${1:-"$here/../line"}" && pwd -P)
  TMPDIR="$work" bash "$line/replay.sh"
  dirs=("$work"/line-replay.*)
  [[ ${#dirs[@]} == 1 ]]
  deps=${dirs[0]}
fi
cd "$work"
export LEAN_PATH="$work:$deps" LEAN_NUM_THREADS=1
for module in LeafPads LeafQuery LeafKernel LeafStream FourPowers PowerFold PowerCount PowerCost GramFold GramPacket ProjectionAddress PhaseOrder PowerTape ClassicalTable SaltedPower PowerInput JointQuery PowerGame AffinePull ScratchPull PowerPull EdgePull MergedPull PageLayout PageRank PageCross ProbePull RouteIndex RoutePull PageFactors RankFold RankCount RankHiding RankMatrix RankWeights FoldCost RankWidth RankView RankGame LoopFold LoopWeights LoopMasks LoopRow TightProjection; do
  cp "$here/$module.lean" ./
  nice -n 6 "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
  if grep -q 'sorryAx' "$module.log"; then exit 1; fi
  nice -n 6 "$bin/leanchecker" -v "$module"
done
