import FastpqStrictFieldBytes

/-! Width-indexed unsigned Rust expressions from curve25519_64.rs.
A checked arithmetic overflow or invalid shift count stops evaluation.
Cast truncation is explicit. Range proofs show that the checked and
wrapping values coincide on the field inputs used in the parser. -/

namespace Fastpq.Security.FiatWord
open StrictField (Limbs)
set_option maxHeartbeats 500000

abbrev Word (w : Nat) := Option (BitVec w)

def literal (w n : Nat) : Word w := some (BitVec.ofNat w n)
def cast (v : Nat) (x : Word w) : Word v := x.map (fun b => BitVec.ofNat v b.toNat)

def add (x y : Word w) : Word w := do
  let a ← x
  let b ← y
  if a.toNat + b.toNat < 2^w then some (a+b) else none

def sub (x y : Word w) : Word w := do
  let a ← x
  let b ← y
  if b.toNat ≤ a.toNat then some (a-b) else none

def mul (x y : Word w) : Word w := do
  let a ← x
  let b ← y
  if a.toNat * b.toNat < 2^w then some (a*b) else none

def mask (x y : Word w) : Word w := do
  let a ← x
  let b ← y
  return a &&& b

def shr (x : Word w) (k : Nat) : Word w := do
  let a ← x
  if k < w then some (a >>> k) else none

def shl (x : Word w) (k : Nat) : Word w := do
  let a ← x
  if k < w then some (a <<< k) else none

def store (a b c d e : Word 64) : Option Limbs := do
  return ⟨(← a).toNat,(← b).toNat,(← c).toNat,(← d).toNat,(← e).toNat⟩

/-- A certificate names both the lifted mathematical value and an
inclusive interval for the result of a concrete word operation. -/
def Range (x : Word w) (n lo hi : Nat) :=
  (∃ b, x = some b ∧ b.toNat = n) ∧ lo ≤ n ∧ n ≤ hi

variable {w n i j m a b : Nat} {x y : Word w}

theorem input_ok (w : Nat) (bound : n ≤ j) (hi : j < 2^w) :
    Range (literal w n) n 0 j :=
  ⟨⟨_,rfl,StrictField.castWord _ _ (Nat.lt_of_le_of_lt bound hi)⟩,Nat.zero_le _,bound⟩

theorem lit_ok (w n : Nat) (h : n < 2^w) : Range (literal w n) n n n :=
  ⟨⟨_,rfl,StrictField.castWord _ _ h⟩,Nat.le_refl _,Nat.le_refl _⟩

theorem cast_ok (v : Nat) (hx : Range x n i j) (fit : j < 2^v) :
    Range (cast v x) n i j := by
  obtain ⟨⟨t,rfl,eq⟩,lo,hi⟩ := hx
  exact ⟨⟨_,rfl,by dsimp only; rw [eq,StrictField.castWord _ _ (Nat.lt_of_le_of_lt hi fit)]⟩,lo,hi⟩

theorem add_ok (hx : Range x n i j) (hy : Range y m a b) (fit : j+b < 2^w) :
    Range (add x y) (n+m) (i+a) (j+b) := by
  obtain ⟨⟨s,rfl,rfl⟩,left,right⟩ := hx
  obtain ⟨⟨t,rfl,rfl⟩,lo,hi⟩ := hy
  have small := Nat.lt_of_le_of_lt (Nat.add_le_add right hi) fit
  refine ⟨⟨s+t,by simp [add,small],?_⟩,Nat.add_le_add left lo,Nat.add_le_add right hi⟩
  rw [BitVec.toNat_add,Nat.mod_eq_of_lt small]

theorem sub_ok (hx : Range x n i j) (hy : Range y m a b) (fit : b ≤ i) :
    Range (sub x y) (n-m) (i-b) (j-a) := by
  obtain ⟨⟨s,rfl,rfl⟩,left,right⟩ := hx
  obtain ⟨⟨t,rfl,rfl⟩,lo,hi⟩ := hy
  have small : t.toNat ≤ s.toNat := by omega
  refine ⟨⟨s-t,by simp [sub,small],?_⟩,by omega,by omega⟩
  rw [BitVec.toNat_sub]
  have limit := s.isLt
  rw [show 2^w - t.toNat + s.toNat = 2^w + (s.toNat-t.toNat) by omega,
    Nat.add_mod_left,Nat.mod_eq_of_lt (by omega)]

