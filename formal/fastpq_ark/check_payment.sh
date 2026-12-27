#!/usr/bin/env bash
# Check the byte-input and return models independently or replay the joint
# soundness proofs after check.sh has built the pinned ArkLib project.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "${2:-"$here/../lean"}" && pwd)
case ${1:-} in
  --standalone) model="$src"; work= ;;
  "") echo "usage: $0 --standalone|ARK_WORK [LEAN_SOURCE]" >&2; exit 2 ;;
  *) work=$(cd "$1" && pwd); model="$work/combined" ;;
esac
cd "$model"
lake build Fastpq.Security.ReturnedPayment Fastpq.Security.RuntimeLayout
build=$(mktemp -d "$model/.lake/payment.XXXXXXXX")
trap 'rm -rf "$build"' EXIT
export LEAN_PATH="$build:$(lake env printenv LEAN_PATH)"
modules=(HashWriter BlakeCore Digest SignatureInput PaymentInput PrefixRelease
         DecodedImage DecodedLink DecodedRecipe DecodedHeap DecodedStorage
         DecodedExamples ReportObserver ObserverFields DecodedReturn
         PaymentDecision ObservedPayment SingleHeap
         HeapPlan HeapBuild HeapWrite DecodeMoves DecodeObject HeapBridge
         PaymentHeap HeapEntry HeapLifetime HeapStack HeapReceipt
         StrictField StrictFieldBytes StrictFieldPoint HeapAdmission HeapGrowth
         HeapGrants LocalRecords LocalDrops LocalOwner LocalFrame LocalExit
         LocalReceipt LocalPrefix LocalLayout PhaseImage PlanMoves PlanObject PlanEntry PlanCollect Constructed
         FiatWord FiatSource FiatNormalize FiatOutput FiatPoint
         BundleLoad BundleCall BundleMachine BundleVerify
         PlanResidual StrictSource
         ManifestTree ManifestCodec ManifestEvidence ManifestIdentity BundleAdmission BundleCapture BundleSelection
         IteratorImage IteratorMachine IteratorFrames IteratorMemory IteratorWire IteratorLayout
         IteratorLink IteratorRoute IteratorSource LedgerHistory LedgerReplay LedgerSource
         BundleWork IteratorLoop IteratorAdmission IteratorBatch LedgerReveal IteratorOrigin)
for name in "${modules[@]}"; do
  m="Fastpq$name"
  lean --root="$src/tools" -o "$build/$m.olean" "$src/tools/$m.lean"
  leanchecker "$m"
  echo "Checked $m"
done
lean --run "$src/tools/FastpqDecodedExamples.lean"
lean "$src/tools/FastpqHeapExamples.lean"
lean "$src/tools/FastpqResidualReplay.lean"
lean "$src/tools/FastpqBundleReplay.lean"
lean "$src/tools/FastpqBundleWorkReplay.lean"
if [[ -n "${FASTPQ_ITERATOR_FIXTURES:-}" ]]; then
  lean "$src/tools/FastpqIteratorWireReplay.lean"
fi
if [[ -n "${FASTPQ_REVEAL_FIXTURES:-}" ]]; then
  lean "$src/tools/FastpqLedgerRevealReplay.lean"
fi
if [[ -n "${FASTPQ_MANIFEST_EXPECTED:-}" ]]; then
  lean "$src/tools/FastpqManifestReplay.lean" > "$build/manifest.tsv"
  cmp "$build/manifest.tsv" "$FASTPQ_MANIFEST_EXPECTED"
  echo "Canonical manifests match the Rust oracle"
fi
if [[ -f "$here/../../crates/fastpq_prover/src/backend/deep_proof.rs" ]]; then
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_opening_heap.py" --compare
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_local_records.py" --compare
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_fiat_source.py" --check
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_strict_source.py" --check
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_manifest_replay.py" --compare
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_ledger_replay.py" --check
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_iterator_preflight.py"
  if [[ -n "${FASTPQ_REVEAL_DEPS:-}" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_ledger_reveal.py" --deps "$FASTPQ_REVEAL_DEPS"
  fi
  if [[ -n "${FASTPQ_ITERATOR_NORITO:-}" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_iterator_wire.py" --norito "$FASTPQ_ITERATOR_NORITO"
  fi
fi
if [[ -n "${FASTPQ_FIAT_ROWS:-}" ]]; then
  lean "$src/tools/FastpqFiatReplay.lean" > "$build/fiat.tsv"
  cmp "$build/fiat.tsv" "${FASTPQ_FIAT_EXPECTED:?set FASTPQ_FIAT_EXPECTED to the oracle TSV}"
  echo "Fiat arithmetic and key rows match the Rust oracle"
fi
if [[ -z "$work" ]]; then exit 0; fi

cd "$here"
export LEAN_PATH="$build:$work/results:$model/.lake/build/lib/lean:$(cat "$work/arkpath")"
lean -o "$build/CheckedPayment.olean" CheckedPayment.lean
leanchecker -v CheckedPayment
roots=()
for name in executed witness linked subset play_le classical quantum; do
  roots+=("Fastpq.Security.CheckedPayment.$name")
done
evidence="$build/CheckedPayment.ndjson"
leanexport CheckedPayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/CheckedPayment.ndjson"

lean -o "$build/RetainedPayment.olean" RetainedPayment.lean
leanchecker -v RetainedPayment
roots=()
for name in projected authorized storage; do
  roots+=("Fastpq.Security.RetainedPayment.$name")
done
evidence="$build/RetainedPayment.ndjson"
leanexport RetainedPayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/RetainedPayment.ndjson"

lean -o "$build/ConstructedPayment.olean" ConstructedPayment.lean
leanchecker -v ConstructedPayment
roots=()
for name in exact_result returned authorized storage; do
  roots+=("Fastpq.Security.ConstructedPayment.$name")
done
evidence="$build/ConstructedPayment.ndjson"
leanexport ConstructedPayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/ConstructedPayment.ndjson"

lean -o "$build/ManifestPayment.olean" ManifestPayment.lean
leanchecker -v ManifestPayment
roots=()
for name in exact_result checked authorized manifest witness returned subset play_le classical quantum; do
  roots+=("Fastpq.Security.ManifestPayment.$name")
done
evidence="$build/ManifestPayment.ndjson"
leanexport ManifestPayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/ManifestPayment.ndjson"

lean -o "$build/BundlePayment.olean" BundlePayment.lean
leanchecker -v BundlePayment
roots=()
for name in projected witness subset play_le classical quantum; do
  roots+=("Fastpq.Security.BundlePayment.$name")
done
evidence="$build/BundlePayment.ndjson"
leanexport BundlePayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/BundlePayment.ndjson"

lean -o "$build/IteratorPayment.olean" IteratorPayment.lean
leanchecker -v IteratorPayment
roots=()
for name in projected authorized witness batch_admitted batch_witness subset play_le classical quantum; do
  roots+=("Fastpq.Security.IteratorPayment.$name")
done
evidence="$build/IteratorPayment.ndjson"
leanexport IteratorPayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/IteratorPayment.ndjson"
