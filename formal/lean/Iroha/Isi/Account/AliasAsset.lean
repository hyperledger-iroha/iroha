import Iroha.Isi.Account.AliasDirectory

/-! Setting the native asset-definition alias. A new grant and the grant on the displaced
namespace are checked independently. Both storage indexes, including the binding's timestamps,
are part of the successor state. -/
namespace Iroha.Isi.Account.Alias.Asset

structure Name where
  stem : String
  domain : Option String
  space : String
  deriving DecidableEq, Inhabited

structure Definition where
  owner : AccountId
  displayName : String
  domain : Option (String × String)
  deriving DecidableEq

structure Binding where
  alias : Name
  expiry : Option Nat
  grace : Option Nat
  bound : Nat
  deriving DecidableEq

structure State where
  directory : Directory
  genesis : Bool
  definitions : AssetDefId → Option Definition
  directHomes : AssetDefId → Option (DataSpaceId × Nat)
  incarnations : AssetDefId → Option Nat
  publicLane : DataSpaceId → Option Bool
  domains : String × String → Bool
  /-- Canonical construction of a fully qualified domain. -/
  validDomain : String × String → Bool
  bindings : AssetDefId → Option Binding
  owners : Name → Option AssetDefId

def home (s : State) (id : AssetDefId) (v : Definition) : Check (Option DataSpaceId) := do
  if let some (space, hash) := s.directHomes id then
    check (space.id != 0)
    -- Big-endian representation of the typed hash (low bit is its marker).
    check (hash / 2 != 0 && hash % 2 == 1)
    check (s.incarnations id == some hash)
    check v.domain.isNone
    return some space
  match v.domain with
  | none => return some ⟨0⟩
  | some (_, space) => s.directory.forward space

def restricted (s : State) (id : DataSpaceId) : Bool :=
  id.id != 0 && s.publicLane id != some true

def validateRoute (s : State) (n : Name) (homeId : Option DataSpaceId) : Check Unit := do
  let space ← need (← s.directory.forward n.space)
  if let some h := homeId then
    check (space == h || (!restricted s h && !restricted s space))
  if let some domain := n.domain then
    check (s.validDomain (domain, n.space)) .malformed
    check (s.domains (domain, n.space)) .notFound

def permission (scope : List Nat) : Perm := ⟨"CanManageAssetDefinitionAlias", scope⟩

def manage (w : World State) (a : AccountId) (id : AssetDefId) (n : Name) : Check Unit := do
  if w.fam.genesis then return
  let space ← need (← w.fam.directory.forward n.space)
  if let some domain := n.domain then check (w.fam.validDomain (domain, n.space)) .malformed
  let exact := [2, id.id, atom n.stem, atom n.space, space.id] ++ (n.domain.map atom).toList
  let scopePerm := match n.domain with
    | some domain => [1, atom domain, atom n.space]
    | none => [0, space.id]
  check (w.authz.holds a (permission exact) || w.authz.holds a (permission scopePerm)) .unauthorized

def grace (expiry : Nat) := min (2^64-1) (expiry + 369*60*60*1000)

def preflight (w : World State) (a : AccountId) (id : AssetDefId) (v : Definition)
    (n : Option Name) (expiry : Option Nat) : Check Unit := do
  if let some name := n then
    let lower := fun (x : String) => String.ofList (x.toList.map Char.toLower)
    check (lower name.stem == lower v.displayName)
  let h ← home w.fam id v
  if let some name := n then validateRoute w.fam name h
  if let some name := n then manage w a id name
  if let some old := w.fam.bindings id then
    if n != some old.alias then manage w a id old.alias
  if n.isSome then
    check (expiry.all (· > w.fam.directory.now)) .malformed
    -- The common storage boundary checks the complete generated lease window again.
    if let some e := expiry then check (e > w.fam.directory.now && grace e ≥ e)

def available (s : State) (id : AssetDefId) (n : Option Name) : Bool :=
  n.all (fun name => (s.owners name).all (· == id))

def after (s : State) (id : AssetDefId) (n : Option Name) (expiry : Option Nat) : State :=
  let old := (s.bindings id).map Binding.alias
  {s with
    bindings := put s.bindings id (n.map (fun name => ⟨name, expiry, expiry.map grace, s.directory.now⟩))
    owners := fun k => if n = some k then some id else if old = some k then none else s.owners k}

