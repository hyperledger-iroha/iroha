#!/bin/bash
# Replay the joint endpoint proof in a clean temporary module path.
set -euo pipefail
umask 077
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
cube=${1:-"$here/../setup/Cube.lean"}
if [[ ! -r "$cube" ]]; then
  printf 'Pass the path to setup/Cube.lean as the first argument.\n' >&2
  exit 2
fi
version=$(lean --version)
printf '%s\n' "$version"
case "$version" in
  'Lean (version 4.30.0,'*) ;;
  *) printf 'Use the pinned Lean 4.30.0 distribution.\n' >&2; exit 2 ;;
esac
bin="$(lean --print-prefix)/bin"
[[ -x "$bin/lean" && -x "$bin/leanchecker" ]]
work=$(mktemp -d "${TMPDIR:-/tmp}/ranktwo.XXXXXXXX")
printf 'Replay directory %s\n' "$work"
cp "$cube" "$work/Cube.lean"
modules=(RankTwo Packed Assembly Reduction RankLayout Translation Lift)
for module in "${modules[@]}"; do
  cp "$here/$module.lean" "$work/"
done
cd "$work"
export LEAN_PATH="$work" LEAN_NUM_THREADS=1
for module in Cube "${modules[@]}"; do
  nice -n 4 "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean"
  nice -n 4 "$bin/leanchecker" -v "$module"
done
