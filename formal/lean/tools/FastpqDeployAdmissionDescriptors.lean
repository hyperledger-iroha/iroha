import FastpqDeployAdmissionDispatch

/-! Project the borrowed-signature caller from its first instruction
through the indirect branch. All descriptor loads and the table dispatch
read the memory left by the six paired stores. -/
namespace Fastpq.Security.DeployAdmission
open WideStack (Stack get)
open GuardSave (CPU Bank set)
open DeployConsumer (Image)
open DeployMach (fileSize)
open DeployFile (instructions)
open DeployStrictExit (selected)
open DecoderRefinement (little)
open ChallengeStack (pair)
set_option maxHeartbeats 1300000
set_option maxRecDepth 30000

/-- The key pointer addresses the tag. The signature pointer already
addresses the first signature byte. Both slice descriptors are 16 bytes. -/
structure Descriptors (a : CPU) (key sig : UInt64) : Prop where
  sigFits : (a.reg 0).toNat+16 ≤ 2^64
  keyFits : (a.reg 1).toNat+16 ≤ 2^64
  sigApart : (a.reg 0).toNat+16 ≤ a.sp-96 ∨ a.sp ≤ (a.reg 0).toNat
  keyApart : (a.reg 1).toNat+16 ≤ a.sp-96 ∨ a.sp ≤ (a.reg 1).toNat
  tagApart : key.toNat < a.sp-96 ∨ a.sp ≤ key.toNat
  sigPtr : little (get a.mem (a.reg 0).toNat 8) = sig.toNat
  sigLen : little (get a.mem ((a.reg 0).toNat+8) 8) = 64
  keyPtr : little (get a.mem (a.reg 1).toNat 8) = key.toNat
  keyLen : little (get a.mem ((a.reg 1).toNat+8) 8) = 33
  tag : a.mem key.toNat = 0

structure Described (s : Nat) (a b : CPU) (key sig : UInt64) : Prop where
  position : b.pc = pc s 155
  stack : b.sp = a.sp-528
  x19 : b.reg 19 = 32
  x20 : b.reg 20 = 64
  x21 : b.reg 21 = 0
  x22 : b.reg 22 = sig
  x23 : b.reg 23 = (key.toNat+1).toUInt64
  x26 : b.reg 26 = (b.sp+123).toUInt64
  x29 : b.reg 29 = (b.sp+512).toUInt64
  x2 : b.reg 2 = a.reg 2
  x3 : b.reg 3 = a.reg 3
  x8 : b.reg 8 = a.reg 8
  outside : ∀ i, i < a.sp-96 ∨ a.sp ≤ i → b.mem i = a.mem i

namespace Descriptor
def opening : List Nat :=
  [0xa9ba6ffc,0xa90167fa,0xa9025ff8,0xa90357f6,0xa9044ff4,0xa9057bfd,0x910143fd,0xd106c3ff]

def loads : List Nat := [
  0xf9400429,0xb4000589,0xf940002a,0x39400155,0xf10032bf,0x54000588,0x9101effa,
  0xa9405016,0xd1000533,0x91000557,0x9007e629,0x91328129,0x9007e621,0x912fe021]

theorem sites : (words.drop 0).take 8 = opening ∧ (words.drop 8).take 14 = loads :=
  ⟨rfl,rfl⟩

def saved (a : CPU) : Stack :=
  let p := a.sp-96
  let m := pair a.mem p (a.reg 28) (a.reg 27)
  let m := pair m (p+16) (a.reg 26) (a.reg 25)
  let m := pair m (p+32) (a.reg 24) (a.reg 23)
  let m := pair m (p+48) (a.reg 22) (a.reg 21)
  let m := pair m (p+64) (a.reg 20) (a.reg 19)
  pair m (p+80) (a.reg 29) (a.reg 30)

theorem outside (a : CPU) (deep : 3104 ≤ a.sp) (i : Nat) (hi : i < a.sp-96 ∨ a.sp ≤ i) :
    saved a i = a.mem i := by
  simp (disch := simp only [CompactFields.width]; omega) only [saved,pair,WideStack.outside]

private theorem safe (a : CPU) (deep : 3104 ≤ a.sp) (x : Nat)
    (sep : x+8 ≤ a.sp-96 ∨ a.sp ≤ x) : get (saved a) x 8 = get a.mem x 8 := by
  apply List.map_congr_left
  intro i hi
  exact outside a deep _ (by have := List.mem_range.mp hi; omega)

