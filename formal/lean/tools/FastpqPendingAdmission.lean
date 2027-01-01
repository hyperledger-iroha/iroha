import FastpqPendingWriter

/-! Apply the platform copy continuation at the writer reached by the
same dispatcher, key binding and compact parser. The submitted payload,
statement and witness remain those of the preceding ledger theorem. -/
namespace Fastpq.Security.PendingCopy
open WideStack (Stack)
open GuardSave (CPU)
open DeployService (Locations)
open SignedWire (Envelope)
open AuthenticatedExecution (Evidence)
open DeployFlow.Normal
open CarriedNative (Layout Reads)
set_option maxRecDepth 22000
set_option maxHeartbeats 1160000
noncomputable section

def Post (raw : Buffer) (e : Envelope) (fields : PayloadWire.Fields)
    (disk : Stack) (s cache f : Nat) (sigp tx : UInt64) (a : CPU) (kp : UInt64) :=
  PayloadStream.Buffers raw a kp sigp ∧ Run disk s cache f a kp sigp tx e.key e.signature
    (PayloadNative.ResultAt raw e fields disk s cache kp sigp tx)

def Projected (raw : Buffer) (d : Evidence) (e : Envelope) (fields : PayloadWire.Fields)
    (disk : Stack) (s cache f : Nat) (b : CPU) (sigp tx wp : UInt64) : Prop :=
  let post := Post raw e fields disk s cache f sigp tx
  AuthorityNative.Initial disk s cache f b sigp tx e.signature ∧ Layout f b.mem tx wp e.key ∧
    Reads raw d b.mem tx wp sigp ∧
    CarriedNative.Run disk s cache f b sigp tx wp e.key e.signature post ∧
    (AuthorityNative.Compare.Away cache wp.toNat →
      CarriedNative.Success disk s cache f b sigp tx wp e.key e.signature post)

def Selected (raw : Buffer) (d : Evidence) (e : Envelope) (fields : PayloadWire.Fields)
    (disk : Stack) (s cache f : Nat) (a : CPU) (sigp wp : UInt64) : Prop :=
  let tx := Step.tx a.mem (a.reg 1).toNat
  Reads raw d a.mem tx wp sigp ∧ ∃ b, Step.run s a = some b ∧ Step.Selected s a b ∧
    (Step.verify a → Step.direct a → Projected raw d e fields disk s cache f b sigp tx wp)

def Admission (raw : Buffer) (d : Evidence) (e : Envelope) (fields : PayloadWire.Fields) :=
  CarriedNative.Admission raw d e fields ∧
  ∀ disk, CarriedNative.Checked disk → ∀ s cache, Locations s cache →
    ∀ f a sigp wp, AuthorityNative.Route.Input disk s cache f a sigp d.tx.signature →
      CarriedNative.Candidate f a wp e.key → Selected raw d e fields disk s cache f a sigp wp

variable {raw : Buffer} {d : Evidence} {e : Envelope} {fields : PayloadWire.Fields}
  {disk : Stack} {s cache f : Nat} {a b : CPU} {sigp tx wp : UInt64}

theorem continued (l : PayloadNative.Linked raw d e fields)
    (ok : PayloadNative.Checked disk) (loc : Locations s cache) (kp : UInt64)
    (x : PayloadNative.Start disk s cache f a kp sigp tx e.key e.signature) :
    Post raw e fields disk s cache f sigp tx a kp := by
  have sig : PayloadNative.Start disk s cache f a kp sigp tx e.key d.tx.signature := by
    rw [l.1.sig];exact x
  have prior := (l.2.2 disk ok s cache loc).1 f a kp sigp tx e.key l.1.key sig
  exact ⟨prior.1,run ok loc x prior.2⟩

theorem admission (decoded : SignedWire.decode raw = some e)
    (prior : CarriedNative.Admission raw d e fields) : Admission raw d e fields := by
  refine ⟨prior,?_⟩
  intro disk ok s cache loc f a sigp wp x cand
  have selected := (prior.2.2.2.2 disk ok s cache loc).1 f a sigp wp x cand
  obtain ⟨read,b,dispatch,route,more⟩ := selected
  refine ⟨read,b,dispatch,route,?_⟩
  intro verify direct
  obtain ⟨init,layout,values,_⟩ := more verify direct
  let tx := Step.tx a.mem (a.reg 1).toNat
  have path := AuthorityNative.run (post:=Post raw e fields disk s cache f sigp tx)
    ok.old loc init (fun _ kp => continued prior.1.1.1 ok.old.prior loc kp)
  have bound := CarriedNative.run ok init layout prior.2.2.2.1 path
  exact ⟨init,layout,values,bound,
    (CarriedNative.possible init layout (DeployWire.layout decoded).valid.2.2 bound).2⟩

/-- Use the preceding construction to instantiate the stronger route
after an arbitrary modeled load. -/
theorem fresh (h : Admission raw d e fields) (ok : CarriedNative.Checked disk)
    (loc : Locations s cache) (initial : Stack) (other : DeployMachFix.Resolver) :
    ∃ (m : Stack) (f : Nat) (a : CPU) (sigp wp : UInt64),
      DeployVerify.load DeployMach.fileSize disk s initial
        (DeployService.resolver s cache (AuthorityNative.Slot.fallback disk s cache other)) = some m ∧
      AuthorityNative.Route.Input disk s cache f a sigp d.tx.signature ∧ CarriedNative.Candidate f a wp e.key ∧
      AuthorityNative.Compare.Away cache wp.toNat ∧ Step.verify a ∧ Step.direct a ∧
      Selected raw d e fields disk s cache f a sigp wp := by
  obtain ⟨m,f,a,sp,p,load,_,x,c,away,v,n,_⟩ :=
    (h.1.2.2.2.2 disk ok s cache loc).2 initial other
  exact ⟨m,f,a,sp,p,load,x,c,away,v,n,h.2 disk ok s cache loc f a sp p x c⟩

#print axioms continued
#print axioms admission
#print axioms fresh
end
end Fastpq.Security.PendingCopy
