import Fastpq

/-! Print the statements and their inputs separately from the kernel
dependencies. The library root rejects any unapproved theorem axiom.
A theorem parameter does not appear in the output of #print axioms. -/

open Fastpq.Security

-- Interactive game, actual profile and the external coding theorem.
#print Compiled.Satisfiable
#print Agreement.Correlated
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

-- From authenticated frames to transcript recovery and oracle queries.
#print OracleStep.Semantics
#check OracleStep.opened
#check OracleStep.recovered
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

-- Physical query and observation hypotheses used in the hybrid.
#print Hybrid.Edit
#print Sources.Case
#print Retention.Selection
#print ZeroKnowledge.Later
#print Attempt.Projection
#print ZeroKnowledge.Branch
#check ZeroKnowledge.Branch.ood
#print ZeroKnowledge.Endpoints
#print ZeroKnowledge.Switch
#check ZeroKnowledge.sequential
#print axioms ZeroKnowledge.sequential
#check ZeroKnowledge.one_request
#print axioms ZeroKnowledge.one_request
