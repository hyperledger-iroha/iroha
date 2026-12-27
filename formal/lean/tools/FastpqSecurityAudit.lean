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
