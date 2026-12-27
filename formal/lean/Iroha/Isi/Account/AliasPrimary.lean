import Iroha.Isi.Account.AliasRelay

/-! Primary-label compare-and-set and its agreement with additional-alias rebinding. -/
namespace Iroha.Isi.Account.Alias.Primary

def authorized (w : World Bindings) (a : AccountId) (alias : Option Resolved) : Check Unit := do
  if let some k := alias then
    let row ← w.fam.directory.active k.target
    check (row.owner == a || k.target.management w.authz a) .unauthorized

def domainOf (s : Bindings) (k : Label) : Check (Option Domain) := do
  let some d := k.domain | return none
  let space ← need (s.directory.byId k.space)
  check (s.validDomain (d,space)) .malformed
  return some (d,space)

def permitsChange (w : World Bindings) (id : AccountId) (old next : Option Label) : Check Unit := do
  if old == next then return
  if let some current := old then
    let prevDomain ← domainOf w.fam current
    let newDomain ← match next with
      | none => pure none
      | some k => domainOf w.fam k
    if let some d := prevDomain then RelayHome.allowed w id d newDomain
    check (!w.fam.pendingRequest current)
    check (!w.fam.recoveryPolicy current)

def finish (s : Bindings) (id : AccountId) (old next : Option Label) : Check Bindings :=
  if old = next then .ok s else
  let written := setPrimaryLabel s id next
  match next with
  | none => .ok written
  | some k =>
    match reassigned written k id with
    | .error e => .error e
    | .ok h => .ok (replaceHistory written h)

def bindingCheck (s : Bindings) (id : AccountId) (next : Option Resolved) : Bool :=
  next.all (fun k => s.owner k.label == some id)

def exec (a id : AccountId) (expected next : Option Resolved) : Prog Bindings Unit := do
  let w ← view
  require (w.ledger.account id) .notFound
  let old := w.fam.primaryLabel id
  require (old == expected.map Resolved.label) .policy
  readResult (authorized w a expected)
  readResult (authorized w a next)
  require (a == id || expected.isSome || next.isSome) .unauthorized
  require (bindingCheck w.fam id next) .policy
  readResult (permitsChange w id old (next.map Resolved.label))
  let s ← readResult (finish w.fam id old (next.map Resolved.label))
  setFam s

