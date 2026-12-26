import Synthetic

/-!
The coefficient at w*k+j stores coefficient k from column j. The formal
monic product shifts by w slots, preserving every residue class.
-/
namespace Interleave
open Lean.Grind Coverage
variable {F : Type u} [Field F]

abbrev Columns (F : Type u) := Nat → Coeff F

def pack (w : Nat) (p : Columns F) : Coeff F := fun t => p (t%w) (t/w)
def slice (w : Nat) (a : Coeff F) (j : Nat) : Coeff F := fun k => a (w*k+j)
def Narrow (w n : Nat) (p : Columns F) := ∀ j, j < w → Bound n (p j)

def values (n : Nat) (p : Columns F) (z : F) : Coeff F := fun j => eval n (p j) z
def quotients (n : Nat) (p : Columns F) (z : F) : Columns F :=
  fun j => quotient n (p j) z

def Accepts (w n : Nat) (p : Columns F) (y : Coeff F) (z : F) :=
  ∀ j, j < w → y j = values n p z j

/-- The canonical length-w remainder. -/
def remainder (w : Nat) (y : Coeff F) : Coeff F := fun t => if t < w then y t else 0

/-- Formal multiplication by X^w−z. -/
def times (w : Nat) (z : F) (d : Coeff F) : Coeff F := fun t =>
  (if w ≤ t then d (t-w) else 0) - z*d t

def Equation (w : Nat) (a y : Coeff F) (z : F) (d : Coeff F) : Prop :=
  ∀ t, a t - remainder w y t = times w z d t

omit [Field F] in
theorem read_pack (w : Nat) (p : Columns F) (j k : Nat) (hj : j < w) :
    pack w p (w*k+j) = p j k := by
  unfold pack
  rw [Nat.mul_add_mod, Nat.mod_eq_of_lt hj, Nat.mul_add_div (by omega),
      Nat.div_eq_of_lt hj, Nat.add_zero]

omit [Field F] in
theorem slice_pack (w : Nat) (p : Columns F) (j : Nat) (hj : j < w) :
    slice w (pack w p) j = p j := by
  funext k
  exact read_pack w p j k hj

omit [Field F] in
theorem pack_slice (w : Nat) (a : Coeff F) :
    pack w (slice w a) = a := by
  funext i
  unfold pack slice
  rw [Nat.div_add_mod]

omit [Field F] in
theorem ext (w : Nat) (pos : 0 < w) (a b : Coeff F)
    (e : ∀ j, j < w → slice w a j = slice w b j) : a = b := by
  have same : pack w (slice w a) = pack w (slice w b) := by
    funext i
    unfold pack
    rw [e _ (Nat.mod_lt i pos)]
  rwa [pack_slice, pack_slice] at same

omit [Field F] in
theorem injective (w : Nat) (pos : 0 < w) (p q : Columns F) :
    pack w p = pack w q ↔ ∀ j, j < w → p j = q j := by
  constructor
  · intro h j hj
    rw [← slice_pack w p j hj, ← slice_pack w q j hj, h]
  · intro h
    funext i
    unfold pack
    rw [h _ (Nat.mod_lt i pos)]

theorem packed_bound (w n : Nat) (pos : 0 < w) (p : Columns F)
    (bp : Narrow w n p) : Bound (w*n) (pack w p) := by
  intro t ht
  apply bp _ (Nat.mod_lt t pos)
  rw [Nat.le_div_iff_mul_le pos, Nat.mul_comm]
  exact ht

theorem slice_bound (w n : Nat) (a : Coeff F) (ba : Bound (w*n) a) (j : Nat) :
    Bound n (slice w a j) := by
  intro k hk
  apply ba
  exact Nat.le_trans (Nat.mul_le_mul_left w hk) (Nat.le_add_right _ _)

theorem packed_bound_iff (w n : Nat) (pos : 0 < w) (p : Columns F) :
    Bound (w*n) (pack w p) ↔ Narrow w n p := by
  refine ⟨?_, packed_bound w n pos p⟩
  intro h j hj
  rw [← slice_pack w p j hj]
  exact slice_bound w n _ h j

theorem remainder_bound (w : Nat) (y : Coeff F) : Bound w (remainder w y) := by
  intro t ht
  rw [remainder, if_neg (by omega)]

theorem times_bound (w m : Nat) (z : F) (d : Coeff F) (bd : Bound m d) :
    Bound (m+w) (times w z d) := by
  intro t ht
  rw [times, if_pos (by omega), bd (t-w) (by omega), bd t (by omega)]
  grind

