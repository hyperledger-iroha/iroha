import Iroha.Isi.Witness.AssetNumBase
import Iroha.Isi.Asset.OwnershipNftFee
import Iroha.Isi.Asset.Metadata
import Iroha.Isi.Asset.Controls
import Iroha.Isi.Witness.RegistryPermBase
import Iroha.Isi.Registry.PermissionGrants
import Iroha.Isi.Registry.MetadataNft
import Lean.Data.Json

/-!
# Conformance vectors

A conformance vector runs a registered instruction model on one small concrete world and records
what it does: the refusal class, or the balances, definition totals, accounts, NFT owners, asset
metadata, NFT metadata, transfer-control records, direct permissions and role memberships
afterwards. The
Rust test `crates/iroha_core/tests/isi_conformance.rs` builds the same world in a `State`, executes
the same instruction through the executor and compares. A vector therefore checks the model against
the handler on that input; it proves nothing about other inputs.

A world is the neutral asset world of the success witnesses (`Iroha.Isi.Witness.Asset.numWorld`:
no custody, routing, controls, UID or retail policy) with the accounts, definitions, balances and
direct grants a case lists. Definition totals are the sums of the listed balances, as in a backed
ledger. Every balance is global-scope, and a listed balance is never zero. The model has no
domains for definitions; in Rust every definition belongs to one domain owned by account 0, so a
case with authority 0 tests that domain ownership grants nothing the model does not. NFTs live in
model domain 0, which is that domain.

Numbers in the export: account and definition identifiers are the model's; quantities are exact
decimal strings (`units / 10^28`, no trailing zeros), which is how the Rust side writes a
`Quantity`.
-/

namespace Iroha.Conformance
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric Iroha.Isi.Witness.Asset Lean

/-- One `10^-28` unit is the smallest canonical quantity; this many make a whole unit. -/
def whole : Nat := 10 ^ 28

structure Definition where
  id : Nat
  /-- `NumericSpec::scale`. -/
  scale : Option Nat := none
  /-- Owner of the definition (`AssetDefinition::owned_by`). -/
  owner : Nat
  mintable : Mintability := .infinitely

structure Balance where
  account : Nat
  definition : Nat
  units : Nat

structure Grant where
  account : Nat
  perm : Perm

/-- An NFT of domain 0. -/
structure Nft where
  id : Nat
  owner : Nat

/-- One metadata entry of a global balance; `value` is its JSON text. -/
structure MetaEntry where
  account : Nat
  definition : Nat
  key : String
  value : String

/-- A registered role: its permissions and its members. -/
structure RoleSpec where
  id : Nat
  permissions : List Perm
  members : List Nat

/-- The accounts, definitions, balances, NFTs, asset metadata, direct permission grants and roles
of a world. -/
structure Setup where
  accounts : List Nat
  definitions : List Definition
  balances : List Balance := []
  nfts : List Nft := []
  metadata : List MetaEntry := []
  grants : List Grant := []
  roles : List RoleSpec := []
  /-- NFT metadata entries: NFT, key and JSON text. -/
  nftContent : List (Nat × String × String) := []

def key (account definition : Nat) : AssetKey := ⟨⟨account⟩, ⟨definition⟩, .global⟩

def Setup.definition (s : Setup) (d : AssetDefId) : Option Definition :=
  s.definitions.find? (·.id == d.id)

def Setup.ledger (s : Setup) : Ledger :=
  ⟨fun d => (s.definition d).map (fun x => ⟨x.scale⟩),
   fun k => if k.scope = .global then
       (s.balances.find? (fun b => b.account == k.account.id && b.definition == k.definition.id)).map
         (·.units)
     else none,
   fun d => ((s.balances.filter (·.definition == d.id)).map (·.units)).foldl (· + ·) 0,
   fun a => s.accounts.contains a.id⟩

def Setup.authz (s : Setup) : Authz :=
  ⟨fun a => (s.grants.filter (·.account == a.id)).map (·.perm),
   fun a => (s.roles.filter (·.members.contains a.id)).map (fun r => ⟨r.id⟩),
   fun r => (s.roles.find? (·.id == r.id)).map (·.permissions)⟩

