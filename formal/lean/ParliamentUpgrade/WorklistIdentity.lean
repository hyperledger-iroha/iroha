import ParliamentUpgrade.WorklistSource
import Init.Data.List.Lex
import Init.Data.Vector.Lemmas

/-! Change-set identifiers use Rust's derived order on a fixed-size byte array.
The natural-number representation preserves equality and the array's lexicographic
comparison, including identifiers with leading zero bytes. -/
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub struct ChangeSetId(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.WorklistIdentity

abbrev Byte := Fin 256

/-- The unsigned big-endian value of the array's bytes. -/
def value : List Byte → Nat
  | [] => 0
  | a :: xs => a.val * 256 ^ xs.length + value xs

theorem value_bound (xs : List Byte) : value xs < 256 ^ xs.length := by
  induction xs with
  | nil => decide
  | cons a xs ih =>
    have top := Nat.mul_le_mul_right (256 ^ xs.length) a.isLt
    simp only [value, List.length_cons, Nat.pow_succ]
    rw [Nat.mul_comm (256 ^ xs.length) 256]
    rw [Nat.succ_mul] at top
    omega

private theorem smaller_head {a b : Byte} {xs ys : List Byte}
    (same : xs.length = ys.length) (lt : a.val < b.val) :
    value (a :: xs) < value (b :: ys) := by
  have top := Nat.mul_le_mul_right (256 ^ ys.length) lt
  rw [Nat.succ_mul] at top
  have bound := value_bound xs
  rw [same] at bound
  simp only [value, same]
  omega

theorem lex_iff {xs ys : List Byte} (same : xs.length = ys.length) :
    List.Lex (· < ·) xs ys ↔ value xs < value ys := by
  induction xs generalizing ys with
  | nil => cases ys <;> simp_all [value]
  | cons a xs ih =>
    cases ys with
    | nil => simp at same
    | cons b ys =>
      have len := Nat.succ.inj same
      rw [List.cons_lex_cons_iff]
      rcases Nat.lt_trichotomy a.val b.val with lt | eq | gt
      · exact iff_of_true (Or.inl lt) (smaller_head len lt)
      · have ab : a = b := Fin.ext eq
        subst b
        simp [value, len, ih len]
      · have back := smaller_head len.symm gt
        have no : ¬a < b := Nat.not_lt_of_ge (Nat.le_of_lt gt)
        have ne : a ≠ b := by rintro rfl; exact (Nat.lt_irrefl _ gt)
        simp [no, ne, Nat.not_lt_of_ge (Nat.le_of_lt back)]

theorem identity_eq_iff {xs ys : List Byte} (same : xs.length = ys.length) :
    value xs = value ys ↔ xs = ys := by
  induction xs generalizing ys with
  | nil => cases ys <;> simp_all
  | cons a xs ih =>
    cases ys with
    | nil => simp at same
    | cons b ys =>
      have len := Nat.succ.inj same
      constructor
      · intro v
        rcases Nat.lt_trichotomy a.val b.val with lt | eq | gt
        · exact False.elim ((Nat.ne_of_lt (smaller_head len lt)) v)
        · obtain rfl := Fin.ext eq
          have tail : value xs = value ys := by simpa [value, len] using v
          rw [(ih len).mp tail]
        · exact False.elim ((Nat.ne_of_lt (smaller_head len.symm gt)) v.symm)
      · exact congrArg value

/-- The comparison consumed by the merge sort agrees with Rust tuple order on a
height and a byte array of any fixed width. ChangeSetId uses width 32. -/
theorem tuple_order (h k : Nat) (a b : Vector Byte width) :
    Worklist.order (h, value a.toList) (k, value b.toList) = true ↔
    h < k ∨ (h = k ∧ (List.Lex (· < ·) a.toList b.toList ∨ a = b)) := by
  have len : a.toList.length = b.toList.length := by simp
  simp only [Worklist.order, decide_eq_true_eq, lex_iff len, ← Vector.toList_inj,
    ← identity_eq_iff len]
  omega

theorem tuple_eq (h k : Nat) (a b : Vector Byte width) :
    (h, value a.toList) = (k, value b.toList) ↔ (h, a) = (k, b) := by
  have len : a.toList.length = b.toList.length := by simp
  simp [Prod.mk.injEq, identity_eq_iff len, Vector.toList_inj]

def project (key : Nat × Vector Byte width) : Worklist.Key := (key.1, value key.2.toList)

def arrayOrder (a b : Nat × Vector Byte width) : Bool :=
  decide (a.1 < b.1 ∨ (a.1 = b.1 ∧ (List.Lex (· < ·) a.2.toList b.2.toList ∨ a.2 = b.2)))

/-- Sorting the original tuple keys and then projecting yields the very list of
numeric keys used for native row lookups, even when several effective heights coincide. -/
theorem sort_projects (ks : List (Nat × Vector Byte width)) :
    (ks.mergeSort arrayOrder).map project = (ks.map project).mergeSort Worklist.order := by
  apply List.map_mergeSort
  rintro ⟨h, a⟩ _ ⟨k, b⟩ _
  apply Bool.eq_iff_iff.mpr
  simpa only [arrayOrder, project, decide_eq_true_eq] using (tuple_order h k a b).symm

end ParliamentUpgrade.WorklistIdentity