def exec (a : AccountId) (id : AssetDefId) (n : Option Name) (expiry : Option Nat) : Prog State Unit := do
  require (n.isSome || expiry.isNone) .malformed
  let w ← view
  let v ← expect (w.fam.definitions id) .notFound
  require (v.owner == a) .unauthorized
  readResult (preflight w a id v n expiry)
  require (available w.fam id n) .alreadyExists
  setFam (after w.fam id n expiry)

theorem exec_ok (a id n expiry) (w w' : World State) :
    (exec a id n expiry).run w = .ok ((), w') ↔
    (n.isSome = true ∨ expiry.isNone = true) ∧
    (∃ v, w.fam.definitions id = some v ∧ v.owner = a ∧ preflight w a id v n expiry = .ok ()) ∧
    available w.fam id n = true ∧ w' = {w with fam := after w.fam id n expiry} := by
  isi_ok [exec, readResult_ok]
  grind

theorem exec_authority (a id n expiry) (w w' : World State)
    (h : (exec a id n expiry).run w = .ok ((), w')) :
    ∃ v, w.fam.definitions id = some v ∧ v.owner = a := by
  obtain ⟨_, ⟨v, h, ha, _⟩, _⟩ := (exec_ok ..).mp h
  exact ⟨v,h,ha⟩

theorem exec_within (a id n expiry) : (exec a id n expiry).Within Effects.tables := by
  unfold exec; effects [readResult_within]

/-- Every durable binding points back to its own asset definition. -/
def Consistent (s : State) : Prop :=
  ∀ id b, s.bindings id = some b → s.owners b.alias = some id

theorem after_consistent {s : State} (hs : Consistent s) {id n expiry}
    (ha : available s id n = true) : Consistent (after s id n expiry) := by
  intro j b hj
  by_cases he : j = id
  · subst j
    cases n with
    | none => simp [after, put] at hj
    | some n => simp [after, put] at hj; subst b; simp [after]
  · have hj' : s.bindings j = some b := by simpa [after, put, he] using hj
    have hown := hs _ _ hj'
    have hnew : n ≠ some b.alias := by
      rintro rfl
      simp [available, hown] at ha
      exact he ha
    have hold : (s.bindings id).map Binding.alias ≠ some b.alias := by
      intro eq
      cases ho : s.bindings id with
      | none => simp [ho] at eq
      | some old =>
        have hn : old.alias = b.alias := by simpa [ho] using eq
        have eq' := hs _ _ ho
        rw [hn, hown] at eq'
        exact he (Option.some.inj eq')
    simpa only [after, if_neg hnew, if_neg hold] using hown

theorem exec_preserves (a id n expiry) (w w' : World State)
    (h : (exec a id n expiry).run w = .ok ((), w')) (hs : Consistent w.fam) :
    Consistent w'.fam := by
  obtain ⟨_, _, ha, rfl⟩ := (exec_ok ..).mp h
  exact after_consistent hs ha

inductive Reach (initial : World State) : World State → Prop
  | start : Reach initial initial
  | step {a : AccountId} {id : AssetDefId} {n expiry w w'} : Reach initial w → (exec a id n expiry).run w = .ok ((), w') → Reach initial w'

theorem reachable_unique {w₀ w : World State} (h₀ : Consistent w₀.fam) (h : Reach w₀ w)
    {i j b c} (hi : w.fam.bindings i = some b) (hj : w.fam.bindings j = some c)
    (halias : b.alias = c.alias) : i = j := by
  have hs : Consistent w.fam := by
    clear hi hj halias
    induction h with
    | start => exact h₀
    | step _ ok ih => exact exec_preserves _ _ _ _ _ _ ok ih
  have own := hs _ _ hi
  rw [halias, hs _ _ hj] at own
  exact (Option.some.inj own).symm

isi "iroha.asset_definition.alias.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for SetAssetDefinitionAlias",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn validate_alias_for_asset_definition(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn validate_asset_definition_alias_route(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_alias_namespace_matches_home(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn asset_definition_home_dataspace(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_authority_can_manage_asset_definition_alias(",
    "crates/iroha_core/src/state/direct_homes.rs::pub fn direct_home_dataspace(",
    "crates/iroha_core/src/alias/mod.rs::pub fn authority_can_manage_asset_definition_alias(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_dataspace_id_by_alias(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/state.rs::pub fn bind_asset_definition_alias(",
    "crates/iroha_core/src/state.rs::pub fn clear_asset_definition_alias(",
    "crates/iroha_core/src/state/alias_lease.rs::pub(super) fn violation("]
  model := exec
  characterization := [exec_ok]
  authority := [exec_authority]
  effects := [exec_within]
  invariant := [exec_preserves]

end Iroha.Isi.Account.Alias.Asset
