import Iroha.Isi.Registry.LifecycleDefinition
import Iroha.Isi.Registry.PermissionTables
import Iroha.Isi.Registry.TeardownLedger
import Iroha.Isi.Registry.LifecycleRetention
import Iroha.Isi.Registry.LifecycleMonetaryRetention
import Iroha.Isi.Registry.LifecycleReserveRetention
import Iroha.Isi.Registry.LifecycleModeration

/-! Post-retention mutation phase of Unregister<AssetDefinition>. This module begins after
all custody, monetary-policy and retention checks. Numeric write events model the original
business operation on completed local attempts. Optional quantity-capture archives and local
resource refusal are outside this projection. TotalQuantityChanged, AssetDeleted and
AssetDefinitionDeleted are consensus-visible output events. -/

namespace Iroha.Isi.Registry.LifecycleRetirement
open Iroha.Isi.Registry.Metadata (put)
open Iroha.Isi.Registry.Permissions (Tables)
open Iroha.Isi.Registry.Teardown (removeOne removeOne_ok Removed afterOne)
open Iroha.Isi.Registry.LifecycleDefinition (Alias Binding Domain Details)

/-- Canonically decoded token argument kinds consulted by Rust's TryFrom chain.
A malformed typed payload or an unrelated permission has no associated definition. -/
inductive Target where
  | definition (d : AssetDefId)
  | alias (d : AssetDefId)
  | domainOrSpaceAlias
  | mintTo (d : AssetDefId) (to : AccountId)
  | asset (k : AssetKey)
  | amx (debited : AssetKey)
  | settle (debited : AssetKey)
  | other

def associated (decode : Perm → Option Target) (d : AssetDefId) (p : Perm) : Bool :=
  match decode p with
  | some (.definition id) => d == id &&
    ["CanUnregisterAssetDefinition","CanModifyAssetDefinitionMetadata","CanManageKagemushaWallet",
     "CanManageAssetDefinitionConfidentialPolicy","CanMintAssetWithDefinition","CanBurnAssetWithDefinition",
     "CanTransferAssetWithDefinition","CanModifyAssetMetadataWithDefinition","CanSetAssetTransferAvailability",
     "CanSetAssetTransferDailyLimit","CanSetAssetHoldingLimit"].contains p.name
  | some (.alias id) => p.name == "CanManageAssetDefinitionAlias" && d == id
  | some (.mintTo id _) => p.name == "CanMintAssetToAccount" && d == id
  | some (.asset k) => ["CanBurnAsset","CanTransferAsset","CanModifyAssetMetadata"].contains p.name &&
    d == k.definition
  | some (.amx k) => p.name == "CanPrepareAmx" && d == k.definition
  | some (.settle k) => p.name == "CanExecuteSettlement" && d == k.definition
  | _ => false

structure State where
  first : LifecycleRetention.FirstTables
  fees : LifecycleRetention.FeeTables
  moderation : LifecycleModeration.State
  reserves : LifecycleReserveRetention.State
  last : LifecycleRetention.Last
  perm : Tables
  decodeScope : Perm → Option Target
  /-- Exact keys of the physical balance table, in storage iteration order. -/
  keys : List AssetKey
  metadata : AssetKey → Option (List (String × String))
  /-- Reverse custody registry, including withdrawn facilities. -/
  producerCustody : AccountId → Bool
  definitionAsset : AssetKey → Bool
  count : AssetDefId → Option Nat
  holder : AssetDefId → AccountId → Bool
  nonzeroHolder : AssetDefId → AccountId → Bool
  domainAsset : Domain → AssetKey → Bool
  rows : AssetDefId → Option Details
  domains : AssetDefId → Option Domain
  byDomain : Domain → AssetDefId → Bool
  byOwner : AccountId → AssetDefId → Bool
  incarnation : AssetDefId → Option Nat
  directHome : AssetDefId → Option (Nat × Nat)
  transitionIndex : Nat → AssetDefId → Bool
  transitionCount : Nat → Option Nat
  aliases : Alias → Option AssetDefId
  bindings : AssetDefId → Option Binding
  zk : AssetDefId → Option String

def clean (s : State) (z : Authz) (d : AssetDefId) : Authz :=
  let erase := associated s.decodeScope d
  {z with direct := fun a => (z.direct a).filter (!erase ·),
          rolePerms := fun r => (z.rolePerms r).map (List.filter (!erase ·))}

