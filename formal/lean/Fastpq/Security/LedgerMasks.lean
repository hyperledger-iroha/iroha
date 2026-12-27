import Fastpq.Security.LedgerSlots

/-! Read the fixed-column masks as indices in each pair of consecutive
512-row hashes. Each old digest is exported at relative row 407 and
each new digest at 919. Padding frees the sibling only after row 1023. -/

-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn new(statement: &PublicStatement)
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const EXPORT_PHASE:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const LAST_PHASE:

namespace Fastpq.Security.LedgerRows
open Lean.Grind SmtFixedRows FieldRealization
attribute [local instance] Semiring.natCast
noncomputable section

private theorem mark {P : Prop} [Decidable P] (x y : Nat) :
    x ∈ (if P then [y] else []) ↔ P ∧ x = y := by split <;> simp [*]

private theorem small (s : Statement) (h p : Nat) : inputSource s h p < 3 := by
  unfold inputSource
  split <;> omega

private theorem masks (s : Statement) (a j : Nat) (lo : 24 ≤ j) (hi : j ≤ 28) :
    j ∈ flags s (a/512) (a%512) ↔
    (j=24 ∧ a%1024=407) ∨ (j=25 ∧ a%1024=919) ∨ (j=26 ∧ a%1024=1023) ∨
    (j=27 ∧ a=32767) ∨ (j=28 ∧ a=65535) := by
  have l := small s (a/512) 0
  have r := small s (a/512) 1
  have bound : a%1024 = a%512 + 512*((a/512)%2) := by
    have half := Nat.div_div_eq_div_mul a 512 2
    have rest := Nat.mod_add_div (a/512) 2
    omega
  unfold flags
  split
  · simp only [List.mem_cons,List.not_mem_nil,portMask,or_false]; omega
  · split
    · simp only [List.mem_append,List.mem_singleton,mark]
      split <;> omega
    · split
      · simp only [List.mem_append,List.mem_singleton,mark]; omega
      · simp only [List.not_mem_nil]
        constructor
        · exact False.elim
        · intro h
          rcases h with e | e | e | e | e <;> omega

theorem mask24 (s : Statement) (a : Nat) :
    known s a 24 = if a%1024=407 then 1 else 0 := by
  have hit : 24 ∈ flags s (a/512) (a%512) ↔ a%1024=407 := by
    rw [masks _ _ _ (by decide) (by decide)]
    omega
  have eq : value s a 24 = if 24 ∈ flags s (a/512) (a%512) then 1 else 0 := by
    rw [value]
    split
    next h => rcases h with rfl|rfl <;> rfl
    next => rfl
  change (value s a 24 : Extension) = _
  simp only [eq,hit]
  split <;> first | exact Semiring.natCast_one | exact Semiring.natCast_zero

theorem mask25 (s : Statement) (a : Nat) :
    known s a 25 = if a%1024=919 then 1 else 0 := by
  have hit : 25 ∈ flags s (a/512) (a%512) ↔ a%1024=919 := by
    rw [masks _ _ _ (by decide) (by decide)]
    omega
  have eq : value s a 25 = if 25 ∈ flags s (a/512) (a%512) then 1 else 0 := by
    rw [value]
    split
    next h => rcases h with rfl|rfl <;> rfl
    next => rfl
  change (value s a 25 : Extension) = _
  simp only [eq,hit]
  split <;> first | exact Semiring.natCast_one | exact Semiring.natCast_zero

theorem mask26 (s : Statement) (a : Nat) :
    known s a 26 = if a%1024=1023 then 1 else 0 := by
  have hit : 26 ∈ flags s (a/512) (a%512) ↔ a%1024=1023 := by
    rw [masks _ _ _ (by decide) (by decide)]
    omega
  have eq : value s a 26 = if 26 ∈ flags s (a/512) (a%512) then 1 else 0 := by
    rw [value]
    split
    next h => rcases h with rfl|rfl <;> rfl
    next => rfl
  change (value s a 26 : Extension) = _
  simp only [eq,hit]
  split <;> first | exact Semiring.natCast_one | exact Semiring.natCast_zero

theorem mask27 (s : Statement) (a : Nat) :
    known s a 27 = if a=32767 then 1 else 0 := by
  have hit : 27 ∈ flags s (a/512) (a%512) ↔ a=32767 := by
    rw [masks _ _ _ (by decide) (by decide)]
    omega
  have eq : value s a 27 = if 27 ∈ flags s (a/512) (a%512) then 1 else 0 := by
    rw [value]
    split
    next h => rcases h with rfl|rfl <;> rfl
    next => rfl
  change (value s a 27 : Extension) = _
  simp only [eq,hit]
  split <;> first | exact Semiring.natCast_one | exact Semiring.natCast_zero

theorem mask28 (s : Statement) (a : Nat) :
    known s a 28 = if a=65535 then 1 else 0 := by
  have hit : 28 ∈ flags s (a/512) (a%512) ↔ a=65535 := by
    rw [masks _ _ _ (by decide) (by decide)]
    omega
  have eq : value s a 28 = if 28 ∈ flags s (a/512) (a%512) then 1 else 0 := by
    rw [value]
    split
    next h => rcases h with rfl|rfl <;> rfl
    next => rfl
  change (value s a 28 : Extension) = _
  simp only [eq,hit]
  split <;> first | exact Semiring.natCast_one | exact Semiring.natCast_zero

end
end Fastpq.Security.LedgerRows
