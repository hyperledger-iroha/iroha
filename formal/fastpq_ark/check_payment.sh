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
ledger=$(cd "${FASTPQ_LEDGER_PROJECT:-$src}" && pwd)
for file in Iroha/Isi/Asset/NumericTransfer.lean tools/Fastpq{TransferAuthority,TransferBridge,DirectTransfer,LedgerPayment,PlanPayment,DispatchMir,TransferDispatch,InitialPermission,InitialGate}.lean; do
  if [[ ! -f "$ledger/$file" ]]; then
    echo "Missing $ledger/$file. Set FASTPQ_LEDGER_PROJECT to the extracted ledger project." >&2
    exit 2
  fi
done
# The independent placement theorem uses a single address per symbol.
# Check the exact table it quantifies over, including unexecuted branches.
check_dispatch_sites() {
  lean --root="$here/../lean/tools" -o "$build/FastpqDispatchSites.olean" \
    "$here/../lean/tools/FastpqDispatchSites.lean"
  leanchecker -v FastpqDispatchSites
  lean --root="$here/../lean/tools" -o "$build/FastpqDispatchImage.olean" \
    "$here/../lean/tools/FastpqDispatchImage.lean"
  leanchecker -v FastpqDispatchImage
  lean "$here/../lean/tools/FastpqDispatchSitesReplay.lean" > "$build/dispatch-sites.txt"
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_sites.py" \
    --lean "$build/dispatch-sites.txt"
}