def Setup.numeric (s : Setup) : World Numeric.State :=
  ⟨s.ledger, s.authz,
    { num0 with
      maintenance := { maint0 with
        controls := { ctl0 with owner := fun d => (s.definition d).map (fun x => ⟨x.owner⟩) } }
      mintability := fun d => ((s.definition d).map (·.mintable)).getD .infinitely }⟩

def Setup.nftField (s : Setup) (n : Nat) (k : String) : Option String :=
  (s.nftContent.find? (fun (m, key, _) => m == n && key == k)).map (fun (_, _, v) => v)

/-- The NFT metadata world: an ordinary block after genesis (height 2, one stored block), the
default size bound, domain 0 owned by account 0, and the listed NFTs with their fields. Indexes,
custody, epochs and caches are empty; the model's metadata edits do not read them. -/
def Setup.nftMeta (s : Setup) : World Iroha.Isi.Registry.Metadata.Nft.State :=
  ⟨s.ledger, s.authz,
    ⟨⟨2, 1, none⟩, fun d => if d = 0 then some ⟨0⟩ else none,
     fun i => if i.domain = 0 then
         (s.nfts.find? (·.id == i.name)).map fun n => ⟨⟨n.owner⟩, s.nftField n.id⟩
       else none,
     fun _ => false, fun _ => false, fun _ => none, fun _ => false, fun _ _ => none,
     fun _ => false, fun _ => none, fun _ => none⟩⟩

def Setup.mintable (s : Setup) (d : AssetDefId) : Mintability :=
  ((s.definition d).map (·.mintable)).getD .infinitely

def Setup.nftOwner (s : Setup) (id : Nat) : Option AccountId :=
  (s.nfts.find? (·.id == id)).map (fun n => ⟨n.owner⟩)

/-- The NFT world: ownership of domain 0, which account 0 owns, and the numeric tables. -/
def Setup.nft (s : Setup) : World (Ownership.Nft.State Numeric.State) :=
  ⟨s.ledger, s.authz,
    ⟨⟨fun k => if k.1 = 0 then s.nftOwner k.2 else none,
      fun a k => k.1 == 0 && (s.nftOwner k.2).any (· == a)⟩,
     fun _ => false, fun d => if d = 0 then some ⟨0⟩ else none, fun _ => false, fun _ => false,
     s.numeric.fam⟩⟩

/-- The metadata row of a balance: its entries, or none when it has none. -/
def Setup.rows (s : Setup) (k : AssetKey) : Option Metadata.Row :=
  if k.scope = .global then
    let es := s.metadata.filter (fun e => e.account == k.account.id && e.definition == k.definition.id)
    if es.isEmpty then none else some (es.map (fun e => (e.key, e.value)))
  else none

/-- The asset metadata world: an ordinary block after genesis (height 2, one stored block), the
default size limit, the definitions' owners and the listed rows. -/
def Setup.meta (s : Setup) : World Metadata.State :=
  ⟨s.ledger, s.authz,
    { blockHeight := 2, storedBlockCount := 1,
      owner := fun d => (s.definition d).map (fun x => ⟨x.owner⟩),
      rows := s.rows, limit := none }⟩

/-- The transfer-control world: no stored controls, the definitions' owners, and the clock and
height of the ordinary block after genesis (2 ms, height 2). -/
def Setup.controls (s : Setup) : World Maintenance.State :=
  ⟨s.ledger, s.authz,
    { maint0 with now := 2, height := 2, controls := { ctl0 with
        owner := fun d => (s.definition d).map (fun x => ⟨x.owner⟩), now := 2 } }⟩

/-- The permission world: the neutral permission tables of the permission witnesses, outside
genesis (an ordinary block at height 2 after one committed block), with the definitions' owners and
domain 0 owned by account 0. -/
def Setup.perms (s : Setup) : World Iroha.Isi.Registry.Permissions.State :=
  ⟨s.ledger, s.authz,
    { Iroha.Isi.Witness.Registry.permState with
      height := 2, committedHashes := 1,
      domainOwner := fun d => if d = 0 then some ⟨0⟩ else none,
      definitionOwner := fun d => (s.definition d).map (fun x => ⟨x.owner⟩),
      nftOwner := s.nftOwner, roleName := fun r => s!"r{r.id}" }⟩

