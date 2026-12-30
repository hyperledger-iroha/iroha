import Iroha.Isi.Custody.SettlementConsent
import Iroha.Isi.Custody.SettlementPair

/-!
# DvP and PvP authorization and source selection

The two Rust preconditions use the same guards in the same order, with separate whole-intent
hash domains. This module ends where the scoped pair is submitted for ordinary asset admission.
-/

namespace Iroha.Isi.Custody.Settlement

inductive Kind where
  | dvp | pvp
  deriving DecidableEq

structure ProposedLeg where
  sender : AccountId
  recipient : AccountId
  definition : AssetDefId
  amount : Nat
  metadata : Nat

structure Proposal where
  id : BusinessId
  first : ProposedLeg
  second : ProposedLeg
  order : Order
  atomicity : Atomicity
  metadata : Nat

structure Definition where
  restricted : Bool
  /-- Data space label carried by the owning domain, if any. -/
  domainSpaceAlias : Option String

structure DirectHome where
  space : DataSpaceId
  /-- Big-endian numerical value of the native incarnation's fixed-width bytes. -/
  incarnation : BitVec 256

structure Routing where
  definitions : AssetDefId → Option Definition
  directHomes : AssetDefId → Option DirectHome
  incarnations : AssetDefId → Option (BitVec 256)
  spaceCatalog : String → Option DataSpaceId
  ambient : Option DataSpaceId

structure Receipt where
  kind : Kind
  authority : AccountId
  metadata : Nat
  first : Leg
  firstMetadata : Nat
  second : Leg
  secondMetadata : Nat
  order : Order
  height : UInt64
  blockHash : Nat
  executedAt : UInt64

structure BilateralState where
  routes : Routing
  /-- The right branch preserves pre-existing receipts of a different settlement kind. -/
  receipts : BusinessId → Option (Sum Receipt Nat)

def universal : DataSpaceId := ⟨0⟩

/-- All-zero payload (including the hash marker by itself) is reserved. The low bit of the
last byte is the canonical marker. -/
def DirectHome.valid (row : DirectHome) : Bool :=
  row.space != universal && row.incarnation.toNat > 1 && row.incarnation.toNat % 2 == 1

def confinedHome (r : Routing) (d : AssetDefId) (info : Definition) :
    Option (Option DataSpaceId) := do
  if !info.restricted then return none
  match r.directHomes d, info.domainSpaceAlias with
  | some row, domain =>
    if !row.valid || r.incarnations d != some row.incarnation || domain.isSome then none
    else some (some row.space)
  | none, none => none
  | none, some alias =>
    if alias.toLower == "universal" then return none
    return (r.spaceCatalog alias).filter (· != universal)

def Scope.requested : Scope → Option DataSpaceId
  | .global => none
  | .dataspace d => some d

def resolve (r : Routing) (id : AssetKey) (hint : Option DataSpaceId) : Option Scope := do
  let info ← r.definitions id.definition
  let home ← confinedHome r id.definition info
  let req := Scope.requested id.scope
  if let some h := home then
    if req.any (· != h) || hint.any (· != h) || r.ambient.any (· != h) then none
    else return .dataspace h
  else
    let compatible := req.filter (fun d => r.ambient.all (fun a => a == universal || a == d))
    let expected ← if info.restricted then (hint <|> compatible <|> r.ambient).map .dataspace
      else some Scope.global
    if id.scope != .global && id.scope != expected then none else return expected

def authorizedScope (r : Routing) (l : ProposedLeg) (k : AssetKey) : Option Scope := do
  if k.account != l.sender || k.definition != l.definition then none else
    let info ← r.definitions k.definition
    match info.restricted, k.scope with
    | false, .global => resolve r k none
    | true, .dataspace d => resolve r k (some d)
    | _, _ => none

def scopeLeg (l : ProposedLeg) (s : Scope) : Leg :=
  ⟨⟨l.sender, l.definition, s⟩, ⟨l.recipient, l.definition, s⟩, l.amount⟩

