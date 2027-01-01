import FastpqDeployNormalObserve
import FastpqDeployNormalPlace
import FastpqDeployDigestWire

/-! Compose the ordinary unprepared single-key path on a successful
return from the payload hash finalizer. The code consumes the returned
unmarked bytes. It does not compute the encoder or the finalizer here. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU)
open WideStack (Stack get)
open DeployService (Locations)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (verifyEd)
open SignedWire (Envelope)
open DeployWire (signedMessage)
open IteratorMapping (Process)
open DeployVerify (Work)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 2000000
set_option maxRecDepth 35000

def through (s cache : Nat) (u : Work) (r : Nat → ImportBinder.Bank)
    (prior : Process) (a : CPU) : Option CPU := do
  let b ← Digest.block s 13 a
  let c ← Copy.run s b
  run s cache u r prior c

noncomputable section
variable {s cache : Nat} {disk : Stack} {a b c : CPU} {kp sigp tx : UInt64}
    {raw k sig : Bytes} {e : Envelope} {h : Hash}

theorem evaluated (ok : HashReturn.check disk = true) (l : Locations s cache)
    (input : HashReturn.Input disk s cache a kp sigp tx k sig h)
    (u : Work) (r : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ b c out, HashReturn.Returned disk s cache a b kp sigp k sig h ∧
      Copy.Copied disk s cache b c kp sigp k sig (HashWriter.mark h) ∧
      run s cache u r prior c = some out ∧ through s cache u r prior a = some out ∧
      Outcome disk s c out (ReturnPath.tag k sig (HashWriter.mark h))
        (verifyEd k (HashWriter.mark h) sig) := by
  have good := (HashReturn.base ok).2
  obtain ⟨b,got⟩ := HashReturn.staged ok input
  obtain ⟨c,copy⟩ := Copy.staged good got.image got.ready got.pos got.before
  obtain ⟨out,step,effect⟩ := executed (Copy.base good) l copy.image copy.ready copy.pos copy.before u r prior
  exact ⟨b,c,out,got,copy,step,DeployWide.bindAt got.run (DeployWide.bindAt copy.run step),effect⟩

/-- These intermediate CPUs belong to the same run. The two result
locations are the wrapper's own SP and its caller's SP+160. -/
def Accepted (raw : Bytes) (e : Envelope) (disk : Stack) (s cache : Nat)
    (a : CPU) (kp sigp tx : UInt64) : Prop :=
  ∀ (u : Work) (r : Nat → ImportBinder.Bank) (prior : Process),
    ∃ b c d x t v z y fin out,
      HashReturn.Returned disk s cache a b kp sigp e.key e.signature (Digest.original raw e.payload.length) ∧
      Copy.Copied disk s cache b c kp sigp e.key e.signature (signedMessage raw e.payload.length) ∧
      b.reg 21 = tx ∧ enter s c = some d ∧ Entered disk s cache c d kp sigp e.key e.signature (signedMessage raw e.payload.length) ∧
      Observation raw e disk s cache u r prior d x t v z y fin ∧
      (choose s fin).bind (finish s) = some out ∧
      through s cache u r prior a = some out ∧
      get out.mem (c.sp-64) 8 = writeLE 8 0xffffffffffffffff ∧
      out.pc = s+0x105bc3ed0 ∧ out.sp = a.sp+560 ∧ out.mem (out.sp+160) = 255 ∧
      ∀ i, 19 ≤ i → i ≤ 29 → out.reg i = b.reg i

def Confirmed (raw : Bytes) (e : Envelope) : Prop :=
  ∀ disk, HashReturn.check disk = true → ∀ s cache, Locations s cache →
    ∀ (a : CPU) kp sigp tx,
      HashReturn.Input disk s cache a kp sigp tx e.key e.signature (Digest.original raw e.payload.length) →
      Accepted raw e disk s cache a kp sigp tx

def Present (raw : Bytes) (e : Envelope) : Prop :=
  ∀ disk, HashReturn.check disk = true → ∀ s cache, Locations s cache → ∀ initial fallback,
    ∃ (m : Stack) (a : CPU) (kp sigp tx : UInt64),
      DeployVerify.load DeployMach.fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      HashReturn.Input disk s cache a kp sigp tx e.key e.signature (Digest.original raw e.payload.length) ∧
      HashReturn.Layout s m a kp tx ∧ Copy.Layout s m (HashReturn.output a) kp ∧
      Accepted raw e disk s cache a kp sigp tx

theorem confirmed (form : DeployWire.Layout raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) : Confirmed raw e := by
  intro disk ok s cache l a kp sigp tx input u r prior
  obtain ⟨b,c,out,got,copy,step,full,effect⟩ := evaluated ok l input u r prior
  rw [Digest.message] at copy effect
  have good := Copy.base (HashReturn.base ok).2
  obtain ⟨d,go,inputs⟩ := arrived good l copy.image copy.ready copy.pos copy.before
  obtain ⟨x,t,v,z,y,fin,obs⟩ := observed good l form yes inputs u r prior
  simp only [run,go,obs.returned,Option.bind_eq_bind,Option.bind_some] at step
  obtain ⟨dest,sp,write,regs⟩ := effect.success yes
  have tag := effect.tag
  rw [(ReturnPath.success ..).mpr yes] at tag
  have same := Option.some.inj (got.run.symm.trans (HashReturn.fetched ok input))
  have txPtr : b.reg 21 = tx := by
    rw [same]
    exact (HashReturn.restored input).2.2.2.2.1
  exact ⟨b,c,d,x,t,v,z,y,fin,out,got,copy,txPtr,go,inputs,obs,step,full,tag,dest,
    sp.trans (copy.stack.trans got.stack),by rw [sp];exact write,
    fun i lo hi => (regs i lo hi).trans (copy.regs i (by omega) (by omega))⟩

theorem present (all : Confirmed raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) : Present raw e := by
  intro disk ok s cache l initial fallback
  obtain ⟨_,pt,len,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨m,a,kp,sigp,tx,loaded,x,lay⟩ :=
    HashReturn.placed (k:=e.key) (sig:=e.signature) ok l initial fallback
      (SignatureInput.strict pt).1 len (Digest.original raw e.payload.length)
  exact ⟨m,a,kp,sigp,tx,loaded,x,lay,Copy.fromInput x lay,all disk ok s cache l a kp sigp tx x⟩

#print axioms evaluated
#print axioms confirmed
#print axioms present
end
end Fastpq.Security.DeployFlow.Normal