/-- The instruction a vector executes, with the model's arguments. -/
inductive Call where
  | mint (account definition units : Nat)
  | burn (account definition units : Nat)
  | transfer (account definition destination units : Nat)
  | transferNft (nft source destination : Nat)
  | setMeta (account definition : Nat) (key value : String)
  | removeMeta (account definition : Nat) (key : String)
  | availability (account definition expected : Nat) (incoming outgoing : Bool)
      (reason : Option String)
  | blacklist (account definition : Nat) (flag : Bool)
  | limits (account definition : Nat) (values : List (Controls.Window × Option Nat))
  | holding (account definition : Nat) (limit : Option Nat)
  | grantPermission (account : Nat) (permission : Perm)
  | revokePermission (account : Nat) (permission : Perm)
  | grantRole (account role : Nat)
  | revokeRole (account role : Nat)
  | setNftMeta (nft : Nat) (key value : String)
  | removeNftMeta (nft : Nat) (key : String)

def Call.wire : Call → String × String
  | .mint .. => ("iroha.mint", "Asset")
  | .burn .. => ("iroha.burn", "Asset")
  | .transfer .. => ("iroha.transfer", "Asset")
  | .transferNft .. => ("iroha.transfer", "Nft")
  | .setMeta .. => ("iroha.instruction.v1::transparent::SetAssetKeyValue", "")
  | .removeMeta .. => ("iroha.instruction.v1::transparent::RemoveAssetKeyValue", "")
  | .availability .. => ("iroha.asset.transfer.availability.set", "")
  | .blacklist .. => ("iroha.asset.transfer.blacklist.set", "")
  | .limits .. => ("iroha.asset.transfer.control.set", "")
  | .holding .. => ("iroha.asset.holding_limit.set", "")
  | .grantPermission .. => ("iroha.grant", "Permission")
  | .revokePermission .. => ("iroha.revoke", "Permission")
  | .grantRole .. => ("iroha.grant", "Role")
  | .revokeRole .. => ("iroha.revoke", "Role")
  | .setNftMeta .. => ("iroha.set_key_value", "Nft")
  | .removeNftMeta .. => ("iroha.remove_key_value", "Nft")

/-- The registered model of the call's catalog entry; the exporter checks that it is the catalog's. -/
def Call.model : Call → Name
  | .mint .. => ``Numeric.Mint.exec
  | .burn .. => ``Numeric.Burn.exec
  | .transfer .. => ``Numeric.Transfer.exec
  | .transferNft .. => ``Ownership.Nft.Native.exec
  | .setMeta .. => ``Metadata.Set.exec
  | .removeMeta .. => ``Metadata.Remove.exec
  | .availability .. => ``Controls.Availability.run
  | .blacklist .. => ``Controls.Blacklist.run
  | .limits .. => ``Controls.Limits.run
  | .holding .. => ``Controls.Holding.run
  | .grantPermission .. => ``Iroha.Isi.Registry.Permissions.GrantPermission.exec
  | .revokePermission .. => ``Iroha.Isi.Registry.Permissions.RevokePermission.exec
  | .grantRole .. => ``Iroha.Isi.Registry.Permissions.GrantRole.exec
  | .revokeRole .. => ``Iroha.Isi.Registry.Permissions.RevokeRole.exec
  | .setNftMeta .. => ``Iroha.Isi.Registry.Metadata.Nft.Set.exec
  | .removeNftMeta .. => ``Iroha.Isi.Registry.Metadata.Nft.Remove.exec

def Call.accounts : Call → List Nat
  | .mint a .. | .burn a .. | .setMeta a .. | .removeMeta a .. | .availability a .. | .blacklist a ..
  | .limits a .. | .holding a .. | .grantPermission a _ | .revokePermission a _ | .grantRole a _
  | .revokeRole a _ => [a]
  | .transfer a _ t _ | .transferNft _ a t => [a, t]
  | .setNftMeta .. | .removeNftMeta .. => []

