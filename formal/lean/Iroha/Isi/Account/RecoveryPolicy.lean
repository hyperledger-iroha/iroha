import Iroha.Isi.Account.RecoveryState

/-! Policy configuration checks the named account's *primary* label; proposal and voting resolve
their supplied alias independently. Changing policy leaves the retained generation history intact.
Consensus events in this family copy the affected rows and are omitted from State. -/
namespace Iroha.Isi.Account.Recovery
open Iroha.Isi.Account.Alias (readResult readResult_ok readResult_within)

def authorize (who account : AccountId) : Prog State Unit := do
  let w ← view
  unless w.fam.genesis || who == account do
    require (w.ledger.account who) .notFound
    requirePerm who ⟨"CanReplaceAccountController",[account.id]⟩

theorem authorize_ok (who account : AccountId) (w w' : World State) {u : Unit} :
    (authorize who account).run w = .ok (u,w') ↔ manages w who account = true ∧ w' = w := by
  cases u
  by_cases hg : w.fam.genesis <;> by_cases he : who = account <;>
    cases ha : w.ledger.account who <;>
    cases hp : w.authz.holds who ⟨"CanReplaceAccountController",[account.id]⟩ <;>
    simp [authorize, manages, hg, he, ha, hp] <;> exact eq_comm

def Set.exec (who account : AccountId) (p : Policy) : Prog State Unit := do
  authorize who account
  let w ← view
  readResult (validate p)
  let n ← readResult (stable w account)
  require (!pending (w.fam.requests n)) .policy
  setFam (setPolicy w.fam n (some p))

def Clear.exec (who account : AccountId) : Prog State Unit := do
  authorize who account
  let w ← view
  let n ← readResult (stable w account)
  require (!pending (w.fam.requests n)) .policy
  require (w.fam.policies n).isSome .notFound
  setFam (setPolicy w.fam n none)

theorem Set.ok_iff (who account : AccountId) (p : Policy) (w w' : World State) :
    (Set.exec who account p).run w = .ok ((),w') ↔ manages w who account = true ∧
      validate p = .ok () ∧ ∃ n, stable w account = .ok n ∧ pending (w.fam.requests n) = false ∧
      w' = {w with fam := setPolicy w.fam n (some p)} := by
  isi_ok [Set.exec,authorize_ok,readResult_ok,exists_unit_ok]

theorem Clear.ok_iff (who account : AccountId) (w w' : World State) :
    (Clear.exec who account).run w = .ok ((),w') ↔ manages w who account = true ∧
      ∃ n, stable w account = .ok n ∧ pending (w.fam.requests n) = false ∧
      (w.fam.policies n).isSome = true ∧ w' = {w with fam := setPolicy w.fam n none} := by
  isi_ok [Clear.exec,authorize_ok,readResult_ok]

theorem Set.within (who account : AccountId) (p : Policy) :
    (Set.exec who account p).Within Effects.tables := by
  unfold Set.exec authorize
  effects [readResult_within]

theorem Clear.within (who account : AccountId) : (Clear.exec who account).Within Effects.tables := by
  unfold Clear.exec authorize
  effects [readResult_within]

theorem Set.authority (h : (Set.exec who account p).run w = .ok ((),z)) :
    manages w who account = true := ((ok_iff ..).1 h).1

theorem Clear.authority (h : (Clear.exec who account).run w = .ok ((),z)) :
    manages w who account = true := ((ok_iff ..).1 h).1

theorem Clear.history (h : (Clear.exec who account).run w = .ok ((),z)) :
    z.fam.requests = w.fam.requests := by
  obtain ⟨_, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  rfl

theorem Set.history (h : (Set.exec who account p).run w = .ok ((),z)) :
    z.fam.requests = w.fam.requests := by
  obtain ⟨_, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  rfl

isi "iroha.account.recovery.policy.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for SetAccountRecoveryPolicy",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_replace_account_controller_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_authority_has_exact_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn stable_recovery_alias(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn validate_recovery_policy(",
    "crates/iroha_data_model/src/account/recovery.rs::impl AccountRecoveryPolicy {",
    "crates/iroha_core/src/sns.rs::fn resolve_active_account_alias(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_owner(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_selector(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_literal(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::fn active_dataspace_record_id(",
    "crates/iroha_core/src/sns.rs::fn active_owner_by_selector(",
    "crates/iroha_core/src/sns.rs::fn record_by_selector(",
    "crates/iroha_core/src/sns.rs::fn decode_record_for_selector(",
    "crates/iroha_core/src/sns.rs::fn effective_status("]
  model := Set.exec
  characterization := [Set.ok_iff]
  effects := [Set.within]
  authority := [Set.authority]
  invariant := [Set.history]

isi "iroha.account.recovery.policy.clear" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for ClearAccountRecoveryPolicy",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_replace_account_controller_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_authority_has_exact_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn stable_recovery_alias(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_account_alias(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_owner(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_selector(",
    "crates/iroha_core/src/sns.rs::fn active_account_alias_literal(",
    "crates/iroha_core/src/sns.rs::fn resolve_active_dataspace_by_id(",
    "crates/iroha_core/src/sns.rs::fn active_dataspace_record_id(",
    "crates/iroha_core/src/sns.rs::fn active_owner_by_selector(",
    "crates/iroha_core/src/sns.rs::fn record_by_selector(",
    "crates/iroha_core/src/sns.rs::fn decode_record_for_selector(",
    "crates/iroha_core/src/sns.rs::fn effective_status("]
  model := Clear.exec
  characterization := [Clear.ok_iff]
  effects := [Clear.within]
  authority := [Clear.authority]
  invariant := [Clear.history]

end Iroha.Isi.Account.Recovery
