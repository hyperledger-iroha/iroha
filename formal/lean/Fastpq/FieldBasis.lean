import Fastpq.FieldInverse

/-! Linear independence of the four canonical Goldilocks coefficients in the
basis 1,z,z²,z³ at any root of z⁴=7. Finite certificates establish the two
quadratic nonsquares used by the tower norm argument. -/

-- Rust: crates/fastpq_prover/src/field.rs::const FP4_NON_RESIDUE_V1:
-- Rust: crates/fastpq_prover/src/backend/polynomial_field.rs::impl PolynomialField for GoldilocksFp4V1

namespace Fastpq.FieldBasis
open Lean.Grind Fastpq.FieldInverse Fastpq.FieldExtension
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast
variable {F : Type u} [Field F] [IsCharP F modulus]

private abbrev half : Nat := (modulus-1)/2
private def times (a b : Nat) : Nat := a*b % modulus

private theorem minusOne : ((modulus-1 : Nat) : F) = -1 := by
  have add := congrArg (fun n : Nat => (n:F)) (show modulus - 1 + 1 = modulus by decide)
  have pzero : ((modulus : Nat) : F) = 0 :=
    (IsCharP.natCast_eq_zero_iff modulus modulus).2 (by simp)
  simp only [Semiring.natCast_add, Semiring.natCast_one, pzero] at add
  grind only

/-- The signed constants both have Euler power −1. Binary modular powering
keeps every kernel-evaluated intermediate below p². -/
private theorem eulerSeven : (7:F)^half = -1 ∧ (-(7:F))^half = -1 := by
  have cert (x : Nat) (word : powerLoop times 1 x half = modulus-1) : (x:F)^half = -1 := by
    have eq := powerLoop_correct times (fun n : Nat => (n:F))
      (fun a b => by simp [times, IsCharP.natCast_emod, Semiring.natCast_mul]) 1 x half
    rw [word, minusOne, Semiring.natCast_one, Semiring.one_mul] at eq
    exact eq.symm
  have seven := cert 7 (by decide +kernel)
  have neg := cert (modulus-7) (by decide +kernel)
  have pzero : ((modulus : Nat) : F) = 0 :=
    (IsCharP.natCast_eq_zero_iff modulus modulus).2 (by simp)
  have castSeven : ((7 : Nat) : F) = 7 := Semiring.natCast_eq_ofNat 7
  have total : ((modulus-7 : Nat) : F) + 7 = 0 := calc
    _ = ((modulus-7 : Nat) : F) + ((7 : Nat) : F) := congrArg _ castSeven.symm
    _ = ((modulus-7+7 : Nat) : F) := (Semiring.natCast_add (modulus-7) 7).symm
    _ = ((modulus : Nat) : F) := congrArg _ (show modulus - 7 + 7 = modulus by decide)
    _ = 0 := pzero
  have castNeg : ((modulus - 7 : Nat) : F) = -7 := by grind only
  exact ⟨castSeven ▸ seven, castNeg ▸ neg⟩

/-- Arithmetic of elements in the image of the prime subfield. -/
private def Base (x : F) : Prop := ∃ n : Nat, (n:F) = x

omit [IsCharP F modulus] in
private theorem baseAdd {x y : F} (a : Base x) (b : Base y) : Base (x+y) := by
  obtain ⟨i,rfl⟩ := a
  obtain ⟨j,rfl⟩ := b
  exact ⟨_, Semiring.natCast_add i j⟩

omit [IsCharP F modulus] in
private theorem baseMul {x y : F} (a : Base x) (b : Base y) : Base (x*y) := by
  obtain ⟨i,rfl⟩ := a
  obtain ⟨j,rfl⟩ := b
  exact ⟨_, Semiring.natCast_mul i j⟩

private theorem baseSub {x y : F} (a : Base x) (b : Base y) : Base (x-y) := by
  obtain ⟨i,rfl⟩ := a
  obtain ⟨j,rfl⟩ := b
  refine ⟨i + modulus - j%modulus, ?_⟩
  have lt := Nat.mod_lt j (by decide : 0 < modulus)
  have plus := congrArg (fun n : Nat => (n:F)) (Nat.sub_add_cancel (show j%modulus ≤ i+modulus by omega))
  have pzero : ((modulus:Nat):F) = 0 := (IsCharP.natCast_eq_zero_iff modulus modulus).2 (by simp)
  simp only [Semiring.natCast_add, IsCharP.natCast_emod, pzero, Semiring.add_zero] at plus
  grind only

omit [IsCharP F modulus] in
private theorem baseOfNat (n : Nat) : Base (n:F) := ⟨n,rfl⟩

