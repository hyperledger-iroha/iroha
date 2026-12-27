import Fastpq

/-! Print the statements and their inputs separately from the kernel
dependencies. The library root rejects any unapproved theorem axiom.
A theorem parameter does not appear in the output of #print axioms. -/

open Fastpq.Security

-- Interactive game, actual profile and the external coding theorem.
#print Compiled.Satisfiable
#print Agreement.Correlated
#check Agreement.small
#print axioms Agreement.small
#check Agreement.given_sets
#print Curve.Exact
#check Agreement.correlated
#check Agreement.profile_bounds
#check Agreement.reindex
#check Agreement.weighted
#print axioms Agreement.weighted
#print Compiled.Continuation
#print PointTree
#print Folds
#check Goldilocks.fixed
#check Goldilocks.period
#check Goldilocks.ood
#check Goldilocks.decoded_ood
#print axioms Goldilocks.decoded_ood
#check Compiled.false_air
#check Sampling.raw_soundness
#print Verifier.Profile
#check Verifier.interactive
#print axioms Verifier.interactive
#check FieldRealization.sizes
#check DeepColumns.batch_value
#check DeepGeometry.fold
#check DeepPaths.accepted
#check DeepFolds.folds
#check DeepIndexed.round_pinned
#print DeepIndexed.Strategy
#check Concrete.indexed
#print axioms Concrete.indexed

-- From authenticated frames to transcript recovery and oracle queries.
#print OracleStep.Semantics
#check OracleStep.opened
#check OracleStep.recovered
#check LeafReader.stable
#check DeepReader.initial_value
#check DeepReader.group
#check DeepReader.terminal_vector
#print axioms DeepReader.initial_value
#check DeepScript.continuation
#print DeepReplay.Accepts
#check DeepReplay.semantic
#check DeepClassical.receipt
#check DeepClassical.example_bound
#print axioms DeepClassical.example_bound
#check VerifierSchedule.accepted
#check WalkRefinement.accepted
#check FrontierCount.accepted
#print Verifier.Trace
#print Verifier.Classical
#check Verifier.classical
#check Verifier.classical_example
#print axioms Verifier.classical_example
#check XorQuery.xor_sign
#check XorQuery.layers
#print XorQuery.Reads
#print XorQuery.Partition
#print Verifier.Readout
#check Verifier.quantum
#check Verifier.quantum_example
#print axioms Verifier.quantum_example
#print Purified.Replay
#check Purified.replay_example
#print axioms Purified.replay_example

-- Algebraic simulator, conditional populations, and decoders.
#check compiledSimulation
#print axioms compiledSimulation
#check Retention.uniform
#check Retention.Disclosure.independent
#check Retention.Selection.witness
#print axioms Retention.Selection.witness
#check SimulatorLaw.query
#check SimulatorLaw.stream_failure
#check SimulatorLaw.stream_bound
#print axioms SimulatorLaw.stream_bound
#check ProverCoins.uniform
#check MaskLawSchedule.counts
#check MaskLawSchedule.scores
#print MaskLawEndpoint.Request
#check MaskLawEndpoint.equal_of_common_abort
#print axioms MaskLawEndpoint.equal_of_common_abort
#check MaskLawEndpoint.advantage
#print axioms MaskLawEndpoint.advantage

-- Physical query and observation hypotheses used in the hybrid.
#print Hybrid.Edit
#print Sources.Case
#print Retention.Selection
#print ZeroKnowledge.Later
#check RawExperiment.Reads.bound
#print Attempt.Projection
#print ZeroKnowledge.Branch
#check ZeroKnowledge.Branch.ood
#print ZeroKnowledge.Endpoints
#print ZeroKnowledge.Switch
#check ZeroKnowledge.sequential
#print axioms ZeroKnowledge.sequential
#check ZeroKnowledge.one_request
#print axioms ZeroKnowledge.one_request

-- Source translations, concrete arithmetic and the raw experiment.
#check DecoderRefinement.correspondence
#print axioms DecoderRefinement.correspondence
#check DecoderRefinement.from_bytes
#print axioms DecoderRefinement.from_bytes
#check DecoderRefinement.to_bytes
#print axioms DecoderRefinement.to_bytes
#check DecoderRefinement.on_tapes
#print axioms DecoderRefinement.on_tapes
#check DecoderRefinement.positions_eq
#print axioms DecoderRefinement.positions_eq
#check DecoderRefinement.slot_unique
#print axioms DecoderRefinement.slot_unique
#print axioms VerifierSchedule.accepted
#print axioms WalkRefinement.accepted
#check Concrete.interactive
#print axioms Concrete.interactive
#check Concrete.simulation
#print axioms Concrete.simulation
#check Concrete.scheduled_example
#print axioms Concrete.scheduled_example
#check Concrete.circuit_example
#print axioms Concrete.circuit_example
#check RawExperiment.failure
#print axioms RawExperiment.failure
#print axioms RawExperiment.Reads.bound
#check RawExperiment.sequential
#print axioms RawExperiment.sequential
#check RawExperiment.one_request
#print axioms RawExperiment.one_request
#print RawExperiment.Hidden
#print RawExperiment.Patch
#print RawExperiment.Switch

-- Actual call counts, recovered paths and adjacent experiments.
#check VerifierLog.authenticated
#print axioms VerifierLog.authenticated
#check VerifierLog.opened
#print axioms VerifierLog.opened
#check VerifierLog.count
#print axioms VerifierLog.count
#check VerifierLog.budget
#print axioms VerifierLog.budget
#check VerifierLog.replay
#print axioms VerifierLog.replay
#check VerifierLog.quantum_example
#print axioms VerifierLog.quantum_example
#check RawSwap.Gate.sparse
#print axioms RawSwap.Gate.sparse
#check RawTargets.Batch.prior_support
#print axioms RawTargets.Batch.prior_support
#check RawSequence.one_request
#print axioms RawSequence.one_request
#print VerifierLog.Recorded
#print RawSequence.Consistent
#check RawSequence.sequential
#print axioms RawSequence.sequential

