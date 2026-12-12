import Iroha.Isi.SorafsPin.Common

/-!
# Governed signer-custody control

The shared control journal of the final-promotion receipt and account custodies
(`query::signer_custody_history`, `sorafs_manifest::signer::{custody, custody_control}`): governed
policy generations, enrollment of one attested record, revocation, and ordinary use. Record hashes,
attestations and canonical encodings are opaque; every generation, sequence, anchor, time, revocation
and capacity rule is concrete.
-/

namespace Iroha.Isi.SorafsPin.Control

structure Binding where
  /-- Chain, network, role and purpose (with its deployment). -/
  scope : Nat
  key : Nat
  keyRev : Nat
  handle : Nat
  polRev : Nat
  polDigest : Nat
  /-- Remaining signing identity fields. -/
  other : Nat
  deriving DecidableEq

structure Policy where
  binding : Binding
  attKey : Nat
  attKeyRev : Nat
  attPolRev : Nat
  attPolDigest : Nat
  attOther : Nat
  activeFrom : Nat
  activeUntil : Nat
  maxValidity : Nat
  maxAnchorAge : Nat
  /-- `SignerCustodyPolicyV1::validate`. -/
  ok : Bool
  deriving DecidableEq

structure Anchor where
  height : Nat
  hash : Nat
  digest : Nat
  deriving DecidableEq

def Anchor.valid (a : Anchor) : Bool :=
  decide (a.height ≠ 0) && decide (a.hash ≠ 0) && decide (a.digest ≠ 0)

structure Head where
  record : Nat
  seq : Nat
  anchor : Anchor
  keyRev : Nat
  polRev : Nat
  polDigest : Nat
  deriving DecidableEq

structure Ctl where
  policy : Policy
  nextSeq : Nat
  pred : Nat
  head : Option Head
  signerRevoked : Bool
  attesterRevoked : Bool
  deriving DecidableEq

/-- `SignerCustodyControlStateV1::validate`. -/
def Ctl.valid (c : Ctl) : Bool :=
  c.policy.ok && decide (c.nextSeq ≠ 0) && (decide (c.nextSeq = 1) == decide (c.pred = 0)) &&
  c.head.all (fun h => decide (h.seq + 1 = c.nextSeq) && h.record == c.pred && h.anchor.valid &&
    h.keyRev == c.policy.binding.keyRev && h.polRev == c.policy.binding.polRev &&
    h.polDigest == c.policy.binding.polDigest)

/-- `key_generation_advanced`: `none` refuses, otherwise whether the key changed. -/
def generation (oldRev newRev oldKey newKey : Nat) : Option Bool :=
  if newRev < oldRev ∨ (newRev = oldRev ∧ newKey ≠ oldKey) ∨ (oldRev < newRev ∧ newKey = oldKey) then
    none
  else some (decide (oldRev < newRev))

/-- A policy revision went back, or its digest changed without a new revision. -/
def regresses (o p : Policy) : Bool :=
  decide (p.binding.polRev < o.binding.polRev) || decide (p.attPolRev < o.attPolRev) ||
  (p.binding.polRev == o.binding.polRev && p.binding.polDigest != o.binding.polDigest) ||
  (p.attPolRev == o.attPolRev && p.attPolDigest != o.attPolDigest)

/-- The signing identity changed beyond the key rotation without a new policy revision. -/
def signingUnversioned (o p : Policy) (rotated : Bool) : Bool :=
  decide ({ p.binding with
    key := o.binding.key, keyRev := o.binding.keyRev,
    handle := if rotated then o.binding.handle else p.binding.handle } ≠ o.binding) &&
  decide (p.binding.polRev ≤ o.binding.polRev)

/-- The attester authority or its windows changed without a new attester policy revision. -/
def trustUnversioned (o p : Policy) : Bool :=
  (p.attPolRev != o.attPolRev || p.attPolDigest != o.attPolDigest || p.attOther != o.attOther ||
    p.activeFrom != o.activeFrom || p.activeUntil != o.activeUntil ||
    p.maxValidity != o.maxValidity || p.maxAnchorAge != o.maxAnchorAge) &&
  decide (p.attPolRev ≤ o.attPolRev)

/-- `configure_signer_custody_policy_v1`. -/
def configure (cur : Option Ctl) (p : Policy) : Option Ctl :=
  if p.ok = false then none else
  match cur with
  | none => some ⟨p, 1, 0, none, false, false⟩
  | some c =>
    if c.valid = false ∨ p.binding.scope ≠ c.policy.binding.scope ∨ p = c.policy then none else
    match generation c.policy.binding.keyRev p.binding.keyRev c.policy.binding.key p.binding.key,
      generation c.policy.attKeyRev p.attKeyRev c.policy.attKey p.attKey with
    | some sc, some ac =>
      if regresses c.policy p || signingUnversioned c.policy p sc || trustUnversioned c.policy p then
        none
      else some ⟨p, c.nextSeq, c.pred, none, c.signerRevoked && !sc, c.attesterRevoked && !ac⟩
    | _, _ => none

/-- One attested custody record. -/
structure Enrollment where
  /-- Canonical bounded decoding, statement validation and trust identity. -/
  decodes : Bool
  binding : Binding
  seq : Nat
  pred : Nat
  anchor : Anchor
  issued : Nat
  expires : Nat
  /-- Custody record digest. -/
  record : Nat
  /-- The attester's signature verifies. -/
  attested : Bool
  deriving DecidableEq

/-- `validate_freshness` with the anchor observed now. -/
def fresh (e : Enrollment) (p : Policy) (now : Nat) : Bool :=
  decide (now ≠ 0) && decide (e.issued ≤ now) && decide (now < e.expires) &&
  decide (p.activeFrom ≤ e.issued) && decide (e.expires ≤ p.activeUntil) &&
  decide (p.activeFrom ≤ now) && decide (now < p.activeUntil) &&
  decide (e.expires - e.issued ≤ p.maxValidity)

/-- `verify_signer_custody_enrollment_v1`. -/
def enrolls (e : Enrollment) (c : Ctl) (anchor : Anchor) (now : Nat) : Bool :=
  e.decodes && decide (e.binding = c.policy.binding) && !c.signerRevoked && !c.attesterRevoked &&
  anchor.valid && decide (e.anchor = anchor) && decide (c.nextSeq ≠ 0) &&
  (decide (c.nextSeq = 1) == decide (c.pred = 0)) && e.seq == c.nextSeq && e.pred == c.pred &&
  fresh e c.policy now && e.attested

/-- `verify_signer_custody_use_v1` for the active head. -/
def usable (e : Enrollment) (c : Ctl) (h : Head) (anchor : Anchor) (now : Nat) : Bool :=
  e.decodes && decide (e.binding = c.policy.binding) && !c.signerRevoked && !c.attesterRevoked &&
  anchor.valid && h.anchor.valid && decide (e.anchor = h.anchor) &&
  decide (h.anchor.height ≤ anchor.height) &&
  (decide (anchor.height ≠ h.anchor.height) || decide (anchor = h.anchor)) &&
  decide (h.record ≠ 0) && h.record == e.record && decide (h.seq ≠ 0) && h.seq == e.seq &&
  h.keyRev == e.binding.keyRev && h.polRev == e.binding.polRev && h.polDigest == e.binding.polDigest &&
  fresh e c.policy now && e.attested

end Iroha.Isi.SorafsPin.Control
