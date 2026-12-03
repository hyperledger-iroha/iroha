import Iroha.Isi.Asset.ControlsTypes

/-! Domain and asset-definition ownership. Both handlers update an owner row and its inverse
index. Domain transfers between distinct accounts also advance a Musubi generation. OwnerChanged
events carry the same destination; event emission is omitted. -/
namespace Iroha.Isi.Asset.Ownership

structure Owners (K : Type) where
  owner : K → Option AccountId
  index : AccountId → K → Bool

/-- Bound aliases in the reverse index, the primary label, and their authoritative SNS rows.
The last map decodes a domain label and the static data space alias to its canonical DomainId. -/
structure AliasTables where
  bound : AccountId → List Controls.Label
  primary : AccountId → Option Controls.Label
  directory : Controls.Directory
  now : UInt64
  domainId : Nat → String → Option Nat

structure State where
  domains : Owners Nat
  definitions : Owners AssetDefId
  generation : Nat → Option Nat
  aliases : Option AliasTables := none

def replace [DecidableEq K] (t : Owners K) (id : K) (src dst : AccountId) : Owners K where
  owner k := if k = id then some dst else t.owner k
  index a k := if k = id && a == dst then true else if k = id && a == src then false else t.index a k

def Consistent (t : Owners K) := ∀ a k, t.index a k = true ↔ t.owner k = some a

theorem replace_consistent [DecidableEq K] {t : Owners K} (h : Consistent t)
    (id : K) (src dst : AccountId) (hs : t.owner id = some src) :
    Consistent (replace t id src dst) := by
  intro a k
  by_cases hk : k = id <;> by_cases ha : a = dst <;> by_cases hb : a = src <;>
    simp_all [replace, Consistent] <;> grind

def Definition.after (s : State) (d : AssetDefId) (src dst : AccountId) :=
  {s with definitions := replace s.definitions d src dst}

/-- Before native lookup, the executor admits the declared source or the actual row owner. -/
def ownerGate (actor src : AccountId) (row : Option AccountId) : Prog State Unit :=
  if actor == src then pure () else do
    let owner ← expect row .notFound
    require (owner == actor) .unauthorized

def Definition.exec (actor src dst : AccountId) (d : AssetDefId) : Prog State Unit := do
  let w ← view
  ownerGate actor src (w.fam.definitions.owner d)
  require (w.ledger.account src) .notFound
  require (w.ledger.account dst) .notFound
  require (actor == src) .policy
  require (w.ledger.spec d).isSome .notFound
  let owner ← expect (w.fam.definitions.owner d) .notFound
  require (owner == src) .notFound
  setFam (Definition.after w.fam d src dst)

