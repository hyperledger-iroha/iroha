import Packing

/-!
Two openings of exactly the same columns, in Newton form. Multiplication
by a binomial is a coefficient shift minus a scalar multiplication. The only
division is by the difference of the two original evaluation points.
-/
namespace Interleave
open Lean.Grind Coverage
variable {F : Type u} [Field F]

def slopes (y v : Coeff F) (z t : F) : Coeff F :=
  fun j => (v j - y j)/(t-z)

/-- The lower-degree intermediate quotient R₁ + (X^w−t)D. -/
def restore (w : Nat) (s : Coeff F) (t : F) (d : Coeff F) : Coeff F :=
  fun i => remainder w s i + times w t d i

/-- Formal equality A−R₀ = (X^w−z)(R₁ + (X^w−t)D). -/
def TwoEquation (w : Nat) (a y v : Coeff F) (z t : F) (d : Coeff F) : Prop :=
  Equation w a y z (restore w (slopes y v z t) t d)

def twice (n : Nat) (p : Columns F) (z t : F) : Columns F :=
  quotients (n-1) (quotients n p z) t

theorem restore_bound (w n : Nat) (hn : 2 ≤ n) (s : Coeff F) (t : F)
    (d : Coeff F) (bd : Bound (w*(n-2)) d) :
    Bound (w*(n-1)) (restore w s t d) := by
  have h : w*(n-1) = w*(n-2) + w := by
    rw [show n-1 = n-2+1 by omega, Nat.mul_succ]
  intro i hi
  rw [h] at hi
  rw [restore, remainder_bound w s i (by omega), times_bound _ _ t d bd i hi]
  grind

theorem restore_iff (w : Nat) (s : Coeff F) (t : F) (d a : Coeff F) :
    restore w s t d = a ↔ Equation w a s t d := by
  constructor
  · intro h i
    have e := congrFun h i
    unfold restore at e
    grind
  · intro h
    funext i
    have e := h i
    unfold restore
    grind

theorem slopes_iff (w n : Nat) (p : Columns F) (y v : Coeff F) (z t : F)
    (bp : Narrow w n p) (hy : Accepts w n p y z) (ne : t ≠ z) :
    Accepts w (n-1) (quotients n p z) (slopes y v z t) t ↔ Accepts w n p v t := by
  have at_j (j : Nat) (hj : j < w) :
      slopes y v z t j = values (n-1) (quotients n p z) t j ↔ v j = values n p t j := by
    have e := quotient_eval n (p j) t z (bp j hj)
    have known := hy j hj
    unfold values at known
    unfold slopes values quotients
    have cancel : (v j-y j)/(t-z)*(t-z) = v j-y j := by grind
    constructor
    · intro h
      grind
    · intro h
      rw [h, known, slope_eval _ _ _ _ (bp j hj) ne]
  exact ⟨fun h j hj => (at_j j hj).mp (h j hj),fun h j hj => (at_j j hj).mpr (h j hj)⟩

theorem two_iff (w n : Nat) (pos : 0 < w) (hn : 2 ≤ n)
    (p : Columns F) (y v : Coeff F) (z t : F) (ne : t ≠ z)
    (d : Coeff F) (bp : Narrow w n p) (bd : Bound (w*(n-2)) d) :
    TwoEquation w (pack w p) y v z t d ↔
      Accepts w n p y z ∧ Accepts w n p v t ∧ d = pack w (twice n p z t) := by
  have b1 := restore_bound w n hn (slopes y v z t) t d bd
  have b2 : Bound (w*(n-1-1)) d := by rw [show n-1-1=n-2 by omega];exact bd
  rw [TwoEquation, packing_iff w n pos p y z _ bp b1, restore_iff,
      packing_iff w (n-1) pos (quotients n p z) _ t d (narrow_q w n p z) b2]
  constructor
  · rintro ⟨hy,hs,hd⟩
    exact ⟨hy,(slopes_iff w n p y v z t bp hy ne).mp hs,hd⟩
  · rintro ⟨hy,hv,hd⟩
    exact ⟨hy,(slopes_iff w n p y v z t bp hy ne).mpr hv,hd⟩

/-- The two points z and g*z require only g*z ≠ z. -/
theorem geometric_iff (w n : Nat) (pos : 0 < w) (hn : 2 ≤ n)
    (p : Columns F) (y v : Coeff F) (z g : F) (ne : g*z ≠ z) (bp : Narrow w n p) :
    (∃ d, Bound (w*(n-2)) d ∧ TwoEquation w (pack w p) y v z (g*z) d) ↔
      Accepts w n p y z ∧ Accepts w n p v (g*z) := by
  constructor
  · rintro ⟨d,bd,h⟩
    have valid := (two_iff w n pos hn p y v z _ ne d bp bd).mp h
    exact ⟨valid.1,valid.2.1⟩
  · rintro ⟨hy,hv⟩
    have bd := quotient_packed_bound w (n-1) pos (quotients n p z) (g*z)
    rw [show n-1-1 = n-2 by omega] at bd
    exact ⟨_,bd,(two_iff w n pos hn p y v z _ ne _ bp bd).mpr ⟨hy,hv,rfl⟩⟩

end Interleave