def Call.definitions : Call → List Nat
  | .mint _ d _ | .burn _ d _ | .transfer _ d _ _ | .setMeta _ d .. | .removeMeta _ d _
  | .availability _ d .. | .blacklist _ d _ | .limits _ d _ | .holding _ d _ => [d]
  | .grantPermission .. | .revokePermission .. | .grantRole .. | .revokeRole .. | .setNftMeta ..
  | .removeNftMeta .. => []
  | .transferNft .. => []

def Call.nfts : Call → List Nat
  | .transferNft n .. | .setNftMeta n .. | .removeNftMeta n .. => [n]
  | _ => []

/-- NFT metadata keys the call names. -/
def Call.nftKeys : Call → List String
  | .setNftMeta _ k _ | .removeNftMeta _ k => [k]
  | _ => []

/-- The ledger events the call's registered model issues on the setup's world, in order. -/
def Call.trace (authority : Nat) (s : Setup) : Call → List LedgerEvent
  | .mint a d q => (Numeric.Mint.exec ⟨authority⟩ (key a d) q).trace s.numeric
  | .burn a d q => (Numeric.Burn.exec ⟨authority⟩ (key a d) q).trace s.numeric
  | .transfer a d t q => (Numeric.Transfer.exec ⟨authority⟩ (key a d) ⟨t⟩ q).trace s.numeric
  | .transferNft n a t => (Ownership.Nft.Native.exec (0, n) ⟨authority⟩ ⟨a⟩ ⟨t⟩).trace s.nft
  | .setMeta a d k v => (Metadata.Set.exec ⟨authority⟩ (key a d) k v).trace s.meta
  | .removeMeta a d k => (Metadata.Remove.exec ⟨authority⟩ (key a d) k).trace s.meta
  | .availability a d e i o r =>
    (Controls.Availability.run e.toUInt64 i o r ⟨authority⟩ ⟨a⟩ ⟨d⟩).trace s.controls
  | .blacklist a d f => (Controls.Blacklist.run f ⟨authority⟩ ⟨a⟩ ⟨d⟩).trace s.controls
  | .limits a d ls =>
    (Controls.Limits.run (ls.map fun (w, c) => ⟨w, c⟩) ⟨authority⟩ ⟨a⟩ ⟨d⟩).trace s.controls
  | .holding a d l => (Controls.Holding.run l ⟨authority⟩ ⟨a⟩ ⟨d⟩).trace s.controls
  | .grantPermission a p =>
    (Iroha.Isi.Registry.Permissions.GrantPermission.exec ⟨authority⟩ ⟨a⟩ p).trace s.perms
  | .revokePermission a p =>
    (Iroha.Isi.Registry.Permissions.RevokePermission.exec ⟨authority⟩ ⟨a⟩ p).trace s.perms
  | .grantRole a r => (Iroha.Isi.Registry.Permissions.GrantRole.exec ⟨authority⟩ ⟨a⟩ ⟨r⟩).trace s.perms
  | .revokeRole a r =>
    (Iroha.Isi.Registry.Permissions.RevokeRole.exec ⟨authority⟩ ⟨a⟩ ⟨r⟩).trace s.perms
  | .setNftMeta n k v =>
    (Iroha.Isi.Registry.Metadata.Nft.Set.exec ⟨authority⟩ ⟨0, n⟩ k v).trace s.nftMeta
  | .removeNftMeta n k =>
    (Iroha.Isi.Registry.Metadata.Nft.Remove.exec ⟨authority⟩ ⟨0, n⟩ k).trace s.nftMeta

/-- What a vector compares after a successful run. -/
structure After where
  ledger : Ledger
  /-- Mintability of each definition afterwards. -/
  mintable : AssetDefId → Mintability
  nftOwner : Nat → Option AccountId
  rows : AssetKey → Option Metadata.Row
  controls : AccountId → Except Err (Option Controls.Store) := fun _ => .ok none
  /-- Direct grants afterwards; `none` keeps the setup's. -/
  direct : Option (AccountId → List Perm) := none
  /-- Role memberships afterwards; `none` keeps the setup's. -/
  roles : Option (AccountId → List RoleId) := none
  /-- NFT metadata fields afterwards; `none` keeps the setup's. -/
  nftFields : Option (Nat → String → Option String) := none

