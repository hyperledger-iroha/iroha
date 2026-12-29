import FastpqGuardRows

/-! The sign branch uses bit 31 of the sign-extended byte from X0+31.
The final LDPs read a different copy, with that sign bit cleared. -/
namespace Fastpq.Security.GuardScalar
open NoritoProof (Bytes)
open DecoderRefinement (little)
open SignatureInput (prime yPart signBit little_append)
open GuardRows (byte)
set_option maxHeartbeats 800000
set_option maxRecDepth 4096

def sign (k : Bytes) :=
  let x := (byte k 31).toNat
  let w8 := if x < 128 then x else 2^32-256+x
  decide (w8 / 2^31 % 2 = 1)

def stack (k : Bytes) := k.take 31 ++ [GuardRows.high k]

def word (s : Bytes) (i : Nat) := little ((s.drop i).take 8)

/-- Words 63–72. X8 starts with the two's complement encoding of −20.
ORN complements exactly 64 bits of its second operand. -/
def minus (k : Bytes) :=
  let s := stack k
  let x8 := word s 0 ^^^ (2^64-20)
  let x11 := word s 24 ^^^ (2^63-1)
  let x8 := x8 ||| (word s 8 ^^^ (2^64-1))
  let x9 := x11 ||| (word s 16 ^^^ (2^64-1))
  decide (x8 ||| x9 = 0)

private theorem zeroOr (x y : Nat) : x ||| y = 0 ↔ x = 0 ∧ y = 0 := by
  constructor
  · intro e
    exact ⟨Nat.eq_zero_of_le_zero (Nat.le_trans Nat.left_le_or (Nat.le_of_eq e)),
      Nat.eq_zero_of_le_zero (Nat.le_trans Nat.right_le_or (Nat.le_of_eq e))⟩
  · rintro ⟨rfl,rfl⟩; rfl

private theorem zeroXor (x y : Nat) : x ^^^ y = 0 ↔ x = y := by
  constructor
  · intro e
    have h := congrArg (fun z => z ^^^ y) e
    simpa only [Nat.xor_assoc,Nat.xor_self,Nat.xor_zero,Nat.zero_xor] using h
  · rintro rfl; exact Nat.xor_self _

private theorem chunk (s : Bytes) (i : Nat) (h : i+8 ≤ s.length) :
    word s i < 2^64 ∧ little (s.drop i) = word s i + 2^64*little (s.drop (i+8)) := by
  have len : ((s.drop i).take 8).length = 8 := by simp [List.length_take];omega
  have w := (CompactFields.write_little ((s.drop i).take 8)).2
  have p := little_append ((s.drop i).take 8) ((s.drop i).drop 8)
  rw [List.take_append_drop,len,List.drop_drop] at p
  rw [len] at w
  exact ⟨w,p⟩

private theorem loaded (s : Bytes) (h : s.length = 32) :
    ((word s 0 = 2^64-20 ∧ word s 8 = 2^64-1) ∧
      word s 24 = 2^63-1 ∧ word s 16 = 2^64-1) ↔ little s = prime-1 := by
  obtain ⟨a,e⟩ := chunk s 0 (by omega)
  obtain ⟨b,f⟩ := chunk s 8 (by omega)
  obtain ⟨c,g⟩ := chunk s 16 (by omega)
  obtain ⟨d,i⟩ := chunk s 24 (by omega)
  have nil : s.drop 32 = [] := List.eq_nil_of_length_eq_zero (by simp [h])
  rw [show 24+8 = 32 by rfl,nil] at i
  rw [List.drop_zero] at e
  change little (s.drop 24) = word s 24 + 2^64 * 0 at i
  rw [e,f,g,i]
  unfold prime
  omega

theorem cleared (k : Bytes) (h : k.length = 32) :
    (stack k).length = 32 ∧ little (stack k) = yPart k ∧
    (sign k = false ↔ signBit k = 0) := by
  obtain ⟨hi,drop,eq,len⟩ := SignatureInput.last_byte k 31 h
  have last : byte k 31 = hi := by
    have e := congrArg List.head? drop
    simp only [List.head?_drop,List.head?_cons] at e
    rw [byte,e]; rfl
  have p : little k = little (k.take 31) + 256^31*hi.toNat := by
    have t := little_append (k.take 31) [hi]
    rw [len,← eq] at t
    simpa only [little,Nat.mul_zero,Nat.add_zero] using t
  have b := (CompactFields.write_little (k.take 31)).2
  rw [len] at b
  have hb := hi.toNat_lt
  refine ⟨by simp [stack,h],?_,?_⟩
  · rw [stack,little_append,len,GuardRows.high,last,yPart,p]
    simp only [little,Nat.mul_zero,Nat.add_zero,(SignatureInput.masks hi).1]
    omega
  · rw [sign,last,signBit,p,decide_eq_false_iff_not]
    split <;> omega

theorem minusEq (k : Bytes) (h : k.length = 32) :
    minus k = true ↔ yPart k = prime-1 := by
  obtain ⟨len,e,_⟩ := cleared k h
  simp only [minus,decide_eq_true_eq,zeroOr,zeroXor,loaded _ len,e]


theorem comparisons (k : Bytes) (h : k.length = 32) :
    ((GuardRows.maximum k = true ∧ GuardRows.high k = 127) ↔ prime ≤ yPart k) ∧
    (GuardRows.one k = true ↔ yPart k = 1) := by
  let mid := (k.drop 1).take 30
  have size : mid.length = 30 := by simp [mid,h]
  have eq : k.take 31 = byte k 0 :: mid := by
    cases k with
    | nil => cases h
    | cons _ _ => rfl
  have val : yPart k = (byte k 0).toNat + 256*little mid + 256^31*(GuardRows.high k).toNat := by
    rw [← (cleared k h).2.1,stack,little_append,eq,List.length_cons,size]
    simp only [little,Nat.mul_zero,Nat.add_zero]
  have max : mid.all (· == 255) = true ↔ little mid = 256^30-1 :=
    SignatureInput.all_same mid size 255
  have zero : mid.all (· == 0) = true ↔ little mid = 0 := SignatureInput.all_same mid size 0
  have n := (CompactFields.write_little mid).2
  rw [size] at n
  have lo := (byte k 0).toNat_lt
  have top : (GuardRows.high k).toNat < 128 := by
    rw [GuardRows.high,(SignatureInput.masks _).1]
    exact Nat.mod_lt _ (by decide)
  rw [GuardRows.prefixEq _ h,GuardRows.oneEq _ h,max,zero,val]
  simp only [← UInt8.toNat_inj,show (1:UInt8).toNat = 1 by rfl,
    show (0:UInt8).toNat = 0 by rfl,show (127:UInt8).toNat = 127 by rfl,prime]
  omega

end Fastpq.Security.GuardScalar
