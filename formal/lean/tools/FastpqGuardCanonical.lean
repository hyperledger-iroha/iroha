import FastpqGuardScalar
import FastpqStrictSource

/-! Linked arm64 is_canonical_encoding. The projection observes the
32-byte argument, the literal loaded at word 45, and the Boolean result
in W0. Indices below are instruction indices from canonicalEntry. -/
namespace Fastpq.Security.GuardCanonical
open NoritoProof (Bytes)
open GuardText (canonicalEntry oneEntry)
open SignatureInput (canonicalBytes canonical)
set_option maxRecDepth 8192
set_option maxHeartbeats 1000000

private def rn (op d n : Nat) := op+d+n*32
private def reg (op d n m : Nat) := rn op d n + m*65536
private def imm (op d n k : Nat) := rn op d n + k*1024
private def ldrb (d off : Nat) := imm 0x39400000 d 31 off
private def mov (d k : Nat) := rn 0x52800000 d k
private def ccmp (n m cond : Nat) := reg (0x7a400000 + cond*4096) 0 n m
private def ccmn (n k : Nat) := reg 0xba400800 0 n k
private def ccmpZero (n : Nat) := rn 0x7a400800 0 n
private def cmp (n k : Nat) := imm 0x71000000 31 n k
private def andW := reg 0x0a000000
private def orW := reg 0x2a000000
private def orn := reg 0xaa200000
private def csetNE := 0x1a9f07e0
private def bcond (i dst cond : Nat) := 0x54000000 + 32*(dst-i) + cond
private def jump (i dst : Nat) := 0x14000000 + (dst-i)
private def testW8 (i dst : Nat) (nz : Bool) :=
  (if nz then 0x37000000 else 0x36000000) + 2^19*31 + 32*(dst-i) + 8

/-- AND.8B, extract the high D lane, insert it into the masked
vector, then ADDP.2D. Both tests use the same four operations. -/
private def combine (q d out : Nat) := [
  reg 0x0e201c00 d q d,rn 0x5e180400 q q,rn 0x6e180400 d q,rn 0x5ef1b800 out d]

private def page := (canonicalEntry+4*44)/4096
private def pages := oneEntry/4096-page
private def adrp := 0x90000008 + (pages%4)*2^29 + (pages/4)*32
private def literal := imm 0x3dc00000 2 8 (oneEntry%4096/16)

def code : List Nat :=
  [imm 0x39c00000 8 0 31,0xad400800,0xadbf0be0,ldrb 9 31,
   imm 0x12000000 9 9 6,imm 0x39000000 9 31 31,
   rn 0x0e013c00 10 0,ldrb 11 30,cmp 11 255,mov 12 236,ccmp 10 12 0,
   reg 0x4ea01c00 1 2 2,reg 0x6e000800 3 0 2,0x6f07e7e4,reg 0x6e208c00 3 3 4,
   ldrb 10 24,rn 0x4e011c00 2 10,reg 0x2e208c00 2 2 4,
   ldrb 13 25,ldrb 14 26,ldrb 12 27,ldrb 16 28,ldrb 15 29] ++
  combine 3 2 2 ++
  [andW 17 12 14,andW 0 15 16,andW 17 0 17,andW 17 17 13,mov 0 255,
   ccmp 17 0 8,rn 0x9e660000 17 2,ccmn 17 2,bcond 35 41 1,
   cmp 9 127,csetNE,testW8 38 75 false,bcond 39 63 1,jump 40 75,
   testW8 41 44 true,mov 0 1,jump 43 75,
   adrp,literal,reg 0x6e208c00 0 0 2,rn 0x0e209800 1 1,orW 8 11 9] ++
  combine 0 1 0 ++
  [orW 9 13 14,orW 10 16 10,orW 9 10 9,orW 10 12 15,orW 9 9 10,
   rn 0x9e660000 10 0,imm 0xb1000000 31 10 2,ccmpZero 9,ccmpZero 8,bcond 62 74 0,
   rn 0x92800000 8 19,imm 0xa9400000 9 31 10,reg 0xca000000 8 9 8,
   imm 0xa9410000 9 31 11,imm 0xd2400000 11 11 62,
   orn 8 8 10,orn 9 11 9,reg 0xaa000000 8 8 9,rn 0xf1000000 31 8,csetNE,
   jump 73 75,mov 0 0,imm 0x91000000 31 31 32,0xd65f03c0]

def Linked : Prop :=
  GuardText.canonical = code ∧ code.length = 77 ∧
  GuardText.one = 1 :: List.replicate 15 0 ∧ pages < 2^20 ∧
  (page + (adrp/32%2^19)*4 + (adrp/2^29)%4)*4096 + (literal/1024%4096)*16 = oneEntry

theorem sites : Linked := by unfold Linked; decide +kernel

/-- Word 35 selects either 36 or 41. At 38 a clear sign returns
the result of CSET. At 39 a set sign and a nonmaximal high byte
jump directly to 63, since the nonzero middle bytes rule out one. -/
def branch (matched signed top one minus : Bool) :=
  if !matched then
    if signed then
      if one then false else !minus
    else true
  else
    let w0 := !top
    if !signed then w0 else if !top then !minus else w0

def run (key : Bytes) : Bool :=
  branch (GuardRows.maximum key) (GuardScalar.sign key)
    (GuardRows.high key == 127) (GuardRows.one key) (GuardScalar.minus key)

private theorem result (a b c d e : Bool) (exclusive : a = true → d = false) :
    branch a b c d e = true ↔
      ¬ (a = true ∧ c = true) ∧ (b = false ∨ (d ≠ true ∧ e ≠ true)) := by
  revert a b c d e
  decide +kernel

private theorem exclusive (key : Bytes) (h : key.length = 32) :
    GuardRows.maximum key = true → GuardRows.one key = false := by
  intro yes
  have low := (GuardRows.prefixEq _ h).mp yes
  apply Bool.eq_false_iff.mpr
  intro one
  have first := ((GuardRows.oneEq _ h).mp one).1
  rw [first] at low
  exact (by decide : ¬ 237 ≤ (1:UInt8).toNat) low.1

theorem correct (key : Bytes) (h : key.length = 32) : run key = canonicalBytes key := by
  obtain ⟨ge,one⟩ := GuardScalar.comparisons key h
  apply Bool.eq_iff_iff.mpr
  rw [run,result _ _ _ _ _ (exclusive key h),SignatureInput.canonicalBytes_eq,canonical]
  simp only [beq_iff_eq,ge,one,(GuardScalar.cleared key h).2.2,GuardScalar.minusEq key h,
    Nat.not_le,decide_eq_true_eq,h,true_and,ne_eq]

theorem source (key : Bytes) (h : key.length = 32) :
    run key = StrictSource.is_canonical_encoding (StrictSource.parts key h) := by
  rw [StrictSource.canonical_eq,StrictSource.join_parts,correct _ h]

def Checked : Prop :=
  Linked ∧ (∀ key, key.length = 32 → run key = canonicalBytes key) ∧
  ∀ key h, run key = StrictSource.is_canonical_encoding (StrictSource.parts key h)

theorem checked : Checked := ⟨sites,correct,source⟩

end Fastpq.Security.GuardCanonical
