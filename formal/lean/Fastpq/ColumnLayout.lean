import Std

/-! The complete q77 row has 342 positions. Its two disjoint ordered index
tables select all 41 fixed columns and 301 authenticated witness columns. -/

-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const PUBLIC_COLUMNS:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::const fn committed_columns()
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn project_base_row(
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn reconstruct_at<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/deep_masked_quotient.rs::fn reconstruct(

namespace Fastpq.PublicColumns

def publicIndex (i : Fin 41) : Fin 342 :=
  ⟨if i.val < 4 then 32+i.val else if i.val < 15 then 49+i.val else 261+i.val, by split <;> (try split) <;> omega⟩

def committedIndex (i : Fin 301) : Fin 342 :=
  ⟨if i.val < 32 then i.val else if i.val < 49 then i.val+4 else if i.val < 261 then i.val+15 else i.val+41,
    by split <;> (try split) <;> (try split) <;> omega⟩

/-- The inverse lookup for scattering the two ordered arrays. -/
def slot (i : Fin 342) : Sum (Fin 41) (Fin 301) :=
  if a : i.val < 32 then .inr ⟨i.val, by omega⟩
  else if b : i.val < 36 then .inl ⟨i.val-32, by omega⟩
  else if c : i.val < 53 then .inr ⟨i.val-4, by omega⟩
  else if d : i.val < 64 then .inl ⟨i.val-49, by omega⟩
  else if e : i.val < 276 then .inr ⟨i.val-15, by omega⟩
  else if f : i.val < 302 then .inl ⟨i.val-261, by omega⟩
  else .inr ⟨i.val-41, by omega⟩

theorem public_slot (i : Fin 41) : slot (publicIndex i) = .inl i := by
  have all : ∀ j : Fin 41, slot (publicIndex j) = .inl j := by decide
  exact all i

set_option maxRecDepth 4096 in
theorem committed_slot (i : Fin 301) : slot (committedIndex i) = .inr i := by
  have all : ∀ j : Fin 301, slot (committedIndex j) = .inr j := by decide
  exact all i

set_option maxRecDepth 4096 in
theorem index_slot (i : Fin 342) : (slot i).elim publicIndex committedIndex = i := by
  have all : ∀ j : Fin 342, (slot j).elim publicIndex committedIndex = j := by decide
  exact all i

def reconstruct {V : Type u} (publicCells : Fin 41 → V) (committed : Fin 301 → V) (i : Fin 342) : V :=
  (slot i).elim publicCells committed

theorem reconstruct_recovers {V : Type u} (row : Fin 342 → V) (known : Fin 41 → V)
    (checked : ∀ i, row (publicIndex i) = known i) :
    reconstruct known (row ∘ committedIndex) = row := by
  funext i
  have eq := index_slot i
  unfold reconstruct
  cases hs : slot i with
  | inl p => rw [hs] at eq; exact (checked p).symm.trans (congrArg row eq)
  | inr c => rw [hs] at eq; exact congrArg row eq

theorem reconstruct_map {A : Type u} {B : Type v} (f : A → B) (p : Fin 41 → A) (c : Fin 301 → A) :
    reconstruct (f ∘ p) (f ∘ c) = f ∘ reconstruct p c := by
  funext i
  simp only [Function.comp_apply, reconstruct]
  cases slot i <;> rfl

end Fastpq.PublicColumns
