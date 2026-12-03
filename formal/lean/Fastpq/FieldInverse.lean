import Fastpq.FieldExtension

/-! Binary powering, Fermat inversion of canonical base words, and the quadratic
norm formula used by the CPU quartic inverse. -/
-- Rust: crates/fastpq_prover/src/backend.rs::fn field_pow(mut base:
-- Rust: crates/fastpq_prover/src/backend.rs::fn field_inverse(value:
-- Rust: crates/fastpq_prover/src/backend.rs::fn mul_mod(a:
-- Rust: crates/fastpq_prover/src/backend.rs::fn sub_mod(a:
-- Rust: crates/fastpq_prover/src/backend/polynomial_field.rs::fn power(self, mut exponent:
-- Rust: crates/fastpq_prover/src/backend/polynomial_field.rs::impl PolynomialField for u64
-- Rust: crates/fastpq_prover/src/backend/polynomial_field.rs::impl PolynomialField for GoldilocksFp4V1
-- Rust: crates/fastpq_prover/src/field.rs::fn mul_base(self, scalar:

namespace Fastpq.FieldInverse
open Lean.Grind Fastpq.FieldExtension
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast

/-- Accumulator, squared base and halved exponent in the Rust binary-power loop. -/
def powerLoop {A : Type u} (mul : A → A → A) (acc base : A) (n : Nat) : A :=
  if h : n = 0 then acc else
    powerLoop mul (if n%2 = 1 then mul acc base else acc) (mul base base) (n/2)
termination_by n

variable {F : Type u} [Field F]

/-- Applies both to the base word loop and to the trait loop over extension elements. -/
theorem powerLoop_correct {A : Type v} (mul : A → A → A) (view : A → F)
    (hom : ∀ a b, view (mul a b) = view a * view b) (acc base : A) (n : Nat) :
    view (powerLoop mul acc base n) = view acc * (view base)^n := by
  induction n using Nat.strongRecOn generalizing acc base with
  | ind n ih =>
    rw [powerLoop]
    split
    next zero => simp [zero, Semiring.pow_zero, Semiring.mul_one]
    next nz =>
      rw [ih (n/2) (by omega), hom, CommSemiring.mul_pow, ← Semiring.pow_add]
      split
      next odd =>
        have eq : (view base)^n = (view base)^(n/2 + n/2) * view base :=
          (congrArg (fun k => (view base)^k) (show n = (n/2+n/2)+1 by omega)).trans (Semiring.pow_succ ..)
        rw [eq, hom]
        grind
      next even => rw [show n/2+n/2=n by omega]

private def times (a b : Nat) := a * b % modulus

private theorem times_cast [IsCharP F modulus] (a b : Nat) :
    ((times a b : Nat) : F) = (a:F) * (b:F) := by
  simp [times, IsCharP.natCast_emod, Semiring.natCast_mul]

/-- The normalized word product in the power loop refines the widened reduction. -/
theorem times_eq_cpu (a b : BitVec 64) : times a.toNat b.toNat = Fastpq.Field.mulBase a b :=
  (Fastpq.Field.mul_base_correct a b).symm

private theorem permOfSubset {A : Type v} (xs ys : List A) (unique : xs.Nodup)
    (sub : xs ⊆ ys) (len : xs.length = ys.length) : xs.Perm ys := by
  classical
  induction xs generalizing ys with
  | nil => cases ys <;> simp_all
  | cons a xs ih =>
    have member : a ∈ ys := sub (by simp)
    apply (List.Perm.cons a _).trans (List.perm_cons_erase member).symm
    apply ih (ys.erase a) (List.nodup_cons.mp unique).2
    · intro x hx
      have distinct : x ≠ a := fun eq => (List.nodup_cons.mp unique).1 (eq ▸ hx)
      exact (List.mem_erase_of_ne distinct).mpr (sub (by simp [hx]))
    · rw [List.length_erase_of_mem member]
      simp only [List.length_cons] at len
      omega

private def product : List F → F
  | [] => 1
  | a :: xs => a * product xs

private theorem permProd {xs ys : List F} (h : xs.Perm ys) : product xs = product ys := by
  induction h with
  | nil => rfl
  | cons a _ ih => simp [product, ih]
  | swap _ _ _ => simp only [product]; grind
  | trans _ _ ih₁ ih₂ => exact ih₁.trans ih₂

private theorem scaleProd (a : F) (xs : List F) :
    product (xs.map (a * ·)) = a^xs.length * product xs := by
  induction xs with
  | nil => simp [product, Semiring.pow_zero, Semiring.mul_one]
  | cons x xs ih =>
    simp only [List.map_cons, product, List.length_cons, Semiring.pow_succ, ih]
    grind

private theorem prodNe (xs : List F) (h : ∀ x ∈ xs, x ≠ 0) : product xs ≠ 0 := by
  induction xs with
  | nil => exact Ne.symm Field.zero_ne_one
  | cons x xs ih =>
    intro zero
    rcases Field.of_mul_eq_zero (show x*product xs = 0 from zero) with hx | ht
    · exact h x (.head _) hx
    · exact ih (fun y hy => h y (.tail _ hy)) ht

/-- Multiplication by a nonzero canonical word permutes the p−1 nonzero residues.
The finite list is symbolic, including when p is the full Goldilocks prime. -/
theorem base_fermat [IsCharP F modulus] (a : Nat) (nz : (a:F) ≠ 0) :
    (a:F)^(modulus-1) = 1 := by
  let reps := (List.range (modulus-1)).map (fun i => ((i+1 : Nat) : F))
  have size : reps.length = modulus - 1 := by simp [reps]
  have ne_of_range (i : Nat) (lo : 0 < i) (hi : i < modulus) : (i:F) ≠ 0 := by
    intro eq
    have same : (i:F) = ((0 : Nat) : F) := eq.trans Semiring.natCast_zero.symm
    have := (IsCharP.natCast_eq_iff_of_lt modulus hi (by decide)).mp same
    omega
  have nonzero (x : F) (hx : x ∈ reps) : x ≠ 0 := by
    obtain ⟨i, hi, rfl⟩ := List.mem_map.mp hx
    simp only [List.mem_range] at hi
    exact ne_of_range _ (by omega) (by omega)
  have unique : reps.Nodup := by
    apply List.pairwise_map.mpr
    apply List.Pairwise.imp_of_mem _ List.nodup_range
    intro i j hi hj ne eq
    simp only [List.mem_range] at hi hj
    have same := (IsCharP.natCast_eq_iff_of_lt (α := F) modulus (x := i+1) (y := j+1)
      (by omega) (by omega)).mp eq
    exact ne (by omega)
  have imageUnique : (reps.map ((a:F) * ·)).Nodup := by
    apply List.Pairwise.map _ _ unique
    intro x y ne eq
    have cancel := Field.mul_inv_cancel nz
    exact ne (by grind)
  have sub : reps.map ((a:F) * ·) ⊆ reps := by
    intro x hx
    obtain ⟨_, hy, rfl⟩ := List.mem_map.mp hx
    obtain ⟨i, hi, rfl⟩ := List.mem_map.mp hy
    let j := (a*(i+1))%modulus
    have small : j < modulus := Nat.mod_lt _ (by decide)
    have image : (j:F) = (a:F)*((i+1 : Nat) : F) := times_cast _ _
    have pos : 0 < j := by
      apply Nat.pos_of_ne_zero
      intro zero
      rw [zero, Semiring.natCast_zero] at image
      rcases Field.of_mul_eq_zero image.symm with h | h
      · exact nz h
      · exact nonzero _ (List.mem_map.mpr ⟨i, hi, rfl⟩) h
    exact List.mem_map.mpr ⟨j-1, List.mem_range.mpr (by omega), by
      rw [show j-1+1=j by omega, image]⟩
  have perm := permOfSubset _ _ imageUnique sub (by simp)
  have eq := (scaleProd (a:F) reps).symm.trans (permProd perm)
  rw [size] at eq
  have cancel := Field.mul_inv_cancel (prodNe _ nonzero)
  grind


/-- The successful u64 inverse uses the literal exponent p−2. -/
def baseInverse (a : Nat) : Option Nat :=
  if a = 0 ∨ modulus ≤ a then none else some (powerLoop times 1 a (modulus-2))

private theorem loopBound (acc base n : Nat) (h : acc < modulus) :
    powerLoop times acc base n < modulus := by
  induction n using Nat.strongRecOn generalizing acc base with
  | ind n ih =>
    rw [powerLoop]
    split
    · exact h
    · apply ih _ (by omega)
      split
      · exact Nat.mod_lt _ (by decide)
      · exact h

theorem base_inverse_correct [IsCharP F modulus] (a : Nat) (ha : a < modulus) (nz : a ≠ 0) :
    ∃ b, baseInverse a = some b ∧ b < modulus ∧ (a:F)*(b:F) = 1 := by
  refine ⟨powerLoop times 1 a (modulus-2), by simp [baseInverse, ha, nz],
    loopBound 1 a (modulus-2) (by decide), ?_⟩
  have nonzero : (a:F) ≠ 0 := by
    intro h
    exact nz ((IsCharP.natCast_eq_iff_of_lt modulus ha (by decide : 0 < modulus)).mp
      (h.trans Semiring.natCast_zero.symm))
  have pow := powerLoop_correct times (fun i : Nat => (i:F)) (times_cast (F := F)) 1 a (modulus-2)
  rw [pow, Semiring.natCast_one, Semiring.one_mul, CommSemiring.mul_comm, ← Semiring.pow_succ,
    show modulus-2+1 = modulus-1 by decide]
  exact base_fermat a nonzero

private def sub (a b : Nat) : Nat := (a%modulus + modulus - b%modulus) % modulus

/-- Subtractions in both conjugations and the base norm use the CPU word result. -/
theorem sub_eq_cpu (a b : BitVec 64) : sub a.toNat b.toNat = Fastpq.Field.subBase a b :=
  (Fastpq.Field.sub_base_correct a b).symm

private theorem sub_cast [IsCharP F modulus] (a b : Nat) :
    (((sub a b) : Nat) : F) = (a:F) - (b:F) := by
  have bound : b%modulus ≤ a%modulus+modulus := by have := Nat.mod_lt b (by decide : 0 < modulus); omega
  have eq := congrArg (fun n : Nat => (n:F)) (Nat.sub_add_cancel bound)
  have pzero : ((modulus:Nat):F) = 0 :=
    (IsCharP.natCast_eq_zero_iff modulus modulus).2 (by simp)
  simp only [Semiring.natCast_add, IsCharP.natCast_emod, pzero, Semiring.add_zero] at eq
  simp only [sub, IsCharP.natCast_emod]
  grind

/-- Four native coefficients presented as naturals following the boundary check. -/
abbrev Limbs := Coefficients Nat

def zero : Limbs := ⟨0,0,0,0⟩
def Canonical (a : Limbs) : Prop :=
  a.c0 < modulus ∧ a.c1 < modulus ∧ a.c2 < modulus ∧ a.c3 < modulus
instance (a : Limbs) : Decidable (Canonical a) := by unfold Canonical; infer_instance

private def conj (a : Limbs) : Limbs := ⟨a.c0, sub 0 a.c1, a.c2, sub 0 a.c3⟩

private def quarticMul (a b : Limbs) := (polynomialProduct a b).map (·%modulus)

/-- The CPU four-word convolution refines exactly the multiplication used here. -/
theorem quarticMul_eq_cpu (a b : Coefficients (BitVec 64)) :
    quarticMul (a.map BitVec.toNat) (b.map BitVec.toNat) = mul a b := (mul_correct a b).symm

private def evenConj (s t : Nat) : Limbs := ⟨s, 0, sub 0 t, 0⟩
private def norm (s t : Nat) := sub (times s s) (times 7 (times t t))

/-- The two conjugations, base norm inversion and final coordinate scaling of
PolynomialField::inverse. Its initial rejection includes noncanonical inputs. -/
def inverse (a : Limbs) : Option Limbs := do
  if a = zero ∨ ¬Canonical a then none else
    let bar := conj a
    let v := quarticMul a bar
    let b ← baseInverse (norm v.c0 v.c2)
    return (quarticMul bar (evenConj v.c0 v.c2)).map (times b)

private theorem mul_value [IsCharP F modulus] (a b : Limbs) (z : F) (root : z^4 = 7) :
    evaluate (quarticMul a b) z = evaluate a z * evaluate b z := by
  simp only [evaluate, quarticMul, polynomialProduct, Coefficients.map, IsCharP.natCast_emod,
    Semiring.natCast_add, Semiring.natCast_mul]
  have seven : ((7 : Nat) : F) = z^4 := (Semiring.natCast_eq_ofNat (α := F) 7).trans root.symm
  rw [seven]
  grind only

private theorem scale_value [IsCharP F modulus] (a : Limbs) (b : Nat) (z : F) :
    evaluate (a.map (times b)) z = (b:F) * evaluate a z := by
  simp only [evaluate, Coefficients.map, times_cast]
  grind only

private theorem odd_vanish [IsCharP F modulus] (a : Limbs) :
    let v := quarticMul a (conj a)
    (v.c1:F) = 0 ∧ (v.c3:F) = 0 := by
  simp only [quarticMul, polynomialProduct, Coefficients.map, conj, IsCharP.natCast_emod,
    Semiring.natCast_add, Semiring.natCast_mul, sub_cast, Semiring.natCast_zero]
  constructor <;> grind only

private theorem norm_value [IsCharP F modulus] (a : Limbs) (z : F) (root : z^4 = 7) :
    let v := quarticMul a (conj a)
    evaluate v z * evaluate (evenConj v.c0 v.c2) z = ((norm v.c0 v.c2 : Nat) : F) := by
  dsimp only
  obtain ⟨odd₁, odd₃⟩ := odd_vanish (F := F) a
  simp only [evaluate, odd₁, odd₃, evenConj, norm, sub_cast, times_cast,
    Semiring.natCast_zero, Semiring.zero_mul, Semiring.add_zero]
  have seven : ((7 : Nat) : F) = z^4 := (Semiring.natCast_eq_ofNat (α := F) 7).trans root.symm
  rw [seven]
  grind only

private theorem mulBound (a b : Limbs) : Canonical (quarticMul a b) := by
  exact ⟨Nat.mod_lt _ (by decide), Nat.mod_lt _ (by decide),
    Nat.mod_lt _ (by decide), Nat.mod_lt _ (by decide)⟩

private theorem subBound (a b : Nat) : sub a b < modulus := Nat.mod_lt _ (by decide)

/-- The four canonical coefficients uniquely represent zero at the selected root.
This is the required basis condition on the concrete quartic field interpretation. -/
def BasisAt (z : F) : Prop := ∀ a : Limbs, Canonical a → evaluate a z = 0 → a = zero

private theorem neg_zero [IsCharP F modulus] (a : Nat) (ha : a < modulus) (h : sub 0 a = 0) :
    a = 0 := by
  have eq := sub_cast (F := F) 0 a
  rw [h, Semiring.natCast_zero] at eq
  exact (IsCharP.natCast_eq_iff_of_lt modulus ha (by decide : 0 < modulus)).mp
    (show (a:F) = ((0:Nat):F) by rw [Semiring.natCast_zero]; grind only)

private theorem norm_nonzero [IsCharP F modulus] (a : Limbs) (z : F) (root : z^4 = 7)
    (basis : BasisAt z) (ca : Canonical a) (nonzero : a ≠ zero) :
    let v := quarticMul a (conj a)
    norm v.c0 v.c2 ≠ 0 := by
  let v := quarticMul a (conj a)
  have caBar : Canonical (conj a) := ⟨ca.1, subBound .., ca.2.2.1, subBound ..⟩
  have abar : evaluate (conj a) z ≠ 0 := by
    intro h
    have eq := basis _ caBar h
    have e₁ := neg_zero (F := F) _ ca.2.1 (congrArg Coefficients.c1 eq)
    have e₃ := neg_zero (F := F) _ ca.2.2.2 (congrArg Coefficients.c3 eq)
    have e₀ : a.c0 = 0 := congrArg Coefficients.c0 eq
    have e₂ : a.c2 = 0 := congrArg Coefficients.c2 eq
    apply nonzero
    cases a with
    | mk a b c d => simp only [zero, Coefficients.mk.injEq]; exact ⟨e₀, e₁, e₂, e₃⟩
  have hv : evaluate v z ≠ 0 := by
    rw [show evaluate v z = _ from mul_value a (conj a) z root]
    intro h
    exact (Field.of_mul_eq_zero h).elim (fun h => nonzero (basis _ ca h)) abar
  have cv : Canonical v := mulBound ..
  have cb : Canonical (evenConj v.c0 v.c2) :=
    ⟨cv.1, (by decide : 0 < modulus), subBound .., (by decide : 0 < modulus)⟩
  have hb : evaluate (evenConj v.c0 v.c2) z ≠ 0 := by
    intro h
    have eq := basis _ cb h
    have e₀ : v.c0 = 0 := congrArg Coefficients.c0 eq
    have e₂ := neg_zero (F := F) _ cv.2.2.1 (congrArg Coefficients.c2 eq)
    obtain ⟨e₁, e₃⟩ := odd_vanish (F := F) a
    change (v.c1:F) = 0 at e₁
    change (v.c3:F) = 0 at e₃
    exact hv (by simp only [evaluate, e₀, e₁, e₂, e₃, Semiring.natCast_zero,
      Semiring.zero_mul, Semiring.add_zero])
  change norm v.c0 v.c2 ≠ 0
  intro hn
  have eq := norm_value a z root
  change evaluate v z * evaluate (evenConj v.c0 v.c2) z = ((norm v.c0 v.c2 : Nat) : F) at eq
  rw [hn, Semiring.natCast_zero] at eq
  exact (Field.of_mul_eq_zero eq).elim hv hb

private theorem inverse_of_norm [IsCharP F modulus] (a : Limbs) (z : F) (root : z^4 = 7)
    (ca : Canonical a) (nz : a ≠ zero)
    (nonzeroNorm : let v := quarticMul a (conj a); norm v.c0 v.c2 ≠ 0) :
    ∃ b, inverse a = some b ∧ Canonical b ∧
      evaluate a z * evaluate b z = 1 ∧ evaluate b z * evaluate a z = 1 := by
  let v := quarticMul a (conj a)
  obtain ⟨k, hk, _, cancel⟩ := base_inverse_correct (F := F) (norm v.c0 v.c2)
    (subBound ..) nonzeroNorm
  refine ⟨(quarticMul (conj a) (evenConj v.c0 v.c2)).map (times k), ?_, ?_, ?_⟩
  · simp only [inverse, nz, ca, not_true_eq_false, or_self, ↓reduceIte]
    change (baseInverse (norm v.c0 v.c2)).bind _ = _
    rw [hk]; rfl
  · exact ⟨Nat.mod_lt _ (by decide), Nat.mod_lt _ (by decide),
      Nat.mod_lt _ (by decide), Nat.mod_lt _ (by decide)⟩
  · have product := mul_value a (conj a) z root
    have normEq := norm_value a z root
    change evaluate v z = _ at product
    change evaluate v z * evaluate (evenConj v.c0 v.c2) z = _ at normEq
    rw [scale_value, mul_value _ _ z root]
    rw [← normEq, product] at cancel
    constructor <;> grind only

/-- If the actual guard and base inversion succeed, the returned word tuple is
canonical and inverts the input in either order at every fourth root of seven. -/
theorem inverse_sound [IsCharP F modulus] (a b : Limbs) (z : F) (root : z^4 = 7)
    (ok : inverse a = some b) : Canonical a ∧ a ≠ zero ∧ Canonical b ∧
      evaluate a z * evaluate b z = 1 ∧ evaluate b z * evaluate a z = 1 := by
  by_cases ca : Canonical a
  · by_cases nz : a = zero
    · simp [inverse, nz] at ok
    · let v := quarticMul a (conj a)
      by_cases hn : norm v.c0 v.c2 = 0
      · have rejected : baseInverse (norm v.c0 v.c2) = none := by simp [hn, baseInverse]
        simp only [inverse, nz, ca, not_true_eq_false, or_self, ↓reduceIte] at ok
        change (baseInverse (norm v.c0 v.c2)).bind _ = some b at ok
        rw [rejected] at ok
        cases ok
      · obtain ⟨out, eq, bounded, left, right⟩ := inverse_of_norm a z root ca nz hn
        have same := Option.some.inj (eq.symm.trans ok)
        exact ⟨ca, nz, same ▸ bounded, same ▸ left, same ▸ right⟩
  · simp [inverse, ca] at ok

/-- For any nonzero canonical tuple in a quartic basis, the native formula
succeeds, returns a canonical tuple, and the interpreted product is one in both
orders. No exponent or inversion oracle is assumed for the base field. -/
theorem inverse_complete [IsCharP F modulus] (a : Limbs) (z : F) (root : z^4 = 7)
    (basis : BasisAt z) (ca : Canonical a) (nz : a ≠ zero) :
    ∃ b, inverse a = some b ∧ Canonical b ∧
      evaluate a z * evaluate b z = 1 ∧ evaluate b z * evaluate a z = 1 :=
  inverse_of_norm a z root ca nz (norm_nonzero a z root basis ca nz)

end Fastpq.FieldInverse
