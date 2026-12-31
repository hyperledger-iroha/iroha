import FastpqDeployAdmissionCode

/-! The length branch precedes all signature reads. The valid-length
arm uses the actual addresses in X29, X26 and X22 for the overlapping
stores and the 32-byte comparison. Both refusals reach word 872. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployMach (fileSize)
open DeployFile (instructions)
open DecoderRefinement (writeLE)
open NoritoProof (Bytes)
open DeployStrictExit (selected)
set_option maxRecDepth 24000
set_option maxHeartbeats 175000

namespace Identity
open DeployConsumerIdentity (byte clear)
open DeployStrictCompare (zero conditional)

def lead : List Nat := [0xf101029f,0xaa1b03e8,0x540047a1]
def body : List Nat :=
  [0x52800029,0x381203a9,0xf80a635f,0xf80ae35f,0xf80b635f,0xf81383bf,
   0xa9402ac9,0xa97233ab,0xa9413acd,0xf85303af,
   0xeb0b013f,0xfa4c0140,0xfa4f01a0,0xfa5f01c0,0x540045c0]

theorem sites : (words.drop 297).take 3 = lead ∧ (words.drop 300).take 15 = body :=
  ⟨rfl,rfl⟩

def mark (m : Stack) (fp t : Nat) :=
  let m := byte m (fp-224) 1
  clear (clear (clear (clear m (t+166)) (t+174)) (t+182)) (fp-200)

def registers (r : Bank) (m : Stack) (fp p : Nat) :=
  let r := set (set r 9 (ChallengeStack.word m p)) 10 (ChallengeStack.word m (p+8))
  let r := set (set r 11 (ChallengeStack.word m (fp-224))) 12 (ChallengeStack.word m (fp-224+8))
  let r := set (set r 13 (ChallengeStack.word m (p+16))) 14 (ChallengeStack.word m (p+24))
  set r 15 (ChallengeStack.word m (fp-208))

def equal (m : Stack) (fp p : Nat) :=
  let z := zero (ChallengeStack.word m p) (ChallengeStack.word m (fp-224))
  let z := conditional z (ChallengeStack.word m (p+8)) (ChallengeStack.word m (fp-224+8))
  let z := conditional z (ChallengeStack.word m (p+16)) (ChallengeStack.word m (fp-208))
  conditional z (ChallengeStack.word m (p+24)) 0

/-- The MOV before B.NE saves the result address in X8 on both paths. -/
def save (a : CPU) : CPU := {a with reg := set a.reg 8 (a.reg 27)}

def finish (a : CPU) : CPU :=
  let fp := (a.reg 29).toNat
  let p := (a.reg 22).toNat
  let t := mark a.mem fp (a.reg 26).toNat
  let next := if equal t fp p then a.pc+68+4*558 else a.pc+72
  ⟨a.sp,next,registers (save a).reg t fp p,t⟩

theorem marker (m : Stack) (sp : Nat) :
    mark m (sp+512) (sp+123) = DeployConsumerIdentity.marker m (sp+278) := by
  unfold mark DeployConsumerIdentity.marker
  rw [show sp+512-224 = sp+278+10 by omega,show sp+512-200 = sp+278+34 by omega,
    show sp+123+166 = sp+278+11 by omega,show sp+123+174 = sp+278+19 by omega,
    show sp+123+182 = sp+278+27 by omega]

theorem equal_bytes (m : Stack) (sp p : Nat) (sep : p+32 ≤ sp+288 ∨ sp+320 ≤ p) :
    equal (mark m (sp+512) (sp+123)) (sp+512) p =
      (get m p 32 == writeLE 32 1) := by
  rw [marker]
  rw [← DeployConsumerIdentity.compared m (sp+278) p (by omega)]
  unfold equal DeployConsumerIdentity.flag
  rw [show sp+512-224 = sp+278+10 by omega,
    show sp+512-208 = sp+278+26 by omega,
    show sp+278+10+8 = sp+278+18 by omega]

theorem kept (a : CPU) (i : Nat) (hi : i < 9 ∨ 15 < i) :
    (finish a).reg i = (save a).reg i := by
  simp only [finish,registers,GuardSave.set,↓reduceIte,
    show i ≠ 9 by omega,show i ≠ 10 by omega,show i ≠ 11 by omega,
    show i ≠ 12 by omega,show i ≠ 13 by omega,show i ≠ 14 by omega,show i ≠ 15 by omega]

