import FastpqFiatWord

/-! The signed words used when a strict-point field element is written out.
The generated serializer calls these helpers at the original widths.
A signed right shift is floor division. Low-bit masks are residues mod 2^k.
The range proof includes both signed i128 subtractions and the final i8 negation. -/

namespace Fastpq.Security.FiatNormalize
open StrictField (B Limbs)
set_option maxRecDepth 8192
set_option maxHeartbeats 600000

def s (w : Nat) (z : Int) := (z + 2^(w-1)) % 2^w - 2^(w-1)
def u (w : Nat) (z : Int) := z % 2^w

theorem signed_fit {w : Nat} {z : Int} (lo : 0 ≤ z+2^(w-1)) (hi : z+2^(w-1) < 2^w) :
    s w z = z := by rw [s,Int.emod_eq_of_lt lo hi]; omega

theorem mask_eq (w k : Nat) (hk : k ≤ w) (z : Int) :
    (u w z).toNat &&& (2^k-1) = (u k z).toNat := by
  rw [Nat.and_two_pow_sub_one_eq_mod]
  have h : 0 ≤ z % (2:Int)^w := Int.emod_nonneg _ (by exact Int.pow_ne_zero (by decide))
  have div : (2:Int)^k ∣ 2^w := ⟨2^(w-k),by rw [← Int.pow_add,Nat.add_sub_of_le hk]⟩
  apply Int.ofNat_inj.mp
  unfold u
  rw [Int.natCast_emod,Int.natCast_pow,Int.toNat_of_nonneg h]
  change z % 2^w % 2^k = ((z % 2^k).toNat : Int)
  rw [Int.emod_emod_of_dvd _ div,Int.toNat_of_nonneg (Int.emod_nonneg z (by exact Int.pow_ne_zero (by decide)))]

def subborrow (bit x y : Nat) : Nat × Nat :=
  let x1 := s 64 (s 128 (s 64 (s 128 x - s 128 bit)) - s 128 y)
  let x2 := s 8 (x1 / 2^51)
  let x3 := u 64 (u 51 (s 128 x1))
  (x3.toNat,(u 8 (s 8 0 - s 8 x2)).toNat)

def addcarry (bit x y : Nat) : Nat × Nat :=
  let x1 := u 64 bit + x + y
  let x2 := u 51 x1
  let x3 := u 8 (x1 / 2^51)
  (x2.toNat,x3.toNat)

def cmov (bit a b : Nat) : Nat :=
  let x1 := (255 - (255-bit))
  let x2 := (u 64 (u 64 (s 128 (s 8 (s 8 0 - s 8 x1))))).toNat
  (x2 &&& b) ||| ((0xffffffffffffffff-x2) &&& a)

theorem safe_sub {bit x y : Nat} (hb : bit ≤ 1) (hx : x ≤ B) (hy : y = B-19 ∨ y = B-1) :
    let t : Int := (x : Int) - bit
    let z : Int := t - y;
    -(2^63) ≤ t ∧ t < 2^63 ∧ -(2^63) ≤ z ∧ z < 2^63 ∧
    -(z/2^51) = (StrictField.borrow bit x y).2 ∧
    subborrow bit x y = StrictField.borrow bit x y := by
  have ok := StrictField.borrow_ok hb hx hy
  dsimp only at ok ⊢
  have bys : y < B := by omega
  unfold B at hx bys
  refine ⟨by omega,by omega,ok.2.2.2.1,ok.2.2.2.2.1,ok.2.2.2.2.2.2,?_⟩
  unfold subborrow
  dsimp only
  simp only [signed_fit (w := 128) (z := x) (by omega) (by omega),
    signed_fit (w := 128) (z := y) (by omega) (by omega),
    signed_fit (w := 128) (z := bit) (by omega) (by omega)]
  have diff : -(2^63) ≤ (x : Int)-bit-y ∧ (x : Int)-bit-y < 2^63 :=
    ⟨ok.2.2.2.1,ok.2.2.2.2.1⟩
  rw [signed_fit (w := 64) (z := (x:Int)-bit) (by omega) (by omega),
    signed_fit (w := 128) (z := (x:Int)-bit) (by omega) (by omega),
    signed_fit (w := 64) (z := (x:Int)-bit-y) (by omega) (by omega),
    signed_fit (w := 128) (z := (x:Int)-bit-y) (by omega) (by omega)]
  have neg := ok.2.2.2.2.2.2
  have fit : -1 ≤ ((x:Int)-bit-y)/2^51 ∧ ((x:Int)-bit-y)/2^51 ≤ 0 := by omega
  rw [signed_fit (w := 8) (z := ((x:Int)-bit-y)/2^51) (by omega) (by omega),
      signed_fit (w := 8) (z := ((x:Int)-bit-y)/2^51) (by omega) (by omega),
      signed_fit (w := 8) (z := 0) (by decide) (by decide)]
  apply Prod.ext <;> simp only [u] <;> omega

theorem safe_add {bit x y : Nat} (hb : bit ≤ 1) (hx : x < B) (hy : y < B) :
    addcarry bit x y = StrictField.addCarry bit x y ∧ bit+x+y < 2^64 := by
  simp only [B,addcarry,StrictField.addCarry,u,Prod.mk.injEq] at *
  omega

theorem cmov_eq {bit} (hb : bit ≤ 1) (k : Nat) :
    (cmov bit 0 0xffffffffffffffff &&& k) = StrictField.masked bit k := by
  have two : bit = 0 ∨ bit = 1 := by omega
  rcases two with rfl|rfl <;> rfl

open FiatWord (Word Range)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)

def emit : List (Word 8) → Option Bytes
  | [] => some []
  | b::bs => do return (← b).toNat.toUInt8 :: (← emit bs)

def Written (words : List (Word 8)) (n value : Nat) :=
  ∃ bs, emit words = some bs ∧ bs.length = n ∧ little bs = value

theorem empty : Written [] 0 0 := ⟨[],rfl,rfl,rfl⟩

theorem next {x : Word 8} {n i j ws k m}
    (h : Range x n i j) (tail : Written ws k m) :
    Written (x::ws) (k+1) (n+256*m) := by
  obtain ⟨⟨t,rfl,rfl⟩,_⟩ := h
  obtain ⟨bs,out,rfl,rfl⟩ := tail
  refine ⟨t.toNat.toUInt8 :: bs,by simp [emit,out],rfl,?_⟩
  have width := t.isLt
  rw [little,Nat.toUInt8,UInt8.toNat_ofNat',Nat.mod_eq_of_lt width]

theorem emitted {ws n m} (h : Written ws n m) : emit ws = some (writeLE n m) := by
  obtain ⟨bs,out,rfl,rfl⟩ := h
  rw [(CompactFields.write_little bs).1,out]

end Fastpq.Security.FiatNormalize
