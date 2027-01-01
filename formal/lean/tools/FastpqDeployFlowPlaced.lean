import FastpqDeployFlowCaller
import FastpqDeployFlowBefore

/-! Construct an initial state for the entire caller slice with both
the digest destination and the result destination left untouched. -/
namespace Fastpq.Security.DeployFlow.Caller
open WideStack (Stack get)
open DeployService (Locations)
open GuardSave (CPU)
open DeployAdmission (Ready)
open DeployConsumer (Image)
open DeployPreserve (Slot)
open NoritoProof (Bytes)
open SignedWire (Envelope)
open SignatureInput (verifyEd)
open DeployWire (signedMessage)
set_option maxHeartbeats 1500000
set_option maxRecDepth 30000
noncomputable section

def Present (raw : Bytes) (e : Envelope) : Prop :=
  ∀ disk, check disk = true → ∀ s cache, Locations s cache →
    ∀ initial fallback, ∃ (m : Stack) (a : CPU) (kp sigp : UInt64),
      DeployVerify.load DeployMach.fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Image disk a.mem (a.sp-528-1216) s ∧ Ready disk a.mem s cache ∧ a.pc = s+CopyDigest.entry ∧
      CopyDigest.Before s cache a kp sigp e.key e.signature (signedMessage raw e.payload.length) ∧
      Slot s a ∧ get a.mem (a.sp+160) 32 = get m (a.sp+160) 32 ∧
      get a.mem (a.sp+112) 32 = get m (a.sp+112) 32 ∧ Accepted raw e s cache a

theorem present {raw : Bytes} {e : Envelope} (all : Confirmed raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) :
    Present raw e := by
  intro disk ok s cache l initial fallback
  obtain ⟨_,pt,len,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨m,a,kp,sigp,load,img,ready,pos,args,slot,tag,digest⟩ :=
    CopyDigest.beforePlaced (k:=e.key) (sig:=e.signature) (checked ok).1 l initial fallback
      (SignatureInput.strict pt).1 len (signedMessage raw e.payload.length)
  exact ⟨m,a,kp,sigp,load,img,ready,pos,args,slot,tag,digest,
    all disk ok s cache l a kp sigp img ready pos args slot⟩

#print axioms present
end
end Fastpq.Security.DeployFlow.Caller