-- From verifier calls and decoded leaves to the accepted event.
#print DeepEndToEnd.Logged
#print DeepLog.Inputs
#print DeepGroupLog.Decoded
#print DeepEndToEnd.BoundLog
#print ReceiptGame.Host
#print RawExecution.Cut
#print RawExecution.Realizes
#check MerkleExecution.schedule_ok
#print axioms MerkleExecution.schedule_ok
#check MerkleExecution.worker_level
#print axioms MerkleExecution.worker_level
#check MerkleExecution.permutation
#print axioms MerkleExecution.permutation
#check MerkleExecution.budget
#print axioms MerkleExecution.budget
#check DeepDraws.of_accepted
#print axioms DeepDraws.of_accepted
#check DeepTerminal.check_iff
#print axioms DeepTerminal.check_iff
#check DeepReceipt.replay
#print axioms DeepReceipt.replay
#check DeepEndToEnd.replay
#print axioms DeepEndToEnd.replay
#check DeepEndToEnd.quantum
#print axioms DeepEndToEnd.quantum
#check ReceiptGame.legal
#print axioms ReceiptGame.legal
#check ReceiptGame.example_bound
#print axioms ReceiptGame.example_bound
#check RawExecution.Partition.batch_average
#print axioms RawExecution.Partition.batch_average
#check RawExecution.Realizes.consistent
#print axioms RawExecution.Realizes.consistent
#check RawExecution.one_request
#print axioms RawExecution.one_request
#check RawExecution.sequential
#print axioms RawExecution.sequential
#print DeepEndToEnd.Corresponds
#print AdaptiveReplies.Public
#print AdaptiveReplies.Certified
#check DeepInputs.committed
#print axioms DeepInputs.committed
#check DeepFrames.transfer
#print axioms DeepFrames.transfer
#check DeepLog.recover
#print axioms DeepLog.recover
#check DeepGroupLog.groups
#print axioms DeepGroupLog.groups
#check DeepEndToEnd.classical_example
#print axioms DeepEndToEnd.classical_example
#check RawExecution.Partition.read_average
#print axioms RawExecution.Partition.read_average
#check RawExecution.Partition.rawReadRows
#print axioms RawExecution.Partition.rawReadRows
#check RequestIteration.composed_map
#print axioms RequestIteration.composed_map
#check AdaptiveReplies.one_request
#print axioms AdaptiveReplies.one_request
#check AdaptiveReplies.sequential
#print axioms AdaptiveReplies.sequential
#check AdaptiveReplies.example_bound
#print axioms AdaptiveReplies.example_bound

-- Canonical field encodings and the last verifier checks.
#print DeepWire.Data
#print DeepWire.Layer
#check TerminalSource.folded
#print axioms TerminalSource.folded
#check TerminalSource.loop_eq
#print axioms TerminalSource.loop_eq
#check TerminalSource.check_eq
#print axioms TerminalSource.check_eq
#check TerminalSource.degree
#print axioms TerminalSource.degree
#check TerminalSource.affine
#print axioms TerminalSource.affine
#check DeepPayload.Codec.roundtrip
#print axioms DeepPayload.Codec.roundtrip
#check DeepPayload.Codec.exact
#print axioms DeepPayload.Codec.exact
#check DeepPayload.widths
#print axioms DeepPayload.widths
#check DeepOOD.callback
#print axioms DeepOOD.callback
#check DeepOOD.points
#print axioms DeepOOD.points
#check DeepWire.layer
#print axioms DeepWire.layer
#check DeepWire.inputs
#print axioms DeepWire.inputs
#check DeepWire.unique
#print axioms DeepWire.unique
#check DeepWire.logged
#print axioms DeepWire.logged

-- Bounds for arbitrary continuations from Boolean decisions.
#print AdaptiveReplies.Tested
#check BooleanTests.maximize
#print axioms BooleanTests.maximize
#check BooleanTests.bound
#print axioms BooleanTests.bound
#check AdaptiveReplies.local_test
#print axioms AdaptiveReplies.local_test
#check AdaptiveReplies.tested_sequential
#print axioms AdaptiveReplies.tested_sequential
#check AdaptiveReplies.tested_example
#print axioms AdaptiveReplies.tested_example

-- Count only successful reports on the real side, allowing arbitrary aborts.
#print AdaptiveReplies.SuccessTests
#check AdaptiveReplies.success_le
#print axioms AdaptiveReplies.success_le
#check AdaptiveReplies.success_lower
#print axioms AdaptiveReplies.success_lower
#check AdaptiveReplies.success_bound
#print axioms AdaptiveReplies.success_bound
#check AdaptiveReplies.success_sequential
#print axioms AdaptiveReplies.success_sequential
#check DeepPayload.Codec.parse_iff
#print axioms DeepPayload.Codec.parse_iff
#check DeepPayload.Codec.Complete.accepted
#print axioms DeepPayload.Codec.Complete.accepted
#check DeepPayload.complete_base
#print axioms DeepPayload.complete_base
#check DeepPayload.complete_quartic
#print axioms DeepPayload.complete_quartic
#check DeepPayload.payloads
#print axioms DeepPayload.payloads

-- The reference frame fields and all serial and parallel verifier traces.
#print FrameBinding.labels
#print FrameBinding.Call.address
#print VerifierTrace.Input
#print VerifierTrace.attempt
#check FrameBinding.positions
#print axioms FrameBinding.positions
#check FrameBinding.frame_eq
#print axioms FrameBinding.frame_eq
#check FrameBinding.tape_bytes
#print axioms FrameBinding.tape_bytes
#check TraceCalls.exact
#print axioms TraceCalls.exact
#check VerifierTrace.complete
#print axioms VerifierTrace.complete
#check VerifierTrace.logged
#print axioms VerifierTrace.logged
#check VerifierTrace.classical
#print axioms VerifierTrace.classical

-- Variable consumption of one stream, including an unused continuation.
#print EntropyProgram.sample
#check EntropyProgram.dimensions
#print axioms EntropyProgram.dimensions
#check EntropyProgram.indexing
#print axioms EntropyProgram.indexing
#check EntropyProgram.draw_eq
#print axioms EntropyProgram.draw_eq
#check EntropyProgram.conditional
#print axioms EntropyProgram.conditional
#check EntropyProgram.joint
#print axioms EntropyProgram.joint
#check EntropyProgram.failure_probability
#print axioms EntropyProgram.failure_probability
#check EntropyProgram.scores
#print axioms EntropyProgram.scores

-- The local gate equations, sample layouts and report register.
#print RawOperations.Steps
#print RawOperations.Storage
#print RawOperations.Layout
#print RawOperations.Packed
#print RawOperations.LayoutCircuit
#print RawOperations.LayoutTests
#check RawOperations.Layout.uniform
#check RawOperations.Layout.read
#check RawOperations.xor_permutation
#print axioms RawOperations.xor_permutation
#check RawOperations.Lookup.changed
#print axioms RawOperations.Lookup.changed
#check RawOperations.Steps.run
#print axioms RawOperations.Steps.run
#check RawOperations.Storage.terminal
#print axioms RawOperations.Storage.terminal
#check RawOperations.layout_request
#print axioms RawOperations.layout_request
#check RawOperations.layout_sequential
#print axioms RawOperations.layout_sequential

-- Byte requests, decision, operator wiring and finite program compilation
#print ByteVerifier.Request
#print ByteVerifier.decideFrame
#print Observer.Verified
#check ByteVerifier.accepted
#check Observer.sequential
#print axioms VerifierPolicy.admission
#print axioms VerifierPolicy.portable
#print axioms NoritoProof.exact
#print axioms NoritoProof.unique
#print axioms NoritoProof.Codec.many_inverse
#print axioms ProofArrays.arrays
#print axioms ProofArrays.computed
#print axioms ProofArrays.stream_exact
#print axioms ProofArrays.plans_for
#print axioms VerifierDecision.exact_decision
#print axioms VerifierDecision.evidence
#print axioms ByteVerifier.characterization
#print axioms ByteVerifier.accepted
#print axioms ByteVerifier.equivalent
#print axioms Observer.Command.compact
#print axioms Observer.Route.run
#print axioms Observer.stored
#print axioms Observer.xor_basis
#print axioms Observer.blank_basis
#print axioms Observer.exchange_basis
#print axioms Observer.Query.frame
#print axioms Observer.BatchSite.frame
#print axioms Observer.Check.path
#print axioms Observer.Check.projector
#print axioms Observer.Check.steps
#print axioms Observer.tests
#print axioms Observer.sequential

