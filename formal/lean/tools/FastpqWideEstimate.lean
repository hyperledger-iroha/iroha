import FastpqScalarWords

/-! Arithmetic of Graviola 0.4.5's low/aarch64/bignum_mod_n25519.rs.
The input words run from least to most significant. The initial phase
uses LSR and AND. The loop uses EXTR followed by a wrapping subtraction
and combines the retained bits of m2 and m3. Both phases use one masked
addition of the order when the subtraction borrows. -/
namespace Fastpq.Security.WideEstimate
open SignatureInput (order)
set_option maxRecDepth 4096
set_option maxHeartbeats 1200000

def delta : Nat := 27742317777372353535851937790883648493

def v (a b c d : Nat) := a + 2^64 * (b + 2^64 * (c + 2^64 * d))

def firstQ (d : Nat) := d / 2^60

def nextQ (c d : Nat) :=
  (((d * 2^64 + c) / 2^60 % 2^64 + 2^64) - d / 2^60) % 2^64

def nextTop (c d : Nat) := (c % 2^60 + d / 2^60 * 2^60) % 2^64

theorem first (a b c d : Nat) (ha : a < 2^64) (hb : b < 2^64)
    (hc : c < 2^64) (hd : d < 2^64) :
    let q := firstQ d
    let x := v a b c d
    let y := v a b c (d % 2^60)
    q < 2^64 ∧ x = y + q*2^252 ∧ q*delta ≤ y + order ∧ y < q*delta + order := by
  dsimp only [v,firstQ,delta,order]
  omega

private theorem regular (c d : Nat) (hc : c < 2^64) (hd : d < 2^60) :
    nextQ c d = d*16 + c / 2^60 ∧ nextTop c d = c % 2^60 := by
  unfold nextQ nextTop
  have digits : (d*2^64 + c) / 2^60 = d*16 + c / 2^60 := by omega
  rw [digits,Nat.div_eq_of_lt hd,Nat.mod_eq_of_lt (by omega : d*16 + c / 2^60 < 2^64)]
  omega

/-- If m3 reaches 2^60, reduction of the previous result forces m2
to zero. The extracted low word is zero and SUB wraps to 2^64 - 1. -/
private theorem limit (a b c d : Nat) (hd : 2^60 ≤ d) (prev : v a b c d < order) :
    d = 2^60 ∧ c = 0 ∧ nextQ c d = 2^64 - 1 ∧ nextTop c d = 2^60 := by
  unfold v order at prev
  have top : d = 2^60 := by omega
  have zero : c = 0 := by omega
  rw [top,zero]
  decide

theorem step (a b c d e : Nat) (ha : a < 2^64) (hb : b < 2^64)
    (hc : c < 2^64) (hd : d < 2^64) (he : e < 2^64) (hprev : v a b c d < order) :
    let q := nextQ c d
    let x := e + 2^64 * v a b c d
    let y := v e a b (nextTop c d)
    q < 2^64 ∧ x = y + q*2^252 ∧ q*delta ≤ y + order ∧ y < q*delta + order := by
  dsimp only
  by_cases small : d < 2^60
  · obtain ⟨q,top⟩ := regular c d hc small
    rw [q,top]
    unfold v delta order
    omega
  · obtain ⟨_,_,q,top⟩ := limit a b c d (by omega) hprev
    rw [q,top]
    unfold v order at hprev
    unfold v delta order
    omega

/-- EXTR and SUB cap the estimated quotient at the largest 64-bit word.
The inline assembly's source comment has the direction of this cap reversed. -/
theorem estimate (a b c d e : Nat) (ha : a < 2^64) (hb : b < 2^64)
    (hc : c < 2^64) (hd : d < 2^64) (he : e < 2^64) (hprev : v a b c d < order) :
    nextQ c d = min ((e + 2^64 * v a b c d) / 2^252) (2^64-1) := by
  obtain ⟨bound,eq,_,_⟩ := step a b c d e ha hb hc hd he hprev
  rw [eq,Nat.add_mul_div_right _ _ (by decide)]
  by_cases small : d < 2^60
  · have low : v e a b (nextTop c d) < 2^252 := by
      rw [(regular c d hc small).2]
      unfold v
      omega
    rw [Nat.div_eq_of_lt low,Nat.zero_add,Nat.min_eq_left (by omega)]
  · rw [(limit a b c d (by omega) hprev).2.2.1,Nat.min_eq_right (by omega)]

private theorem reduce (whole m x z t k : Nat) (small : z < m) (fit : m < whole)
    (fact : x = z + k*m) (wrapped : t = z + whole) : t % whole = x % m := by
  rw [wrapped,fact,Nat.add_mul_mod_self_right,Nat.mod_eq_of_lt small,Nat.add_mod_right,
    Nat.mod_eq_of_lt (Nat.lt_trans small fit)]

/-- Combine the wrapped four-word difference and the conditional add.
The lower bound permits an exact zero result after a borrow. -/
theorem result (x y q : Nat) (hq : q < 2^64) (hx : x = y + q*2^252)
    (lo : q*delta ≤ y + order) (hi : y < q*delta + order) :
    (y + 2^256 - q*delta + (if y < q*delta then order else 0)) % 2^256 = x % order := by
  have fits : order < 2^256 := by decide
  have product : q * delta < 2^256 := by unfold delta; omega
  by_cases borrow : y < q*delta
  · simp only [borrow,↓reduceIte]
    refine reduce _ _ _ (y+order-q*delta) _ (q-1) ?_ fits ?_ ?_
    · omega
    · have positive : q ≠ 0 := by intro zero; rw [zero,Nat.zero_mul] at borrow; omega
      have enough : order ≤ q*order := Nat.le_mul_of_pos_left _ (Nat.pos_of_ne_zero positive)
      have factor : q*order = q*2^252 + q*delta := Nat.mul_add _ _ _
      rw [Nat.sub_mul,Nat.one_mul]
      omega
    · omega
  · simp only [borrow,↓reduceIte]
    refine reduce _ _ _ (y-q*delta) _ q ?_ fits ?_ ?_
    · omega
    · rw [show order = 2^252 + delta by rfl,Nat.mul_add]
      omega
    · omega

end Fastpq.Security.WideEstimate
