import FastpqKeyText
import FastpqGroupLinear
import FastpqSignatureInput

/-! LDRB with LSL/EXTR decodes four consecutive little-endian words.
X20 receives the sign and X21 records whether Y+19 has its top bit set. -/
namespace Fastpq.Security.KeyInput
open NoritoProof (Bytes)
open DecoderRefinement (little)
open SignatureInput (prime yPart signBit little_append)
open GroupScan (unpack Field)
set_option maxRecDepth 16384
set_option maxHeartbeats 1400000

def lane (i : Nat) :=
  let r := 4+i
  (List.range 8).flatMap fun j =>
    [0x39400020 + (8*i+j)*1024,
     if j = 0 then 0xd3481c00 + r else 0x93c02000 + 65536*r + r]

def code :=
  (List.range 4).flatMap lane ++ [0xa90017e4,0xd37ffcf4,0x9240f8e7,0xa9011fe6,
    0xb1004c9f,0xba1f00bf,0xba1f00df,0xba1f00ff,0x9a9f57f5]

theorem sites : (KeyText.text.drop 19).take 73 = code ∧ code.length = 73 := by decide +kernel

def inject (w : Nat) (b : UInt8) := w/256+256^7*b.toNat
def assemble (bs : Bytes) := bs.foldl inject 0

theorem partialWord (bs : Bytes) (h : bs.length ≤ 8) :
    assemble bs = little bs * 256^(8-bs.length) := by
  rw [← List.reverse_reverse bs] at h ⊢
  generalize bs.reverse = rest at h ⊢
  induction rest with
  | nil => rfl
  | cons b tail ih =>
    rw [List.reverse_cons] at h ⊢
    generalize tail.reverse = bs at ih h ⊢
    simp only [List.length_append,List.length_cons,List.length_nil] at h ⊢
    have width : 8-bs.length = (8-(bs.length+1))+1 := by omega
    have endAt : bs.length+(8-(bs.length+1)) = 7 := by omega
    rw [assemble,List.foldl_append,← assemble,ih (by omega),little_append]
    simp only [List.foldl_cons,List.foldl_nil,little,Nat.mul_zero,Nat.add_zero,inject]
    rw [width,Nat.pow_succ,← Nat.mul_assoc,Nat.mul_div_cancel _ (by decide : 0 < 256),
      Nat.add_mul,Nat.mul_comm (256^bs.length),Nat.mul_assoc,← Nat.pow_add,endAt,Nat.mul_comm b.toNat]

theorem chunk (bs : Bytes) (h : 8 ≤ bs.length) :
    assemble (bs.take 8) < 2^64 ∧
    little bs = assemble (bs.take 8) + 2^64 * little (bs.drop 8) := by
  have len : (bs.take 8).length = 8 := by rw [List.length_take,Nat.min_eq_left h]
  have e := little_append (bs.take 8) (bs.drop 8)
  have b := (CompactFields.write_little (bs.take 8)).2
  rw [List.take_append_drop,len] at e
  rw [len] at b
  rw [partialWord _ (by omega),len,Nat.sub_self,Nat.pow_zero,Nat.mul_one]
  exact ⟨b,e⟩

def words (bs : Bytes) : Field :=
  let a := bs.drop 8
  let b := a.drop 8
  let c := b.drop 8
  ((assemble (bs.take 8),assemble (a.take 8)),(assemble (b.take 8),assemble (c.take 8)))

theorem four (bs : Bytes) (h : bs.length = 32) :
    GroupWords.Fits (words bs) ∧ unpack (words bs) = little bs := by
  obtain ⟨a,x⟩ := chunk bs (by omega)
  obtain ⟨b,y⟩ := chunk (bs.drop 8) (by simp [h])
  obtain ⟨c,z⟩ := chunk ((bs.drop 8).drop 8) (by simp [h])
  obtain ⟨d,w⟩ := chunk (((bs.drop 8).drop 8).drop 8) (by simp [h])
  have nil : ((((bs.drop 8).drop 8).drop 8).drop 8) = [] := by
    apply List.eq_nil_of_length_eq_zero
    simp [h]
  rw [nil,little,Nat.mul_zero,Nat.add_zero] at w
  rw [w] at z
  rw [z] at y
  rw [y] at x
  exact ⟨⟨a,b,c,d⟩,x.symm⟩

def clear (a : Field) : Field := (a.1,a.2.1,a.2.2%2^63)
def bad (a : Field) :=
  decide (2^63 ≤ (GroupLinear.sum a (GroupLinear.low 19)).1.2.2)

def load (key : Bytes) : Nat × Nat × Bool :=
  let a := words key
  let y := clear a
  (unpack y,a.2.2 / 2^63,bad y)

theorem decoded (key : Bytes) (h : key.length = 32) :
    load key = (yPart key, signBit key, decide (prime ≤ yPart key)) ∧ signBit key < 2 := by
  obtain ⟨fit,eq⟩ := four key h
  have cl : GroupWords.Fits (clear (words key)) :=
    ⟨fit.1,fit.2.1,fit.2.2.1,Nat.lt_trans (Nat.mod_lt _ (by decide)) (by decide)⟩
  have e : unpack (clear (words key)) = yPart key ∧
      (words key).2.2 / 2^63 = signBit key ∧ signBit key < 2 := by
    unfold yPart signBit
    rw [← eq]
    unfold GroupWords.Fits at fit
    simp only [clear,unpack]
    omega
  obtain ⟨f,_,a⟩ := GroupLinear.sum_eq _ (GroupLinear.low 19) cl (by unfold GroupWords.Fits GroupLinear.low; decide)
  rw [e.1,show unpack (GroupLinear.low 19) = 19 by rfl] at a
  have bound := Nat.mod_lt (little key) (show 0 < 2^255 by decide)
  change yPart key < 2^255 at bound
  have high : bad (clear (words key)) = decide (prime ≤ yPart key) := by
    unfold bad
    apply decide_eq_decide.mpr
    unfold GroupWords.Fits at f
    unfold unpack at a
    unfold prime
    omega
  refine ⟨?_,e.2.2⟩
  simp only [load,e.1,e.2.1,high]

end Fastpq.Security.KeyInput
