import FastpqDeployPreserveCaller
import FastpqDeployPreservePlacement

/-! Start from one submitted envelope and an unoccupied region for the
caller. The witness chooses the projected X27 explicitly. Independent
runs below quantify over the other choices and expose their effect. -/
namespace Fastpq.Security.DeployPreserve
open DeployAdmission
open GuardSave (CPU)
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployConsumer (Image Allowed)
open DeployService (Locations)
open DeployWire (Reads Submitted signedMessage)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
open SignedWire (Envelope)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 1550000
set_option maxRecDepth 29000
noncomputable section
variable {raw : Bytes} {e : Envelope} {d : Evidence} {disk : Stack} {s cache : Nat}

def Observed (raw : Bytes) (e : Envelope) (disk : Stack) (s cache : Nat) (a : CPU)
    (reg : Nat → ImportBinder.Bank) (prior : Process) (u : Work) : Prop :=
  let msg := signedMessage raw e.payload.length
  ∃ b t out z, Visit disk s cache u reg prior e.key e.signature msg a b t out z ∧
    Reads raw e.payload.length t ∧ (out.reg 0).toNat%256 = 255 ∧
    (z.reg 8 = (a.sp+160).toUInt64 ↔ out.reg 27 = t.reg 27) ∧
    (out.reg 27 = t.reg 27 → ∃ y fin, Completed s true b z y fin ∧ ReturnedTo s a true fin)

theorem observed {a : CPU} {kp sigp} (bound : SignatureRoute.Bound raw d) (seen : Submitted raw d e)
    (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry)
    (args : Prepared s cache a kp sigp e.key e.signature (signedMessage raw e.payload.length))
    (slot : Slot s a) (reg : Nat → ImportBinder.Bank) (prior : Process) (u : Work) :
    Observed raw e disk s cache a reg prior u := by
  have yes := authentic bound seen
  obtain ⟨q,pt,_,nz,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨b,t,out,z,h⟩ := visit ok l img ready pos args ⟨⟨q,pt⟩,nz⟩ u reg prior
  have saved := h
  obtain ⟨_,_,_,⟨x,q',_,_,_,_,_,_,_,ran⟩,post,ptr,_⟩ := saved
  refine ⟨b,t,out,z,h,reads seen.form ran.inputs,ran.returned.verdict.mpr yes,?_,?_⟩
  · rw [post.destination,ptr]
  · intro eq
    have go := returned l slot h eq
    rw [yes] at go
    exact go

theorem witness (bound : SignatureRoute.Bound raw d) (seen : Submitted raw d e)
    (ok : callerCheck disk = true) (l : Locations s cache) (initial : Stack)
    (fallback : DeployMachFix.Resolver) :
    ∃ (m : Stack) (a : CPU) (kp sigp : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Image disk a.mem (a.sp-528-1216) s ∧ Ready disk a.mem s cache ∧ a.pc = s+callerEntry ∧
      Prepared s cache a kp sigp e.key e.signature (signedMessage raw e.payload.length) ∧
      Slot s a ∧ get a.mem (a.sp+160) 32 = get m (a.sp+160) 32 ∧
      ∀ reg prior u, Observed raw e disk s cache a reg prior u ∧
        ∃ b t out z y fin, Visit disk s cache (replace27 u (a.sp+160).toUInt64) reg prior
          e.key e.signature (signedMessage raw e.payload.length) a b t out z ∧
          Completed s true b z y fin ∧ ReturnedTo s a true fin := by
  have yes := authentic bound seen
  obtain ⟨q,pt,len,nz,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨p,gap⟩ := DeployService.space s cache
  obtain ⟨m,a,kp,sigp,load,_,img,ready,pos,args,room,apart,tag⟩ :=
    placed ok l gap initial fallback (SignatureInput.strict pt).1 len
      (signedMessage raw e.payload.length)
  have slot : Slot s a := ⟨room,apart⟩
  refine ⟨m,a,kp,sigp,load,img,ready,pos,args,slot,tag,?_⟩
  intro reg prior u
  refine ⟨observed bound seen ok l img ready pos args slot reg prior u,?_⟩
  have go := feasible ok l img ready pos args slot ⟨⟨q,pt⟩,nz⟩ u reg prior
  dsimp only at go
  rw [yes] at go
  exact go

#print axioms observed
#print axioms witness
end
end Fastpq.Security.DeployPreserve
