import Std

/-!
Four base words evaluated as a cubic at a fixed point of full quartic
degree. The inverse interpolates one value and three zeroes and sums
the four conjugates of the coefficients. This uses the field hypotheses
below, with no cardinality or rank hypotheses.

The privacy conclusions concern two separate distributions at one fixed
point. They assume independent uniform pads and fixed unmasked values.
They do not cover joint disclosure, a point chosen from pad-dependent
commitments, or a Fiat–Shamir transcript.
-/
namespace Gap.QuarticMask
open Lean.Grind
variable {F K : Type} [Field F] [Field K]

/-- In a finite quartic extension use Frobenius for σ. Its fixed field
is the embedded base, and the intermediate quadratic field consists of
the elements fixed by σ². Only fixed elements need a descent operation. -/
structure Tower (F K : Type) [Field F] [Field K] where
  up : F → K
  inject : Function.Injective up
  σ : K → K
  add : ∀ x y, σ (x+y) = σ x + σ y
  mul : ∀ x y, σ (x*y) = σ x * σ y
  fourth : ∀ x, σ (σ (σ (σ x))) = x
  fixes : ∀ x, σ (up x) = up x
  down : K → F
  lift : ∀ x, σ x = x → up (down x) = x

abbrev Coeff (A : Type) := (A × A) × (A × A)

def apply4 {A B : Type} (f : A → B) (p : Coeff A) : Coeff B :=
  ((f p.1.1, f p.1.2), (f p.2.1, f p.2.2))

def horner (p : Coeff K) (x : K) : K :=
  p.1.1 + x*(p.1.2 + x*(p.2.1 + x*p.2.2))

private theorem cancel {a b : K} (h : a ≠ 0) (ab : a * b = 0) : b = 0 := by
  have := Field.mul_inv_cancel h
  grind

private theorem prod {a b : K} (h : a ≠ 0) (g : b ≠ 0) : a*b ≠ 0 :=
  fun c => g (cancel h c)

variable (e : Tower F K)

theorem Tower.zero : e.σ 0 = 0 := by
  have h := e.add 0 0
  grind

theorem Tower.sub (x y : K) : e.σ (x-y) = e.σ x - e.σ y := by
  have h := e.add (x-y) y
  have eq : x-y+y = x := by grind
  rw [eq] at h
  grind

theorem Tower.injective : Function.Injective e.σ := by
  intro x y eq
  rw [←e.fourth x, ←e.fourth y, eq]

/-- The affine point has full quartic degree whenever the two base
endpoints in the intermediate field are distinct and the draw is outside. -/
theorem affine_full (u v l : K) (hu : e.σ (e.σ u) = u) (hv : e.σ (e.σ v) = v)
    (diff : u ≠ v) (hl : e.σ (e.σ l) ≠ l) :
    e.σ (e.σ (u+l*(v-u))) ≠ u+l*(v-u) := by
  simp only [e.add,e.mul,e.sub,hu,hv]
  intro eq
  apply hl
  have h := cancel (show v-u ≠ 0 by grind)
    (show (v-u)*(e.σ (e.σ l)-l) = 0 by grind)
  grind

structure Point (e : Tower F K) where
  x : K
  full : e.σ (e.σ x) ≠ x

variable {e} (t : Point e)

theorem Point.distinct :
    t.x ≠ e.σ t.x ∧ t.x ≠ e.σ (e.σ t.x) ∧ t.x ≠ e.σ (e.σ (e.σ t.x)) ∧
    e.σ t.x ≠ e.σ (e.σ t.x) ∧ e.σ t.x ≠ e.σ (e.σ (e.σ t.x)) ∧
    e.σ (e.σ t.x) ≠ e.σ (e.σ (e.σ t.x)) := by
  have h₂ := Ne.symm t.full
  have h₁ : t.x ≠ e.σ t.x := fun h => h₂ (h.trans (congrArg e.σ h))
  have h₃ : t.x ≠ e.σ (e.σ (e.σ t.x)) := by
    intro h
    have eq := congrArg e.σ h
    rw [e.fourth] at eq
    exact h₁ eq.symm
  exact ⟨h₁,h₂,h₃,fun h => h₁ (e.injective h),fun h => h₂ (e.injective h),
    fun h => h₁ (e.injective (e.injective h))⟩

