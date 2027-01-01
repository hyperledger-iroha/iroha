import Std

/-!
Integer denominators for the direct test in the Goldilocks quadratic
extension. The denominator is a lower bound for uniform sampling among
admissible ordered pairs. It excludes at most p base points and n-1 roots
of a nonzero G at either draw, then the first point and its conjugate.
This is conditional counting, with no hash or commitment assumption.
-/
set_option exponentiation.threshold 320
namespace Gap.PairCount
def p : Nat := 18446744069414584321
def n : Nat := 1048576
def domain := p*p - p - (n-1)

theorem count (success total : Nat)
    (a : success ≤ 2*n*(2*n-1)) (b : domain*(domain-2) ≤ total) :
    success * 2^214 < total := by
  have c : (2*n*(2*n-1))*2^214 < domain*(domain-2) := by decide
  exact Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ a) (Nat.lt_of_lt_of_le c b)

/-- At most 358 independent 64-bit draws per call. If the call fails,
    at least thirteen positions fell outside the field. Even the count
    of ordered position tuples suffices for a union bound over seven calls. -/
theorem sampler_budget :
    2 * 173 + 12 = 358 ∧
    7 * 358^13 * (2^64-p)^13 * 2^300 < (2^64 : Nat)^13 := by decide
end Gap.PairCount
#print axioms Gap.PairCount.count
#print axioms Gap.PairCount.sampler_budget
