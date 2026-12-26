import CurveProof
import Fastpq.Security.ConcreteExecution
import Fastpq.Security.FrameBinding
import Fastpq.Security.TraceSchedules
import Fastpq.Security.ByteVerifier
import Fastpq.Security.ObserverCompiler
import Fastpq.Security.EntropySuffix
import Fastpq.Security.ExecutionSequence
import Fastpq.Security.RawLayouts
import Lean

/-! Appendix C. The classical and quantum experiments construct the
verifier from bytes, the relation, resource limits and callback records.
The privacy experiments use the same rejection sampler as the source
projection and finite gate descriptions for each operation. -/

namespace Fastpq.Security.Verified
open FieldRealization FixedAirInputs
noncomputable section

def profile := Concrete.profile Curve.proved

theorem interactive (d : PublicData Extension) (bad : ¬ Compiled.Satisfiable embedding d)
    (prover : List Nat → Option (DeepIndexed.Strategy Base Extension)) :
    Game.prob (DeepIndexed.experiment embedding d g prover) < 1/2^198 :=
  Concrete.indexed Curve.proved d bad prover

open FrameBinding (labels)
variable (pub : Nat → PublicData Extension)

/-- Includes verifier calls in the shared table. An unqueried cell cannot
supply a callback result. The player may choose the whole input adaptively. -/
theorem classical (submit : Nat → Oracle.Table → ByteVerifier.Request)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (ReceiptGame.run profile (DeepWire.keys labels) DeepPayload.decoders pub
      (ByteVerifier.host profile pub submit) player []) < 1/2^157 :=
  ByteVerifier.classical profile pub submit player

def realEmbedding : HybridExample.Embedding ℝ where
  f x := (x : ℝ)
  natural _ := Rat.cast_natCast _
  add _ _ := Rat.cast_add _ _
  mul _ _ := Rat.cast_mul _ _
  strict h := Rat.cast_lt.mpr h

def scale : ℝ := Real.sqrt (1/2)

theorem scale_sq : 2*scale^2 = 1 := by
  rw [scale,Real.sq_sqrt (by norm_num : (0:ℝ) ≤ 1/2)]
  norm_num

open Purified

/-- Both experiments run the same verifier. In the quantum experiment
a work label selects the input and its copied table of calls. -/
def attempts (submit : Nat → ByteVerifier.Request) (logs : Nat → Log VerifierSchedule.alphabet)
    (w : Nat) : VerifierLog.Attempt Extension :=
  ByteVerifier.attempt profile pub (submit w) (logs w).calls

theorem quantum (submit : Nat → ByteVerifier.Request)
    {logs : Nat → Log VerifierSchedule.alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq))))) :
    readWork (event profile (VerifierLog.candidates pub (attempts pub submit logs)) logs)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  have h := DeepEndToEnd.quantum profile (DeepWire.keys labels) DeepPayload.decoders pub
    (attempts pub submit logs) realEmbedding scale scale_sq run (fun z _ _ ok =>
      ByteVerifier.logged profile pub (submit z.work) (logs z.work).calls (logs z.work).possible ok)
  exact h.trans_eq (by simp [realEmbedding])

/-- The two samplers run before challenge decoding. Equality covers
arbitrary scores of the joint public tapes and answer, including abort. -/
theorem sampling (d : PublicData Extension) (w : FixedAirInputs.Witness embedding d)
    (score : MaskLawSchedule.Observation Extension → ℝ) :
    let raw := SimulatorLaw.space (SimulatorLaw.streamSchedule HybridAbort.maskCount 6)
    Hybrid.total (raw.map (EntropyProgram.run g
      (MaskLawSchedule.honest embedding sizes root d w))) score =
    Hybrid.total (raw.map (EntropyProgram.run g
      (MaskLawSchedule.simulator embedding d))) score :=
  EntropyProgram.scores embedding sizes sizes_distinct root d w score

open RawExecution MaskLawEndpoint

