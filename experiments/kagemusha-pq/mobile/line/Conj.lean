import PowerRows

/-!
Fix a quadratic field and its conjugation. An element belongs to the
base field precisely when it is fixed by conjugation. Split extension
coefficients between even and odd mask columns via the first column
interpolation coordinate. No discrete probability assertion is made.
-/
namespace RankTwo.Coupled
open Lean.Grind Setup RankTwo.Rows

structure Conj (K : Type u) [Field K] where
  app : K → K
  add : ∀ x y, app (x+y) = app x + app y
  sub : ∀ x y, app (x-y) = app x - app y
  mul : ∀ x y, app (x*y) = app x * app y
  div : ∀ x y, app (x/y) = app x / app y
  zero : app 0 = 0
  one : app 1 = 1
  twice : ∀ x, app (app x) = x

variable {K : Type u} [Field K] (s : Conj K)

def slope (r p : K) := (p - s.app p)/(r - s.app r)
def even (r p : K) := p - r * slope s r p
def odd (r p : K) := even s r p + slope s r p

theorem split (r p : K) (nz : r - s.app r ≠ 0) :
    (1-r)*even s r p + r*odd s r p = p ∧
    s.app (even s r p) = even s r p ∧ s.app (odd s r p) = odd s r p := by
  have unit : (r-s.app r)*(r-s.app r)⁻¹=1 := by grind
  have unit' : (s.app r-r)*(s.app r-r)⁻¹=1 := by
    have t : s.app r-r ≠ 0 := by grind
    grind
  have t : s.app (slope s r p) = slope s r p := by
    simp only [slope,s.div,s.sub,s.twice]
    grind
  have h : s.app (even s r p) = even s r p := by
    simp only [even,s.sub,s.mul,t]
    unfold slope
    grind
  simp only [odd,s.add,h,t]
  unfold even
  grind

private theorem total_conj (n : Nat) (v : Table K n) :
    s.app (total n v) = total n (fun i => s.app (v i)) := by
  induction n with
  | zero => rfl
  | succ n ih => simp only [total,s.add,ih]

private theorem map_power (x : K) (i : Nat) : s.app (x^i) = (s.app x)^i := by
  induction i with
  | zero => simp only [Semiring.pow_zero,s.one]
  | succ i ih => simp only [Semiring.pow_succ,s.mul,ih]

private theorem dot_conj (n : Nat) (v : Table K n) (x : K) :
    dot n (fun i => s.app (v i)) (powers n x) =
      s.app (dot n v (powers n (s.app x))) := by
  simp only [dot,powers,total_conj,s.mul,map_power,s.twice]

private theorem dot_blend (n : Nat) (v w q : Table K n) (r : K) :
    dot n (fun i => (1-r)*v i + r*w i) q =
      (1-r)*dot n v q + r*dot n w q := by
  simp only [dot,← total_scale,← total_add]
  congr 1
  funext i
  grind

/-- The two base-field tables vanish separately at any point where the
    input vanishes both there and at its conjugate. -/
theorem parts_zero (n : Nat) (r x : K) (v : Table K n)
    (nz : r - s.app r ≠ 0)
    (hv : dot n v (powers n x) = 0)
    (hs : dot n v (powers n (s.app x)) = 0) :
    dot n (fun i => even s r (v i)) (powers n x) = 0 ∧
    dot n (fun i => odd s r (v i)) (powers n x) = 0 := by
  let a := fun i => even s r (v i)
  let b := fun i => odd s r (v i)
  have left : (1-r)*dot n a (powers n x) + r*dot n b (powers n x) = 0 := by
    rw [← dot_blend,← hv]
    congr 1
    funext i
    exact (split s r (v i) nz).1
  have right : (1-s.app r)*dot n a (powers n x) + s.app r*dot n b (powers n x) = 0 := by
    rw [← dot_blend,← s.zero,← hs,← dot_conj]
    congr 1
    funext i
    have e := split s r (v i) nz
    have d := congrArg s.app e.1
    simp only [s.add,s.mul,s.sub,s.one,e.2.1,e.2.2] at d
    exact d
  have unit : (r-s.app r)*(r-s.app r)⁻¹=1 := by grind
  change dot n a (powers n x) = 0 ∧ dot n b (powers n x) = 0
  grind

#print axioms split
#print axioms parts_zero
end RankTwo.Coupled
