#!/bin/bash
# Replay the exact checked field identities in a fresh module directory.
set -euo pipefail
umask 077
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
setup=${1:-"$here/../setup"}
pair=${2:-"$here/../rank-two"}
version=$(lean --version)
printf '%s\n' "$version"
case "$version" in
  'Lean (version 4.30.0,'*) ;;
  *) printf 'Use Lean 4.30.0 with leanchecker.\n' >&2; exit 2 ;;
esac
bin="$(lean --print-prefix)/bin"
work=$(mktemp -d "${TMPDIR:-/tmp}/line-replay.XXXXXXXX")
printf 'Replay directory %s\n' "$work"
cp "$setup/Cube.lean" "$setup/Tensor.lean" "$pair/RankTwo.lean" "$pair/Packed.lean" "$pair/Translation.lean" "$work/"
modules=(PowerRows RowProjection PowerLine NormalizedLine LineDomain FixedLine HighSplit LineInverse Conj Silent Residual Parity Coupling BasePair AdaptiveLine LineCounts Reference Aggregate Frontier Transpose Chunks Prefix Orthogonal FullDomain DegreeCount PadRounds Vandermonde PadMix Quartet FourFold RoundCount Conditioned TreeCost)
for module in "${modules[@]}"; do
  cp "$here/$module.lean" "$work/"
done
cd "$work"
export LEAN_PATH="$work" LEAN_NUM_THREADS=1
for module in Cube Tensor RankTwo Packed Translation "${modules[@]}"; do
  nice -n 6 "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" > "$module.log"
  cat "$module.log"
  if grep -q 'sorryAx' "$module.log"; then exit 1; fi
  nice -n 6 "$bin/leanchecker" -v "$module"
done
