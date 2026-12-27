#!/usr/bin/env bash
# Compile the Appendix C results in an isolated Lean 4.36 build.
set -euo pipefail
export LEAN_ABORT_ON_PANIC=1
here=$(cd "$(dirname "$0")" && pwd)
source_dir=$(cd "${2:-"$here/../lean"}" && pwd)
work=${1:-"$here/.lake/check"}
mkdir -p "$work"
work=$(cd "$work" && pwd)
cd "$here"
ark="$work/ArkLib"
model="$work/combined"
pin=5ef00c63169a9e5a51afcc72930b8eefc8a1a5cc
goal=ArkLib.Data.CodingTheory.ReedSolomon.MutualCorrelatedAgreement.Johnson.Curves
targets=(Fastpq.Security.ConcreteExecution Fastpq.Security.ReceiptGame
         Fastpq.Security.VerifierLog Fastpq.Security.RawSequence
         Fastpq.Security.ExecutionSequence Fastpq.Security.AdaptiveReplies
         Fastpq.Security.WireReceipt Fastpq.Security.BooleanReplies
         Fastpq.Security.FrameBinding Fastpq.Security.TraceSchedules
         Fastpq.Security.VerifierTrace Fastpq.Security.EntropySuffix
         Fastpq.Security.RawLayouts Fastpq.Security.TraceAcceptance
         Fastpq.Security.RawProjector Fastpq.Security.ByteVerifier
         Fastpq.Security.ObserverCompiler Fastpq.Security.CompiledVerifier
         Fastpq.Security.ObserverRouting Fastpq.Security.Implementation
         Fastpq.Security.NoritoScopeOrder
         Fastpq.Security.MirChecked Fastpq.Security.ExecutionPath Fastpq.Security.AdmittedGame
         Fastpq.Security.ReturnedPayment)

# Large imported modules can exhaust the default stack on macOS.
if [[ $(uname -s) == Darwin && $(ulimit -s) != unlimited ]] && (( $(ulimit -s) < 65520 )); then
  ulimit -s 65520
fi

