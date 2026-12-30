import FastpqDeployPhysicalExit

/-! Fetch the two LDP instructions, the release of the 400-byte frame
and RET from the same memory that contains the saved register pairs.
In particular, RET targets the value read from the stack, even when it
differs from the link on entry to the epilogue. -/
namespace Fastpq.Security.DeployPhysicalExit
open DeployFile (Ready fetch)
open DeployWords (validate validateEntry)
open DeployDiagnosticBody (pc)
open GuardSave (CPU Op)
open WideStack (Stack)
set_option maxRecDepth 16000
set_option maxHeartbeats 220000

def restoreStep (slide : Nat) (a : CPU) : Option CPU :=
  ((fetch a.mem slide a.pc).bind GuardSave.decode).map (GuardSave.step a)

def leave (slide : Nat) (a : CPU) : Option CPU :=
  if a.pc = pc slide 64 then
    (((restoreStep slide a).bind (restoreStep slide)).bind (restoreStep slide)).bind
      (restoreStep slide)
  else none

variable {disk : Stack} {a : CPU} {slide : Nat}

theorem restoreWord (h : Ready disk slide a.mem) {i : Nat} (pos : a.pc = pc slide i)
    (hi : i < 68) {op : Op} (dec : GuardSave.decode validate[i]! = some op) :
    restoreStep slide a = some (GuardSave.step a op) := by
  have cap : i < validate.length := hi
  have ins : fetch a.mem slide a.pc = some validate[i]! := by
    rw [pos,getElem!_pos validate i cap]
    exact h.executable validateEntry validate (by decide) i cap
  rw [restoreStep,ins,Option.bind_some,dec,Option.map_some]

theorem leave_eq (h : Ready disk slide a.mem) :
    leave slide a = DeployValidate.leave slide a := by
  by_cases pos : a.pc = pc slide 64
  · let b := GuardSave.step a (.ldp 29 30 384)
    let c := GuardSave.step b (.ldp 20 19 368)
    let d := GuardSave.step c (.addSP 31 400)
    have first : restoreStep slide a = some b :=
      restoreWord h pos (by decide) (op:=.ldp 29 30 384) rfl
    have at65 : b.pc = pc slide 65 := by change a.pc+4 = _; rw [pos]; rfl
    have second : restoreStep slide b = some c :=
      restoreWord (a:=b) h at65 (by decide) (op:=.ldp 20 19 368) rfl
    have at66 : c.pc = pc slide 66 := by change b.pc+4 = _; rw [at65]; rfl
    have release : restoreStep slide c = some d :=
      restoreWord (a:=c) h at66 (by decide) (op:=.addSP 31 400) rfl
    have at67 : d.pc = pc slide 67 := by change c.pc+4 = _; rw [at66]; rfl
    have ret := restoreWord (a:=d) h at67 (by decide) (op:=.ret 30) rfl
    rw [leave,DeployStrictExit.selected pos,first,Option.bind_some,second,Option.bind_some,release,
      Option.bind_some,ret,DeployValidate.leave]
    unfold pc at pos
    rw [DeployStrictExit.selected pos,GuardSave.run,DeployValidate.sites.last]
    rfl
  · simp only [leave,pos,↓reduceIte]
    unfold pc at pos
    simp only [DeployValidate.leave,pos,↓reduceIte]

#print axioms restoreWord
#print axioms leave_eq
end Fastpq.Security.DeployPhysicalExit
