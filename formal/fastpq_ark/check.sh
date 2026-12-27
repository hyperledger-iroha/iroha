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
         Fastpq.Security.MirChecked)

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
leanchecker -v CurveProof
leanchecker -v Verified
leanchecker -v CompiledBounds
leanchecker -v Linked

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
replay_roots CompiledBounds \
  Fastpq.Security.CompiledBounds.classical \
  Fastpq.Security.CompiledBounds.quantum \
  Fastpq.Security.CompiledBounds.coherent
replay_roots Linked \
  Fastpq.Security.Linked.classical \
  Fastpq.Security.Linked.quantum \
  Fastpq.Security.Linked.coherent
echo "Kernel replay of the exported Appendix C proofs passed"
