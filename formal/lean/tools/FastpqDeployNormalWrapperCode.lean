import FastpqDeployFlowCaller

/-! The ordinary caller at 0x105bc3eb8 and its 64-byte wrapper.
Check both complete instruction ranges in the same image as the
dispatcher. The word at 0x107d7e564 lies after the error-service BL. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU set Op)
open WideStack (Stack)
open DeployFile (instructions)
open DeployMach (fileSize)
open DeployConsumer (Image)
open DeployVerify (contents readCode)
set_option maxHeartbeats 950000
set_option maxRecDepth 24000

def entry : Nat := 0x105bc3eb8
def wrapper : Nat := 0x107d7e530
def setup : List Nat := [0x910283e8,0x910722a0,0x910143e1,0xd101e3a2,0x52800403,0x9486e999]
def head : List Nat :=
  [0xd10103ff,0xa9024ff4,0xa9037bfd,0x9100c3fd,0xaa0803f3,0x910003e8,0x94020eee]
def test : List Nat := [0xf94003e8,0xb100051f,0x540000a0]
def error : List Nat := [0x910003e0,0xaa1303e8,0x94020ae9]
def write : List Nat := [0x52801fe8,0x39000268]
def exitCode : List Nat := [0xa9437bfd,0xa9424ff4,0x910103ff,0xd65f03c0]

def check (disk : Stack) :=
  DeployAdmission.check fileSize disk && contents disk entry setup && contents disk wrapper head &&
    contents disk 0x107d7e54c test && contents disk 0x107d7e558 error &&
    contents disk 0x107d7e564 [0x14000003] && contents disk 0x107d7e568 write &&
    contents disk 0x107d7e570 exitCode

def openOps : List Op :=
  [.subSP 64,.stp 20 19 32,.stp 29 30 48,.addSP 29 48,.mov 19 8,.addSP 8 0,.call 0x83bb8]
def errorOps : List Op := [.addSP 0 0,.mov 8 19,.call 0x82ba4]
def closeOps : List Op := [.ldp 29 30 48,.ldp 20 19 32,.addSP 31 64,.ret 30]

theorem decoded : head.mapM GuardSave.decode = some openOps ∧
    error.mapM GuardSave.decode = some errorOps ∧
    exitCode.mapM GuardSave.decode = some closeOps := ⟨rfl,rfl,rfl⟩

variable {s h : Nat} {disk m : Stack} {a : CPU}

theorem base (ok : check disk = true) : DeployAdmission.check fileSize disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1.1.1.1.1

theorem fetched (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+entry) 6 = some setup ∧
    instructions m s (s+wrapper) 7 = some head ∧
    instructions m s (s+0x107d7e54c) 3 = some test ∧
    instructions m s (s+0x107d7e558) 3 = some error ∧
    instructions m s (s+0x107d7e568) 2 = some write ∧
    instructions m s (s+0x107d7e570) 4 = some exitCode := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

/-- The setup adds an unshifted, nonwrapping SUB Xd,Xn,#imm to the
ADD, MOVZ and forward BL decoders. -/
def step (a : CPU) (w : Nat) : Option CPU :=
  let n := w/32%32
  let d := w%32
  let k := w/1024%4096
  if w/2^22 = 0xd1000000/2^22 ∧ n < 31 ∧ d < 31 then
    if k ≤ (a.reg n).toNat then
      some {a with pc := a.pc+4,reg := set a.reg d ((a.reg n).toNat-k).toUInt64}
    else none
  else if w/2^25 = 0x94000000/2^25 then
    some (GuardSave.step a (.call (4*(w%2^26))))
  else DeployAdmission.callerStep a w

def enter (s : Nat) (a : CPU) : Option CPU := do
  let words ← instructions a.mem s a.pc 6
  let b ← words.foldlM step a
  let first ← instructions b.mem s b.pc 7
  GuardSave.run b first

