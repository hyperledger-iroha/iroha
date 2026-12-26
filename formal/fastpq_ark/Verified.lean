import CurveProof
import Fastpq.Security.ConcreteExecution
import Fastpq.Security.ReceiptGame
import Fastpq.Security.ExecutionSequence
import Fastpq.Security.RawSequence
import Fastpq.Security.AdaptiveReplies
import Lean

/-! Appendix C. The interactive and classical statements quantify over
strategies. The quantum statement uses the copied-log experiment, with the
typed receipt equations in DeepEndToEnd.Logged. None of these results takes
a coding theorem, field instantiation or numerical bound as a hypothesis. -/

namespace Fastpq.Security.Verified
open FieldRealization FixedAirInputs
noncomputable section

def profile := Concrete.profile Curve.proved

theorem interactive (d : PublicData Extension) (bad : ¬ Compiled.Satisfiable embedding d)
    (prover : List Nat → Option (DeepIndexed.Strategy Base Extension)) :
    Game.prob (DeepIndexed.experiment embedding d g prover) < 1/2^198 :=
  Concrete.indexed Curve.proved d bad prover

variable (keys : DeepReader.Keys) (dec : DeepReader.Decoders Base Extension)
  (pub : Nat → PublicData Extension)

/-- The experiment includes the verifier calls in the budget. -/
theorem classical (host : ReceiptGame.Host profile keys dec pub)
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (ReceiptGame.run profile keys dec pub host player []) < 1/2^157 :=
  ReceiptGame.example_bound profile keys dec pub host player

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

/-- Physical real amplitudes with the normalized Walsh factor. The reader
and the binding between typed receipts and the recovered program are visible
in the statement. -/
theorem quantum (attempts : Nat → VerifierLog.Attempt Extension)
    {logs : Nat → Log VerifierSchedule.alphabet} {bs : List (Outcome ℝ logs)}
    (run : Circuit (q77 scale scale_sq) (2^40)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))))
    (ok : ∀ z ∈ bs, DeepEndToEnd.BoundLog profile keys dec pub attempts
      z.work (logs z.work).calls) :
    readWork (event profile (VerifierLog.candidates pub attempts) logs)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  have h := DeepEndToEnd.quantum profile keys dec pub attempts realEmbedding scale scale_sq run ok
  exact h.trans_eq (by simp [realEmbedding])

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
circuits. The Realizes data concern individual draws and local transformations. -/
theorem privacy {I J S : Type} (observer : Request Base Extension ℝ I)
    (w : MaskLawEndpoint.Witness (request observer))
    (b : Fin Hybrid.batchCount → RawTargets.Batch ℝ (request observer).m (2^40))
    (r : Fin (2^40) → RawExperiment.ReadStep ℝ Base Extension) (aux : Hybrid.Law ℝ J)
    (z : RawExecution.Run I J S Extension)
    (ok : Realizes realEmbedding (request observer) w b r aux z) :
    let diff := actual realEmbedding (request observer) aux z (2^40) -
      simulated realEmbedding (request observer);
    -(1/2^72 : ℝ) < diff ∧ diff < 1/2^72 := by
  have h := RawExecution.one_request ok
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
    (ok : ∀ i ∈ schedule, Certified realEmbedding (fun h => plan (p i h)) (runs i))
    (score : Score ℝ H) (h : H) :
    let diff := (iterate (schedule.map (fun i =>
      AdaptiveReplies.actual realEmbedding (fun h => plan (p i h)) (runs i))) score).f h -
      (iterate (schedule.map (fun i =>
        AdaptiveReplies.simulated realEmbedding (fun h => plan (p i h)))) score).f h
    |diff| ≤ min 1 (schedule.length * (1/2^72 : ℝ)) := by
  have bound := AdaptiveReplies.example_bound realEmbedding schedule
    (fun i h => plan (p i h)) runs ok score h
  have eq : realEmbedding.f (1/2^72) = (1:ℝ)/2^72 := by simp [realEmbedding]
  dsimp only at bound ⊢
  rw [eq] at bound
  exact le_min (abs_le.mpr bound.1) (abs_le.mpr bound.2)

end
end Fastpq.Security.Verified

open Fastpq.Security
#check Verified.interactive
#check Verified.classical
#check Verified.quantum
#check Verified.privacy
#check Verified.adaptive
#print axioms Verified.interactive
#print axioms Verified.classical
#print axioms Verified.quantum
#print axioms Verified.privacy
#print axioms Verified.adaptive
#print axioms Concrete.simulation
#print axioms RawSequence.one_request
#print axioms RawSequence.sequential
#print axioms RawExecution.sequential
#print axioms SimulatorLaw.stream_bound

open Lean Elab Command in
run_cmd do
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for name in [``Curve.proved, ``Verified.interactive, ``Verified.classical,
      ``Verified.quantum, ``Verified.privacy, ``Verified.adaptive,
      ``Concrete.simulation, ``RawSequence.one_request,
      ``RawSequence.sequential, ``RawExecution.sequential, ``SimulatorLaw.stream_bound] do
    for ax in ← liftCoreM (collectAxioms name) do
      unless allowed.contains ax do
        throwError "{name} depends on unapproved axiom {ax}"
