import LoopFold

/-!
The verifier builds the left array by doubling the initialized prefix.
It copies and reverses that array for the right side. Indices are natural
numbers and bounds are for the prefixes actually read.
-/
namespace LoopWeights
open Setup Lean.Grind RankFold RankWeights LoopFold
variable {K : Type} [Field K]

def extend (old : Nat → K) (m : Nat) (r : K) : Nat → Nat → K
  | 0 => old
  | j+1 => fun a => if a=j+m then extend old m r j j*r else extend old m r j a

theorem untouched (old : Nat → K) (m : Nat) (r : K) (j i : Nat) (hi : i < m) :
    extend old m r j i = old i := by
  induction j with
  | zero => rfl
  | succ j ih => simp only [extend,if_neg (show i ≠ j+m by omega),ih]

theorem appended (old : Nat → K) (m : Nat) (r : K) (j i : Nat) (hi : i < j)
    (hj : j ≤ m) : extend old m r j (i+m) = old i * r := by
  induction j with
  | zero => omega
  | succ j ih =>
    simp only [extend]
    by_cases h : i=j
    · subst i
      rw [if_pos rfl, untouched _ _ _ _ _ (by omega)]
    · rw [if_neg (by omega), ih (by omega) (by omega)]

def build : (n : Nat) → Vec K n → (Nat → K) → Nat → (Nat → K)
  | 0, _, old, _ => old
  | n+1, (r,rs), old, m => build n rs (extend old m r m) (2*m)

theorem product (n : Nat) (rs : Vec K n) (old : Nat → K) (m i : Nat) (hi : i < m)
    (b : Bits n) :
    build n rs old m (i + m * address n b) = old i * weight n rs b := by
  induction n generalizing old i m with
  | zero => simp only [build,address,Nat.mul_zero,Nat.add_zero,weight,Semiring.mul_one]
  | succ n ih =>
    obtain ⟨r,rs⟩ := rs
    obtain ⟨p,b⟩ := b
    rw [build,weight,address]
    cases p
    · rw [if_neg (by decide),Nat.zero_add,
          show i + m*(2*address n b) = i + (2*m)*address n b by
            rw [← Nat.mul_assoc,Nat.mul_comm m 2],
          ih rs _ _ _ (by omega),untouched _ _ _ _ _ hi,if_neg (by decide),Semiring.one_mul]
    · rw [if_pos rfl,show i + m*(1+2*address n b) = i+m + (2*m)*address n b by
            rw [Nat.mul_add,Nat.mul_one,← Nat.mul_assoc,Nat.mul_comm m 2,Nat.add_assoc],
          ih rs _ _ _ (by omega),appended _ _ _ _ _ hi (Nat.le_refl m)]
      grind

def lvec (n : Nat) (rs : Vec K n) := build n rs (fun _ => 1) 1
def rvec (n : Nat) (rs : Vec K n) (j : Nat) := lvec n rs (2^n - 1 - j)

theorem leftAt (n : Nat) (rs : Vec K n) (i : Bits n) :
    lvec n rs (address n i) = weight n rs i := by
  have h := product n rs (fun _ => 1) 1 0 (by decide) i
  simp only [Nat.zero_add,Semiring.one_mul] at h
  exact h

theorem rightAt (n : Nat) (rs : Vec K n) (i : Bits n) :
    rvec n rs (address n i) = weight n rs (complement n i) := by
  have h := RankWeights.reverse n i
  rw [rvec, show 2^n - 1 - address n i = address n (complement n i) by omega, leftAt]

def replay (n : Nat) (z : Buffer K) (rs : Vec K n) :=
  count (2^n) fun i => lvec n rs i * count (2^n) (fun j => rvec n rs j * z i j)

theorem paired (n : Nat) (z : Buffer K) (rs : Vec K n) :
    replay n z rs = evaluate n (view n z) rs := by
  simp only [replay,enumerate,leftAt,rightAt,evaluate,view]

/-- The concrete 16 × 16 check, for any matrix and challenge sequence. -/
theorem concrete (z : Buffer K) (rs : Vec K 4) :
    replay 4 z rs =
    consume 4 (count 16 (fun i => z i i)) (packets 4 z rs) rs := by
  rw [paired]
  exact (agreed 4 z rs).symm

#print axioms product
#print axioms leftAt
#print axioms rightAt
#print axioms concrete
end LoopWeights