private theorem zeros (p : Coeff K) {a b c d : K}
    (ab : a ≠ b) (ac : a ≠ c) (ad : a ≠ d) (bc : b ≠ c) (bd : b ≠ d) (cd : c ≠ d)
    (ha : horner p a = 0) (hb : horner p b = 0) (hc : horner p c = 0)
    (hd : horner p d = 0) :
    p.1.1 = 0 ∧ p.1.2 = 0 ∧ p.2.1 = 0 ∧ p.2.2 = 0 := by
  let q := fun x => p.1.2 + (a+x)*p.2.1 + (a*a+a*x+x*x)*p.2.2
  have step (x : K) (h : a ≠ x) (hx : horner p x = 0) : q x = 0 := by
    apply cancel (show a-x ≠ 0 by grind)
    change (a-x)*(p.1.2 + (a+x)*p.2.1 + (a*a+a*x+x*x)*p.2.2) = 0
    unfold horner at ha hx
    grind
  have qb := step b ab hb
  have step' (x : K) (h : b ≠ x) (hx : q x = 0) : p.2.1 + (a+b+x)*p.2.2 = 0 := by
    apply cancel (show b-x ≠ 0 by grind)
    dsimp only [q] at qb hx
    grind
  have sc := step' c bc (step c ac hc)
  have sd := step' d bd (step d ad hd)
  have h3 := cancel (show c-d ≠ 0 by grind) (show (c-d)*p.2.2 = 0 by grind)
  dsimp only [q] at qb
  unfold horner at ha
  grind

def Point.read (c : Coeff F) : K := horner (apply4 e.up c) t.x

private theorem same (p q : Coeff F) (a : K)
    (eq : horner (apply4 e.up p) a = horner (apply4 e.up q) a) :
    horner (apply4 e.up p) (e.σ a) = horner (apply4 e.up q) (e.σ a) := by
  simpa only [horner,apply4,e.mul,e.add,e.fixes] using congrArg e.σ eq

theorem Point.injective : Function.Injective t.read := by
  intro p q eq
  unfold read at eq
  let d : Coeff K := ((e.up p.1.1-e.up q.1.1,e.up p.1.2-e.up q.1.2),
    (e.up p.2.1-e.up q.2.1,e.up p.2.2-e.up q.2.2))
  have h (a : K) (hs : horner (apply4 e.up p) a = horner (apply4 e.up q) a) :
      horner d a = 0 := by
    simp only [horner,apply4,d] at *
    grind
  have h₁ := same _ _ _ eq
  have h₂ := same _ _ _ h₁
  have h₃ := same _ _ _ h₂
  obtain ⟨ab,ac,ad,bc,bd,cd⟩ := t.distinct
  obtain ⟨ha,hb,hc,hd⟩ := zeros d ab ac ad bc bd cd (h _ eq) (h _ h₁) (h _ h₂) (h _ h₃)
  simp only [d] at ha hb hc hd
  apply Prod.ext <;> apply Prod.ext <;> apply e.inject <;> grind

def Tower.trace (e : Tower F K) (x : K) : K :=
  x + e.σ x + e.σ (e.σ x) + e.σ (e.σ (e.σ x))

theorem Tower.fixed_trace (e : Tower F K) (x : K) : e.σ (e.trace x) = e.trace x := by
  simp only [trace,e.add,e.fourth]
  grind

def Tower.descend (e : Tower F K) (x : K) : F := e.down (e.trace x)

theorem Tower.lift_descend (e : Tower F K) (x : K) :
    e.up (e.descend x) = e.trace x :=
  e.lift _ (e.fixed_trace x)

theorem trace_horner (p : Coeff K) :
    t.read (apply4 e.descend p) =
      horner p t.x +
      e.σ (horner p (e.σ (e.σ (e.σ t.x)))) +
      e.σ (e.σ (horner p (e.σ (e.σ t.x)))) +
      e.σ (e.σ (e.σ (horner p (e.σ t.x)))) := by
  simp only [Point.read,apply4,horner,e.lift_descend,Tower.trace,e.add,e.mul,e.fourth]
  grind

/-- Coefficients of k(T−b)(T−c)(T−d) in increasing order. -/
private def basis (b c d k : K) : Coeff K :=
  ((-(k*b*c*d), k*(b*c+b*d+c*d)), (-(k*(b+c+d)), k))

private theorem factor (b c d k a : K) :
    horner (basis b c d k) a = k*((a-b)*(a-c)*(a-d)) := by
  simp only [horner,basis]
  grind

def Point.invert (y : K) : Coeff F :=
  let a := t.x
  let b := e.σ a
  let c := e.σ b
  let d := e.σ c
  apply4 e.descend (basis b c d (y / ((a-b)*(a-c)*(a-d))))