/-- Run the call's registered model on the setup's world. -/
def Call.run (authority : Nat) (s : Setup) : Call → Except Err After
  | .mint a d q => numeric (Numeric.Mint.exec ⟨authority⟩ (key a d) q)
  | .burn a d q => numeric (Numeric.Burn.exec ⟨authority⟩ (key a d) q)
  | .transfer a d t q => numeric (Numeric.Transfer.exec ⟨authority⟩ (key a d) ⟨t⟩ q)
  | .transferNft n a t =>
    match (Ownership.Nft.Native.exec (0, n) ⟨authority⟩ ⟨a⟩ ⟨t⟩).run s.nft with
    | .ok ((), v) =>
      .ok ⟨v.ledger, s.mintable, fun id => v.fam.ownership.owner (0, id), s.rows, fun _ => .ok none,
        none, none, none⟩
    | .error e => .error e
  | .setMeta a d k v => metadata (Metadata.Set.exec ⟨authority⟩ (key a d) k v)
  | .removeMeta a d k => metadata (Metadata.Remove.exec ⟨authority⟩ (key a d) k)
  | .availability a d e i o r =>
    controls (Controls.Availability.run e.toUInt64 i o r ⟨authority⟩ ⟨a⟩ ⟨d⟩)
  | .blacklist a d f => controls (Controls.Blacklist.run f ⟨authority⟩ ⟨a⟩ ⟨d⟩)
  | .limits a d ls => controls (Controls.Limits.run (ls.map fun (w, c) => ⟨w, c⟩) ⟨authority⟩ ⟨a⟩ ⟨d⟩)
  | .holding a d l => controls (Controls.Holding.run l ⟨authority⟩ ⟨a⟩ ⟨d⟩)
  | .grantPermission a p =>
    perms (Iroha.Isi.Registry.Permissions.GrantPermission.exec ⟨authority⟩ ⟨a⟩ p)
  | .revokePermission a p =>
    perms (Iroha.Isi.Registry.Permissions.RevokePermission.exec ⟨authority⟩ ⟨a⟩ p)
  | .grantRole a r => perms (Iroha.Isi.Registry.Permissions.GrantRole.exec ⟨authority⟩ ⟨a⟩ ⟨r⟩)
  | .revokeRole a r => perms (Iroha.Isi.Registry.Permissions.RevokeRole.exec ⟨authority⟩ ⟨a⟩ ⟨r⟩)
  | .setNftMeta n k v => nftMeta (Iroha.Isi.Registry.Metadata.Nft.Set.exec ⟨authority⟩ ⟨0, n⟩ k v)
  | .removeNftMeta n k => nftMeta (Iroha.Isi.Registry.Metadata.Nft.Remove.exec ⟨authority⟩ ⟨0, n⟩ k)
where
  numeric (p : Prog Numeric.State Unit) : Except Err After :=
    match p.run s.numeric with
    | .ok ((), v) =>
      .ok ⟨v.ledger, v.fam.mintability, s.nftOwner, s.rows, fun _ => .ok none, none, none, none⟩
    | .error e => .error e
  metadata (p : Prog Metadata.State Unit) : Except Err After :=
    match p.run s.meta with
    | .ok ((), v) => .ok ⟨v.ledger, s.mintable, s.nftOwner, v.fam.rows, fun _ => .ok none, none, none, none⟩
    | .error e => .error e
  controls (p : Prog Maintenance.State Unit) : Except Err After :=
    match p.run s.controls with
    | .ok ((), v) => .ok ⟨v.ledger, s.mintable, s.nftOwner, s.rows, v.fam.controls.raw, none, none, none⟩
    | .error e => .error e
  nftMeta (p : Prog Iroha.Isi.Registry.Metadata.Nft.State Unit) : Except Err After :=
    match p.run s.nftMeta with
    | .ok ((), v) =>
      .ok ⟨v.ledger, s.mintable,
        fun id => (v.fam.rows ⟨0, id⟩).map (·.owner), s.rows, fun _ => .ok none, none, none,
        some fun id k => (v.fam.rows ⟨0, id⟩).bind (·.content k)⟩
    | .error e => .error e
  perms (p : Prog Iroha.Isi.Registry.Permissions.State Unit) : Except Err After :=
    match p.run s.perms with
    | .ok ((), v) =>
      .ok ⟨v.ledger, s.mintable, s.nftOwner, s.rows, fun _ => .ok none, some v.authz.direct,
        some v.authz.roles, none⟩
    | .error e => .error e

