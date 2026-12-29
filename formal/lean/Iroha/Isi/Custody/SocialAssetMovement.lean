import Iroha.Isi.Custody.Joined
import Iroha.Isi.Custody.EscrowNumericIdentity
import Iroha.Isi.Custody.Social

/-! Embedded social debits use existing-account admission and normal issuer controls. Sends
have User source policy. Retained rewards/refunds have Payment UID activity but do not call
record_payment. All three retain the typed transcript when a call hash is absent. -/
namespace Iroha.Isi.Custody.Social.AssetMovement
open Iroha.Isi.Asset

inductive Kind where
  | send | reward | escrow
  deriving DecidableEq

inductive Binding where
  | send (digest : Nat)
  | payout (digest : Nat) (dst : AssetKey) (amount : Nat)

def bound (kind : Kind) (d : Nat) (dst : AssetKey) (q : Nat) : Binding :=
  if kind = .send then .send d else .payout d dst q

/-- Encodings commit the binding digest (send) or the digest, recipient and amount (payout).
The direct-execution identity, actual typed purpose, authority and canonical resolved leg
enter the domain-separated hash when no call hash exists. -/
structure Encoding where
  binding : Binding → Option (List UInt8)
  codec : EscrowNumeric.Codec

def outer (kind : Kind) (w : Numeric.W) (auth : AccountId) (src : AssetKey) : Except Err AssetKey := do
  Asset.check (w.fam.custody.bonds src.definition).isNone
  let s ← Routing.resolve w.fam.routing w.ledger src
  if kind = .send then Asset.check (Numeric.sourceAuthority w auth s) .unauthorized
  return s

/-- Retained social source-policy branches skip recordPayment, retaining both settlements and
the ordinary UID, reserve, control, index, retail DAY and balance writes. -/
def consume (kind : Kind) (p : Numeric.Plan) : Prog Numeric.State Unit :=
  if kind = .send then Numeric.applyPlan p false else do
    let _ ← Numeric.read (fun w => Numeric.current w p)
    Numeric.settle p.source
    Numeric.settle p.destination
    Numeric.principal p
    Numeric.persistPlan p

def Kind.tag : Kind → String
  | .send => "social-send"
  | .reward => "social-reward"
  | .escrow => "social-escrow"

def identity (enc : Encoding) (kind : Kind) (bytes : List UInt8) (auth : AccountId)
    (w : Numeric.W) (p : Numeric.Plan) : Except Err Nat :=
  EscrowNumeric.callIdentity ⟨enc.codec,bytes⟩ kind.tag auth [(p.source,p.destination,p.amount)] w

def transfer (enc : Encoding) (kind : Kind) (digest : Nat) (auth : AccountId) (src dst : AssetKey)
    (q : Nat) : Prog Numeric.State Unit := do
  let bytes ← expect (enc.binding (bound kind digest dst q)) .malformed
  let _ ← Numeric.read fun w => outer kind w auth src
  let p ← Numeric.prepare auth src dst q (kind == .send) (Numeric.existing dst.account) .payment none
  let hash ← Numeric.read fun w => identity enc kind bytes auth w p
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens auth hash [p.toTranscript] (consume kind p)

def Moved (enc : Encoding) (kind : Kind) (digest : Nat) (auth : AccountId) (src dst : AssetKey)
    (q : Nat) (w v : Numeric.W) : Prop :=
  ∃ bytes resolved p m hash, enc.binding (bound kind digest dst q) = some bytes ∧ outer kind w auth src = .ok resolved ∧
    Numeric.Prepared auth src dst q (kind == .send) (Numeric.existing dst.account) .payment none w p m ∧
    identity enc kind bytes auth m p = .ok hash ∧
    Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens auth hash [p.toTranscript] (consume kind p) m () v

theorem transfer_ok {enc kind d a src dst q w v} {u : Unit} :
    (transfer enc kind d a src dst q).run w = .ok (u,v) ↔ Moved enc kind d a src dst q w v := by
  cases u
  isi_ok [transfer, Moved, Numeric.read_ok, Numeric.prepare_ok, Transcript.wrap_ok]

theorem persist_within (p : Numeric.Plan) : (Numeric.persistPlan p).Within Effects.transfers := by
  unfold Numeric.persistPlan
  cases p.controlAfter <;> cases p.retail <;>
    first | exact Prog.Within.bind (Prog.Within.pure _) (fun _ => Prog.Within.pure _)
          | exact Prog.Within.bind (Prog.Within.pure _) (fun _ => Numeric.mutate_within _ rfl _)
          | exact Prog.Within.bind (Numeric.updateControl_within _ rfl rfl _ _) (fun _ => Prog.Within.pure _)
          | exact Prog.Within.bind (Numeric.updateControl_within _ rfl rfl _ _) (fun _ => Numeric.mutate_within _ rfl _)

theorem consume_within (k p) : (consume k p).Within Effects.transfers := by
  unfold consume
  split
  · exact Numeric.effects_apply _ rfl rfl _ _
  · effects [Numeric.read_within, Numeric.settle_within Effects.transfers rfl rfl,
      Numeric.principal_within Effects.transfers rfl rfl, persist_within]

theorem transfer_within (enc k d a src dst q) :
    (transfer enc k d a src dst q).Within Effects.transfers := by
  have prep := Numeric.prepare_within Effects.transfers rfl rfl a src dst q (k == .send) (Numeric.existing dst.account)
    .payment none (Numeric.read_within Effects.transfers _)
  unfold transfer
  effects [prep, Numeric.read_within, Transcript.wrap_within _ _ _ _ _ _ Effects.transfers rfl (consume_within ..)]

end Iroha.Isi.Custody.Social.AssetMovement
