import FastpqDeployCompressRun
import FastpqDeployGroupThrough

/-! Fetch the caller's V120 continuation from the process returned
by compression. The wide-reduction interpreter starts after the four
state stores, so those writes execute only once. -/
namespace Fastpq.Security.DeployCompress
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open PlatformProcess (bytes allow)
open GuardSave (Bank)
open NoritoProof (Bytes)
open SignatureInput
set_option maxHeartbeats 1100000
set_option maxRecDepth 24000

def continueAt (z : Result) : Option DeployWide.Result := do
  let code ← ContextLink.words z.mem z.pc 89
  let r ← DeployWide.setup z.mem z.sp code
  let final ← DeployWide.loop r.proc r.x2 r.w1 code
  let last ← DeployWide.store r.proc r.x0 final.output
  return ⟨last,z.pc+4*final.pc,r.x0⟩

def groupFrom (s : Nat) (a : Caller) (lr : UInt64) (z : Result) :=
  (continueAt z).bind (DeployGroup.enter s a lr)

variable {a : Caller} {s cache height : Nat} {disk b : Stack} {m proc : Process}
    {reg : Bank} {block sig : Bytes} {z : Result}

theorem continueAt_eq (h : Correct a s cache b m block reg z) :
    continueAt z = DeployWide.reduce z.before (sp a) (sp a+304) z.pc z.state := by
  rw [continueAt,h.stack,DeployWide.reduce,h.stores]
  rfl

theorem continued (h : Correct a s cache b m block reg z)
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : DeployPadReturn.Space a s cache) :
    ∃ out d, continueAt z = some ⟨out,s+DeployReloc.entry+4*209,sp a+304⟩ ∧
      DeployWide.Reduced a s cache b d z.before out z.state := by
  obtain ⟨d,live⟩ := h.frame.live
  obtain ⟨out,reduced⟩ := DeployWide.reduced img ok room h.frame.acc live z.state
  rw [continueAt_eq h,h.pc]
  exact ⟨out,d,reduced.run,reduced⟩

theorem carried (h : Correct a s cache b m block reg z)
    (space : DeploySig.Space a s cache) (key : DeploySig.Key a b m) :
    DeploySig.Key a b z.before := by
  have sep : (a.reg 0).toNat+64 ≤ sp a-224 ∨ sp a ≤ (a.reg 0).toNat := by
    apply Classical.byContradiction
    intro touch
    have := space.frame (max (a.reg 0).toNat (sp a-224)) (.inr ⟨by omega,by omega⟩)
    omega
  refine ⟨key.apart,key.outside,?_,(h.frame.read _ _ sep).trans key.eq⟩
  obtain ⟨fit,cells⟩ := PlatformProcess.allow_iff.mp key.rd
  apply PlatformProcess.allowed fit
  intro i hi
  rw [h.frame.outside _ (by omega)]
  exact cells i hi

theorem group_eq (h : Correct a s cache b m block reg z)
    (deep : 2560 ≤ a.sp) (lr : UInt64)
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : DeployPadReturn.Space a s cache) (space : DeploySig.Space a s cache)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (key : DeploySig.Key a b m) (width : sig.length = 64)
    (scalar : get (bytes m) (sp a) 32 = sig.drop 32)
    (head : get (bytes m) (a.reg 1).toNat 32 = sig.take 32)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat) :
    (groupFrom s a lr z).map DeployGroup.Output.point =
      (DeployWide.projected proc s a b sig (SignatureExit.coordinates a b) (block,z.state)).bind
        (SignatureExit.group proc s) ∧
      DeployGroup.Preserved a s cache b sig lr (groupFrom s a lr z) := by
  obtain ⟨_,live⟩ := h.frame.live
  have coord := carried h space key
  have scalar' := (h.frame.read (sp a) 32 (.inr (Nat.le_refl _))).trans scalar
  have head' := (h.frame.read (a.reg 1).toNat 32
    (by unfold ReturnFrame.groupSP at sep; omega)).trans head
  have through := DeployGroup.after_eq deep lr img ok room h.frame.acc live mapped valid
    coord scalar' head' sep (block,z.state)
  rw [DeployWide.after_eq img ok room h.frame.acc live mapped.1.1.1.1 valid width coord scalar'] at through
  rw [groupFrom,continueAt_eq h,h.pc]
  exact through

#print axioms continueAt_eq
#print axioms continued
#print axioms carried
#print axioms group_eq
end Fastpq.Security.DeployCompress