/-- Fix the field embedding, enumeration and basis. An observer supplies
its prior history, statement, acceptance function and response to failure. -/
def request {I : Type} (observer : Request Base Extension ℝ I) : Request Base Extension ℝ I :=
  { observer with
    m := embedding
    sizes := sizes
    distinct := sizes_distinct
    generator := g
    root := root }

/-- One physical hybrid, using the same global samples for all intermediate
circuits. Sample layouts and individual gate operations determine the cuts. -/
theorem privacy {I J S : Type} (observer : Request Base Extension ℝ I)
    (w : MaskLawEndpoint.Witness (request observer))
    (aux : Hybrid.Law ℝ J) (z : RawExecution.Run I J S Extension)
    (ok : RawOperations.LayoutCircuit realEmbedding (request observer) w aux z (2^40)) :
    let diff := actual realEmbedding (request observer) aux z (2^40) -
      simulated realEmbedding (request observer);
    -(1/2^72 : ℝ) < diff ∧ diff < 1/2^72 := by
  have h := RawOperations.layout_request ok
  have eq : realEmbedding.f (1/2^72) = (1:ℝ)/2^72 := by simp [realEmbedding]
  rw [eq] at h
  exact h

open AdaptiveReplies RequestIteration

/-- All histories use the same concrete field representation. The public
statement, distribution and state transition may vary with the history. -/
def plan {H : Type} (p : Public Base Extension ℝ H) : Public Base Extension ℝ H :=
  { p with
    m := embedding
    sizes := sizes
    distinct := sizes_distinct
    generator := g
    root := root }

/-- A single test of the complete adaptive interaction. Repeated requests
are counted with multiplicity, including retries. -/
theorem adaptive {I H : Type} (schedule : List I)
    (p : I → H → Public Base Extension ℝ H)
    (runs : ∀ i h, Producer (plan (p i h)) (2^40))
    (ok : ∀ i ∈ schedule, RawOperations.LayoutTests realEmbedding (fun h => plan (p i h)) (runs i))
    (score : Score ℝ H) (h : H) :
    let diff := (iterate (schedule.map (fun i =>
      AdaptiveReplies.actual realEmbedding (fun h => plan (p i h)) (runs i))) score).f h -
      (iterate (schedule.map (fun i =>
        AdaptiveReplies.simulated realEmbedding (fun h => plan (p i h)))) score).f h
    |diff| ≤ min 1 (schedule.length * (1/2^72 : ℝ)) := by
  have bound := RawOperations.layout_sequential realEmbedding schedule
    (fun i h => plan (p i h)) runs ok score h
  have eq : realEmbedding.f (1/2^72) = (1:ℝ)/2^72 := by simp [realEmbedding]
  dsimp only at bound ⊢
  rw [eq] at bound
  exact le_min (abs_le.mpr bound.1) (abs_le.mpr bound.2)

/-- Compile one finite control program for each statement and history.
The wiring tests and sample layouts need no hypothesis about advantage. -/
theorem circuit {I H J W : Type} (schedule : List I)
    (p : I → H → Public Base Extension ℝ H)
    (sources : ∀ i h, Observer.Source (plan (p i h)) J W (2^40))
    (ok : ∀ i ∈ schedule, ∀ h, Observer.Verified realEmbedding (sources i h))
    (score : Score ℝ H) (h : H) :
    let diff := (iterate (schedule.map (fun i => AdaptiveReplies.actual realEmbedding
      (fun x => plan (p i x)) (fun x => (sources i x).producer))) score).f h -
      (iterate (schedule.map (fun i => AdaptiveReplies.simulated realEmbedding
        (fun x => plan (p i x)))) score).f h
    |diff| ≤ min 1 (schedule.length * (1/2^72 : ℝ)) := by
  have b := Observer.sequential realEmbedding schedule (fun i x => plan (p i x)) sources ok score h
  have eq : realEmbedding.f (1/2^72) = (1:ℝ)/2^72 := by simp [realEmbedding]
  dsimp only at b ⊢
  rw [eq] at b
  exact le_min (abs_le.mpr b.1) (abs_le.mpr b.2)

end
end Fastpq.Security.Verified

