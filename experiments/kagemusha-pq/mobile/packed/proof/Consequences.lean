import Geometric

/-! Additional bounds, a pointwise corollary, and unused stride lanes. -/
namespace Interleave
open Lean.Grind Coverage
variable {F : Type u} [Field F]

/-- Every finite quotient already obeys the natural bound. Descend by
one stride from its supplied finite bound, using the high equations. -/
theorem forced_bound (w n m : Nat) (pos : 0 < w) (p : Columns F) (y : Coeff F)
    (z : F) (d : Coeff F) (bp : Narrow w n p) (bd : Bound m d)
    (e : Equation w (pack w p) y z d) : Bound (w*(n-1)) d := by
  have step (i : Nat) (hi : w*(n-1) ≤ i) : d i = z*d (i+w) := by
    have bound : w*n ≤ i+w := by
      cases n with
      | zero => rw [Nat.mul_zero]; omega
      | succ n =>
        rw [show n+1-1=n by omega] at hi
        rw [Nat.mul_succ]
        omega
    have h := e (i+w)
    rw [packed_bound _ _ pos _ bp _ bound, remainder_bound w y _ (by omega), times,
        if_pos (by omega), Nat.add_sub_cancel] at h
    grind
  have drop (r i : Nat) (hi : w*(n-1) ≤ i) (hr : m ≤ i+r) : d i = 0 := by
    induction r generalizing i with
    | zero => exact bd i (by omega)
    | succ r ih =>
      rw [step i hi, ih (i+w) (by omega) (by omega)]
      grind
  intro i hi
  exact drop m i hi (by omega)

theorem finite_iff (w n m : Nat) (pos : 0 < w) (p : Columns F) (y : Coeff F)
    (z : F) (d : Coeff F) (bp : Narrow w n p) (bd : Bound m d) :
    Equation w (pack w p) y z d ↔
      Accepts w n p y z ∧ d = pack w (quotients n p z) := by
  constructor
  · intro h
    exact (packing_iff w n pos p y z d bp (forced_bound w n m pos p y z d bp bd h)).mp h
  · rintro ⟨hy,rfl⟩
    exact (packing_iff w n pos p y z _ bp (quotient_packed_bound w n pos p z)).mpr ⟨hy,rfl⟩

theorem eval_sub (n : Nat) (p q : Coeff F) (x : F) :
    eval n (fun i => p i - q i) x = eval n p x - eval n q x := by
  induction n with
  | zero => simp only [eval]; grind
  | succ n ih => simp only [eval, ih]; grind

/-- The formal theorem implies the evaluated equality at every field point.
The coefficient criterion does not infer polynomial equality from one value. -/
theorem evaluate_equation (w n m : Nat) (pos : 0 < w) (p : Columns F) (y : Coeff F)
    (z : F) (d : Coeff F) (bp : Narrow w n p) (bd : Bound m d)
    (e : Equation w (pack w p) y z d) (x : F) :
    eval (w*n) (pack w p) x - eval w (remainder w y) x =
      (x^w - z) * eval (w*(n-1)) d x := by
  obtain ⟨ok, rfl⟩ := (finite_iff w n m pos p y z d bp bd).mp e
  rw [packed_eval, remainder_eval, packed_eval, ← eval_sub, ← eval_scale]
  apply eval_congr
  intro j hj
  rw [ok j hj]
  exact quotient_eval n (p j) (x^w) z (bp j hj)

/-- Either the active columns or a polynomial identically zero. -/
def padded (r : Nat) (p : Columns F) : Columns F :=
  fun j => if j < r then p j else fun _ => 0

theorem padded_bound (r w n : Nat) (p : Columns F) (b : Narrow r n p) :
    Narrow w n (padded r p) := by
  intro j _ k hk
  unfold padded
  split
  · next h => exact b j h k hk
  · rfl

theorem padded_accepts (r w n : Nat) (le : r ≤ w) (p : Columns F) (y : Coeff F) (z : F) :
    Accepts w n (padded r p) (remainder r y) z ↔ Accepts r n p y z := by
  constructor
  · intro h j hj
    have e := h j (by omega)
    rw [remainder, if_pos hj, values, padded, if_pos hj] at e
    exact e
  · intro h j _
    by_cases hj : j < r
    · rw [remainder, if_pos hj, values, padded, if_pos hj]
      exact h j hj
    · rw [remainder, if_neg hj, values, padded, if_neg hj, eval_zero]

theorem padding_iff (r w n : Nat) (pos : 0 < w) (le : r ≤ w) (p : Columns F)
    (y : Coeff F) (z : F) (bp : Narrow r n p) :
    (∃ d, Bound (w*(n-1)) d ∧
       Equation w (pack w (padded r p)) (remainder r y) z d) ↔ Accepts r n p y z := by
  rw [exists_iff w n pos _ _ _ (padded_bound r w n p bp), padded_accepts r w n le]

theorem empty_lane (r w n : Nat) (p : Columns F) (z : F) (j k : Nat)
    (unused : r ≤ j) (inside : j < w) :
    pack w (padded r p) (w*k+j) = 0 ∧
      pack w (quotients n (padded r p) z) (w*k+j) = 0 := by
  rw [read_pack _ _ _ _ inside, read_pack _ _ _ _ inside, quotients, quotient,
      padded, if_neg (by omega)]
  exact ⟨rfl,eval_zero _ _⟩

theorem padded_geometric (r w n : Nat) (pos : 0 < w) (le : r ≤ w) (hn : 2 ≤ n)
    (p : Columns F) (y v : Coeff F) (z g : F) (ne : g*z ≠ z) (bp : Narrow r n p) :
    (∃ d, Bound (w*(n-2)) d ∧ TwoEquation w (pack w (padded r p))
      (remainder r y) (remainder r v) z (g*z) d) ↔
        Accepts r n p y z ∧ Accepts r n p v (g*z) := by
  rw [geometric_iff w n pos hn _ _ _ _ _ ne (padded_bound r w n p bp),
      padded_accepts r w n le, padded_accepts r w n le]

/-- Counts of coefficient slots for the padded n=32768 shapes. -/
theorem slot_counts :
    64*32768 = 2097152 ∧ 64*(32768-1) = 2097088 ∧ 64*(32768-2) = 2097024 ∧
    16*32768 = 524288 ∧ 16*(32768-1) = 524272 ∧ 16*(32768-2) = 524256 := by
  decide

end Interleave