# Patch only a staging copy. Keep cache hits when the content is unchanged.
stage=$(mktemp -d "$work/model.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/Sumeragi" "$model" "$work/results"
cp -R "$source_dir/Fastpq" "$stage/"
cp "$source_dir/Sumeragi/AvailabilityInterpolation.lean" "$stage/Sumeragi/"
cp "$source_dir/Sumeragi/NoritoChecksum.lean" "$stage/Sumeragi/"
cp "$here/lean-toolchain" "$here/lakefile.toml" "$stage/"
(cd "$stage" && patch -s -F 0 -p1 < "$here/lean436.patch")
rsync -rc "$stage/" "$model/"
(
  cd "$model"
  lean --version | grep -F 'version 4.36.0'
  lake build "${targets[@]}"
  for target in "${targets[@]}"; do
    lake env leanchecker -v "$target"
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
lean -o "$work/results/CompiledBounds.olean" CompiledBounds.lean
lean -o "$work/results/Linked.olean" Linked.lean
lean -o "$work/results/Machine.olean" Machine.lean
lean -o "$work/results/Authorized.olean" Authorized.lean
lean -o "$work/results/Authenticated.olean" Authenticated.lean
leanchecker -v CurveProof
leanchecker -v Verified
leanchecker -v CompiledBounds
leanchecker -v Linked
leanchecker -v Machine
leanchecker -v Authorized
leanchecker -v Authenticated

# Replay the mathematical dependencies of every published result in an empty
# kernel. The module checks above alone would trust their imported constants.
roots=(
  Fastpq.Security.Curve.proved
  Fastpq.Security.DeepWire.logged
  Fastpq.Security.TerminalSource.check_eq
  Fastpq.Security.DeepPayload.Codec.exact
  Fastpq.Security.Verified.interactive
  Fastpq.Security.Verified.classical
  Fastpq.Security.Verified.quantum
  Fastpq.Security.Verified.privacy
  Fastpq.Security.Verified.adaptive
  Fastpq.Security.AdaptiveReplies.tested_sequential
  Fastpq.Security.AdaptiveReplies.sequential
  Fastpq.Security.Concrete.simulation
  Fastpq.Security.RawSequence.one_request
  Fastpq.Security.RawSequence.sequential
  Fastpq.Security.RawExecution.sequential
  Fastpq.Security.SimulatorLaw.stream_bound
  Fastpq.Security.FrameBinding.positions
  Fastpq.Security.FrameBinding.frame_eq
  Fastpq.Security.FrameBinding.tape_bytes
  Fastpq.Security.TraceCalls.exact
  Fastpq.Security.VerifierTrace.logged
  Fastpq.Security.VerifierTrace.complete
  Fastpq.Security.EntropyProgram.draw_eq
  Fastpq.Security.EntropyProgram.conditional
  Fastpq.Security.EntropyProgram.joint
  Fastpq.Security.EntropyProgram.failure_probability
  Fastpq.Security.Verified.sampling
  Fastpq.Security.RawOperations.xor_permutation
  Fastpq.Security.RawOperations.Storage.terminal
  Fastpq.Security.RawOperations.layout_request
  Fastpq.Security.RawOperations.layout_sequential
  Fastpq.Security.Verified.circuit
  Fastpq.Security.VerifierPolicy.admission
  Fastpq.Security.VerifierPolicy.portable
  Fastpq.Security.NoritoProof.exact
  Fastpq.Security.NoritoProof.unique
  Fastpq.Security.NoritoProof.Codec.many_inverse
  Fastpq.Security.ProofArrays.arrays
  Fastpq.Security.ProofArrays.computed
  Fastpq.Security.ProofArrays.stream_exact
  Fastpq.Security.ProofArrays.plans_for
  Fastpq.Security.VerifierDecision.exact_decision
  Fastpq.Security.VerifierDecision.evidence
  Fastpq.Security.ByteVerifier.characterization
  Fastpq.Security.ByteVerifier.accepted
  Fastpq.Security.ByteVerifier.equivalent
  Fastpq.Security.Observer.Command.compact
  Fastpq.Security.Observer.Route.run
  Fastpq.Security.Observer.stored
  Fastpq.Security.Observer.xor_basis
  Fastpq.Security.Observer.blank_basis
  Fastpq.Security.Observer.exchange_basis
  Fastpq.Security.Observer.Query.frame
  Fastpq.Security.Observer.BatchSite.frame
  Fastpq.Security.Observer.Check.path
  Fastpq.Security.Observer.Check.projector
  Fastpq.Security.Observer.Check.steps
  Fastpq.Security.Observer.tests
  Fastpq.Security.Observer.sequential
)
# The supplementary modules use only the standard library. Export them
# separately so that their replay does not need the coding library.
replay_roots() {
  local module=$1
  shift
  local export_file="$stage/$module.ndjson"
  leanexport "$module" -- "$@" > "$export_file"
  python3 -B "$here/check_export.py" "$export_file" "$@"
  leanchecker --from-export "$export_file"
}

replay_roots Verified "${roots[@]}"
replay_roots Fastpq.Security.TraceAcceptance \
  Fastpq.Security.VerifierTrace.installed \
  Fastpq.Security.VerifierTrace.coverage \
  Fastpq.Security.VerifierTrace.cost \
  Fastpq.Security.VerifierTrace.initial_value
replay_roots Fastpq.Security.RawProjector \
  Fastpq.Security.RawOperations.Projector.ofColumns \
  Fastpq.Security.RawOperations.Projector.measure \
  Fastpq.Security.RawOperations.Projector.observe \
  Fastpq.Security.RawOperations.Projector.steps \
  Fastpq.Security.RawOperations.RecordedTests.layoutTests
replay_roots Fastpq.Security.CompiledVerifier \
  Fastpq.Security.VerifierReport.tally_exact \
  Fastpq.Security.VerifierReport.count \
  Fastpq.Security.VerifierReport.measured \
  Fastpq.Security.VerifierReport.unchanged \
  Fastpq.Security.CompiledVerifier.branches \
  Fastpq.Security.CompiledVerifier.decoded \
  Fastpq.Security.CompiledVerifier.bound \
  Fastpq.Security.CompiledVerifier.decision \
  Fastpq.Security.CompiledVerifier.returned \
  Fastpq.Security.CompiledVerifier.toGame \
  Fastpq.Security.CompiledVerifier.accepted \
  Fastpq.Security.CompiledVerifier.context \
  Fastpq.Security.CompiledVerifier.classical_win \
  Fastpq.Security.CompiledVerifier.quantum_event \
  Fastpq.Security.CompiledVerifier.observed \
  Fastpq.Security.CompiledVerifier.byte_control \
  Fastpq.Security.CompiledVerifier.query_control
replay_roots Fastpq.Security.ObserverRouting \
  Fastpq.Security.Observer.Route.onto \
  Fastpq.Security.Observer.Route.restore \
  Fastpq.Security.Observer.propagate \
  Fastpq.Security.Observer.endpoint \
  Fastpq.Security.Observer.Connected.check \
  Fastpq.Security.Observer.routed
replay_roots Fastpq.Security.Implementation \
  Fastpq.Security.NoritoScope.atomic_exact \
  Fastpq.Security.NoritoScope.remaining_exact \
  Fastpq.Security.NoritoScope.run_exact \
  Fastpq.Security.NoritoScope.walk_exact \
  Fastpq.Security.NoritoScope.defaults_exact \
  Fastpq.Security.NoritoScope.nested_exact \
  Fastpq.Security.NoritoScope.vector_usage \
  Fastpq.Security.NoritoScope.element_count \
  Fastpq.Security.NoritoScope.maximum_usage \
  Fastpq.Security.NoritoScope.finish_exact \
  Fastpq.Security.NoritoScope.compare_exact \
  Fastpq.Security.NoritoScope.canonical \
  Fastpq.Security.NoritoScope.decode_exact \
  Fastpq.Security.NoritoScope.budget \
  Fastpq.Security.NoritoScope.read_eq \
  Fastpq.Security.NoritoScope.decision \
  Fastpq.Security.NoritoScope.toGame \
  Fastpq.Security.NoritoScope.maximum_threshold \
  Fastpq.Security.StatementBinding.digest_bytes \
  Fastpq.Security.StatementBinding.statement_eq \
  Fastpq.Security.StatementBinding.context_bound \
  Fastpq.Security.StatementBinding.label_eq \
  Fastpq.Security.StatementVerifier.prepared \
  Fastpq.Security.StatementVerifier.envelope \
  Fastpq.Security.StatementVerifier.lookup \
  Fastpq.Security.StatementVerifier.projection \
  Fastpq.Security.StatementVerifier.context_limit \
  Fastpq.Security.StatementVerifier.same_source \
  Fastpq.Security.StatementVerifier.ood \
  Fastpq.Security.StatementVerifier.predicate \
  Fastpq.Security.StatementVerifier.classical_win \
  Fastpq.Security.StatementVerifier.quantum_event \
  Fastpq.Security.MirTranslation.correct \
  Fastpq.Security.MirTranslation.execute \
  Fastpq.Security.MirTranslation.bound_tree \
  Fastpq.Security.MirTranslation.bound_return \
  Fastpq.Security.MirTranslation.decode_return \
  Fastpq.Security.MirTranslation.wrappers \
  Fastpq.Security.MirTranslation.scopes \
  Fastpq.Security.MirTranslation.framing \
  Fastpq.Security.MirTranslation.header_exact \
  Fastpq.Security.MirTranslation.codec_eq \
  Fastpq.Security.MirTranslation.decode_frame \
  Fastpq.Security.MirTranslation.transcript_inputs \
  Fastpq.Security.MirTranslation.final_inputs \
  Fastpq.Security.MirTranslation.bound_inputs \
  Fastpq.Security.Implementation.route_eq \
  Fastpq.Security.Implementation.root_receipt \
  Fastpq.Security.Implementation.decision_eq \
  Fastpq.Security.Implementation.observe_eq \
  Fastpq.Security.Implementation.correspondence \
  Fastpq.Security.Implementation.toGame \
  Fastpq.Security.Implementation.classical_win \
  Fastpq.Security.Implementation.quantum_event \
  Fastpq.Security.Coherent.linear_matrix \
  Fastpq.Security.Coherent.commute \
  Fastpq.Security.Coherent.linear_swap \
  Fastpq.Security.Coherent.linear_read \
  Fastpq.Security.Coherent.restrict \
  Fastpq.Security.Coherent.Fits.steps \
  Fastpq.Security.Coherent.Fits.measure \
  Fastpq.Security.Coherent.born_event \
  Fastpq.Security.Coherent.Machine.switched \
  Fastpq.Security.Coherent.switched_score \
  Fastpq.Security.Coherent.simulated_score \
  Fastpq.Security.Coherent.measured_phase \
  Fastpq.Security.Coherent.Verified.consistent \
  Fastpq.Security.Coherent.one_request \
  Fastpq.Security.Coherent.good \
  Fastpq.Security.Coherent.sequential
replay_roots Fastpq.Security.NoritoScopeOrder \
  Fastpq.Security.NoritoScope.Order.charged \
  Fastpq.Security.NoritoScope.Order.refusal \
  Fastpq.Security.NoritoScope.Order.event_exact \
  Fastpq.Security.NoritoScope.Order.transpose \
  Fastpq.Security.NoritoScope.Order.rotated \
  Fastpq.Security.NoritoScope.Order.typed \
  Fastpq.Security.NoritoScope.Order.acceptance \
  Fastpq.Security.NoritoScope.Order.resumed
replay_roots Fastpq.Security.MirChecked \
  Fastpq.Security.MirTranslation.Extract.run_eq \
  Fastpq.Security.RustLib.question_eq \
  Fastpq.Security.RustLib.question_option \
  Fastpq.Security.RustLib.okOr_option \
  Fastpq.Security.RustLib.next_at \
  Fastpq.Security.RustLib.slots_exact \
  Fastpq.Security.RustLib.transfer_exact \
  Fastpq.Security.RustLib.operand_kind \
  Fastpq.Security.RustLib.wellTyped \
  Fastpq.Security.RustLib.projection \
  Fastpq.Security.RustLib.lowered \
  Fastpq.Security.RustLib.bound_return \
  Fastpq.Security.RustLib.bound_writes \
  Fastpq.Security.RustLib.verified_payload \
  Fastpq.Security.RustLib.retained \
  Fastpq.Security.RustLib.bound_observed \
  Fastpq.Security.RustLib.root_receipt \
  Fastpq.Security.RustLib.body_eq \
  Fastpq.Security.RustLib.original \
  Fastpq.Security.RustLib.correspondence \
  Fastpq.Security.RustLib.toGame \
  Fastpq.Security.MirChecked.projected \
  Fastpq.Security.MirChecked.operators \
  Fastpq.Security.MirChecked.verdict \
  Fastpq.Security.Native.payload \
  Fastpq.Security.Native.preflight \
  Fastpq.Security.Native.boundaries \
  Fastpq.Security.Native.Abi.allocation \
  Fastpq.Security.Native.Abi.schema \
  Fastpq.Security.Native.Abi.defaults \
  Fastpq.Security.Native.Abi.segmentLimits \
  Fastpq.Security.Native.Abi.facade \
  Fastpq.Security.Native.Abi.observer \
  Fastpq.Security.Native.Abi.returned_eq \
  Fastpq.Security.ConcreteAir.read_exact \
  Fastpq.Security.ConcreteAir.built \
  Fastpq.Security.ConcreteAir.maximum_exact \
  Fastpq.Security.ConcreteAir.phase_exact \
  Fastpq.Security.ConcreteAir.loaded \
  Fastpq.Security.ConcreteAir.register_exact \
  Fastpq.Security.ConcreteAir.slot_exact \
  Fastpq.Security.ConcreteAir.residues_exact \
  Fastpq.Security.ConcreteAir.predicate \
  Fastpq.Security.ObserverReal.Site.prepare_run \
  Fastpq.Security.ObserverReal.Wired.value \
  Fastpq.Security.ObserverReal.Connected.run \
  Fastpq.Security.ObserverReal.Verified.start \
  Fastpq.Security.ObserverReal.Verified.middle \
  Fastpq.Security.ObserverReal.Verified.consistent \
  Fastpq.Security.ObserverReal.one_request \
  Fastpq.Security.ObserverReal.sequential \
  Fastpq.Security.ObserverReal.Generated.sequential
replay_roots Fastpq.Security.ExecutionPath \
  Fastpq.Security.Codegen.image_eq \
  Fastpq.Security.Codegen.lowered \
  Fastpq.Security.Codegen.limits_exact \
  Fastpq.Security.Codegen.recover \
  Fastpq.Security.Codegen.call_return \
  Fastpq.Security.Codegen.returned \
  Fastpq.Security.Codegen.root_width \
  Fastpq.Security.Codegen.refinement \
  Fastpq.Security.Codegen.accepts_iff \
  Fastpq.Security.Codegen.toGame \
  Fastpq.Security.Codegen.mir_eq \
  Fastpq.Security.Codegen.translation \
  Fastpq.Security.Link.range \
  Fastpq.Security.Link.correct \
  Fastpq.Security.Link.slide \
  Fastpq.Security.Link.emitted \
  Fastpq.Security.Link.restored \
  Fastpq.Security.Link.edges \
  Fastpq.Security.Link.program_eq \
  Fastpq.Security.Link.trace \
  Fastpq.Security.Link.allocation \
  Fastpq.Security.Link.limits \
  Fastpq.Security.Runtime.charge_exact \
  Fastpq.Security.Runtime.success \
  Fastpq.Security.Runtime.paid \
  Fastpq.Security.Runtime.untouched \
  Fastpq.Security.Runtime.reserve_exact \
  Fastpq.Security.Runtime.fresh_mem \
  Fastpq.Security.Runtime.visible_mem \
  Fastpq.Security.Runtime.distinct \
  Fastpq.Security.Runtime.walk_exact \
  Fastpq.Security.Runtime.lookup_exact \
  Fastpq.Security.Runtime.indices_exact \
  Fastpq.Security.Runtime.layers_exact \
  Fastpq.Security.Runtime.layers_nodup \
  Fastpq.Security.Runtime.guard_exit \
  Fastpq.Security.Runtime.event_exact \
  Fastpq.Security.Runtime.run_exact \
  Fastpq.Security.Runtime.run_success \
  Fastpq.Security.Runtime.next_above \
  Fastpq.Security.Runtime.cell_exact \
  Fastpq.Security.Runtime.enter_exact \
  Fastpq.Security.Runtime.restored \
  Fastpq.Security.Runtime.nested_exact \
  Fastpq.Security.Runtime.acceptance \
  Fastpq.Security.Runtime.Vec.no_regrowth \
  Fastpq.Security.Runtime.Vec.two_fields \
  Fastpq.Security.Runtime.Vec.overflow \
  Fastpq.Security.Runtime.Vec.allocator_failure \
  Fastpq.Security.Runtime.Vec.execute_exact \
  Fastpq.Security.Runtime.Vec.vector_exact \
  Fastpq.Security.Runtime.Vec.requests_exact \
  Fastpq.Security.Runtime.Vec.restored \
  Fastpq.Security.Runtime.Vec.admission \
  Fastpq.Security.QuantityWords.plus_step \
  Fastpq.Security.QuantityWords.minus_step \
  Fastpq.Security.QuantityWords.add_exact \
  Fastpq.Security.QuantityWords.sub_exact \
  Fastpq.Security.QuantityWords.injective \
  Fastpq.Security.QuantityWords.comparison \
  Fastpq.Security.QuantityWords.debit \
  Fastpq.Security.QuantityWords.credit \
  Fastpq.Security.QuantityWords.boundaries \
  Fastpq.Security.EffectExecution.step_exact \
  Fastpq.Security.EffectExecution.valid \
  Fastpq.Security.EffectExecution.applied \
  Fastpq.Security.EffectExecution.conserved \
  Fastpq.Security.EffectExecution.self_transfer \
  Fastpq.Security.LedgerRows.oldImport \
  Fastpq.Security.LedgerRows.newImport \
  Fastpq.Security.LedgerRows.source \
  Fastpq.Security.LedgerRows.prior \
  Fastpq.Security.LedgerRows.target \
  Fastpq.Security.LedgerRows.startCarry \
  Fastpq.Security.LedgerRows.oldCarry \
  Fastpq.Security.LedgerRows.newCarry \
  Fastpq.Security.LedgerRows.siblingCarry \
  Fastpq.Security.LedgerRows.sparse \
  Fastpq.Security.LedgerRows.phases \
  Fastpq.Security.LedgerRows.physical \
  Fastpq.Security.LedgerRows.mask24 \
  Fastpq.Security.LedgerRows.mask25 \
  Fastpq.Security.LedgerRows.mask26 \
  Fastpq.Security.LedgerRows.mask27 \
  Fastpq.Security.LedgerRows.mask28 \
  Fastpq.Security.LedgerRows.leaves \
  Fastpq.Security.LedgerRows.initial \
  Fastpq.Security.LedgerRows.root_step \
  Fastpq.Security.LedgerRows.children_step \
  Fastpq.Security.LedgerRows.next_pair \
  Fastpq.Security.LedgerRows.prior_root \
  Fastpq.Security.LedgerRows.final_root \
  Fastpq.Security.LedgerRows.startAt \
  Fastpq.Security.LedgerRows.within \
  Fastpq.Security.LedgerRows.handoff \
  Fastpq.Security.LedgerRows.correspondence \
  Fastpq.Security.Link.displacement \
  Fastpq.Security.Link.all_fit \
  Fastpq.Security.Link.mir_eq \
  Fastpq.Security.Link.game_eq \
  Fastpq.Security.Link.decision_iff \
  Fastpq.Security.Link.storage_iff
replay_roots Fastpq.Security.AdmittedGame \
  Fastpq.Security.LedgerRows.witness_iff \
  Fastpq.Security.LedgerRows.all_runs \
  Fastpq.Security.Link.Live.relocation \
  Fastpq.Security.Link.Live.dispatch_eq \
  Fastpq.Security.Link.Live.run_eq \
  Fastpq.Security.Link.Live.trace_eq \
  Fastpq.Security.Link.Live.execute_eq \
  Fastpq.Security.Link.Live.returned \
  Fastpq.Security.Link.Live.accepts_eq \
  Fastpq.Security.Link.Live.mir_agreement \
  Fastpq.Security.Runtime.Atomic.trial_exact \
  Fastpq.Security.Runtime.Atomic.meter \
  Fastpq.Security.Runtime.Atomic.observe_exact \
  Fastpq.Security.Runtime.Atomic.step_exact \
  Fastpq.Security.Runtime.Atomic.run_exact \
  Fastpq.Security.Runtime.Atomic.replay_bounds \
  Fastpq.Security.Runtime.Atomic.bounded \
  Fastpq.Security.Runtime.Atomic.step_attribution \
  Fastpq.Security.Runtime.Atomic.attribution \
  Fastpq.Security.Runtime.Atomic.replay_admission \
  Fastpq.Security.Runtime.Atomic.admission \
  Fastpq.Security.Runtime.Atomic.contention \
  Fastpq.Security.TransferPolicy.held_iff \
  Fastpq.Security.TransferPolicy.free_iff \
  Fastpq.Security.TransferPolicy.check_iff \
  Fastpq.Security.TransferPolicy.private_custody \
  Fastpq.Security.TransferPolicy.owner \
  Fastpq.Security.TransferPolicy.outsider \
  Fastpq.Security.TransferPolicy.separate \
  Fastpq.Security.TransferPolicy.independent \
  Fastpq.Security.TransferAdmission.gate_iff \
  Fastpq.Security.TransferAdmission.ports \
  Fastpq.Security.TransferAdmission.every_witness \
  Fastpq.Security.TransferAdmission.pointwise \
  Fastpq.Security.TransferAdmission.self \
  Fastpq.Security.SourceAdmission.inventory_iff \
  Fastpq.Security.SourceAdmission.finalized_iff \
  Fastpq.Security.SourceAdmission.marked_iff \
  Fastpq.Security.SourceAdmission.data_space \
  Fastpq.Security.SourceAdmission.check_source_leaf_iff \
  Fastpq.Security.SourceAdmission.preflight_iff \
  Fastpq.Security.AdmittedGame.stop \
  Fastpq.Security.AdmittedGame.read \
  Fastpq.Security.AdmittedGame.measure
replay_roots Fastpq.Security.ReturnedPayment \
  Fastpq.Security.Link.LoadedImage.nonalias \
  Fastpq.Security.Link.LoadedImage.valid_base \
  Fastpq.Security.Link.LoadedImage.pc_valid \
  Fastpq.Security.Link.LoadedImage.little_endian \
  Fastpq.Security.Link.LoadedImage.read_byte \
  Fastpq.Security.Link.LoadedImage.fetch_word \
  Fastpq.Security.Link.LoadedImage.translated \
  Fastpq.Security.Link.LoadedImage.decoded \
  Fastpq.Security.Link.LoadedImage.symbol_valid \
  Fastpq.Security.Link.LoadedImage.every_call \
  Fastpq.Security.Link.LoadedImage.dispatch_eq \
  Fastpq.Security.Link.LoadedImage.entered \
  Fastpq.Security.Link.LoadedImage.instruction_eq \
  Fastpq.Security.Link.LoadedImage.run_eq \
  Fastpq.Security.Link.LoadedImage.trace_eq \
  Fastpq.Security.Link.LoadedImage.execute_eq \
  Fastpq.Security.Link.LoadedImage.returned \
  Fastpq.Security.Link.LoadedImage.accepts_eq \
  Fastpq.Security.Link.LoadedImage.mir_agreement \
  Fastpq.Security.Link.NativeLoading.indirect_eq \
  Fastpq.Security.Link.NativeLoading.imported_counts \
  Fastpq.Security.Link.NativeLoading.cell_slide \
  Fastpq.Security.Link.NativeLoading.pointer_eq \
  Fastpq.Security.Link.NativeLoading.binder_eq \
  Fastpq.Security.Link.NativeLoading.request_eq \
  Fastpq.Security.Link.NativeLoading.resolve_eq \
  Fastpq.Security.Link.NativeLoading.stub_eq \
  Fastpq.Security.Link.NativeLoading.placement_zero \
  Fastpq.Security.Link.NativeLoading.imported \
  Fastpq.Security.Runtime.History.walk_unique \
  Fastpq.Security.Runtime.History.sequence_unique \
  Fastpq.Security.Runtime.History.project \
  Fastpq.Security.Runtime.History.totals \
  Fastpq.Security.Runtime.History.progress \
  Fastpq.Security.Runtime.History.refusal \
  Fastpq.Security.Runtime.History.split_totals \
  Fastpq.Security.Runtime.History.prefix_debits \
  Fastpq.Security.Runtime.History.serial_walk \
  Fastpq.Security.Runtime.History.serial_append \
  Fastpq.Security.Runtime.History.isolated \
  Fastpq.Security.Runtime.History.reserve_eq \
  Fastpq.Security.Runtime.History.sequence_eq \
  Fastpq.Security.Runtime.History.crossed_refusals \
  Fastpq.Security.Runtime.Storage.push_exact \
  Fastpq.Security.Runtime.Storage.slice_exact \
  Fastpq.Security.Runtime.Storage.fill_exact \
  Fastpq.Security.Runtime.Storage.reserved_fill \
  Fastpq.Security.Runtime.Storage.slot_bounds \
  Fastpq.Security.Runtime.Storage.raw_exact \
  Fastpq.Security.Runtime.Storage.release_exact \
  Fastpq.Security.Runtime.Storage.visit_exact \
  Fastpq.Security.Runtime.Storage.run_exact \
  Fastpq.Security.Runtime.Storage.refinement \
  Fastpq.Security.TransactionAuth.actor_eq \
  Fastpq.Security.TransactionAuth.external_eq \
  Fastpq.Security.TransactionAuth.charges_iff \
  Fastpq.Security.TransactionAuth.time_iff \
  Fastpq.Security.TransactionAuth.sequence_iff \
  Fastpq.Security.TransactionAuth.sequence_write \
  Fastpq.Security.TransactionAuth.replay_iff \
  Fastpq.Security.TransactionAuth.metadata_iff \
  Fastpq.Security.TransactionAuth.verify_iff \
  Fastpq.Security.TransactionAuth.canonical_iff \
  Fastpq.Security.TransactionAuth.check_iff \
  Fastpq.Security.TransactionAuth.signed_transfer \
  Fastpq.Security.TransactionAuth.same_intent \
  Fastpq.Security.EffectFrame.sequence_eq \
  Fastpq.Security.EffectFrame.roots_eq \
  Fastpq.Security.EffectFrame.payload_eq \
  Fastpq.Security.EffectFrame.batch_eq \
  Fastpq.Security.EffectFrame.segment_eq \
  Fastpq.Security.EffectFrame.selected \
  Fastpq.Security.EffectSelection.binding_iff \
  Fastpq.Security.EffectSelection.bounds \
  Fastpq.Security.EffectSelection.neighbors \
  Fastpq.Security.EffectSelection.same_context \
  Fastpq.Security.SourceManifest.located \
  Fastpq.Security.SourceManifest.increasing \
  Fastpq.Security.SourceManifest.build_iff \
  Fastpq.Security.SourceManifest.selected \
  Fastpq.Security.CapturedArchive.search_mem \
  Fastpq.Security.CapturedArchive.locate_index \
  Fastpq.Security.CapturedArchive.search_iff \
  Fastpq.Security.CapturedArchive.usize_eq \
  Fastpq.Security.CapturedArchive.entry_iff \
  Fastpq.Security.CapturedArchive.checked_iff \
  Fastpq.Security.CapturedArchive.verifyRows_eq \
  Fastpq.Security.CapturedArchive.admit_iff \
  Fastpq.Security.CapturedArchive.reuse_eq \
  Fastpq.Security.CapturedArchive.checked_original \
  Fastpq.Security.CapturedArchive.admit_ordered_iff \
  Fastpq.Security.CapturedArchive.check_iff \
  Fastpq.Security.CapturedArchive.check_spec \
  Fastpq.Security.CapturedArchive.check_all \
  Fastpq.Security.CapturedWire.fits_iff \
  Fastpq.Security.CapturedWire.delta_scan_iff \
  Fastpq.Security.CapturedWire.scan_iff \
  Fastpq.Security.CapturedWire.preflight_iff \
  Fastpq.Security.CapturedWire.ordered_keys \
  Fastpq.Security.CapturedWire.recheck_iff \
  Fastpq.Security.CapturedWire.ascending_iff \
  Fastpq.Security.CapturedWire.family_iff \
  Fastpq.Security.CapturedWire.cache_valid \
  Fastpq.Security.CapturedWire.verify_for_iff \
  Fastpq.Security.CapturedWire.binding_iff \
  Fastpq.Security.CapturedWire.check_iff \
  Fastpq.Security.CapturedWire.certified \
  Fastpq.Security.AuthenticatedExecution.prepared_iff \
  Fastpq.Security.AuthenticatedExecution.origin \
  Fastpq.Security.AuthenticatedExecution.authenticated \
  Fastpq.Security.AuthenticatedExecution.reject_replay \
  Fastpq.Security.AuthenticatedExecution.every_witness \
  Fastpq.Security.AuthenticatedExecution.pointwise \
  Fastpq.Security.AuthenticatedExecution.same_segment \
  Fastpq.Security.NativeAdmission.advance_eq \
  Fastpq.Security.NativeAdmission.walk_iff \
  Fastpq.Security.NativeAdmission.stop \
  Fastpq.Security.NativeAdmission.reserve_iff \
  Fastpq.Security.NativeAdmission.decision_iff \
  Fastpq.Security.NativeAdmission.loaded \
  Fastpq.Security.SignedWire.signature_eq \
  Fastpq.Security.SignedWire.project_encode \
  Fastpq.Security.SignedWire.decode_iff \
  Fastpq.Security.SignedWire.unique \
  Fastpq.Security.SignedWire.read_iff \
  Fastpq.Security.SignedWire.signed_call \
  Fastpq.Security.SignedWire.every_witness \
  Fastpq.Security.SignedWire.pointwise \
  Fastpq.Security.Link.RelocationBytes.object_layout \
  Fastpq.Security.Link.RelocationBytes.bundle_extent \
  Fastpq.Security.Link.RelocationBytes.bundle_layout \
  Fastpq.Security.Link.RelocationBytes.decoded_eq \
  Fastpq.Security.Link.RelocationBytes.br26_iff \
  Fastpq.Security.Link.RelocationBytes.assembled_eq \
  Fastpq.Security.Link.RelocationBytes.every_record \
  Fastpq.Security.Link.RelocationBytes.imported_record \
  Fastpq.Security.Link.SymbolNames.read_name_iff \
  Fastpq.Security.Link.SymbolNames.name_agreement \
  Fastpq.Security.Link.SymbolNames.resolved_name \
  Fastpq.Security.Link.SymbolNames.owner_name \
  Fastpq.Security.Link.SymbolNames.called_name \
  Fastpq.Security.NestedRuntime.append \
  Fastpq.Security.NestedRuntime.children_exact \
  Fastpq.Security.NestedRuntime.visit_iff \
  Fastpq.Security.NestedRuntime.jobs_exact \
  Fastpq.Security.NestedRuntime.middle_iff \
  Fastpq.Security.NestedRuntime.requests_eq \
  Fastpq.Security.NestedRuntime.decode_iff \
  Fastpq.Security.NestedRuntime.reserve_iff \
  Fastpq.Security.NestedRuntime.owner_count \
  Fastpq.Security.NestedRuntime.failure \
  Fastpq.Security.NestedRuntime.cleanup \
  Fastpq.Security.NestedRuntime.parent_failure \
  Fastpq.Security.NestedRuntime.success \
  Fastpq.Security.NestedRuntime.restored \
  Fastpq.Security.NestedRuntime.admission \
  Fastpq.Security.NestedRuntime.sibling_refusal \
  Fastpq.Security.NestedRuntime.final_refusal \
  Fastpq.Security.CompactFields.width \
  Fastpq.Security.CompactFields.little_write \
  Fastpq.Security.CompactFields.write_little \
  Fastpq.Security.CompactFields.fixed_iff \
  Fastpq.Security.CompactFields.project_pack \
  Fastpq.Security.CompactFields.count_le \
  Fastpq.Security.CompactFields.read_iff \
  Fastpq.Security.CompactFields.elements_iff \
  Fastpq.Security.CompactFields.one_iff \
  Fastpq.Security.CompactFields.positive_iff \
  Fastpq.Security.CompactFields.optional_none \
  Fastpq.Security.CompactFields.optional_some \
  Fastpq.Security.TransferWire.written \
  Fastpq.Security.TransferWire.load \
  Fastpq.Security.TransferWire.enough \
  Fastpq.Security.TransferWire.extend \
  Fastpq.Security.TransferWire.split_append \
  Fastpq.Security.TransferWire.split_single \
  Fastpq.Security.TransferWire.untriple_eq \
  Fastpq.Security.TransferWire.fixed_eq \
  Fastpq.Security.TransferWire.read_account \
  Fastpq.Security.TransferWire.unpair_eq \
  Fastpq.Security.TransferWire.read_definition \
  Fastpq.Security.TransferWire.assetDefinition_iff \
  Fastpq.Security.TransferWire.decimal_bound \
  Fastpq.Security.TransferWire.read_decimal \
  Fastpq.Security.TransferWire.quantity_iff \
  Fastpq.Security.TransferWire.read_scope \
  Fastpq.Security.TransferWire.read_transfer \
  Fastpq.Security.TransferWire.read_box \
  Fastpq.Security.TransferWire.read_instruction \
  Fastpq.Security.TransferWire.read_executable \
  Fastpq.Security.TransferWire.extract_encode \
  Fastpq.Security.TransferWire.decode_iff \
  Fastpq.Security.TransferWire.encode_eq \
  Fastpq.Security.TransferWire.scale_ge \
  Fastpq.Security.TransferWire.width_le \
  Fastpq.Security.TransferWire.decimal_eq \
  Fastpq.Security.TransferWire.project_eq \
  Fastpq.Security.TransferWire.unique \
  Fastpq.Security.FeeWire.limit_eq \
  Fastpq.Security.FeeWire.limits_eq \
  Fastpq.Security.FeeWire.decode_iff \
  Fastpq.Security.FeeWire.unique \
  Fastpq.Security.ReplayFields.lower \
  Fastpq.Security.ReplayFields.accumulate_iff \
  Fastpq.Security.ReplayFields.unsigned_iff \
  Fastpq.Security.ReplayFields.number_iff \
  Fastpq.Security.ReplayFields.parse_iff \
  Fastpq.Security.ReplayFields.unique \
  Fastpq.Security.PayloadWire.parse_iff \
  Fastpq.Security.PayloadWire.decode_iff \
  Fastpq.Security.PayloadWire.fields \
  Fastpq.Security.PayloadWire.project_eq \
  Fastpq.Security.PayloadWire.unique \
  Fastpq.Security.PayloadWire.reencode \
  Fastpq.Security.Payment.frame_iff \
  Fastpq.Security.Payment.numeric \
  Fastpq.Security.Payment.independent \
  Fastpq.Security.Payment.writer_eq \
  Fastpq.Security.Payment.message \
  Fastpq.Security.Payment.every_witness \
  Fastpq.Security.Payment.pointwise \
  Fastpq.Security.Payment.completed_iff \
  Fastpq.Security.Link.TextLink.sparse_iff \
  Fastpq.Security.Link.TextLink.valid_iff \
  Fastpq.Security.Link.TextLink.disjoint \
  Fastpq.Security.Link.TextLink.link_ok \
  Fastpq.Security.Link.TextLink.preserved \
  Fastpq.Security.Link.TextLink.patch_byte \
  Fastpq.Security.Link.TextLink.patch_correct \
  Fastpq.Security.Link.TextLink.materialized \
  Fastpq.Security.Link.TextLink.capture_unique \
  Fastpq.Security.Link.TextLink.owner_resolved \
  Fastpq.Security.Link.TextLink.selected_valid \
  Fastpq.Security.Link.TextLink.output_words \
  Fastpq.Security.Link.TextLink.selected_words \
  Fastpq.Security.Link.TextLink.selected_eq \
  Fastpq.Security.Link.TextLink.selected_complete \
  Fastpq.Security.Link.TextLink.coverage \
  Fastpq.Security.Link.TextLink.order_independent \
  Fastpq.Security.Link.TextLink.same_window \
  Fastpq.Security.BodyDecoder.displacement \
  Fastpq.Security.BodyDecoder.shifted \
  Fastpq.Security.BodyImage.closure_scan \
  Fastpq.Security.BodyImage.decoded_scan \
  Fastpq.Security.BodyImage.bound_scan \
  Fastpq.Security.BodyMachine.correct \
  Fastpq.Security.BodyMachine.closure_tree \
  Fastpq.Security.BodyMachine.decoded_tree \
  Fastpq.Security.BodyMachine.bound_tree_checked \
  Fastpq.Security.BodyDecision.closure_match \
  Fastpq.Security.BodyDecision.decoded_match \
  Fastpq.Security.BodyDecision.counters \
  Fastpq.Security.BodyDecision.bound_branch \
  Fastpq.Security.BodyDecision.bound_match \
  Fastpq.Security.BodyDecision.bound_success \
  Fastpq.Security.BodyDecision.carry \
  Fastpq.Security.BodyDecision.fits_iff \
  Fastpq.Security.BodyDecision.measured \
  Fastpq.Security.BodyRoute.route_eq \
  Fastpq.Security.BodyRoute.body_eq \
  Fastpq.Security.BodyRoute.safe \
  Fastpq.Security.BodyRoute.output \
  Fastpq.Security.BodyRoute.returned \
  Fastpq.Security.BodyRoute.accepts_iff \
  Fastpq.Security.BodyRoute.mir_agreement \
  Fastpq.Security.BodyLink.extent \
  Fastpq.Security.BodyLink.locate_pc \
  Fastpq.Security.BodyLink.fetch_word \
  Fastpq.Security.BodyLink.all_checked \
  Fastpq.Security.BodyLink.every_call \
  Fastpq.Security.BodyLink.wrapper \
  Fastpq.Security.BodyLink.closure_to_decoded \
  Fastpq.Security.BodyLink.decoded_to_bound \
  Fastpq.Security.BodyLink.forward_chain \
  Fastpq.Security.ChildStorage.next_iff \
  Fastpq.Security.ChildStorage.walk_append \
  Fastpq.Security.ChildStorage.scan_iff \
  Fastpq.Security.ChildStorage.scan_success \
  Fastpq.Security.ChildStorage.scan_failure \
  Fastpq.Security.ChildStorage.inputs_exact \
  Fastpq.Security.ChildStorage.vector_eq \
  Fastpq.Security.ChildStorage.prepare_iff \
  Fastpq.Security.ChildStorage.planned \
  Fastpq.Security.ChildStorage.typed_eq \
  Fastpq.Security.ChildStorage.run_iff \
  Fastpq.Security.ChildStorage.spans_freed \
  Fastpq.Security.ChildStorage.closed \
  Fastpq.Security.ChildStorage.first_none \
  Fastpq.Security.ChildStorage.visitor_failure \
  Fastpq.Security.ChildStorage.destination \
  Fastpq.Security.ChildStorage.series_iff \
  Fastpq.Security.ChildStorage.visit_iff \
  Fastpq.Security.ChildStorage.rounds_iff \
  Fastpq.Security.ChildStorage.schedule \
  Fastpq.Security.ChildStorage.decode_iff \
  Fastpq.Security.ChildStorage.reserve_iff \
  Fastpq.Security.ChildStorage.first_failure \
  Fastpq.Security.ChildStorage.child_failure \
  Fastpq.Security.ChildStorage.refused_width \
  Fastpq.Security.ChildStorage.refused_extent \
  Fastpq.Security.ChildStorage.refused_output \
  Fastpq.Security.ChildStorage.refused_value \
  Fastpq.Security.RuntimeLayout.geometry \
  Fastpq.Security.RuntimeLayout.native_eq \
  Fastpq.Security.RuntimeLayout.level \
  Fastpq.Security.RuntimeLayout.frontier \
  Fastpq.Security.RuntimeLayout.slots \
  Fastpq.Security.RuntimeLayout.vector_amount \
  Fastpq.Security.RuntimeLayout.traces \
  Fastpq.Security.RuntimeLayout.backing_digest \
  Fastpq.Security.RuntimeLayout.backing_group \
  Fastpq.Security.RuntimeLayout.group_counts \
  Fastpq.Security.RuntimeLayout.round_bound \
  Fastpq.Security.RuntimeLayout.rounds_bound \
  Fastpq.Security.RuntimeLayout.requested_append \
  Fastpq.Security.RuntimeLayout.by_round \
  Fastpq.Security.RuntimeLayout.requests_bound \
  Fastpq.Security.RuntimeLayout.maximal \
  Fastpq.Security.RuntimeLayout.available_eq \
  Fastpq.Security.RuntimeLayout.reserve_iff \
  Fastpq.Security.RuntimeLayout.plan_fits \
  Fastpq.Security.RuntimeLayout.fits_bound \
  Fastpq.Security.RuntimeLayout.layout_fits \
  Fastpq.Security.RuntimeLayout.row_reaches_bound \
  Fastpq.Security.ValidationFee.observe_iff \
  Fastpq.Security.ValidationFee.nextCheck_iff \
  Fastpq.Security.ValidationFee.require_iff \
  Fastpq.Security.ValidationFee.every_iff \
  Fastpq.Security.ValidationFee.fits_iff \
  Fastpq.Security.ValidationFee.metered_wire \
  Fastpq.Security.ValidationFee.guard_some \
  Fastpq.Security.ValidationFee.quote_iff \
  Fastpq.Security.ValidationFee.fixed_schedule \
  Fastpq.Security.ValidationFee.gas_cases \
  Fastpq.Security.ValidationFee.active_iff \
  Fastpq.Security.ValidationFee.parliament_iff \
  Fastpq.Security.ValidationFee.assessment_iff \
  Fastpq.Security.ValidationFee.no_claim \
  Fastpq.Security.ValidationFee.currency_iff \
  Fastpq.Security.ValidationFee.signedLimit_iff \
  Fastpq.Security.ValidationFee.pipeline_iff \
  Fastpq.Security.ValidationFee.pipeline_none \
  Fastpq.Security.ValidationFee.reserve_iff \
  Fastpq.Security.ValidationFee.funded_iff \
  Fastpq.Security.ValidationFee.shared \
  Fastpq.Security.ValidationFee.insufficient \
  Fastpq.Security.ValidationFee.withValue_iff \
  Fastpq.Security.ValidationFee.signedGas_iff \
  Fastpq.Security.ValidationFee.checkFunds_iff \
  Fastpq.Security.ValidationFee.direct_component \
  Fastpq.Security.ValidationFee.reread_iff \
  Fastpq.Security.ValidationFee.evaluate_iff \
  Fastpq.Security.ValidationFee.admit_iff \
  Fastpq.Security.ValidationFee.defer_registry \
  Fastpq.Security.ValidationFee.record_iff \
  Fastpq.Security.FundedPayment.link_iff \
  Fastpq.Security.FundedPayment.captured \
  Fastpq.Security.FundedPayment.signed_terms \
  Fastpq.Security.FundedPayment.custody \
  Fastpq.Security.FundedPayment.every_witness \
  Fastpq.Security.FundedPayment.pointwise \
  Fastpq.Security.NativePayment.completed_iff \
  Fastpq.Security.NativePayment.typed \
  Fastpq.Security.NativePayment.capacity \
  Fastpq.Security.NativePayment.allocation \
  Fastpq.Security.NativePayment.debit \
  Fastpq.Security.NativePayment.authorized \
  Fastpq.Security.PaymentOrigin.membership_iff \
  Fastpq.Security.PaymentOrigin.earlier_iff \
  Fastpq.Security.PaymentOrigin.append_iff \
  Fastpq.Security.PaymentOrigin.replace_iff \
  Fastpq.Security.PaymentOrigin.distinct_iff \
  Fastpq.Security.PaymentOrigin.batch_iff \
  Fastpq.Security.PaymentOrigin.check_iff \
  Fastpq.Security.PaymentOrigin.insert_other \
  Fastpq.Security.PaymentOrigin.latest_eq \
  Fastpq.Security.PaymentOrigin.latest_monotone \
  Fastpq.Security.PaymentOrigin.no_repeat \
  Fastpq.Security.PaymentOrigin.stage_iff \
  Fastpq.Security.PaymentOrigin.signed_row \
  Fastpq.Security.PaymentOrigin.committed_cut \
  Fastpq.Security.PaymentOrigin.facts \
  Fastpq.Security.PaymentOrigin.every_witness \
  Fastpq.Security.PaymentOrigin.pointwise \
  Fastpq.Security.ReturnBytes.has_append \
  Fastpq.Security.ReturnBytes.copied \
  Fastpq.Security.ReturnBytes.copy_frame \
  Fastpq.Security.ReturnBytes.frame \
  Fastpq.Security.ReturnBytes.work_unchanged \
  Fastpq.Security.ReturnBytes.width \
  Fastpq.Security.ReturnBytes.data_length \
  Fastpq.Security.ReturnBytes.assembled \
  Fastpq.Security.ReturnBytes.tagged \
  Fastpq.Security.ReturnBytes.result \
  Fastpq.Security.ReturnBytes.exact_bytes \
  Fastpq.Security.ReturnBytes.initialized \
  Fastpq.Security.ReturnBytes.ready \
  Fastpq.Security.ReturnBytes.checked_iff \
  Fastpq.Security.ReturnBytes.checked_run \
  Fastpq.Security.ReturnBytes.load_has \
  Fastpq.Security.ReturnBytes.words_exact \
  Fastpq.Security.ReturnBytes.packed_words \
  Fastpq.Security.ReturnBytes.recover \
  Fastpq.Security.ReturnBytes.stack_separated \
  Fastpq.Security.ReturnBytes.pointers \
  Fastpq.Security.ReturnWidth.scan_cons \
  Fastpq.Security.ReturnWidth.scan_count \
  Fastpq.Security.ReturnWidth.tally_bound \
  Fastpq.Security.ReturnWidth.folds_bound \
  Fastpq.Security.ReturnWidth.bounded \
  Fastpq.Security.ReturnWidth.wire \
  Fastpq.Security.ReturnWidth.frame \
  Fastpq.Security.ReturnWidth.decision \
  Fastpq.Security.ReturnWidth.returned \
  Fastpq.Security.BodyArguments.block_word \
  Fastpq.Security.BodyArguments.wrapper_args \
  Fastpq.Security.BodyArguments.preflight_args \
  Fastpq.Security.BodyArguments.decoder_args \
  Fastpq.Security.BodyArguments.decoded_args \
  Fastpq.Security.BodyArguments.binding_args \
  Fastpq.Security.BodyArguments.bound_args \
  Fastpq.Security.BodyArguments.prelude_slots \
  Fastpq.Security.BodyArguments.limits_copy \
  Fastpq.Security.BodyArguments.decoded_copy \
  Fastpq.Security.BodyArguments.result_pointers \
  Fastpq.Security.BodyArguments.return_args \
  Fastpq.Security.BodyArguments.forwarded \
  Fastpq.Security.ReportCode.proof_address \
  Fastpq.Security.ReportCode.terminal_count \
  Fastpq.Security.ReportCode.callees \
  Fastpq.Security.ReportCode.fetch \
  Fastpq.Security.ReportCode.code_at \
  Fastpq.Security.ReportCode.fetched \
  Fastpq.Security.ReportCode.overflows \
  Fastpq.Security.ReportMachine.trace_eq \
  Fastpq.Security.ReportExecution.executed \
  Fastpq.Security.ReportExecution.guarded \
  Fastpq.Security.ReportExecution.checked \
  Fastpq.Security.ReportExecution.unwrapped \
  Fastpq.Security.ReportExecution.outcome \
  Fastpq.Security.ReportExecution.returned \
  Fastpq.Security.ReportInputs.prelude_memory \
  Fastpq.Security.ReportInputs.Saved.keep \
  Fastpq.Security.ReportInputs.try_targets \
  Fastpq.Security.ReportInputs.producer_targets \
  Fastpq.Security.ReportInputs.branches \
  Fastpq.Security.ReportInputs.OkTag.resume \
  Fastpq.Security.ReportInputs.SuccessfulTry.word \
  Fastpq.Security.ReportInputs.spill_preserved \
  Fastpq.Security.ReportInputs.pair_words \
  Fastpq.Security.ReportInputs.first_counts \
  Fastpq.Security.ReportInputs.second_counts \
  Fastpq.Security.ReportInputs.pack_low \
  Fastpq.Security.ReportInputs.pack_high \
  Fastpq.Security.ReportInputs.valid_args \
  Fastpq.Security.ReportInputs.projected \
  Fastpq.Security.ReportInputs.initial_from_prelude \
  Fastpq.Security.ReportInputs.overlay_eq \
  Fastpq.Security.ReportInputs.overlay_trace \
  Fastpq.Security.ReportInputs.execute_live \
  Fastpq.Security.ReportInputs.execute_from_prelude \
  Fastpq.Security.ReportTry.fetched \
  Fastpq.Security.ReportTry.tag_ok \
  Fastpq.Security.ReportTry.tag_padding \
  Fastpq.Security.ReportTry.execute_ok \
  Fastpq.Security.ReportTry.unsuccessful \
  Fastpq.Security.ReportTry.inject_eq \
  Fastpq.Security.ReportTry.pair_success \
  Fastpq.Security.ReportTry.triple_success \
  Fastpq.Security.ReportTry.path_from_leaves \
  Fastpq.Security.ReportTry.report_from_leaves \
  Fastpq.Security.ReportMemory.placed \
  Fastpq.Security.ReportMemory.retained \
  Fastpq.Security.ReportMemory.sources \
  Fastpq.Security.ReportMemory.first_copy \
  Fastpq.Security.ReportMemory.second_copy \
  Fastpq.Security.ReportMemory.tag_access \
  Fastpq.Security.ReportMemory.replay_run \
  Fastpq.Security.ReportMemory.replay_checked \
  Fastpq.Security.ReportMemory.exact \
  Fastpq.Security.ReportMemory.unchanged \
  Fastpq.Security.ReportMemory.recover \
  Fastpq.Security.ReportMemory.granted \
  Fastpq.Security.ReportMemory.canonical_eq \
  Fastpq.Security.ReportMemory.trap \
  Fastpq.Security.ReportBounds.decoded \
  Fastpq.Security.ReportBounds.path \
  Fastpq.Security.ReportBounds.work \
  Fastpq.Security.ReportBounds.exact_report \
  Fastpq.Security.ReportBounds.widths \
  Fastpq.Security.ReportVerifier.routed_eq \
  Fastpq.Security.ReportVerifier.continuation \
  Fastpq.Security.ReportVerifier.slots_eq \
  Fastpq.Security.ReportVerifier.limited \
  Fastpq.Security.ReportVerifier.output \
  Fastpq.Security.ReportVerifier.accepts_eq \
  Fastpq.Security.ReportVerifier.mir_agreement \
  Fastpq.Security.ReportOperands.digest \
  Fastpq.Security.ReportOperands.narrow \
  Fastpq.Security.ReportOperands.exact_args \
  Fastpq.Security.ReportOperands.decision \
  Fastpq.Security.ReportPayment.live \
  Fastpq.Security.ReportPayment.from_leaves \
  Fastpq.Security.ReportPayment.result_eq \
  Fastpq.Security.ReportPayment.accepts_eq \
  Fastpq.Security.ReportPayment.authorized \
  Fastpq.Security.BlockReader.prepared \
  Fastpq.Security.BlockReader.exact_consumption \
  Fastpq.Security.BlockReader.aligned \
  Fastpq.Security.BlockReader.clean_map \
  Fastpq.Security.BlockReader.admission \
  Fastpq.Security.BlockReader.unique \
  Fastpq.Security.BlockReader.recovered \
  Fastpq.Security.BlockReader.payloadTime_iff \
  Fastpq.Security.BlockReader.covered_iff \
  Fastpq.Security.BlockReader.decode_iff \
  Fastpq.Security.BlockReader.mapped_at \
  Fastpq.Security.BlockReader.filtered_at \
  Fastpq.Security.BlockReader.prepared_at \
  Fastpq.Security.BlockReader.independent \
  Fastpq.Security.BlockReader.binding_iff \
  Fastpq.Security.BlockReader.ordinary_iff \
  Fastpq.Security.BlockReader.locate \
  Fastpq.Security.BlockReader.position \
  Fastpq.Security.BlockReader.promote \
  Fastpq.Security.BlockReader.every_witness \
  Fastpq.Security.BlockReader.pointwise \
  Fastpq.Security.CounterMachine.targets \
  Fastpq.Security.CounterMachine.overflow_edges \
  Fastpq.Security.CounterMachine.length_load \
  Fastpq.Security.CounterMachine.trace_eq \
  Fastpq.Security.CounterMachine.observed \
  Fastpq.Security.CounterExecution.parent_field \
  Fastpq.Security.CounterExecution.pair_spills \
  Fastpq.Security.CounterExecution.middle_trace \
  Fastpq.Security.CounterExecution.pair_trace \
  Fastpq.Security.CounterExecution.zeroed \
  Fastpq.Security.CounterExecution.increment_trace \
  Fastpq.Security.CounterExecution.layer_trace \
  Fastpq.Security.CounterExecution.triple_trace \
  Fastpq.Security.CounterWork.job_count \
  Fastpq.Security.CounterWork.planned_eq \
  Fastpq.Security.CounterWork.terminal_eq \
  Fastpq.Security.CounterWork.addition \
  Fastpq.Security.CounterWork.authenticated \
  Fastpq.Security.CounterWork.edges_eq \
  Fastpq.Security.CounterWork.edge_overflow \
  Fastpq.Security.CounterWork.round_eq \
  Fastpq.Security.CounterWalk.forwarded \
  Fastpq.Security.CounterWalk.run_eq \
  Fastpq.Security.CounterWalk.counted \
  Fastpq.Security.CounterReturn.source \
  Fastpq.Security.CounterReturn.plan_spill \
  Fastpq.Security.CounterReturn.preserved \
  Fastpq.Security.CounterReturn.carried \
  Fastpq.Security.CounterReturn.path \
  Fastpq.Security.ReportDrop.recipes \
  Fastpq.Security.ReportDrop.tape_iff \
  Fastpq.Security.ReportDrop.shared \
  Fastpq.Security.ReportDrop.consumed \
  Fastpq.Security.ReportDrop.free_iff \
  Fastpq.Security.ReportDrop.empty_iff \
  Fastpq.Security.ReportDrop.checked_free \
  Fastpq.Security.ReportDrop.no_double_free \
  Fastpq.Security.ReportDrop.unmapped \
  Fastpq.Security.ReportDrop.released \
  Fastpq.Security.ReportDrop.execute_frame \
  Fastpq.Security.ReportDrop.preserves \
  Fastpq.Security.ReportDrop.unowned_next \
  Fastpq.Security.ReportDrop.series_frame \
  Fastpq.Security.ReportDrop.bound_frame \
  Fastpq.Security.ReportDrop.return_preserved \
  Fastpq.Security.ReportDrop.concrete \
  Fastpq.Security.ReportDrop.wrong_capacity \
  Fastpq.Security.ReportExit.cleanup \
  Fastpq.Security.ReportExit.preserved \
  Fastpq.Security.ReportExit.prepared \
  Fastpq.Security.ReportExit.protected_range \
  Fastpq.Security.ReportExit.ready_keep \
  Fastpq.Security.ReportExit.restored \
  Fastpq.Security.ReportExit.exit_ok \
  Fastpq.Security.ReportExit.wrapper_path \
  Fastpq.Security.ReportExit.wrapper_events \
  Fastpq.Security.ReportExit.loaded_args \
  Fastpq.Security.ReportExit.returned \
  Fastpq.Security.ReportExit.after_return \
  Fastpq.Security.ReportExit.internal \
  Fastpq.Security.ReportExit.replay_exit \
  Fastpq.Security.ReportExit.stack_saves \
  Fastpq.Security.ReportExit.wrapper_slots \
  Fastpq.Security.ReportExit.with_drops_eq \
  Fastpq.Security.ReportExit.canonical_eq \
  Fastpq.Security.ReturnCleanup.load_eq \
  Fastpq.Security.ReturnCleanup.word_eq \
  Fastpq.Security.ReturnCleanup.same_call \
  Fastpq.Security.ReturnCleanup.next_inputs \
  Fastpq.Security.ReturnCleanup.mirror \
  Fastpq.Security.ReturnCleanup.mirror_series \
  Fastpq.Security.ReturnCleanup.series_eq \
  Fastpq.Security.ReturnCleanup.visible_range \
  Fastpq.Security.ReturnCleanup.overlay_agree \
  Fastpq.Security.ReturnCleanup.prepared_agree \
  Fastpq.Security.ReturnCleanup.report_agree \
  Fastpq.Security.ReturnCleanup.clean \
  Fastpq.Security.ReturnCleanup.stable \
  Fastpq.Security.ReturnCleanup.proceed_eq \
  Fastpq.Security.ReturnCleanup.replay_eq \
  Fastpq.Security.ReturnCleanup.off_stack \
  Fastpq.Security.ReturnCleanup.clear \
  Fastpq.Security.ReturnCleanup.inputs \
  Fastpq.Security.ReturnCleanup.initialized \
  Fastpq.Security.ReturnCleanup.rejected \
  Fastpq.Security.ReturnCleanup.run_eq \
  Fastpq.Security.ReturnCleanup.canonical_eq \
  Fastpq.Security.ReturnCleanup.wrong_capacity \
  Fastpq.Security.ReturnedPayment.fields \
  Fastpq.Security.ReturnedPayment.records \
  Fastpq.Security.ReturnedPayment.produced \
  Fastpq.Security.ReturnedPayment.finished \
  Fastpq.Security.ReturnedPayment.transferred \
  Fastpq.Security.ReturnedPayment.result_eq \
  Fastpq.Security.ReturnedPayment.accepts_eq \
  Fastpq.Security.ReturnedPayment.authorized
replay_roots CompiledBounds \
  Fastpq.Security.CompiledBounds.classical \
  Fastpq.Security.CompiledBounds.quantum \
  Fastpq.Security.CompiledBounds.coherent
replay_roots Linked \
  Fastpq.Security.Linked.classical \
  Fastpq.Security.Linked.quantum \
  Fastpq.Security.Linked.coherent
replay_roots Machine \
  Fastpq.Security.Machine.classical \
  Fastpq.Security.Machine.quantum
replay_roots Authorized \
  Fastpq.Security.Authorized.classical \
  Fastpq.Security.Authorized.quantum
replay_roots Authenticated \
  Fastpq.Security.Authenticated.resource_event \
  Fastpq.Security.Authenticated.classical \
  Fastpq.Security.Authenticated.quantum
echo "Kernel replay of the exported Appendix C proofs passed"
