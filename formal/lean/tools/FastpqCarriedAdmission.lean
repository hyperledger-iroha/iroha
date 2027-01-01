import FastpqCarriedSuccess
import FastpqCarriedFresh

/-! Bind the direct dispatcher successor to the submitted bytes and
the same typed transaction. Initial layout is still a hypothesis, and
the second part of admission constructs an example of that layout. -/
namespace Fastpq.Security.CarriedNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open SignedWire (Envelope)
open DeployService (Locations)
open DeployFlow.Normal
open AuthorityNative (Initial)
set_option maxHeartbeats 1100000
set_option maxRecDepth 21000
noncomputable section

structure Reads (raw : Bytes) (d : Evidence) (m : Stack) (tx wp sigp : UInt64) : Prop where
  account : get m (tx.toNat+308) 50 = d.tx.payload.authority.toList
  key : ∀ i, i < 32 → raw[raw.length-32+i]? = some (m (wp.toNat+i))
  signature : ∀ i, i < 64 → raw[14+2*i]? = some (m (sigp.toNat+i))

def Projected (raw : Bytes) (d : Evidence) (e : Envelope) (fields : PayloadWire.Fields)
    (disk : Stack) (s cache f : Nat) (b : CPU) (sigp tx wp : UInt64) : Prop :=
  let post := fun z kp => PayloadNative.Projected raw e fields disk s cache f z kp sigp tx
  Initial disk s cache f b sigp tx e.signature ∧ Layout f b.mem tx wp e.key ∧
    Reads raw d b.mem tx wp sigp ∧ Run disk s cache f b sigp tx wp e.key e.signature post ∧
    Refusal s f b sigp tx wp e.key ∧ (AuthorityNative.Compare.Away cache wp.toNat →
      Success disk s cache f b sigp tx wp e.key e.signature post)

def Selected (raw : Bytes) (d : Evidence) (e : Envelope) (fields : PayloadWire.Fields)
    (disk : Stack) (s cache f : Nat) (a : CPU) (sigp wp : UInt64) : Prop :=
  let tx := Step.tx a.mem (a.reg 1).toNat
  Reads raw d a.mem tx wp sigp ∧ ∃ b, Step.run s a = some b ∧ Step.Selected s a b ∧
    (Step.verify a → Step.direct a → Projected raw d e fields disk s cache f b sigp tx wp)

def Admission (raw : Bytes) (d : Evidence) (e : Envelope) (fields : PayloadWire.Fields) : Prop :=
  AuthorityNative.Admission raw d e fields ∧ d.tx.bundle = none ∧
  PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧ (∃ v ∈ e.key, v ≠ 0) ∧
  ∀ disk, Checked disk → ∀ s cache, Locations s cache →
    (∀ f a sigp wp, AuthorityNative.Route.Input disk s cache f a sigp d.tx.signature →
      Candidate f a wp e.key → Selected raw d e fields disk s cache f a sigp wp) ∧
    ∀ (initial : Stack) (other : DeployMachFix.Resolver),
      ∃ (m : Stack) (f : Nat) (a : CPU) (sigp wp : UInt64),
        DeployVerify.load DeployMach.fileSize disk s initial
          (DeployService.resolver s cache (AuthorityNative.Slot.fallback disk s cache other)) = some m ∧
        (∀ i, f ≤ i → i < f+1056 → a.mem i = m i) ∧
        AuthorityNative.Route.Input disk s cache f a sigp d.tx.signature ∧ Candidate f a wp e.key ∧
        AuthorityNative.Compare.Away cache wp.toNat ∧ Step.verify a ∧ Step.direct a ∧
        DeployFlow.Digest.load a.mem ((a.reg 1).toNat+64) = 0 ∧ Step.single a.mem (a.reg 1).toNat = true ∧
        Selected raw d e fields disk s cache f a sigp wp

variable {raw : Bytes} {d : Evidence} {e : Envelope} {fields : PayloadWire.Fields}
  {disk : Stack} {s cache f : Nat} {a b : CPU} {sigp tx wp : UInt64}

theorem reads (wire : DeployWire.Layout raw e)
    (account : PaymentDigest.identity e.key = d.tx.payload.authority.toList)
    (l : Layout f a.mem tx wp e.key) (sig : get a.mem sigp.toNat 64 = e.signature) :
    Reads raw d a.mem tx wp sigp := by
  refine ⟨l.account.trans account,?_,?_⟩
  · intro i h
    rw [wire.key i h,← l.bytes]
    exact DeployWire.byteAt h
  · intro i h
    rw [wire.signature i h,← sig]
    exact DeployWire.byteAt h

theorem moved (x : AuthorityNative.Route.Input disk s cache f a sigp d.tx.signature)
    (c : Candidate f a wp e.key) (selection : Step.Selected s a b) :
    Layout f b.mem (Step.tx a.mem (a.reg 1).toNat) wp e.key := by
  have out (i : Nat) (sep : i < a.sp-96 ∨ a.sp ≤ i) : b.mem i = a.mem i := by
    rw [selection.mem];exact Step.outside a i x.room.depth sep
  refine c.layout.moved ⟨?_,?_⟩
  · have clear := c.record
    unfold Step.Clear at clear
    exact fun i lo hi => out i (by omega)
  · have clear := c.key
    unfold Step.Clear at clear
    exact fun i lo hi => out i (by omega)

theorem selected (wire : DeployWire.Layout raw e)
    (account : PaymentDigest.identity e.key = d.tx.payload.authority.toList)
    (nz : ∃ v ∈ e.key, v ≠ 0) (prior : AuthorityNative.Admission raw d e fields)
    (ok : Checked disk) (loc : Locations s cache)
    (x : AuthorityNative.Route.Input disk s cache f a sigp d.tx.signature)
    (c : Candidate f a wp e.key) : Selected raw d e fields disk s cache f a sigp wp := by
  have old := (prior.2 disk ok.old ok.dispatch s cache loc).1 f a sigp x
  obtain ⟨b,go,choice,direct⟩ := old
  have sig := x.signature.trans prior.1.1.1.sig
  refine ⟨reads wire account c.layout sig,b,go,choice,?_⟩
  intro verify normal
  obtain ⟨init,proj⟩ := direct verify normal
  have layout := moved x c choice
  have exec := run ok init layout nz proj.1
  exact ⟨init,layout,reads wire account layout init.signature,exec,
    possible init layout wire.valid.2.2 exec⟩

theorem admission (decoded : SignedWire.decode raw = some e)
    (typed : d.tx.bundle = none ∧ PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
      (∃ v ∈ e.key, v ≠ 0)) (prior : AuthorityNative.Admission raw d e fields) :
    Admission raw d e fields := by
  have wire := DeployWire.layout decoded
  refine ⟨prior,typed.1,typed.2.1,typed.2.2,?_⟩
  intro disk ok s cache loc
  refine ⟨fun _ _ _ _ => selected wire typed.2.1 typed.2.2 prior ok loc,?_⟩
  intro initial other
  have size : d.tx.signature.length = 64 := by rw [prior.1.1.1.sig];exact wire.valid.1
  obtain ⟨m,f,a,sigp,wp,load,empty,x,c,away,verify,normal,bare,single⟩ :=
    Fresh.fresh ok.old.bind loc initial other size wire.valid.2.2
  exact ⟨m,f,a,sigp,wp,load,empty,x,c,away,verify,normal,bare,single,
    selected wire typed.2.1 typed.2.2 prior ok loc x c⟩

#print axioms reads
#print axioms moved
#print axioms selected
#print axioms admission
end
end Fastpq.Security.CarriedNative