theorem narrow_q (w n : Nat) (p : Columns F) (z : F) :
    Narrow w (n-1) (quotients n p z) := by
  intro j _
  exact quotient_bound _ _ _

theorem quotient_packed_bound (w n : Nat) (pos : 0 < w) (p : Columns F) (z : F) :
    Bound (w*(n-1)) (pack w (quotients n p z)) :=
  packed_bound w (n-1) pos _ (narrow_q w n p z)

/-- Expansion A(X)=∑ X^j P_j(X^w), with no assumptions about roots. -/
theorem packed_eval (w n : Nat) (p : Columns F) (x : F) :
    eval (w*n) (pack w p) x = eval w (values n p (x^w)) x := by
  rw [← restriction_on_coset w n (pack w p) (x^w) x rfl]
  apply eval_congr
  intro j hj
  unfold restriction values
  apply eval_congr
  intro k _
  exact read_pack w p j k hj

theorem remainder_eval (w : Nat) (y : Coeff F) (x : F) :
    eval w (remainder w y) x = eval w y x := by
  apply eval_congr
  intro t ht
  rw [remainder, if_pos ht]

/-- Sending all slots through one stride preserves the one-column recurrence. -/
theorem split_equation (w : Nat) (pos : 0 < w) (p : Columns F) (y : Coeff F)
    (z : F) (d : Coeff F) :
    Equation w (pack w p) y z d ↔
      ∀ j, j < w → ColumnEq (p j) (y j) z (slice w d j) := by
  have low (j : Nat) (hj : j < w) :
      pack w p (w*0+j) - remainder w y (w*0+j) = times w z d (w*0+j) ↔
      p j 0 - y j = 0 - z*slice w d j 0 := by
    rw [read_pack w p j 0 hj, remainder, times, slice, Nat.mul_zero, Nat.zero_add,
      if_pos hj, if_neg (by omega)]
  have high (j k : Nat) (hj : j < w) :
      pack w p (w*(k+1)+j) - remainder w y (w*(k+1)+j) = times w z d (w*(k+1)+j) ↔
      p j (k+1) = slice w d j k - z*slice w d j (k+1) := by
    rw [read_pack w p j (k+1) hj, remainder, times, slice, slice, Nat.mul_succ,
        if_neg (by omega), if_pos (by omega), show w*k+w+j-w = w*k+j by omega]
    grind
  constructor
  · intro h j hj
    exact ⟨(low j hj).mp (h _), fun k => (high j k hj).mp (h _)⟩
  · intro h t
    have all (j k : Nat) (hj : j < w) :
        pack w p (w*k+j) - remainder w y (w*k+j) = times w z d (w*k+j) := by
      cases k with
      | zero => exact (low j hj).mpr (h j hj).1
      | succ k => exact (high j k hj).mpr ((h j hj).2 k)
    have e := all (t%w) (t/w) (Nat.mod_lt t pos)
    rwa [Nat.div_add_mod] at e

/-- Coefficient equality implies every claim and the entire bounded
quotient. The reverse implication constructs the polynomial identity. -/
theorem packing_iff (w n : Nat) (pos : 0 < w) (p : Columns F) (y : Coeff F)
    (z : F) (d : Coeff F) (bp : Narrow w n p) (bd : Bound (w*(n-1)) d) :
    Equation w (pack w p) y z d ↔
      Accepts w n p y z ∧ d = pack w (quotients n p z) := by
  rw [split_equation w pos]
  constructor
  · intro h
    have e (j : Nat) (hj : j < w) :=
      (column_iff n _ _ z (y j) (bp j hj) (slice_bound w (n-1) d bd j)).mp (h j hj)
    refine ⟨fun j hj => (e j hj).1, ext w pos _ _ ?_⟩
    intro j hj
    rw [slice_pack _ _ _ hj]
    exact (e j hj).2
  · rintro ⟨ok,rfl⟩ j hj
    rw [slice_pack _ _ _ hj, ok j hj]
    exact canonical n _ z (bp j hj)

theorem exists_iff (w n : Nat) (pos : 0 < w) (p : Columns F) (y : Coeff F)
    (z : F) (bp : Narrow w n p) :
    (∃ d, Bound (w*(n-1)) d ∧ Equation w (pack w p) y z d) ↔ Accepts w n p y z := by
  constructor
  · rintro ⟨d,bd,h⟩
    exact ((packing_iff w n pos p y z d bp bd).mp h).1
  · intro h
    have bd := quotient_packed_bound w n pos p z
    exact ⟨_,bd,(packing_iff w n pos p y z _ bp bd).mpr ⟨h,rfl⟩⟩

end Interleave
