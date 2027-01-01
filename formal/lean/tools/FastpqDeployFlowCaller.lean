import FastpqDeployFlowCopyDigest
import FastpqDeployFlowReadback
import FastpqDeployFlowSigned

/-! Connect the source field through the two vector loads, general
dispatch, return and first branch. The signing digest is required in
the source structure. Its stack destination may have any prior bytes. -/
namespace Fastpq.Security.DeployFlow.Caller
open IteratorMapping (Process)
open WideStack (Stack get)
open DeployService (Locations)
open GuardSave (CPU)
open DeployVerify (Work)
open NoritoProof (Bytes)
open SignatureInput (verifyEd)
open SourceAdmission (Hash)
open DeployAdmission (Ready)
open DeployConsumer (Image)
open DeployPreserve (Slot)
open DeployWire (signedMessage)
open SignedWire (Envelope)
open DecoderRefinement (writeLE)
open ReturnPath (resumeAt tag)
set_option maxHeartbeats 1500000
set_option maxRecDepth 35000

def check (disk : Stack) : Bool :=
  Inspect.check disk && DeployVerify.contents disk CopyDigest.entry CopyDigest.words

def run (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (a : CPU) :=
  (CopyDigest.execute s a).bind (resumeAt s cache u reg prior)

noncomputable section
variable {s cache : Nat} {disk : Stack} {k sig raw : Bytes} {msg : Hash}
  {a b : CPU} {kp sigp : UInt64} {e : Envelope}

theorem checked (ok : check disk = true) :
    CopyDigest.check disk = true ∧ Inspect.check disk = true := by
  obtain ⟨endOK,beginOK⟩ := Bool.and_eq_true_iff.mp ok
  exact ⟨Bool.and_eq_true_iff.mpr ⟨Inspect.base endOK,beginOK⟩,endOK⟩

theorem evaluated (ok : check disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+CopyDigest.entry) (args : CopyDigest.Before s cache a kp sigp k sig msg)
    (slot : Slot s a) (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ b fin z, CopyDigest.Copied disk s cache a b kp sigp k sig msg ∧
      ReturnPath.dispatch s cache u reg prior b = some fin ∧ Inspect.run s fin = some z ∧
      run s cache u reg prior a = some z ∧ z.sp = a.sp ∧
      (∀ i, 19 ≤ i → i ≤ 29 → z.reg i = a.reg i) ∧
      get z.mem (a.sp+160) 8 = writeLE 8 (tag k sig msg) ∧
      (z.reg 8).toNat = tag k sig msg ∧
      z.pc = s+(if verifyEd k msg sig then 0x101996448 else 0x1019963e8) ∧ z.pc < 2^64 := by
  obtain ⟨pre,post⟩ := checked ok
  obtain ⟨b,c⟩ := CopyDigest.staged pre img ready pos args
  have slot' : Slot s b := by constructor <;> rw [c.stack]; exact slot.fits; exact slot.outside
  obtain ⟨fin,z,go,got,step,_,sp,saved,wr,reg8,pc,fit⟩ :=
    ReturnPath.readback post l c.img c.ready c.pos c.prepared slot' u reg prior
  rw [c.stack] at wr
  rw [c.regs] at saved
  exact ⟨b,fin,z,c,go,got,DeployWide.bindAt c.run step,sp.trans c.stack,saved,wr,reg8,pc,fit⟩

/-- A single execution reads the wire fields, completes the store, then
the caller reads it and takes the first success branch. -/
def Accepted (raw : Bytes) (e : Envelope) (s cache : Nat) (a : CPU) : Prop :=
  ∀ (u : Work) reg prior, ∃ b r z, CopyDigest.execute s a = some b ∧
    ReturnPath.Wrote s cache u reg prior b true r ∧
    DeployWire.Reads raw e.payload.length r.entry ∧
    ReturnPath.dispatch s cache u reg prior b = some r.final ∧ Inspect.run s r.final = some z ∧
    run s cache u reg prior a = some z ∧
    z.sp = a.sp ∧ (∀ i, 19 ≤ i → i ≤ 29 → z.reg i = a.reg i) ∧
    z.reg 8 = 0xffffffffffffffff ∧ z.pc = s+0x101996448 ∧ z.pc < 2^64

def Confirmed (raw : Bytes) (e : Envelope) : Prop :=
  ∀ disk, check disk = true → ∀ s cache, Locations s cache →
    ∀ (a : CPU) kp sigp, Image disk a.mem (a.sp-528-1216) s → Ready disk a.mem s cache →
    a.pc = s+CopyDigest.entry → CopyDigest.Before s cache a kp sigp e.key e.signature
      (signedMessage raw e.payload.length) → Slot s a → Accepted raw e s cache a

theorem confirmed (auth : ReturnPath.Authenticated raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) :
    Confirmed raw e := by
  intro disk ok s cache l a kp sigp img ready pos args slot u reg prior
  obtain ⟨b,fin,z,c,ran,got,ret,stack,keep,_,loaded,dest,fit⟩ :=
    evaluated ok l img ready pos args slot u reg prior
  have base := Inspect.base (checked ok).2
  have sb : Slot s b := by
    constructor
    · rw [c.stack]; exact slot.fits
    · rw [c.stack]; exact slot.outside
  obtain ⟨r,w,seen,_⟩ :=
    auth disk base s cache l b kp sigp c.img c.ready c.pos c.prepared sb u reg prior
  obtain ⟨d,go,call,input⟩ := DeployAdmission.prepared c.img base c.pos c.prepared
  have ib : Image disk d.mem (d.sp-528-1216) s := by rw [call.memory,call.stack]; exact c.img
  have rb : Ready disk d.mem s cache := by rw [call.memory]; exact c.ready
  obtain ⟨x,step,screen⟩ :=
    DeployAdmission.screened (DeployAdmission.callerBase base) l ib rb call.position input u
  obtain ⟨q,pt,_,nz,_⟩ := SignatureInput.terms.mp yes
  have at315 := (DeployAdmission.enters screen).mpr ⟨⟨q,pt⟩,nz⟩
  have same := ReturnPath.proceeds go step at315 cache reg prior
  rw [ran,w.run,Option.map_some] at same
  have eq := Option.some.inj same
  subst fin
  rw [yes] at dest
  rw [(ReturnPath.success ..).mpr yes] at loaded
  exact ⟨b,r,z,c.run,w,seen,ran,got,ret,stack,keep,UInt64.toNat_inj.mp loaded,dest,fit⟩

#print axioms checked
#print axioms evaluated
#print axioms confirmed
end
end Fastpq.Security.DeployFlow.Caller
