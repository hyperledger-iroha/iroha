import Std

/-!
Goldilocks monetary relation. Four limbs, least significant first,
with one biased carry in [0,3] between adjacent 32-bit additions.
Each amount is supplied in the appropriate lane by an external
authenticated transition. This arithmetic does not check signatures.
-/
namespace Monetary

def R : Nat := 4294967296
def P : Nat := 18446744069414584321

/-- c and e encode signed carries c−2 and e−2. -/
def lhs (c a plus : Nat) := a + plus + c + 8589934590
def rhs (e b minus fee : Nat) := b + minus + fee + R * e

/-- One residual checked as equality in the prime field. -/
def Row (c e a plus b minus fee : Nat) : Prop :=
  lhs c a plus % P = rhs e b minus fee % P

theorem noWrap {c e a plus b minus fee : Nat}
    (hc : c < 4) (he : e < 4)
    (ha : a < R) (hp : plus < R) (hb : b < R) (hm : minus < R) (hf : fee < R) :
    Row c e a plus b minus fee ↔ lhs c a plus = rhs e b minus fee := by
  have l : lhs c a plus < P := by unfold lhs P; unfold R at *; omega
  have h : rhs e b minus fee < P := by unfold rhs P; unfold R at *; omega
  unfold Row
  rw [Nat.mod_eq_of_lt l,Nat.mod_eq_of_lt h]

/-- One digit of a canonical integer encoding. -/
theorem digit (x : Nat) : x % R < R := Nat.mod_lt _ (by decide : 0 < R)

/-- Fold exactly n rows with prescribed endpoint carries. -/
def Rows : Nat → Nat → Nat → Nat → Nat → Nat → Nat → Nat → Prop
  | 0, c, e, _, _, _, _, _ => c = e
  | n+1, c, e, a, plus, b, minus, fee =>
    ∃ t, t < 4 ∧ Row c t (a % R) (plus % R) (b % R) (minus % R) (fee % R) ∧
      Rows n t e (a/R) (plus/R) (b/R) (minus/R) (fee/R)

def Exact (n c e a plus b minus fee : Nat) : Prop :=
  a + plus + c + 2 * R^n = b + minus + fee + 2 + R^n * e

private theorem expand (n c e a plus b minus fee : Nat) :
    Exact (n+1) c e a plus b minus fee ↔
      lhs c (a % R) (plus % R) + R * (a/R + plus/R + 2 * R^n) =
      b % R + minus % R + fee % R + R * (b/R + minus/R + fee/R + 2 + R^n * e) := by
  unfold Exact lhs
  rw [Nat.pow_succ',Nat.mul_assoc R (R^n) e]
  unfold R
  omega

theorem sound (n : Nat) {c e a plus b minus fee : Nat}
    (hc : c < 4) (ha : a < R^n) (hp : plus < R^n) (hb : b < R^n)
    (hm : minus < R^n) (hf : fee < R^n) (rows : Rows n c e a plus b minus fee) :
    Exact n c e a plus b minus fee := by
  induction n generalizing c a plus b minus fee with
  | zero =>
    simp only [Rows,Exact,Nat.pow_zero,Nat.one_mul] at *
    omega
  | succ n ih =>
    obtain ⟨t,ht,h,tail⟩ := rows
    have first := (noWrap hc ht (digit a) (digit plus) (digit b)
      (digit minus) (digit fee)).mp h
    have div (x : Nat) (u : x < R^(n+1)) : x / R < R^n := by
      rw [Nat.pow_succ] at u
      exact (Nat.div_lt_iff_lt_mul (by decide : 0 < R)).mpr u
    have rest := ih ht (div _ ha) (div _ hp) (div _ hb) (div _ hm) (div _ hf) tail
    rw [expand,first]
    unfold Exact at rest
    unfold rhs
    unfold R at *
    omega

/-- An exact equation determines a valid intermediate biased carry.
  The two residuals differ by a multiple of R in the range (−R,4R). -/
private theorem splitCarry (l b hi lo : Nat)
    (boundL : 2 * R - 2 ≤ l ∧ l < 4 * R)
    (boundB : b ≤ 3 * R - 3)
    (h : l + R * hi = b + R * lo) :
    ∃ t, t < 4 ∧ l = b + R * t ∧ hi + t = lo := by
  refine ⟨lo-hi, ?_⟩
  unfold R at *
  omega

theorem complete (n : Nat) {c e a plus b minus fee : Nat}
    (hc : c < 4) (ha : a < R^n) (hp : plus < R^n) (hb : b < R^n)
    (hm : minus < R^n) (hf : fee < R^n) (exactSum : Exact n c e a plus b minus fee) :
    Rows n c e a plus b minus fee := by
  induction n generalizing c a plus b minus fee with
  | zero =>
    simp only [Rows,Exact,Nat.pow_zero,Nat.one_mul] at *
    omega
  | succ n ih =>
    rw [expand] at exactSum
    obtain ⟨t,ht,first,rest⟩ := splitCarry _ _ _ _ (by unfold lhs;unfold R;omega)
      (by unfold R;omega) exactSum
    refine ⟨t,ht,?_,?_⟩
    · apply (noWrap hc ht (digit a) (digit plus) (digit b) (digit minus) (digit fee)).mpr
      exact first
    · have div (x : Nat) (u : x < R^(n+1)) : x / R < R^n := by
        rw [Nat.pow_succ] at u
        exact (Nat.div_lt_iff_lt_mul (by decide : 0 < R)).mpr u
      apply ih ht (div _ ha) (div _ hp) (div _ hb) (div _ hm) (div _ hf)
      unfold Exact
      omega

abbrev Word := Fin (R^4)

def balanced (a plus b minus fee : Word) :=
  Rows 4 2 2 a.val plus.val b.val minus.val fee.val

theorem u128 : R^4 = 2^128 := by decide

theorem iff_sum (a plus b minus fee : Word) :
    balanced a plus b minus fee ↔ a.val + plus.val = b.val + minus.val + fee.val := by
  have h : balanced a plus b minus fee ↔ Exact 4 2 2 a.val plus.val b.val minus.val fee.val :=
    ⟨sound 4 (by decide) a.isLt plus.isLt b.isLt minus.isLt fee.isLt,
     complete 4 (by decide) a.isLt plus.isLt b.isLt minus.isLt fee.isLt⟩
  rw [h]
  unfold Exact
  omega

#print axioms noWrap
#print axioms sound
#print axioms complete
#print axioms iff_sum
end Monetary
