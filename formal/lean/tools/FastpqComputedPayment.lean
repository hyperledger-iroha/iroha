import FastpqPaymentRefinement
import FastpqInstructionDebit
import FastpqFeeDebit
import FastpqMetadataDebit

/-! Compact transfer accounting from the submitted bytes. The charged
reader stops at the first failed guard or debit. The proof uses a separate
schedule only to calculate the final balances of a successful execution.
No child receives a measured cost, decision or resulting store. -/
namespace Fastpq.Security.ComputedPayment
open NoritoProof (Bytes)
open PaymentChildren (Budget Compound decoder)
open FieldDebit (Tls)
open TransactionFields
open PaymentWalk (ops)
open FieldRealization FixedAirInputs
open AuthenticatedExecution (Evidence)
open RecordDebit (Bill applyBill)
set_option maxHeartbeats 1500000
set_option maxRecDepth 16384

structure Config where
  bases : PaymentScalars.Bases
  grant : Nat → Bool

def attempts : Compound → Bytes → List CompoundDebit.Debit
  | .instruction => InstructionDebit.attempts
  | .fee => FeeDebit.attempts
  | .metadata => MetadataDebit.attempts

def plan (cfg : Config) : PaymentBill.Plan :=
  ⟨cfg.bases,cfg.grant,attempts,fun k => match k with
    | .instruction => InstructionDebit.valid cfg.bases cfg.grant
    | .fee => FeeDebit.valid cfg.bases cfg.grant
    | .metadata => MetadataDebit.valid cfg.bases cfg.grant⟩

def budget (cfg : Config) : Budget :=
  ⟨cfg.bases,cfg.grant,fun k => match k with
    | .instruction => InstructionDebit.effect cfg.bases cfg.grant
    | .fee => FeeDebit.effect cfg.bases cfg.grant
    | .metadata => MetadataDebit.effect cfg.bases cfg.grant⟩

theorem agree (cfg : Config) :
    PaymentRefinement.Agrees (budget cfg) (PaymentBill.budget (plan cfg)) := by
  refine ⟨rfl,rfl,?_⟩
  intro k ptr bs s t
  have pass (r : Bool × Runtime.Store) (v : Bool) :
      (r.1 && v,r.2) = (true,t) ↔ r = (true,t) ∧ v = true := by
    rcases r with ⟨b,st⟩
    cases b <;> simp [and_comm]
  simp only [PaymentBill.budget,pass]
  cases k
  · exact InstructionDebit.success (ptr := ptr)
  · exact FeeDebit.success (ptr := ptr)
  · exact MetadataDebit.success (ptr := ptr)

variable {cfg : Config} {ptr : Nat} {s : Tls} {raw : Bytes} {d : Evidence}

theorem decision {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table) :
    ChargedSelection.execute v p h code f (decoder (budget cfg) ptr s) q calls =
      ChargedSelection.execute v p h code f (decoder (PaymentBill.budget (plan cfg)) ptr s) q calls :=
  PaymentRefinement.decision v p h code f q calls (agree cfg)

def asBill (c : CompoundDebit.Cost) : Bill := ⟨c.elements,c.bytes⟩

/-- Every term is a function of the authenticated payload. Neither the
allocator nor the available credit is an input to the successful cost. -/
def cost (payload : Bytes) (x : PayloadWire.Fields) : Bill :=
  ⟨146,367 + payload.length + PaymentBill.widths (PayloadWire.parts x)⟩ +
    (asBill (InstructionDebit.price x.call.amount.width x.call.scope.isSome
      (InstructionShape.cost x.call)) +
    asBill ⟨x.fees.limits.length,(x.fees.limits.map FeeDebit.perLimit).sum⟩ +
    asBill (MetadataDebit.price x.entries))

