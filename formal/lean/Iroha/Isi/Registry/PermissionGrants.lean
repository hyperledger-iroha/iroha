import Iroha.Isi.Registry.PermissionAuthority
import Iroha.Isi.Registry.PermissionCoverage

/-! Account permission grants and role membership for the Initial-executor fragment
identified by `Cmd.covered`. Characterizations quantify over that fragment explicitly. -/

namespace Iroha.Isi.Registry.Permissions

namespace GrantPermission

def exec (who a : AccountId) (p : Perm) : Prog State Unit :=
  (Cmd.direct true a p).exec who

theorem characterization (who a : AccountId) (p : Perm) (w w' : World State)
    (_scope : (Cmd.direct true a p).covered w) :
    (exec who a p).run w = .ok ((),w') ↔
      (∀ g ∈ (Cmd.direct true a p).guards who w, g.1 = true) ∧ w' = (Cmd.direct true a p).after w :=
  exec_ok ..

theorem within (who a : AccountId) (p : Perm) : (exec who a p).Within bounds := exec_within (.direct true a p) who

theorem authority {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ ∃ rule, classify p = some rule ∧ delegated w who p rule ⟨exchange true,some a⟩ = .ok true :=
  direct_authority h

/-- The native issuer check also applies when Initial admits a genesis grant. -/
theorem service_issuer {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) (selected : w.fam.special.serviceScoped p = true) :
    (w.ledger.account who = true ∧ w.authz.holds who (unitToken "CanManageSoracloud") = true) ∧
      serviceIssuable w.fam p = true := by
  have guard := native_of_ok (c := .direct true a p) h
    (!w.fam.special.serviceScoped p || serviceMutationAllowed w who p false, .policy)
    (by simp [Cmd.native])
  simpa [selected, serviceMutationAllowed] using guard

theorem preserves {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) (live : LiveMembership w.authz) :
    LiveMembership w'.authz := live_preserved (c := .direct true a p) h live

theorem scope_effect {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) :
    ∀ b q, b ≠ a ∨ q ≠ p → w'.authz.holds b q = w.authz.holds b q := fun _ _ other => direct_no_escalation h other

theorem exact_direct {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) (b : AccountId) (q : Perm) :
    q ∈ w'.authz.direct b ↔ (b = a ∧ q = p) ∨ q ∈ w.authz.direct b := by
  simpa using (direct_exact (give := true) (b := b) (q := q) h)

isi "iroha.grant" / "Permission" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for Grant<Permission, Account>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_code_management_permission_lifecycle(",
    "crates/iroha_core/src/executor.rs::fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn guard_permission_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn protected_permission(",
    "crates/iroha_core/src/runtime.rs::pub fn sorafs_authority_enabled(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn selected_permission_mutation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_capability_root_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_permission_payload_constraints(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_asset_definition(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_permission_or_role_mutation(",
    "crates/iroha_core/src/state.rs::pub fn add_account_permission(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::fn is_idempotent_alias_permission(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_deployment_permission_mutation_allowed(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_entrypoint_authorization_mutation_allowed(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_runtime_permission_mutation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn invalid_initial_permission_payload(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn retained_contract_authorization_manifest<",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn contract_permission_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn contract_entrypoint_authorization_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn restricted_dataspace_read_owner(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) fn validate_selected_restricted_read_mutation(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn fetch_contract_lifecycle_binding<",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn get(world:",
    "crates/iroha_core/src/runtime/restricted_dataspace_read.rs::pub(crate) fn selected_for(",
    "crates/iroha_core/src/sns.rs::pub fn active_dataspace_owner_by_id(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_is_genesis_only(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_alias_scope_owned_by(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_scope_owned_by(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_scope(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_exact_grant_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_nft_transfer_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_trigger_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn content_publish_permission_issuer(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) const INITIAL_EXECUTOR_PERMISSION_NAMES:",
    "crates/iroha_core/src/executor.rs::const INITIAL_GENESIS_ONLY_PERMISSION_NAMES:",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_current(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_policy_record(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn policy_record_bare(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_mutation(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn mutation_bare(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn execution_under_policy(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn valid_head(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn valid_execution(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn after_execution(",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway/native.rs::pub fn validate(&self) -> Result<(), StreamTokenGatewayAdmissionErrorV1>",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway/native.rs::pub fn validate_replacement(",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway.rs::pub fn validate(self) -> Result<(), StreamTokenGatewayAdmissionErrorV1>",
    "crates/iroha_data_model/src/sorafs/reputation.rs::pub fn derive_stream_token_gateway_id_v1(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl SoracloudFheGovernancePermissionScopeV1 {",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn trigger_belongs_to(",
    "crates/iroha_core/src/sns.rs::pub fn active_domain_owner(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_account_permission_destination(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn decode_exact_amx_approval_permission(",
    "crates/iroha_core/src/runtime/state_row_permission.rs::pub(crate) fn guard_account_change(",
    "crates/iroha_core/src/runtime/state_scope_permission.rs::pub(crate) fn guard_account_change(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub(crate) fn guard_account_change(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn selected(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub fn soracloud_management_authority_is_authorized(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn active(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn token(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::fn revocable(",
    "crates/iroha_core/src/runtime/state_scope_permission.rs::pub(super) fn revocation_executable(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_can_enroll_dpn_account(",
    "crates/iroha_core/src/sns.rs::pub fn resolve_active_account_alias(",
    "crates/iroha_core/src/state.rs::fn bound_account_aliases(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn enacted_validation_fee_payout_runtime_permission_owner(",
    "crates/iroha_core/src/validation_fee.rs::fn validated_policy_registry_in_world<",
    "crates/iroha_core/src/validation_fee.rs::fn validate_registry_entry_governance<",
    "crates/iroha_core/src/validation_fee.rs::fn validate_parliament_authorization<",
    "crates/iroha_core/src/validation_fee.rs::fn payout_contract_permission(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn dedicated_payout_permission(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub fn fetch_manifest(",
    "crates/iroha_core/src/state/network_xor.rs::pub fn validate_network_xor_asset<",
    "crates/iroha_core/src/state/network_xor.rs::pub fn validate_xor_definition_shape<",
    "crates/iroha_core/src/alias/mod.rs::pub(crate) fn asset_definition_alias_permission_targets_active_binding(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn permission_targets_enacted_validation_fee_payout_trigger("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority, service_issuer]
  invariant := [preserves]
  property := [scope_effect, exact_direct]

end GrantPermission

namespace RevokePermission

def exec (who a : AccountId) (p : Perm) : Prog State Unit :=
  (Cmd.direct false a p).exec who

theorem characterization (who a : AccountId) (p : Perm) (w w' : World State)
    (_scope : (Cmd.direct false a p).covered w) :
    (exec who a p).run w = .ok ((),w') ↔
      (∀ g ∈ (Cmd.direct false a p).guards who w, g.1 = true) ∧ w' = (Cmd.direct false a p).after w :=
  exec_ok ..

theorem within (who a : AccountId) (p : Perm) : (exec who a p).Within bounds := exec_within (.direct false a p) who

theorem authority {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ ∃ rule, classify p = some rule ∧ delegated w who p rule ⟨exchange false,some a⟩ = .ok true :=
  direct_authority h

/-- Cleanup also accepts the parameter authority after the last manager has gone. -/
theorem service_revoker {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) (selected : w.fam.special.serviceScoped p = true) :
    w.authz.holds who (unitToken "CanSetParameters") = true ∨
      (w.ledger.account who = true ∧ w.authz.holds who (unitToken "CanManageSoracloud") = true) := by
  have guard := native_of_ok (c := .direct false a p) h
    (!w.fam.special.serviceScoped p || serviceMutationAllowed w who p true, .policy)
    (by simp [Cmd.native])
  simpa [selected, serviceMutationAllowed] using guard

theorem preserves {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) (live : LiveMembership w.authz) :
    LiveMembership w'.authz := live_preserved (c := .direct false a p) h live

theorem scope_effect {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) :
    ∀ b q, b ≠ a ∨ q ≠ p → w'.authz.holds b q = w.authz.holds b q := fun _ _ other => direct_no_escalation h other

theorem exact_direct {who a : AccountId} {p : Perm} {w w' : World State}
    (h : (exec who a p).run w = .ok ((),w')) (b : AccountId) (q : Perm) :
    q ∈ w'.authz.direct b ↔ q ∈ w.authz.direct b ∧ (b ≠ a ∨ q ≠ p) := by
  simpa using (direct_exact (give := false) (b := b) (q := q) h)

isi "iroha.revoke" / "Permission" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for Revoke<Permission, Account>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_code_management_permission_lifecycle(",
    "crates/iroha_core/src/executor.rs::fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn guard_permission_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn protected_permission(",
    "crates/iroha_core/src/runtime.rs::pub fn sorafs_authority_enabled(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn selected_permission_mutation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_capability_root_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_permission_payload_constraints(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_asset_definition(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_permission_or_role_mutation(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_revocation_allowed(",
    "crates/iroha_core/src/state.rs::pub fn remove_account_permission(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_deployment_permission_mutation_allowed(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_entrypoint_authorization_mutation_allowed(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_runtime_permission_mutation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn invalid_initial_permission_payload(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn retained_contract_authorization_manifest<",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn contract_permission_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn contract_entrypoint_authorization_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn restricted_dataspace_read_owner(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) fn validate_selected_restricted_read_mutation(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn fetch_contract_lifecycle_binding<",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn get(world:",
    "crates/iroha_core/src/runtime/restricted_dataspace_read.rs::pub(crate) fn selected_for(",
    "crates/iroha_core/src/sns.rs::pub fn active_dataspace_owner_by_id(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_is_genesis_only(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_alias_scope_owned_by(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_scope_owned_by(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_scope(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_exact_grant_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_nft_transfer_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_trigger_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn content_publish_permission_issuer(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) const INITIAL_EXECUTOR_PERMISSION_NAMES:",
    "crates/iroha_core/src/executor.rs::const INITIAL_GENESIS_ONLY_PERMISSION_NAMES:",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_current(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_policy_record(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn policy_record_bare(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_mutation(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn mutation_bare(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn execution_under_policy(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn valid_head(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn valid_execution(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn after_execution(",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway/native.rs::pub fn validate(&self) -> Result<(), StreamTokenGatewayAdmissionErrorV1>",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway/native.rs::pub fn validate_replacement(",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway.rs::pub fn validate(self) -> Result<(), StreamTokenGatewayAdmissionErrorV1>",
    "crates/iroha_data_model/src/sorafs/reputation.rs::pub fn derive_stream_token_gateway_id_v1(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl SoracloudFheGovernancePermissionScopeV1 {",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn trigger_belongs_to(",
    "crates/iroha_core/src/sns.rs::pub fn active_domain_owner(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_account_permission_destination(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn decode_exact_amx_approval_permission(",
    "crates/iroha_core/src/runtime/state_row_permission.rs::pub(crate) fn guard_account_change(",
    "crates/iroha_core/src/runtime/state_scope_permission.rs::pub(crate) fn guard_account_change(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub(crate) fn guard_account_change(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn selected(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub fn soracloud_management_authority_is_authorized(",
    "crates/iroha_core/src/runtime/state_scope_permission.rs::pub(super) fn revocation_executable(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn enacted_validation_fee_payout_runtime_permission_owner(",
    "crates/iroha_core/src/validation_fee.rs::fn validated_policy_registry_in_world<",
    "crates/iroha_core/src/validation_fee.rs::fn validate_registry_entry_governance<",
    "crates/iroha_core/src/validation_fee.rs::fn validate_parliament_authorization<",
    "crates/iroha_core/src/validation_fee.rs::fn payout_contract_permission(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn dedicated_payout_permission(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub fn fetch_manifest(",
    "crates/iroha_core/src/state/network_xor.rs::pub fn validate_network_xor_asset<",
    "crates/iroha_core/src/state/network_xor.rs::pub fn validate_xor_definition_shape<",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_root_authority("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority, service_revoker]
  invariant := [preserves]
  property := [scope_effect, exact_direct]

end RevokePermission

namespace GrantRole

def exec (who a : AccountId) (r : RoleId) : Prog State Unit :=
  (Cmd.membership true a r).exec who

theorem characterization (who a : AccountId) (r : RoleId) (w w' : World State)
    (_scope : (Cmd.membership true a r).covered w) :
    (exec who a r).run w = .ok ((),w') ↔
      (∀ g ∈ (Cmd.membership true a r).guards who w, g.1 = true) ∧ w' = (Cmd.membership true a r).after w :=
  exec_ok ..

theorem within (who a : AccountId) (r : RoleId) : (exec who a r).Within bounds := exec_within (.membership true a r) who

theorem authority {who a : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who a r).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ r ∈ w.authz.roles who ∧
      ∀ p ∈ (w.authz.rolePerms r).getD [], ∃ rule,
        classify (Fee.normalizeRoleToken p) = some rule ∧
        delegated w who (Fee.normalizeRoleToken p) rule ⟨exchange true,none⟩ = .ok true :=
  membership_authority h

theorem preserves {who a : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who a r).run w = .ok ((),w')) (live : LiveMembership w.authz) :
    LiveMembership w'.authz := live_preserved (c := .membership true a r) h live

theorem scope_effect {who a : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who a r).run w = .ok ((),w')) :
    ∀ b u, u ∈ w'.authz.roles b ↔ (b = a ∧ u = r) ∨ u ∈ w.authz.roles b := by
  intro b u
  simpa using (membership_exact (give := true) (b := b) (u := u) h)

theorem no_escalation {who a b : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who a r).run w = .ok ((),w')) (has : w'.authz.holds b p) :
    w.authz.holds b p ∨ (b = a ∧ ∃ ps, w.authz.rolePerms r = some ps ∧ p ∈ ps) := by
  simpa using (membership_no_escalation (give := true) h has)

isi "iroha.grant" / "Role" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for Grant<RoleId, Account>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_code_management_permission_lifecycle(",
    "crates/iroha_core/src/executor.rs::fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn guard_role_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn protected_permission(",
    "crates/iroha_core/src/runtime.rs::pub fn sorafs_authority_enabled(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn selected_permission_mutation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_capability_root_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_permission_payload_constraints(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_asset_definition(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_permission_or_role_mutation(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn normalize_role_permission_for_initial_executor(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub(crate) fn guard_role_grant(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn selected(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_deployment_permission_mutation_allowed(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_entrypoint_authorization_mutation_allowed(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_runtime_permission_mutation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn invalid_initial_permission_payload(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn retained_contract_authorization_manifest<",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn contract_permission_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn contract_entrypoint_authorization_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn restricted_dataspace_read_owner(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) fn validate_selected_restricted_read_mutation(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn fetch_contract_lifecycle_binding<",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn get(world:",
    "crates/iroha_core/src/runtime/restricted_dataspace_read.rs::pub(crate) fn selected_for(",
    "crates/iroha_core/src/sns.rs::pub fn active_dataspace_owner_by_id(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_is_genesis_only(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_alias_scope_owned_by(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_scope_owned_by(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_scope(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_exact_grant_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_nft_transfer_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_trigger_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn content_publish_permission_issuer(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) const INITIAL_EXECUTOR_PERMISSION_NAMES:",
    "crates/iroha_core/src/executor.rs::const INITIAL_GENESIS_ONLY_PERMISSION_NAMES:",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_current(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_policy_record(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn policy_record_bare(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_mutation(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn mutation_bare(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn execution_under_policy(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn valid_head(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn valid_execution(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn after_execution(",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway/native.rs::pub fn validate(&self) -> Result<(), StreamTokenGatewayAdmissionErrorV1>",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway/native.rs::pub fn validate_replacement(",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway.rs::pub fn validate(self) -> Result<(), StreamTokenGatewayAdmissionErrorV1>",
    "crates/iroha_data_model/src/sorafs/reputation.rs::pub fn derive_stream_token_gateway_id_v1(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl SoracloudFheGovernancePermissionScopeV1 {",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn trigger_belongs_to(",
    "crates/iroha_core/src/sns.rs::pub fn active_domain_owner("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
  invariant := [preserves]
  property := [scope_effect, no_escalation]

end GrantRole

namespace RevokeRole

def exec (who a : AccountId) (r : RoleId) : Prog State Unit :=
  (Cmd.membership false a r).exec who

theorem characterization (who a : AccountId) (r : RoleId) (w w' : World State)
    (_scope : (Cmd.membership false a r).covered w) :
    (exec who a r).run w = .ok ((),w') ↔
      (∀ g ∈ (Cmd.membership false a r).guards who w, g.1 = true) ∧ w' = (Cmd.membership false a r).after w :=
  exec_ok ..

theorem within (who a : AccountId) (r : RoleId) : (exec who a r).Within bounds := exec_within (.membership false a r) who

theorem authority {who a : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who a r).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ r ∈ w.authz.roles who ∧
      ∀ p ∈ (w.authz.rolePerms r).getD [], ∃ rule,
        classify (Fee.normalizeRoleToken p) = some rule ∧
        delegated w who (Fee.normalizeRoleToken p) rule ⟨exchange false,none⟩ = .ok true :=
  membership_authority h

theorem preserves {who a : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who a r).run w = .ok ((),w')) (live : LiveMembership w.authz) :
    LiveMembership w'.authz := live_preserved (c := .membership false a r) h live

theorem scope_effect {who a : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who a r).run w = .ok ((),w')) :
    ∀ b u, u ∈ w'.authz.roles b ↔ u ∈ w.authz.roles b ∧ (b ≠ a ∨ u ≠ r) := by
  intro b u
  simpa using (membership_exact (give := false) (b := b) (u := u) h)

theorem no_escalation {who a b : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who a r).run w = .ok ((),w')) (has : w'.authz.holds b p) :
    w.authz.holds b p = true := by
  simpa using (membership_no_escalation (give := false) h has)

isi "iroha.revoke" / "Role" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for Revoke<RoleId, Account>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_code_management_permission_lifecycle(",
    "crates/iroha_core/src/executor.rs::fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn guard_role_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn protected_permission(",
    "crates/iroha_core/src/runtime.rs::pub fn sorafs_authority_enabled(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn selected_permission_mutation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_capability_root_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_permission_payload_constraints(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_asset_definition(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_permission_or_role_mutation(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_revocation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn normalize_role_permission_for_initial_executor(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub(crate) fn guard_role_grant(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn selected(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_deployment_permission_mutation_allowed(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_entrypoint_authorization_mutation_allowed(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_runtime_permission_mutation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn invalid_initial_permission_payload(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn retained_contract_authorization_manifest<",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn contract_permission_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn contract_entrypoint_authorization_delegation_allowed(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn restricted_dataspace_read_owner(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) fn validate_selected_restricted_read_mutation(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn fetch_contract_lifecycle_binding<",
    "crates/iroha_core/src/smartcontracts/code/registered_manifest.rs::pub(crate) fn get(world:",
    "crates/iroha_core/src/runtime/restricted_dataspace_read.rs::pub(crate) fn selected_for(",
    "crates/iroha_core/src/sns.rs::pub fn active_dataspace_owner_by_id(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_permission_is_genesis_only(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_alias_scope_owned_by(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_scope_owned_by(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_scope(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_exact_grant_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_nft_transfer_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_trigger_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn content_publish_permission_issuer(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) const INITIAL_EXECUTOR_PERMISSION_NAMES:",
    "crates/iroha_core/src/executor.rs::const INITIAL_GENESIS_ONLY_PERMISSION_NAMES:",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_current(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_policy_record(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn policy_record_bare(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::pub fn read_mutation(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn mutation_bare(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn execution_under_policy(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn valid_head(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn valid_execution(",
    "crates/iroha_core/src/query/stream_token_gateway/storage.rs::fn after_execution(",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway/native.rs::pub fn validate(&self) -> Result<(), StreamTokenGatewayAdmissionErrorV1>",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway/native.rs::pub fn validate_replacement(",
    "crates/iroha_data_model/src/sorafs/stream_token_gateway.rs::pub fn validate(self) -> Result<(), StreamTokenGatewayAdmissionErrorV1>",
    "crates/iroha_data_model/src/sorafs/reputation.rs::pub fn derive_stream_token_gateway_id_v1(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl SoracloudFheGovernancePermissionScopeV1 {",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn trigger_belongs_to(",
    "crates/iroha_core/src/sns.rs::pub fn active_domain_owner(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_asset_definition_alias_namespace_root_authority("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
  invariant := [preserves]
  property := [scope_effect, no_escalation]

end RevokeRole

end Iroha.Isi.Registry.Permissions
