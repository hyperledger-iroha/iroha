import Scoped
import AxisFaces

/-!
A test for a fixed public-factor optimization of a product sumcheck.
Consider the early block with both selectors zero. A common factor
accounting for the entire public degree on a group of bits would force
all rows to be proportional, including each of the two-by-two faces
split between that group and the remaining bits. Earlier interpolated
bits can be specialized to their Boolean nodes when testing a symbolic
factorization. These statements concern fixed message layouts only.
-/
namespace Gap.FaceRank
open Lean.Grind
variable {K : Type} [Field K]

def slope (t : K) (j : Nat) :=
  Interval.layout t 20 (Panel.base+32) (Interval.forbidden 493727) j

private theorem pow_nonzero (t : K) (ht : t ≠ 0) (j : Nat) : t^j ≠ 0 := by
  induction j with
  | zero => rw [Semiring.pow_zero]; exact Ne.symm Field.zero_ne_one
  | succ j ih =>
    rw [Semiring.pow_succ]
    exact fun h => ht (cancel_product ih h)

theorem active (t : K) (ht : t ≠ 0) (j : Nat) (hj : j < 2^20) :
    slope t j ≠ 0 ↔ AxisFaces.mask j = true := by
  have large : j < 2^(20+1) := Nat.lt_trans hj (by decide)
  have low : j < 1048576 := hj
  unfold slope Interval.layout Stack.four Stack.join
  simp only [if_pos large,if_pos hj,Interval.physical t 493727 j (by decide) low]
  have eq : Panel.base+32 = 1048480 := by decide
  rw [eq, Interval.atom, AxisFaces.mask]
  by_cases atPad : j = 1048480
  · subst j
    have live : Interval.exclude 493727 1048480 = false := by decide
    have nz := pow_nonzero t ht (2^20+1)
    simp only [live, Bool.false_eq_true, if_false, if_true, decide_true, Bool.or_true]
    exact iff_true_intro ((show ∀ x : K, x ≠ 0 → 0 + -x * 1 ≠ 0 by intro x h; grind) _ nz)
  · have nz := pow_nonzero t ht j
    cases e : Interval.exclude 493727 j <;> simp [atPad] <;> grind

def minor (w : Nat → K) (a b c d : Nat) := w a*w d - w b*w c

private theorem mul_active (x y : K) : x*y ≠ 0 ↔ x ≠ 0 ∧ y ≠ 0 := by
  constructor
  · intro h
    constructor <;> intro eq <;> apply h <;> rw [eq] <;> grind
  · exact fun h e => h.2 (cancel_product h.1 e)

theorem tilted (t : K) (ht : t ≠ 0) (i j : Nat) (hij : i < j) (hj : j < 20) (ok : i ≠ 0 ∨ j ≠ 2) :
    ∃ k : Nat, k.testBit i = false ∧ k.testBit j = false ∧ k+2^i+2^j < 2^20 ∧
      minor (slope t) k (k+2^i) (k+2^j) (k+2^i+2^j) ≠ 0 := by
  obtain ⟨k,ki,kj,bd,mask⟩ := AxisFaces.faces i j hij hj ok
  refine ⟨k,ki,kj,bd,?_⟩
  have ma := mul_active (slope t k) (slope t (k+2^i+2^j))
  have mb := mul_active (slope t (k+2^i)) (slope t (k+2^j))
  have pi : 0 < 2^i := Nat.pow_pos (by decide)
  have pj : 0 < 2^j := Nat.pow_pos (by decide)
  rw [active t ht k (by omega),active t ht _ bd,← Bool.and_eq_true] at ma
  rw [active t ht (k+2^i) (by omega),active t ht (k+2^j) (by omega),← Bool.and_eq_true] at mb
  intro e
  unfold minor at e
  have same : slope t k * slope t (k+2^i+2^j) = slope t (k+2^i) * slope t (k+2^j) := by grind
  rw [same] at ma
  exact mask (Bool.eq_iff_iff.mpr (ma.symm.trans mb))

def determinant (w v : Nat → K) (a b c d : Nat) : Polynomial K :=
  [(2,minor v a b c d),
   (1,w a*v d + v a*w d - w b*v c - v b*w c),
   (0,minor w a b c d)]

theorem expansion (w : Nat → K) (t η : K) (a b c d : Nat) :
    ev (determinant w (slope t) a b c d) η =
      minor (Scoped.amend w 493655 t η) a b c d := by
  simp only [determinant,ev,minor,Scoped.amend,slope,show 493655+72 = 493727 by decide,
    Semiring.pow_zero,Semiring.pow_succ]
  grind

/-- For any choice of the original weights, at most two distinct η
    can annul the selected determinant for this certified pair of bits. -/
theorem exceptions (w : Nat → K) (t : K) (ht : t ≠ 0) (i j : Nat)
    (hij : i < j) (hj : j < 20) (ok : i ≠ 0 ∨ j ≠ 2) :
    ∃ k : Nat, k.testBit i = false ∧ k.testBit j = false ∧ k+2^i+2^j < 2^20 ∧
    ∀ xs : List K, xs.Nodup →
      (∀ η ∈ xs, minor (Scoped.amend w 493655 t η) k (k+2^i) (k+2^j) (k+2^i+2^j) = 0) →
      xs.length ≤ 2 := by
  obtain ⟨k,ki,kj,bd,nz⟩ := tilted t ht i j hij hj ok
  refine ⟨k,ki,kj,bd,?_⟩
  intro xs nd h
  apply roots_bound (p := determinant w (slope t) k (k+2^i) (k+2^j) (k+2^i+2^j)) (j := 2) _ _ nd
  · intro η member
    rw [expansion]; exact h η member
  · intro x hx
    simp only [determinant,List.mem_cons,List.not_mem_nil,or_false] at hx
    rcases hx with rfl|rfl|rfl <;> simp
  · simp only [determinant,coeff,if_true,if_neg (by decide : (1:Nat) ≠ 2),
      if_neg (by decide : (0:Nat) ≠ 2)]
    grind

theorem shared_factor (w : Nat → K) (a b c d : Nat)
    (f₀ f₁ r₀ r₁ : K) (ha : w a = f₀*r₀) (hb : w b = f₁*r₀)
    (hc : w c = f₀*r₁) (hd : w d = f₁*r₁) :
    minor w a b c d = 0 := by
  rw [minor,ha,hb,hc,hd]
  grind

end Gap.FaceRank
#print axioms Gap.FaceRank.active
#print axioms Gap.FaceRank.tilted
#print axioms Gap.FaceRank.expansion
#print axioms Gap.FaceRank.exceptions
#print axioms Gap.FaceRank.shared_factor
