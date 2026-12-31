import FastpqDeployPhysicalSession

/-! Validator words 6–8. The low bit of W0 decides whether the
validator enters the diagnostics at word 9 or returns the all-ones
status. None of these instructions writes memory, so the image
obtained from the end of the strict execution suffices for each fetch. -/
namespace Fastpq.Security.DeployPhysical
open WideStack (Stack get put)
open GuardSave (Bank CPU set)
open GuardBuffer (Keeps)
open NoritoProof (Bytes)
open DeployMapped (Placement Argument)
open DeployFile (Ready fetch)
open DeployDalekMachine (State)
open DeployDalekCaller (Volatile overlay)
open DeployDalekCalls (top tag payload)
open DeployDiagnosticBody (pc Exit imm done)
open DeployWords (validate validateEntry)
set_option maxRecDepth 18000
set_option maxHeartbeats 250000

variable {disk m : Stack} {sp slide : Nat} {a b c : CPU} {s : State} {k : Bytes}

open DeployStrictExit (decode holds)
open DeployValidate (movn)

def jump (slide : Nat) (a : CPU) :=
  ((fetch a.mem slide a.pc).bind decode).map fun arg =>
    {a with pc := a.pc+4*(if holds false a.reg arg.1 then arg.2 else 1)}

def write (slide : Nat) (a : CPU) :=
  ((fetch a.mem slide a.pc).bind movn).map fun arg =>
    {a with pc := a.pc+4, reg := set a.reg arg.1 arg.2}

def suffix (slide : Nat) (b : CPU) :=
  if b.pc = pc slide 9 then some b
  else ((write slide b).bind (jump slide)).bind (DeployPhysicalExit.leave slide)

def close (slide : Nat) (a : CPU) := (jump slide a).bind (suffix slide)

def tail (slide : Nat) (a : CPU) :=
  (DeployOpeningReject.dispatch slide a).bind (DeployLiftDecision.leave slide)

theorem jump_eq (h : Image disk sp slide a.mem) {i : Nat} (pos : a.pc = pc slide i)
    (hi : i < 68) : jump slide a = DeployValidate.jump i a := by
  have cap : i < validate.length := hi
  rw [jump,show fetch a.mem slide a.pc = some validate[i]! by rw [pos,h.word i hi],getElem!_pos validate i cap,DeployValidate.jump,
    List.getElem?_eq_getElem cap]

theorem suffix_eq (h : Image disk sp slide a.mem) (pos : a.pc = pc slide 7) :
    suffix slide a = DeployLiftDecision.leave slide a := by
  let t : CPU := {a with pc := a.pc+4,reg := set a.reg 0 0xffffffffffffffff}
  let u : CPU := {t with pc := t.pc+4*56}
  have val : write slide a = some t := by
    rw [write,show fetch a.mem slide a.pc = some validate[7]! by rw [pos,h.word 7 (by decide)]]
    have code : (some validate[7]!).bind movn = some (0,0xffffffffffffffff) :=
      DeployValidate.sites.value
    rw [code,Option.map_some]
  have at8 : t.pc = pc slide 8 := by change a.pc+4 = _;rw [pos];rfl
  have j : jump slide t = some u :=
    (jump_eq (a:=t) h at8 (by decide)).trans (DeployValidate.jumped t)
  have ne : a.pc ≠ pc slide 9 := by rw [pos];unfold pc;omega
  have skip : a.pc ≠ slide+validateEntry+4*9 := ne
  have past : a.pc = slide+validateEntry+4*7 := pos
  have next : DeployValidate.suffix slide a = some u := by
    rw [DeployValidate.suffix,DeployStrictExit.selected past,DeployValidate.written,
      Option.bind_some,DeployValidate.jumped]
  rw [suffix,otherwise ne,val,Option.bind_some,j,Option.bind_some,
    DeployLiftDecision.leave,otherwise skip,next,Option.bind_some]
  exact DeployPhysicalExit.leave_eq (a:=u) h.loaded

theorem fromSix (h : Image disk sp slide a.mem) (pos : a.pc = pc slide 6) :
    close slide a = tail slide a := by
  have at6 : a.pc = DeployValidate.resume slide := pos
  rw [close,jump_eq h pos (by decide),tail,DeployOpeningReject.dispatch,DeployStrictExit.selected at6]
  by_cases bit : (a.reg 0).toNat%2 = 0
  · rw [DeployValidate.diagnostic slide a at6 bit,Option.bind_some,Option.bind_some]
    rw [suffix,DeployStrictExit.selected (by rfl),DeployLiftDecision.leave,
      DeployStrictExit.selected (by rfl)]
  · rw [DeployValidate.accepted a (by omega),Option.bind_some,Option.bind_some]
    exact suffix_eq h (by change a.pc+4 = _;rw [pos];rfl)

theorem leaveKeeps (e : DeployValidate.leave slide a = some b) : b.mem = a.mem := by
  unfold DeployValidate.leave at e
  split at e
  · rw [GuardSave.run,DeployValidate.sites.last,Option.map_some] at e
    rw [← Option.some.inj e]
    rfl
  · cases e

theorem tailKeeps (e : tail slide a = some b) :
    a.pc = pc slide 6 ∧ b.mem = a.mem := by
  rw [tail,DeployOpeningReject.dispatch] at e
  by_cases at6 : a.pc = DeployValidate.resume slide
  · refine ⟨at6,?_⟩
    rw [DeployStrictExit.selected at6] at e
    by_cases bit : (a.reg 0).toNat%2 = 0
    · rw [DeployValidate.diagnostic slide a at6 bit,Option.bind_some,
        DeployLiftDecision.leave,DeployStrictExit.selected rfl] at e
      rw [← Option.some.inj e]
    · have ne : a.pc+4 ≠ slide+validateEntry+4*9 := by rw [at6];unfold DeployValidate.resume;omega
      have pos : a.pc+4 = slide+validateEntry+4*7 := by rw [at6];rfl
      rw [DeployValidate.accepted a (by omega),Option.bind_some,
        DeployLiftDecision.leave,otherwise ne,DeployValidate.onward slide _ pos,Option.bind_some] at e
      have eq := leaveKeeps e
      exact eq
  · rw [otherwise at6] at e;cases e

theorem closes (h : Image disk sp slide b.mem) (e : tail slide a = some b) :
    close slide a = some b := by
  obtain ⟨pos,mem⟩ := tailKeeps e
  rw [mem] at h
  exact (fromSix h pos).trans e

#print axioms jump_eq
#print axioms suffix_eq
#print axioms fromSix
#print axioms leaveKeeps
#print axioms tailKeeps
#print axioms closes
end Fastpq.Security.DeployPhysical
