import FastpqAuthorityLinked
import FastpqAuthorityRoute

/-! The transaction pointer is the word loaded from the checked candidate.
The modeled normal path uses the very same CPU and memory returned by
the dispatcher. Other selections retain their own successor states. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open SignedWire (Envelope)
open DeployService (Locations)
open DeployFlow.Normal
set_option maxHeartbeats 850000
set_option maxRecDepth 20000
noncomputable section

def Selected (raw : Bytes) (e : Envelope) (fields : PayloadWire.Fields) (disk : Stack)
    (s cache f : Nat) (a : CPU) (sigp : UInt64) : Prop :=
  ∃ b, Step.run s a = some b ∧ Step.Selected s a b ∧
    (Step.verify a → Step.direct a →
      let tx := Step.tx a.mem (a.reg 1).toNat
      Initial disk s cache f b sigp tx e.signature ∧
      Projected raw e fields disk s cache f b sigp tx)

theorem selected {raw : Bytes} {d : Evidence} {e : Envelope} {fields : PayloadWire.Fields}
    (h : Linked raw d e fields) {disk : Stack} (ok : Checked disk)
    (code : Step.check disk = true) {s cache f : Nat} (loc : Locations s cache)
    {a : CPU} {sigp : UInt64} (x : Route.Input disk s cache f a sigp d.tx.signature) :
    Selected raw e fields disk s cache f a sigp := by
  obtain ⟨b,go,choice,direct⟩ := Route.entered code x
  refine ⟨b,go,choice,?_⟩
  intro verify normal
  have input := direct verify normal
  have proj := (h.2 disk ok s cache loc).1 f b sigp _ input
  rw [h.1.1.sig] at input
  exact ⟨input,proj⟩

#print axioms selected
end
end Fastpq.Security.AuthorityNative
