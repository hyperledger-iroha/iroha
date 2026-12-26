import CurveProof
import Fastpq.Security.ConcreteExecution
import Fastpq.Security.DeepClassical
import Fastpq.Security.VerifierLog
import Lean

/-! Appendix C. The interactive and classical statements quantify over
strategies. The quantum statement uses the copied-log experiment, with the
two receipt obligations in VerifierLog.Recorded. None of these results takes
a coding theorem, field instantiation or numerical bound as a hypothesis. -/

namespace Fastpq.Security.Verified
open FieldRealization FixedAirInputs
noncomputable section

def profile := Concrete.profile Curve.proved

theorem interactive (d : PublicData Extension) (bad : ¬ Compiled.Satisfiable embedding d)
    (prover : List Nat → Option (DeepIndexed.Strategy Base Extension)) :
    Game.prob (DeepIndexed.experiment embedding d g prover) < 1/2^198 :=
  Concrete.indexed Curve.proved d bad prover

variable (read : DeepScript.Reader LeafReader.Message Base Extension)
  (pub : Nat → PublicData Extension)

/-- The experiment includes the verifier calls in the budget. -/
theorem classical (player : DeepClassical.Player (2^40)) :
    Game.prob (DeepClassical.run profile read pub player []) < 1/2^157 :=
  DeepClassical.example_bound profile read pub player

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
    (ok : ∀ z ∈ bs, VerifierLog.Recorded profile read pub attempts z) :
    readWork (event profile (VerifierLog.candidates pub attempts) logs)
      (wires (q77 scale scale_sq) (bs.map (Outcome.copied (q77 scale scale_sq)))) ≤
      (1:ℝ)/2^114 := by
  have h := VerifierLog.quantum_example profile read pub attempts realEmbedding scale scale_sq run ok
  exact h.trans_eq (by simp [realEmbedding])

end
end Fastpq.Security.Verified

open Fastpq.Security Verified
#check interactive
#check Verified.classical
#check Verified.quantum
#print axioms Verified.interactive
#print axioms Verified.classical
#print axioms Verified.quantum
#print axioms Concrete.simulation

open Lean Elab Command in
run_cmd do
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for name in [``Curve.proved, ``Verified.interactive, ``Verified.classical,
      ``Verified.quantum, ``Concrete.simulation] do
    for ax in ← liftCoreM (collectAxioms name) do
      unless allowed.contains ax do
        throwError "{name} depends on unapproved axiom {ax}"
