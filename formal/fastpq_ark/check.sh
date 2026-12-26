#!/usr/bin/env bash
# Compile the four Appendix C results in an isolated Lean 4.36 build.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
source_dir=${2:-"$here/../lean"}
work=${1:-"$here/.lake/check"}
mkdir -p "$work"
work=$(cd "$work" && pwd)
ark="$work/ArkLib"
model="$work/combined"
pin=5ef00c63169a9e5a51afcc72930b8eefc8a1a5cc
goal=ArkLib.Data.CodingTheory.ReedSolomon.MutualCorrelatedAgreement.Johnson.Curves
targets=(Fastpq.Security.ConcreteExecution Fastpq.Security.DeepClassical Fastpq.Security.VerifierLog Fastpq.Security.RawSequence)

# Patch only a staging copy. Keep cache hits when the content is unchanged.
stage=$(mktemp -d "$work/model.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/Sumeragi" "$model" "$work/results"
cp -R "$source_dir/Fastpq" "$stage/"
cp "$source_dir/Sumeragi/AvailabilityInterpolation.lean" "$stage/Sumeragi/"
cp "$here/lean-toolchain" "$here/lakefile.toml" "$stage/"
(cd "$stage" && patch -s -F 0 -p1 < "$here/lean436.patch")
rsync -rc "$stage/" "$model/"
(
  cd "$model"
  lean --version | grep -F 'version 4.36.0'
  lake build "${targets[@]}"
  for target in "${targets[@]}"; do
    lake env leanchecker "$target"
  done
)

if [[ ! -e "$ark" ]]; then
  git init -q "$ark"
  git -C "$ark" remote add origin https://github.com/Verified-zkEVM/ArkLib.git
  git -C "$ark" fetch --depth 1 origin "$pin"
  git -C "$ark" checkout --detach "$pin"
fi
(
  cd "$ark"
  test "$(git rev-parse HEAD)" = "$pin"
  git diff --quiet HEAD --
  cmp lean-toolchain "$here/lean-toolchain"
  # The source build also works when no precompiled cache is available.
  if [[ ! -f ".lake/build/lib/lean/${goal//.//}.olean" ]]; then
    lake exe cache get $(cat "$here/mathlib-roots.txt") || echo "Building missing cache entries locally" >&2
  fi
  lake build "$goal" Mathlib.Algebra.Field.MinimalAxioms Mathlib.Data.List.OfFn
  lake env printenv LEAN_PATH > "$work/arkpath"
  git diff --quiet HEAD --
)
export LEAN_PATH="$work/results:$model/.lake/build/lib/lean:$(cat "$work/arkpath")"
lean -o "$work/results/CurveProof.olean" CurveProof.lean
lean -o "$work/results/Verified.olean" Verified.lean
leanchecker CurveProof
leanchecker Verified