-- Acceptance for all allowed callback orders and a fixed classical record.
#print RawOperations.RecordedCircuit
#print RawOperations.Projector
#print RawOperations.RecordedTests
#check VerifierTrace.installed
#print axioms VerifierTrace.installed
#check VerifierTrace.coverage
#print axioms VerifierTrace.coverage
#check VerifierTrace.cost
#print axioms VerifierTrace.cost
#check VerifierTrace.initial_value
#print axioms VerifierTrace.initial_value
#check RawOperations.Projector.ofColumns
#print axioms RawOperations.Projector.ofColumns
#check RawOperations.Projector.measure
#print axioms RawOperations.Projector.measure
#check RawOperations.Projector.observe
#print axioms RawOperations.Projector.observe
#check RawOperations.Projector.steps
#print axioms RawOperations.Projector.steps
#check RawOperations.RecordedTests.layoutTests
#print axioms RawOperations.RecordedTests.layoutTests

-- Verifier normal returns and public work reports
#print CompiledVerifier.body
#check CompiledVerifier.toGame
#check CompiledVerifier.accepted
#print axioms VerifierReport.tally_exact
#print axioms VerifierReport.count
#print axioms VerifierReport.measured
#print axioms VerifierReport.unchanged
#print axioms CompiledVerifier.branches
#print axioms CompiledVerifier.decoded
#print axioms CompiledVerifier.bound
#print axioms CompiledVerifier.decision
#print axioms CompiledVerifier.returned
#print axioms CompiledVerifier.toGame
#print axioms CompiledVerifier.accepted
#check CompiledVerifier.context
#print axioms CompiledVerifier.context
#check CompiledVerifier.classical_win
#print axioms CompiledVerifier.classical_win
#check CompiledVerifier.quantum_event
#print axioms CompiledVerifier.quantum_event
#check CompiledVerifier.observed
#print axioms CompiledVerifier.observed
#check CompiledVerifier.byte_control
#print axioms CompiledVerifier.byte_control
#check CompiledVerifier.query_control
#print axioms CompiledVerifier.query_control

-- Recover intermediate wires from the endpoint encodings
#check Observer.Route.onto
#print axioms Observer.Route.onto
#check Observer.Route.restore
#print axioms Observer.Route.restore
#check Observer.propagate
#print axioms Observer.propagate
#check Observer.endpoint
#print axioms Observer.endpoint
#check Observer.Connected.check
#print axioms Observer.Connected.check
#check Observer.routed
#print axioms Observer.routed

-- NoritoScope
#check NoritoScope.atomic_exact
#print axioms NoritoScope.atomic_exact
#check NoritoScope.remaining_exact
#print axioms NoritoScope.remaining_exact
#check NoritoScope.run_exact
#print axioms NoritoScope.run_exact
#check NoritoScope.walk_exact
#print axioms NoritoScope.walk_exact
#check NoritoScope.defaults_exact
#print axioms NoritoScope.defaults_exact
#check NoritoScope.nested_exact
#print axioms NoritoScope.nested_exact
#check NoritoScope.vector_usage
#print axioms NoritoScope.vector_usage
#check NoritoScope.element_count
#print axioms NoritoScope.element_count
#check NoritoScope.maximum_usage
#print axioms NoritoScope.maximum_usage
#check NoritoScope.finish_exact
#print axioms NoritoScope.finish_exact
#check NoritoScope.compare_exact
#print axioms NoritoScope.compare_exact
#check NoritoScope.canonical
#print axioms NoritoScope.canonical
#check NoritoScope.decode_exact
#print axioms NoritoScope.decode_exact
#check NoritoScope.budget
#print axioms NoritoScope.budget
#check NoritoScope.read_eq
#print axioms NoritoScope.read_eq
#check NoritoScope.decision
#print axioms NoritoScope.decision
#check NoritoScope.toGame
#print axioms NoritoScope.toGame
#check NoritoScope.maximum_threshold
#print axioms NoritoScope.maximum_threshold

-- StatementBinding
#check StatementBinding.digest_bytes
#print axioms StatementBinding.digest_bytes
#check StatementBinding.statement_eq
#print axioms StatementBinding.statement_eq
#check StatementBinding.context_bound
#print axioms StatementBinding.context_bound
#check StatementBinding.label_eq
#print axioms StatementBinding.label_eq

-- StatementVerifier
#check StatementVerifier.prepared
#print axioms StatementVerifier.prepared
#check StatementVerifier.envelope
#print axioms StatementVerifier.envelope
#check StatementVerifier.lookup
#print axioms StatementVerifier.lookup
#check StatementVerifier.projection
#print axioms StatementVerifier.projection
#check StatementVerifier.context_limit
#print axioms StatementVerifier.context_limit
#check StatementVerifier.same_source
#print axioms StatementVerifier.same_source
#check StatementVerifier.ood
#print axioms StatementVerifier.ood
#check StatementVerifier.predicate
#print axioms StatementVerifier.predicate
#check StatementVerifier.classical_win
#print axioms StatementVerifier.classical_win
#check StatementVerifier.quantum_event
#print axioms StatementVerifier.quantum_event

-- MirTranslation
#check MirTranslation.correct
#print axioms MirTranslation.correct
#check MirTranslation.execute
#print axioms MirTranslation.execute
#check MirTranslation.bound_tree
#print axioms MirTranslation.bound_tree
#check MirTranslation.bound_return
#print axioms MirTranslation.bound_return
#check MirTranslation.decode_return
#print axioms MirTranslation.decode_return
#check MirTranslation.wrappers
#print axioms MirTranslation.wrappers
#check MirTranslation.scopes
#print axioms MirTranslation.scopes
#check MirTranslation.framing
#print axioms MirTranslation.framing
#check MirTranslation.header_exact
#print axioms MirTranslation.header_exact
#check MirTranslation.codec_eq
#print axioms MirTranslation.codec_eq
#check MirTranslation.decode_frame
#print axioms MirTranslation.decode_frame
#check MirTranslation.transcript_inputs
#print axioms MirTranslation.transcript_inputs
#check MirTranslation.final_inputs
#print axioms MirTranslation.final_inputs
#check MirTranslation.bound_inputs
#print axioms MirTranslation.bound_inputs

-- Implementation
#check Implementation.route_eq
#print axioms Implementation.route_eq
#check Implementation.root_receipt
#print axioms Implementation.root_receipt
#check Implementation.decision_eq
#print axioms Implementation.decision_eq
#check Implementation.observe_eq
#print axioms Implementation.observe_eq
#check Implementation.correspondence
#print axioms Implementation.correspondence
#check Implementation.toGame
#print axioms Implementation.toGame
#check Implementation.classical_win
#print axioms Implementation.classical_win
#check Implementation.quantum_event
#print axioms Implementation.quantum_event

