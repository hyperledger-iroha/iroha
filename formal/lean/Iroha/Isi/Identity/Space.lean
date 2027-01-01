import Iroha.Isi.Nexus.Base

/-!
# Space directory: manifests and the tables derived from them

`smartcontracts/isi/space_directory.rs` with `state.rs::rebuild_space_directory_bindings`,
`refresh_account_scope_directory_entry` and `rebuild_axt_policies_from_space_directory`. Data space
0 is `UNIVERSAL`; a manifest is its identifying fields and its hash.

Not modelled: the reverse index `account_scope_accounts` with its counts (the image of `scopes`,
maintained by difference), and the in-memory set of data spaces whose authorization identity changed
in this block, which the end-of-block generation ratchet consumes.
-/

namespace Iroha.Isi.Identity.Space
open Iroha.Isi.Nexus

structure Manifest where
  uaid : Nat
  dataspace : Nat
  activation : Nat
  expiry : Option Nat
  /-- `HashOf::new(&manifest)`; the all-zero sentinel is 0. -/
  hash : Nat
  body : Nat
  deriving DecidableEq

/-- `SpaceDirectoryManifestRecord`; revocation is (epoch, reason). -/
structure Record where
  manifest : Manifest
  activated : Option Nat
  expired : Option Nat
  revoked : Option (Nat × Option Nat)
  deriving DecidableEq

def Record.active (r : Record) : Bool := r.activated.isSome && r.expired.isNone && r.revoked.isNone

/-- `mark_activated` clears expiry and revocation. -/
def Record.activate (r : Record) (e : Nat) : Record :=
  { r with activated := some e, expired := none, revoked := none }

/-- `AxtPolicyEntry` and `AxtHandleCounterRecord` (next, generation). -/
structure Axt where
  root : Nat
  lane : Nat
  era : Nat
  next : Nat
  slot : Nat
  deriving DecidableEq

/-- Label and alias scopes are (data space, optional domain). -/
structure Acct where
  uaid : Option Nat
  label : Option (Nat × Option Nat)
  aliases : List (Nat × Option Nat)

/-- An account alias as the permission check sees it. `live` means that
`resolve_active_account_alias` returns the aliased account at the block time; `retailHome` marks the
two governed FI domains `hbl.sbp` and `ubl.sbp`. -/
structure Alias where
  live : Bool
  dataspace : Nat
  domain : Option Nat
  retailHome : Bool

structure State where
  /-- `nexus.dataspace_catalog` identifiers, and the data space owning a domain's alias. -/
  catalog : List Nat
  domainSpace : Nat → Option Nat
  /-- `axt_active_lane_map_at_height` of this block, and `world.axt_lane_map`. -/
  laneMap : List (Nat × Nat)
  worldLanes : List (Nat × Nat)
  slot : Nat
  uaidAccount : Nat → Option AccountId
  accounts : AccountId → Option Acct
  aliases : AccountId → List Alias
  /-- `space_directory_manifests`: UAID to data space to record. -/
  manifests : Table Nat (Table Nat Record)
  /-- `uaid_dataspaces`: UAID to its account and bound data spaces. -/
  bindings : Table Nat (AccountId × List Nat)
  scopes : AccountId → Option (List (Nat × Option Nat))
  axt : Nat → Option Axt
  counters : Nat → Option (Nat × Nat)

abbrev W := World State

/-! ## Publication permission -/

def permissionsOf (a : Authz) (who : AccountId) : List Perm :=
  a.direct who ++ (a.roles who).flatMap (fun r => (a.rolePerms r).getD [])

/-- `uaid_is_bound_to_account_domain`: scan of the account's aliases. `home` is the FI home seen. -/
def aliasScan (ds dom : Nat) : List Alias → Option Nat → Bool → Bool
  | [], _, matched => matched
  | x :: t, home, matched =>
    if !x.live || x.dataspace != ds then aliasScan ds dom t home matched
    else match x.domain with
      | none => aliasScan ds dom t home matched
      | some d =>
        if x.retailHome then
          if home.any (· != d) then false
          else aliasScan ds dom t (some (home.getD d)) (matched || d == dom)
        else aliasScan ds dom t home (matched || d == dom)

def boundToDomain (s : State) (uaid dom : Nat) : Bool :=
  match s.domainSpace dom, s.uaidAccount uaid with
  | some ds, some a => aliasScan ds dom (s.aliases a) none false
  | _, _ => false

def publishToken (ds : Nat) : Perm := ⟨"CanPublishSpaceDirectoryManifest", [ds]⟩
def publishUaidToken (ds uaid : Nat) : Perm := ⟨"CanPublishSpaceDirectoryManifestForUaid", [ds, uaid]⟩

def domainToken (s : State) (ds uaid : Nat) (p : Perm) : Bool :=
  p.name == "CanPublishSpaceDirectoryManifestForAccountDomain" && match p.scope with
    | [x, dom] => x == ds && boundToDomain s uaid dom
    | _ => false

/-- `has_publish_permission`. -/
def mayPublish (w : W) (a : AccountId) (ds uaid : Nat) : Bool :=
  (permissionsOf w.authz a).any fun p =>
    p == publishToken ds || p == publishUaidToken ds uaid || domainToken w.fam ds uaid p

/-! ## Derived tables -/

def Record.binds (r : Record) : Bool := r.active && r.manifest.hash != 0

/-- `rebuild_space_directory_bindings` for one UAID. -/
def boundSpaces (t : Table Nat Record) : List Nat :=
  (t.map (·.1)).filter (fun d => (Table.get t d).any (·.binds))