theorem Point.read_invert (y : K) : t.read (t.invert y) = y := by
  obtain ⟨ab,ac,ad,_,_,_⟩ := t.distinct
  let b := e.σ t.x
  let c := e.σ b
  let d := e.σ c
  let l := (t.x-b)*(t.x-c)*(t.x-d)
  have h : l ≠ 0 := prod (prod (show t.x-b ≠ 0 by dsimp [b]; grind)
    (show t.x-c ≠ 0 by dsimp [b,c]; grind)) (show t.x-d ≠ 0 by dsimp [b,c,d]; grind)
  let p := basis b c d (y/l)
  have hb : horner p b = 0 := by unfold p; rw [factor]; grind
  have hc : horner p c = 0 := by unfold p; rw [factor]; grind
  have hd : horner p d = 0 := by unfold p; rw [factor]; grind
  have ha : horner p t.x = y := by
    unfold p
    rw [factor, Field.div_eq_mul_inv]
    change y * l⁻¹ * l = y
    have := Field.mul_inv_cancel h
    grind
  change t.read (apply4 e.descend p) = y
  rw [trace_horner,ha,hd,hc,hb]
  simp only [e.zero]
  grind

theorem Point.invert_read (c : Coeff F) : t.invert (t.read c) = c :=
  t.injective (t.read_invert (t.read c))

theorem Point.bijective : Function.Injective t.read ∧ Function.Surjective t.read :=
  ⟨t.injective, fun y => ⟨t.invert y,t.read_invert y⟩⟩

private theorem bijection {A B : Type} (f : A → B) (g : B → A)
    (left : ∀ a, g (f a) = a) (right : ∀ b, f (g b) = b) :
    Function.Injective f ∧ Function.Surjective f := by
  constructor
  · intro a b eq
    exact ((left a).symm.trans (congrArg g eq)).trans (left b)
  · exact fun b => ⟨g b,right b⟩

/-- Joint masked evaluation of U and V for fixed unmasked values.
Only the eight pad words vary. -/
def masked (U V : K) (lr : Coeff F × Coeff F) : K × K :=
  (U + t.read lr.1, V + t.read lr.2)

def unmask (U V : K) (ab : K × K) : Coeff F × Coeff F :=
  (t.invert (ab.1-U),t.invert (ab.2-V))

theorem masked_bijective (U V : K) :
    Function.Injective (masked t U V) ∧ Function.Surjective (masked t U V) := by
  apply bijection _ (unmask t U V)
  · intro lr
    have h (x y : K) : x+y-x = y := by grind
    simp only [unmask,masked,h,t.invert_read]
  · intro ab
    simp only [unmask,masked,t.read_invert]
    apply Prod.ext <;> dsimp <;> grind

/-- Separate experiment. For fixed y, n and R, each adjusted target
has a unique preimage for the left cubic. This also gives a bijection
between the two pads and (adjusted target, right pad). -/
def target (n : Nat) (y : K) (R L : Coeff F) : K :=
  t.x^n*y - t.read L - t.x^(n+1)*t.read R

def recoverLeft (n : Nat) (y : K) (R : Coeff F) (d : K) : Coeff F :=
  t.invert (t.x^n*y - d - t.x^(n+1)*t.read R)

theorem target_recover (n : Nat) (y : K) (R : Coeff F) (d : K) :
    target t n y R (recoverLeft t n y R d) = d := by
  simp only [target,recoverLeft,t.read_invert]
  grind

theorem recover_target (n : Nat) (y : K) (R L : Coeff F) :
    recoverLeft t n y R (target t n y R L) = L := by
  have h (x a b : K) : x - (x - a - b) - b = a := by grind
  simp only [recoverLeft,target,h,t.invert_read]

theorem unique_left (n : Nat) (y : K) (R : Coeff F) (d : K) :
    ∃ L, target t n y R L = d ∧ ∀ L', target t n y R L' = d → L' = L := by
  refine ⟨recoverLeft t n y R d,target_recover t n y R d,?_⟩
  intro L' h
  rw [←h,recover_target]

def retained (n : Nat) (y : K) (lr : Coeff F × Coeff F) : K × Coeff F :=
  (target t n y lr.2 lr.1,lr.2)

def restore (n : Nat) (y : K) (dr : K × Coeff F) : Coeff F × Coeff F :=
  (recoverLeft t n y dr.2 dr.1,dr.2)

theorem retained_bijective (n : Nat) (y : K) :
    Function.Injective (retained t n y) ∧ Function.Surjective (retained t n y) := by
  apply bijection _ (restore t n y)
  · intro lr
    simp only [restore,retained,recover_target]
  · intro dr
    simp only [restore,retained,target_recover]

end Gap.QuarticMask

#print axioms Gap.QuarticMask.affine_full
#print axioms Gap.QuarticMask.Point.distinct
#print axioms Gap.QuarticMask.Point.bijective
#print axioms Gap.QuarticMask.masked_bijective
#print axioms Gap.QuarticMask.unique_left
#print axioms Gap.QuarticMask.retained_bijective