-- Coherent
#check Coherent.linear_matrix
#print axioms Coherent.linear_matrix
#check Coherent.commute
#print axioms Coherent.commute
#check Coherent.linear_swap
#print axioms Coherent.linear_swap
#check Coherent.linear_read
#print axioms Coherent.linear_read
#check Coherent.restrict
#print axioms Coherent.restrict
#check Coherent.Fits.steps
#print axioms Coherent.Fits.steps
#check Coherent.Fits.measure
#print axioms Coherent.Fits.measure
#check Coherent.born_event
#print axioms Coherent.born_event
#check Coherent.Machine.switched
#print axioms Coherent.Machine.switched
#check Coherent.switched_score
#print axioms Coherent.switched_score
#check Coherent.simulated_score
#print axioms Coherent.simulated_score
#check Coherent.measured_phase
#print axioms Coherent.measured_phase
#check Coherent.Verified.consistent
#print axioms Coherent.Verified.consistent
#check Coherent.one_request
#print axioms Coherent.one_request
#check Coherent.good
#print axioms Coherent.good
#check Coherent.sequential
#print axioms Coherent.sequential

-- Event order, partial debits and canonical frame admission.
#check NoritoScope.Order.charged
#print axioms NoritoScope.Order.charged
#check NoritoScope.Order.refusal
#print axioms NoritoScope.Order.refusal
#check NoritoScope.Order.event_exact
#print axioms NoritoScope.Order.event_exact
#check NoritoScope.Order.transpose
#print axioms NoritoScope.Order.transpose
#check NoritoScope.Order.rotated
#print axioms NoritoScope.Order.rotated
#check NoritoScope.Order.typed
#print axioms NoritoScope.Order.typed
#check NoritoScope.Order.acceptance
#print axioms NoritoScope.Order.acceptance
#check NoritoScope.Order.resumed
#print axioms NoritoScope.Order.resumed

-- Captured instructions, library operators, native words, AIR and wire routes.
#check MirTranslation.Extract.run_eq
#print axioms MirTranslation.Extract.run_eq
#check RustLib.question_eq
#print axioms RustLib.question_eq
#check RustLib.question_option
#print axioms RustLib.question_option
#check RustLib.okOr_option
#print axioms RustLib.okOr_option
#check RustLib.next_at
#print axioms RustLib.next_at
#check RustLib.slots_exact
#print axioms RustLib.slots_exact
#check RustLib.transfer_exact
#print axioms RustLib.transfer_exact
#check RustLib.operand_kind
#print axioms RustLib.operand_kind
#check RustLib.wellTyped
#print axioms RustLib.wellTyped
#check RustLib.projection
#print axioms RustLib.projection
#check RustLib.lowered
#print axioms RustLib.lowered
#check RustLib.bound_return
#print axioms RustLib.bound_return
#check RustLib.bound_writes
#print axioms RustLib.bound_writes
#check RustLib.verified_payload
#print axioms RustLib.verified_payload
#check RustLib.retained
#print axioms RustLib.retained
#check RustLib.bound_observed
#print axioms RustLib.bound_observed
#check RustLib.root_receipt
#print axioms RustLib.root_receipt
#check RustLib.body_eq
#print axioms RustLib.body_eq
#check RustLib.original
#print axioms RustLib.original
#check RustLib.correspondence
#print axioms RustLib.correspondence
#check RustLib.toGame
#print axioms RustLib.toGame
#check MirChecked.projected
#print axioms MirChecked.projected
#check MirChecked.operators
#print axioms MirChecked.operators
#check MirChecked.verdict
#print axioms MirChecked.verdict
#check Native.payload
#print axioms Native.payload
#check Native.preflight
#print axioms Native.preflight
#check Native.boundaries
#print axioms Native.boundaries
#check Native.Abi.allocation
#print axioms Native.Abi.allocation
#check Native.Abi.schema
#print axioms Native.Abi.schema
#check Native.Abi.defaults
#print axioms Native.Abi.defaults
#check Native.Abi.segmentLimits
#print axioms Native.Abi.segmentLimits
#check Native.Abi.facade
#print axioms Native.Abi.facade
#check Native.Abi.observer
#print axioms Native.Abi.observer
#check Native.Abi.returned_eq
#print axioms Native.Abi.returned_eq
#check ConcreteAir.read_exact
#print axioms ConcreteAir.read_exact
#check ConcreteAir.built
#print axioms ConcreteAir.built
#check ConcreteAir.maximum_exact
#print axioms ConcreteAir.maximum_exact
#check ConcreteAir.phase_exact
#print axioms ConcreteAir.phase_exact
#check ConcreteAir.loaded
#print axioms ConcreteAir.loaded
#check ConcreteAir.register_exact
#print axioms ConcreteAir.register_exact
#check ConcreteAir.slot_exact
#print axioms ConcreteAir.slot_exact
#check ConcreteAir.residues_exact
#print axioms ConcreteAir.residues_exact
#check ConcreteAir.predicate
#print axioms ConcreteAir.predicate
#check ObserverReal.Site.prepare_run
#print axioms ObserverReal.Site.prepare_run
#check ObserverReal.Wired.value
#print axioms ObserverReal.Wired.value
#check ObserverReal.Connected.run
#print axioms ObserverReal.Connected.run
#check ObserverReal.Verified.start
#print axioms ObserverReal.Verified.start
#check ObserverReal.Verified.middle
#print axioms ObserverReal.Verified.middle
#check ObserverReal.Verified.consistent
#print axioms ObserverReal.Verified.consistent
#check ObserverReal.one_request
#print axioms ObserverReal.one_request
#check ObserverReal.sequential
#print axioms ObserverReal.sequential
#check ObserverReal.Generated.sequential
#print axioms ObserverReal.Generated.sequential

