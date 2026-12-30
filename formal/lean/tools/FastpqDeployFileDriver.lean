import FastpqDeployFileEntry

/-! The diagnostic caller with replaceable code for decompression and
the point test. X0 is read from the result of the same inspection that
supplies the returned frame. A refusal before either call bypasses it. -/
namespace Fastpq.Security.DeployFileDriver
open DeployDalekCaller (Volatile resume emit smallCode context copied beginCall)
open DeployDiagnosticBody (pc done imm)
open DeployDalekCopy (site afterTag afterCanonical pointEntry tagged)
open DeployDalekMachine (State)
open GuardSave (Bank CPU)
open WideStack (Stack)
set_option maxRecDepth 18000
set_option maxHeartbeats 600000

abbrev Routine := State → State

def finish (inspect : Routine) (slide : Nat) (a b : CPU) (v : Volatile) : Option CPU :=
  let s := resume b v
  if b.pc = pc slide 52 then
    if afterCanonical s = some (site 63) then some (emit slide a s (imm 63))
    else if afterCanonical s = some (site 53) then
      let u := inspect (pointEntry s)
      some (emit slide a u (smallCode (u.x 0).toUInt32))
    else none
  else none

def follow (inspect : Routine) (slide : Nat) (a : CPU) (t : State) (v : Volatile) : Option CPU :=
  if afterTag t = some (site 61) then some (emit slide a (tagged t) (imm 61))
  else if afterTag t = some (site 34) then
    (DeployCanonical.run slide (context slide a (copied t))).bind fun b => finish inspect slide a b v
  else none

def body (unpack inspect : Routine) (slide : Nat) (a : CPU) (v w : Volatile) :=
  if a.pc = pc slide 59 then some (done slide a (imm 59))
  else if a.pc = pc slide 27 then
    follow inspect slide a (unpack (beginCall a v.vectors v.c v.z)) w
  else none

def run (unpack inspect : Routine) (v w : Volatile) (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployValidatorDecision.run m sp slide r).bind fun a =>
    if a.reg 0 = 0 then
      ((DeployDiagnosticZero.run slide a).bind (fun t => body unpack inspect slide t v w)).bind
        (DeployValidate.leave slide)
    else some a

theorem same {unpack inspect : Routine}
    (x : unpack = DeployDalekCaller.unpack) (y : inspect = DeployDalekCaller.inspect) :
    run unpack inspect = DeployDalekCaller.run := by
  rw [x,y]
  rfl

#print axioms same
end Fastpq.Security.DeployFileDriver
