import Construction

/-! Explicit factors over the fixed subfield for the compensation and
the shifted group. In T=Y⁴ each pair is T²−(z+σz)T+zσz. -/
namespace FourLane
open Lean.Grind Coverage Interleave
open UniformMask (Conjugation)
variable {E : Type u} [Field E]

def conjugate (s : Conjugation E) (p : Coeff E) : Coeff E := fun i => s.σ (p i)

theorem conjugate_product (s : Conjugation E) (z : E) (p : Coeff E) :
    conjugate s (times 4 z p) = times 4 (s.σ z) (conjugate s p) := by
  funext i
  unfold conjugate times
  split <;> simp only [sub,s.times,s.zero]

theorem commute (a b : E) (p : Coeff E) :
    times 4 a (times 4 b p) = times 4 b (times 4 a p) := by
  funext i
  unfold times
  by_cases h : 4 ≤ i
  · simp only [if_pos h]
    split <;> grind
  · simp only [if_neg h]
    grind

theorem conjugate_bound (s : Conjugation E) (m : Nat) (p : Coeff E) (b : Bound m p) :
    Bound m (conjugate s p) := by
  intro i hi
  rw [conjugate,b _ hi,s.zero]

theorem product_injective (n : Nat) (z : E) (a b : Coeff E)
    (ba : Bound (4*n) a) (bb : Bound (4*n) b) (h : times 4 z a = times 4 z b) : a = b := by
  rw [← recover n a z ba,h,recover n b z bb]

theorem fixed_factor_coefficients (s : Conjugation E) (z : E) :
    s.σ (z+s.σ z) = z+s.σ z ∧ s.σ (z*s.σ z) = z*s.σ z := by
  rw [s.plus,s.times,s.twice]
  grind

/-- The residual after removing a conjugate pair from a base polynomial
has base coefficients, by uniqueness of monic division. -/
theorem fixed_residual (s : Conjugation E) (z : E) (n : Nat) (r : Coeff E)
    (b : Bound (4*n) r) (h : Base s (times 4 z (times 4 (s.σ z) r))) :
    Base s r := by
  have e : conjugate s (times 4 z (times 4 (s.σ z) r)) =
      times 4 z (times 4 (s.σ z) r) := funext h
  rw [conjugate_product, conjugate_product, s.twice, commute (s.σ z) z] at e
  have bc := conjugate_bound s _ _ b
  have d := product_injective (n+1) z _ _ (product_bound n _ _ bc) (product_bound n _ _ b) e
  have f := product_injective n _ _ _ bc b d
  exact fun i => congrFun f i

theorem base_pair_factor (s : Conjugation E) (n : Nat) (z : E)
    (ne : s.σ z ≠ z) (p : Coeff E) (bp : Bound (4*(n+2)) p)
    (hp : Base s p) (hz : Lanes (n+2) p z) :
    ∃ r, Bound (4*n) r ∧ Base s r ∧ p = times 4 z (times 4 (s.σ z) r) := by
  obtain ⟨r,b,e⟩ := pair_factor n z _ ne p bp hz (conjugate_lanes s p _ hp z hz)
  rw [e] at hp
  exact ⟨r,b,fixed_residual s z n r b hp,e⟩

/-- A group opened at two distinct conjugacy orbits has both factors. -/
theorem shifted_factor (s : Conjugation E) (n : Nat) (z w : E)
    (nz : s.σ z ≠ z) (nw : s.σ w ≠ w) (sep : w ≠ s.σ z) (ne : w ≠ z)
    (p : Coeff E) (bp : Bound (4*(n+4)) p) (hp : Base s p)
    (hz : Lanes (n+4) p z) (hw : Lanes (n+4) p w) :
    ∃ r, Bound (4*n) r ∧ Base s r ∧
      p = times 4 z (times 4 (s.σ z) (times 4 w (times 4 (s.σ w) r))) := by
  obtain ⟨u,b,h,e⟩ := base_pair_factor s (n+2) z nz p bp hp hz
  have l : Lanes (n+2) u w := by
    intro j hj
    have hit := hw j hj
    rw [e,lane_product _ _ hj _ (product_bound _ _ _ b),lane_product _ _ hj _ b] at hit
    grind
  obtain ⟨v,bv,hv,ev⟩ := base_pair_factor s n w nw u b h l
  exact ⟨v,bv,hv,by rw [e,ev]⟩

/-- The combined correction may have extension coefficients. The
conjugate pair still divides it, and the factor itself is over the base. -/
theorem correction_factor (s : Conjugation E) (rs : List E) (n : Nat) (z : E)
    (q : Coeff E) (hq : Vanish rs (n+1) (s.σ z) q) :
    ∃ r, Bound (4*n) r ∧
      times 4 z (fun i => -q i) = times 4 z (times 4 (s.σ z) r) := by
  have hn : Vanish rs (n+1) (s.σ z) (fun i => -q i) := by
    have e : (fun i => -q i) = combine (-1) 0 q q := by funext i;unfold combine;grind
    rw [e]
    exact vanish_mix _ _ _ _ _ _ _ hq hq
  refine ⟨_,divide_bound n (fun i => -q i) (s.σ z),?_⟩
  rw [exact_division n _ _ hn.1 hn.2.2]

end FourLane
