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
         Fastpq.Security.Payment)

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
replay_roots Fastpq.Security.Payment \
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
  Fastpq.Security.Payment.completed_iff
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
