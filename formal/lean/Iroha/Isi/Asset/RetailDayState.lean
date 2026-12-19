import Iroha.Isi.Asset.UidActivity

/-! Native retail DAY policies, activation, signed identity and usage rows. A row is
stored with its own payload key, which can disagree with its storage location. -/

namespace Iroha.Isi.Asset.RetailDay

open Uid (Cell ensure fromOption put)

structure Policy where
  definition : AssetDefId
  space : DataSpaceId
  revision : UInt64
  cap : Nat
  identityIssuer : AccountId
  issuerKey : Nat
  monetaryIssuer : AccountId
  reserve : AccountId
  exceptions : List (AccountId × Nat)
  deriving DecidableEq

def Policy.shape (p : Policy) := p.space.id != 0 && p.revision != 0 &&
  p.cap != 0 && p.cap % (10 ^ maxScale) == 0 && p.monetaryIssuer != p.reserve

structure Marker where
  definition : AssetDefId
  space : DataSpaceId
  digest : Nat
  activated : Nat
  enforceFrom : Nat
  deriving DecidableEq

structure Identity where
  domain : String
  definition : AssetDefId
  space : DataSpaceId
  revision : UInt64
  account : AccountId
  commitment : Nat
  uniqueness : Nat
  signature : Nat
  deriving DecidableEq

structure UsageKey where
  definition : AssetDefId
  space : DataSpaceId
  identity : Nat
  day : Nat
  deriving DecidableEq

inductive Purpose where | mintToReserve | burnReserve | creditRetail | defundRetail deriving DecidableEq

structure Operation where
  definition : AssetDefId
  purpose : Purpose
  retail : Option AccountId
  amount : Nat
  digest : Nat
  deriving DecidableEq

inductive Path where
  | policy (d : AssetDefId) (ds : DataSpaceId)
  | marker (d : AssetDefId)
  | identity (d : AssetDefId) (ds : DataSpaceId) (a : AccountId)
  | usage (k : UsageKey)
  | operation (d : AssetDefId) (digest : Nat)
  /-- A native-prefix path which cannot be produced by its row's canonical key. -/
  | noncanonical (id : Nat)
  deriving DecidableEq

inductive Row where
  | policy (p : Policy)
  | marker (m : Marker)
  | identity (i : Identity)
  | usage (k : UsageKey) (q : Nat)
  | operation (op : Operation)
  deriving DecidableEq

def Row.path : Row → Path
  | .policy p => .policy p.definition p.space
  | .marker m => .marker m.definition
  | .identity i => .identity i.definition i.space i.account
  | .usage k _ => .usage k
  | .operation op => .operation op.definition op.digest

def Row.definition : Row → AssetDefId
  | .policy p => p.definition
  | .marker m => m.definition
  | .identity i => i.definition
  | .usage k _ => k.definition
  | .operation op => op.definition

structure Domain where
  name : String
  spaceAlias : String
  deriving DecidableEq

structure Tables where
  txSpace : Option DataSpaceId
  worldSpace : Option DataSpaceId
  spaceAlias : DataSpaceId → Option String
  restrictedDefinition : AssetDefId → Bool
  domainOwner : Domain → Option AccountId
  nowMs : UInt64
  rows : Path → Cell Row
  /-- Native-prefix subrange of the smart-contract-state iterator, in its observed order. -/
  rowKeys : List Path
  encode : Row → Bool
  digestPolicy : Policy → Nat
  verifies : Nat → Identity → Bool

def Tables.store (t : Tables) (r : Row) : Tables := { t with
  rows := put t.rows r.path (.stored r)
  rowKeys := if t.rowKeys.contains r.path then t.rowKeys else t.rowKeys ++ [r.path] }

def checkedRow (t : Tables) (k : Path) : Except Err (Option Row) :=
  Uid.readRow (t.rows k) (fun r => r.path == k)

