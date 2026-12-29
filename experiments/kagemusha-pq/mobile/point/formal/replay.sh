#!/bin/bash
# Replay the terminal reduction with the experiment's own Lean dependencies.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
mobile=$(cd -- "${1:-$here/../..}" && pwd -P)
work=$(mktemp -d "${TMPDIR:-/tmp}/point-formal.XXXXXXXX")
cd "$work"
work=$(pwd -P)
export TMPDIR="$work" LEAN_NUM_THREADS=1 LEAN_PATH="$work"
version=$(lean --version)
printf '%s\n' "$version" "Replay directory $work"
case "$version" in
  'Lean (version 4.30.0,'*) ;;
  *) printf 'Use Lean 4.30.0 with leanchecker.\n' >&2; exit 2 ;;
esac
bin="$(lean --print-prefix)/bin"
deps=(Cube Tensor PowerRows Transpose Chunks Orthogonal Prefix FullDomain DegreeCount
      PowerLine RankTwo RowProjection NormalizedLine FixedLine PadRounds RoundCount
      Weighted WeightedCube WeightedView WeightedWires)
modules=(Terminal TerminalCount TerminalGuards TerminalFibers TerminalSplit
         TerminalLinear TerminalAdaptive TerminalEffects TerminalJoint TerminalComposition)
for module in "${deps[@]}"; do
    case "$module" in
      Cube|Tensor) source_dir=setup ;;
      RankTwo) source_dir=rank-two ;;
      Weighted*) source_dir=monetary/correspondence/weighted ;;
      *) source_dir=line ;;
    esac
    cp "$mobile/$source_dir/$module.lean" .
done
shasum -a 256 -c "$here/libraries.sha256"
for module in "${modules[@]}"; do cp "$here/$module.lean" .; done
for module in "${deps[@]}" "${modules[@]}"; do
    "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
    if grep -q 'sorryAx' "$module.log"; then exit 1; fi
    "$bin/leanchecker" -v "$module"
done
echo 'Terminal theory replay passed'