def deriveScope (s : State) (a : AccountId) : Option (List (Nat × Option Nat)) :=
  (s.accounts a).map fun x =>
    x.label.toList ++
      (((x.uaid.bind s.bindings.get).filter (fun b => b.1 == a)).elim [] fun b =>
        b.2.map (fun d => (d, none))) ++
      x.aliases ++ (if x.label.all (fun l => l.1 == 0) then [(0, none)] else [])

def refreshScope (s : State) (a : AccountId) : State :=
  { s with scopes := fun b => if b = a then deriveScope s a else s.scopes b }

def bind (s : State) (u : Nat) : State :=
  match s.uaidAccount u, s.manifests.get u with
  | some a, some t =>
    let ds := boundSpaces t
    refreshScope { s with
      bindings := if ds.isEmpty then s.bindings.del u else s.bindings.put u (a, ds) } a
  | some a, none => refreshScope { s with bindings := s.bindings.del u } a
  | none, _ => { s with bindings := s.bindings.del u }

/-- Binding records of one data space: (activation epoch, UAID, hash). -/
def candidates (s : State) (d : Nat) : List (Nat × Nat × Nat) :=
  s.manifests.filterMap fun e => match e.2.get d with
    | some r => if r.binds then some (r.activated.getD 0, e.1, r.manifest.hash) else none
    | none => none

/-- The newest activation wins; the largest UAID breaks ties (the last one in table order). -/
def newest : List (Nat × Nat × Nat) → Option (Nat × Nat × Nat)
  | [] => none
  | x :: t => match newest t with
    | none => some x
    | some y => if y.1 < x.1 ∨ (y.1 = x.1 ∧ y.2.1 < x.2.1) then some x else some y

def placeholder (s : State) (d : Nat) : Bool := s.bindings.any (fun e => e.2.2.contains d)

/-- The policy a rebuild derives for one data space. -/
def entry (s : State) (d : Nat) : Option Axt :=
  match Table.get s.worldLanes d with
  | none => none
  | some lane =>
    match newest (candidates s d) with
    | some c => some ⟨c.2.2, lane, ((s.counters d).map (·.2)).getD c.1, ((s.counters d).map (·.1)).getD 1, s.slot⟩
    | none => if placeholder s d then
        some ⟨0, lane, ((s.counters d).map (·.2)).getD 0, ((s.counters d).map (·.1)).getD 0, s.slot⟩
      else none

/-- Some active manifest exists, in any data space. -/
def State.anyActive (s : State) : Bool := s.manifests.any fun e => !(boundSpaces e.2).isEmpty

def State.derived (s : State) : Bool := s.worldLanes.any fun e => (entry s e.1).isSome

/-- `rebuild_axt_policies_from_space_directory`. -/
def rebuild (s : State) : State :=
  if s.worldLanes.isEmpty then { s with axt := fun _ => none }
  else if s.derived then
    { s with
      axt := entry s
      counters := fun d => match entry s d with
        | some p => if p.root != 0 && (s.counters d).isNone then some (1, if p.era = 0 then 1 else p.era)
          else s.counters d
        | none => s.counters d }
  else if s.anyActive then
    { s with axt := fun d => (s.axt d).filter (fun p => s.worldLanes.any (fun e => e.2 == p.lane)) }
  else { s with axt := fun _ => none }

/-- `StateTransaction::refresh_axt_policies_from_directory`. -/
def refresh (s : State) : State := rebuild { s with worldLanes := s.laneMap }

/-- The lifecycle event re-applies the record change, then rebuilds twice. -/
def eventRebuild (s : State) (u : Nat) : State := rebuild (rebuild (bind s u))

/-! ## Frames -/

@[simp] theorem rebuild_manifests (s : State) : (rebuild s).manifests = s.manifests := by
  unfold rebuild; repeat' split
  all_goals rfl
@[simp] theorem rebuild_bindings (s : State) : (rebuild s).bindings = s.bindings := by
  unfold rebuild; repeat' split
  all_goals rfl
@[simp] theorem rebuild_accounts (s : State) : (rebuild s).uaidAccount = s.uaidAccount := by
  unfold rebuild; repeat' split
  all_goals rfl
@[simp] theorem refresh_manifests (s : State) : (refresh s).manifests = s.manifests := rebuild_manifests _
@[simp] theorem refresh_bindings (s : State) : (refresh s).bindings = s.bindings := rebuild_bindings _
@[simp] theorem refresh_accounts (s : State) : (refresh s).uaidAccount = s.uaidAccount := rebuild_accounts _
@[simp] theorem bind_manifests (s : State) (u : Nat) : (bind s u).manifests = s.manifests := by
  unfold bind; split <;> rfl
@[simp] theorem bind_accounts (s : State) (u : Nat) : (bind s u).uaidAccount = s.uaidAccount := by
  unfold bind; split <;> rfl

/-- The binding row a rebuild leaves for `v`. -/
def bindRow (s : State) (u : Nat) : Option (AccountId × List Nat) :=
  match s.uaidAccount u, s.manifests.get u with
  | some a, some t => if (boundSpaces t).isEmpty then none else some (a, boundSpaces t)
  | _, _ => none

theorem bind_get (s : State) (u v : Nat) :
    (bind s u).bindings.get v = if u = v then bindRow s u else s.bindings.get v := by
  cases h₁ : s.uaidAccount u <;> cases h₂ : s.manifests.get u <;>
    simp [bind, bindRow, h₁, h₂, refreshScope]
  split <;> simp

theorem scope_without_manifest (s : State) (a : AccountId) (u : Nat)
    (owner : s.uaidAccount u = some a) (absent : s.manifests.get u = none) :
    (bind s u).scopes a = deriveScope (bind s u) a ∧ (bind s u).bindings.get u = none := by
  rw [bind_get]
  simp [bind, bindRow, owner, absent, refreshScope, deriveScope]

end Iroha.Isi.Identity.Space
