import Chunks

/-!
The first complete aligned subtree has high address bits all zero.
For the wallet the six high zeros select a coset with step equal to
the original step raised to 64.
-/
namespace RankTwo.Transpose
open Setup Lean.Grind
variable {K : Type u} [Field K]

def zeros : (m : Nat) → Bits m
  | 0 => ()
  | m+1 => (false,zeros m)

def firstBlock (m n : Nat) (i : Bits n) : Bits (m+n) := plus m n i (zeros m)

theorem zero_digits (m : Nat) :
    number m (zeros m) = 0 ∧ reversed m (zeros m) = 0 := by
  induction m with
  | zero => exact ⟨rfl,rfl⟩
  | succ m ih => simp [zeros,number,reversed,ih]

theorem first_address (m n : Nat) (i : Bits n) :
    number (m+n) (firstBlock m n i) = number n i := by
  induction n with
  | zero => exact (zero_digits m).1
  | succ n ih =>
    obtain ⟨b,t⟩ := i
    change number ((m+n)+1) (b,firstBlock m n t) = number (n+1) (b,t)
    rw [number,number,ih]

theorem first_exponent (m n : Nat) (i : Bits n) :
    reversed (m+n) (firstBlock m n i) = 2^m * reversed n i := by
  induction n with
  | zero => rw [reversed,Nat.mul_zero]; exact (zero_digits m).2
  | succ n ih =>
    obtain ⟨b,t⟩ := i
    change reversed ((m+n)+1) (b,firstBlock m n t) = 2^m * reversed (n+1) (b,t)
    rw [reversed,reversed,ih,Nat.mul_add,Nat.pow_add]
    cases b <;> simp

private theorem compound (x : K) (k n : Nat) : x^(k*n) = (x^k)^n := by
  induction n with
  | zero => simp only [Nat.mul_zero,Semiring.pow_zero]
  | succ n ih => rw [Nat.mul_succ,Semiring.pow_add,ih,Semiring.pow_succ (x^k)]

theorem first_coset (m n : Nat) (start step : K) (i : Bits n) :
    roots (m+n) start step (firstBlock m n i) = roots n start (step^(2^m)) i := by
  unfold roots
  rw [first_exponent,compound]

/-- The 2^17 initial leaves in a 2^23 tree. -/
theorem wallet_coset (start step : K) (i : Bits 17) :
    roots 23 start step (firstBlock 6 17 i) = roots 17 start (step^64) i :=
  first_coset 6 17 start step i

#print axioms zero_digits
#print axioms first_address
#print axioms first_exponent
#print axioms first_coset
#print axioms wallet_coset
end RankTwo.Transpose