def Accepted (a id : AccountId) (expected next : Option Resolved) (w w' : World Bindings) : Prop :=
  w.ledger.account id = true ∧ w.fam.primaryLabel id = expected.map Resolved.label ∧
  authorized w a expected = .ok () ∧ authorized w a next = .ok () ∧
  ((a = id ∨ expected.isSome = true) ∨ next.isSome = true) ∧ bindingCheck w.fam id next = true ∧
  permitsChange w id (w.fam.primaryLabel id) (next.map Resolved.label) = .ok () ∧
  ∃ s, finish w.fam id (w.fam.primaryLabel id) (next.map Resolved.label) = .ok s ∧
    w' = {w with fam := s}

theorem exec_ok (a id expected next) (w w' : World Bindings) :
    (exec a id expected next).run w = .ok ((),w') ↔ Accepted a id expected next w w' := by
  isi_ok [exec, readResult_ok, Accepted]
  have one (v : Check Unit) : (∃ u, v = .ok u) ↔ v = .ok () := by grind
  simp only [one]

theorem within (a id expected next) : (exec a id expected next).Within Effects.tables := by
  unfold exec; effects [readResult_within]

theorem authorizes_row (w : World Bindings) (a : AccountId) (k : Resolved)
    (h : authorized w a (some k) = .ok ()) :
    ∃ r, w.fam.directory.active k.target = .ok r ∧ (r.owner = a ∨ k.target.management w.authz a = true) := by
  cases hr : w.fam.directory.active k.target with
  | error e => simp [authorized,hr,Bind.bind,Except.bind] at h
  | ok r =>
    refine ⟨r,rfl,?_⟩
    by_cases e : r.owner = a
    · exact Or.inl e
    · right; simpa [authorized,hr,check,Bind.bind,Except.bind,e] using h

theorem authority (a id expected next) (w w' : World Bindings)
    (h : (exec a id expected next).run w = .ok ((),w')) :
    (expected = none → next = none → a = id) ∧
    ∀ k, (expected = some k ∨ next = some k) → ∃ r, w.fam.directory.active k.target = .ok r ∧
      (r.owner = a ∨ k.target.management w.authz a = true) := by
  obtain ⟨_,_,h₁,h₂,h₃,_⟩ := (exec_ok ..).mp h
  constructor
  · rintro rfl rfl; simpa using h₃
  · intro k e
    rcases e with rfl | rfl
    · exact authorizes_row _ _ _ h₁
    · exact authorizes_row _ _ _ h₂

theorem finish_changed {s v : Bindings} {id : AccountId} {old next : Option Label}
    (changed : old ≠ next) (h : finish s id old next = .ok v) :
    v.owner = s.owner ∧ v.primaryLabel = put s.primaryLabel id next ∧
    v.scopeDirectory id = some (deriveEntry v id) := by
  cases next with
  | none =>
    simp [finish,changed] at h
    subst v
    exact ⟨rfl,rfl,setPrimaryLabel_scope s id none⟩
  | some k =>
    cases hr : reassigned (setPrimaryLabel s id (some k)) k id with
    | error e => simp [finish,changed,hr] at h
    | ok row =>
      simp [finish,changed,hr] at h
      subst v
      exact ⟨rfl,rfl,setPrimaryLabel_scope s id (some k)⟩

theorem finish_frame {s s' : Bindings} {id : AccountId} {next}
    (h : finish s id (s.primaryLabel id) next = .ok s') :
    s'.owner = s.owner ∧ s'.primaryLabel = put s.primaryLabel id next := by
  by_cases eq : s.primaryLabel id = next
  · simp [finish,eq] at h
    subst s'; refine ⟨rfl,?_⟩; funext k
    by_cases e : k = id <;> simp [put,e,eq]
  · obtain ⟨ho,hp,_⟩ := finish_changed eq h
    exact ⟨ho,hp⟩

/-- A successful promotion, replacement or clear repairs the subject's entry
even if the materialized directory differed from the input bindings. -/
theorem scope_after_change (a id expected next) (w v : World Bindings)
    (h : (exec a id expected next).run w = .ok ((),v))
    (changed : w.fam.primaryLabel id ≠ next.map Resolved.label) :
    v.fam.scopeDirectory id = some (deriveEntry v.fam id) := by
  obtain ⟨_,_,_,_,_,_,_,s,hf,rfl⟩ := (exec_ok ..).mp h
  exact (finish_changed changed hf).2.2

theorem new_primary (a id expected next) (w w' : World Bindings)
    (h : (exec a id expected next).run w = .ok ((),w')) :
    w'.fam.primaryLabel id = next.map Resolved.label ∧
    ∀ k, next = some k → w'.fam.owner k.label = some id := by
  obtain ⟨_,_,_,_,_,hb,_,s,hf,rfl⟩ := (exec_ok ..).mp h
  obtain ⟨hr,hw⟩ := finish_frame hf
  constructor
  · simp [hw,put]
  · rintro k rfl; simpa [hr,bindingCheck] using hb

isi "iroha.account.alias.primary.compare_and_set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sns.rs::impl Execute for CompareAndSetPrimaryAccountAlias",
    "crates/iroha_core/src/state.rs::pub(crate) fn set_account_primary_label(",
    "crates/iroha_core/src/state.rs::fn refresh_account_scope_directory_entry(",
    "crates/iroha_core/src/state.rs::fn derive_account_scope_directory_entry(",
    "crates/iroha_core/src/state.rs::fn replace_account_scope_accounts_index_entry(",
    "crates/iroha_core/src/state/account_scope_restore.rs::pub(super) fn entry<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn ensure_active_alias_record(",
    "crates/iroha_core/src/smartcontracts/isi/sns.rs::fn ensure_alias_lifecycle_authority(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn ensure_alias_can_change_recovery_binding(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn upsert_account_rekey_record(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_account_rekey_record(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn ensure_kaigi_relay_home_change_allowed(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn validate_indexed_kaigi_dependency(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn resolve_active_kaigi_account_with_graph(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_account_id_rekey_lineage("]
  model := exec
  characterization := [exec_ok]
  effects := [within]
  authority := [authority]
  invariant := [new_primary, scope_after_change]

end Iroha.Isi.Account.Alias.Primary
