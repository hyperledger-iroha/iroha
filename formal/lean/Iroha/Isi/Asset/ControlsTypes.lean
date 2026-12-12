import Iroha.Isi.Asset.Checked

/-! Account-scoped control metadata. Canonical Norito/JSON decoding is the outer Except.
All post-decode ordering, nonempty, reason, revision and window checks are explicit. -/
namespace Iroha.Isi.Asset.Controls

inductive Window where
  | day | week | month
  deriving DecidableEq, BEq, Repr, Inhabited
def Window.rank : Window → Nat | .day => 0 | .week => 1 | .month => 2

structure Limit where
  window : Window
  cap : Option Nat
  deriving Inhabited


structure Usage where
  window : Window
  start : UInt64
  spent : Nat

structure Record where
  definition : AssetDefId
  revision : Nat := 0
  incoming : Bool := true
  outgoing : Bool := true
  reason : Option String := none
  blacklisted : Bool := false
  holding : Option Nat := none
  limits : List Limit := []
  usages : List Usage := []
  updated : Option UInt64 := none

/-- Unicode White_Space as used by str::trim. char::is_control is Unicode category Cc. -/
def whitespace (c : Char) : Bool :=
  let n := c.toNat
  (9 ≤ n && n ≤ 13) || [32,133,160,5760,8232,8233,8239,8287,12288].contains n ||
    (8192 ≤ n && n ≤ 8202)

def validReason (r : Option String) : Bool := r.all fun s =>
  !s.isEmpty && !(s.toList.head?.any whitespace) && !(s.toList.getLast?.any whitespace) &&
  s.utf8ByteSize ≤ 512 && !(s.toList.any fun c => c.toNat ≤ 31 || (127 ≤ c.toNat && c.toNat ≤ 159))

def Record.empty (r : Record) : Bool :=
  r.revision == 0 && r.incoming && r.outgoing && r.reason.isNone && !r.blacklisted &&
    r.holding.isNone && r.limits.all (·.cap.isNone)

def orderedBy (rank : α → Nat) (xs : List α) : Bool :=
  (xs.zip xs.tail).all (fun (a,b) => rank a < rank b)

def Record.canonical (r : Record) : Bool :=
  !r.empty && validReason r.reason && orderedBy (·.window.rank) r.limits &&
    r.limits.all (·.cap.isSome) && orderedBy (·.window.rank) r.usages &&
    r.usages.all (fun u => r.limits.any (fun l => l.window == u.window))

abbrev Store := List Record
def canonical (s : Store) :=
  !s.isEmpty && orderedBy (·.definition.id) s && s.all Record.canonical

def decodeStore (raw : Except Err (Option Store)) : Except Err Store := do
  let some store ← raw | return []
  check (canonical store) .malformed
  return store

def current (store : Store) (d : AssetDefId) : Record :=
  (store.find? (fun r => r.definition == d)).getD {definition := d}

def update (store : Store) (record : Record) : Store :=
  let others := store.filter (fun r => r.definition != record.definition)
  if record.empty then others
  else (record :: others.filter (!·.empty)).mergeSort (fun a b => a.definition.id ≤ b.definition.id)

def canonicalLimits (ls : List Limit) : Except Err (List Limit) := do
  check (ls.map Limit.window).Nodup
  return (ls.filter (·.cap.isSome)).mergeSort (fun a b => a.window.rank ≤ b.window.rank)

/-- An SNS record's decoded lifecycle. A frozen record resumes after its deadline. -/
structure Lease where
  owner : AccountId
  tombstone : Bool
  frozenUntil : Option UInt64
  expires : UInt64
  graceExpires : UInt64
  redemptionExpires : UInt64

def Lease.active (r : Lease) (now : UInt64) : Bool :=
  !r.tombstone && r.frozenUntil.all (· ≤ now) && now < r.expires &&
    now < r.graceExpires && now < r.redemptionExpires

structure Label where
  name : String
  domain : Option Nat
  space : DataSpaceId
  deriving DecidableEq, BEq

structure SpaceRecord where
  /-- Decoded selector identity (version/suffix/hash/path), checked by canonical encoding. -/
  identityMatches : Bool
  aliasName : String
  lease : Lease
  /-- Numeric metadata decode, or the hash-derived id if no override exists. -/
  mappedId : Except Err DataSpaceId

structure Directory where
  staticAlias : DataSpaceId → Option String
  staticId : String → Option DataSpaceId
  /-- Ordered rows under the data space SNS prefix. -/
  spaceRecords : List (Except Err SpaceRecord)
  /-- Account-alias selector encoding and hash-checked rows, keyed by the resolved alias string. -/
  lease : Label → String → Except Err (Option Lease)
  ownerIndex : Label → Option AccountId
  rekeyOwner : Label → Option AccountId