structure BilateralEncoding where
  decode : DecodeConsent
  hash : Kind → Proposal → Nat

def Bilateral.prepare (enc : BilateralEncoding) (kind : Kind) (a : AccountId) (p : Proposal) :
    Prog BilateralState (Leg × Leg) := do
  let w ← view
  require (p.id.owner == p.first.sender || p.id.owner == p.second.sender) .policy
  expectNone (w.fam.receipts p.id) .policy
  require (p.first.sender == a) .unauthorized
  require (p.first.recipient == p.second.sender && p.second.recipient == p.first.sender) .policy
  require (p.first.sender != p.first.recipient) .policy
  require (p.first.definition != p.second.definition) .policy
  let k ← expect (selectSource enc.decode w.authz a p.id (enc.hash kind p)
    p.second.sender p.second.definition) .unauthorized
  require (p.first.amount != 0) .policy
  require (p.second.amount != 0) .policy
  require (w.ledger.account p.first.sender) .notFound
  require (w.ledger.account p.first.recipient) .notFound
  require (w.ledger.account p.second.sender) .notFound
  require (w.ledger.account p.second.recipient) .notFound
  let sx ← expect (resolve w.fam.routes ⟨p.first.sender,p.first.definition,.global⟩ none) .policy
  let sy ← expect (authorizedScope w.fam.routes p.second k) .policy
  return (scopeLeg p.first sx, scopeLeg p.second sy)

theorem Bilateral.prepared (enc : BilateralEncoding) (kind : Kind) (a : AccountId) (p : Proposal)
    {w w' : World BilateralState} {legs : Leg × Leg}
    (h : (Bilateral.prepare enc kind a p).run w = .ok (legs, w')) :
    w' = w ∧ w.fam.receipts p.id = none ∧ p.first.sender = a ∧
    p.first.sender ≠ p.first.recipient ∧ p.first.recipient = p.second.sender ∧
    p.second.recipient = p.first.sender ∧ p.first.definition ≠ p.second.definition ∧
    ∃ k sx sy, selectSource enc.decode w.authz a p.id (enc.hash kind p)
      p.second.sender p.second.definition = some k ∧
      resolve w.fam.routes ⟨p.first.sender,p.first.definition,.global⟩ none = some sx ∧
      authorizedScope w.fam.routes p.second k = some sy ∧
      legs = (scopeLeg p.first sx, scopeLeg p.second sy) := by
  simp only [Bilateral.prepare, bind_ok_iff, view_ok_iff, expectNone_ok_iff, expect_ok_iff,
    require_ok_iff, pure_ok_iff, exists_eq_left, exists_and_left, and_assoc, Bool.and_eq_true,
    beq_iff_eq, bne_iff_ne] at h
  grind

/-- The concrete shape and source guards imply every precondition of the four-balance theorem. -/
theorem Bilateral.four_balances (enc : BilateralEncoding) (kind : Kind) (a : AccountId) (p : Proposal)
    {w m f : World BilateralState} {legs : Leg × Leg}
    (hp : (Bilateral.prepare enc kind a p).run w = .ok (legs, m))
    (hb : (pair p.order p.atomicity legs.1 legs.2).run m = .ok ((), f)) :
    f.ledger.amount = legs.2.balanceAfter (legs.1.balanceAfter w.ledger.amount) := by
  obtain ⟨rfl, _, _, hn, hxy, hyx, hd, _, sx, sy, _, _, _, rfl⟩ :=
    Bilateral.prepared enc kind a p hp
  apply pair_four_balances _ _ _ _ _ _ _ _ hd hb
  · intro h; exact hn (congrArg AssetKey.account h)
  · intro h
    have e : p.second.sender = p.second.recipient := congrArg AssetKey.account h
    exact hn (hyx.symm.trans (e.symm.trans hxy.symm))

end Iroha.Isi.Custody.Settlement
