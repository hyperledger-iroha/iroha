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
