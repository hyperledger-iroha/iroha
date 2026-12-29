import FastpqPaymentBill
import FastpqLocatedPayment

/-! Account for the same admitted payment before and after relocating the
provider. Recover the fixed costs from the canonical wire. Once the plan and
payload are fixed, every successful walk charges the same amounts. -/
namespace Fastpq.Security.PaymentAccounting
open NoritoProof (Bytes)
open TransactionFields
open PaymentBill (Plan budget widths compoundBill)
open RecordDebit (Bill applyBill)
open FieldDebit (Tls)
open PaymentWalk (ops)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 1700000
set_option maxRecDepth 16384
noncomputable section

/-- 367 bytes are 178 for the three sequence readers and 138 + 1 + 50
for the non-payload envelope bodies. Prefix bytes are excluded. -/
def cost (plan : Plan) (rawPayload : Bytes) (x : PayloadWire.Fields) : Bill :=
  ⟨146,367 + rawPayload.length + widths (PayloadWire.parts x)⟩ + compoundBill plan x

variable {plan : Plan} {ptr : Nat} {s : Tls} {c : PaymentInput.Context}
    {raw : Bytes} {d : Evidence}

private theorem framing {e : SignedWire.Envelope} {tr : TransactionBodies.Trace Bytes}
    (version : raw = 1::raw.drop 1) (wire : SignedWire.decode raw = some e)
    (walk : TransactionBodies.Realized (ops (budget plan)) (ptr+1) (raw.drop 1) s tr) :
    tr.sig.body.bytes.length = 138 ∧ tr.multi.body.bytes.length = 1 ∧
    tr.wit.body.bytes.length = 50 := by
  obtain ⟨good,bytes⟩ := SignedWire.decode_iff.mp wire
  rw [SignedFields.framing good] at bytes
  have split : CompactFields.read 4 (raw.drop 1) = some (SignedFields.bodies e) := by
    refine CompactFields.read_iff.mpr ⟨rfl,?_,(List.cons.inj (version.symm.trans bytes)).2⟩
    intro b hb
    simp only [SignedFields.bodies,List.mem_cons,List.not_mem_nil,or_false] at hb
    rcases hb with rfl|rfl|rfl|rfl
    · rw [(SignedFields.geometry good.1).2];decide
    · exact good.2.1
    · decide
    · rw [SignedFields.key_size good.2.2];decide
  have same := Option.some.inj (walk.envelope.symm.trans split)
  simp only [SignedFields.bodies,List.cons.injEq] at same
  exact ⟨by rw [same.1,(SignedFields.geometry good.1).2],
    by rw [same.2.2.1];rfl,by rw [same.2.2.2.1,SignedFields.key_size good.2.2]⟩

def after (plan : Plan) (ptr : Nat) (s : Tls) (raw : Bytes) :=
  Runtime.snapshot (signed current (ops (budget plan)) (ptr+1) (raw.drop 1) s).tls.thread.store
    s.active.ids

def Accounted (plan : Plan) (ptr : Nat) (s : Tls) (raw : Bytes) (d : Evidence) :=
  ∃ x, PayloadWire.parse d.tx.payloadBytes = some x ∧ PayloadWire.project x = d.tx.payload ∧
    after plan ptr s raw = (SignatureCharge.balances s).map (applyBill (cost plan d.tx.payloadBytes x))

theorem accounted (bound : PaymentEvidence.Bound (budget plan) ptr s c raw d) :
    Accounted plan ptr s raw d := by
  obtain ⟨tr,x,version,walk,parse,project,pay,_⟩ := bound.trace
  obtain ⟨env,wire,bytes,_⟩ := bound.authenticated.signed
  obtain ⟨sig,multi,key⟩ := framing version wire walk
  have size := (SignedWire.decode_iff.mp wire).1.2.1
  rw [← bytes,← pay] at size
  refine ⟨x,by rw [← pay,parse],project,?_⟩
  unfold after
  rw [PaymentBill.finalStore walk,PaymentBill.typed walk parse size,
    PaymentBill.breakdown,priceEq tr x sig multi key pay]
where
  priceEq (tr : TransactionBodies.Trace Bytes) (x : PayloadWire.Fields)
      (sig : tr.sig.body.bytes.length = 138) (multi : tr.multi.body.bytes.length = 1)
      (key : tr.wit.body.bytes.length = 50) (pay : tr.pay.body.bytes = d.tx.payloadBytes) :
      (⟨146,178 + widths [tr.sig.body.bytes,tr.pay.body.bytes,tr.multi.body.bytes,
        tr.wit.body.bytes] + widths (PayloadWire.parts x)⟩ : Bill) + compoundBill plan x =
      cost plan d.tx.payloadBytes x := by
    unfold cost
    congr 2
    simp only [widths,List.map_cons,List.map_nil,List.sum_cons,List.sum_nil,sig,multi,key,pay]
    omega

theorem measured {payload x} (len : List.length payload = 411)
    (fields : widths (PayloadWire.parts x) = 401) (child : compoundBill plan x = ⟨316,1535⟩) :
    cost plan payload x = ⟨462,2714⟩ := by
  rw [cost,len,fields,child];rfl

theorem located {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    (file : IteratorFixups.File) (prior : IteratorMapping.Process) (links : IteratorFixups.Imports)
    {state}
    (ok : ChargedSelection.execute v p h code f (PaymentChildren.decoder (budget plan) ptr s)
      q calls = some (d,state))
    (checked : IteratorFixups.accepts file = true) :
    ∃ a t moved m, IteratorExecution.Verified v p h code f q calls a t d state ∧
      LocatedPayment.Located v p h code f q (budget plan) ptr s calls file prior links
        a moved t d state (ProcessPlacement.base (ProcessPlacement.pick a.input t 0)) m ∧
      Accounted plan ptr s q.signedBytes d := by
  obtain ⟨a,t,verified,_,_,moved,m,run⟩ :=
    LocatedPayment.charged v p h code f q _ _ _ calls file prior links ok checked
  exact ⟨a,t,moved,m,verified,run,accounted run.payment⟩

end
end Fastpq.Security.PaymentAccounting