structure Case where
  name : String
  authority : Nat
  setup : Setup
  call : Call

/-- Every balance key the model's run can change. -/
def Case.touched (c : Case) : List AssetKey := touchedKeys (c.call.trace c.authority c.setup)

/-! ## Export -/

def decimal (u : Nat) : String :=
  let frac := u % whole
  if frac == 0 then toString (u / whole) else
    let digits := (toString (frac + whole)).toList.drop 1
    let kept := (digits.reverse.dropWhile (· == '0')).reverse
    s!"{u / whole}.{String.ofList kept}"

def Err.name : Err → String
  | .notFound => "not_found"
  | .alreadyExists => "already_exists"
  | .unauthorized => "unauthorized"
  | .arithmetic => "arithmetic"
  | .spec => "spec"
  | .policy => "policy"
  | .malformed => "malformed"
  | .verification => "verification"
  | .closed => "closed"

def Mintability.name : Mintability → String
  | .infinitely => "infinitely"
  | .never => "not"
  | .once => "once"
  | .limited n => s!"limited:{n + 1}"

def insertSorted (n : Nat) : List Nat → List Nat
  | [] => [n]
  | m :: ms => if n < m then n :: m :: ms else if n == m then m :: ms else m :: insertSorted n ms

def sortedUnique (xs : List Nat) : List Nat := xs.foldr insertSorted []

/-- Every account a case can observe: those it names and those whose balances the run touches. -/
def Case.accounts (c : Case) : List Nat :=
  sortedUnique (c.setup.accounts ++ [c.authority] ++ c.call.accounts ++
    (c.setup.grants.map (·.account)) ++ (c.setup.balances.map (·.account)) ++
    (c.setup.definitions.map (·.owner)) ++ (c.touched.map (·.account.id)))

/-- Every definition a case can observe: those it names and those the run touches. -/
def Case.definitions (c : Case) : List Nat :=
  sortedUnique (c.setup.definitions.map (·.id) ++ c.call.definitions ++
    (c.touched.map (·.definition.id)))

/-- Every NFT a case can observe. -/
def Case.nfts (c : Case) : List Nat :=
  sortedUnique (c.setup.nfts.map (·.id) ++ c.call.nfts)

def windowName : Controls.Window → String
  | .day => "day" | .week => "week" | .month => "month"

def optional (f : α → String) : Option α → String
  | some a => f a
  | none => "-"

/-- One stored transfer-control record, written as the Rust test writes it. -/
def controlText (a : Nat) (r : Controls.Record) : String :=
  let limits := ",".intercalate (r.limits.map fun l => s!"{windowName l.window}:{optional decimal l.cap}")
  let usages := ",".intercalate (r.usages.map fun u => s!"{windowName u.window}@{u.start}:{decimal u.spent}")
  s!"{a}/{r.definition.id}:rev={r.revision},in={r.incoming},out={r.outgoing}," ++
    s!"reason={optional id r.reason},black={r.blacklisted},hold={optional decimal r.holding}," ++
    s!"limits=[{limits}],usages=[{usages}],updated={optional toString r.updated}"

/-- Metadata entries in key order: a row's order is not part of the state. -/
def byKey (row : Metadata.Row) : Metadata.Row :=
  row.mergeSort (fun a b => decide (a.1 < b.1) || a.1 == b.1)

