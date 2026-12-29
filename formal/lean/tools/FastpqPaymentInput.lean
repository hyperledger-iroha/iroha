import FastpqDigest
import FastpqSignatureInput

/-! Recover the signed transaction and the transfer from the same byte
string as the prepared block slot. The ledger supplies its state, capture
and archive. It does not supply a parsed transaction or the signature
verification result. -/
namespace Fastpq.Security.PaymentInput
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open TransactionAuth (Signed Transfer external)
set_option maxHeartbeats 1500000
set_option maxRecDepth 16384

structure Context where
  origin : BlockReader.Context
  text : Payment.Text
  env : TransactionAuth.Environment
  block : CapturedWire.Block
  capture : CapturedWire.Capture
  archive : CapturedArchive.Archive EffectSelection.Record
  codec : SourceManifest.Codec
  selection : EffectSelection.Origin
  index : Nat
  ordinal : UInt32
  request : TransferAdmission.Request

def extract (raw : Bytes) : Option Signed := do
  let e ← SignedWire.decode raw
  let p ← PayloadWire.decode e.payload
  return ⟨p,e.payload,.ed25519 e.key,e.signature,none⟩

def action (tx : Signed) : Option Transfer :=
  match tx.payload.instructions with
  | [.transfer a] => some a
  | _ => none

theorem action_iff (tx : Signed) (a : Transfer) :
    action tx = some a ↔ tx.payload.instructions = [.transfer a] := by
  constructor
  · intro ok
    unfold action at ok
    split at ok
    · cases ok; assumption
    · cases ok
  · intro h; rw [action,h]

def evidence (c : Context) (tx : Signed) (a : Transfer) : Evidence :=
  PaymentDigest.install (SignatureInput.install
    ⟨c.env,tx,a,c.block,c.capture,c.archive,c.codec,c.selection,c.index,c.ordinal⟩)

def recover (c : Context) (raw : Bytes) : Option Evidence := do
  let tx ← extract raw
  let a ← action tx
  return evidence c tx a

theorem recovered {c raw d} (ok : recover c raw = some d) :
    extract raw = some d.tx ∧ d.tx.payload.instructions = [.transfer d.action] ∧
    d = evidence c d.tx d.action := by
  obtain ⟨tx,wire,more⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨a,ins,fin⟩ := Option.bind_eq_some_iff.mp more
  cases fin
  exact ⟨wire,(action_iff ..).mp ins,rfl⟩

noncomputable section

def checks (c : Context) (raw : Bytes) (d : Evidence) (s : StatementBinding.Source) :=
  let ctx := BlockReader.specialize c.origin
  let row := PaymentOrigin.specialize ctx d
  BlockReader.binding c.origin d && PaymentOrigin.check ctx raw d &&
  AuthenticatedExecution.gate (Payment.specialize raw row) c.request s &&
  d.tx.payload.metadata.all (Payment.accepts c.text) && FundedPayment.link ctx.funded row c.request &&
  decide (ValidationFee.admit ctx.funded.fees d.tx = .accepted)

def admit (c : Context) (raw : Bytes) (s : StatementBinding.Source) :=
  (recover c raw).bind fun d => if checks c raw d s then some d else none

theorem exact_gate (c : Context) (raw : Bytes) (s : StatementBinding.Source) (d : Evidence) :
    admit c raw s = some d ↔ recover c raw = some d ∧
      BlockReader.admitted c.origin c.text raw d c.request s := by
  have stage : admit c raw s = some d ↔ recover c raw = some d ∧ checks c raw d s = true := by
    rw [admit,Option.bind_eq_some_iff]
    constructor
    · rintro ⟨u,get,yes⟩
      split at yes
      · cases yes; exact ⟨get,by assumption⟩
      · cases yes
    · rintro ⟨get,yes⟩
      exact ⟨d,get,by simp only [yes,↓reduceIte]⟩
  rw [stage]
  apply and_congr_right
  intro step
  have wire : SignedWire.read (Payment.specialize raw
      (PaymentOrigin.specialize (BlockReader.specialize c.origin) d)).env raw = some d.tx :=
    (recovered step).1
  simp only [checks,Bool.and_eq_true,decide_eq_true_eq,BlockReader.admitted,
    PaymentOrigin.admitted,FundedPayment.admitted,Payment.admitted,SignedWire.admitted,
    wire,show (Payment.specialize raw
      (PaymentOrigin.specialize (BlockReader.specialize c.origin) d)).tx = d.tx from rfl,
    true_and,and_assoc]
  rfl

/-- A single wire supplies the authority key, the signed bytes, and
the transfer. The entry digest covers the External discriminant too. -/
def Authenticated (c : Context) (raw : Bytes) (d : Evidence) :=
  ∃ e, SignedWire.decode raw = some e ∧
    d.tx.payloadBytes = e.payload ∧ d.tx.signature = e.signature ∧
    d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    SignatureInput.ValidSignature e.key (HashWriter.new PaymentDigest.payment e.payload)
      e.signature ∧
    HashWriter.new PaymentDigest.payment (external e.payload) = c.selection.tape.entry.hash ∧
    d.tx.payload.instructions = [.transfer d.action] ∧
    TransactionAuth.actorId d.tx.payload.authority = c.request.actor ∧
    c.selection.tape.effects[c.ordinal.toNat]? =
      some (EffectSelection.expected c.selection c.ordinal c.request)

theorem authenticated {c raw s d} (ok : admit c raw s = some d) : Authenticated c raw d := by
  obtain ⟨recov,g⟩ := (exact_gate ..).mp ok
  let z := Payment.specialize raw (PaymentOrigin.specialize (BlockReader.specialize c.origin) d)
  have signed : SignedWire.admitted raw z c.request s := g.2.2.1.1
  have prep := (Bool.and_eq_true ..).mp signed.2
  obtain ⟨e,valid,bytes,_,p,w,sig,_⟩ := SignedWire.read_iff.mp signed.1
  obtain ⟨key,k,_,id,verified,_,_,_,actor,ins,entry,_,effect⟩ :=
    AuthenticatedExecution.authenticated prep.1
  rewrite [w] at k
  obtain rfl := TransactionAuth.Witness.ed25519.inj k
  rewrite [p,sig] at verified
  rewrite [p] at entry
  obtain ⟨tx,_,tail⟩ := Option.bind_eq_some_iff.mp recov
  obtain ⟨a,_,fin⟩ := Option.bind_eq_some_iff.mp tail
  cases fin
  exact ⟨e,SignedWire.decode_iff.mpr ⟨valid,bytes⟩,p,sig,w,
    (PaymentDigest.identity_eq e.key valid.2.2).symm.trans id,SignatureInput.verify_iff.mp verified,
    entry,ins,actor,effect⟩

theorem rejects {c raw s} (bad : ∀ d, ¬Authenticated c raw d) :
    admit c raw s = none := by
  cases h : admit c raw s with
  | none => rfl
  | some d => exact (bad d (authenticated h)).elim

open FieldRealization FixedAirInputs

theorem every_witness {c raw s d} {v : Verifier.Profile Base Extension}
    {prog : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet} {cols}
    (ok : admit c raw s = some d)
    (w : LedgerRows.Witness v prog sheet s.fixed.statement cols) :
    Authenticated c raw d ∧ BlockReader.Corresponds c.origin c.text raw d c.request v prog sheet s cols :=
  ⟨authenticated ok,BlockReader.every_witness.mp ⟨((exact_gate ..).mp ok).2,w⟩⟩

end
end Fastpq.Security.PaymentInput