def resolveSpace (dir : Directory) (id : DataSpaceId) (now : UInt64) : Except Err String := do
  let mut found := dir.staticAlias id
  check (found.all (·.utf8ByteSize ≤ 255))
  for raw in dir.spaceRecords do
    let r ← raw
    check (r.aliasName.utf8ByteSize ≤ 255 && r.identityMatches)
    if r.lease.active now then
      let dynamicId ← r.mappedId
      if let some staticId := dir.staticId r.aliasName then
        check (staticId == dynamicId || (staticId != id && dynamicId != id))
      if dynamicId == id then
        check (found.all (· == r.aliasName))
        found := some r.aliasName
  lookup found

def dailyScope (dir : Directory) (now : UInt64) (label : Label) (target : AccountId)
    (d : AssetDefId) : Except Err Perm := do
  -- The native control handler maps rejected SNS reads and an absent binding to its policy class.
  let space ← (resolveSpace dir label.space now).mapError (fun _ => Err.policy)
  let lease ← lookup (← (dir.lease label space).mapError (fun _ => Err.policy)) .policy
  check (lease.active now && lease.owner == target)
  check (dir.ownerIndex label == some target && dir.rekeyOwner label == some target)
  let domain ← lookup label.domain .policy
  return ⟨"CanSetAssetTransferDailyLimit", [d.id, domain, label.space.id]⟩

structure State where
  owner : AssetDefId → Option AccountId
  now : UInt64
  genesis : Bool
  label : AccountId → Option Label
  directory : Directory
  raw : AccountId → Except Err (Option Store)

inductive Change where
  | availability (expected : UInt64) (incoming outgoing : Bool) (reason : Option String)
  | blacklist (enabled : Bool)
  | limits (values : List Limit)
  | holding (maximum : Option Nat)

def scopedPerm (w : World State) (a : AccountId) (d : AssetDefId) :
    Change → Except Err Perm
  | .availability .. => pure ⟨"CanSetAssetTransferAvailability", [a.id,d.id]⟩
  | .blacklist .. => .error .policy
  | .holding .. => pure ⟨"CanSetAssetHoldingLimit", [a.id,d.id]⟩
  | .limits .. => do
    check (w.ledger.account a) .notFound
    let label ← lookup (w.fam.label a) .policy
    dailyScope w.fam.directory w.fam.now label a d

/-- The direct grant iterator first resolves its account. Role membership is a separate table. -/
def holds (w : World State) (actor : AccountId) (p : Perm) : Bool :=
  (w.ledger.account actor && (w.authz.direct actor).contains p) ||
    (w.authz.roles actor).any (fun r => (w.authz.rolePerms r).any (·.contains p))

def ownerShape (w : World State) (c : Change) (actor : AccountId) (d : AssetDefId) : Except Err Unit := do
  if let .limits ls := c then
    if ls.map Limit.window != [.day] then
      let owner ← lookup (w.fam.owner d)
      check (owner == actor) .policy

/-- `ensure_asset_transfer_control_authority`: the handler, not the executor, checks authority, and
refuses an actor without it as an invariant violation (`.policy`), not as an executor denial. -/
def authority (w : World State) (c : Change) (actor a : AccountId) (d : AssetDefId) : Except Err Unit := do
  ownerShape w c actor d
  let owner ← lookup (w.fam.owner d)
  if w.fam.genesis || owner == actor then pure () else do
    let p ← scopedPerm w a d c
    check (holds w actor p) .policy

def prepare (w : World State) (a : AccountId) (d : AssetDefId) (c : Change) : Except Err Record := do
  check (w.ledger.account a) .notFound
  match c with
  | .availability _ _ _ reason => check (validReason reason)
  | .holding max =>
    let spec ← lookup (w.ledger.spec d)
    check (max.all spec.admits) .spec
  | _ => pure ()
  let r := current (← decodeStore (w.fam.raw a)) d
  let r ← match c with
    | .availability exp incoming outgoing reason => do
      check (r.revision == exp.toNat)
      check (r.incoming != incoming || r.outgoing != outgoing)
      check (r.revision < 2^64 - 1) .arithmetic
      pure {r with incoming, outgoing, reason, revision := r.revision + 1}
    | .blacklist flag => pure {r with blacklisted := flag}
    | .holding lim => pure {r with holding := lim}
    | .limits ls => do
      let limits ← canonicalLimits ls
      pure {r with limits, usages := r.usages.filter (fun u => limits.any (fun l => l.window == u.window))}
  return {r with updated := some w.fam.now}

end Iroha.Isi.Asset.Controls