-- Machine code, linker, allocation and ledger correspondence.
#check Codegen.image_eq
#print axioms Codegen.image_eq
#check Codegen.lowered
#print axioms Codegen.lowered
#check Codegen.limits_exact
#print axioms Codegen.limits_exact
#check Codegen.recover
#print axioms Codegen.recover
#check Codegen.call_return
#print axioms Codegen.call_return
#check Codegen.returned
#print axioms Codegen.returned
#check Codegen.root_width
#print axioms Codegen.root_width
#check Codegen.refinement
#print axioms Codegen.refinement
#check Codegen.accepts_iff
#print axioms Codegen.accepts_iff
#check Codegen.toGame
#print axioms Codegen.toGame
#check Codegen.mir_eq
#print axioms Codegen.mir_eq
#check Codegen.translation
#print axioms Codegen.translation
#check Link.range
#print axioms Link.range
#check Link.correct
#print axioms Link.correct
#check Link.slide
#print axioms Link.slide
#check Link.emitted
#print axioms Link.emitted
#check Link.restored
#print axioms Link.restored
#check Link.edges
#print axioms Link.edges
#check Link.program_eq
#print axioms Link.program_eq
#check Link.trace
#print axioms Link.trace
#check Link.allocation
#print axioms Link.allocation
#check Link.limits
#print axioms Link.limits
#check Runtime.charge_exact
#print axioms Runtime.charge_exact
#check Runtime.success
#print axioms Runtime.success
#check Runtime.paid
#print axioms Runtime.paid
#check Runtime.untouched
#print axioms Runtime.untouched
#check Runtime.reserve_exact
#print axioms Runtime.reserve_exact
#check Runtime.fresh_mem
#print axioms Runtime.fresh_mem
#check Runtime.visible_mem
#print axioms Runtime.visible_mem
#check Runtime.distinct
#print axioms Runtime.distinct
#check Runtime.walk_exact
#print axioms Runtime.walk_exact
#check Runtime.lookup_exact
#print axioms Runtime.lookup_exact
#check Runtime.indices_exact
#print axioms Runtime.indices_exact
#check Runtime.layers_exact
#print axioms Runtime.layers_exact
#check Runtime.layers_nodup
#print axioms Runtime.layers_nodup
#check Runtime.guard_exit
#print axioms Runtime.guard_exit
#check Runtime.event_exact
#print axioms Runtime.event_exact
#check Runtime.run_exact
#print axioms Runtime.run_exact
#check Runtime.run_success
#print axioms Runtime.run_success
#check Runtime.next_above
#print axioms Runtime.next_above
#check Runtime.cell_exact
#print axioms Runtime.cell_exact
#check Runtime.enter_exact
#print axioms Runtime.enter_exact
#check Runtime.restored
#print axioms Runtime.restored
#check Runtime.nested_exact
#print axioms Runtime.nested_exact
#check Runtime.acceptance
#print axioms Runtime.acceptance
#check Runtime.Vec.no_regrowth
#print axioms Runtime.Vec.no_regrowth
#check Runtime.Vec.two_fields
#print axioms Runtime.Vec.two_fields
#check Runtime.Vec.overflow
#print axioms Runtime.Vec.overflow
#check Runtime.Vec.allocator_failure
#print axioms Runtime.Vec.allocator_failure
#check Runtime.Vec.execute_exact
#print axioms Runtime.Vec.execute_exact
#check Runtime.Vec.vector_exact
#print axioms Runtime.Vec.vector_exact
#check Runtime.Vec.requests_exact
#print axioms Runtime.Vec.requests_exact
#check Runtime.Vec.restored
#print axioms Runtime.Vec.restored
#check Runtime.Vec.admission
#print axioms Runtime.Vec.admission
#check QuantityWords.plus_step
#print axioms QuantityWords.plus_step
#check QuantityWords.minus_step
#print axioms QuantityWords.minus_step
#check QuantityWords.add_exact
#print axioms QuantityWords.add_exact
#check QuantityWords.sub_exact
#print axioms QuantityWords.sub_exact
#check QuantityWords.injective
#print axioms QuantityWords.injective
#check QuantityWords.comparison
#print axioms QuantityWords.comparison
#check QuantityWords.debit
#print axioms QuantityWords.debit
#check QuantityWords.credit
#print axioms QuantityWords.credit
#check QuantityWords.boundaries
#print axioms QuantityWords.boundaries
#check EffectExecution.step_exact
#print axioms EffectExecution.step_exact
#check EffectExecution.valid
#print axioms EffectExecution.valid
#check EffectExecution.applied
#print axioms EffectExecution.applied
#check EffectExecution.conserved
#print axioms EffectExecution.conserved
#check EffectExecution.self_transfer
#print axioms EffectExecution.self_transfer
#check LedgerRows.oldImport
#print axioms LedgerRows.oldImport
#check LedgerRows.newImport
#print axioms LedgerRows.newImport
#check LedgerRows.source
#print axioms LedgerRows.source
#check LedgerRows.prior
#print axioms LedgerRows.prior
#check LedgerRows.target
#print axioms LedgerRows.target
#check LedgerRows.startCarry
#print axioms LedgerRows.startCarry
#check LedgerRows.oldCarry
#print axioms LedgerRows.oldCarry
#check LedgerRows.newCarry
#print axioms LedgerRows.newCarry
#check LedgerRows.siblingCarry
#print axioms LedgerRows.siblingCarry
#check LedgerRows.sparse
#print axioms LedgerRows.sparse
#check LedgerRows.phases
#print axioms LedgerRows.phases
#check LedgerRows.physical
#print axioms LedgerRows.physical
#check LedgerRows.mask24
#print axioms LedgerRows.mask24
#check LedgerRows.mask25
#print axioms LedgerRows.mask25
#check LedgerRows.mask26
#print axioms LedgerRows.mask26
#check LedgerRows.mask27
#print axioms LedgerRows.mask27
#check LedgerRows.mask28
#print axioms LedgerRows.mask28
#check LedgerRows.leaves
#print axioms LedgerRows.leaves
#check LedgerRows.initial
#print axioms LedgerRows.initial
#check LedgerRows.root_step
#print axioms LedgerRows.root_step
#check LedgerRows.children_step
#print axioms LedgerRows.children_step
#check LedgerRows.next_pair
#print axioms LedgerRows.next_pair
#check LedgerRows.prior_root
#print axioms LedgerRows.prior_root
#check LedgerRows.final_root
#print axioms LedgerRows.final_root
#check LedgerRows.startAt
#print axioms LedgerRows.startAt
#check LedgerRows.within
#print axioms LedgerRows.within
#check LedgerRows.handoff
#print axioms LedgerRows.handoff
#check LedgerRows.correspondence
#print axioms LedgerRows.correspondence
#check Link.displacement
#print axioms Link.displacement
#check Link.all_fit
#print axioms Link.all_fit
#check Link.mir_eq
#print axioms Link.mir_eq
#check Link.game_eq
#print axioms Link.game_eq
#check Link.decision_iff
#print axioms Link.decision_iff
#check Link.storage_iff
#print axioms Link.storage_iff

