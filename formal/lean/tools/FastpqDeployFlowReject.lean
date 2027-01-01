import FastpqDeployFlowScreen

/-! The failed key check jumps over the MOV X0,#-1 and MOV W9,#10
of the identity rejection. Execute its tag-5 setup and the shared
packing and stores, fetching the second STP in the updated memory. -/
namespace Fastpq.Security.DeployFlow.ReturnPath.Early
open DeployAdmission
open DeployConsumer (Image)
open DeployFile (instructions fetch)
open DeployMach (fileSize)
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1200000
set_option maxRecDepth 27000

private def packed (r : Bank) : Bank :=
  let r := set (set r 9 5) 8 (r 27)
  let r := set (set r 11 (r 0 >>> 8)) 10 (r 0 &&& 0xffffffffffff0000)
  let r := set r 11 ((r 11 &&& 255) <<< 8)
  let r := set r 10 (r 11 ||| r 10)
  let r := set r 11 (r 0 &&& 255)
  set r 10 (r 10 ||| r 11)

def key (s : Nat) (a : CPU) : Option CPU :=
  let p := GuardControl.target (a.pc+8) 0x140002c4
  let q := GuardControl.target (p+8) 0x17fffcd1
  let r := packed a.reg
  let dst := (r 8).toNat
  if instructions a.mem s a.pc 3 = some [0x528000a9,0xaa1b03e8,0x140002c4] ∧
      instructions a.mem s p 3 = some [0xd348fc0b,0x9270bc0a,0x17fffcd1] ∧
      instructions a.mem s q 5 = some [0xd3781d6b,0xaa0a016a,0x92401c0b,0xaa0b014a,0xa9002909] ∧
      dst+32 ≤ 2^64 then
    let m := ReturnSave.store a.mem dst (r 9,r 10)
    if fetch m s (q+20) = some 0xa9015513 then
      some ⟨a.sp,q+24,r,ReturnSave.store m (dst+16) (r 19,r 21)⟩
    else none
  else none

def reject (s : Nat) (a : CPU) : Option CPU :=
  if a.pc = pc s 164 then key s a else
  if a.pc = pc s 872 then result s false a else none

structure Stored (s : Nat) (a b : CPU) (tag : Nat) : Prop where
  next : b.pc = pc s 67
  stack : b.sp = a.sp
  bytes : get b.mem (a.reg 27).toNat 8 = writeLE 8 tag
  outside : ∀ i, i < (a.reg 27).toNat ∨ (a.reg 27).toNat+32 ≤ i → b.mem i = a.mem i

variable {disk : Stack} {h s : Nat} {a : CPU}

private theorem back (s : Nat) :
    GuardControl.target (pc s 164+8) 0x140002c4 = pc s 874 ∧
    GuardControl.target (pc s 874+8) 0x17fffcd1 = pc s 61 := by
  simp only [GuardControl.target,pc,↓reduceIte,Nat.reducePow,Nat.reduceMod,
    Nat.reduceLT,Nat.reduceMul,true_and]
  omega

theorem key_eq (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 164) (room : Output s (a.reg 27)) :
    ∃ b, key s a = some b ∧ Stored s a b 5 := by
  let p := (a.reg 27).toNat
  let r := packed a.reg
  let m := ReturnSave.store a.mem p (5,r 10)
  let n := ReturnSave.store m (p+16) (r 19,r 21)
  have keep (i : Nat) (hi : i < p ∨ p+32 ≤ i) : m i = a.mem i := by
    simp (disch := simp only [CompactFields.width]; omega) only
      [m,ReturnSave.store,ChallengeStack.pair,WideStack.outside]
  have im : Image disk m h s := by
    have away := room.2
    exact ⟨img.accepted,img.layout,img.text.afterReturn (fun i lo hi =>
      keep i (by unfold p; omega))⟩
  have rd : instructions a.mem s (pc s 164) 3 =
      some [0x528000a9,0xaa1b03e8,0x140002c4] := DeployAdmission.block img ok 164 3 (by decide)
  have mid : instructions a.mem s (pc s 874) 3 =
      some [0xd348fc0b,0x9270bc0a,0x17fffcd1] := DeployAdmission.block img ok 874 3 (by decide)
  have tail : instructions a.mem s (pc s 61) 5 =
      some [0xd3781d6b,0xaa0a016a,0x92401c0b,0xaa0b014a,0xa9002909] :=
    DeployAdmission.block img ok 61 5 (by decide)
  have stp : fetch m s (pc s 61+20) = some 0xa9015513 := DeployAdmission.word im ok 66 (by decide)
  have fit : (packed a.reg 8).toNat+32 ≤ 2^64 := room.1
  refine ⟨⟨a.sp,pc s 67,r,n⟩,?_,rfl,rfl,?_,?_⟩
  · simp only [key,pos,(back s).1,(back s).2]
    rw [DeployStrictExit.selected (And.intro rd ⟨mid,tail,fit⟩)]
    exact DeployStrictExit.selected stp
  · have first : get (put a.mem p (writeLE 8 (5:UInt64).toNat)) p 8 =
        writeLE 8 (5:UInt64).toNat := AffineFrame.read _ _ _ _ (CompactFields.width ..)
    change get n p 8 = writeLE 8 (5:UInt64).toNat
    simp (disch := simp only [CompactFields.width]; omega) only
      [n,m,ReturnSave.store,ChallengeStack.pair,AffineFrame.apart,first]
  · intro i hi
    change i < p ∨ p+32 ≤ i at hi
    change n i = _
    simp (disch := simp only [CompactFields.width]; omega) only
      [n,m,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem rejected (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (path : a.pc = pc s 164 ∨ a.pc = pc s 872)
    (ptr : a.pc = pc s 872 → a.reg 8 = a.reg 27) (room : Output s (a.reg 27)) :
    ∃ b, reject s a = some b ∧ Stored s a b (if a.pc = pc s 164 then 5 else 10) := by
  rcases path with pos | pos
  · simp only [reject,pos,↓reduceIte]
    exact key_eq img ok pos room
  · have n : a.pc ≠ pc s 164 := by unfold pc at *; omega
    rw [reject,DeployPhysical.otherwise n,DeployStrictExit.selected pos,DeployPhysical.otherwise n]
    rw [← ptr pos] at room
    obtain ⟨b,go,r⟩ := result_eq img ok false pos room.1 room.2
    refine ⟨b,go,r.next,r.stack,?_,?_⟩
    · rw [← ptr pos]; exact r.tag
    · rw [← ptr pos]; exact r.outside

#print axioms key_eq
#print axioms rejected
end Fastpq.Security.DeployFlow.ReturnPath.Early
