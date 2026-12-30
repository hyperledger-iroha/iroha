import Cubic

/-!
Fixed-point privacy identities for two separate views. Test.read evaluates
one cubic with four base-field coefficients at two nonbase points in distinct
conjugacy classes. Both points and the unpadded values are fixed throughout.
For finite fields, uniform independent pad words therefore induce uniform
outputs in each of the two experiments below.

These identities do not describe simultaneous disclosure of the views,
conditioning on a commitment, or the distribution of a hash transcript.
-/
namespace Gap.DirectMask
open Lean.Grind Basis
variable {K E : Type} [Field K] [Field E] {e : Basis K E}
variable (t : Basis.Test e)

private theorem bijective {A B : Type} (f : A → B) (g : B → A)
    (left : ∀ a, g (f a) = a) (right : ∀ b, f (g b) = b) :
    Function.Injective f ∧ Function.Surjective f := by
  constructor
  · intro a a' h
    exact Eq.trans (left a).symm (Eq.trans (congrArg g h) (left a'))
  · exact fun b => ⟨g b,right b⟩

/-- The two masked input evaluations, grouped first by evaluation point. -/
def masked (U V : E × E) (lr : Pad K × Pad K) : (E × E) × (E × E) :=
  let l := t.read lr.1
  let r := t.read lr.2
  ((U.1 + l.1, V.1 + r.1), (U.2 + l.2, V.2 + r.2))

def unmask (U V : E × E) (a : (E × E) × (E × E)) : Pad K × Pad K :=
  (t.invert (a.1.1-U.1, a.2.1-U.2), t.invert (a.1.2-V.1, a.2.2-V.2))

theorem masked_unmask (U V : E × E) (a : (E × E) × (E × E)) :
    masked t U V (unmask t U V a) = a := by
  simp only [masked,unmask,Basis.Test.read_invert]
  apply Prod.ext <;> apply Prod.ext <;> dsimp <;> grind

theorem unmask_masked (U V : E × E) (lr : Pad K × Pad K) :
    unmask t U V (masked t U V lr) = lr := by
  have cancel (x y : E) : x + y - x = y := by grind
  simp only [masked,unmask,cancel]
  change (t.invert (t.read lr.1), t.invert (t.read lr.2)) = lr
  rw [t.invert_read,t.invert_read]

theorem masked_bijective (U V : E × E) :
    Function.Injective (masked t U V) ∧ Function.Surjective (masked t U V) :=
  bijective _ _ (unmask_masked t U V) (masked_unmask t U V)

/-- For fixed right pad, subtract the left evaluation from a fixed offset.
The same operation recovers the left evaluation from the adjusted target. -/
def adjust (n : Nat) (y : E) (R : Pad K) (a : E × E) : E × E :=
  let r := t.read R
  let u := e.point t.u
  let v := e.point t.v
  (u^n*y - a.1 - u^(n+1)*r.1, v^n*y - a.2 - v^(n+1)*r.2)

theorem adjust_twice (n : Nat) (y : E) (R : Pad K) (a : E × E) :
    adjust t n y R (adjust t n y R a) = a := by
  simp only [adjust]
  apply Prod.ext <;> dsimp <;> grind

def targets (n : Nat) (y : E) (R L : Pad K) := adjust t n y R (t.read L)

def recoverLeft (n : Nat) (y : E) (R : Pad K) (d : E × E) :=
  t.invert (adjust t n y R d)

theorem targets_recover (n : Nat) (y : E) (R : Pad K) (d : E × E) :
    targets t n y R (recoverLeft t n y R d) = d := by
  rw [targets,recoverLeft,t.read_invert,adjust_twice]

theorem recover_targets (n : Nat) (y : E) (R L : Pad K) :
    recoverLeft t n y R (targets t n y R L) = L := by
  rw [recoverLeft,targets,adjust_twice,t.invert_read]

/-- Every target pair occurs once per fixed R, for every n and every y. -/
theorem unique_left (n : Nat) (y : E) (R : Pad K) (d : E × E) :
    ∃ L, targets t n y R L = d ∧ ∀ L', targets t n y R L' = d → L' = L := by
  refine ⟨recoverLeft t n y R d,targets_recover t n y R d,?_⟩
  intro L' h
  rw [←h,recover_targets]

/-- Retaining R here is a counting device. It is not a protocol message. -/
def retained (n : Nat) (y : E) (lr : Pad K × Pad K) : (E × E) × Pad K :=
  (targets t n y lr.2 lr.1,lr.2)

def restore (n : Nat) (y : E) (dr : (E × E) × Pad K) : Pad K × Pad K :=
  (recoverLeft t n y dr.2 dr.1,dr.2)

theorem restore_retained (n : Nat) (y : E) (lr : Pad K × Pad K) :
    restore t n y (retained t n y lr) = lr := by
  simp only [restore,retained,recover_targets]

theorem retained_restore (n : Nat) (y : E) (dr : (E × E) × Pad K) :
    retained t n y (restore t n y dr) = dr := by
  simp only [restore,retained,targets_recover]

theorem retained_bijective (n : Nat) (y : E) :
    Function.Injective (retained t n y) ∧ Function.Surjective (retained t n y) :=
  bijective _ _ (restore_retained t n y) (retained_restore t n y)

end Gap.DirectMask

#print axioms Gap.DirectMask.masked_bijective
#print axioms Gap.DirectMask.unique_left
#print axioms Gap.DirectMask.retained_bijective