-- Relocated execution, concurrent charges and independently admitted transfers.
#check LedgerRows.witness_iff
#print axioms LedgerRows.witness_iff
#check LedgerRows.all_runs
#print axioms LedgerRows.all_runs
#check Link.Live.relocation
#print axioms Link.Live.relocation
#check Link.Live.dispatch_eq
#print axioms Link.Live.dispatch_eq
#check Link.Live.run_eq
#print axioms Link.Live.run_eq
#check Link.Live.trace_eq
#print axioms Link.Live.trace_eq
#check Link.Live.execute_eq
#print axioms Link.Live.execute_eq
#check Link.Live.returned
#print axioms Link.Live.returned
#check Link.Live.accepts_eq
#print axioms Link.Live.accepts_eq
#check Link.Live.mir_agreement
#print axioms Link.Live.mir_agreement
#check Runtime.Atomic.trial_exact
#print axioms Runtime.Atomic.trial_exact
#check Runtime.Atomic.meter
#print axioms Runtime.Atomic.meter
#check Runtime.Atomic.observe_exact
#print axioms Runtime.Atomic.observe_exact
#check Runtime.Atomic.step_exact
#print axioms Runtime.Atomic.step_exact
#check Runtime.Atomic.run_exact
#print axioms Runtime.Atomic.run_exact
#check Runtime.Atomic.replay_bounds
#print axioms Runtime.Atomic.replay_bounds
#check Runtime.Atomic.bounded
#print axioms Runtime.Atomic.bounded
#check Runtime.Atomic.step_attribution
#print axioms Runtime.Atomic.step_attribution
#check Runtime.Atomic.attribution
#print axioms Runtime.Atomic.attribution
#check Runtime.Atomic.replay_admission
#print axioms Runtime.Atomic.replay_admission
#check Runtime.Atomic.admission
#print axioms Runtime.Atomic.admission
#check Runtime.Atomic.contention
#print axioms Runtime.Atomic.contention
#check TransferPolicy.held_iff
#print axioms TransferPolicy.held_iff
#check TransferPolicy.free_iff
#print axioms TransferPolicy.free_iff
#check TransferPolicy.check_iff
#print axioms TransferPolicy.check_iff
#check TransferPolicy.private_custody
#print axioms TransferPolicy.private_custody
#check TransferPolicy.owner
#print axioms TransferPolicy.owner
#check TransferPolicy.outsider
#print axioms TransferPolicy.outsider
#check TransferPolicy.separate
#print axioms TransferPolicy.separate
#check TransferPolicy.independent
#print axioms TransferPolicy.independent
#check TransferAdmission.gate_iff
#print axioms TransferAdmission.gate_iff
#check TransferAdmission.ports
#print axioms TransferAdmission.ports
#check TransferAdmission.every_witness
#print axioms TransferAdmission.every_witness
#check TransferAdmission.pointwise
#print axioms TransferAdmission.pointwise
#check TransferAdmission.self
#print axioms TransferAdmission.self
#check SourceAdmission.inventory_iff
#print axioms SourceAdmission.inventory_iff
#check SourceAdmission.finalized_iff
#print axioms SourceAdmission.finalized_iff
#check SourceAdmission.marked_iff
#print axioms SourceAdmission.marked_iff
#check SourceAdmission.data_space
#print axioms SourceAdmission.data_space
#check SourceAdmission.check_source_leaf_iff
#print axioms SourceAdmission.check_source_leaf_iff
#check SourceAdmission.preflight_iff
#print axioms SourceAdmission.preflight_iff
#check AdmittedGame.stop
#print axioms AdmittedGame.stop
#check AdmittedGame.read
#print axioms AdmittedGame.read
#check AdmittedGame.measure
#print axioms AdmittedGame.measure

