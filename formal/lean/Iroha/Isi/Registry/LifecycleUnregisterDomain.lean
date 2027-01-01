import Iroha.Isi.Registry.LifecycleDomainAccounts
import Iroha.Isi.Registry.LifecycleDomainMutation
import Iroha.Isi.Asset.RetailDayState

/-! Completed consensus-world projection of Unregister<Domain> on the Initial executor.
All business refusals precede permission teardown. Numeric representation agrees with
physical erasure under LifecycleDomainLedger.alignment. FastPQ candidate capture,
deferral and local storage admission are outside this projection. -/
namespace Iroha.Isi.Registry.LifecycleUnregisterDomain
open Metadata (Guards checks checks_ok checks_within)
open LifecycleDomainLabels (Domain)
open LifecycleDomainMutation (mutate result plan)
open Iroha.Isi.Asset
open LifecycleProjection (Slice)

structure State where
  world : LifecycleDomainMutation.State
  accounts : LifecycleDomainAccounts.Tables
  bondEscrow : AccountId
  slashReceiver : AccountId
  /-- Original governance-lock records grouped by referendum, with immutable custody terms. -/
  locks : List (List (AssetDefId × AccountId × AccountId))
  /-- All physical RWA identifiers in their storage order. -/
  rwas : List (Domain × Nat)

def tables : Slice State LifecycleDomainMutation.State where
  get := State.world
  set s t := {s with world := t}
  readSet _ _ := rfl
  setRead _ := rfl

def token (d : Domain) : Perm :=
  ⟨"CanUnregisterDomain", LifecycleDefinition.encodeString d.1 ++ LifecycleDefinition.encodeString d.2⟩

def retailGuards (t : RetailDay.Tables) (ds : List AssetDefId) : Guards :=
  if ds.isEmpty then [] else LifecycleDomainAccounts.readCheck (do
    for k in t.rowKeys do
      let some row ← RetailDay.checkedRow t k | throw .malformed
      if ds.contains row.definition then throw .policy)

def definitions (s : State) (l : Ledger) (ds : List AssetDefId) : Guards :=
  let q := s.world.quantity
  let f := q.first
  let last := q.last
  let held := fun d a => l.amount ⟨a,d,.global⟩ != 0
  [(!s.accounts.amx.any (fun r => r.escrows.any (fun (src,_,_) => ds.contains src.definition)),.policy)] ++
  retailGuards f.retail ds ++
  [(!(f.escrows.any fun (d,a,status) => ds.contains d && (status.active || held d a)),.policy),
   (!(f.vpn.any fun (d,a,active) => ds.contains d && (active || held d a)),.policy),
   (!(f.bonds.any fun (bond,pay) => ds.contains bond || ds.contains pay),.policy),
   (!(f.sccpRoutes.any fun asset => ds.contains asset),.policy),
   (!((last.stakeCustody ++ last.stakeReserves).any (fun k => ds.contains k.definition)),.policy),
   (!(ds.any (fun d => (last.gameAssetRefs d).getD 0 != 0)),.policy)] ++
  (if ds.isEmpty then [] else ds.flatMap (LifecycleRetention.typedControls f.transfers) ++
     LifecycleRetention.metadataControls f.transfers ds) ++
  LifecycleDomainAccounts.readCheck (LifecycleModeration.scanMany q.moderation l ds) ++
  LifecycleRetention.feeChecks q.fees ds ++
  ds.flatMap (fun d => LifecycleRetention.fxChecks q.fees d ++ LifecycleReserveRetention.soraFsChecks q.reserves.reserve d) ++
  ds.flatMap (LifecycleReserveRetention.kagemushaChecks q.reserves.permanent)

def lastDefinition (s : LifecycleRetention.Last) (d : AssetDefId) : Guards :=
  [(d != s.voting,.policy), (d != s.citizenship,.policy), (d != s.viralReward,.policy),
   (d != s.oracleReward,.policy), (d != s.oracleSlash,.policy), (d != s.oracleDisputeBond,.policy)] ++
  LifecycleRetention.monetary s.policies d ++
  [(!(s.agreements.any fun (cash,col) => cash == d || col == d),.policy),
   (!(s.settlements.any (·.any fun (src,dst) => src.definition == d || dst.definition == d)),.policy)] ++
  LifecycleRetention.nposGuards s d

def finalGuards (s : State) (d : Domain) (accts : List AccountId) (ds : List AssetDefId) : Guards :=
  let q := s.world.quantity
  LifecycleReserveRetention.privacyMany q.reserves.privacy ds ++
  accts.flatMap (fun a => [(a != s.bondEscrow && a != s.slashReceiver,.policy),
    (!(s.locks.any (·.any fun (_,bond,slash) => a == bond || a == slash)),.policy)]) ++
  ds.map (fun defn => (!(s.locks.any (·.any fun (id,_,_) => id == defn)),.policy)) ++
  [(!(s.rwas.any (·.1 == d)),.policy)] ++ ds.flatMap (lastDefinition q.last)

def accounts (s : State) (d : Domain) :=
  LifecycleDomainLabels.subjects (LifecycleDomainAccounts.worldLabels s.accounts s.world.labels) d

def guards (w : World State) (a : AccountId) (d : Domain) : Guards :=
  let s := w.fam
  let m := s.world
  let q := m.quantity
  let ids := accounts s d
  let ds := (plan m d).1
  Metadata.ownerOrToken q.first.context.genesis ((m.labels.domains d).map (·.owner)) a (token d) w ++
  LifecycleDomainAccounts.kaigi s.accounts m.labels d w.ledger w.authz ++
  ids.flatMap (LifecycleDomainAccounts.account s.accounts q.first w.ledger q.keys) ++
  definitions s w.ledger ds ++
  LifecycleDomainMutation.indexGuards (tables.project w) d ++ finalGuards s d ids ds

def completed (a : AccountId) (d : Domain) : Prog State Unit := do
  let w ← view
  checks (guards w a d)
  let (ds,ks) := plan w.fam.world d
  tables.lift (mutate d (accounts w.fam d) ds ks)

def successor (w v : World State) (d : Domain) : Prop :=
  let (ds,ks) := plan w.fam.world d
  ∃ m, result (tables.project w) m d (accounts w.fam d) ds ks ∧ v = tables.inject w.fam m

theorem completed_ok (a d) (w v : World State) : (completed a d).run w = .ok ((),v) ↔
    (∀ g ∈ guards w a d, g.1 = true) ∧ successor w v d := by
  isi_ok [completed,checks_ok,Slice.lift_ok,LifecycleDomainMutation.mutate_ok,successor]

theorem completed_within (a d) : (completed a d).Within LifecycleRetirement.budget := by
  unfold completed
  effects [checks_within,Slice.lift_within,LifecycleDomainMutation.mutate_within]

theorem authorized {w v a d} (h : (completed a d).run w = .ok ((),v)) :
    w.fam.world.quantity.first.context.genesis = true ∨ (w.fam.world.labels.domains d).map (·.owner) = some a ∨
    w.ledger.account a = true ∧ w.authz.holds a (token d) = true := by
  apply Metadata.ownerOrToken_authority
  intro g hg
  exact ((completed_ok ..).1 h).1 g (by simp [guards,hg])

end Iroha.Isi.Registry.LifecycleUnregisterDomain
