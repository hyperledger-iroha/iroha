import RankBudget

/-!
Additional rejections from the fixed-order pivots of the block mask.
The first four rows involve only u and v. Rows 5 through 8 are
quartic-coordinate projections of powers with exponent at most 17.
Rows 13 through 16 project polynomials of degree at most 16. Every
other row is constant in the last point. Assume each projection uses
a linear combination of the four Frobenius powers and the product of
leading minors has the indicated degree bound. A single admissible
draw gives the nonzero evaluation needed below.
-/
namespace Gap.BlockBudget
open Lean.Grind RankBudget

def degreeFactor (k : Nat) : Nat :=
  17 * min 4 (k - 4) + 16 * min 4 (k - 12)

def extra : Nat := ((List.range 18).map fun i => degreeFactor (i+1)).sum * p^3

theorem overhead : extra = 1138 * p^3 := by decide

variable {K : Type} [Field K]

/-- Appends a third rejection class to the two earlier guards.
    No lower bound on the probability of obtaining an admissible
    prefix is assumed or deduced here. A prefix with no successful
    quartic draw never produces an accepted proof. -/
theorem count {P R : Polynomial K} {i j : Nat}
    (pb : below P (2*n+1)) (pn : coeff P i ≠ 0)
    (rb : below R (extra+1)) (rn : coeff R j ≠ 0)
    (rejected success : List K) (accepted original : Nat)
    (prior : beforeRank - rankLoss ≤ original)
    (partition : rejected.length + accepted = original)
    (rd : rejected.Nodup) (rz : ∀ z ∈ rejected, ev R z = 0)
    (sd : success.Nodup) (sz : ∀ z ∈ success, ev P z = 0) :
    beforeRank - rankLoss - extra ≤ accepted ∧
    rejected.length * 2^53 < original ∧
    success.length * 2^234 < accepted := by
  have rr := roots_bound rb rn rd rz
  have sr := roots_bound pb pn sd sz
  have after : beforeRank - rankLoss - extra ≤ accepted := by omega
  have h₁ : extra * 2^53 < beforeRank - rankLoss := by decide
  have h₂ : 2*n * 2^234 < beforeRank - rankLoss - extra := by decide
  exact ⟨after, Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ rr) (Nat.lt_of_lt_of_le h₁ prior),
    Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ sr) (Nat.lt_of_lt_of_le h₂ after)⟩
end Gap.BlockBudget

#print axioms Gap.BlockBudget.overhead
#print axioms Gap.BlockBudget.count