end Identity

def identity (s : Nat) (a : CPU) : Option CPU :=
  (instructions a.mem s a.pc 3).bind fun lead =>
    if lead = Identity.lead then
      if a.reg 20 = 64 then
        (instructions a.mem s (a.pc+12) 15).bind fun body =>
          if body = Identity.body ∧ (a.reg 22).toNat+32 ≤ 2^64 then some (Identity.finish a) else none
      else some {Identity.save a with pc := a.pc+8+4*573}
    else none

structure Compared (s : Nat) (a b : CPU) (sig : Bytes) : Prop where
  position : b.pc = pc s (if sig.take 32 = writeLE 32 1 then 872 else 315)
  stack : b.sp = a.sp
  x0 : b.reg 0 = a.reg 0
  x8 : b.reg 8 = a.reg 27
  regs : ∀ i, 19 ≤ i → i ≤ 30 → b.reg i = a.reg i
  outside : ∀ i, i < a.sp+288 ∨ a.sp+320 ≤ i → b.mem i = a.mem i

variable {disk : Stack} {a : CPU} {s : Nat} {sig : Bytes}

theorem bad_length (h : Image disk a.mem (a.sp-1216) s)
    (ok : check fileSize disk = true) (pos : a.pc = pc s 297) (len : a.reg 20 ≠ 64) :
    identity s a = some {Identity.save a with pc := pc s 872} := by
  rw [identity,pos,block h ok 297 3 (by decide),Option.bind_some,selected Identity.sites.1,
    DeployPhysical.otherwise len]
  rfl

theorem compared (h : Image disk a.mem (a.sp-1216) s)
    (ok : check fileSize disk = true) (pos : a.pc = pc s 297)
    (len : a.reg 20 = 64) (fp : a.reg 29 = (a.sp+512).toUInt64)
    (x26 : a.reg 26 = (a.sp+123).toUInt64) (fit : a.sp+528 < 2^64)
    (fits : (a.reg 22).toNat+64 ≤ 2^64)
    (sep : (a.reg 22).toNat+64 ≤ a.sp ∨ a.sp+528 ≤ (a.reg 22).toNat)
    (width : sig.length = 64) (read : get a.mem (a.reg 22).toNat 64 = sig) :
    ∃ b, identity s a = some b ∧ Compared s a b sig := by
  have f : (a.reg 29).toNat = a.sp+512 := by rw [fp];exact GuardPowerBytes.repr (by omega)
  have x : (a.reg 26).toNat = a.sp+123 := by rw [x26];exact GuardPowerBytes.repr (by omega)
  have bytes : get a.mem (a.reg 22).toNat 32 = sig.take 32 := by
    rw [← width] at read
    simpa only [Nat.add_zero,List.drop_zero] using DeployFile.slice read 0 32 (by omega)
  refine ⟨Identity.finish a,?_,?_⟩
  · rw [identity,pos,block h ok 297 3 (by decide),Option.bind_some,
      selected Identity.sites.1,selected len,show pc s 297 + 12 = pc s 300 by rfl,
      block h ok 300 15 (by decide),Option.bind_some,selected (And.intro Identity.sites.2 (by omega : (a.reg 22).toNat+32 ≤ 2^64))]
  refine ⟨?_,?_,?_,?_,?_,?_⟩
  · simp only [Identity.finish,f,x]
    rw [Identity.equal_bytes _ _ _ (by omega),bytes,pos]
    simp only [beq_iff_eq]
    split <;> rfl
  · simp only [Identity.finish]
  · exact Identity.kept a 0 (by decide)
  · exact Identity.kept a 8 (by decide)
  · intro i lo _
    rw [Identity.kept a i (by omega)]
    simp only [Identity.save,GuardSave.set,show i ≠ 8 by omega,↓reduceIte]
  · intro i hi
    simp only [Identity.finish,f,x,Identity.marker]
    exact DeployConsumerIdentity.outside _ _ _ hi

#print axioms Identity.sites
#print axioms Identity.marker
#print axioms Identity.equal_bytes
#print axioms Identity.kept
#print axioms bad_length
#print axioms compared
end Fastpq.Security.DeployAdmission
