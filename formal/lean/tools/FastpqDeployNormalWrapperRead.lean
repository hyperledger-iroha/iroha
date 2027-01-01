import FastpqDeployNormalWrapperInvoke

/-! Read the low tag from SP. A failed check reaches the error-service
entry with the stack record and output pointer. The successful branch
writes one byte and fetches the epilogue from that changed memory. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU set)
open WideStack (Stack get put)
open DeployConsumer (Image)
open DeployFile (instructions)
open DecoderRefinement (little writeLE)
set_option maxHeartbeats 1000000
set_option maxRecDepth 23000

def choose (s : Nat) (a : CPU) : Option CPU := do
  let [ldr,cmn,beq] ← instructions a.mem s a.pc 3 | none
  Inspect.branch a ldr cmn beq

def selected (s code : Nat) (a : CPU) : CPU :=
  {a with pc := if code = 0xffffffffffffffff then s+0x107d7e568 else s+0x107d7e558, reg := set a.reg 8 code.toUInt64}

def stamp (s : Nat) (a : CPU) : Option CPU := do
  let [mov,str] ← instructions a.mem s a.pc 2 | none
  let (d,v) ← DeployStrictExit.movz mov
  let r := set a.reg d v.toUInt64
  let n := str/32%32
  let p := (r n).toNat+str/1024%4096
  if str/2^22 = 0x39000000/2^22 ∧ str%32 = d ∧ d < 31 ∧ n < 31 ∧ p < 2^64 then
    some ⟨a.sp,a.pc+8,r,put a.mem p [(r d).toUInt8]⟩
  else none

def finish (s : Nat) (a : CPU) : Option CPU := do
  if a.pc = s+0x107d7e568 then
    let b ← stamp s a
    let ws ← instructions b.mem s b.pc 4
    GuardSave.run b ws
  else if a.pc = s+0x107d7e558 then
    let ws ← instructions a.mem s a.pc 3
    GuardSave.run a ws
  else none

def stamped (s : Nat) (a : CPU) : CPU :=
  ⟨a.sp,s+0x107d7e570,set a.reg 8 255,put a.mem (a.reg 19).toNat [255]⟩

def failure (s : Nat) (a : CPU) : CPU :=
  ⟨a.sp,s+0x107e01104,set (set (set a.reg 0 a.sp.toUInt64) 8 (a.reg 19)) 30
    (s+0x107d7e564).toUInt64,a.mem⟩

def pop (a : CPU) : CPU :=
  let top := ReturnSave.load a.mem (a.sp+48)
  let low := ReturnSave.load a.mem (a.sp+32)
  let r := DeployConsumerFrame.pair a.reg 29 30 top
  ⟨a.sp+64,top.2.toNat,DeployConsumerFrame.pair r 20 19 low,a.mem⟩

variable {s h code : Nat} {disk : Stack} {a : CPU}

theorem chosen (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+0x107d7e54c) (room : a.sp+8 ≤ 2^64)
    (fit : code < 2^64) (tag : get a.mem a.sp 8 = writeLE 8 code) :
    choose s a = some (selected s code a) := by
  unfold choose
  rw [pos,(fetched ok img).2.2.1]
  change Inspect.branch a 0xf94003e8 0xb100051f 0x540000a0 = _
  have val : little (get a.mem a.sp 8) = code := by
    rw [tag,DeployDalekMemory.littleWord,Nat.mod_eq_of_lt fit]
  have yes : (code+1)%2^64 = 0 ↔ code = 0xffffffffffffffff := by omega
  unfold Inspect.branch
  dsimp only
  split
  · change some {a with reg := set a.reg 8 (little (get a.mem a.sp 8)).toUInt64, pc := if (little (get a.mem a.sp 8)+1)%2^64 = 0 then a.pc+8+20 else a.pc+12} = _
    rw [val,pos]
    simp only [yes,selected,Nat.add_assoc,Nat.reduceAdd]
  · rename_i no
    exact (no ⟨rfl,rfl,by decide,rfl,rfl,rfl,rfl,rfl,by decide,room⟩).elim

theorem fail_eq (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+0x107d7e558) : finish s a = some (failure s a) := by
  have ne : a.pc ≠ s+0x107d7e568 := by omega
  rw [finish,DeployPhysical.otherwise ne,DeployStrictExit.selected pos]
  rw [pos,(fetched ok img).2.2.2.1,Option.bind_eq_bind,Option.bind_some,GuardSave.run,decoded.2.1,Option.map_some]
  change some (CPU.mk a.sp (a.pc+8+0x82ba4)
    (set (set (set a.reg 0 a.sp.toUInt64) 8 (a.reg 19)) 30 (a.pc+12).toUInt64) a.mem) = _
  rw [pos]
  simp only [Nat.add_assoc,Nat.reduceAdd,failure]

theorem stamp_eq (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+0x107d7e568) : stamp s a = some (stamped s a) := by
  unfold stamp
  rw [pos,(fetched ok img).2.2.2.2.1]
  change (if (0x39000268:Nat)/2^22 = 0x39000000/2^22 ∧
      0x39000268%32 = 8 ∧ (8:Nat) < 31 ∧ (19:Nat) < 31 ∧ (a.reg 19).toNat < 2^64 then
    some (CPU.mk a.sp (s+0x107d7e568+8) (set a.reg 8 255) (put a.mem (a.reg 19).toNat [255])) else none) = _
  rw [DeployStrictExit.selected ⟨rfl,rfl,by decide,by decide,(a.reg 19).toNat_lt⟩]
  rfl

theorem exit_eq (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+0x107d7e568) (im : Image disk (stamped s a).mem h s) :
    finish s a = some (pop (stamped s a)) := by
  have rd : instructions (stamped s a).mem s (stamped s a).pc 4 = some exitCode :=
    (fetched ok im).2.2.2.2.2
  unfold finish
  rw [DeployStrictExit.selected pos]
  refine DeployWide.bindAt (stamp_eq ok img pos) ?_
  refine DeployWide.bindAt rd ?_
  rw [GuardSave.run,decoded.2.2]
  rfl

#print axioms chosen
#print axioms fail_eq
#print axioms stamp_eq
#print axioms exit_eq
end Fastpq.Security.DeployFlow.Normal
