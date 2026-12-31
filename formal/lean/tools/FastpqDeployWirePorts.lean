import FastpqDeploySignedPorts

/-! The envelope at the selected occurrence supplies both the executor
entry and the instruction amount. Keep the original witness columns
together with both transition occurrences, even for a self-transfer. -/
namespace Fastpq.Security.DeployWire
open NoritoProof (Bytes)
open FieldRealization FixedAirInputs
open IteratorExecution (Request)
open DeployLedgerExecution (Result Published Authorized)
open AuthenticatedExecution (Evidence)
open LedgerRows (Columns)
open DeploySignedDeltas (Matched)
open DeploySignedPorts (Port)
set_option maxHeartbeats 1000000
set_option maxRecDepth 16384

/-- Read the instruction decimal from just the payload slice. -/
def quantity (payload : Bytes) : Option Nat :=
  (SignedAmount.payload payload).bind TransferWire.quantity

/-- The hash names the same executor call from preparation through staging.
The signed amount occurs verbatim in the recovered effect. Its numeric value
drives both checked balance equations in Matched, with the pre and post
leaf digests of those very rows at the two committed ports. -/
structure Ledger (v : Verifier.Profile Base Extension) (q : Request) (z : Result)
    (d : Evidence) (cols : Columns) (payload : Bytes) : Prop where
  bytes : d.tx.payloadBytes = payload
  encoded : PayloadWire.encode z.recd.message = payload
  entry : ExecutorEntry.entry payload = z.snapshot.context.2.hash
  executor : ExecutorEntry.Bound z.snapshot.initial.world q.signedBytes z.recd d
    (ExecutorEntry.entry payload)
  memo : ExecutorMemo.Agrees payload (ExecutorEntry.entry payload)
  decimal : SignedAmount.payload payload = some (TransferWire.decimal z.recd.message.call.amount)
  archived : SignedAmount.archived (EffectWire.body z.item) = SignedAmount.payload payload
  postings : ∃ x, DeploySignedDeltas.read q.signedBytes (EffectFrame.payload q.data)
      q.ctx.ordinal.toNat = some x ∧
    quantity payload = some x.quantity ∧ x.quantity = z.item.op.values.amount.raw ∧
    Matched q z d x ∧ Port v cols 0 x.debit ∧ Port v cols 1 x.credit

variable {v : Verifier.Profile Base Extension} {h : StatementVerifier.Program}
    {q : Request} {cost : FundedTape.Limits} {z : Result} {d : Evidence} {cols : Columns}
    {e : SignedWire.Envelope}

/-- Project the first read of the two-leg decoder through any successful
decode of the same bytes. No uniqueness property of a hash is needed. -/
theorem read_amount {raw statement : Bytes} {ordinal : Nat} {x : DeploySignedDeltas.Deltas}
    (decoded : SignedWire.decode raw = some e)
    (read : DeploySignedDeltas.read raw statement ordinal = some x) :
    quantity e.payload = some x.quantity := by
  obtain ⟨amount,found,rest⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨_,_,rest⟩ := Option.bind_eq_some_iff.mp rest
  obtain ⟨_,_,rest⟩ := Option.bind_eq_some_iff.mp rest
  obtain ⟨_,_,eq⟩ := Option.bind_eq_some_iff.mp rest
  cases eq
  rw [DeploySignedDeltas.signedQuantity,decoded,Option.bind_eq_bind,Option.bind_some] at found
  exact found

theorem ledger (pub : Published q cost z d) (auth : Authorized v h q cost z d)
    (ports : DeploySignedPorts.Bound v q z d cols)
    (decoded : SignedWire.decode q.signedBytes = some e) :
    Ledger v q z d cols e.payload := by
  obtain ⟨_,_,_,arch,_,b,_,effect,_,_,_,link,_⟩ := pub
  obtain ⟨env,wire,payload,_⟩ := link.wire
  change SignedWire.decode q.signedBytes = some env at wire
  have same := Option.some.inj (wire.symm.trans decoded)
  subst env
  have bound := auth.2.1
  have entry : ExecutorEntry.entry e.payload = z.snapshot.context.2.hash :=
    (congrArg ExecutorEntry.entry payload.symm).trans bound.digest
  obtain ⟨x,read,matched,left,right⟩ := ports
  refine ⟨payload,link.encoded.symm.trans payload,entry,?_,?_,?_,?_,
    x,read,read_amount decoded read,?_,matched,left,right⟩
  · rw [entry]
    exact bound
  · rw [entry,← payload]
    exact auth.2.2.1
  · rw [← payload]
    exact link.signed
  · rw [← payload]
    exact arch
  · rw [matched.amount,← effect]
    exact link.quantity

#print axioms read_amount
#print axioms ledger
end Fastpq.Security.DeployWire
