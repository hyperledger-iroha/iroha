import FastpqDeployDigestOutcome
import FastpqDeployDigestPlace

/-! Tie the two returns to an authenticated wire payload. The message
specified at the input is the unmarked one-shot result on the submitted
payload slice. Its actual production is a separate obligation. The
existence proof fills that input but neither of the return records. -/
namespace Fastpq.Security.DeployFlow.Digest
open IteratorMapping (Process)
open GuardSave (CPU)
open DeployVerify (Work)
open DeployService (Locations)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (verifyEd)
open SignedWire (Envelope)
open DeployWire (signedMessage)
set_option maxHeartbeats 1800000
set_option maxRecDepth 30000

def original (raw : Bytes) (n : Nat) : Hash :=
  HashWriter.oneShot PaymentDigest.payment (DeployWire.slice raw n)

theorem message (raw : Bytes) (n : Nat) :
    HashWriter.mark (original raw n) = signedMessage raw n := rfl

noncomputable section

def Accepted (raw : Bytes) (e : Envelope) (disk : Stack) (s cache : Nat)
    (a : CPU) (kp sigp tx dst : UInt64) :=
  ∃ c, AtCopy disk s cache a c kp sigp tx dst e.key e.signature (original raw e.payload.length) ∧
    Caller.Accepted raw e s cache c ∧
    ∀ (u : Work) (r : Nat → ImportBinder.Bank) (t : Process),
      ∃ z out, Caller.run s cache u r t c = some z ∧ onward s z = some out ∧
        through s cache u r t a = some out ∧ Success s c z out kp dst

def Confirmed (raw : Bytes) (e : Envelope) : Prop :=
  ∀ disk, checked disk = true → ∀ s cache, Locations s cache →
    ∀ (a : CPU) kp sigp tx dst,
      Input disk s cache a kp sigp tx dst e.key e.signature (original raw e.payload.length) →
      Room s a dst → Accepted raw e disk s cache a kp sigp tx dst

def Present (raw : Bytes) (e : Envelope) : Prop :=
  ∀ disk, checked disk = true → ∀ s cache, Locations s cache → ∀ initial fallback,
    ∃ (m : Stack) (a : CPU) (kp sigp tx dst : UInt64),
      DeployVerify.load DeployMach.fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      Input disk s cache a kp sigp tx dst e.key e.signature (original raw e.payload.length) ∧
      Room s a dst ∧ get a.mem (a.sp+784+160) 33 = get m (a.sp+784+160) 33 ∧
      get a.mem (a.sp+784+112) 32 = get m (a.sp+784+112) 32 ∧
      Accepted raw e disk s cache a kp sigp tx dst

variable {raw : Bytes} {e : Envelope}

theorem confirmed (call : Caller.Confirmed raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) :
    Confirmed raw e := by
  intro disk ok s cache l a kp sigp tx dst x room
  have cert := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp ok).1)
  have p := attached cert.1 x
  have args := p.args
  rw [message] at args
  have accepted := call disk (Outer.base cert.2) s cache l _ kp sigp p.image p.ready p.pc args p.slot
  refine ⟨_,p,accepted,?_⟩
  intro u r t
  obtain ⟨c,z,out,q,go,next,res,verdict⟩ := evaluated ok l x room u r t
  have eq := q.execution
  rw [p.execution] at eq
  cases Option.some.inj eq
  rw [message,yes] at verdict
  exact ⟨z,out,go,next,res,verdict⟩

theorem present (all : Confirmed raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true) :
    Present raw e := by
  intro disk ok s cache l initial fallback
  obtain ⟨_,pt,len,_⟩ := SignatureInput.terms.mp yes
  have cert := (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp ok).1)
  obtain ⟨m,a,kp,sigp,tx,dst,loaded,x,room,before,unchanged⟩ :=
    placed (k:=e.key) (sig:=e.signature) (Outer.base cert.2) l initial fallback
      (SignatureInput.strict pt).1 len (original raw e.payload.length)
  exact ⟨m,a,kp,sigp,tx,dst,loaded,x,room,before,unchanged,
    all disk ok s cache l a kp sigp tx dst x room⟩

#print axioms message
#print axioms confirmed
#print axioms present
end
end Fastpq.Security.DeployFlow.Digest