theorem fees {x} (ok : PayloadWire.parse raw = some x) (small : raw.length < 2^64) :
    FeeWire.decode (FeeWire.encode x.fees) = some x.fees := by
  have read := (PayloadWire.fields ok small).1
  have got := (PayloadWire.parse_iff.mp ok).1
  simp only [PayloadWire.inspect,read,PayloadWire.parts] at got
  obtain ⟨_,eq,got⟩ := Option.bind_eq_some_iff.mp got
  obtain rfl := Option.some.inj eq
  obtain ⟨_,_,got⟩ := Option.bind_eq_some_iff.mp got
  obtain ⟨life,_,got⟩ := Option.bind_eq_some_iff.mp got
  cases life with
  | none => contradiction
  | some ttl =>
    obtain ⟨_,_,got⟩ := Option.bind_eq_some_iff.mp got
    obtain ⟨fee,decoded,got⟩ := Option.bind_eq_some_iff.mp got
    obtain ⟨_,_,last⟩ := Option.bind_eq_some_iff.mp got
    have same := congrArg PayloadWire.Fields.fees (Option.some.inj last)
    change fee = x.fees at same
    rw [same] at decoded
    exact decoded

theorem exact_cost {x} (ok : PayloadWire.parse raw = some x) (small : raw.length < 2^64) :
    PaymentAccounting.cost (plan cfg) raw x = cost raw x := by
  have inst := (PayloadWire.parse_iff.mp ok).2.1.2.2.1
  simp only [PaymentAccounting.cost,PaymentBill.compoundBill,PaymentBill.bill,plan,
    attempts,InstructionDebit.charges inst,FeeDebit.charge (fees ok small),
    MetadataDebit.total_typed (MetadataDebit.payload ok small)]
  rfl

def balances (cfg : Config) (ptr : Nat) (s : Tls) (raw : Bytes) :=
  Runtime.snapshot (signed current (ops (budget cfg)) (ptr+1) (raw.drop 1) s).tls.thread.store
    s.active.ids

def Charged (cfg : Config) (ptr : Nat) (s : Tls) (raw : Bytes) (d : Evidence) : Prop :=
  ∃ x, PayloadWire.parse d.tx.payloadBytes = some x ∧ PayloadWire.project x = d.tx.payload ∧
    balances cfg ptr s raw = (SignatureCharge.balances s).map
      (applyBill (cost d.tx.payloadBytes x))

theorem charge (ok : ChargedSelection.Readable (decoder (budget cfg) ptr s) raw)
    {c} (bound : PaymentEvidence.Bound (PaymentBill.budget (plan cfg)) ptr s c raw d) :
    Charged cfg ptr s raw d := by
  obtain ⟨_,read⟩ := ok
  have same := (PaymentRefinement.parsed (agree cfg) read).2
  obtain ⟨x,typed,project,paid⟩ := PaymentAccounting.accounted bound
  obtain ⟨e,wire,bytes,_⟩ := bound.authenticated.signed
  have small := (SignedWire.decode_iff.mp wire).1.2.1
  rw [← bytes] at small
  unfold PaymentAccounting.after at paid
  rw [same,exact_cost typed small] at paid
  exact ⟨x,typed,project,paid⟩

theorem located {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    (file : IteratorFixups.File) (prior : IteratorMapping.Process) (links : IteratorFixups.Imports)
    {state}
    (ok : ChargedSelection.execute v p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state))
    (checked : IteratorFixups.accepts file = true) :
    ∃ a t moved m, IteratorExecution.Verified v p h code f q calls a t d state ∧
      LocatedPayment.Located v p h code f q (budget cfg) ptr s calls file prior links
        a moved t d state (ProcessPlacement.base (ProcessPlacement.pick a.input t 0)) m ∧
      Charged cfg ptr s q.signedBytes d := by
  obtain ⟨a,t,verified,_,_,moved,m,run⟩ :=
    LocatedPayment.charged v p h code f q _ _ _ calls file prior links ok checked
  have read := ((ChargedSelection.exact_gate ..).mp ok).1
  have read' := (PaymentRefinement.readable (agree cfg)).mp read
  have admitted := ChargedSelection.selected v p h code f _ q calls read' verified
  exact ⟨a,t,moved,m,verified,run,charge read (PaymentEvidence.bound admitted)⟩

end Fastpq.Security.ComputedPayment
