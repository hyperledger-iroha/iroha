import FastpqAuthoritySuccess
import FastpqAuthorityFresh
import FastpqAuthoritySlot

/-! Attach the ordinary entry to the same ledger and wire record as the
writer proof. The initial input still requires the signature descriptor
and bytes. Witness binding is an open response. The parser output and
the returned descriptor are no longer inputs to ordinary admission. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open DeployService (Locations)
open AuthenticatedExecution (Evidence)
open SignedWire (Envelope)
set_option maxHeartbeats 1250000
set_option maxRecDepth 22000
noncomputable section

def Projected (raw : Bytes) (e : Envelope) (fields : PayloadWire.Fields)
    (disk : Stack) (s cache f : Nat) (a : CPU) (sigp tx : UInt64) : Prop :=
  let post := fun z kp => PayloadNative.Projected raw e fields disk s cache f z kp sigp tx
  Run disk s cache f a sigp tx e.key e.signature post ∧
  Success disk s cache f a sigp tx e.key e.signature post

def Linked (raw : Bytes) (d : Evidence) (e : Envelope) (fields : PayloadWire.Fields) : Prop :=
  PayloadNative.Linked raw d e fields ∧
  ∀ disk, Checked disk → ∀ s cache, Locations s cache →
    (∀ f a sigp tx, Initial disk s cache f a sigp tx d.tx.signature →
      Projected raw e fields disk s cache f a sigp tx) ∧
    ∀ initial other, ∃ (m : Stack) (f : Nat) (a : CPU) (sigp tx : UInt64),
      DeployVerify.load DeployMach.fileSize disk s initial
        (DeployService.resolver s cache (Slot.fallback disk s cache other)) = some m ∧
      (∀ i, f-512 ≤ i → i < f+1056 → a.mem i = m i) ∧
      Initial disk s cache f a sigp tx e.signature ∧
      Projected raw e fields disk s cache f a sigp tx

theorem linked {raw : Bytes} {d : Evidence} {e : Envelope} {fields : PayloadWire.Fields}
    (decoded : SignedWire.decode raw = some e) (prior : PayloadNative.Linked raw d e fields) :
    Linked raw d e fields := by
  have form := DeployWire.layout decoded
  refine ⟨prior,?_⟩
  intro disk ok s cache loc
  have ordinary := (prior.2.2 disk ok.prior s cache loc).1
  have all (f : Nat) (a : CPU) (sigp tx : UInt64)
      (x : Initial disk s cache f a sigp tx e.signature) :
      Projected raw e fields disk s cache f a sigp tx := by
    let post := fun z kp => PayloadNative.Projected raw e fields disk s cache f z kp sigp tx
    have next (z : CPU) (kp : UInt64)
        (start : PayloadNative.Start disk s cache f z kp sigp tx e.key e.signature) :
        post z kp := by
      apply ordinary f z kp sigp tx e.key prior.1.key
      rw [prior.1.sig]
      exact start
    have exec := run ok loc x next
    exact ⟨exec,success x form.valid.2.2 exec⟩
  constructor
  · intro f a sigp tx x
    rw [prior.1.sig] at x
    exact all _ _ _ _ x
  · intro initial other
    obtain ⟨m,load,slot⟩ := Slot.placed ok.bind loc initial other
    obtain ⟨f,a,sigp,tx,x,empty⟩ :=
      freshBelow ok.prior.base loc initial _ load slot form.valid.1
    exact ⟨m,f,a,sigp,tx,load,empty,x,all _ _ _ _ x⟩

#print axioms linked
end
end Fastpq.Security.AuthorityNative