def atWrapper (s : Nat) (a : CPU) : CPU :=
  let r := set a.reg 8 (a.sp+160).toUInt64
  let r := set r 0 ((a.reg 21).toNat+456).toUInt64
  let r := set (set r 1 (a.sp+80).toUInt64) 2 (a.sp+360).toUInt64
  ⟨a.sp,s+wrapper,set (set r 3 32) 30 (s+0x105bc3ed0).toUInt64,a.mem⟩

def saved (s : Nat) (a : CPU) : Stack :=
  let m := ReturnSave.store a.mem (a.sp-64+32) (a.reg 20,a.reg 19)
  ReturnSave.store m (a.sp-64+48) (a.reg 29,(s+0x105bc3ed0).toUInt64)

def initial (s : Nat) (a : CPU) : CPU :=
  let r := set (atWrapper s a).reg 29 (a.sp-64+48).toUInt64
  let r := set (set r 19 (a.sp+160).toUInt64) 8 (a.sp-64).toUInt64
  ⟨a.sp-64,DeployAdmission.pc s 0,set r 30 (s+0x107d7e54c).toUInt64,saved s a⟩

private theorem arguments (pos : a.pc = s+entry) (fp : (a.reg 29).toNat = a.sp+480) :
    setup.foldlM step a = some (atWrapper s a) := by
  let r := set (set (set a.reg 8 (a.sp+160).toUInt64)
    0 ((a.reg 21).toNat+456).toUInt64) 1 (a.sp+80).toUInt64
  let b : CPU := ⟨a.sp,a.pc+12,r,a.mem⟩
  let c := {b with pc := b.pc+4,reg := set r 2 (a.sp+360).toUInt64}
  have sub : step b 0xd101e3a2 = some c := by
    change (if 120 ≤ (a.reg 29).toNat then
      some {b with pc := b.pc+4,reg := set r 2 ((a.reg 29).toNat-120).toUInt64}
      else none) = _
    rw [fp,DeployStrictExit.selected (show 120 ≤ a.sp+480 by omega),
      show a.sp+480-120 = a.sp+360 by omega]
  change (step b 0xd101e3a2).bind (fun t =>
    (step t 0x52800403).bind fun y => step y 0x9486e999) = _
  rw [sub,Option.bind_some]
  change some (CPU.mk a.sp (a.pc+20+0x21ba664)
    (set (set c.reg 3 32) 30 (a.pc+24).toUInt64) a.mem) = _
  rw [pos]
  simp only [Nat.add_assoc,Nat.reduceAdd,entry]
  rfl

private theorem front (b : CPU) :
    GuardSave.run b head = some
      ⟨b.sp-64,b.pc+24+0x83bb8,
        set (set (set (set b.reg 29 (b.sp-64+48).toUInt64) 19 (b.reg 8))
          8 (b.sp-64).toUInt64) 30 (b.pc+28).toUInt64,
        ReturnSave.store (ReturnSave.store b.mem (b.sp-64+32) (b.reg 20,b.reg 19))
          (b.sp-64+48) (b.reg 29,b.reg 30)⟩ := by
  rw [GuardSave.run,decoded.1]
  rfl

private theorem applied (a : CPU) (s : Nat) :
    GuardSave.run (atWrapper s a) head = some (initial s a) := by
  have pos : (atWrapper s a).pc = s+wrapper := rfl
  rw [front,pos,show s+wrapper+24+0x83bb8 = DeployAdmission.pc s 0 by
    unfold wrapper DeployAdmission.pc DeployAdmission.entry; omega,
    show s+wrapper+28 = s+0x107d7e54c by unfold wrapper; omega]
  rfl

theorem enter_eq (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+entry) (fp : (a.reg 29).toNat = a.sp+480) :
    enter s a = some (initial s a) := by
  obtain ⟨rd,openCode,_⟩ := fetched ok img
  have got : instructions (atWrapper s a).mem s (atWrapper s a).pc 7 = some head := openCode
  unfold enter
  rw [pos]
  refine DeployWide.bindAt rd ?_
  refine DeployWide.bindAt (arguments pos fp) ?_
  refine DeployWide.bindAt got ?_
  exact applied a s

#print axioms base
#print axioms decoded
#print axioms fetched
#print axioms enter_eq
end Fastpq.Security.DeployFlow.Normal