# Compare the adapter, gate, fee and lifecycle models in both projects. The optional
# compiler artifacts allow a fresh comparison with Core MIR and Mach-O.
check_dispatch_mir() {
  local mir="${FASTPQ_DISPATCH_MIR:-}" origin_mir="${FASTPQ_DISPATCH_ORIGIN_MIR:-}"
  local fee_mir="${FASTPQ_DISPATCH_FEE_MIR:-}"
  local native=(--check) iterator=(--check) provider=(--check) digest=(--check)
  local atomic=(--check)
  local memcmp=(--check)
  local name mod
  lean "$here/../lean/tools/FastpqDispatchMirReplay.lean" > "$build/dispatch.txt"
  cmp "$build/dispatch.txt" "$here/../lean/tools/FastpqDispatchMir.txt"
  lean "$here/../lean/tools/FastpqInitialGateReplay.lean" > "$build/gate.txt"
  cmp "$build/gate.txt" "$here/../lean/tools/FastpqInitialGate.txt"
  lean --root="$here/../lean/tools" -o "$build/FastpqDispatchNative.olean" \
    "$here/../lean/tools/FastpqDispatchNative.lean"
  leanchecker FastpqDispatchNative
  lean --root="$here/../lean/tools" -o "$build/FastpqDispatchLink.olean" \
    "$here/../lean/tools/FastpqDispatchLink.lean"
  leanchecker FastpqDispatchLink
  for name in DispatchBorrow DispatchCopy DispatchCaller DispatchCapture DispatchPages \
      DispatchUnwind DispatchTransit DispatchPacket DispatchResult DispatchPanic DispatchOutcome DispatchScope \
      DispatchHandoff DispatchResume DispatchLifecycle DispatchIterator \
      DispatchFee DispatchConstructor DispatchFootprint DispatchFeeMir DispatchMeter DispatchOrigin \
      DispatchOriginWords DispatchOriginLayout DispatchSelect DispatchJournal DispatchDecision DispatchProvenance \
      DispatchGuardWords DispatchProviderWords DispatchOptions DispatchSlice DispatchFlags DispatchSlot \
      DispatchGuardFrame DispatchDigestWords DispatchIdentity DispatchCompare DispatchDigest DispatchGuards \
      DispatchMemoWords DispatchMemo DispatchExpectWords DispatchWarm \
      DispatchAtomicWords DispatchWriterWords DispatchAtomic DispatchWriter DispatchPublishLink \
      DispatchPublication DispatchAcquire DispatchCache DispatchLookup \
      DispatchLanes DispatchMemcmpWords DispatchMemcmpCore DispatchMemcmpLink \
      DispatchMemcmpBranches DispatchMemcmpCPU DispatchMemcmp DispatchMemcmpLayout \
      DispatchMemcmpProcess DispatchMemcmpStub DispatchMemcmpCall DispatchMemcmpOption \
      DispatchMemcmpImage DispatchMemcmpFrame DispatchMemcmpSelection DispatchNetwork \
      DispatchOrder DispatchFreeze DispatchReceipt DispatchValidation DispatchAdmission \
      DispatchRetention DispatchQuarantine; do
    mod="Fastpq$name"
    lean --root="$here/../lean/tools" -o "$build/$mod.olean" "$here/../lean/tools/$mod.lean"
    leanchecker -v "$mod"
  done
  lean "$here/../lean/tools/FastpqDispatchScopeReplay.lean" > "$build/scope.txt"
  lean "$here/../lean/tools/FastpqDispatchFeeMirReplay.lean" > "$build/fee.txt"
  lean "$here/../lean/tools/FastpqDispatchOriginReplay.lean" > "$build/origin.txt"
  if [[ -z "$fee_mir" && -n "${FASTPQ_FUNDED_FIXTURES:-}" && -f "$FASTPQ_FUNDED_FIXTURES/dispatch-fee.mir" ]]; then
    fee_mir="$FASTPQ_FUNDED_FIXTURES/dispatch-fee.mir"
  fi
  if [[ -n "$fee_mir" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_fee_mir.py" \
      --mir "$fee_mir" --lean "$build/fee.txt"
  fi
  if [[ -z "$origin_mir" && -n "${FASTPQ_FUNDED_FIXTURES:-}" && -f "$FASTPQ_FUNDED_FIXTURES/dispatch-origin.mir" ]]; then
    origin_mir="$FASTPQ_FUNDED_FIXTURES/dispatch-origin.mir"
  fi
  if [[ -n "$origin_mir" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_origin.py" \
      --mir "$origin_mir" --lean "$build/origin.txt"
  fi
  if [[ -z "$mir" && -n "${FASTPQ_FUNDED_FIXTURES:-}" && -f "$FASTPQ_FUNDED_FIXTURES/transfer-dispatch.mir" ]]; then
    mir="$FASTPQ_FUNDED_FIXTURES/transfer-dispatch.mir"
  fi
  if [[ -n "$mir" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_transfer_dispatch_mir.py" \
      --mir "$mir" --lean "$build/dispatch.txt" --gate "$build/gate.txt" --scope "$build/scope.txt"
  fi
  check_dispatch_sites
  if [[ -n "${FASTPQ_DISPATCH_RLIB:-}" ]]; then
    native+=(--rlib "$FASTPQ_DISPATCH_RLIB")
  fi
  if [[ -n "${FASTPQ_DISPATCH_ITERATOR_RLIB:-}" ]]; then
    iterator+=(--rlib "$FASTPQ_DISPATCH_ITERATOR_RLIB" --core-rlib "${FASTPQ_DISPATCH_RLIB:?Set the companion Core archive}")
  fi
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_native.py" "${native[@]}"
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_caller.py" "${native[@]}"
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_unwind.py" "${native[@]}"
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_iterator.py" "${iterator[@]}"
  if [[ -n "${FASTPQ_DISPATCH_PROVIDER_DEPS:-}" ]]; then
    provider+=(--deps "$FASTPQ_DISPATCH_PROVIDER_DEPS")
  fi
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_provider.py" "${provider[@]}"
  if [[ -n "${FASTPQ_DISPATCH_RLIB:-}" && -n "${FASTPQ_DISPATCH_PROVIDER_DEPS:-}" ]]; then
    digest+=(--rlib "$FASTPQ_DISPATCH_RLIB" --deps "$FASTPQ_DISPATCH_PROVIDER_DEPS")
  fi
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_digest.py" "${digest[@]}"
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_memo.py" "${digest[@]}"
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_expect.py" "${digest[@]}"
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_writer.py" "${provider[@]}"
  if [[ -n "${FASTPQ_DISPATCH_STDLIB:-}" ]]; then
    atomic+=(--stdlib "$FASTPQ_DISPATCH_STDLIB")
  fi
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_atomic.py" "${atomic[@]}"
  if [[ "${FASTPQ_DISPATCH_MEMCMP_LIVE:-}" == 1 ]]; then
    memcmp+=(--live --llvm)
  fi
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_dispatch_memcmp.py" "${memcmp[@]}"
}
# The joint imports need the same stack as the separate ArkLib build.
if [[ $(uname -s) == Darwin && $(ulimit -s) != unlimited ]] && (( $(ulimit -s) < 65520 )); then
  ulimit -s 65520
fi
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
         BundleLoad BundleCall BundleMachine BundlePC BundleVerify
         PlanResidual StrictSource
         ManifestTree ManifestCodec ManifestEvidence ManifestIdentity BundleAdmission BundleCapture BundleSelection
         IteratorImage IteratorMachine IteratorFrames IteratorMemory IteratorWire IteratorLayout
         IteratorLink IteratorRoute IteratorSource LedgerHistory LedgerReplay LedgerSource
         BundleWork IteratorLoop IteratorAdmission IteratorBatch LedgerReveal IteratorOrigin
         IteratorExports IteratorOwner SealedRecord SealedView IteratorExecution
         IteratorFlat IteratorRefinement IteratorSelected
         FieldDebit TransactionFields TransactionSpans ResolvedAuthority
         IteratorMapping MappedSelection TransactionBodies PayloadValues
         SignatureCursor SignedFields SignatureCharge ChargedPayment ChargedSelection
         SignatureCursorReplay TransactionFieldsReplay
         AccountSlice PaymentScalars WitnessCharge PaymentChildren PaymentWalk
         IteratorStop IteratorContinuity IteratorProcess ProcessContinuity
         PaymentEvidence PaymentExecution AuthorityReplay
         CompoundDebit RecordDebit PaymentBill
         IteratorFixups ProcessPlacement LocatedPayment PaymentAccounting
         PaymentRefinement InstructionShape InstructionDebit InstructionLimits
         FeeDebit MetadataDebit ComputedPayment PaymentSchedule PaymentAuthorization
         RouteHint GrantLookup GrantRendering GrantCapacity RoutedDebit RoutedPayment
         IteratorPlacement IteratorCached BoundPayment
         PortKey FundedLeaf FundedPair FundedUnits FundedIntervals FundedDictionary
         FundedStart FundedOrder FundedSelection FundedStatement FundedCharge
         FundedTree FundedArena FundedBalance FundedContents FundedSearch FundedMerge
         FundedNeighbours FundedUpdate FundedSize FundedCover FundedWalk FundedWindow
         FundedCapacity FundedRuntime FundedRotations FundedRebalance FundedStorage
         FundedIndex FundedInsert FundedRemove FundedIndexed FundedExecution FundedBatch
         FundedMemory FundedCell FundedPointers FundedBytes
         FundedSort FundedRuns FundedRanks FundedRows
         FundedKey FundedScales ScaleCursor ScaleSearch FundedHistory
         FundedTape FundedSlice FundedPositions ScaleAssets FundedDecimal
         FundedTrace FundedOrigin FundedBinding FundedAuthority IteratorRetention
         TapeInput EffectQuantity EffectContext EffectJournal EffectWire EffectTape
         UserPurpose ArchiveJournal ArchiveBinding
         ExactWriter EffectPublic TransitionWire TransitionRows TransitionStatement
         TransitionLimits TransitionStorage TransitionRefund TransitionAcquire TransitionTree TransitionSerial
         TransitionMaterial TransitionCapacity TransitionReceipt TransitionCaller
         WritePermits PermitMir WriteOrder WriteProjection CaptureLedger RemovalOrder
         CaptureEffects CaptureTrace CaptureGroup CaptureScope CaptureStamp
         CaptureBatch CaptureArchive CaptureProducer CaptureRuntime CaptureLoading
         BundleWindows BundleTrace BundleLimits BundleHandoff BundleProcess
         BundleRootBytes BundleRootStore BundleRootVector BundleRootCall BundleRootImage BundleProcessLoop
         PermitRows PermitRowsGrant PermitQuantity PermitKey
         PermitNativeLink PermitNative PermitNativeLoad PermitExecution
         CapturePermit PermitBatch PermitDomain
         ShaBlock ShaArm ShaSoft ShaEngine ShaContext ShaGraviola
         ScalarWords ScalarLink ScalarMachine
         WideStack WideLink WideLimbs WideEstimate WideCode WideTrace WideMachine
         AffineArgs AffineFrame AffineLink AffineNeg AffineMachine
         ChallengeLink ContextStubs ContextFrame ContextUpdate ContextPad
         CompressCode CompressRound CompressLoop CompressMachine
         ChallengeProgram ContextLink ChallengeMachine
         ChallengeStack ChallengeInputs CompressTable ImportLink
         GroupText GroupReloc GroupLink ReturnSave ReturnFrame ReturnPoint
         GroupDecode GroupFlow GroupBase GroupScan GroupLookup GroupRecode
         KeyText BorrowedLink BorrowedKey ReturnMachine BorrowedCall
         GroupWords GroupProduct GroupSquare GroupLinear GroupFold GroupReduce
         GroupOps GroupBlocks GroupSites GroupPointBase GroupPoint GroupDouble
         GroupCurve GroupVariable GroupBuild GroupSchedule GroupArithmetic
         GroupPrime GroupFermat GroupCertificate GroupInverse GroupCalls
         GroupDecoded GroupAffine GroupWindows
         InvSteps InvMatrix InvPrecision InvPacked InvBlock InvRegisters InvBatch InvCombine
         InvSetup InvSplit InvCone InvTermination InvCode InvFold InvOperands
         InvLinear InvExtract InvSign InvResidue InvFinal InvLoop InvColumns InvMachine
         GroupPath
         GroupDigits GroupScalar GroupLaw GroupSummand GroupEquation
         KeyInput KeyProduct KeySchedule KeyRoot KeySquareBody KeySquare
         KeySignOps KeySign KeyStoreOps KeyStore KeyChain KeyMachine
         SignatureExit
         GuardText GuardLink GuardControl GuardImage GuardPoint GuardZero GuardCopy
         GuardMask GuardRows GuardScalar GuardCanonical GuardLoad GuardRead GuardConstants
         GuardRound GuardOps GuardSquare GuardMulOps GuardProduct GuardPower
         GuardPackOps GuardPack GuardCompare GuardCarry GuardInlineOps GuardInline GuardWiring GuardStack GuardField GuardDecision
         GuardSave GuardBorrow GuardBranch GuardDalekText GuardDalekLink GuardDalekStore GuardDalek
         GuardBuffer GuardMove GuardOrigins GuardSchedule GuardLive GuardRootOps GuardRoot
         GuardPreCode GuardPreMemory GuardPre GuardStrict
         GuardHandoff GuardOpeningCode GuardOpening GuardFactor
         GuardRootPlan GuardParent GuardPreReturn GuardKeyFrame GuardChildFrame
         GuardRootCall GuardLeafFrame GuardRootBytes GuardRootExecute GuardRootFrame
         GuardPair GuardProbeExit GuardSequence GuardDispatch GuardChild
         GuardLeafSite GuardLeafLink GuardRootNative GuardLeafBridge
         GuardDenial GuardAttempt GuardKeys
         GuardTrace GuardStatus GuardInvoke GuardEntry
         ImportResolve ImportBinder ImportMemory ImportCalls
         ImportArchive ImportBind ImportGot ImportRebase
         ImportProviderData ImportProvider ImportStack ImportRequest
         ImportLoader ImportDispatch ImportHistory ImportFrames ImportSchedule
         PlatformMemory PlatformCPU PlatformBus PlatformProcess
         PlatformLink PlatformKeep PlatformResident
         PlatformCopy PlatformClear PlatformSequence PlatformBorrow
         PlatformArguments PlatformExec PlatformTrace PlatformGate
         PlatformSlices PlatformLocal PlatformAccess PlatformCoherence
         PlatformUnified PlatformMapped PlatformFaults
         CallerInput CallerWrites CallerMemory CallerEntry CallerCopy
         CallerMapped CallerDecision CallerVerify SignatureRoute)
for name in "${modules[@]}"; do
  m="Fastpq$name"
  lean --root="$src/tools" -o "$build/$m.olean" "$src/tools/$m.lean"
  leanchecker "$m"
  echo "Checked $m"
done
"${PYTHON:-python3.12}" -B - "$here/../../fixtures/norito_rpc/iroha_compact_hash_vector.properties" "$build/signed.bin" <<'PYTHON'
import base64
from pathlib import Path
import sys
values = dict(line.split("=", 1) for line in Path(sys.argv[1]).read_text().splitlines())
Path(sys.argv[2]).write_bytes(base64.b64decode(values["versioned.base64"], validate=True))
PYTHON
FASTPQ_SIGNED_TRANSFER="$build/signed.bin" lean "$src/tools/FastpqSignatureRouteTests.lean"
FASTPQ_SIGNED_TRANSFER="$build/signed.bin" lean "$src/tools/FastpqGroupReplay.lean"
lean --run "$src/tools/FastpqGroupFieldTests.lean"
lean "$src/tools/FastpqInvTests.lean"
lean "$src/tools/FastpqKeyTests.lean"
lean "$src/tools/FastpqPlatformProcessTests.lean"
lean "$src/tools/FastpqBundleWindowTests.lean"
lean "$src/tools/FastpqBundleRootTests.lean"
lean --run "$src/tools/FastpqDecodedExamples.lean"
lean "$src/tools/FastpqHeapExamples.lean"
lean "$src/tools/FastpqResidualReplay.lean"
lean "$src/tools/FastpqBundleReplay.lean"
lean "$src/tools/FastpqBundleWorkReplay.lean"
lean "$src/tools/FastpqIteratorOwnerReplay.lean"
if [[ -n "${FASTPQ_ITERATOR_PROVIDER:-}" ]]; then
  lean "$src/tools/FastpqIteratorFixupsReplay.lean"
fi
if [[ -n "${FASTPQ_ITERATOR_FIXTURES:-}" ]]; then
  lean "$src/tools/FastpqIteratorWireReplay.lean"
fi
if [[ -n "${FASTPQ_REVEAL_FIXTURES:-}" ]]; then
  lean "$src/tools/FastpqLedgerRevealReplay.lean"
  lean "$src/tools/FastpqChargedExample.lean"
fi
cmp "$src/tools/FastpqPermitMir.lean" "$here/../lean/tools/FastpqPermitMir.lean"
for name in PermitKey BundleWindows BundleTrace BundleLimits BundleHandoff \
    BundleProcess BundleRootBytes BundleRootStore BundleRootVector BundleRootCall BundleRootImage \
    BundleProcessLoop PermitNativeLink PermitNativeLoad SignatureInput ShaBlock ShaArm ShaSoft \
    ShaEngine ShaContext ShaGraviola ScalarWords ScalarLink ScalarMachine \
    WideStack WideLink WideLimbs WideEstimate WideCode WideTrace WideMachine \
    AffineArgs AffineFrame AffineLink AffineNeg AffineMachine \
    ChallengeLink ContextStubs ContextFrame ContextUpdate ContextPad \
    CompressCode CompressRound CompressLoop CompressMachine \
    ChallengeProgram ContextLink ChallengeMachine \
    ChallengeStack ChallengeInputs CompressTable ImportLink \
    GroupText GroupReloc GroupLink ReturnSave ReturnFrame ReturnPoint \
    GroupDecode GroupFlow GroupBase GroupScan GroupLookup GroupRecode \
    KeyText BorrowedLink BorrowedKey ReturnMachine BorrowedCall \
    GroupWords GroupProduct GroupSquare GroupLinear GroupFold GroupReduce \
    GroupOps GroupBlocks GroupSites GroupPointBase GroupPoint GroupDouble \
    GroupCurve GroupVariable GroupBuild GroupSchedule GroupArithmetic \
    GroupPrime GroupFermat GroupCertificate GroupInverse GroupCalls \
    GroupDecoded GroupAffine GroupWindows \
    InvSteps InvMatrix InvPrecision InvPacked InvBlock InvRegisters InvBatch InvCombine \
    InvSetup InvSplit InvCone InvTermination InvCode InvFold InvOperands \
    InvLinear InvExtract InvSign InvResidue InvFinal InvLoop InvColumns InvMachine \
    GroupPath \
    GroupDigits GroupScalar GroupLaw GroupSummand GroupEquation \
    KeyInput KeyProduct KeySchedule KeyRoot KeySquareBody KeySquare \
    KeySignOps KeySign KeyStoreOps KeyStore KeyChain KeyMachine \
    SignatureExit \
    GuardText GuardLink GuardControl GuardImage GuardPoint GuardZero GuardCopy \
    GuardMask GuardRows GuardScalar GuardCanonical GuardLoad GuardRead GuardConstants \
    GuardRound GuardOps GuardSquare GuardMulOps GuardProduct GuardPower \
    GuardPackOps GuardPack GuardCompare GuardCarry GuardInlineOps GuardInline GuardWiring GuardStack GuardField GuardDecision \
    GuardSave GuardBorrow GuardBranch GuardDalekText GuardDalekLink GuardDalekStore GuardDalek \
    GuardBuffer GuardMove GuardOrigins GuardSchedule GuardLive GuardRootOps GuardRoot \
    GuardPreCode GuardPreMemory GuardPre GuardStrict \
    GuardHandoff GuardOpeningCode GuardOpening GuardFactor \
    GuardRootPlan GuardParent GuardPreReturn GuardKeyFrame GuardChildFrame \
    GuardRootCall GuardLeafFrame GuardRootBytes GuardRootExecute GuardRootFrame \
    GuardPair GuardProbeExit GuardSequence GuardDispatch GuardChild \
    GuardLeafSite GuardLeafLink GuardRootNative GuardLeafBridge \
    GuardDenial GuardAttempt GuardKeys \
    GuardTrace GuardStatus GuardInvoke GuardEntry \
    ImportResolve ImportBinder ImportMemory ImportCalls \
    ImportArchive ImportBind ImportGot ImportRebase \
    ImportProviderData ImportProvider ImportStack ImportRequest \
    ImportLoader ImportDispatch ImportHistory ImportFrames ImportSchedule \
    PlatformMemory PlatformCPU PlatformBus PlatformProcess \
    PlatformLink PlatformKeep PlatformResident \
    PlatformCopy PlatformClear PlatformSequence PlatformBorrow \
    PlatformArguments PlatformExec PlatformTrace PlatformGate \
    PlatformSlices PlatformLocal PlatformAccess PlatformCoherence \
    PlatformUnified PlatformMapped PlatformFaults \
    CallerInput CallerWrites CallerMemory CallerEntry CallerCopy \
    CallerMapped CallerDecision CallerVerify SignatureRoute \
    SignatureRouteTests GroupReplay GroupFieldTests InvTests KeyTests PlatformProcessTests BundleWindowTests BundleRootTests; do
  cmp "$src/tools/Fastpq$name.lean" "$here/../lean/tools/Fastpq$name.lean"
done
permit_mir=(--check)
permit_native=(--check)
if [[ -n "${FASTPQ_PERMIT_MIR:-}" ]]; then
  permit_mir+=(--mir "$FASTPQ_PERMIT_MIR")
fi
if [[ -n "${FASTPQ_PERMIT_TARGET:-}" ]]; then
  permit_native+=(--target-dir "$FASTPQ_PERMIT_TARGET")
fi
"${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_permit_mir.py" "${permit_mir[@]}"
"${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_permit_native.py" "${permit_native[@]}"
scalar_native=(--check)
if [[ -n "${FASTPQ_SCALAR_TARGET:-}" ]]; then
  scalar_native+=(--target-dir "$FASTPQ_SCALAR_TARGET")
fi
"${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_scalar_native.py" "${scalar_native[@]}"
"${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_sha512.py" --check
if [[ -n "${FASTPQ_SCALAR_TARGET:-}" && $(uname -m) == arm64 ]]; then
  cmp "$src/tools/FastpqWideReplay.lean" "$here/../lean/tools/FastpqWideReplay.lean"
  "${PYTHON:-python3.12}" -B -m pytest -q -s -p no:cacheprovider \
    "$here/../../pytests/scripts/fastpq_wide_replay_test.py"
fi
lean "$src/tools/FastpqFundedBoundary.lean"
if [[ -n "${FASTPQ_FUNDED_FIXTURES:-}" ]]; then
  lean "$src/tools/FastpqPortReplay.lean" > "$build/port.txt"
  cmp "$build/port.txt" "$FASTPQ_FUNDED_FIXTURES/port-rust.txt"
  for case in core decimal retire; do
    FASTPQ_TAPE_CASE="$case" FASTPQ_TAPE_INPUT="$FASTPQ_FUNDED_FIXTURES/tape-$case-input.tsv" \
      lean "$src/tools/FastpqTapeReplay.lean" > "$build/tape-$case.tsv"
    cmp "$build/tape-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/tape-$case-rows.tsv"
    FASTPQ_TAPE_CASE="$case" FASTPQ_TAPE_INPUT="$FASTPQ_FUNDED_FIXTURES/tape-$case-input.tsv" \
      FASTPQ_JOURNAL_CONTEXT="$FASTPQ_FUNDED_FIXTURES/journal-$case-context.tsv" \
      lean "$src/tools/FastpqJournalReplay.lean" > "$build/journal-$case.tsv"
    cmp "$build/journal-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/journal-$case-rows.tsv"
    FASTPQ_TAPE_CASE="$case" FASTPQ_TAPE_INPUT="$FASTPQ_FUNDED_FIXTURES/tape-$case-input.tsv" \
      FASTPQ_JOURNAL_CONTEXT="$FASTPQ_FUNDED_FIXTURES/journal-$case-context.tsv" \
      FASTPQ_TRANSITION_PUBLIC="$FASTPQ_FUNDED_FIXTURES/transition-$case-public.tsv" \
      lean "$src/tools/FastpqTransitionReplay.lean" > "$build/transition-$case.tsv"
    cmp "$build/transition-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/transition-$case-rows.tsv"
  done
  FASTPQ_CORE_PORTS="$FASTPQ_FUNDED_FIXTURES/ports.tsv" \
    FASTPQ_TAPE_INPUT="$FASTPQ_FUNDED_FIXTURES/tape-core-input.tsv" \
    FASTPQ_JOURNAL_CONTEXT="$FASTPQ_FUNDED_FIXTURES/journal-core-context.tsv" \
    FASTPQ_CORE_JOURNAL="$FASTPQ_FUNDED_FIXTURES/journal-core-rows.tsv" \
    lean "$src/tools/FastpqCaptureReplay.lean" > "$build/ports.tsv"
  cmp "$build/ports.tsv" "$FASTPQ_FUNDED_FIXTURES/ports-normalized.tsv"
  echo "Core writes, permit order and sorted projections match the captured tape"
  echo "All transitions, root chains and full statement frames match"
  echo "All journal frames, prefix hashes and source commitments match"
  echo "Chronological preparation matches the Core capture and both synthetic tapes"
  head -n 1820 "$FASTPQ_FUNDED_FIXTURES/funded-input.txt" | lean --run "$src/tools/FastpqFundedReplay.lean" > "$build/pair.txt"
  head -n 1820 "$FASTPQ_FUNDED_FIXTURES/funded-rust.txt" > "$build/pair-expected.txt"
  cmp "$build/pair.txt" "$build/pair-expected.txt"
  FASTPQ_INTERVAL_ROWS="$FASTPQ_FUNDED_FIXTURES/funded-input.txt" \
    lean "$src/tools/FastpqIntervalReplay.lean" > "$build/funded.txt"
  cmp "$build/funded.txt" "$FASTPQ_FUNDED_FIXTURES/funded-rust.txt"
  FASTPQ_TREE_ROWS="$FASTPQ_FUNDED_FIXTURES/funded-input.txt" \
    lean "$src/tools/FastpqTreeReplay.lean" > "$build/tree.txt"
  cmp "$build/tree.txt" "$FASTPQ_FUNDED_FIXTURES/funded-tree-rust.txt"
  FASTPQ_TREE_ROWS="$FASTPQ_FUNDED_FIXTURES/funded-input.txt" \
    lean "$src/tools/FastpqIndexedReplay.lean" > "$build/indexed.txt"
  cmp "$build/indexed.txt" "$FASTPQ_FUNDED_FIXTURES/funded-tree-rust.txt"
  lean "$src/tools/FastpqSlotReplay.lean" > "$build/slots.txt"
  cmp "$build/slots.txt" "$FASTPQ_FUNDED_FIXTURES/funded-slots-rust.txt"
  echo "Tree snapshots, indexed arenas and detached slots match the Rust observations"
  echo "Funded paths and quantity leaf commitments match the Rust observations"
fi
if [[ -n "${FASTPQ_ROUTED_ROWS:-}" ]]; then
  lean "$src/tools/FastpqRoutedReplay.lean" > "$build/routed.txt"
  cmp "$build/routed.txt" "$(dirname "$FASTPQ_ROUTED_ROWS")/routed-rust.txt"
  echo "Routed holdings and ordered user checks match the Rust selectors"
fi
if [[ -n "${FASTPQ_PAYMENT_BUDGET:-}" ]]; then
  lean "$src/tools/FastpqPaymentBudget.lean" > "$build/budget.tsv"
  cmp "$build/budget.tsv" "$FASTPQ_PAYMENT_BUDGET/whole.txt"
  echo "Signed transfer decisions and budget counters match the Rust decoder"
fi
if [[ -n "${FASTPQ_CHILD_COSTS:-}" ]]; then
  lean "$src/tools/FastpqChildCostsReplay.lean" > "$build/child.tsv"
  cmp "$build/child.tsv" "$FASTPQ_CHILD_COSTS/child-lean.txt"
  cut -d' ' -f1-4 "$build/child.tsv" > "$build/child-returns.tsv"
  cmp "$build/child-returns.tsv" "$FASTPQ_CHILD_COSTS/child-whole.txt"
  echo "Byte-derived charges match the Rust decisions and counters"
fi
if [[ -n "${FASTPQ_MANIFEST_EXPECTED:-}" ]]; then
  lean "$src/tools/FastpqManifestReplay.lean" > "$build/manifest.tsv"
  cmp "$build/manifest.tsv" "$FASTPQ_MANIFEST_EXPECTED"
  echo "Canonical manifests match the Rust oracle"
fi
if [[ -f "$here/../../crates/fastpq_prover/src/backend/deep_proof.rs" ]]; then
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_funded_paths.py"
  if [[ -n "${FASTPQ_PORT_DEPS:-}" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_port_replay.py" --deps "$FASTPQ_PORT_DEPS"
  fi
  if [[ -n "${FASTPQ_TAPE_FRAME:-}" || -n "${FASTPQ_TAPE_DIGEST:-}" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_tape_replay.py" \
      --deps "${FASTPQ_TAPE_DEPS:-${FASTPQ_PORT_DEPS:?set FASTPQ_TAPE_DEPS or FASTPQ_PORT_DEPS}}" \
      --frame "${FASTPQ_TAPE_FRAME:?missing tape}" --digest "${FASTPQ_TAPE_DIGEST:?missing digest}"
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_journal_replay.py" \
      --deps "${FASTPQ_TAPE_DEPS:-${FASTPQ_PORT_DEPS:?set FASTPQ_TAPE_DEPS or FASTPQ_PORT_DEPS}}" \
      --frame "${FASTPQ_TAPE_FRAME:?missing tape}" --digest "${FASTPQ_TAPE_DIGEST:?missing digest}"
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_transition_replay.py" \
      --deps "${FASTPQ_TAPE_DEPS:-${FASTPQ_PORT_DEPS:?set FASTPQ_TAPE_DEPS or FASTPQ_PORT_DEPS}}" \
      --frame "${FASTPQ_TAPE_FRAME:?missing tape}" --digest "${FASTPQ_TAPE_DIGEST:?missing digest}"
  fi
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_opening_heap.py" --compare
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_local_records.py" --compare
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_fiat_source.py" --check
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_strict_source.py" --check
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_manifest_replay.py" --compare
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_ledger_replay.py" --check
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_iterator_preflight.py"
  "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_transaction_fields.py"
  if [[ -z "${FASTPQ_ROUTED_ROWS:-}" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_routed_authority.py"
  fi
  if [[ -n "${FASTPQ_REVEAL_DEPS:-}" ]]; then
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_signature_cursor.py" --deps "$FASTPQ_REVEAL_DEPS"
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_authority_replay.py" --deps "$FASTPQ_REVEAL_DEPS"
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_payment_budget.py" --deps "$FASTPQ_REVEAL_DEPS"
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_child_costs.py" --deps "$FASTPQ_REVEAL_DEPS"
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_ledger_reveal.py" --deps "$FASTPQ_REVEAL_DEPS"
    "${PYTHON:-python3.12}" -B "$here/../../scripts/formal/fastpq_sealed_record.py" --deps "$FASTPQ_REVEAL_DEPS"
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
if [[ -z "$work" ]]; then
  (cd "$ledger" && unset LEAN_PATH && lake build Iroha.Isi.Asset.NumericTransfer)
  export LEAN_PATH="$ledger/.lake/build/lib/lean:$LEAN_PATH"
  for name in TransferAuthority TransferBridge DirectTransfer LedgerPayment PlanPayment DispatchMir TransferDispatch InitialPermission InitialGate; do
    m="Fastpq$name"
    lean --root="$ledger/tools" -o "$build/$m.olean" "$ledger/tools/$m.lean"
    leanchecker "$m"
    echo "Checked $m"
  done
  lean --root="$src/tools" -o "$build/FastpqSignedAmount.olean" "$src/tools/FastpqSignedAmount.lean"
  leanchecker FastpqSignedAmount
  lean --root="$src/tools" -o "$build/FastpqExecutorEntry.olean" "$src/tools/FastpqExecutorEntry.lean"
  leanchecker FastpqExecutorEntry
  lean --root="$src/tools" -o "$build/FastpqExecutorMemo.olean" "$src/tools/FastpqExecutorMemo.lean"
  leanchecker FastpqExecutorMemo
  check_dispatch_mir
  exit 0
fi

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

lean -o "$build/ProviderPayment.olean" ProviderPayment.lean
leanchecker -v ProviderPayment
roots=()
for name in projected authorized witness subset play_le classical quantum; do
  roots+=("Fastpq.Security.ProviderPayment.$name")
done
evidence="$build/ProviderPayment.ndjson"
leanexport ProviderPayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/ProviderPayment.ndjson"

lean -o "$build/BudgetPayment.olean" BudgetPayment.lean
leanchecker -v BudgetPayment
roots=()
for name in projected authorized witness subset play_le classical quantum; do
  roots+=("Fastpq.Security.BudgetPayment.$name")
done
evidence="$build/BudgetPayment.ndjson"
leanexport BudgetPayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/BudgetPayment.ndjson"

roots=()
for name in BoundPayment.submitted RoutedPayment.submitted RoutedPayment.gate RoutedPayment.choices \
            RoutedDebit.user_iff RoutedDebit.refused IteratorPlacement.pair IteratorCached.cached; do
  roots+=("Fastpq.Security.$name")
done
evidence="$build/FastpqBoundPayment.ndjson"
leanexport FastpqBoundPayment -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/FastpqBoundPayment.ndjson"

# The joint bounds import the registered transfer. Only this disposable
# copy uses the syntax and proof-script adjustments for Lean 4.36.
stage="$build/ledger"
mkdir -p "$stage/tools"
cp -R "$ledger/Iroha" "$stage/"
cp "$here/lean-toolchain" "$stage/"
printf '%s\n' 'name = "ledger"' 'version = "0.1.0"' '[[lean_lib]]' 'name = "Iroha"' > "$stage/lakefile.toml"
for name in TransferAuthority TransferBridge DirectTransfer LedgerPayment PlanPayment DispatchMir TransferDispatch InitialPermission InitialGate; do
  cp "$ledger/tools/Fastpq$name.lean" "$stage/tools/"
done
(
  cd "$stage"
  unset LEAN_PATH
  patch -s -F 0 -p1 < "$here/ledger436.patch"
  lake build Iroha.Isi.Asset.NumericTransfer
  # Replay the registered instruction and all of its imports in one empty kernel.
  LEAN_NUM_THREADS=1 lake env leanchecker --fresh -v Iroha.Isi.Asset.NumericTransfer
)
export LEAN_PATH="$stage/.lake/build/lib/lean:$LEAN_PATH"
for name in TransferAuthority TransferBridge DirectTransfer LedgerPayment PlanPayment DispatchMir TransferDispatch InitialPermission InitialGate; do
  m="Fastpq$name"
  lean --root="$stage/tools" -o "$build/$m.olean" "$stage/tools/$m.lean"
  leanchecker "$m"
done
lean --root="$src/tools" -o "$build/FastpqSignedAmount.olean" "$src/tools/FastpqSignedAmount.lean"
leanchecker FastpqSignedAmount
lean --root="$src/tools" -o "$build/FastpqExecutorEntry.olean" "$src/tools/FastpqExecutorEntry.lean"
leanchecker FastpqExecutorEntry
lean --root="$src/tools" -o "$build/FastpqExecutorMemo.olean" "$src/tools/FastpqExecutorMemo.lean"
leanchecker FastpqExecutorMemo
check_dispatch_mir
lean -o "$build/PlanBounds.olean" PlanBounds.lean
leanchecker -v PlanBounds
lean -o "$build/PlanStorage.olean" PlanStorage.lean
leanchecker -v PlanStorage
lean -o "$build/PlanPublication.olean" PlanPublication.lean
leanchecker -v PlanPublication
lean CheckPublication.lean
lean -o "$build/PlanComparison.olean" PlanComparison.lean
leanchecker -v PlanComparison
lean CheckComparison.lean
roots=()
for name in executed witness subset play_le classical quantum produced authenticated tape_witness tape_event retained archived archive_witness archive_event materialized materialized_witness materialized_event captured captured_witness captured_event; do
  roots+=("Fastpq.Security.PlanBounds.$name")
done
evidence="$build/PlanBounds.ndjson"
leanexport PlanBounds -- "${roots[@]}" > "$evidence"
python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"
leanchecker --from-export "$evidence"
mv "$evidence" "$work/results/PlanBounds.ndjson"