private theorem anisotropic (k a b : F) (power : k^half = -1) (ba : Base a) (bb : Base b)
    (same : a*a = k*(b*b)) : a = 0 ∧ b = 0 := by
  by_cases bz : b = 0
  · rw [bz, Semiring.mul_zero, Semiring.mul_zero] at same
    exact ⟨(Field.of_mul_eq_zero same).elim id id, bz⟩
  obtain ⟨i,rfl⟩ := ba
  obtain ⟨j,rfl⟩ := bb
  have kn : k ≠ 0 := by
    intro eq
    rw [eq] at power
    have he : half = (half-1)+1 := by decide
    rw [he, Semiring.pow_succ, Semiring.mul_zero] at power
    have one : (0:F) = 1 := by grind only
    exact Field.zero_ne_one one
  have an : (i:F) ≠ 0 := by
    intro eq
    rw [eq, Semiring.zero_mul] at same
    rcases Field.of_mul_eq_zero same.symm with h | h
    · exact kn h
    · exact (Field.of_mul_eq_zero h).elim bz bz
  have mag (x : Nat) (hx : (x:F) ≠ 0) : ((x:F)*(x:F))^half = 1 := by
    rw [CommSemiring.mul_pow, ← Semiring.pow_add, (show half+half = modulus-1 by decide)]
    exact base_fermat x hx
  have eq := congrArg (fun x : F => x^half) same
  change ((i:F)*(i:F))^half = (k*((j:F)*(j:F)))^half at eq
  rw [mag i an, CommSemiring.mul_pow, mag j bz, power, Semiring.mul_one] at eq
  have two : (2:F) ≠ 0 := by
    simpa only [Semiring.natCast_eq_ofNat] using
      (fun h => (by decide : (2:Nat) ≠ 0) ((IsCharP.natCast_eq_zero_iff_of_lt (α := F) modulus
        (by decide : 2 < modulus)).mp h) : ((2:Nat):F) ≠ 0)
  exact False.elim (two (by grind only))

private theorem quadratic (v a b : F) (root : v*v = 7) (ba : Base a) (bb : Base b)
    (row : a+b*v = 0) : a = 0 ∧ b = 0 := by
  have neg : a = -(b*v) := by grind only
  have square : a*a = 7*(b*b) := by rw [neg]; grind only
  exact anisotropic 7 a b eulerSeven.1 ba bb square

/-- No nonzero canonical four-limb tuple evaluates to zero at a root of X⁴−7
in any field of Goldilocks characteristic. -/
theorem basisAt (z : F) (root : z^4 = 7) : BasisAt z := by
  intro limbs canonical ev
  obtain ⟨a,b,c,d⟩ := limbs
  obtain ⟨ha,hb,hc,hd⟩ := canonical
  change (a:F) + (b:F)*z + (c:F)*z^2 + (d:F)*z^3 = 0 at ev
  let v := z*z
  have vv : v*v = 7 := by dsimp [v]; grind only
  let s := (a:F)*(a:F) + 7*((c:F)*(c:F)) - 14*((b:F)*(d:F))
  let t := 2*((a:F)*(c:F)) - (b:F)*(b:F) - 7*((d:F)*(d:F))
  have pair : ((a:F)+(c:F)*v) = -z*((b:F)+(d:F)*v) := by dsimp [v]; grind only
  have sq : ((a:F)+(c:F)*v)*((a:F)+(c:F)*v) = v*(((b:F)+(d:F)*v)*((b:F)+(d:F)*v)) := by
    rw [pair]
    dsimp [v]
    grind only
  have relations : s+t*v=0 := by dsimp [s,t]; grind only
  have seven : Base (7:F) := ⟨7, Semiring.natCast_eq_ofNat 7⟩
  have two : Base (2:F) := ⟨2, Semiring.natCast_eq_ofNat 2⟩
  have fourteen : Base (14:F) := ⟨14, Semiring.natCast_eq_ofNat 14⟩
  have bs : Base s := baseSub (baseAdd (baseMul (baseOfNat a) (baseOfNat a))
    (baseMul seven (baseMul (baseOfNat c) (baseOfNat c))))
    (baseMul fourteen (baseMul (baseOfNat b) (baseOfNat d)))
  have bt : Base t := baseSub (baseSub (baseMul two (baseMul (baseOfNat a) (baseOfNat c)))
    (baseMul (baseOfNat b) (baseOfNat b))) (baseMul seven (baseMul (baseOfNat d) (baseOfNat d)))
  obtain ⟨hs,ht⟩ := quadratic v s t vv bs bt relations
  let A := (a:F)*(a:F) - 7*((c:F)*(c:F))
  let B := (b:F)*(b:F) - 7*((d:F)*(d:F))
  have norm : A*A = (-7)*(B*B) := by dsimp [s,t] at hs ht; dsimp [A,B]; grind only
  have word (x y : Nat) : Base ((x:F)*(x:F)-7*((y:F)*(y:F))) :=
    baseSub (baseMul (baseOfNat x) (baseOfNat x)) (baseMul seven (baseMul (baseOfNat y) (baseOfNat y)))
  obtain ⟨na,nb⟩ := anisotropic (-7) A B eulerSeven.2 (word a c) (word b d) norm
  have pairZero (x y : Nat) (h : (x:F)*(x:F)-7*((y:F)*(y:F)) = 0) : (x:F) = 0 ∧ (y:F) = 0 :=
    anisotropic 7 _ _ eulerSeven.1 (baseOfNat x) (baseOfNat y) (by grind only)
  obtain ⟨a0,c0⟩ := pairZero a c na
  obtain ⟨b0,d0⟩ := pairZero b d nb
  have zeroNat (x : Nat) (bound : x < modulus) (h : (x:F) = 0) : x = 0 :=
    (IsCharP.natCast_eq_zero_iff_of_lt modulus bound).mp h
  rw [zeroNat a ha a0, zeroNat b hb b0, zeroNat c hc c0, zeroNat d hd d0]
  rfl

/-- CPU inversion is complete for all nonzero canonical tuples under the sole
field interpretation condition z⁴=7. -/
theorem inverse_at_root (a : Limbs) (z : F) (root : z^4 = 7) (ca : Canonical a) (nz : a ≠ zero) :
    ∃ b, inverse a = some b ∧ Canonical b ∧
      evaluate a z * evaluate b z = 1 ∧ evaluate b z * evaluate a z = 1 :=
  inverse_complete a z root (basisAt z root) ca nz

end Fastpq.FieldBasis
