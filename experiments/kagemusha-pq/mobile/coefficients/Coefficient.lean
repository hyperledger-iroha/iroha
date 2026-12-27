import Std

/-!
Radix equations from lift.rs, independently of any commitment system.
The inputs here are *all* digit equations with range hypotheses. This
does not turn a random combination into a proof of the hypotheses.
-/
namespace Coefficient
abbrev q : Int := 18446744073709551557
abbrev p : Int := 18446744069414584321
abbrev b : Int := 65536

/-- At most 32768 input limbs times four digit pairs per output place.
The quotient times p has at most four summands per output place. -/
theorem digit_exact (a d y c next : Int)
    (ha : 0 ≤ a ∧ a ≤ 131072 * 65535 * 65535)
    (hd : 0 ≤ d ∧ d ≤ 4 * 65535 * 65535)
    (hy : 0 ≤ y ∧ y < b)
    (hc : -8589934592 < c ∧ c < 8589934592)
    (hn : -8589934592 < next ∧ next < 8589934592)
    (he : (a - d - y + c - b * next) % q = 0) :
    a - d - y + c = b * next := by
  unfold b at *
  unfold q at he
  omega

def eval : List Int → Int
  | [] => 0
  | a :: xs => a + b * eval xs

/-- A checked column followed by the remaining columns in increasing order. -/
inductive Columns : Int → List Int → List Int → List Int → Prop where
  | done : Columns 0 [] [] []
  | step {a d y c n : Int} {xs ds ys : List Int} :
      (0 ≤ a ∧ a ≤ 131072 * 65535 * 65535) →
      (0 ≤ d ∧ d ≤ 4 * 65535 * 65535) →
      (0 ≤ y ∧ y < b) →
      (-8589934592 < c ∧ c < 8589934592) →
      (-8589934592 < n ∧ n < 8589934592) →
      (a - d - y + c - b * n) % q = 0 →
      Columns n xs ds ys →
      Columns c (a :: xs) (d :: ds) (y :: ys)

/-- The carry terms telescope over the integers even for negative carries. -/
theorem telescope {c xs ds ys} (h : Columns c xs ds ys) :
    eval xs - eval ds - eval ys + c = 0 := by
  induction h with
  | done => decide
  | @step a d y c n xs ds ys ha hd hy hc hn he _ ih =>
      have := digit_exact a d y c n ha hd hy hc hn he
      simp only [eval]
      unfold b at *
      omega

/-- If the coefficient vectors encode the actual convolution sum and
the digit convolution with p, this gives the unique canonical result. -/
theorem goldilocks {xs ds ys} {quotient total : Int}
    (h : Columns 0 xs ds ys) (hx : eval xs = total)
    (hd : eval ds = quotient * p) (hy : 0 ≤ eval ys ∧ eval ys < p) :
    total % p = eval ys := by
  have ht := telescope h
  unfold p at *
  omega

#print axioms digit_exact
#print axioms telescope
#print axioms goldilocks
end Coefficient
