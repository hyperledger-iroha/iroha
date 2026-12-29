import Std

/-!
Exact integer obligations of the direct monetary coefficient check.
The call site still owes equality to the state and transfer commitments.
-/
namespace DirectMoney

theorem square (x : Int) : 1 ≤ (2*x-1)^2 ∧ ((2*x-1)^2 = 1 ↔ x = 0 ∨ x = 1) := by
  have key : (2*x-1)^2 = 1 + 4 * (x * (x - 1)) := by grind
  have pos : 0 ≤ x * (x - 1) := by
    by_cases h : x ≤ 0
    · exact Int.mul_nonneg_of_nonpos_of_nonpos h (by omega)
    · exact Int.mul_nonneg (by omega) (by omega)
  have hz : x * (x-1) = 0 ↔ x = 0 ∨ x = 1 := by rw [Int.mul_eq_zero]; omega
  omega

def centered : List Int → Int
| [] => 0
| x::xs => (2*x-1)^2 + centered xs

theorem binary (xs : List Int) :
    xs.length ≤ centered xs ∧
    (centered xs ≤ xs.length ↔ ∀ x ∈ xs, x = 0 ∨ x = 1) := by
  induction xs with
  | nil => simp [centered]
  | cons x xs ih =>
    rw [centered,List.length_cons,List.forall_mem_cons]
    obtain ⟨x0,x1⟩ := square x
    obtain ⟨p,q⟩ := ih
    constructor
    · omega
    · constructor
      · intro hz
        exact ⟨x1.mp (by omega),q.mp (by omega)⟩
      · rintro ⟨hx,hs⟩
        have eq := x1.mpr hx
        have rest := q.mpr hs
        omega

def B : Int := 4294967296
def q : Int := 18446744069414584321

theorem digit (o v f n c k : Int)
    (ho : 0 ≤ o ∧ o < B) (hv : 0 ≤ v ∧ v < B)
    (hf : 0 ≤ f ∧ f < B) (hn : 0 ≤ n ∧ n < B)
    (hc : -2 ≤ c ∧ c ≤ 1) (hk : -2 ≤ k ∧ k ≤ 1)
    (s : Bool) :
    let delta := if s then -v-f else v
    let z := o + delta + c - n - B*k
    (-4*B) < z ∧ z < 4*B ∧ (z % q = 0 ↔ z = 0) := by
  unfold B q at *
  cases s <;> simp only [Bool.false_eq_true, if_false, if_true] <;> omega

/-- Biased two-bit encoding of an internal carry. -/
theorem carry (a b : Int) (ha : a = 0 ∨ a = 1) (hb : b = 0 ∨ b = 1) :
    -2 ≤ a + 2*b - 2 ∧ a + 2*b - 2 ≤ 1 := by omega

/-- Slack is the eight-bit representation of popcount(amount) minus the
    active selector. A bootstrap also requires the population count zero. -/
theorem positive (t : Int) (bound : 0 ≤ t ∧ t ≤ 128) (boot : Bool) :
    (∃ z : Int, 0 ≤ z ∧ z < 256 ∧
      (t-z-(if boot then 0 else 1)) % q = 0 ∧ (boot = true → t % q = 0)) ↔
      (t = 0 ↔ boot = true) := by
  unfold q
  cases boot
  · simp only [Bool.false_eq_true,if_false, false_implies, and_true]
    constructor
    · rintro ⟨z,_,_,h⟩
      exact iff_false_intro (by omega)
    · intro h
      have h1 : t ≠ 0 := fun e => h.mp e
      exact ⟨t-1,by omega,by omega,by omega⟩
  · simp only [if_true, true_implies]
    constructor
    · rintro ⟨z,_,_,_,h⟩
      exact iff_true_intro (by omega)
    · intro h
      have h1 := h.mpr True.intro
      exact ⟨0,by decide,by decide,by omega,by omega⟩

/-- Apply to differences old + signed amount − charged fee − new.
    Carries at the two outer ends are fixed to zero. -/
theorem conserve (z0 z1 z2 z3 c1 c2 c3 : Int)
    (h0 : z0 = B*c1) (h1 : z1+c1 = B*c2)
    (h2 : z2+c2 = B*c3) (h3 : z3+c3 = 0) :
    z0 + B*(z1 + B*(z2 + B*z3)) = 0 := by
  unfold B at *
  omega

/-- No modular wrap for the exact centered norm when an independent
    extractor gives short integer coefficients with this explicit bound.
    The bound is an assumption, not supplied by the arithmetic test. -/
theorem shortNorm (u : Int) (h : -16777216 ≤ u ∧ u ≤ 16777216) :
    (2*u-1)^2 ≤ 33554433^2 := by
  have h1 : -33554433 ≤ 2*u-1 ∧ 2*u-1 ≤ 33554433 := by omega
  have h2 := Int.mul_nonneg
    (show 0 ≤ 33554433 + (2*u-1) by omega)
    (show 0 ≤ 33554433 - (2*u-1) by omega)
  grind

theorem shortList (xs : List Int) (bounded : ∀ x ∈ xs, -16777216 ≤ x ∧ x ≤ 16777216) :
    centered xs ≤ (xs.length : Int) * 33554433^2 := by
  induction xs with
  | nil => simp [centered]
  | cons x xs ih =>
    rw [List.forall_mem_cons] at bounded
    specialize ih bounded.2
    have := shortNorm x bounded.1
    rw [centered,List.length_cons]
    omega

theorem exactNorm (xs : List Int) (size : xs.length = 5646)
    (bounded : ∀ x ∈ xs, -16777216 ≤ x ∧ x ≤ 16777216)
    (claim : centered xs % q = 5646) :
    ∀ x ∈ xs, x = 0 ∨ x = 1 := by
  have h := shortList xs bounded
  have p := binary xs
  apply p.2.mp
  unfold q at claim
  omega

#print axioms binary
#print axioms digit
#print axioms carry
#print axioms positive
#print axioms conserve
#print axioms shortList
#print axioms exactNorm
end DirectMoney