/-- Registers projected at the branch. X1 and X9 are the two literal
addresses of the checked load block. X13 is the signed branch offset
recovered modulo 2^64 from the BR target and the ADR anchor. -/
def result (s : Nat) (a : CPU) (m : Stack) (sig size key len tag dest : Nat) : CPU :=
  let p := a.sp-528
  let r := set (set a.reg 29 (a.sp-96+80).toUInt64) 26 (p+123).toUInt64
  let r := set (set r 21 tag.toUInt64) 23 (key+1).toUInt64
  let r := set (set (set r 19 (len-1).toUInt64) 20 size.toUInt64) 22 sig.toUInt64
  let r := set (set r 9 (GuardControl.address s (entry+4*8) loads 10 1).toUInt64)
    1 (GuardControl.address s (entry+4*8) loads 12 1).toUInt64
  let r := set (set r 10 tag.toUInt64) 11 (s+table).toUInt64
  let r := set (set r 12 dest.toUInt64) 13 (dest+2^64-pc s 25).toUInt64
  ⟨p,dest,r,m⟩

def read (s : Nat) (a : CPU) (m : Stack) : Option CPU :=
  let x := (a.reg 0).toNat
  let y := (a.reg 1).toNat
  if y+16 ≤ 2^64 then
    let len := little (get m (y+8) 8)
    if len ≠ 0 then
      let key := little (get m y 8)
      let tag := (m key).toNat
      if tag ≤ 12 ∧ x+16 ≤ 2^64 then
        let sig := little (get m x 8)
        let size := little (get m (x+8) 8)
        (dispatch s m tag).map (result s a m sig size key len tag)
      else none
    else none
  else none
end Descriptor

open Descriptor (opening loads saved)
def describe (s : Nat) (a : CPU) : Option CPU :=
  if 528 ≤ a.sp ∧ a.sp < 2^64 then
    (instructions a.mem s a.pc 8).bind fun init =>
    if init = opening then
      let m := saved a
      (instructions m s (a.pc+32) 14).bind fun ws =>
      if ws = loads then Descriptor.read s a m else none
    else none
  else none

variable {disk : Stack} {a : CPU} {s : Nat} {key sig : UInt64}
private theorem read_ok (img : Image disk (saved a) (a.sp-528-1216) s)
    (ok : check fileSize disk = true) (deep : 3104 ≤ a.sp) (args : Descriptors a key sig) :
    Descriptor.read s a (saved a) =
      some (Descriptor.result s a (saved a) sig.toNat 64 key.toNat 33 0 (pc s 155)) := by
  have ka := args.keyApart
  have sa := args.sigApart
  dsimp only [Descriptor.read]
  rw [selected args.keyFits,Descriptor.safe a deep _ (by omega),args.keyLen,
    selected (by decide),Descriptor.safe a deep _ (by omega),args.keyPtr,
    Descriptor.outside a deep _ args.tagApart,args.tag,
    selected (And.intro (by decide) args.sigFits),Descriptor.safe a deep _ (by omega),args.sigPtr,
    Descriptor.safe a deep _ (by omega),args.sigLen,show (0 : UInt8).toNat = 0 by rfl,
    dispatched img ok]
  rfl

theorem described (img : Image disk a.mem (a.sp-528-1216) s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 0) (deep : 3104 ≤ a.sp) (room : a.sp < 2^64)
    (sep : a.sp ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp-96)
    (args : Descriptors a key sig) :
    ∃ b, describe s a = some b ∧ Described s a b key sig := by
  have next : Image disk (saved a) (a.sp-528-1216) s :=
    ⟨img.accepted,img.layout,img.text.afterReturn fun i lo hi =>
      Descriptor.outside a deep i (by omega)⟩
  refine ⟨Descriptor.result s a (saved a) sig.toNat 64 key.toNat 33 0 (pc s 155),?_,?_⟩
  · dsimp only [describe]
    rw [selected (And.intro (by omega) room),pos,block img ok 0 8 (by decide),
      Option.bind_some,selected Descriptor.sites.1,
      show pc s 0+32 = pc s 8 by rfl,block next ok 8 14 (by decide),Option.bind_some,
      selected Descriptor.sites.2,read_ok next ok deep args]
  · refine ⟨rfl,rfl,rfl,rfl,rfl,?_,rfl,rfl,?_,rfl,rfl,rfl,Descriptor.outside a deep⟩
    · change sig.toNat.toUInt64 = sig
      simp
    · change (a.sp-96+80).toUInt64 = (a.sp-528+512).toUInt64
      exact congrArg Nat.toUInt64 (by omega)

#print axioms Descriptor.sites
#print axioms Descriptor.outside
#print axioms described
end Fastpq.Security.DeployAdmission