-- Loaded calls, fallible field visits and signed effects in a frozen block.
#check Link.LoadedImage.nonalias
#print axioms Link.LoadedImage.nonalias
#check Link.LoadedImage.valid_base
#print axioms Link.LoadedImage.valid_base
#check Link.LoadedImage.pc_valid
#print axioms Link.LoadedImage.pc_valid
#check Link.LoadedImage.little_endian
#print axioms Link.LoadedImage.little_endian
#check Link.LoadedImage.read_byte
#print axioms Link.LoadedImage.read_byte
#check Link.LoadedImage.fetch_word
#print axioms Link.LoadedImage.fetch_word
#check Link.LoadedImage.translated
#print axioms Link.LoadedImage.translated
#check Link.LoadedImage.decoded
#print axioms Link.LoadedImage.decoded
#check Link.LoadedImage.symbol_valid
#print axioms Link.LoadedImage.symbol_valid
#check Link.LoadedImage.every_call
#print axioms Link.LoadedImage.every_call
#check Link.LoadedImage.dispatch_eq
#print axioms Link.LoadedImage.dispatch_eq
#check Link.LoadedImage.entered
#print axioms Link.LoadedImage.entered
#check Link.LoadedImage.instruction_eq
#print axioms Link.LoadedImage.instruction_eq
#check Link.LoadedImage.run_eq
#print axioms Link.LoadedImage.run_eq
#check Link.LoadedImage.trace_eq
#print axioms Link.LoadedImage.trace_eq
#check Link.LoadedImage.execute_eq
#print axioms Link.LoadedImage.execute_eq
#check Link.LoadedImage.returned
#print axioms Link.LoadedImage.returned
#check Link.LoadedImage.accepts_eq
#print axioms Link.LoadedImage.accepts_eq
#check Link.LoadedImage.mir_agreement
#print axioms Link.LoadedImage.mir_agreement
#check Link.NativeLoading.indirect_eq
#print axioms Link.NativeLoading.indirect_eq
#check Link.NativeLoading.imported_counts
#print axioms Link.NativeLoading.imported_counts
#check Link.NativeLoading.cell_slide
#print axioms Link.NativeLoading.cell_slide
#check Link.NativeLoading.pointer_eq
#print axioms Link.NativeLoading.pointer_eq
#check Link.NativeLoading.binder_eq
#print axioms Link.NativeLoading.binder_eq
#check Link.NativeLoading.request_eq
#print axioms Link.NativeLoading.request_eq
#check Link.NativeLoading.resolve_eq
#print axioms Link.NativeLoading.resolve_eq
#check Link.NativeLoading.stub_eq
#print axioms Link.NativeLoading.stub_eq
#check Link.NativeLoading.placement_zero
#print axioms Link.NativeLoading.placement_zero
#check Link.NativeLoading.imported
#print axioms Link.NativeLoading.imported
#check Runtime.History.walk_unique
#print axioms Runtime.History.walk_unique
#check Runtime.History.sequence_unique
#print axioms Runtime.History.sequence_unique
#check Runtime.History.project
#print axioms Runtime.History.project
#check Runtime.History.totals
#print axioms Runtime.History.totals
#check Runtime.History.progress
#print axioms Runtime.History.progress
#check Runtime.History.refusal
#print axioms Runtime.History.refusal
#check Runtime.History.split_totals
#print axioms Runtime.History.split_totals
#check Runtime.History.prefix_debits
#print axioms Runtime.History.prefix_debits
#check Runtime.History.serial_walk
#print axioms Runtime.History.serial_walk
#check Runtime.History.serial_append
#print axioms Runtime.History.serial_append
#check Runtime.History.isolated
#print axioms Runtime.History.isolated
#check Runtime.History.reserve_eq
#print axioms Runtime.History.reserve_eq
#check Runtime.History.sequence_eq
#print axioms Runtime.History.sequence_eq
#check Runtime.History.crossed_refusals
#print axioms Runtime.History.crossed_refusals
#check Runtime.Storage.push_exact
#print axioms Runtime.Storage.push_exact
#check Runtime.Storage.slice_exact
#print axioms Runtime.Storage.slice_exact
#check Runtime.Storage.fill_exact
#print axioms Runtime.Storage.fill_exact
#check Runtime.Storage.reserved_fill
#print axioms Runtime.Storage.reserved_fill
#check Runtime.Storage.slot_bounds
#print axioms Runtime.Storage.slot_bounds
#check Runtime.Storage.raw_exact
#print axioms Runtime.Storage.raw_exact
#check Runtime.Storage.release_exact
#print axioms Runtime.Storage.release_exact
#check Runtime.Storage.visit_exact
#print axioms Runtime.Storage.visit_exact
#check Runtime.Storage.run_exact
#print axioms Runtime.Storage.run_exact
#check Runtime.Storage.refinement
#print axioms Runtime.Storage.refinement
#check TransactionAuth.actor_eq
#print axioms TransactionAuth.actor_eq
#check TransactionAuth.external_eq
#print axioms TransactionAuth.external_eq
#check TransactionAuth.charges_iff
#print axioms TransactionAuth.charges_iff
#check TransactionAuth.time_iff
#print axioms TransactionAuth.time_iff
#check TransactionAuth.sequence_iff
#print axioms TransactionAuth.sequence_iff
#check TransactionAuth.sequence_write
#print axioms TransactionAuth.sequence_write
#check TransactionAuth.replay_iff
#print axioms TransactionAuth.replay_iff
#check TransactionAuth.metadata_iff
#print axioms TransactionAuth.metadata_iff
#check TransactionAuth.verify_iff
#print axioms TransactionAuth.verify_iff
#check TransactionAuth.canonical_iff
#print axioms TransactionAuth.canonical_iff
#check TransactionAuth.check_iff
#print axioms TransactionAuth.check_iff
#check TransactionAuth.signed_transfer
#print axioms TransactionAuth.signed_transfer
#check TransactionAuth.same_intent
#print axioms TransactionAuth.same_intent
#check EffectFrame.sequence_eq
#print axioms EffectFrame.sequence_eq
#check EffectFrame.roots_eq
#print axioms EffectFrame.roots_eq
#check EffectFrame.payload_eq
#print axioms EffectFrame.payload_eq
#check EffectFrame.batch_eq
#print axioms EffectFrame.batch_eq
#check EffectFrame.segment_eq
#print axioms EffectFrame.segment_eq
#check EffectFrame.selected
#print axioms EffectFrame.selected
#check EffectSelection.binding_iff
#print axioms EffectSelection.binding_iff
#check EffectSelection.bounds
#print axioms EffectSelection.bounds
#check EffectSelection.neighbors
#print axioms EffectSelection.neighbors
#check EffectSelection.same_context
#print axioms EffectSelection.same_context
#check SourceManifest.located
#print axioms SourceManifest.located
#check SourceManifest.increasing
#print axioms SourceManifest.increasing
#check SourceManifest.build_iff
#print axioms SourceManifest.build_iff
#check SourceManifest.selected
#print axioms SourceManifest.selected
#check CapturedArchive.search_mem
#print axioms CapturedArchive.search_mem
#check CapturedArchive.locate_index
#print axioms CapturedArchive.locate_index
#check CapturedArchive.search_iff
#print axioms CapturedArchive.search_iff
#check CapturedArchive.usize_eq
#print axioms CapturedArchive.usize_eq
#check CapturedArchive.entry_iff
#print axioms CapturedArchive.entry_iff
#check CapturedArchive.checked_iff
#print axioms CapturedArchive.checked_iff
#check CapturedArchive.verifyRows_eq
#print axioms CapturedArchive.verifyRows_eq
#check CapturedArchive.admit_iff
#print axioms CapturedArchive.admit_iff
#check CapturedArchive.reuse_eq
#print axioms CapturedArchive.reuse_eq
#check CapturedArchive.checked_original
#print axioms CapturedArchive.checked_original
#check CapturedArchive.admit_ordered_iff
#print axioms CapturedArchive.admit_ordered_iff
#check CapturedArchive.check_iff
#print axioms CapturedArchive.check_iff
#check CapturedArchive.check_spec
#print axioms CapturedArchive.check_spec
#check CapturedArchive.check_all
#print axioms CapturedArchive.check_all
#check CapturedWire.fits_iff
#print axioms CapturedWire.fits_iff
#check CapturedWire.delta_scan_iff
#print axioms CapturedWire.delta_scan_iff
#check CapturedWire.scan_iff
#print axioms CapturedWire.scan_iff
#check CapturedWire.preflight_iff
#print axioms CapturedWire.preflight_iff
#check CapturedWire.ordered_keys
#print axioms CapturedWire.ordered_keys
#check CapturedWire.recheck_iff
#print axioms CapturedWire.recheck_iff
#check CapturedWire.ascending_iff
#print axioms CapturedWire.ascending_iff
#check CapturedWire.family_iff
#print axioms CapturedWire.family_iff
#check CapturedWire.cache_valid
#print axioms CapturedWire.cache_valid
#check CapturedWire.verify_for_iff
#print axioms CapturedWire.verify_for_iff
#check CapturedWire.binding_iff
#print axioms CapturedWire.binding_iff
#check CapturedWire.check_iff
#print axioms CapturedWire.check_iff
#check CapturedWire.certified
#print axioms CapturedWire.certified
#check AuthenticatedExecution.prepared_iff
#print axioms AuthenticatedExecution.prepared_iff
#check AuthenticatedExecution.origin
#print axioms AuthenticatedExecution.origin
#check AuthenticatedExecution.authenticated
#print axioms AuthenticatedExecution.authenticated
#check AuthenticatedExecution.reject_replay
#print axioms AuthenticatedExecution.reject_replay
#check AuthenticatedExecution.every_witness
#print axioms AuthenticatedExecution.every_witness
#check AuthenticatedExecution.pointwise
#print axioms AuthenticatedExecution.pointwise
#check AuthenticatedExecution.same_segment
#print axioms AuthenticatedExecution.same_segment
#check NativeAdmission.advance_eq
#print axioms NativeAdmission.advance_eq
#check NativeAdmission.walk_iff
#print axioms NativeAdmission.walk_iff
#check NativeAdmission.stop
#print axioms NativeAdmission.stop
#check NativeAdmission.reserve_iff
#print axioms NativeAdmission.reserve_iff
#check NativeAdmission.decision_iff
#print axioms NativeAdmission.decision_iff
#check NativeAdmission.loaded
#print axioms NativeAdmission.loaded

-- Canonical single-key signed envelope.
#check SignedWire.signature_eq
#print axioms SignedWire.signature_eq
#check SignedWire.project_encode
#print axioms SignedWire.project_encode
#check SignedWire.decode_iff
#print axioms SignedWire.decode_iff
#check SignedWire.unique
#print axioms SignedWire.unique
#check SignedWire.read_iff
#print axioms SignedWire.read_iff
#check SignedWire.signed_call
#print axioms SignedWire.signed_call
#check SignedWire.every_witness
#print axioms SignedWire.every_witness
#check SignedWire.pointwise
#print axioms SignedWire.pointwise