def afterJson (c : Case) (after : After) : Json :=
  let l := after.ledger
  let balances := c.accounts.flatMap fun a => c.definitions.filterMap fun d =>
    (l.bal (key a d)).map fun u =>
      Json.mkObj [("account", toJson a), ("definition", toJson d), ("quantity", decimal u)]
  let supplies := c.definitions.filterMap fun d =>
    (l.spec ⟨d⟩).map fun _ => Json.mkObj [("definition", toJson d),
      ("mintable", Json.str (Mintability.name (after.mintable ⟨d⟩))),
      ("quantity", decimal (l.supply ⟨d⟩))]
  let nfts := c.nfts.filterMap fun n =>
    (after.nftOwner n).map fun a => Json.mkObj [("id", toJson n), ("owner", toJson a.id)]
  let metadata := c.accounts.flatMap fun a => c.definitions.flatMap fun d =>
    (byKey ((after.rows (key a d)).getD [])).map fun (k, v) => Json.mkObj [
      ("account", toJson a), ("definition", toJson d), ("key", Json.str k), ("value", Json.str v)]
  let controls := c.accounts.flatMap fun a =>
    match after.controls ⟨a⟩ with
    | .ok (some store) => store.map (fun r => Json.str (controlText a r))
    | .ok none => []
    | .error e => [Json.str s!"{a}: undecodable {Err.name e}"]
  let fields := after.nftFields.getD c.setup.nftField
  let keys := (c.setup.nftContent.map (fun (_, k, _) => k) ++ c.call.nftKeys).eraseDups
  let nftMetadata := c.nfts.flatMap fun n =>
    (keys.mergeSort (fun a b => decide (a < b) || a == b)).filterMap fun k =>
      (fields n k).map fun v => Json.mkObj [("nft", toJson n), ("key", Json.str k), ("value", Json.str v)]
  let direct := after.direct.getD c.setup.authz.direct
  let memberships := after.roles.getD c.setup.authz.roles
  let roles := c.accounts.flatMap fun a => (memberships ⟨a⟩).map fun r => Json.mkObj [
    ("account", toJson a), ("role", toJson r.id)]
  let permissions := c.accounts.flatMap fun a => (direct ⟨a⟩).map fun p => Json.mkObj [
    ("account", toJson a), ("permission", Json.str p.name), ("scope", toJson p.scope)]
  Json.mkObj [
    ("accounts", toJson (c.accounts.filter (fun a => l.account ⟨a⟩))),
    ("balances", Json.arr balances.toArray),
    ("controls", Json.arr controls.toArray),
    ("permissions", Json.arr permissions.toArray),
    ("roles", Json.arr roles.toArray),
    ("metadata", Json.arr metadata.toArray),
    ("nft_metadata", Json.arr nftMetadata.toArray),
    ("nfts", Json.arr nfts.toArray),
    ("supplies", Json.arr supplies.toArray)]

def setupJson (c : Case) : Json :=
  let s := c.setup
  Json.mkObj [
    ("accounts", toJson (sortedUnique s.accounts)),
    ("definitions", Json.arr (s.definitions.map fun d => Json.mkObj [
      ("id", toJson d.id),
      ("scale", match d.scale with | some x => toJson x | none => Json.null),
      ("owner", toJson d.owner),
      ("mintable", Json.str (Mintability.name d.mintable))]).toArray),
    ("balances", Json.arr (s.balances.map fun b => Json.mkObj [
      ("account", toJson b.account), ("definition", toJson b.definition),
      ("quantity", decimal b.units)]).toArray),
    ("nfts", Json.arr (s.nfts.map fun n => Json.mkObj [
      ("id", toJson n.id), ("owner", toJson n.owner)]).toArray),
    ("metadata", Json.arr (s.metadata.map fun e => Json.mkObj [
      ("account", toJson e.account), ("definition", toJson e.definition),
      ("key", Json.str e.key), ("value", Json.str e.value)]).toArray),
    ("grants", Json.arr (s.grants.map fun g => Json.mkObj [
      ("account", toJson g.account), ("permission", Json.str g.perm.name),
      ("scope", toJson g.perm.scope)]).toArray),
    ("nft_metadata", Json.arr (s.nftContent.map fun (n, k, v) => Json.mkObj [
      ("nft", toJson n), ("key", Json.str k), ("value", Json.str v)]).toArray),
    ("roles", Json.arr (s.roles.map fun r => Json.mkObj [
      ("id", toJson r.id), ("members", toJson r.members),
      ("permissions", Json.arr (r.permissions.map fun p => Json.mkObj [
        ("permission", Json.str p.name), ("scope", toJson p.scope)]).toArray)]).toArray)]

