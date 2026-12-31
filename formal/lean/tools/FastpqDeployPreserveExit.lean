import FastpqDeployAdmissionSigned

/-! The 528-byte dispatcher frame ends in six saved register pairs.
The epilogue releases 432 bytes before reloading them. Its last
post-indexed load releases the remaining 96 bytes. -/
namespace Fastpq.Security.DeployPreserve
open GuardSave (CPU)
open WideStack (Stack)
open DeployAdmission (pc words block check)
open DeployConsumer (Image)
open DeployConsumerFrame (Intact reload restored)
open DeployMach (fileSize)
open DeployFile (instructions)
open DeployConsumerPop (Op)
set_option maxRecDepth 27000
set_option maxHeartbeats 950000

def initial : List GuardSave.Op :=
  [.addSP 31 432,.ldp 29 30 80,.ldp 20 19 64,.ldp 22 21 48,.ldp 24 23 32,.ldp 26 25 16]

def finishStep (t : CPU) (w : Nat) : Option CPU :=
  (DeployConsumerPop.decode w).map (DeployConsumerPop.step t)

def release (s : Nat) (a : CPU) : Option CPU := do
  let b ← (instructions a.mem s a.pc 6).bind (GuardSave.run a)
  let w ← DeployFile.fetch b.mem s b.pc
  let c ← finishStep b w
  (instructions c.mem s c.pc 1).bind (GuardSave.run c)

theorem sites :
    ((words.drop 67).take 6).mapM GuardSave.decode = some initial ∧
    DeployConsumerPop.decode words[73]! = some (.pair 28 27 96) ∧
    ((words.drop 74).take 1).mapM GuardSave.decode = some [.ret 30] := ⟨rfl,rfl,rfl⟩

variable {disk : Stack} {a b : CPU} {s height : Nat}

structure Restored (a b out : CPU) : Prop where
  position : out.pc = (a.reg 30).toNat
  stack : out.sp = a.sp
  memory : out.mem = b.mem
  result : out.reg 0 = b.reg 0
  registers : ∀ i, 19 ≤ i → i ≤ 30 → out.reg i = a.reg i

theorem released (img : Image disk b.mem height s) (ok : check fileSize disk = true)
    (pos : b.pc = pc s 67) (base : b.sp+528 = a.sp)
    (saved : Intact a.mem (a.sp-480) a.reg b.mem) :
    ∃ out, release s b = some out ∧ Restored a b out := by
  let r := reload b.mem (b.sp+48) b.reg
  let t : CPU := ⟨b.sp+528,(r 30).toNat,r,b.mem⟩
  rw [show a.sp-480 = b.sp+48 by omega] at saved
  have back := restored saved b.reg
  refine ⟨t,?_,congrArg UInt64.toNat (back.2 30 (by decide) (by decide)),base,rfl,back.1,back.2⟩
  have rd := DeployAdmission.word img ok 73 (by decide)
  have pos1 : b.pc+24 = pc s 73 := by rw [pos]; rfl
  have pos2 : b.pc+28 = pc s 74 := by rw [pos]; rfl
  rw [release]
  have first : (instructions b.mem s b.pc 6).bind (GuardSave.run b) =
      some (initial.foldl GuardSave.step b) := by
    rw [pos,block img ok 67 6 (by decide),Option.bind_some,GuardSave.run,sites.1]
    rfl
  simp only [first,Option.bind_eq_bind,Option.bind_some]
  let c := initial.foldl GuardSave.step b
  have next : DeployFile.fetch c.mem s c.pc = some words[73]! := by
    change DeployFile.fetch b.mem s (b.pc+24) = _
    rw [pos1,rd]
  rw [next,Option.bind_some,finishStep,sites.2.1,Option.map_some,Option.bind_some]
  change (instructions b.mem s (b.pc+28) 1).bind _ = _
  rw [pos2,block img ok 74 1 (by decide),Option.bind_some,GuardSave.run,sites.2.2]
  rfl

#print axioms sites
#print axioms released
end Fastpq.Security.DeployPreserve
