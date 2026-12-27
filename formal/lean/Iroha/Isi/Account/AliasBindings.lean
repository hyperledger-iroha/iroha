import Iroha.Isi.Account.AliasDirectory

/-! The account alias forward map, reverse indexes, account scope directory and typed
continuity records. Sets are represented extensionally by membership (or lists without
duplicates when a scan is needed). Reassigning an alias appends an alias-reassignment
provenance entry; it does not declare the two accounts to share a controller. -/
namespace Iroha.Isi.Account.Alias

structure Label where
  name : String
  domain : Option String
  space : DataSpaceId
  deriving DecidableEq, Inhabited

structure Resolved where
  label : Label
  spaceName : String
  deriving DecidableEq, Inhabited

def Resolved.target (a : Resolved) : Target :=
  ⟨a.spaceName, a.label.space, .account a.label.name a.label.domain⟩

structure History where
  label : Label
  active : AccountId
  previous : List AccountId
  /-- True for a controller rekey, false for alias reassignment. -/
  provenance : List Bool
  deriving DecidableEq

abbrev Domain := String × String
abbrev ScopeKey := DataSpaceId × String

structure ScopeEntry where
  spaces : List DataSpaceId
  keys : List ScopeKey
  deriving Inhabited

structure Dependency where
  kind : Nat
  domain : Domain
  key : String

structure Relay where
  relay : AccountId
  /-- Canonically decoded fields of the registration/feedback rows. -/
  bandwidth : Nat
  hpke : Nat

/-- Relevant projections of the tables visible to the binding and primary-label handlers. -/
structure Bindings where
  directory : Directory
  primaryLabel : AccountId → Option Label
  owner : Label → Option AccountId
  byOwner : AccountId → List Label
  history : Label → Option History
  byHistory : AccountId → List Label
  accountKey : AccountId → Option Nat
  uaid : AccountId → Option Nat
  uaidSpaces : Nat → List (DataSpaceId × List AccountId)
  scopeDirectory : AccountId → Option ScopeEntry
  scopeAccounts : ScopeKey → AccountId → Bool
  scopeCounts : ScopeKey → Option Nat
  recoveryPolicy : Label → Bool
  pendingRequest : Label → Bool
  kaigiDependencies : AccountId → List Dependency
  domainExists : Domain → Bool
  validDomain : Domain → Bool
  relayRegistration : Domain → String → Option (Option Relay)
  hpkeValid : Nat → Bool
  relayFeedback : Domain → String → Option (Nat × Option (AccountId × Option String))
  relayRegistrationKey : AccountId → Option String
  relayFeedbackKey : AccountId → Option String

def ListSet.insert [DecidableEq α] (xs : List α) (x : α) : List α :=
  if x ∈ xs then xs else x :: xs

def deriveEntry (s : Bindings) (id : AccountId) : ScopeEntry := Id.run do
  let primary : Option Label := s.primaryLabel id
  let aliases := primary.toList ++ s.byOwner id
  let membership : List (DataSpaceId × List AccountId) := ((s.uaid id).map s.uaidSpaces).getD []
  let spaces : List DataSpaceId := (aliases.map Label.space ++
    ((membership.filter (fun (e : DataSpaceId × List AccountId) => e.2.contains id)).map Prod.fst) ++
    (if primary.all (fun (a : Label) => a.space.id == 0) then [DataSpaceId.mk 0] else [])).eraseDups
  let keys := (aliases.filterMap (fun a => a.domain.map (fun d => (a.space,d)))).eraseDups
  return ⟨spaces, keys⟩

def refresh (s : Bindings) (id : AccountId) (existsAccount : Bool) : Bindings :=
  let old := ((s.scopeDirectory id).map ScopeEntry.keys).getD []
  let next := if existsAccount then some (deriveEntry s id) else none
  let keys := (next.map ScopeEntry.keys).getD []
  let remove := fun k => old.contains k && !keys.contains k
  let insert := fun k => keys.contains k && !old.contains k
  {s with
    scopeDirectory := put s.scopeDirectory id next
    scopeAccounts := fun k => if remove k then put (s.scopeAccounts k) id false
      else if insert k then put (s.scopeAccounts k) id true else s.scopeAccounts k
    scopeCounts := fun k =>
      if remove k && s.scopeAccounts k id then
        (s.scopeCounts k).bind (fun n => if n == 1 then none else some (n-1))
      else if insert k && !s.scopeAccounts k id then some ((s.scopeCounts k).getD 0 + 1)
      else s.scopeCounts k}

/-- Both writers check that the account exists. Recompute its routing scope from the
new primary, the current alias bindings and the account's UAID memberships. -/
def setPrimaryLabel (s : Bindings) (id : AccountId) (next : Option Label) : Bindings :=
  refresh {s with primaryLabel := put s.primaryLabel id next} id true

theorem setPrimaryLabel_scope (s : Bindings) (id : AccountId) (next : Option Label) :
    (setPrimaryLabel s id next).scopeDirectory id = some (deriveEntry (setPrimaryLabel s id next) id) := by
  simp [setPrimaryLabel,refresh,put,deriveEntry]

def bindLabel (l : Ledger) (s : Bindings) (k : Label) (a : AccountId) : Bindings := Id.run do
  let old := s.owner k
  let mut s := {s with owner := put s.owner k (some a)}
  if let some stale := old then
    s := {s with byOwner := put s.byOwner stale ((s.byOwner stale).erase k)}
    s := refresh s stale (l.account stale)
  s := {s with byOwner := put s.byOwner a (ListSet.insert (s.byOwner a) k)}
  return refresh s a (l.account a)

