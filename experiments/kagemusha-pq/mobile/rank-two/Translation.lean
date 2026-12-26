import Packed

/-!
Two fixed-point identities for the masked rank-two reduction.
They concern field elements with specified nonzero pivots. No statement
about the distribution of coins, commitment openings or any proof system
is made. The two tables in a pair refer to z and gz respectively.
-/
namespace RankTwo.Translation
open Lean.Grind Setup
variable {K : Type u} [Field K] {n : Nat}

/-- This changes both masks using the same fixed column-face coin. -/
def translate (τ : K) (Y Y' M : Table K n) : Table K n :=
  fun i => M i + (1-τ)/τ * (Y i-Y' i)

/-- A bijection on abstract evaluation tables for fixed data. -/
theorem undo (τ : K) (Y Y' M : Table K n) :
    translate τ Y' Y (translate τ Y Y' M) = M := by
  funext i
  unfold translate
  grind

theorem sameFace (τ : K) (nz : τ ≠ 0) (Y Y' M : Table K n) :
    mix τ Y' (translate τ Y Y' M) = mix τ Y M := by
  have h : τ*τ⁻¹ = 1 := by grind
  funext i
  unfold mix blend translate
  grind

private theorem blend_inj (τ x a b : K) (nz : τ ≠ 0)
    (h : blend τ x a = blend τ x b) : a = b := by
  unfold blend at h
  grind

/-- One equality of the two weighted sums suffices. Neither individual
    evaluation is required to remain unchanged. -/
theorem sameD (τ : K) (nz : τ ≠ 0) (W V Y Z Y' Z' M N : Table K n)
    (same : joint n W V Y Z = joint n W V Y' Z') :
    joint n W V (translate τ Y Y' M) (translate τ Z Z' N) =
      joint n W V M N := by
  apply blend_inj τ (joint n W V Y' Z') _ _ nz
  rw [mask_step n W V Y' Z',sameFace τ nz,sameFace τ nz,← mask_step, same]

/-- Each pair in the tape consists of a constant and a quadratic coefficient
    already summed across the products at the two evaluation points. -/
def view (τ : K) (W V Y Z M N : Table K n) (rs : Vec K n) :=
  (joint n W V M N, tape n W V (mix τ Y M) (mix τ Z N) rs)

theorem sameMessages (τ : K) (nz : τ ≠ 0) (W V Y Z Y' Z' M N : Table K n)
    (same : joint n W V Y Z = joint n W V Y' Z') (rs : Vec K n) :
    view τ W V Y' Z' (translate τ Y Y' M) (translate τ Z Z' N) rs =
      view τ W V Y Z M N rs := by
  unfold view
  rw [sameD τ nz W V Y Z Y' Z' M N same,sameFace τ nz,sameFace τ nz]

/-- Specialization to the mask message and all seven pairs of coefficients. -/
theorem seven (τ : K) (nz : τ ≠ 0) (W V Y Z Y' Z' M N : Table K 7)
    (s : K) (h : s = joint 7 W V Y Z) (h' : s = joint 7 W V Y' Z')
    (rs : Vec K 7) :
    view τ W V Y' Z' (translate τ Y Y' M) (translate τ Z Z' N) rs =
      view τ W V Y Z M N rs :=
  sameMessages τ nz W V Y Z Y' Z' M N (h.symm.trans h') rs

#print axioms undo
#print axioms sameFace
#print axioms sameD
#print axioms sameMessages
#print axioms seven
end RankTwo.Translation

namespace RankTwo.Packed.Translation
open Lean.Grind
variable {K : Type u} [Field K]

/-- The coefficients are in ascending order, unlike the arguments of
    Packed.weight. For groups 47, 54, 55 the respective multipliers
    are a X², b X + c X² and d + e X + f X². -/
structure Multipliers (K : Type u) where
  a : K
  b : K
  c : K
  d : K
  e : K
  f : K

def at55 (A : Multipliers K) (r : Four K) := -r.c0 / A.d
def at54 (A : Multipliers K) (r : Four K) :=
  -(r.c1 + A.e * at55 A r) / A.b
def at47 (A : Multipliers K) (r : Four K) :=
  -(r.c2 + A.c * at54 A r + A.f * at55 A r) / A.a

/-- Changes are applied to lane zero, hence each inserted polynomial is
    evaluated at X⁴ before multiplication by its degree-two weight. -/
def shifted (A : Multipliers K) (p m47 m54 m55 : List K) :=
  add (add (add p (weight A.a 0 0 (lift4 m47)))
    (weight A.c A.b 0 (lift4 m54)))
    (weight A.f A.e A.d (lift4 m55))

theorem laneZero (t a b c : K) (m : List K) :
    rem4 t (weight c b a (lift4 m)) =
      ⟨a * eval t m,b * eval t m,c * eval t m,0⟩ := by
  simp only [weight,rem_add,rem_smul,rem4,rem_lift,plus,scale]
  congr 1 <;> grind

/-- The triangular map on the first three residual coordinates. -/
def applyChanges (A : Multipliers K) (r : Four K) (x y z : K) : Four K :=
  ⟨r.c0 + A.d*z, r.c1 + A.b*y + A.e*z, r.c2 + A.a*x + A.c*y + A.f*z, r.c3⟩

theorem action (t : K) (A : Multipliers K) (p m47 m54 m55 : List K) :
    rem4 t (shifted A p m47 m54 m55) =
      applyChanges A (rem4 t p) (eval t m47) (eval t m54) (eval t m55) := by
  simp only [shifted,rem_add,laneZero,plus,applyChanges]
  congr 1 <;> grind

private theorem solve (a b : K) (nz : b ≠ 0) : a + b*(-a/b) = 0 := by
  have h : b*b⁻¹ = 1 := by grind
  grind

/-- Solve from the constant term up. The cubic coefficient is untouched. -/
theorem triangular (A : Multipliers K) (r : Four K)
    (ha : A.a ≠ 0) (hb : A.b ≠ 0) (hd : A.d ≠ 0) :
    applyChanges A r (at47 A r) (at54 A r) (at55 A r) = ⟨0,0,0,r.c3⟩ := by
  have h0 : r.c0 + A.d * at55 A r = 0 := solve _ _ hd
  have h1 : (r.c1 + A.e * at55 A r) + A.b * at54 A r = 0 := solve _ _ hb
  have h2 : (r.c2 + A.c * at54 A r + A.f * at55 A r) + A.a * at47 A r = 0 :=
    solve _ _ ha
  unfold applyChanges
  congr 1 <;> grind

theorem unique (A : Multipliers K) (r : Four K)
    (ha : A.a ≠ 0) (hb : A.b ≠ 0) (hd : A.d ≠ 0)
    (x y z : K) (h : applyChanges A r x y z = ⟨0,0,0,r.c3⟩) :
    x = at47 A r ∧ y = at54 A r ∧ z = at55 A r := by
  have eq := h.trans (triangular A r ha hb hd).symm
  simp only [applyChanges,Four.mk.injEq] at eq
  have hz : z = at55 A r := by grind
  have hy : y = at54 A r := by grind
  exact ⟨by grind,hy,hz⟩

/-- At either fixed point, evaluation values of three lane-zero changes
    suffice to cancel the other residuals if the cubic change is zero.
    This theorem does not assume the existence of a particular sampler. -/
theorem cancelAt (t : K) (A : Multipliers K) (p m47 m54 m55 : List K)
    (ha : A.a ≠ 0) (hb : A.b ≠ 0) (hd : A.d ≠ 0)
    (cubic : (rem4 t p).c3 = 0)
    (x : eval t m47 = at47 A (rem4 t p))
    (y : eval t m54 = at54 A (rem4 t p))
    (z : eval t m55 = at55 A (rem4 t p)) :
    rem4 t (shifted A p m47 m54 m55) = ⟨0,0,0,0⟩ := by
  rw [action,x,y,z,triangular A _ ha hb hd,cubic]

#print axioms laneZero
#print axioms action
#print axioms triangular
#print axioms unique
#print axioms cancelAt
end RankTwo.Packed.Translation
