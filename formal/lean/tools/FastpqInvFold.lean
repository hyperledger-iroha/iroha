import FastpqSignatureInput

/-! Graviola 0.4.5, arm64 edwards25519_scalarmuldouble.rs.
Words 1369–1383 and 1398–1412 fold signed five-limb products to four
unsigned limbs. Words 2103–2122 also choose the canonical representative. -/
namespace Fastpq.Security.InvFold
open SignatureInput (prime)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

def limb (x : Int) (i : Nat) : Int := x / 2^(64*i) % 2^64

def extr (x : Int) : Int := (limb x 4 * 2^64 + limb x 3) / 2^63 % 2^64

def asr (w : Int) : Int := w.bmod (2^64) / 2^63

/-- EXTR followed by ADD with ASR in the two intermediate rows,
or TST and CINC PL in the last row. -/
def factor (x : Int) (last : Bool) : Int :=
  let delta := if last then (if limb x 4 < 2^63 then 1 else 0) else asr (limb x 4)
  (extr x + delta) % 2^64

private theorem extract (x : Int) : extr x = x / 2^255 % 2^64 := by
  simp only [extr,limb]
  omega

private theorem sign (x : Int) (h : -2^315 < x ∧ x < 2^315) :
    (limb x 4 < 2^63 ↔ 0 ≤ x) ∧ asr (limb x 4) = (if x < 0 then -1 else 0) := by
  simp only [asr,limb,Int.bmod_def]
  constructor
  · omega
  · split <;> split <;> omega

private theorem q (x : Int) (last : Bool) (h : -2^315 < x ∧ x < 2^315) :
    (factor x last).bmod (2^64) = x / 2^255 + (if x < 0 then -1 else 0)
      + (if last then 1 else 0) := by
  obtain ⟨hs,ha⟩ := sign x h
  simp only [factor,extract,hs,ha,Int.bmod_def]
  cases last <;> simp only [Bool.false_eq_true, ↓reduceIte] <;>
    by_cases hx : x < 0 <;> simp only [hx,show (0 ≤ x) ↔ ¬ x < 0 by omega,
      not_true_eq_false,not_false_eq_true,↓reduceIte] <;> split <;> omega

/-- Four additions with carry. A negative low addend
also models SUBS followed by three subtractions with borrow. -/
def chain (a b c d i j k l : Int) : Int :=
  let s := a+i
  let t := b+j+s/2^64
  let u := c+k+t/2^64
  let v := d+l+u/2^64
  s%2^64 + t%2^64*2^64 + u%2^64*2^128 + v%2^64*2^192

private theorem chain_eq (a b c d i j k l : Int) :
    chain a b c d i j k l =
      (a+b*2^64+c*2^128+d*2^192+i+j*2^64+k*2^128+l*2^192) % 2^256 := by
  simp only [chain]
  omega

/-- MUL and SMULH form the signed product. ASR sign extends its
upper half. ADD with LSL toggles bit 255 when the factor is odd. -/
def fold (x t : Int) : Int :=
  let product := t.bmod (2^64)*19
  let hi := product / 2^64 % 2^64
  let ext := asr hi % 2^64
  let top := (limb x 3 + (t*2^63)%2^64)%2^64
  chain (limb x 0) (limb x 1) (limb x 2) top (product%2^64) hi ext ext

private theorem extension (z : Int) (h : -2^127 ≤ z ∧ z < 2^127) :
    let w := z / 2^64 % 2^64
    let e := asr w % 2^64
    z%2^64 + w*2^64 + e*2^128 + e*2^192 = z%2^256 := by
  simp only [asr,Int.bmod_def]
  split <;> omega

private theorem toggle (x t : Int) :
    limb x 0 + limb x 1*2^64 + limb x 2*2^128 +
      ((limb x 3 + (t*2^63)%2^64)%2^64)*2^192 =
      (x - t.bmod (2^64)*2^255)%2^256 := by
  simp only [limb,Int.bmod_def]
  split <;> omega

theorem fold_eq (x t : Int) : fold x t = (x - t.bmod (2^64)*(prime : Int))%2^256 := by
  have h : -2^127 ≤ t.bmod (2^64)*19 ∧ t.bmod (2^64)*19 < 2^127 := by
    rw [Int.bmod_def]
    split <;> omega
  have e := extension _ h
  have v := toggle x t
  simp only [fold,chain_eq,prime]
  dsimp only at e
  omega

/-- CSEL MI tests the sign of the last ADCS result. SUBS/SBCS/SBC
propagate the borrow and AND clears the high bit of the fourth limb. -/
def finish (y : Int) : Int :=
  let d := if 2^63 ≤ limb y 3 then 19 else 0
  let v := chain (limb y 0) (limb y 1) (limb y 2) (limb y 3) (-d) 0 0 0
  v%2^192 + limb v 3%2^63*2^192

private theorem finish_eq (y : Int) : finish y =
    (y - (if 2^255 ≤ y%2^256 then 19 else 0)) % 2^255 := by
  have signbit : 2^63 ≤ limb y 3 ↔ 2^255 ≤ y%2^256 := by
    simp only [limb]
    omega
  by_cases h : 2^255 ≤ y%2^256 <;>
    simp only [finish,signbit,h,↓reduceIte,chain_eq] <;> simp only [limb] <;> omega

def loose (x : Int) : Int := fold x (factor x false)
def canonical (x : Int) : Int := finish (fold x (factor x true))

/-- The intermediate bias keeps the unwrapped result in [0, 2^256). -/
theorem loose_bounds (x : Int) (h : -2^315 < x ∧ x < 2^315) :
    let z := x - (factor x false).bmod (2^64)*(prime : Int)
    0 ≤ z ∧ z < 2^256 := by
  simp only [q _ _ h,Bool.false_eq_true,↓reduceIte,prime]
  split <;> omega

theorem reduced (x : Int) (h : -2^315 < x ∧ x < 2^315) :
    0 ≤ loose x ∧ loose x < 2^256 ∧ loose x % (prime : Int) = x % (prime : Int) := by
  have b := loose_bounds x h
  rw [loose,fold_eq,Int.emod_eq_of_lt b.1 b.2,Int.sub_mul_emod_self_right]
  exact ⟨b.1,b.2,rfl⟩

/-- Incrementing the bias moves the result one modulus lower. -/
theorem final_bounds (x : Int) (h : -2^315 < x ∧ x < 2^315) :
    let z := x - (factor x true).bmod (2^64)*(prime : Int)
    (-(prime : Int)) ≤ z ∧ z < (prime : Int) := by
  simp only [q _ _ h,↓reduceIte,prime]
  split <;> omega

private theorem correct (z : Int) (h : -(prime : Int) ≤ z ∧ z < (prime : Int)) :
    finish (z % 2^256) = z % (prime : Int) := by
  rw [finish_eq]
  unfold prime at *
  split <;> omega

theorem final_eq (x : Int) (h : -2^315 < x ∧ x < 2^315) :
    canonical x = x % (prime : Int) := by
  rw [canonical,fold_eq,correct _ (final_bounds x h),Int.sub_mul_emod_self_right]

def Checked : Prop := ∀ x : Int, (-2^315 < x ∧ x < 2^315) →
  0 ≤ loose x ∧ loose x < 2^256 ∧ loose x % (prime : Int) = x % (prime : Int) ∧
  canonical x = x % (prime : Int)

theorem checked : Checked := by
  intro x h
  obtain ⟨lo,hi,eq⟩ := reduced x h
  exact ⟨lo,hi,eq,final_eq x h⟩

end Fastpq.Security.InvFold