def reassigned (s : Bindings) (k : Label) (a : AccountId) : Check History := do
  let some h := s.history k | return ⟨k, a, [], []⟩
  check (h.label == k)
  check (h.provenance.length == h.previous.length)
  if h.active == a then return h
  return { h with
    active := a
    previous := h.previous ++ [h.active]
    provenance := h.provenance ++ [false] }

def replaceHistory (s : Bindings) (h : History) : Bindings :=
  let ids := fun (r : History) => r.active :: r.previous
  let old := ((s.history h.label).map ids).getD []
  {s with history := put s.history h.label (some h)
          byHistory := fun a =>
            let prev := s.byHistory a
            let removed := if old.contains a then prev.erase h.label else prev
            if (ids h).contains a then ListSet.insert removed h.label else removed}

namespace Rebind

def finish (w : World Bindings) (k : Label) (old next : AccountId) : Check Bindings :=
  if old = next then .ok w.fam else
  let bound := bindLabel w.ledger w.fam k next
  match reassigned bound k next with
  | .error e => .error e
  | .ok h => .ok (replaceHistory bound h)

def exec (a : AccountId) (alias : Resolved) (old next : AccountId) : Prog Bindings Unit := do
  let w ← view
  let r ← readResult (w.fam.directory.active alias.target)
  require (r.owner == a || alias.target.management w.authz a) .unauthorized
  let owner ← expect (w.fam.owner alias.label) .notFound
  require (owner == old) .policy
  require (w.ledger.account next) .notFound
  require (w.ledger.account old) .notFound
  require (w.fam.primaryLabel old != some alias.label) .policy
  let s ← readResult (finish w alias.label old next)
  setFam s

theorem exec_ok (a alias old next) (w w' : World Bindings) :
    (exec a alias old next).run w = .ok ((), w') ↔
    (∃ r, w.fam.directory.active alias.target = .ok r ∧
      (r.owner = a ∨ alias.target.management w.authz a = true)) ∧
    w.fam.owner alias.label = some old ∧ w.ledger.account next = true ∧
    w.ledger.account old = true ∧ w.fam.primaryLabel old ≠ some alias.label ∧
    ∃ s, finish w alias.label old next = .ok s ∧ w' = {w with fam := s} := by
  isi_ok [exec, readResult_ok]
  constructor
  · rintro ⟨r,hr,ha,who,hw,rfl,hnext,hold,hprim,hs⟩
    exact ⟨⟨r,hr,ha⟩,hw,hnext,hold,by simpa using hprim,hs⟩
  · rintro ⟨⟨r,hr,ha⟩,hw,hnext,hold,hprim,hs⟩
    exact ⟨r,hr,ha,old,hw,rfl,hnext,hold,by simpa using hprim,hs⟩

theorem authority (a alias old next) (w w' : World Bindings)
    (h : (exec a alias old next).run w = .ok ((),w')) :
    ∃ r, w.fam.directory.active alias.target = .ok r ∧
      (r.owner = a ∨ alias.target.management w.authz a = true) := (exec_ok ..).mp h |>.1

theorem within (a alias old next) : (exec a alias old next).Within Effects.tables := by
  unfold exec; effects [readResult_within]

theorem bind_owner (l : Ledger) (s : Bindings) (k : Label) (a : AccountId) :
    (bindLabel l s k a).owner = put s.owner k (some a) := by
  cases h : s.owner k <;> simp [bindLabel, h, refresh]

theorem owner_after (a alias old next) (w w' : World Bindings)
    (h : (exec a alias old next).run w = .ok ((),w')) :
    ∀ k, w'.fam.owner k = if k = alias.label then some next else w.fam.owner k := by
  obtain ⟨_, hold, _, _, _, s, hf, rfl⟩ := (exec_ok ..).mp h
  by_cases e : old = next
  · subst next
    simp [finish] at hf
    subst s
    intro k; split <;> simp_all
  · simp only [finish, if_neg e] at hf
    cases hr : reassigned (bindLabel w.ledger w.fam alias.label next) alias.label next with
    | error err => simp [hr] at hf
    | ok v =>
      simp [hr] at hf
      subst s
      intro k
      change (bindLabel w.ledger w.fam alias.label next).owner k = _
      rw [bind_owner]; rfl

isi "iroha.account.alias.rebind" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sns.rs::impl Execute for RebindAccountAlias",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn ensure_active_alias_record(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn ensure_alias_lifecycle_authority(",
    "crates/iroha_core/src/alias_setup.rs::fn validate_text_id_pair(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_dataspace_id_by_alias(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::pub fn effective_status(",
    "crates/iroha_core/src/alias/mod.rs::pub fn authority_can_manage_resolved_account_alias(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_account_alias_binding(",
    "crates/iroha_core/src/state.rs::fn refresh_account_scope_directory_entry(",
    "crates/iroha_core/src/state/account_scope_restore.rs::pub(super) fn entry<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn upsert_account_rekey_record(",
    "crates/iroha_data_model/src/account/rekey.rs::fn repoint_to_account_with_provenance(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_account_rekey_record("]
  model := exec
  characterization := [exec_ok]
  effects := [within]
  authority := [authority]
  invariant := [owner_after]

end Rebind
end Iroha.Isi.Account.Alias