theorem mul_ok (hx : Range x n i j) (hy : Range y m a b) (fit : j*b < 2^w) :
    Range (mul x y) (n*m) (i*a) (j*b) := by
  obtain ⟨⟨s,rfl,rfl⟩,left,right⟩ := hx
  obtain ⟨⟨t,rfl,rfl⟩,lo,hi⟩ := hy
  have small := Nat.lt_of_le_of_lt (Nat.mul_le_mul right hi) fit
  refine ⟨⟨s*t,by simp [mul,small],?_⟩,Nat.mul_le_mul left lo,Nat.mul_le_mul right hi⟩
  rw [BitVec.toNat_mul,Nat.mod_eq_of_lt small]

theorem mask_ok (k : Nat) (hx : Range x n i j) (hy : Range y m a b)
    (size : m = 2^k-1) : Range (mask x y) (n%2^k) 0 (2^k-1) := by
  obtain ⟨⟨s,rfl,rfl⟩,_⟩ := hx
  obtain ⟨⟨t,rfl,rfl⟩,_⟩ := hy
  refine ⟨⟨s &&& t,rfl,?_⟩,Nat.zero_le _,?_⟩
  · rw [BitVec.toNat_and,size,Nat.and_two_pow_sub_one_eq_mod]
  · have h := Nat.mod_lt s.toNat (Nat.pow_pos (by decide : 0 < 2) (n := k))
    omega

theorem shr_ok (k : Nat) (hx : Range x n i j) (fit : k < w) :
    Range (shr x k) (n/2^k) 0 (j/2^k) := by
  obtain ⟨⟨s,rfl,rfl⟩,_,hi⟩ := hx
  refine ⟨⟨s >>> k,by simp [shr,fit],?_⟩,Nat.zero_le _,Nat.div_le_div_right hi⟩
  rw [BitVec.toNat_ushiftRight,Nat.shiftRight_eq_div_pow]

theorem shl_ok (k : Nat) (hx : Range x n i j) (fit : k < w) (small : j*2^k < 2^w) :
    Range (shl x k) (n*2^k) 0 (j*2^k) := by
  obtain ⟨⟨s,rfl,rfl⟩,_,hi⟩ := hx
  have upper := Nat.mul_le_mul_right (2^k) hi
  refine ⟨⟨s <<< k,by simp [shl,fit],?_⟩,Nat.zero_le _,upper⟩
  rw [BitVec.toNat_shiftLeft,Nat.shiftLeft_eq,Nat.mod_eq_of_lt (Nat.lt_of_le_of_lt upper small)]

theorem store_ok {x₁ x₂ x₃ x₄ x₅ : Word 64} {n₁ n₂ n₃ n₄ n₅ i₁ i₂ i₃ i₄ i₅ j₁ j₂ j₃ j₄ j₅}
    (h₁ : Range x₁ n₁ i₁ j₁) (h₂ : Range x₂ n₂ i₂ j₂) (h₃ : Range x₃ n₃ i₃ j₃)
    (h₄ : Range x₄ n₄ i₄ j₄) (h₅ : Range x₅ n₅ i₅ j₅) :
    store x₁ x₂ x₃ x₄ x₅ = some ⟨n₁,n₂,n₃,n₄,n₅⟩ := by
  obtain ⟨⟨_,rfl,rfl⟩,_⟩ := h₁
  obtain ⟨⟨_,rfl,rfl⟩,_⟩ := h₂
  obtain ⟨⟨_,rfl,rfl⟩,_⟩ := h₃
  obtain ⟨⟨_,rfl,rfl⟩,_⟩ := h₄
  obtain ⟨⟨_,rfl,rfl⟩,_⟩ := h₅
  rfl

end Fastpq.Security.FiatWord