theorem Definition.ok_iff (actor src dst d w w') :
    (Definition.exec actor src dst d).run w = .ok ((), w') ↔
      w.ledger.account src ∧ w.ledger.account dst ∧ actor = src ∧ (w.ledger.spec d).isSome ∧
      w.fam.definitions.owner d = some src ∧ w' = {w with fam := after w.fam d src dst} := by
  by_cases h : actor = src
  · subst actor
    cases he : w.fam.definitions.owner d <;> simp [Definition.exec, ownerGate, he] <;> grind
  · have hn : (actor == src) = false := by simpa using h
    cases he : w.fam.definitions.owner d <;> simp [Definition.exec, ownerGate, hn, h, he] <;> grind

theorem Definition.within (actor src dst d) : (Definition.exec actor src dst d).Within Effects.tables := by
  unfold Definition.exec ownerGate
  effects

theorem Definition.authority (actor src dst d w w')
    (h : (Definition.exec actor src dst d).run w = .ok ((), w')) :
    w.fam.definitions.owner d = some actor := by
  obtain ⟨_, _, rfl, _, howner, _⟩ := (Definition.ok_iff ..).1 h
  exact howner

def validGeneration (old : Option Nat) : Bool :=
  (old.all (fun n => 2 ≤ n)) && old.getD 1 < 2^64 - 1

def Domain.after (s : State) (id : Nat) (src dst : AccountId) :=
  {s with
    domains := replace s.domains id src dst
    generation := fun k => if k = id && src != dst then some ((s.generation id).getD 1 + 1)
                           else s.generation k}

/-- Only an active lease whose forward index and rekey record agree on the live source can
contribute its alias domain to the executor's preflight. It checks the reverse index in order
before the primary label. The model covers completed alias reads. A malformed or locally
unavailable SNS read closes this fragment; the executor preserves its separate attempt diagnostic. -/
def aliasOwner (w : World State) (actor src : AccountId) : Except Err Bool := do
  let some a := w.fam.aliases | return false
  let rows := a.bound src
  for label in rows ++ ((a.primary src).filter (fun l => !rows.contains l)).toList do
    let space ← match Controls.resolveSpace a.directory label.space a.now with
      | .error .notFound => pure none
      | .error _ => throw .closed
      | .ok name => pure (some name)
    if let some name := space then
      let row ← (a.directory.lease label name).mapError (fun _ => Err.closed)
      if row.any (fun l => l.active a.now && l.owner == src) && w.ledger.account src &&
          a.directory.ownerIndex label == some src && a.directory.rekeyOwner label == some src then
        if let some d := label.domain then
          let staticName ← lookup (a.directory.staticAlias label.space) .policy
          let id ← lookup (a.domainId d staticName) .policy
          if (← lookup (w.fam.domains.owner id)) == actor then return true
  return false

def domainGate (w : World State) (actor src : AccountId) (id : Nat) : Prog State Unit :=
  if actor == src then pure () else do
    let byAlias ← readResult (aliasOwner w actor src)
    if !byAlias then ownerGate actor src (w.fam.domains.owner id)

def Domain.exec (actor src dst : AccountId) (id : Nat) : Prog State Unit := do
  let w ← view
  domainGate w actor src id
  require (w.ledger.account src) .notFound
  require (w.ledger.account dst) .notFound
  let owner ← expect (w.fam.domains.owner id) .notFound
  require (actor == src || owner == actor) .policy
  require (src == dst || validGeneration (w.fam.generation id)) .policy
  require (owner == src) .policy
  setFam (Domain.after w.fam id src dst)

theorem Domain.ok_iff (actor src dst id w w') :
    (Domain.exec actor src dst id).run w = .ok ((), w') ↔
      w.ledger.account src ∧ w.ledger.account dst ∧ w.fam.domains.owner id = some src ∧
      actor = src ∧ (src = dst ∨ validGeneration (w.fam.generation id)) ∧
      w' = {w with fam := after w.fam id src dst} := by
  by_cases h : actor = src
  · subst actor
    cases he : w.fam.domains.owner id <;> simp [Domain.exec, domainGate, he] <;> grind
  · have hn : (actor == src) = false := by simpa using h
    cases ha : aliasOwner w actor src with
    | error e => simp [Domain.exec, domainGate, readResult, h, hn, ha]
    | ok allowed =>
      cases allowed <;> cases he : w.fam.domains.owner id <;>
        simp [Domain.exec, domainGate, readResult, ownerGate, h, hn, ha, he] <;> grind

theorem Domain.within (actor src dst id) : (Domain.exec actor src dst id).Within Effects.tables := by
  unfold Domain.exec domainGate ownerGate
  effects [readResult_within]

theorem Domain.authority (actor src dst id w w')
    (h : (Domain.exec actor src dst id).run w = .ok ((),w')) :
    w.fam.domains.owner id = some actor := by
  obtain ⟨_, _, hh, rfl, _⟩ := (Domain.ok_iff ..).1 h
  exact hh

theorem Domain.generation_advance (actor src dst id w w')
    (h : (Domain.exec actor src dst id).run w = .ok ((),w')) (ne : src ≠ dst) :
    w'.fam.generation id = some ((w.fam.generation id).getD 1 + 1) := by
  obtain ⟨_, _, _, _, _, rfl⟩ := (Domain.ok_iff ..).1 h
  simp [after, ne]

/-- Every finite sequence of the two owner-index operations. -/
inductive Reach (initial : World State) : World State → Prop
  | initial : Reach initial initial
  | domain {w w'} (h : Reach initial w) (actor src dst id)
      (ok : (Domain.exec actor src dst id).run w = .ok ((),w')) : Reach initial w'
  | definition {w w'} (h : Reach initial w) (actor src dst id)
      (ok : (Definition.exec actor src dst id).run w = .ok ((),w')) : Reach initial w'

theorem Reach.index_agreement {w₀ w} (reachable : Reach w₀ w)
    (hd : Consistent w₀.fam.domains) (ha : Consistent w₀.fam.definitions) :
    Consistent w.fam.domains ∧ Consistent w.fam.definitions := by
  induction reachable with
  | initial => exact ⟨hd,ha⟩
  | domain _ _ _ _ _ h ih =>
    obtain ⟨_, _, hs, _, _, rfl⟩ := (Domain.ok_iff ..).1 h
    exact ⟨replace_consistent ih.1 _ _ _ hs, ih.2⟩
  | definition _ _ _ _ _ h ih =>
    obtain ⟨_, _, _, _, hs, rfl⟩ := (Definition.ok_iff ..).1 h
    exact ⟨ih.1, replace_consistent ih.2 _ _ _ hs⟩

isi "iroha.transfer" / "AssetDefinition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for Transfer<Account, AssetDefinitionId, Account>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_transfer_asset_definition(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_asset_definition_owner_index(",
    "crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn asset_definition_metadata_mut("]
  model := Definition.exec
  characterization := [Definition.ok_iff]
  effects := [Definition.within]
  authority := [Definition.authority]

isi "iroha.transfer" / "Domain" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for Transfer<Account, DomainId, Account>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_transfer_domain(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_any_alias_domain(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/state.rs::fn bound_account_aliases(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_account_alias(",
    "crates/iroha_core/src/sns.rs::pub fn active_account_alias_owner(",
    "crates/iroha_data_model/src/account/rekey.rs::pub fn domain_id(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_domain_owner_index("]
  model := Domain.exec
  characterization := [Domain.ok_iff]
  effects := [Domain.within]
  authority := [Domain.authority]
  invariant := [Domain.generation_advance]

end Iroha.Isi.Asset.Ownership
