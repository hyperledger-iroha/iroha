import Fastpq.Security.CoherentLinear

/-! Appendix C.5. Explicit coherent operations in the same matrix
representation used by the privacy proof. The sign acquired by the
second arm is observable only after the two arms are recombined. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Coherent
open Std Lean.Grind Hybrid RawOperations Observer
noncomputable section
variable {R : Type} [CommRing R]

def bit := [false,true]

def hadamard (a : R) (scale : 2*a^2 = 1) : Matrix R bit bit where
  entries y x := if y && x then -a else a
  columns := by
    constructor
    · simp [bit]
    · intro i _
      cases i <;> simp only [bit,total,Bool.and_false,Bool.and_true,Bool.false_eq_true,
        if_false,if_true] <;> grind only
    · intro i _ j _ ne
      cases i <;> cases j <;> simp only [bit,total,Bool.and_false,Bool.and_true,
        Bool.false_eq_true,if_false,if_true] <;> grind only

def phase (invert : Bool) : Matrix R bit bit where
  entries y x := if y = x then if invert && x then -1 else 1 else 0
  columns := by
    constructor
    · simp [bit]
    · intro i _
      cases i <;> cases invert <;> simp [bit,total] <;> grind only
    · intro i _ j _ ne
      cases i <;> cases j <;> cases invert <;> simp [bit,total] <;> grind only

theorem split_arm (a : R) (scale : 2*a^2 = 1) :
    (hadamard a scale).gate.run (ket R false) = fun _ => a := by
  rw [apply_basis (hadamard a scale) false (.head _)]
  funext y
  cases y <;> rfl

theorem interfere (a : R) (scale : 2*a^2 = 1) (invert : Bool) :
    (hadamard a scale).gate.run
      ((phase invert).gate.run ((hadamard a scale).gate.run (ket R false))) =
      ket R invert := by
  rw [split_arm]
  funext y
  cases y <;> cases invert <;>
    simp [Matrix.gate,Workspace.Columns.gate,Workspace.apply,hadamard,phase,bit,total,ket] <;>
    grind only

theorem measured_phase (a : R) (scale : 2*a^2 = 1) (invert : Bool) :
    prob bit id ((hadamard a scale).gate.run
      ((phase invert).gate.run ((hadamard a scale).gate.run (ket R false)))) = mark R invert := by
  rw [interfere]
  cases invert <;> simp [prob,mark,bit,total,ket] <;> grind only

end
end Fastpq.Security.Coherent
