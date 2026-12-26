import Iroha.Isi.Account.RekeyRetention
import Iroha.Isi.Account.RekeyParliament
import Iroha.Isi.Account.RekeyDirectory
import Iroha.Isi.Account.RekeyLeases
import Iroha.Isi.Account.RekeyBalances
import Iroha.Isi.Account.RekeyRoles
import Iroha.Isi.Registry.AccountRemovalReferences

/-! Read-only account-ID relocation stages through the asset collision scan.
The Parliament component establishes the necessary consumer checks documented in
RekeyParliament. The terminal attempt reducer is a separate proof obligation; `RekeyTriggers`
holds the two trigger preflights. Scope ranges represent native BTreeMap iterators, including corrupt
index entries; all values come from one authoritative set of bindings and ledger. -/
namespace Iroha.Isi.Account.Rekey.Preflight
open Iroha.Isi.Account.Alias (Bindings Label Check check readResult readResult_ok readResult_within)
open Iroha.Isi.Registry

structure Codec where
  lease : Leases.Codec
  role : Roles.RoleName
  /-- Interning of the complete structured label, shared by both continuity maps. -/
  label : Label → Nat
  label_unique : ∀ a b, label a = label b → a = b

structure HistoryKeys where
  /-- Domain of the primary continuity table and domain of its reverse index. -/
  labels : List Label
  accounts : List AccountId

def predecessors (c : Codec) (b : Bindings) (domain : HistoryKeys) : LifecycleAccountHistory.History where
  rows := domain.labels.filterMap fun label =>
    (b.history label).map fun h =>
      (c.label label,⟨c.label h.label,h.previous,h.active,h.provenance⟩)
  reverse := domain.accounts.map fun a => (a,(b.byHistory a).map c.label)

structure State where
  sorafs : Retention.Authority
  retail : Retention.Retail
  custody : Retention.Custody
  bonds : Bonds.State
  historyKeys : HistoryKeys
  bindings : Bindings
  parliament : Parliament.State
  referenda : References.Referenda
  receipts : List Retention.Receipt
  privacy : LifecycleReserveRetention.Custody
  kaigi : Directory.Kaigi
  leases : Leases.Namespace
  /-- Finite key universe for the primary balance map, in its canonical iteration order.
  Values and presence are always re-read from the shared ledger. -/
  assetKeys : List AssetKey
  staking : References.PublicLane
  /-- Root fee and staking policies of the executing and pending parameter cuts. -/
  monetary : AccountRemoval.Monetary
  /-- The root selects typed Kaigi calls. -/
  typedCalls : Bool

/-- An operator cannot move a retained signer identity. A participant-lane hold
also pins the account owning its escrow. Nominator references still migrate. -/
def stakingClear (s : References.PublicLane) (old : AccountId) : Bool :=
  s.validators.all fun (key,v) =>
    let operator := key.2 == old
    let escrow := (s.custody.lookup key).any (fun (asset,_) => asset.account == old)
    !((operator || escrow) && v.laneHeld || operator && v.sccpHeld)

theorem retained_staking_blocks_rekey (s : References.PublicLane) (key v)
    (row : (key,v) ∈ s.validators) (active : v.laneHeld || v.sccpHeld) :
    stakingClear s key.2 = false := by
  simp only [stakingClear, Bool.eq_false_iff]
  intro h
  have hv := List.all_eq_true.mp h _ row
  simp only [beq_self_eq_true, Bool.true_or, Bool.true_and, active, Bool.not_true] at hv
  contradiction

def held (s : State) (l : Ledger) (old : AccountId) : List Partition :=
  s.assetKeys.filterMap fun k =>
    if k.account == old && (l.bal k).isSome then some ⟨k.definition,k.scope⟩ else none

theorem held_iff {s : State} {l : Ledger} {old : AccountId} (p : Partition) :
    p ∈ held s l old ↔ p.key old ∈ s.assetKeys ∧ (l.bal (p.key old)).isSome := by
  simp only [held,List.mem_filterMap]
  constructor
  · rintro ⟨⟨owner,d,scope⟩,hk,hs⟩
    split at hs
    · rename_i h
      obtain ⟨rfl,hb⟩ := Bool.and_eq_true_iff.mp h |>.imp_left beq_iff_eq.mp
      cases hs
      exact ⟨hk,hb⟩
    · cases hs
  · rintro ⟨hk,hb⟩
    exact ⟨p.key old,hk,by cases p; simp_all [Partition.key]⟩

structure Plan where
  jobs : List Leases.Job
  histories : List Iroha.Isi.Account.Alias.History
  assets : List Partition
  oldRole : RoleId
  newRole : RoleId

def scan (c : Codec) (w : World State) (old new : AccountId) (home : Option Nat) : Check Plan := do
  let s := w.fam
  let ps := held s w.ledger old
  let first : Retention.First :=
    ⟨s.sorafs,s.retail,s.custody,s.bonds,predecessors c s.bindings s.historyKeys,
      s.typedCalls⟩
  Retention.beforeParliament first w.ledger w.authz old new (ps.map Partition.definition)
  check (Parliament.clear s.parliament old)
  check (s.referenda.openOf new).isNone
  check (stakingClear s.staking old)
  check (s.monetary.rekeyClear old)
  check (Retention.receiptsClear s.receipts old)
  Retention.privacy s.privacy old
  if (Leases.labels s.bindings old).isEmpty then
    Directory.beforeAliasless ⟨w.ledger,w.authz,s.bindings⟩ s.kaigi old
  let (jobs,histories) ← Leases.plan c.lease s.leases s.bindings old new
  let oldRole := c.role home old
  let newRole := c.role home new
  check (oldRole == newRole || (w.authz.rolePerms newRole).isNone)
  return ⟨jobs,histories,ps,oldRole,newRole⟩

def exec (c : Codec) (old new : AccountId) (home : Option Nat) : Prog State Plan := do
  let w ← view
  let plan ← readResult (scan c w old new home)
  checkDestinations new plan.assets
  return plan

theorem exec_ok (c old new home) (w z : World State) (plan : Plan) :
    (exec c old new home).run w = .ok (plan,z) ↔
      scan c w old new home = .ok plan ∧
      (∀ p ∈ plan.assets, w.ledger.bal (p.key new) = none) ∧ z = w := by
  isi_ok [exec,readResult_ok]
  constructor
  · rintro ⟨p,hs,u,m,hd,rfl,rfl⟩
    cases u
    exact ⟨hs,(checkDestinations_ok ..).1 hd⟩
  · rintro ⟨hs,hd,rfl⟩
    exact ⟨plan,hs,(),_,(checkDestinations_ok ..).2 ⟨hd,rfl⟩,rfl,rfl⟩

theorem within (c old new home) : (exec c old new home).Within Effects.none := by
  unfold exec checkDestinations
  effects [readResult_within]

end Iroha.Isi.Account.Rekey.Preflight
