#!/bin/bash
# Lean 4.30.0 with Std and the existing finite polynomial modules.
set -euo pipefail
umask 077
ulimit -c 0
here=$(cd "$(dirname "$0")" && pwd -P)
gap=$(cd "${1:-$here/../../gap/formal}" && pwd -P)
bin="$(lean --print-prefix)/bin"
"$bin/lean" --version | grep -F 'version 4.30.0,'
scratch=$(mktemp -d "${TMPDIR:-/tmp}/route.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
export TMPDIR="$PWD" LEAN_PATH="$PWD" LEAN_NUM_THREADS=1
for module in Gap Roots Weights Cubic Direct LowRank Branch MiddleFold MiddleUnique StackDiagonal NttDiagonal DiagonalProfile Quartic Blocks QuarticMask Common Recover CubicMap Image PackedImage OffsetQuery Share ArityBound PackedClaim Support Ranges Panel PanelSupport Merged Stack Interval Homogeneous JointMask BlockMask BlockContribution IndependentMask DetachedMask BlockFold FixedCubics Count Average Goldilocks Injection Triangular Publish MaskedView PrefixSeed JointSeals MaskedParents PacketHybrid SixSeals IdealShare RankBudget BlockBudget DirectMask PairCount Scalar PanelQuery Transpose Late LayoutTest Scoped JointDiagonal AxisFaces FaceRank FactorCost Compose DegreeEnds Sampling Source PackedSigma Diagonal JointRound Routing Reconstruct Adaptive Groups Mix Composition Sequential Selector RouteAudit; do
    case "$module" in
        Gap|Roots|Weights|Cubic) cp "$gap/$module.lean" . ;;
        *) cp "$here/$module.lean" . ;;
    esac
    "$bin/lean" -j1 -DwarningAsError=true -o "$module.olean" "$module.lean" | tee "$module.log"
    if grep -q 'sorryAx' "$module.log"; then exit 1; fi
    "$bin/leanchecker" -v "$module"
done
echo 'Replayed the direct masked split, quartic test, common remainders, masked images, individual mask and seal bounds, source arithmetic, packed SHA-384, single-point reduction, physical support and endpoint checks, six-axis routing and sequential two-batch counts'