-- Checked payment fields, nested visits and linked call names.
#check Link.RelocationBytes.object_layout
#print axioms Link.RelocationBytes.object_layout
#check Link.RelocationBytes.bundle_extent
#print axioms Link.RelocationBytes.bundle_extent
#check Link.RelocationBytes.bundle_layout
#print axioms Link.RelocationBytes.bundle_layout
#check Link.RelocationBytes.decoded_eq
#print axioms Link.RelocationBytes.decoded_eq
#check Link.RelocationBytes.br26_iff
#print axioms Link.RelocationBytes.br26_iff
#check Link.RelocationBytes.assembled_eq
#print axioms Link.RelocationBytes.assembled_eq
#check Link.RelocationBytes.every_record
#print axioms Link.RelocationBytes.every_record
#check Link.RelocationBytes.imported_record
#print axioms Link.RelocationBytes.imported_record
#check Link.SymbolNames.read_name_iff
#print axioms Link.SymbolNames.read_name_iff
#check Link.SymbolNames.name_agreement
#print axioms Link.SymbolNames.name_agreement
#check Link.SymbolNames.resolved_name
#print axioms Link.SymbolNames.resolved_name
#check Link.SymbolNames.owner_name
#print axioms Link.SymbolNames.owner_name
#check Link.SymbolNames.called_name
#print axioms Link.SymbolNames.called_name
#check NestedRuntime.append
#print axioms NestedRuntime.append
#check NestedRuntime.children_exact
#print axioms NestedRuntime.children_exact
#check NestedRuntime.visit_iff
#print axioms NestedRuntime.visit_iff
#check NestedRuntime.jobs_exact
#print axioms NestedRuntime.jobs_exact
#check NestedRuntime.middle_iff
#print axioms NestedRuntime.middle_iff
#check NestedRuntime.requests_eq
#print axioms NestedRuntime.requests_eq
#check NestedRuntime.decode_iff
#print axioms NestedRuntime.decode_iff
#check NestedRuntime.reserve_iff
#print axioms NestedRuntime.reserve_iff
#check NestedRuntime.owner_count
#print axioms NestedRuntime.owner_count
#check NestedRuntime.failure
#print axioms NestedRuntime.failure
#check NestedRuntime.cleanup
#print axioms NestedRuntime.cleanup
#check NestedRuntime.parent_failure
#print axioms NestedRuntime.parent_failure
#check NestedRuntime.success
#print axioms NestedRuntime.success
#check NestedRuntime.restored
#print axioms NestedRuntime.restored
#check NestedRuntime.admission
#print axioms NestedRuntime.admission
#check NestedRuntime.sibling_refusal
#print axioms NestedRuntime.sibling_refusal
#check NestedRuntime.final_refusal
#print axioms NestedRuntime.final_refusal
#check CompactFields.width
#print axioms CompactFields.width
#check CompactFields.little_write
#print axioms CompactFields.little_write
#check CompactFields.write_little
#print axioms CompactFields.write_little
#check CompactFields.fixed_iff
#print axioms CompactFields.fixed_iff
#check CompactFields.project_pack
#print axioms CompactFields.project_pack
#check CompactFields.count_le
#print axioms CompactFields.count_le
#check CompactFields.read_iff
#print axioms CompactFields.read_iff
#check CompactFields.elements_iff
#print axioms CompactFields.elements_iff
#check CompactFields.one_iff
#print axioms CompactFields.one_iff
#check CompactFields.positive_iff
#print axioms CompactFields.positive_iff
#check CompactFields.optional_none
#print axioms CompactFields.optional_none
#check CompactFields.optional_some
#print axioms CompactFields.optional_some
#check TransferWire.written
#print axioms TransferWire.written
#check TransferWire.load
#print axioms TransferWire.load
#check TransferWire.enough
#print axioms TransferWire.enough
#check TransferWire.extend
#print axioms TransferWire.extend
#check TransferWire.split_append
#print axioms TransferWire.split_append
#check TransferWire.split_single
#print axioms TransferWire.split_single
#check TransferWire.untriple_eq
#print axioms TransferWire.untriple_eq
#check TransferWire.fixed_eq
#print axioms TransferWire.fixed_eq
#check TransferWire.read_account
#print axioms TransferWire.read_account
#check TransferWire.unpair_eq
#print axioms TransferWire.unpair_eq
#check TransferWire.read_definition
#print axioms TransferWire.read_definition
#check TransferWire.assetDefinition_iff
#print axioms TransferWire.assetDefinition_iff
#check TransferWire.decimal_bound
#print axioms TransferWire.decimal_bound
#check TransferWire.read_decimal
#print axioms TransferWire.read_decimal
#check TransferWire.quantity_iff
#print axioms TransferWire.quantity_iff
#check TransferWire.read_scope
#print axioms TransferWire.read_scope
#check TransferWire.read_transfer
#print axioms TransferWire.read_transfer
#check TransferWire.read_box
#print axioms TransferWire.read_box
#check TransferWire.read_instruction
#print axioms TransferWire.read_instruction
#check TransferWire.read_executable
#print axioms TransferWire.read_executable
#check TransferWire.extract_encode
#print axioms TransferWire.extract_encode
#check TransferWire.decode_iff
#print axioms TransferWire.decode_iff
#check TransferWire.encode_eq
#print axioms TransferWire.encode_eq
#check TransferWire.scale_ge
#print axioms TransferWire.scale_ge
#check TransferWire.width_le
#print axioms TransferWire.width_le
#check TransferWire.decimal_eq
#print axioms TransferWire.decimal_eq
#check TransferWire.project_eq
#print axioms TransferWire.project_eq
#check TransferWire.unique
#print axioms TransferWire.unique
#check FeeWire.limit_eq
#print axioms FeeWire.limit_eq
#check FeeWire.limits_eq
#print axioms FeeWire.limits_eq
#check FeeWire.decode_iff
#print axioms FeeWire.decode_iff
#check FeeWire.unique
#print axioms FeeWire.unique
#check ReplayFields.lower
#print axioms ReplayFields.lower
#check ReplayFields.accumulate_iff
#print axioms ReplayFields.accumulate_iff
#check ReplayFields.unsigned_iff
#print axioms ReplayFields.unsigned_iff
#check ReplayFields.number_iff
#print axioms ReplayFields.number_iff
#check ReplayFields.parse_iff
#print axioms ReplayFields.parse_iff
#check ReplayFields.unique
#print axioms ReplayFields.unique
#check PayloadWire.parse_iff
#print axioms PayloadWire.parse_iff
#check PayloadWire.decode_iff
#print axioms PayloadWire.decode_iff
#check PayloadWire.fields
#print axioms PayloadWire.fields
#check PayloadWire.project_eq
#print axioms PayloadWire.project_eq
#check PayloadWire.unique
#print axioms PayloadWire.unique
#check PayloadWire.reencode
#print axioms PayloadWire.reencode
#check Payment.frame_iff
#print axioms Payment.frame_iff
#check Payment.numeric
#print axioms Payment.numeric
#check Payment.independent
#print axioms Payment.independent
#check Payment.writer_eq
#print axioms Payment.writer_eq
#check Payment.message
#print axioms Payment.message
#check Payment.every_witness
#print axioms Payment.every_witness
#check Payment.pointwise
#print axioms Payment.pointwise
#check Payment.completed_iff
#print axioms Payment.completed_iff
