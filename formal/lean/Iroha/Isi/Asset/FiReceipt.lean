import Iroha.Isi.Asset.FiOfframp

/-! Callback inside the prepared FI movement, before the principal write. The current
transcript index includes previously applied entries and pending entries for this same call.
The scoped callback exposes its precise table update and the no-replacement property. -/
namespace Iroha.Isi.Asset.Fi

structure Occurrence where
  call : Nat
  source : AssetKey
  destination : AssetKey
  amount : Nat

def transcriptIndex (s : Observation) (call : Nat) :=
  s.appliedTranscripts call + (s.pendingCalls.filter (· == call)).length

/-- The capture is taken before movement preparation; height, time, call identity and occurrence
index come from the overlay inside the callback. Hashes calculated during admission are retained. -/
structure Admitted where
  data : Capture
  policyHash : Nat
  instructionHash : Nat

def retained (c : Capture) (s : Observation) : Admitted :=
  ⟨c,(s.policyHash c.policy).getD 0,(s.instructionHash c.i).getD 0⟩

def makeReceipt (v : Admitted) (o : Occurrence) (s : Observation) : Receipt :=
  let c := v.data
  {incarnation := c.incarnation, network := s.network, call := o.call,
   instructionHash := v.instructionHash, i := c.i, authority := c.authority,
   controller := c.controller, fi := c.fi, att := c.att, link := c.link,
   uid := c.policy.uid, policyRev := c.policy.rev, policyHash := v.policyHash,
   height := s.height, time := s.time, idx := transcriptIndex s o.call}

def captureChecks (v : Admitted) (o : Occurrence) (w : World Observation) : Checks :=
  let s := w.fam
  let c := v.data
  let r := makeReceipt v o s
  [(o.source.account == c.i.wallet && o.destination.account == c.link.fi &&
     o.source.definition == c.i.asset && o.amount == c.i.amount,.policy),
   (r.idx ≤ s.wordMax && r.idx < 2^64,.policy),
   (r.fields,.policy),
   (s.instructionHash r.i == some r.instructionHash &&
     r.controller.all (fun f => s.subjectForAddress f.address == f.subject),.policy),
   ((s.receipts r.key).isNone,.policy),
   (fits (s.receiptSize r) s.ceiling,.policy)]

def writeReceipt (c : Admitted) (o : Occurrence) (s : Observation) : Observation :=
  let r := makeReceipt c o s
  {s with receipts := update s.receipts r.key (some (writeRow s.receiptSize r))}

def insertReceipt (c : Admitted) (o : Occurrence) := install (captureChecks c o) (writeReceipt c o)

theorem insertReceipt_ok (c o) (w w' : World Observation) :
    (insertReceipt c o).run w = .ok ((),w') ↔ passed (captureChecks c o w) = true ∧
      w' = {w with fam := writeReceipt c o w.fam} := install_ok _ _ _ _

theorem insertReceipt_within (c o) : (insertReceipt c o).Within Effects.tables := install_within _ _

theorem insertReceipt_immutable {v o w w'} (h : (insertReceipt v o).run w = .ok ((),w'))
    {k old} (already : w.fam.receipts k = some old) : w'.fam.receipts k = some old := by
  obtain ⟨g,rfl⟩ := (insertReceipt_ok _ _ _ _).1 h
  by_cases same : k = (makeReceipt v o w.fam).key
  · subst k
    simp [passed,captureChecks,already] at g
  · simpa [writeReceipt,update,same] using already

theorem insertReceipt_original {v o w w'} (h : (insertReceipt v o).run w = .ok ((),w')) :
    let r := makeReceipt v o w.fam
    w.fam.receipts r.key = none ∧ value (w'.fam.receipts r.key) = some r ∧
      r.idx = w.fam.appliedTranscripts o.call + (w.fam.pendingCalls.filter (· == o.call)).length := by
  obtain ⟨g,rfl⟩ := (insertReceipt_ok _ _ _ _).1 h
  simp [passed,captureChecks] at g
  exact ⟨by grind,by simp [writeReceipt,update,value,writeRow],rfl⟩

/-- The source-owned FI call enters the common transfer program with this exact leg. The
callback belongs inside the prepared occurrence, after prior fee transcripts are flushed and
before the principal applies. FiTransfer instantiates the common numeric movement and reads its occurrence index
from the shared transcript overlay. -/
structure Leg where
  authority : AccountId
  source : AssetKey
  destination : AssetKey
  quantity : Nat
  /-- Canonical typed-purpose preimage inputs together with the fixed linked-FI native tag. -/
  purpose : Offramp × Link × AccountId

def legOf (c : Capture) : Leg :=
  ⟨c.authority,⟨c.i.wallet,c.i.asset,.global⟩,⟨c.link.fi,c.i.asset,.global⟩,
    c.i.amount,(c.i,c.link,c.authority)⟩

end Iroha.Isi.Asset.Fi