open Fastpq.Security
#check Verified.interactive
#print ByteVerifier.Request
#print ByteVerifier.decideFrame
#check ByteVerifier.equivalent
#check ByteVerifier.accepted
#check Verified.classical
#check Verified.quantum
#check Verified.sampling
#print RawOperations.LayoutCircuit
#print RawOperations.LayoutTests
#check Verified.privacy
#check Verified.adaptive
#print Observer.Verified
#check Verified.circuit
#print axioms DeepWire.logged
#print axioms TerminalSource.check_eq
#print axioms DeepPayload.Codec.exact
#print axioms Verified.interactive
#print axioms Verified.classical
#print axioms Verified.quantum
#print axioms Verified.privacy
#print axioms Verified.adaptive
#print axioms AdaptiveReplies.tested_sequential
#print axioms AdaptiveReplies.sequential
#print axioms Concrete.simulation
#print axioms RawSequence.one_request
#print axioms RawSequence.sequential
#print axioms RawExecution.sequential
#print axioms SimulatorLaw.stream_bound
#print axioms FrameBinding.positions
#print axioms FrameBinding.frame_eq
#print axioms FrameBinding.tape_bytes
#print axioms TraceCalls.exact
#print axioms VerifierTrace.logged
#print axioms VerifierTrace.complete
#print axioms EntropyProgram.draw_eq
#print axioms EntropyProgram.conditional
#print axioms EntropyProgram.joint
#print axioms EntropyProgram.failure_probability
#print axioms Verified.sampling
#print axioms RawOperations.xor_permutation
#print axioms RawOperations.Storage.terminal
#print axioms RawOperations.layout_request
#print axioms RawOperations.layout_sequential
#print axioms Verified.circuit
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

open Lean Elab Command in
run_cmd do
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for name in [``Curve.proved, ``DeepWire.logged,
      ``TerminalSource.check_eq, ``DeepPayload.Codec.exact,
      ``Verified.interactive, ``Verified.classical,
      ``Verified.quantum, ``Verified.privacy,
      ``Verified.adaptive, ``AdaptiveReplies.tested_sequential,
      ``AdaptiveReplies.sequential, ``Concrete.simulation,
      ``RawSequence.one_request, ``RawSequence.sequential,
      ``RawExecution.sequential, ``SimulatorLaw.stream_bound,
      ``FrameBinding.positions, ``FrameBinding.frame_eq,
      ``FrameBinding.tape_bytes, ``TraceCalls.exact,
      ``VerifierTrace.logged, ``VerifierTrace.complete,
      ``EntropyProgram.draw_eq, ``EntropyProgram.conditional,
      ``EntropyProgram.joint, ``EntropyProgram.failure_probability,
      ``Verified.sampling, ``RawOperations.xor_permutation,
      ``RawOperations.Storage.terminal, ``RawOperations.layout_request,
      ``RawOperations.layout_sequential,
      ``Verified.circuit,
      ``VerifierPolicy.admission,
      ``VerifierPolicy.portable,
      ``NoritoProof.exact,
      ``NoritoProof.unique,
      ``NoritoProof.Codec.many_inverse,
      ``ProofArrays.arrays,
      ``ProofArrays.computed,
      ``ProofArrays.stream_exact,
      ``ProofArrays.plans_for,
      ``VerifierDecision.exact_decision,
      ``VerifierDecision.evidence,
      ``ByteVerifier.characterization,
      ``ByteVerifier.accepted,
      ``ByteVerifier.equivalent,
      ``Observer.Command.compact,
      ``Observer.Route.run,
      ``Observer.stored,
      ``Observer.xor_basis,
      ``Observer.blank_basis,
      ``Observer.exchange_basis,
      ``Observer.Query.frame,
      ``Observer.BatchSite.frame,
      ``Observer.Check.path,
      ``Observer.Check.projector,
      ``Observer.Check.steps,
      ``Observer.tests,
      ``Observer.sequential] do
    for ax in ← liftCoreM (collectAxioms name) do
      unless allowed.contains ax do
        throwError "{name} depends on unapproved axiom {ax}"