def exactPolicy (t : Tables) (d : AssetDefId) (ds : DataSpaceId) : Except Err Policy := do
  let some (.policy p) ← checkedRow t (.policy d ds) | throw .policy
  ensure p.shape
  ensure (p.revision == 1 && p.exceptions.isEmpty)
  return p

def markerFor (t : Tables) (p : Policy) (ms : Nat) : Except Err Marker := do
  let next := (ms / Uid.dayMs + 1) * Uid.dayMs
  ensure (next < 2^64) .arithmetic
  ensure (t.encode (.policy p)) .malformed
  return ⟨p.definition, p.space, t.digestPolicy p, ms, next⟩

def exactActivation (t : Tables) (p : Policy) : Except Err Marker := do
  let some (.marker m) ← checkedRow t (.marker p.definition) | throw .policy
  let wanted ← markerFor t p m.activated
  ensure (m == wanted)
  return m

def retained (t : Tables) (d : AssetDefId) : Except Err Bool :=
  t.rowKeys.anyM fun k => do
    let some r ← checkedRow t k | throw .malformed
    return r.definition == d

def installedForSource (l : Ledger) (t : Tables) (k : AssetKey) : Except Err (Option Policy) := do
  let some head ← checkedRow t (.marker k.definition) | return none
  let .marker m := head | throw .malformed
  let original ← exactPolicy t k.definition m.space
  let _ ← exactActivation t original
  let .dataspace ds := k.scope | throw .policy
  let p ← exactPolicy t k.definition ds
  let sp ← fromOption (l.spec k.definition) .notFound
  ensure (t.restrictedDefinition k.definition && sp.scale == some 2)
  ensure p.shape
  let activation ← exactActivation t p
  ensure (activation.enforceFrom ≤ t.nowMs.toNat)
  ensure p.exceptions.isEmpty
  return some p

def boundIdentity (t : Tables) (p : Policy) (a : AccountId) : Except Err Nat := do
  let some (.identity i) ← checkedRow t (.identity p.definition p.space a) | throw .policy
  ensure (i.domain == "iroha.bpng.retail-identity.v1" && i.revision == p.revision)
  ensure (i.commitment != 0 && i.uniqueness != 0)
  ensure (t.verifies p.issuerKey i) .verification
  return i.commitment

structure UsageUpdate where
  policy : Policy
  key : UsageKey
  before : Option Nat
  after : Nat
  deriving DecidableEq

def usageFor (t : Tables) (k : UsageKey) : Except Err (Option Nat) := do
  let some (.usage _ v) ← checkedRow t (.usage k) | return none
  ensure (v != 0)
  return some v

def prepareUsage (l : Ledger) (t : Tables) (src dst : AssetKey) (amount : Nat)
    (purpose : Option Purpose) : Except Err (Option UsageUpdate) := do
  let some p ← installedForSource l t src | return none
  ensure (src.scope == dst.scope)
  match purpose with
  | some .creditRetail =>
    ensure (src.account == p.reserve && dst.account != p.reserve)
    let _ ← boundIdentity t p dst.account
    return none
  | some .defundRetail => ensure (src.account != p.reserve && dst.account == p.reserve)
  | some _ => throw .policy
  | none => ensure (src.account != p.reserve && dst.account != p.reserve)
  let u ← boundIdentity t p src.account
  if dst.account != p.reserve then let _ ← boundIdentity t p dst.account
  let day ← fromOption (Uid.dayStart .utc t.nowMs.toNat) .policy
  let key : UsageKey := ⟨p.definition, p.space, u, day⟩
  let before ← usageFor t key
  let after ← fromOption (checkedAdd (before.getD 0) amount) .arithmetic
  ensure (after ≤ p.cap)
  return some ⟨p, key, before, after⟩

def writeUsage (t : Tables) (v : UsageUpdate) : Except Err Tables := do
  ensure (v.after != 0)
  let row := Row.usage v.key v.after
  ensure (t.encode row) .malformed
  return t.store row

end Iroha.Isi.Asset.RetailDay
