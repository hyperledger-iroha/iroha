import Fastpq.HashSlotDegree

/-! The compact hash compiler propagates total symbolic degree through its
interned DAG and checks the maximum is two. Substituting the masked q77 columns
into a graph satisfying this structural check bounds every hash numerator slot. -/

-- Rust: crates/fastpq_prover/src/backend/air_expression.rs::fn intern(&mut self, node:
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn compile()
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::pub(super) fn numerator_degree_bounds(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::const TRACE_MASK_COEFFICIENTS:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient/tests.rs::fn full_relation_plan_uses_actual_degrees_and_refuses_budget_and_source_mismatch(

namespace Fastpq.QuadraticLedger
open Lean.Grind Fastpq.AirEvaluator Fastpq.GraphDegree
open Fastpq.HashLedger (Slot evaluateSlot)
attribute [local instance] Semiring.natCast
variable {F : Type u} [Field F]

def step (prev : Fin n → Nat) : Node n → Nat
  | .constant _ => 0
  | .input _ => 1
  | .add a b | .sub a b => max (prev a) (prev b)
  | .mul a b => prev a + prev b

/-- The entries of Builder.degrees indexed by interned node ID. An already
interned expression retains its existing ID and degree. -/
def degree : {n : Nat} → Program n → Fin n → Nat
  | _, .empty => Fin.elim0
  | _, .emit p node => let prev := degree p; Fin.lastCases (step prev node) prev

/-- The compiler's maximum over all node degrees, including its empty default. -/
def maxDegree (p : Program n) : Nat :=
  (List.finRange n).foldl (fun v i => max v (degree p i)) 0

private theorem le_foldMax (xs : List A) (f : A → Nat) (a : Nat) :
    a ≤ xs.foldl (fun z i => max z (f i)) a ∧
    ∀ i ∈ xs, f i ≤ xs.foldl (fun z j => max z (f j)) a := by
  induction xs generalizing a with
  | nil => simp
  | cons i xs ih =>
    obtain ⟨init, member⟩ := ih (max a (f i))
    refine ⟨Nat.le_trans (Nat.le_max_left _ _) init, ?_⟩
    intro j hj
    rcases List.mem_cons.mp hj with rfl | tail
    · exact Nat.le_trans (Nat.le_max_right _ _) init
    · exact member _ tail

theorem checked_quadratic (p : Program n) (guard : maxDegree p = 2) (i : Fin n) :
    degree p i ≤ 2 := guard ▸ (le_foldMax (List.finRange n) (degree p) 0).2 i (List.mem_finRange i)

/-- Substituting polynomials of inclusive degree d into a formal polynomial of
total degree e gives the exclusive width d*e+1. No upper word bound is needed
for this algebraic substitution theorem. -/
private theorem substitute (d : Nat) (input : Fin 620 → F → F)
    (inputs : ∀ i, Represented (d+1) (input i)) (p : Program n) (i : Fin n) :
    Represented (d*degree p i+1) (fun x => Program.denote (fun j => input j x) p i) := by
  induction p with
  | empty => exact i.elim0
  | emit p node ih =>
    induction i using Fin.lastCases with
    | cast j => simpa only [degree, Program.denote, Fin.lastCases_castSucc] using ih j
    | last =>
      simp only [degree, Program.denote, Fin.lastCases_last]
      have hi (j : Fin _) := ih j
      have side (a b : Fin _) :
          max (d*degree p a+1) (d*degree p b+1) ≤ d*max (degree p a) (degree p b)+1 := by
        exact Nat.max_le.mpr ⟨Nat.succ_le_succ (Nat.mul_le_mul_left _ (Nat.le_max_left _ _)),
          Nat.succ_le_succ (Nat.mul_le_mul_left _ (Nat.le_max_right _ _))⟩
      cases node with
      | constant w => simpa only [step, Nat.mul_zero, Nat.zero_add] using
          (PolynomialBounds.constant (w.toNat : F))
      | input j => simpa only [step, Nat.mul_one] using inputs j
      | add a b => exact PolynomialBounds.mono (PolynomialBounds.add (hi a) (hi b)) (side a b)
      | sub a b => exact PolynomialBounds.mono (PolynomialBounds.sub (hi a) (hi b)) (side a b)
      | mul a b =>
        apply PolynomialBounds.mono (PolynomialBounds.mul (hi a) (hi b))
        simp [step, productWidth, Nat.mul_add, Nat.add_assoc]

/-- The actual 65698-coefficient masked inputs have inclusive degree 65697.
A quadratic register therefore needs at most 131395 coefficients. -/
theorem registers (input : Fin 620 → F → F) (p : Program n)
    (inputs : ∀ j, Represented 65698 (input j)) (quadratic : ∀ j, degree p j ≤ 2) (i : Fin n) :
    Represented 131395 (fun x => Program.execute (fun j => input j x) p i) := by
  have h := substitute 65697 input inputs p i
  have w : 65697*degree p i+1 ≤ 131395 := by have hi := quadratic i; omega
  simp only [graph_correct]
  exact PolynomialBounds.mono h w

/-- The q77 phase width of 65409 and the quadratic register bound yield
exactly 196803 allowed coefficients in every local and transition slot. -/
theorem hash_slots {K : Type} [Field K] (l : Ledger) (input : Fin 620 → K → K)
    (inputs : ∀ i, Represented 65698 (input i)) (quadratic : ∀ i, degree l.program i ≤ 2)
    (s : Slot) :
    Represented 196803 (fun x => evaluateSlot l (fun j => input j x)
      (fun j => FixedColumnGeometry.phase x j.val) s) :=
  HashSlotDegree.slot_from_registers l input _ 131395 65409
    (registers input l.program inputs quadratic) HashSlotDegree.q77_phase s

end Fastpq.QuadraticLedger
