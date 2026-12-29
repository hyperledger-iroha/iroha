import FastpqEffectWire
import FastpqPlanPayment

/-! For a selected ordinary transfer, compare the amount field inside
the signed executable with the amount inside the archived effect body.
The handler first relates the two integer quantities. Canonical decimal
encoding then fixes the original scale, signed width and mantissa. -/
namespace Fastpq.Security.SignedAmount
open NoritoProof (Bytes)
open TransferWire (splitField untriple)
open FundedOrigin (Choice)
open FundedTape (Effect Tape Limits)
open PlanPayment (Record Generated)
open IteratorExecution (Request)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 1800000
set_option maxRecDepth 16384
noncomputable section

/-- Projection from the canonical payload's fourth field, the singleton
executable. The middle transfer field contains the original decimal bytes. -/
def payload (raw : Bytes) : Option Bytes := do
  let fields ← CompactFields.read 9 raw
  let exe ← fields[3]?
  let instr := TransferWire.readExecutable exe
  let box := TransferWire.readInstruction instr
  return (untriple (TransferWire.readBox box)).2.1

/-- Project the transfer quantity directly after the two balance fields.
The outer wire readers establish canonicality of both inputs. -/
def archived (raw : Bytes) : Option Bytes :=
  let kind := (untriple (splitField raw).2).2.2
  let (tag,bs) := EffectWire.untag kind
  if tag = 0 then some (splitField (splitField (splitField bs).2).2).1 else none

theorem payload_eq {raw x} (pass : PayloadWire.parse raw = some x)
    (small : raw.length < 2^64) :
    payload raw = some (TransferWire.decimal x.call.amount) := by
  have read := (PayloadWire.fields pass small).1
  have get : (PayloadWire.parts x)[3]? = some (TransferWire.encode x.call) := rfl
  simp only [payload,read,get,Option.bind_eq_bind,Option.bind_some,TransferWire.encode,
    TransferWire.read_executable,TransferWire.read_instruction,TransferWire.read_box,
    TransferWire.transfer,TransferWire.untriple_eq,Option.pure_def]

theorem archived_eq {e : Effect} {i l j r v} (op : e.op = .transfer i l j r v) :
    archived (EffectWire.body e) = some (EffectQuantity.body e.op.values.amount) := by
  simp only [archived,EffectWire.body,TransferWire.split_append,TransferWire.untriple_eq,
    EffectWire.untag_eq,op,FundedTape.Op.rank,EffectWire.payload,EffectWire.quantities,
    FundedTape.Op.values,↓reduceIte]

variable {q : Request} {t : Tape} {lim : Limits} {b : Choice} {r : Record}
  {w : Iroha.Isi.Asset.Numeric.W} {d : Evidence}

theorem amount {c} (made : Generated q c w r) : r.plan.amount = r.message.call.amount.units := by
  obtain ⟨_,_,_,_,prep,_⟩ := (TransferBridge.inspect_ok ..).mp made.handler
  obtain ⟨_,_,_,_,_,_,_,_,_,finish⟩ := prep
  exact (Iroha.Isi.Asset.Numeric.prepared_endpoints finish).2.2

theorem numerical (made : Generated q (b.census q t lim) w r)
    (fields : PlanPayment.input r.message r.plan = b.input)
    (checked : FundedBinding.Checked q t lim b) :
    b.effect.op.values.amount.raw = r.message.call.amount.units := by
  obtain ⟨tok,l,right,v,op,_,source⟩ := checked.transfer
  have eq : r.plan.amount = v.amount.raw :=
    congrArg FundedStatement.Input.quantity (fields.trans source)
  rw [op]
  exact eq.symm.trans (amount made)

theorem exact_bytes (made : Generated q (b.census q t lim) w r)
    (fields : PlanPayment.input r.message r.plan = b.input)
    (checked : FundedBinding.Checked q t lim b) :
    EffectQuantity.body b.effect.op.values.amount = TransferWire.decimal r.message.call.amount := by
  obtain ⟨_,_,parse⟩ := Option.bind_eq_some_iff.mp made.wire
  have ok := checked.inputs _ (List.mem_of_getElem? checked.effect)
  exact EffectQuantity.compatible (EffectWire.valid ok).1
    (PayloadWire.parse_iff.mp parse).2.1.2.2.1.2.2.1 (numerical made fields checked)

structure Bound (q : Request) (b : Choice) (r : Record) (d : Evidence) : Prop where
  ordinal : b.effect.ordinal = q.ctx.ordinal
  wire : ∃ e, SignedWire.decode q.signedBytes = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key
  encoded : d.tx.payloadBytes = PayloadWire.encode r.message
  action : d.action = TransferWire.project r.message.call
  quantity : d.action.quantity = b.effect.op.values.amount.raw
  canonical : EffectQuantity.body b.effect.op.values.amount = TransferWire.decimal r.message.call.amount
  signed : payload d.tx.payloadBytes = some (TransferWire.decimal r.message.call.amount)
  stored : archived (EffectWire.body b.effect) = payload d.tx.payloadBytes

theorem bound (made : Generated q (b.census q t lim) w r)
    (fields : PlanPayment.input r.message r.plan = b.input)
    (checked : FundedBinding.Checked q t lim b)
    (observed : FundedSelection.Observed (PlanPayment.request q (b.census q t lim) r) d) :
    Bound q b r d := by
  obtain ⟨env,wire,parse⟩ := Option.bind_eq_some_iff.mp made.wire
  have message : PaymentInput.extract q.signedBytes = some d.tx := observed.signed
  obtain ⟨other,decode,tail⟩ := Option.bind_eq_some_iff.mp message
  cases Option.some.inj (wire.symm.trans decode)
  obtain ⟨p,_,tx⟩ := Option.bind_eq_some_iff.mp tail
  have signed := Option.some.inj tx
  have bytes : d.tx.payloadBytes = env.payload := congrArg TransactionAuth.Signed.payloadBytes signed.symm
  have sig : d.tx.signature = env.signature := congrArg TransactionAuth.Signed.signature signed.symm
  have key : d.tx.witness = .ed25519 env.key := congrArg TransactionAuth.Signed.witness signed.symm
  have amountBytes := exact_bytes made fields checked
  have signedField := (congrArg payload bytes).trans
    (payload_eq parse (SignedWire.decode_iff.mp wire).1.2.1)
  obtain ⟨_,_,_,_,op,_⟩ := checked.transfer
  have position := (FundedTape.selected checked.full checked.effect).1
  exact ⟨UInt32.toNat_inj.mp position,⟨env,wire,bytes,sig,key⟩,
    bytes.trans (PayloadWire.parse_iff.mp parse).2.2,
    (FundedSelection.decoded observed made.wire).2,
    (PlanPayment.same_call made observed).2.2.2.trans (numerical made fields checked).symm,
    amountBytes,signedField,(archived_eq op).trans ((congrArg some amountBytes).trans signedField.symm)⟩

end
end Fastpq.Security.SignedAmount
