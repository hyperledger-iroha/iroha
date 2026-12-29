import FastpqGuardMask
import FastpqGuardText

/-! The two comparison blocks of is_canonical_encoding. The v1 copy
preserves the original second half for the second block. LDRB sees
the cleared sign byte at offset 31 on the stack. -/
namespace Fastpq.Security.GuardRows
open NoritoProof (Bytes)
set_option maxRecDepth 8192
set_option maxHeartbeats 2400000

def byte (k : Bytes) (i : Nat) := k[i]?.getD 0
def high (k : Bytes) := byte k 31 &&& 127

def addMasks (q d : List Bool) := GuardMask.reduce (q.take 8) (q.drop 8) d

/-- Words 6–34. EXT selects bytes 1…16. INS replaces byte 16
in the low eight bytes of v2 with byte 24. HI is the unsigned
comparison after CCMP. A failed condition writes NZCV = 0. -/
def maximum (k : Bytes) :=
  let v0 := k.take 16
  let v2 := (k.drop 16).take 16
  let w11 := byte k 30
  let hi := if w11 = 255 then 236 < (byte v0 0).toNat else False
  let v3 := ((v0 ++ v2).drop 1).take 16
  let q := v3.map (· == 255)
  let w10 := byte k 24
  let d := (w10 :: (v2.drop 1).take 7).map (· == 255)
  let x17 := addMasks q d
  let w17 := byte k 27 &&& byte k 26
  let w0 := byte k 29 &&& byte k 28
  let w17 := (w0 &&& w17) &&& byte k 25
  let eq := if hi then w17 = 255 else False
  if eq then decide ((x17+2)%2^64 = 0) else false

/-- Words 44–61. The first vector is compared with the loaded
literal and the low half of v1 with zero. The scalar ORs cover
bytes 24…30 and the masked final byte. -/
def one (k : Bytes) :=
  let v0 := k.take 16
  let v1 := (k.drop 16).take 16
  let q := List.zipWith (· == ·) v0 GuardText.one
  let d := (v1.take 8).map (· == 0)
  let w8 := byte k 30 ||| high k
  let x10 := addMasks q d
  let w9 := byte k 25 ||| byte k 26
  let w10 := byte k 28 ||| byte k 24
  let w9 := w10 ||| w9
  let w10 := byte k 27 ||| byte k 29
  let w9 := w9 ||| w10
  let eq := if (x10+2)%2^64 = 0 then w9 = 0 else False
  if eq then decide (w8 = 0) else false

private theorem masked (q d : List Bool) (hq : q.length = 16) (hd : d.length = 8) :
    (addMasks q d+2)%2^64 = 0 ↔ q.all id = true ∧ d.all id = true := by
  have low : (q.take 8).length = 8 := by simp [hq]
  have upper : (q.drop 8).length = 8 := by simp [hq]
  rw [addMasks,GuardMask.correct _ _ _ low upper hd,← and_assoc,
    ← Bool.and_eq_true,← List.all_append,List.take_append_drop]

private theorem full (x y : UInt8) : x &&& y = 255 ↔ x = 255 ∧ y = 255 := by
  constructor
  · intro h
    have e := congrArg UInt8.toNat h
    rw [UInt8.toNat_and,show (255:UInt8).toNat = 255 by rfl] at e
    have a : x.toNat &&& y.toNat ≤ x.toNat := Nat.and_le_left
    have b : x.toNat &&& y.toNat ≤ y.toNat := Nat.and_le_right
    have c := x.toNat_lt
    have d := y.toNat_lt
    exact ⟨UInt8.toNat_inj.mp (show x.toNat = 255 by omega),
      UInt8.toNat_inj.mp (show y.toNat = 255 by omega)⟩
  · rintro ⟨rfl,rfl⟩; rfl

private theorem empty (x y : UInt8) : x ||| y = 0 ↔ x = 0 ∧ y = 0 := by
  constructor
  · intro h
    have e := congrArg UInt8.toNat h
    rw [UInt8.toNat_or,show (0:UInt8).toNat = 0 by rfl] at e
    exact ⟨UInt8.toNat_inj.mp (Nat.eq_zero_of_le_zero (Nat.le_trans Nat.left_le_or (Nat.le_of_eq e))),
      UInt8.toNat_inj.mp (Nat.eq_zero_of_le_zero (Nat.le_trans Nat.right_le_or (Nat.le_of_eq e)))⟩
  · rintro ⟨rfl,rfl⟩; rfl

private theorem flag (p q : Prop) [Decidable p] : (if p then q else False) ↔ p ∧ q := by
  by_cases e : p <;> simp [e]

private theorem test (p q : Prop) [Decidable p] [Decidable q] :
    (if p then decide q else false) = true ↔ p ∧ q := by
  by_cases e : p <;> simp [e]

private theorem next {k : Bytes} {n : Nat} (h : k.length = n+1) :
    ∃ a r, k = a::r ∧ r.length = n := by
  cases k with
  | nil => cases h
  | cons a r => exact ⟨a,r,rfl,Nat.succ.inj h⟩

theorem prefixEq (k : Bytes) (h : k.length = 32) :
    maximum k = true ↔
      237 ≤ (byte k 0).toNat ∧ ((k.drop 1).take 30).all (· == 255) = true := by
  unfold maximum
  dsimp only
  simp (disch := simp [h]) only [test,flag,full,masked]
  iterate 32 (have t := next h; clear h; obtain ⟨_,_,rfl,h⟩ := t)
  obtain rfl := List.eq_nil_of_length_eq_zero h
  simp only [byte,List.take_succ_cons,List.take_zero,List.drop_succ_cons,List.drop_zero,
    List.cons_append,List.nil_append,List.map_cons,List.map_nil,List.all_cons,List.all_nil,
    List.getElem?_cons_zero,List.getElem?_cons_succ,Option.getD_some,id_eq,
    Bool.and_eq_true,beq_iff_eq,true_and,and_assoc,and_comm]

  rfl

theorem oneEq (k : Bytes) (h : k.length = 32) :
    one k = true ↔ byte k 0 = 1 ∧ ((k.drop 1).take 30).all (· == 0) = true ∧ high k = 0 := by
  unfold one
  dsimp only
  simp (disch := simp [h,GuardText.one]) only [test,flag,empty,masked]
  generalize high k = z
  iterate 32 (have t := next h; clear h; obtain ⟨_,_,rfl,h⟩ := t)
  obtain rfl := List.eq_nil_of_length_eq_zero h
  simp only [GuardText.one,List.zipWith_cons_cons,List.zipWith_nil_left,
    byte,List.take_succ_cons,List.take_zero,List.drop_succ_cons,List.drop_zero,
    List.map_cons,List.map_nil,List.all_cons,List.all_nil,
    List.getElem?_cons_zero,List.getElem?_cons_succ,Option.getD_some,id_eq,
    Bool.and_eq_true,beq_iff_eq,and_true,and_assoc]
  simp only [and_left_comm]

end Fastpq.Security.GuardRows
