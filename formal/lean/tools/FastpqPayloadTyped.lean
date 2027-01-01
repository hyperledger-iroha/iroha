import FastpqPayloadWrite
import FastpqDeployWirePorts

/-! Compute the raw digest from the nine fields of the executor's
record. No part of the signed envelope is an input to this writer.
The ledger relation identifies the resulting byte stream with the
submitted payload and the amount used by both postings. -/
namespace Fastpq.Security.PayloadStream
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignedWire (Envelope)
open DeployFlow
open DeployWire (Ledger slice)
open IteratorExecution (Request)
open DeployLedgerExecution (Result)
open AuthenticatedExecution (Evidence)
open LedgerRows (Columns)
open FieldRealization (Base Extension)
set_option maxHeartbeats 1300000
set_option maxRecDepth 16000

def children (x : PayloadWire.Fields) (schedule : Cuts) :=
  plan schedule 0 (PayloadWire.parts x)

def compute (x : PayloadWire.Fields) (schedule : Cuts) :=
  finish (children x schedule)

theorem nine (x : PayloadWire.Fields) (schedule : Cuts) :
    (children x schedule).length = 9 := rfl

/-- Field boundaries vary with the typed contents. This also identifies
the byte at each payload offset for every possible cut schedule. -/
structure Produced (raw : Bytes) (e : Envelope) (x : PayloadWire.Fields)
    (schedule : Cuts) : Prop where
  count : (children x schedule).length = 9
  output : ∃ ws, send (children x schedule) = .ok ws ∧
    ws.flatten = slice raw e.payload.length ∧
    (∀ i, i < e.payload.length →
      raw[DeployWire.offset e.payload.length+i]? = ws.flatten[i]?) ∧
    ∀ i, (stream (ws.take i)).1 = (ws.take i).flatten.length
  result : compute x schedule = .ok (e.payload.length,Digest.original raw e.payload.length)

variable {v : Verifier.Profile Base Extension} {q : Request} {z : Result} {d : Evidence}
  {cols : Columns} {e : Envelope}

theorem produced (form : DeployWire.Layout q.signedBytes e)
    (ledger : Ledger v q z d cols (slice q.signedBytes e.payload.length)) (schedule : Cuts) :
    Produced q.signedBytes e z.recd.message schedule := by
  have same := ledger.encoded.trans form.payload
  have fit : (CompactFields.pack (PayloadWire.parts z.recd.message)).length < 2^64 := by
    change (PayloadWire.encode _).length < _
    rw [same]
    exact form.valid.2.1
  have run := framed schedule _ fit
  change compute z.recd.message schedule = .ok ((PayloadWire.encode z.recd.message).length,
    HashWriter.oneShot PaymentDigest.payment (PayloadWire.encode z.recd.message)) at run
  rw [ledger.encoded] at run
  have done : compute z.recd.message schedule =
      .ok (e.payload.length,Digest.original q.signedBytes e.payload.length) := by
    rw [run,show (slice q.signedBytes e.payload.length).length = e.payload.length from
      congrArg List.length form.payload]
    rfl
  refine ⟨nine _ _,?_,done⟩
  unfold compute finish at done
  cases sent : send (children z.recd.message schedule) with
  | error err => rw [sent] at done;contradiction
  | ok ws =>
    have source : ∀ i bs, (plan schedule i bs).map (fun c => c.writes.flatten) = bs := by
      intro i bs
      induction bs generalizing i with
      | nil => rfl
      | cons b bs ih => simp only [plan,List.map_cons,measuredChild,joined,ih]
    have eq := (emitted sent).1
    rw [children,source] at eq
    have payload := eq.trans ledger.encoded
    refine ⟨ws,rfl,payload,?_,fun i => (prefixes ws (by rw [eq];exact fit) i).1⟩
    intro i lt
    rw [payload,form.payload]
    exact form.body i lt

#print axioms nine
#print axioms produced
end Fastpq.Security.PayloadStream
