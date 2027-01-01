import FastpqDeployFlowStore
import FastpqDeployPreservePlacement

/-! The submitted bytes determine what was read by the verifier and
the result in the caller's slot. Quantify over every scratch bank.
Also construct a placement from an initial memory for each admitted
pair of image locations. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open DeployAdmission
open GuardSave (CPU)
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployWire (Reads Submitted signedMessage)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
open SignedWire (Envelope)
open AuthenticatedExecution (Evidence)
open DeployPreserve (Slot)
open SignatureInput (verifyEd)
set_option maxHeartbeats 1700000
set_option maxRecDepth 34000
noncomputable section
variable {raw : Bytes} {e : Envelope} {d : Evidence}

def Accepted (raw : Bytes) (e : Envelope) (s cache : Nat) (a : CPU) : Prop :=
  ∀ (u : Work) reg prior, ∃ r, Wrote s cache u reg prior a true r ∧
    Reads raw e.payload.length r.entry ∧
    ∃ q, Inputs r.entry e.key e.signature (signedMessage raw e.payload.length) q ∧
      ∀ owner, Mir r.entry e.key e.signature (signedMessage raw e.payload.length) q owner

def Authenticated (raw : Bytes) (e : Envelope) : Prop :=
  ∀ disk, callerCheck disk = true → ∀ s cache, Locations s cache →
    ∀ (a : CPU) kp sigp, Image disk a.mem (a.sp-528-1216) s → Ready disk a.mem s cache →
    a.pc = s+callerEntry → Prepared s cache a kp sigp e.key e.signature
      (signedMessage raw e.payload.length) → Slot s a → Accepted raw e s cache a

def Present (raw : Bytes) (e : Envelope) : Prop :=
  ∀ disk, callerCheck disk = true → ∀ s cache, Locations s cache →
    ∀ initial fallback, ∃ (m : Stack) (a : CPU) (kp sigp : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Image disk a.mem (a.sp-528-1216) s ∧ Ready disk a.mem s cache ∧ a.pc = s+callerEntry ∧
      Prepared s cache a kp sigp e.key e.signature (signedMessage raw e.payload.length) ∧
      Slot s a ∧ get a.mem (a.sp+160) 32 = get m (a.sp+160) 32 ∧ Accepted raw e s cache a

theorem authenticated (form : DeployWire.Layout raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) :
    Authenticated raw e := by
  intro disk ok s cache l a kp sigp img ready pos args slot u reg prior
  obtain ⟨q,pt,_,nz,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨r,w,x,used,mir⟩ :=
    written ok l img ready pos args slot ⟨⟨q,pt⟩,nz⟩ u reg prior
  rw [yes] at w
  exact ⟨r,w,reads form used,x,used,mir⟩

theorem present (verified : Authenticated raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) :
    Present raw e := by
  intro disk ok s cache l initial fallback
  obtain ⟨_,pt,len,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨p,gap⟩ := DeployService.space s cache
  obtain ⟨m,a,kp,sigp,load,_,img,ready,pos,args,room,apart,tag⟩ :=
    DeployPreserve.placed (k:=e.key) (sig:=e.signature) ok l gap initial fallback (SignatureInput.strict pt).1 len
      (signedMessage raw e.payload.length)
  have slot : Slot s a := ⟨room,apart⟩
  exact ⟨m,a,kp,sigp,load,img,ready,pos,args,slot,tag,
    verified disk ok s cache l a kp sigp img ready pos args slot⟩

theorem signed (bound : SignatureRoute.Bound raw d) (seen : Submitted raw d e) :
    Authenticated raw e ∧ Present raw e := by
  have yes := authentic bound seen
  have all := authenticated seen.form yes
  exact ⟨all,present all yes⟩

#print axioms authenticated
#print axioms present
#print axioms signed
end
end Fastpq.Security.DeployFlow.ReturnPath