def cleanAux (s : State) (z : Authz) (d : AssetDefId) : State :=
  let erase := associated s.decodeScope d
  let directChange := fun a => (z.direct a).any erase
  let roleChange := fun r => (z.rolePerms r).any (·.any erase)
  let z' := clean s z d
  let dirty := s.perm.dirty (fun a => directChange a || (z.roles a).any roleChange)
  {s with perm := {dirty with
    directRow := fun a => s.perm.directRow a && !(directChange a && (z'.direct a).isEmpty),
    epoch := fun r p => if roleChange r && !(z'.rolePerms r).any (·.contains p) then none
                          else s.perm.epoch r p}}

theorem clean_holds (s : State) (z : Authz) (d : AssetDefId) (a : AccountId) (p : Perm) :
    (clean s z d).holds a p = true ↔ z.holds a p = true ∧ associated s.decodeScope d p = false := by
  simp only [Authz.holds, clean, Bool.or_eq_true, List.contains_iff_mem, List.mem_filter,
    List.any_eq_true, Bool.not_eq_true']
  constructor
  · rintro (⟨hp,h⟩ | ⟨r,hr,hs⟩)
    · exact ⟨Or.inl hp,h⟩
    · cases e : z.rolePerms r with
      | none => simp [e] at hs
      | some ps =>
        simp [e] at hs
        exact ⟨Or.inr ⟨r,hr,by simpa [e] using hs.1⟩, hs.2⟩
  · rintro ⟨hp,h⟩
    rcases hp with acc | ⟨r,hr,hp⟩
    · exact Or.inl ⟨acc,h⟩
    · refine Or.inr ⟨r,hr,?_⟩
      cases e : z.rolePerms r <;> simp_all

def subtractCount (n : Option Nat) : Option Nat :=
  n.bind (fun x => if x == 1 then none else some (x - 1))

def eraseIndexes (s : State) (l : Ledger) (k : AssetKey) : State :=
  let s := {s with metadata := put s.metadata k none}
  if (l.bal k).isNone then s else
  let keys := s.keys.filter (· != k)
  let rest := keys.filter (fun j => j.definition == k.definition && j.account == k.account)
  let remaining := rest.any fun j => (l.bal j).isSome
  let positive := rest.any fun j => l.amount j > 0
  let d := k.definition
  {s with keys, count := if s.definitionAsset k then put s.count d (subtractCount (s.count d)) else s.count,
          definitionAsset := put s.definitionAsset k false,
          domainAsset := (s.domains d).elim s.domainAsset (fun dm => put s.domainAsset dm (put (s.domainAsset dm) k false)),
          holder := if remaining then s.holder else put s.holder d (put (s.holder d) k.account false),
          nonzeroHolder := put s.nonzeroHolder d (put (s.nonzeroHolder d) k.account positive)}

/-- Checked counter arithmetic. Rust traps on corrupt missing or zero counts. The model
maps such a trap to the arithmetic failure of this local projection. -/
def countSafe (s : State) (l : Ledger) (k : AssetKey) : Bool :=
  (l.bal k).isNone || !s.definitionAsset k || (s.count k.definition).any (· > 0)

def eraseKeys : List AssetKey → Prog State Unit
  | [] => pure ()
  | k :: ks => do
    let w ← view
    require (!w.fam.producerCustody k.account) .policy
    removeOne k
    require (countSafe w.fam w.ledger k) .arithmetic
    setFam (eraseIndexes w.fam w.ledger k)
    eraseKeys ks

def eraseImage : List AssetKey → World State → World State
  | [], w => w
  | k :: ks, w => eraseImage ks {w with ledger := afterOne w.ledger k, fam := eraseIndexes w.fam w.ledger k}

def countsSafe : List AssetKey → World State → Prop
  | [], _ => True
  | k :: ks, w => w.fam.producerCustody k.account = false ∧ countSafe w.fam w.ledger k = true ∧
      countsSafe ks {w with ledger := afterOne w.ledger k, fam := eraseIndexes w.fam w.ledger k}

theorem erase_ok (ks : List AssetKey) (w v : World State) {u : Unit} :
    (eraseKeys ks).run w = .ok (u,v) ↔
    Teardown.CanRemove ks w.ledger ∧ countsSafe ks w ∧ v = eraseImage ks w := by
  cases u
  induction ks generalizing w with
  | nil => isi_ok [eraseKeys, eraseImage, countsSafe, Teardown.CanRemove]
  | cons k ks ih => isi_ok [eraseKeys, eraseImage, countsSafe, Teardown.CanRemove, removeOne_ok, ih] <;> grind

def finalTables (s : State) (d : AssetDefId) : State :=
  let row := s.rows d
  let dom := s.domains d
  let pending := row.bind Details.pending
  let b := s.bindings d
  {s with
    rows := put s.rows d none, domains := put s.domains d none,
    byDomain := dom.elim s.byDomain (fun dm => put s.byDomain dm (put (s.byDomain dm) d false)),
    byOwner := row.elim s.byOwner (fun r => put s.byOwner r.owner (put (s.byOwner r.owner) d false)),
    directHome := put s.directHome d none, incarnation := put s.incarnation d none,
    transitionIndex := pending.elim s.transitionIndex (fun n => put s.transitionIndex n (put (s.transitionIndex n) d false)),
    transitionCount := pending.elim s.transitionCount (fun n => if s.transitionIndex n d
      then put s.transitionCount n (subtractCount (s.transitionCount n)) else s.transitionCount),
    bindings := put s.bindings d none,
    aliases := b.elim s.aliases (fun binding => put s.aliases binding.alias none),
    zk := put s.zk d none}

def selected (w : World State) (d : AssetDefId) : List AssetKey :=
  w.fam.keys.filter (fun k => k.definition == d && (w.ledger.bal k).isSome)

def postClean (w : World State) (d : AssetDefId) : World State :=
  {w with fam := cleanAux w.fam w.authz d, authz := clean w.fam w.authz d}

def homeCoherent (w : World State) (d : AssetDefId) : Bool :=
  (w.fam.directHome d).all (fun (inc,_) => (w.ledger.spec d).isSome && w.fam.incarnation d == some inc)

def transitionCountSafe (s : State) (d : AssetDefId) : Bool :=
  ((s.rows d).bind LifecycleDefinition.Details.pending).all fun h =>
    !s.transitionIndex h d || (s.transitionCount h).any (· > 0)

def retireLedger (d : AssetDefId) : Prog State Unit := ledger (.retire d)

def retiredLedger (l : Ledger) (d : AssetDefId) : Ledger :=
  {l with spec := put l.spec d none, bal := fun k => if k.definition = d then none else l.bal k,
          supply := put l.supply d 0}

theorem retire_ok (d : AssetDefId) (w v : World State) {u : Unit} :
    (retireLedger d).run w = .ok (u,v) ↔ (w.ledger.spec d).isSome = true ∧
      v = {w with ledger := retiredLedger w.ledger d} := by
  cases u
  cases h : w.ledger.spec d with
  | none => simp [retireLedger, LedgerEvent.apply, h]
  | some spec =>
    simp only [retireLedger, run_ledger, LedgerEvent.apply, h, Option.isNone_some, Bool.false_eq_true,
      if_false, Except.ok.injEq, Prod.mk.injEq, true_and, Option.isSome_some]
    exact eq_comm

def suffix (d : AssetDefId) : Prog State Unit := do
  let w ← view
  setAuthz (clean w.fam w.authz d)
  setFam (cleanAux w.fam w.authz d)
  eraseKeys (selected w d)
  let m ← view
  require (homeCoherent m d) .policy
  retireLedger d
  require (transitionCountSafe m.fam d) .arithmetic
  setFam (finalTables m.fam d)

def after (w : World State) (d : AssetDefId) : World State :=
  let m := eraseImage (selected w d) (postClean w d)
  {m with ledger := retiredLedger m.ledger d, fam := finalTables m.fam d}

def accepted (w : World State) (d : AssetDefId) : Prop :=
  let m := eraseImage (selected w d) (postClean w d)
  Teardown.CanRemove (selected w d) w.ledger ∧ countsSafe (selected w d) (postClean w d) ∧
    homeCoherent m d = true ∧ (m.ledger.spec d).isSome = true ∧ transitionCountSafe m.fam d = true

theorem suffix_ok (w v : World State) (d : AssetDefId) :
    (suffix d).run w = .ok ((),v) ↔ accepted w d ∧ v = after w d := by
  isi_ok [suffix, accepted, after, erase_ok, retire_ok, postClean]

def budget : Effects := { fam := true, authz := true, burns := true, retires := true }

theorem removeOne_within (k : AssetKey) : (removeOne (σ := State) k).Within budget := by
  unfold removeOne
  effects

theorem erase_within (ks : List AssetKey) : (eraseKeys ks).Within budget := by
  induction ks with
  | nil => exact Prog.Within.pure ()
  | cons k ks ih => unfold eraseKeys; effects [removeOne_within,ih]

theorem suffix_within (d : AssetDefId) : (suffix d).Within budget := by
  unfold suffix retireLedger
  effects [erase_within]

theorem erase_authz (ks : List AssetKey) (w : World State) : (eraseImage ks w).authz = w.authz := by
  induction ks generalizing w with
  | nil => rfl
  | cons k ks ih => exact ih _

theorem suffix_permissions {u v : World State} {d : AssetDefId} (h : (suffix d).run u = .ok ((),v))
    (a : AccountId) (p : Perm) :
    v.authz.holds a p = true ↔ u.authz.holds a p = true ∧ associated u.fam.decodeScope d p = false := by
  obtain ⟨_,rfl⟩ := (suffix_ok ..).1 h
  simpa [after, erase_authz, postClean] using clean_holds u.fam u.authz d a p

theorem erased_supply {u v : World State} {d : AssetDefId} (h : (suffix d).run u = .ok ((),v)) :
    v.ledger.supply d = 0 ∧ ∀ k, k.definition = d → v.ledger.bal k = none := by
  obtain ⟨_,rfl⟩ := (suffix_ok ..).1 h
  exact ⟨by simp [after, retiredLedger, put], fun k hk => by simp [after, retiredLedger, hk]⟩

theorem erase_ledger (ks : List AssetKey) (w : World State) :
    (eraseImage ks w).ledger = Teardown.afterKeys ks w.ledger := by
  induction ks generalizing w with
  | nil => rfl
  | cons k ks ih => exact ih _

theorem erase_keeps_other (ks : List AssetKey) (w : World State) (d other : AssetDefId)
    (h : ∀ k ∈ ks, k.definition = d) (ne : other ≠ d) :
    (eraseImage ks w).ledger.supply other = w.ledger.supply other := by
  induction ks generalizing w with
  | nil => rfl
  | cons k ks ih =>
    have hk := h k (by simp)
    change (eraseImage ks _).ledger.supply other = _
    rw [ih _ (fun j hj => h j (by simp [hj]))]
    cases held : w.ledger.bal k <;> simp [afterOne, held, Teardown.eraseBalance,
      Ledger.setSupply, Ledger.setBal, hk, ne]

theorem other_balances {u v : World State} {d : AssetDefId} (h : (suffix d).run u = .ok ((),v))
    (k : AssetKey) (other : k.definition ≠ d) :
    v.ledger.bal k = u.ledger.bal k ∧ v.ledger.supply k.definition = u.ledger.supply k.definition := by
  obtain ⟨_,rfl⟩ := (suffix_ok ..).1 h
  have outside : k ∉ selected u d := by simp [selected, other]
  exact ⟨by simp [after, retiredLedger, erase_ledger, Teardown.exact_bal, postClean, other, outside],
    by simp [after, retiredLedger, put, other]
       exact erase_keeps_other _ _ d k.definition (by intro k hk; exact (by
         simpa [selected] using (List.mem_filter.mp hk).2 : k.definition = d ∧ (u.ledger.bal k).isSome = true).1) other⟩

inductive Step (ks : List AssetKey) : World State → World State → Prop
  | finish (d) (h : (suffix d).run u = .ok ((),v)) (covers : ∀ k ∈ touchedKeys ((suffix d).trace u), k ∈ ks) :
      Step ks u v

theorem reachable_backed {u v : World State} {ks : List AssetKey}
    (steps : Metadata.Reach (Step ks) u v) (nd : ks.Nodup) (initial : u.ledger.Backed ks) :
    v.ledger.Backed ks := by
  induction steps with
  | refl => exact initial
  | next _ step ih =>
    cases step with
    | finish d h covers => exact run_backed h nd covers ih

end Iroha.Isi.Registry.LifecycleRetirement
