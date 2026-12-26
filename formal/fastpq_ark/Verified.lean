import CurveProof
import Fastpq.Security.ConcreteExecution
import Fastpq.Security.ReceiptGame
import Fastpq.Security.WireReceipt
import Fastpq.Security.ExecutionSequence
import Fastpq.Security.RawSequence
import Fastpq.Security.BooleanReplies
import Lean

/-! Appendix C. The interactive and classical statements quantify over
strategies. The quantum statement uses the copied-log experiment, with the
canonical byte encodings and typed calculations of Encoded. None of these results takes
a coding theorem, field instantiation or numerical bound as a hypothesis. -/

namespace Fastpq.Security.Verified
open FieldRealization FixedAirInputs
noncomputable section

def profile := Concrete.profile Curve.proved

theorem interactive (d : PublicData Extension) (bad : ¬ Compiled.Satisfiable embedding d)
    (prover : List Nat → Option (DeepIndexed.Strategy Base Extension)) :
    Game.prob (DeepIndexed.experiment embedding d g prover) < 1/2^198 :=
  Concrete.indexed Curve.proved d bad prover

open DeepWire DeepGeometry QueryPaths QueryPathsAlgebra
open VerifierLog (Attempt)
open VerifierSchedule (Receipt)
open DeepFrames (nextBatch)

/-- Inputs from a single concrete verifier execution. Only the actual
opening data and arithmetic are supplied. Authentication paths, all byte
decoders and the abstract replay predicate are derived. -/
inductive Encoded (p : Labels) (pub : Nat → PublicData Extension)
    (s : Attempt Extension) (q : Receipt) (log : Oracle.Table) : Prop where
  | checked (a : DeepDraws.Decoded profile.g s.context q.prior.links q.prior.responses)
    (exec : MerkleExecution.Execution s q log)
    (raw : Initial profile pub s q a p)
    {r₀ r₁ r₂ r₃ r₄ : Frame Extension}
    (order : s.chain.frames = [r₀,r₁,r₂,r₃,r₄])
    (data : let x := q.queries.map (fun i => (i,s.chain.valueAt i))
            let y := nextBatch x r₀
            let z := nextBatch y r₁
            let w := nextBatch z r₂
            Layer p (s.trees.fri 0) (s.proof.fri 0) s₀ a.β0 r₀ x ∧
            Layer p (s.trees.fri 1) (s.proof.fri 1) s₁ a.β1 r₁ y ∧
            Layer p (s.trees.fri 2) (s.proof.fri 2) s₂ a.β2 r₂ z ∧
            Layer p (s.trees.fri 3) (s.proof.fri 3) s₃ a.β3 r₃ w ∧
            Layer p (s.trees.fri 4) (s.proof.fri 4) s₄ a.β4 r₄ (nextBatch w r₃))

variable (labels : Labels) (pub : Nat → PublicData Extension)

theorem recorded {s q log} (h : Encoded labels pub s q log) :
    DeepEndToEnd.Logged profile (keys labels) DeepPayload.decoders pub s q log := by
  cases h with
  | checked a exec raw order data => exact logged profile labels pub a exec raw order data

def host (attempt : Nat → Oracle.Table → Attempt Extension)
    (calls : Nat → Oracle.Table → Oracle.Table) (sub : ∀ w d, calls w d ⊆ d)
    (ok : ∀ w d, VerifierSchedule.Typed d → ∀ q,
      DeepEndToEnd.verifyAttempt (attempt w d) (calls w d) = some q →
      Encoded labels pub (attempt w d) q (calls w d)) :
    ReceiptGame.Host profile (keys labels) DeepPayload.decoders pub :=
  ⟨attempt, calls, sub, fun w d hd q h => recorded labels pub (ok w d hd q h)⟩

/-- The experiment includes verifier calls in the query budget. -/
theorem classical (attempt : Nat → Oracle.Table → Attempt Extension)
    (calls : Nat → Oracle.Table → Oracle.Table) (sub : ∀ w d, calls w d ⊆ d)
    (ok : ∀ w d, VerifierSchedule.Typed d → ∀ q,
      DeepEndToEnd.verifyAttempt (attempt w d) (calls w d) = some q →
      Encoded labels pub (attempt w d) q (calls w d))
    (player : ReceiptGame.Player (2^40)) :
    Game.prob (ReceiptGame.run profile (keys labels) DeepPayload.decoders pub
      (host labels pub attempt calls sub ok) player []) < 1/2^157 :=
  ReceiptGame.example_bound profile (keys labels) DeepPayload.decoders pub
    (host labels pub attempt calls sub ok) player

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
    (ok : ∀ z ∈ bs, ∀ q,
      DeepEndToEnd.verifyAttempt (attempts z.work) (logs z.work).calls = some q →
      Encoded labels pub (attempts z.work) q (logs z.work).calls) :
    readWork (event profile (VerifierLog.candidates pub attempts) logs)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  have h := DeepEndToEnd.quantum profile (keys labels) DeepPayload.decoders pub attempts
    realEmbedding scale scale_sq run (fun z hz q h => recorded labels pub (ok z hz q h))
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
    (ok : ∀ i ∈ schedule, Tested realEmbedding (fun h => plan (p i h)) (runs i))
    (score : Score ℝ H) (h : H) :
    let diff := (iterate (schedule.map (fun i =>
      AdaptiveReplies.actual realEmbedding (fun h => plan (p i h)) (runs i))) score).f h -
      (iterate (schedule.map (fun i =>
        AdaptiveReplies.simulated realEmbedding (fun h => plan (p i h)))) score).f h
    |diff| ≤ min 1 (schedule.length * (1/2^72 : ℝ)) := by
  have bound := AdaptiveReplies.tested_example realEmbedding schedule
    (fun i h => plan (p i h)) runs ok score h
  have eq : realEmbedding.f (1/2^72) = (1:ℝ)/2^72 := by simp [realEmbedding]
  dsimp only at bound ⊢
  rw [eq] at bound
  exact le_min (abs_le.mpr bound.1) (abs_le.mpr bound.2)

end
end Fastpq.Security.Verified

open Fastpq.Security
#check Verified.interactive
#print Verified.Encoded
#check Verified.classical
#check Verified.quantum
#check Verified.privacy
#check Verified.adaptive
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

open Lean Elab Command in
run_cmd do
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for name in [``Curve.proved, ``DeepWire.logged, ``TerminalSource.check_eq,
      ``DeepPayload.Codec.exact, ``Verified.interactive, ``Verified.classical,
      ``Verified.quantum, ``Verified.privacy, ``Verified.adaptive,
      ``AdaptiveReplies.tested_sequential, ``AdaptiveReplies.sequential,
      ``Concrete.simulation, ``RawSequence.one_request,
      ``RawSequence.sequential, ``RawExecution.sequential, ``SimulatorLaw.stream_bound] do
    for ax in ← liftCoreM (collectAxioms name) do
      unless allowed.contains ax do
        throwError "{name} depends on unapproved axiom {ax}"