def callJson : Call → Json
  | .mint a d q => Json.mkObj [("mint", Json.mkObj [
      ("account", toJson a), ("definition", toJson d), ("quantity", decimal q)])]
  | .burn a d q => Json.mkObj [("burn", Json.mkObj [
      ("account", toJson a), ("definition", toJson d), ("quantity", decimal q)])]
  | .transfer a d t q => Json.mkObj [("transfer", Json.mkObj [
      ("account", toJson a), ("definition", toJson d), ("destination", toJson t),
      ("quantity", decimal q)])]
  | .transferNft n a t => Json.mkObj [("transfer_nft", Json.mkObj [
      ("nft", toJson n), ("account", toJson a), ("destination", toJson t)])]
  | .setMeta a d k v => Json.mkObj [("set_asset_metadata", Json.mkObj [
      ("account", toJson a), ("definition", toJson d), ("key", Json.str k), ("value", Json.str v)])]
  | .removeMeta a d k => Json.mkObj [("remove_asset_metadata", Json.mkObj [
      ("account", toJson a), ("definition", toJson d), ("key", Json.str k)])]
  | .availability a d e i o r => Json.mkObj [("set_transfer_availability", Json.mkObj [
      ("account", toJson a), ("definition", toJson d), ("expected_revision", toJson e),
      ("incoming", toJson i), ("outgoing", toJson o),
      ("reason", match r with | some x => Json.str x | none => Json.null)])]
  | .blacklist a d f => Json.mkObj [("set_transfer_blacklist", Json.mkObj [
      ("account", toJson a), ("definition", toJson d), ("blacklisted", toJson f)])]
  | .limits a d ls => Json.mkObj [("set_transfer_limits", Json.mkObj [
      ("account", toJson a), ("definition", toJson d),
      ("limits", Json.arr (ls.map fun (w, c) => Json.mkObj [("window", Json.str (windowName w)),
        ("cap", match c with | some x => Json.str (decimal x) | none => Json.null)]).toArray)])]
  | .grantPermission a p => Json.mkObj [("grant_permission", Json.mkObj [
      ("account", toJson a), ("permission", Json.str p.name), ("scope", toJson p.scope)])]
  | .revokePermission a p => Json.mkObj [("revoke_permission", Json.mkObj [
      ("account", toJson a), ("permission", Json.str p.name), ("scope", toJson p.scope)])]
  | .setNftMeta n k v => Json.mkObj [("set_nft_metadata", Json.mkObj [
      ("nft", toJson n), ("key", Json.str k), ("value", Json.str v)])]
  | .removeNftMeta n k => Json.mkObj [("remove_nft_metadata", Json.mkObj [
      ("nft", toJson n), ("key", Json.str k)])]
  | .grantRole a r => Json.mkObj [("grant_role", Json.mkObj [
      ("account", toJson a), ("role", toJson r)])]
  | .revokeRole a r => Json.mkObj [("revoke_role", Json.mkObj [
      ("account", toJson a), ("role", toJson r)])]
  | .holding a d l => Json.mkObj [("set_holding_limit", Json.mkObj [
      ("account", toJson a), ("definition", toJson d),
      ("limit", match l with | some x => Json.str (decimal x) | none => Json.null)])]

/-- Run the case's model and render the case with its outcome. -/
def Case.json (c : Case) : Json :=
  let outcome := match c.call.run c.authority c.setup with
    | .ok after => Json.mkObj [("ok", afterJson c after)]
    | .error e => Json.mkObj [("err", Json.str (Err.name e))]
  Json.mkObj [
    ("name", Json.str c.name),
    ("wire", Json.str c.call.wire.1), ("variant", Json.str c.call.wire.2),
    ("model", Json.str c.call.model.toString),
    ("authority", toJson c.authority),
    ("observed", Json.mkObj [
      ("accounts", toJson c.accounts), ("definitions", toJson c.definitions),
      ("nfts", toJson c.nfts)]),
    ("setup", setupJson c),
    ("call", callJson c.call),
    ("outcome", outcome)]

end Iroha.Conformance
