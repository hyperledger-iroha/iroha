import Iroha.Isi.Registry.PermissionAuthority

/-! Role permission edits, registration and deletion for the Initial-executor fragment
identified by `Cmd.covered`. Characterizations quantify over that fragment explicitly. -/

namespace Iroha.Isi.Registry.Permissions

namespace GrantRolePermission

def exec (who : AccountId) (r : RoleId) (p : Perm) : Prog State Unit :=
  (Cmd.content true r p).exec who

theorem characterization (who : AccountId) (r : RoleId) (p : Perm) (w w' : World State)
    (_scope : (Cmd.content true r p).covered w) :
    (exec who r p).run w = .ok ((),w') ↔
      (∀ g ∈ (Cmd.content true r p).guards who w, g.1 = true) ∧ w' = (Cmd.content true r p).after w :=
  exec_ok ..

theorem within (who : AccountId) (r : RoleId) (p : Perm) : (exec who r p).Within bounds := exec_within (.content true r p) who

theorem authority {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ (r ∈ w.authz.roles who ∨ ownerRevoke w true p = true) ∧
      ∃ rule, classify (Fee.normalizeRoleToken p) = some rule ∧
        delegated w who (Fee.normalizeRoleToken p) rule ⟨exchange true,none⟩ = .ok true :=
  content_authority h

theorem service_excluded {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) : w.fam.special.serviceScoped p = false := by
  have guard := native_of_ok (c := .content true r p) h (!w.fam.special.serviceScoped p,.policy)
    (by simp [Cmd.native, Reads.noRole])
  simpa using guard

theorem preserves {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) (live : LiveMembership w.authz) :
    LiveMembership w'.authz := live_preserved (c := .content true r p) h live

theorem scope_effect {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) :
    ∀ a q, q ≠ p ∨ r ∉ w.authz.roles a → w'.authz.holds a q = w.authz.holds a q := fun _ _ other => content_other_holds h other

theorem exact_content {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) (q : Perm) :
    q ∈ (w'.authz.rolePerms r).getD [] ↔ q = p ∨ q ∈ (w.authz.rolePerms r).getD [] := by
  simpa using (content_exact (give := true) (q := q) h)

isi "iroha.grant" / "RolePermission" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Grant<Permission, Role>",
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
    "crates/iroha_core/src/state.rs::pub(crate) fn accounts_with_role(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a,",
    "crates/iroha_data_model/src/role.rs::pub fn add_permission_with_epoch(",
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
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn permission_targets_enacted_validation_fee_payout_trigger(",
    "crates/iroha_core/src/runtime/state_row_permission.rs::pub(crate) fn guard_role_grant(",
    "crates/iroha_core/src/runtime/state_scope_permission.rs::pub(crate) fn guard_role_grant(",
    "crates/iroha_core/src/runtime/content_publish_permission.rs::pub(crate) fn guard_role_grant("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority, service_excluded]
  invariant := [preserves]
  property := [scope_effect, exact_content]

end GrantRolePermission

namespace RevokeRolePermission

def exec (who : AccountId) (r : RoleId) (p : Perm) : Prog State Unit :=
  (Cmd.content false r p).exec who

theorem characterization (who : AccountId) (r : RoleId) (p : Perm) (w w' : World State)
    (_scope : (Cmd.content false r p).covered w) :
    (exec who r p).run w = .ok ((),w') ↔
      (∀ g ∈ (Cmd.content false r p).guards who w, g.1 = true) ∧ w' = (Cmd.content false r p).after w :=
  exec_ok ..

theorem within (who : AccountId) (r : RoleId) (p : Perm) : (exec who r p).Within bounds := exec_within (.content false r p) who

theorem authority {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ (r ∈ w.authz.roles who ∨ ownerRevoke w false p = true) ∧
      ∃ rule, classify (Fee.normalizeRoleToken p) = some rule ∧
        delegated w who (Fee.normalizeRoleToken p) rule ⟨exchange false,none⟩ = .ok true :=
  content_authority h

theorem preserves {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) (live : LiveMembership w.authz) :
    LiveMembership w'.authz := live_preserved (c := .content false r p) h live

theorem scope_effect {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) :
    ∀ a q, q ≠ p ∨ r ∉ w.authz.roles a → w'.authz.holds a q = w.authz.holds a q := fun _ _ other => content_other_holds h other

theorem exact_content {who : AccountId} {r : RoleId} {p : Perm} {w w' : World State}
    (h : (exec who r p).run w = .ok ((),w')) (q : Perm) :
    q ∈ (w'.authz.rolePerms r).getD [] ↔ q ∈ (w.authz.rolePerms r).getD [] ∧ q ≠ p := by
  simpa using (content_exact (give := false) (q := q) h)

isi "iroha.revoke" / "RolePermission" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Revoke<Permission, Role>",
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
    "crates/iroha_core/src/state.rs::pub(crate) fn accounts_with_role(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a,",
    "crates/iroha_data_model/src/role.rs::pub fn add_permission_with_epoch(",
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
  property := [scope_effect, exact_content]

end RevokeRolePermission

namespace RegisterRole

def exec (who : AccountId) (r : RoleId) (a : AccountId) (ps : List Perm) : Prog State Unit :=
  (Cmd.register r a ps).exec who

theorem characterization (who : AccountId) (r : RoleId) (a : AccountId) (ps : List Perm) (w w' : World State)
    (_scope : (Cmd.register r a ps).covered w) :
    (exec who r a ps).run w = .ok ((),w') ↔
      (∀ g ∈ (Cmd.register r a ps).guards who w, g.1 = true) ∧ w' = (Cmd.register r a ps).after w :=
  exec_ok ..

theorem within (who : AccountId) (r : RoleId) (a : AccountId) (ps : List Perm) : (exec who r a ps).Within bounds := exec_within (.register r a ps) who

theorem authority {who : AccountId} {r : RoleId} {a : AccountId} {ps : List Perm} {w w' : World State}
    (h : (exec who r a ps).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ (w.authz.holds who (unitToken "CanManageRoles") = true ∧
      ∀ p ∈ ps, ∃ rule, classify (Fee.normalizeRoleToken p) = some rule ∧
        delegated w who (Fee.normalizeRoleToken p) rule ⟨.register,none⟩ = .ok true) :=
  register_authority h

theorem service_excluded {who : AccountId} {r : RoleId} {a : AccountId} {ps : List Perm}
    {w w' : World State} (h : (exec who r a ps).run w = .ok ((),w')) :
    ∀ p ∈ (w'.authz.rolePerms r).getD [], w.fam.special.serviceScoped p = false := by
  intro p hp
  obtain ⟨_, rfl⟩ := (exec_ok ..).1 h
  have mem : p ∈ w.fam.names.ordered (ps.map Fee.normalizeRoleToken).eraseDups := by
    simpa [Cmd.after, setMember, setContents] using hp
  have check : (!w.fam.special.serviceScoped p, Err.policy) ∈
      (w.fam.names.ordered (ps.map Fee.normalizeRoleToken).eraseDups).flatMap
        (fun q => w.fam.reads.noRole w.fam.special q ++ serviceGuard w.fam (protectedName q)) :=
    List.mem_flatMap.mpr ⟨p, mem, by simp [Reads.noRole]⟩
  have guard := native_of_ok (c := .register r a ps) h (!w.fam.special.serviceScoped p,.policy)
    (by simp only [Cmd.native, List.mem_append, check, or_true, true_or])
  simpa using guard

theorem preserves {who : AccountId} {r : RoleId} {a : AccountId} {ps : List Perm} {w w' : World State}
    (h : (exec who r a ps).run w = .ok ((),w')) (live : LiveMembership w.authz) :
    LiveMembership w'.authz := live_preserved (c := .register r a ps) h live

theorem scope_effect {who : AccountId} {r : RoleId} {a : AccountId} {ps : List Perm} {w w' : World State}
    (h : (exec who r a ps).run w = .ok ((),w')) :
    r ∈ w'.authz.roles a ∧ w'.authz.rolePerms r = some (ps.map Fee.normalizeRoleToken).eraseDups := by
  obtain ⟨_,rfl⟩ := (exec_ok ..).1 h
  simp [Cmd.after, setMember, setContents]

isi "iroha.register" / "Role" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Register<Role>",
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
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn normalize_role_permission_for_initial_executor(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub(crate) fn guard_role_grant(",
    "crates/iroha_core/src/runtime/soracloud_service_permission.rs::pub fn selected(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for Grant<RoleId, Account>",
    "crates/iroha_data_model/src/role.rs::pub fn ensure_permission_epochs(",
    "crates/iroha_core/src/executor.rs::fn is_reserved_multisig_role_id(",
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
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn permission_targets_enacted_validation_fee_payout_trigger(",
    "crates/iroha_core/src/runtime/state_row_permission.rs::pub(crate) fn guard_role_grant(",
    "crates/iroha_core/src/runtime/state_scope_permission.rs::pub(crate) fn guard_role_grant(",
    "crates/iroha_core/src/runtime/content_publish_permission.rs::pub(crate) fn guard_role_grant(",
    "crates/iroha_data_model/src/role.rs::pub fn add_permission_with_epoch("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority, service_excluded]
  invariant := [preserves]
  property := [scope_effect]

end RegisterRole

namespace UnregisterRole

def exec (who : AccountId) (r : RoleId) : Prog State Unit :=
  (Cmd.unregister r).exec who

theorem characterization (who : AccountId) (r : RoleId) (w w' : World State) :
    (exec who r).run w = .ok ((),w') ↔
      (∀ g ∈ (Cmd.unregister r).guards who w, g.1 = true) ∧ w' = (Cmd.unregister r).after w :=
  exec_ok ..

theorem within (who : AccountId) (r : RoleId) : (exec who r).Within bounds := exec_within (.unregister r) who

theorem authority {who : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who r).run w = .ok ((),w')) :
    w.fam.genesis = true ∨ w.ledger.account who = true ∧ w.authz.holds who (unitToken "CanManageRoles") = true :=
  unregister_authority h

theorem preserves {who : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who r).run w = .ok ((),w')) (live : LiveMembership w.authz) :
    LiveMembership w'.authz := live_preserved (c := .unregister r) h live

theorem scope_effect {who : AccountId} {r : RoleId} {w w' : World State}
    (h : (exec who r).run w = .ok ((),w')) :
    w'.authz.rolePerms r = none ∧ (∀ p, w'.fam.epoch r p = none) ∧
    (∀ a u, u ∈ w'.authz.roles a ↔ u ∈ w.authz.roles a ∧ u ≠ r) ∧
    w'.authz.direct = w.authz.direct ∧ (∀ a p, w'.authz.holds a p → w.authz.holds a p) := role_cascade h

isi "iroha.unregister" / "Role" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Unregister<Role>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn ensure_contract_code_management_permission_lifecycle(",
    "crates/iroha_core/src/executor.rs::fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn guard_role_mutation(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn protected_permission(",
    "crates/iroha_core/src/runtime.rs::pub fn sorafs_authority_enabled(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for Revoke<RoleId, Account>",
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
    "crates/iroha_core/src/sns.rs::pub fn active_dataspace_owner_by_id("]
  model := exec
  characterization := [characterization]
  effects := [within]
  authority := [authority]
  invariant := [preserves]
  property := [scope_effect]

end UnregisterRole

end Iroha.Isi.Registry.Permissions
