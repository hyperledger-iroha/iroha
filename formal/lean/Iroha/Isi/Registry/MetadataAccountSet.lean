import Iroha.Isi.Registry.MetadataEnrollment

/-! Boxed account metadata, including native retail enrollment. The combined step relation uses
one shared account table for ordinary writes and removals. -/
namespace Iroha.Isi.Registry.Metadata.Retail

theorem preserves_record (a d k v) {w w' : World State}
    (h : (exec a d k v).run w = .ok ((),w')) (key : Nat) (r : Record)
    (old : w.fam.retail.records key = .value r) : w'.fam.retail.records key = .value r := by
  obtain ⟨_, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  by_cases ordinary : k ≠ Account.enrollment
  · simpa [successor, ordinary] using old
  have same : k = Account.enrollment := Classical.byContradiction ordinary
  subst k
  by_cases hit : key = w.fam.retail.codec.accountDigest d
  · have stored : saved w.fam.retail d = .value r := by simpa [saved, hit] using old
    simpa [successor, afterEnroll, stored, Cell.read] using old
  · simp only [successor, afterEnroll]
    split <;> try exact old
    split <;> try exact old
    split <;> try exact old
    by_cases held : (w.fam.retail.heads (walletKey w.fam.retail d)).present = true <;>
      simpa only [afterNew, held, Bool.false_eq_true, put, hit, ↓reduceIte] using old

/-- Admission refuses an issuer with only the domain-scoped registration token irrespective of
the active retail state and the proposed metadata value. -/
theorem issuer_only_counterexample (w : World State) (a d : AccountId) (domain : Nat) (v : String)
    (live : w.fam.base.ctx.genesis = false) (separate : a ≠ d) (existsA : w.ledger.account a = true)
    (onlyIssuer : w.authz.direct a = [⟨"CanRegisterAccount", [domain]⟩]) (noRoles : w.authz.roles a = []) :
    (exec a d Account.enrollment v).run w = .error .unauthorized := by
  simp [exec, update, guards, Account.admission, Account.permission, Account.multisig,
    Account.enrollment, project, live, separate, existsA, Authz.holds, onlyIssuer, noRoles, checks]

def erase (a d : AccountId) (k : String) : Prog State Unit :=
  update (fun w => Account.ordinaryGuards (project w) a d k none)
    (fun w => {w.fam with base := Account.after w.fam.base d k none})

/-- The removal step is exactly the projected registered removal with the retail tables framed. -/
theorem erase_eq (a d k) (w w' : World State) : (erase a d k).run w = .ok ((),w') ↔
    (Account.remove a d k).run (project w) = .ok ((),project w') ∧ w'.fam.retail = w.fam.retail := by
  rw [Account.remove_ok]
  unfold erase
  rw [update_ok]
  constructor
  · rintro ⟨g, rfl⟩
    exact ⟨⟨g,rfl⟩,rfl⟩
  · rintro ⟨⟨g,hp⟩,hr⟩
    refine ⟨g,?_⟩
    cases w with | mk l z s =>
      cases w' with | mk l' z' s' =>
        cases s with | mk b t =>
          cases s' with | mk b' t' =>
            simp only [project, World.mk.injEq] at hp
            obtain ⟨rfl,rfl,rfl⟩ := hp
            cases hr
            rfl

inductive Step : World State → World State → Prop
  | set (a d k v) (h : (exec a d k v).run w = .ok ((),w')) : Step w w'
  | remove (a d k) (h : (erase a d k).run w = .ok ((),w')) : Step w w'

/-- Every pre-existing decodable enrollment record is retained in every account metadata history,
including repeated enrollment, ordinary writes, and removals. -/
theorem reachable_records {w w' : World State} (h : Reach Step w w') (key : Nat) (r : Record)
    (old : w.fam.retail.records key = .value r) : w'.fam.retail.records key = .value r := by
  induction h with
  | refl => exact old
  | next _ hs ih =>
    cases hs with
    | set a d k v ex => exact preserves_record a d k v ex key r ih
    | remove a d k ex => simpa [((erase_eq _ _ _ _ _).1 ex).2] using ih

isi "iroha.set_key_value" / "Account" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for SetKeyValue<Account>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_account_metadata(",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn extract_account_metadata_target(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn is_reserved_multisig_metadata_key(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn enroll(",
    "crates/iroha_core/src/retail_fee.rs::fn world_read_error(",
    "crates/iroha_core/src/retail_fee.rs::fn invalid(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn ensure_not_rekeyed(",
    "crates/iroha_core/src/retail_fee.rs::pub fn is_account_issuer_for_primary_alias(",
    "crates/iroha_data_model/src/account/rekey.rs::pub fn domain_id(",
    "crates/iroha_core/src/retail_fee.rs::pub fn account_state(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/retail_fee.rs::fn registry(",
    "crates/iroha_core/src/retail_fee.rs::pub fn policy_at(",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyRegistryV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::fn validate_registry_entry_authorization(",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeParliamentAuthorizationV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeTreasuryPayoutBindingV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyRegistryV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyEntryV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeeRewardCustodyV1 {",
    "crates/iroha_data_model/src/validation_fee/retail.rs::impl RetailFeeScheduleV1 {",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn validate_retail_activation(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn honiara_month_bounds(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn enroll(account_id: AccountId,",
    "crates/iroha_core/src/retail_fee.rs::fn stored_balance(",
    "crates/iroha_core/src/retail_fee.rs::pub fn write_account(",
    "crates/iroha_core/src/retail_fee/reward_history.rs::pub(super) fn update(",
    "crates/iroha_core/src/retail_fee/reward_history.rs::pub fn ensure_reward_history_open(",
    "crates/iroha_core/src/retail_fee.rs::pub fn receipt_wallet_id(",
    "crates/iroha_core/src/retail_fee.rs::pub fn receipt_head(",
    "crates/iroha_core/src/retail_fee.rs::fn initialize_receipt_head(",
    "crates/iroha_core/src/retail_fee.rs::fn write_receipt_head(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::pub fn update_receipt_head_tree(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn update(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn store_branch(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn read_branch(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn expand("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [preserves_record, already_enrolled]
  property := [first_enrollment, issuer_only_counterexample]

end Iroha.Isi.Registry.Metadata.Retail
