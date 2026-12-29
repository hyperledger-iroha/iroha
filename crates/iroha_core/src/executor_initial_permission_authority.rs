fn initial_permission_is_genesis_only(permission: &Permission) -> bool {
    INITIAL_GENESIS_ONLY_PERMISSION_NAMES.contains(&permission.name())
}
fn invalid_initial_permission_payload(
    permission: &Permission,
    error: impl core::fmt::Debug,
) -> ValidationFail {
    ValidationFail::NotPermitted(format!(
        "{permission:?}: Invalid permission payload ({error:?})",
        permission = crate::stable_debug::Ascii(&permission),
        error = crate::stable_debug::Ascii(&error),
    ))
}
/// Decide a failed permission payload decode. An allocator refusal, or a ceiling of a live
/// enclosing scope, is this node's unfinished work: it defers. Every other error is the
/// committed refusal each node writes.
fn permission_payload_attempt_error(
    permission: &Permission,
    error: iroha_executor_data_model::TryFromDataModelObjectError,
) -> crate::execution_attempt::ExecutionAttemptError<ValidationFail> {
    use iroha_executor_data_model::TryFromDataModelObjectError::Deserialize;
    match error {
        Deserialize(error) if !cfg!(all(test, sumeragi_core_mutation = "HC30")) => {
            crate::execution_attempt::json_decode_attempt_error(error, |error| {
                invalid_initial_permission_payload(permission, Deserialize(error))
            })
        }
        error => invalid_initial_permission_payload(permission, error).into(),
    }
}
/// Decode `permission` as one exact token type. `None` is a completed answer: another
/// permission, or a payload every node finds malformed. A local refusal defers.
fn permission_token_attempt<T>(
    permission: &Permission,
) -> Result<Option<T>, crate::execution_attempt::ExecutionAttemptError<ValidationFail>>
where
    T: for<'a> TryFrom<
            &'a Permission,
            Error = iroha_executor_data_model::TryFromDataModelObjectError,
        >,
{
    use crate::execution_attempt::ExecutionAttemptError;
    match T::try_from(permission) {
        Ok(token) => Ok(Some(token)),
        Err(error) => match permission_payload_attempt_error(permission, error) {
            ExecutionAttemptError::Deferred(reason) => Err(ExecutionAttemptError::Deferred(reason)),
            ExecutionAttemptError::Rejected(_) => Ok(None),
        },
    }
}
fn validate_initial_permission_payload_constraints(
    permission: &Permission,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    macro_rules! validate_governance_selector {
        ($permission_ty:path) => {{
            let token = <$permission_ty>::try_from(permission)
                .map_err(|error| permission_payload_attempt_error(permission, error))?;
            if !iroha_data_model::governance::is_valid_governance_selector_v1(&token.referendum_id)
            {
                return Err(invalid_initial_permission_payload(
                    permission,
                    format!(
                        "referendum_id must match canonical governance selector V1 `{}`",
                        iroha_data_model::governance::GOVERNANCE_SELECTOR_V1_PATTERN
                    ),
                )
                .into());
            }
        }};
    }
    macro_rules! validate_exact_unit_permission {
        ($permission_ty:path) => {{
            let _ = <$permission_ty>::try_from(permission)
                .map_err(|error| permission_payload_attempt_error(permission, error))?;
        }};
    }
    macro_rules! validate_exact_deployment_permission {
        ($permission_ty:path) => {{
            let token = <$permission_ty>::try_from(permission)
                .map_err(|error| permission_payload_attempt_error(permission, error))?;
            if Permission::from(token) != *permission {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the exact deployment scope",
                )
                .into());
            }
        }};
    }
    match permission.name() {
        "CanReadCertifiedOriginals" => {
            validate_exact_unit_permission!(executor_permission::query::CanReadCertifiedOriginals)
        }
        "CanUseContractPermission" => validate_exact_deployment_permission!(
            executor_permission::smart_contract::CanUseContractPermission
        ),
        "CanGrantDpnUserForAccountDomain" => validate_exact_deployment_permission!(
            executor_permission::dpn::CanGrantDpnUserForAccountDomain
        ),
        "CanManageSmartContractCode"
        | "CanGrantSmartContractCodeManagement"
        | "CanManageSoracloud"
        | "CanBindSorafsAlias"
        | "CanDeclareSorafsCapacity"
        | "CanSubmitSorafsTelemetry"
        | "CanFileSorafsCapacityDispute"
        | "CanIssueSorafsReplicationOrder"
        | "CanSetSorafsPricing"
        | "CanSetSorafsReservePolicy"
        | "CanManageSorafsModeration"
        | "CanManageSorafsPopRegistry"
        | "CanOperateSorafsPopIssuer"
        | "CanUpsertSorafsProviderCredit"
        | "CanManageSorafsProofOutcomePolicy"
        | "CanManageSorafsReputationJournalPolicy"
        | "CanManageSorafsStreamTokenGateway"
        | "CanRecordSorafsReputationJournal"
        | "CanResolveSorafsCapacityDispute" => {
            if permission.payload() != &Json::new(()) {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the unit payload",
                )
                .into());
            }
        }
        "CanManageSorafsFinalPromotionCustody" => validate_exact_deployment_permission!(
            executor_permission::sorafs::CanManageSorafsFinalPromotionCustody
        ),
        "CanOperateSorafsFinalPromotion" => validate_exact_deployment_permission!(
            executor_permission::sorafs::CanOperateSorafsFinalPromotion
        ),
        "CanCheckSorafsFinalPromotion" => validate_exact_deployment_permission!(
            executor_permission::sorafs::CanCheckSorafsFinalPromotion
        ),
        "CanManageSorafsFinalPromotionAccountCustody" => validate_exact_deployment_permission!(
            executor_permission::sorafs::CanManageSorafsFinalPromotionAccountCustody
        ),
        "CanCheckSorafsFinalPromotionAccountCustody" => validate_exact_deployment_permission!(
            executor_permission::sorafs::CanCheckSorafsFinalPromotionAccountCustody
        ),
        "CanOperateSorafsStreamTokenGateway" => {
            let token = executor_permission::sorafs::CanOperateSorafsStreamTokenGateway::try_from(
                permission,
            )
            .map_err(|error| permission_payload_attempt_error(permission, error))?;
            if token.gateway_id == [0; 32] || Permission::from(token) != *permission {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the exact nonzero gateway scope",
                )
                .into());
            }
        }
        "CanCheckSorafsStreamTokenGateway" => {
            let token =
                executor_permission::sorafs::CanCheckSorafsStreamTokenGateway::try_from(permission)
                    .map_err(|error| permission_payload_attempt_error(permission, error))?;
            if token.gateway_id == [0; 32] || Permission::from(token) != *permission {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the exact nonzero gateway scope",
                )
                .into());
            }
        }
        "CanManageSorafsStreamTokenCustody" => {
            let token = executor_permission::sorafs::CanManageSorafsStreamTokenCustody::try_from(
                permission,
            )
            .map_err(|error| permission_payload_attempt_error(permission, error))?;
            if Permission::from(token) != *permission {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the exact provider scope",
                )
                .into());
            }
        }
        "CanCompleteSorafsReplicationOrder" => {
            let token = executor_permission::sorafs::CanCompleteSorafsReplicationOrder::try_from(
                permission,
            )
            .map_err(|error| permission_payload_attempt_error(permission, error))?;
            if token.provider_id.as_bytes() == &[0; 32] || Permission::from(token) != *permission {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the exact nonzero provider scope",
                )
                .into());
            }
        }
        "CanOperateSorafsRepair" => {
            let token = executor_permission::sorafs::CanOperateSorafsRepair::try_from(permission)
                .map_err(|error| permission_payload_attempt_error(permission, error))?;
            if Permission::from(token) != *permission {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the exact provider scope",
                )
                .into());
            }
        }
        "CanRecordSorafsProofOutcome" => {
            let token =
                executor_permission::sorafs::CanRecordSorafsProofOutcome::try_from(permission)
                    .map_err(|error| permission_payload_attempt_error(permission, error))?;
            if Permission::from(token) != *permission {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the exact provider scope",
                )
                .into());
            }
        }
        "CanGovernSoracloudFhe" => {
            let scope: iroha_data_model::soracloud::SoracloudFheGovernancePermissionScopeV1 =
                crate::execution_attempt::metadata_field(permission.payload(), |error| {
                    invalid_initial_permission_payload(permission, error)
                })?;
            scope
                .validate()
                .map_err(|error| invalid_initial_permission_payload(permission, error))?;
            if permission.payload() != &Json::new(scope) {
                return Err(invalid_initial_permission_payload(
                    permission,
                    "permission requires the exact service and policy scope",
                )
                .into());
            }
        }
        "CanManageConsensusKeys" => {
            validate_exact_unit_permission!(executor_permission::governance::CanManageConsensusKeys)
        }
        "CanManageConfidentialParams" => validate_exact_unit_permission!(
            executor_permission::governance::CanManageConfidentialParams
        ),
        "CanProposeRuntimeChangeSet" => validate_exact_unit_permission!(
            executor_permission::governance::CanProposeRuntimeChangeSet
        ),
        "CanSubmitGovernanceBallot" => validate_governance_selector!(
            executor_permission::governance::CanSubmitGovernanceBallot
        ),
        "CanSlashGovernanceLock" => {
            validate_governance_selector!(executor_permission::governance::CanSlashGovernanceLock)
        }
        "CanRestituteGovernanceLock" => validate_governance_selector!(
            executor_permission::governance::CanRestituteGovernanceLock
        ),
        _ => {}
    }
    Ok(())
}
fn decode_exact_amx_approval_permission(
    permission: &Permission,
) -> Result<
    executor_permission::amx::CanPrepareAmx,
    crate::execution_attempt::ExecutionAttemptError<ValidationFail>,
> {
    let invalid = |error| invalid_initial_permission_payload(permission, error);
    let token = norito::core::classify_decode_attempt(|| {
        permission
            .payload()
            .try_into_any::<executor_permission::amx::CanPrepareAmx>()
    })
    .map_err(|error| crate::execution_attempt::canonical_decode_attempt_error(error, invalid))?;
    let exact = token
        .approval
        .matches_permission(permission)
        .map_err(|error| match error {
            iroha_data_model::sumeragi_amx::AmxError::Resource(original) => {
                crate::execution_attempt::canonical_decode_attempt_error(original, invalid)
            }
            other => invalid_initial_permission_payload(permission, other).into(),
        })?;
    if !exact {
        return Err(invalid_initial_permission_payload(
            permission,
            "permission requires the exact AMX approval scope",
        )
        .into());
    }
    Ok(token)
}

fn sns_permission_attempt_error(
    error: crate::sns::SnsError,
) -> crate::execution_attempt::ExecutionAttemptError<ValidationFail> {
    if cfg!(all(test, sumeragi_core_mutation = "HC35")) {
        return crate::execution_attempt::ExecutionAttemptError::Rejected(
            ValidationFail::InternalError(error.to_string()),
        );
    }
    error.into_attempt_error(|error| ValidationFail::InternalError(error.to_string()))
}

fn initial_alias_scope_owned_by(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    scope: &executor_permission::account::AccountAliasPermissionScope,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    match scope {
        executor_permission::account::AccountAliasPermissionScope::Domain(domain) => {
            authority_owns_domain(&state_transaction.world, authority, domain).map_err(Into::into)
        }
        executor_permission::account::AccountAliasPermissionScope::Dataspace(dataspace) => {
            let now_ms = state_transaction.block_unix_timestamp_ms();
            Ok(crate::sns::active_dataspace_owner_by_id(
                &state_transaction.world,
                state_transaction.world.dataspace_catalog(),
                *dataspace,
                now_ms,
            )
            .map_err(sns_permission_attempt_error)?
            .as_ref()
                == Some(authority))
        }
        executor_permission::account::AccountAliasPermissionScope::Alias(alias) => {
            Ok(state_transaction
                .world
                .account_aliases()
                .get(&alias.account_alias())
                .is_some_and(|owner| owner == authority))
        }
    }
}
fn initial_asset_definition_alias_scope_owned_by(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    scope: &executor_permission::asset_definition::AssetDefinitionAliasPermissionScope,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    match scope {
        executor_permission::asset_definition::AssetDefinitionAliasPermissionScope::Domain(
            domain,
        ) => authority_owns_domain(&state_transaction.world, authority, domain).map_err(Into::into),
        executor_permission::asset_definition::AssetDefinitionAliasPermissionScope::Dataspace(
            dataspace,
        ) => {
            let now_ms = state_transaction.block_unix_timestamp_ms();
            Ok(crate::sns::active_dataspace_owner_by_id(
                &state_transaction.world,
                state_transaction.world.dataspace_catalog(),
                *dataspace,
                now_ms,
            )
            .map_err(sns_permission_attempt_error)?
            .as_ref()
                == Some(authority))
        }
        executor_permission::asset_definition::AssetDefinitionAliasPermissionScope::Alias(_) => {
            Ok(false)
        }
    }
}
fn initial_asset_definition_alias_namespace_scope(
    alias: &ResolvedAssetDefinitionAliasV1,
) -> Result<
    executor_permission::asset_definition::AssetDefinitionAliasPermissionScope,
    ValidationFail,
> {
    match alias.parent_domain() {
        Ok(Some(domain)) => Ok(
            executor_permission::asset_definition::AssetDefinitionAliasPermissionScope::Domain(
                domain,
            ),
        ),
        Ok(None) => Ok(
            executor_permission::asset_definition::AssetDefinitionAliasPermissionScope::Dataspace(
                alias.dataspace_id,
            ),
        ),
        Err(error) => Err(ValidationFail::NotPermitted(format!(
            "invalid exact asset-definition alias namespace `{alias}`: {error}"
        ))),
    }
}
fn initial_asset_definition_alias_namespace_root_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    alias: &ResolvedAssetDefinitionAliasV1,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if !alias.matches_catalog(state_transaction.world.dataspace_catalog()) {
        return Ok(false);
    }
    initial_asset_definition_alias_scope_owned_by(
        state_transaction,
        authority,
        &initial_asset_definition_alias_namespace_scope(alias)?,
    )
}
fn initial_asset_definition_alias_namespace_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    alias: &ResolvedAssetDefinitionAliasV1,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if !alias.matches_catalog(state_transaction.world.dataspace_catalog()) {
        return Ok(false);
    }
    let scope = initial_asset_definition_alias_namespace_scope(alias)?;
    let wider: Permission = executor_permission::asset_definition::CanManageAssetDefinitionAlias {
        scope: scope.clone(),
    }
    .into();
    Ok(
        authority_has_permission(&state_transaction.world, authority, &wider)?
            || initial_asset_definition_alias_scope_owned_by(state_transaction, authority, &scope)?,
    )
}
fn initial_asset_definition_alias_exact_grant_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    alias: &ResolvedAssetDefinitionAliasV1,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if !alias.matches_catalog(state_transaction.world.dataspace_catalog()) {
        return Ok(false);
    }
    let Some(asset_definition_id) = state_transaction
        .world
        .asset_definition_aliases()
        .get(&alias.canonical_name)
    else {
        return Ok(false);
    };
    if state_transaction
        .world
        .asset_definition_alias_bindings()
        .get(asset_definition_id)
        .is_none_or(|binding| binding.alias != alias.canonical_name)
    {
        return Ok(false);
    }
    Ok(
        authority_owns_asset_definition(&state_transaction.world, authority, asset_definition_id)?
            && initial_asset_definition_alias_namespace_authority(
                state_transaction,
                authority,
                alias,
            )?,
    )
}
fn initial_nft_transfer_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    nft_id: &iroha_data_model::nft::NftId,
) -> Result<bool, ValidationFail> {
    let owner = state_transaction
        .world
        .nft(nft_id)
        .map(|nft| nft.owned_by.clone())
        .map_err(|error| {
            ValidationFail::InstructionFailed(InstructionExecutionError::Find(error))
        })?;
    Ok(owner == *authority
        || authority_owns_domain(&state_transaction.world, authority, nft_id.domain())?)
}
fn initial_trigger_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger_id: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    crate::smartcontracts::isi::triggers::isi::trigger_belongs_to(
        &state_transaction.world,
        trigger_id,
        authority,
    )
    .ok_or_else(|| {
        ValidationFail::NotPermitted(format!(
            "permission references unknown trigger `{trigger_id}`"
        ))
    })
}
#[allow(clippy::too_many_lines)]
/// Return whether `authority` is a legitimate non-token root for delegating `permission`.
///
/// The root must already control the same effective capability at use time, or hold an
/// explicitly wider parent capability. Merely owning an adjacent component of a compound
/// permission scope is not a delegation root. Exact holders are handled separately by
/// [`initial_permission_delegation_allowed`].
fn initial_permission_capability_root_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
) -> Result<Option<bool>, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    validate_initial_permission_payload_constraints(permission)?;
    macro_rules! decode {
        ($permission_ty:path) => {
            <$permission_ty>::try_from(permission)
                .map_err(|error| permission_payload_attempt_error(permission, error))?
        };
    }
    let result = match permission.name() {
        "CanReadCertifiedOriginals" => {
            let _ = decode!(executor_permission::query::CanReadCertifiedOriginals);
            authority_has_permission(
                &state_transaction.world,
                authority,
                &executor_permission::query::CanReadAllLedgerData.into(),
            )?
        }
        "CanUnregisterDomain" => {
            let token = decode!(executor_permission::domain::CanUnregisterDomain);
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
        }
        "CanModifyDomainMetadata" => {
            let token = decode!(executor_permission::domain::CanModifyDomainMetadata);
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
        }
        "CanRegisterAccount" => {
            let token = decode!(executor_permission::account::CanRegisterAccount);
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
        }
        "CanUnregisterAccount" => {
            let token = decode!(executor_permission::account::CanUnregisterAccount);
            token.account == *authority
        }
        "CanModifyAccountMetadata" => {
            let token = decode!(executor_permission::account::CanModifyAccountMetadata);
            token.account == *authority
        }
        "CanReplaceAccountController" => {
            let token = decode!(executor_permission::account::CanReplaceAccountController);
            token.account == *authority
        }
        "CanReadAccountData" => {
            let token = decode!(executor_permission::query::CanReadAccountData);
            token.account == *authority
        }
        "CanResolveAccountAlias" => {
            let token = decode!(executor_permission::account::CanResolveAccountAlias);
            let delegation: Permission =
                executor_permission::account::CanDelegateAccountAliasResolution {
                    scope: token.scope.clone(),
                }
                .into();
            authority_has_permission(&state_transaction.world, authority, &delegation)?
                || initial_alias_scope_owned_by(state_transaction, authority, &token.scope)?
        }
        "CanDelegateAccountAliasResolution" => {
            let token = decode!(executor_permission::account::CanDelegateAccountAliasResolution);
            initial_alias_scope_owned_by(state_transaction, authority, &token.scope)?
        }
        "CanManageAccountAlias" => {
            let token = decode!(executor_permission::account::CanManageAccountAlias);
            initial_alias_scope_owned_by(state_transaction, authority, &token.scope)?
        }
        "CanManageAssetDefinitionAlias" => {
            let token =
                decode!(executor_permission::asset_definition::CanManageAssetDefinitionAlias);
            match &token.scope {
                executor_permission::asset_definition::AssetDefinitionAliasPermissionScope::Alias(
                    alias,
                ) => initial_asset_definition_alias_exact_grant_authority(
                    state_transaction,
                    authority,
                    alias,
                )?,
                scope => initial_asset_definition_alias_scope_owned_by(
                    state_transaction,
                    authority,
                    scope,
                )?,
            }
        }
        "CanUnregisterAssetDefinition" => {
            let token =
                decode!(executor_permission::asset_definition::CanUnregisterAssetDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanModifyAssetDefinitionMetadata" => {
            let token =
                decode!(executor_permission::asset_definition::CanModifyAssetDefinitionMetadata);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanManageKagemushaWallet" => {
            let token = decode!(executor_permission::asset_definition::CanManageKagemushaWallet);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanManageAssetDefinitionConfidentialPolicy" => {
            let token = decode!(
                executor_permission::asset_definition::CanManageAssetDefinitionConfidentialPolicy
            );
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanMintAssetWithDefinition" => {
            let token = decode!(executor_permission::asset::CanMintAssetWithDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanBurnAssetWithDefinition" => {
            let token = decode!(executor_permission::asset::CanBurnAssetWithDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanTransferAssetWithDefinition" => {
            let token = decode!(executor_permission::asset::CanTransferAssetWithDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanModifyAssetMetadataWithDefinition" => {
            let token = decode!(executor_permission::asset::CanModifyAssetMetadataWithDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanSetAssetTransferAvailability" => {
            let token = decode!(executor_permission::asset::CanSetAssetTransferAvailability);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanSetAssetTransferDailyLimit" => {
            let token = decode!(executor_permission::asset::CanSetAssetTransferDailyLimit);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanSetAssetHoldingLimit" => {
            let token = decode!(executor_permission::asset::CanSetAssetHoldingLimit);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanMintAssetToAccount" => {
            let token = decode!(executor_permission::asset::CanMintAssetToAccount);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanBurnAsset" => {
            let token = decode!(executor_permission::asset::CanBurnAsset);
            token.asset.account() == authority
                || authority_owns_asset_definition(
                    &state_transaction.world,
                    authority,
                    token.asset.definition(),
                )?
        }
        "CanTransferAsset" => {
            let token = decode!(executor_permission::asset::CanTransferAsset);
            token.asset.account() == authority
        }
        "CanModifyAssetMetadata" => {
            let token = decode!(executor_permission::asset::CanModifyAssetMetadata);
            token.asset.account() == authority
                || authority_owns_asset_definition(
                    &state_transaction.world,
                    authority,
                    token.asset.definition(),
                )?
        }
        "CanRegisterNft" => {
            let token = decode!(executor_permission::nft::CanRegisterNft);
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
        }
        "CanUnregisterNft" => {
            let token = decode!(executor_permission::nft::CanUnregisterNft);
            authority_owns_domain(&state_transaction.world, authority, token.nft.domain())?
        }
        "CanTransferNft" => {
            let token = decode!(executor_permission::nft::CanTransferNft);
            initial_nft_transfer_authority(state_transaction, authority, &token.nft)?
        }
        "CanModifyNftMetadata" => {
            let token = decode!(executor_permission::nft::CanModifyNftMetadata);
            authority_owns_domain(&state_transaction.world, authority, token.nft.domain())?
        }
        "CanRegisterTrigger" => {
            let token = decode!(executor_permission::trigger::CanRegisterTrigger);
            token.authority == *authority
        }
        "CanUnregisterTrigger" => {
            let token = decode!(executor_permission::trigger::CanUnregisterTrigger);
            initial_trigger_authority(state_transaction, authority, &token.trigger)?
        }
        "CanModifyTrigger" => {
            let token = decode!(executor_permission::trigger::CanModifyTrigger);
            initial_trigger_authority(state_transaction, authority, &token.trigger)?
        }
        "CanExecuteTrigger" => {
            let token = decode!(executor_permission::trigger::CanExecuteTrigger);
            initial_trigger_authority(state_transaction, authority, &token.trigger)?
        }
        "CanModifyTriggerMetadata" => {
            let token = decode!(executor_permission::trigger::CanModifyTriggerMetadata);
            initial_trigger_authority(state_transaction, authority, &token.trigger)?
        }
        "CanManageSmartContractCode" => {
            let _ = decode!(executor_permission::smart_contract::CanManageSmartContractCode);
            let manager: Permission =
                executor_permission::smart_contract::CanGrantSmartContractCodeManagement.into();
            authority_has_permission(&state_transaction.world, authority, &manager)?
        }
        "CanManageSorafsStreamTokenGateway" => false,
        "CanOperateSorafsStreamTokenGateway" | "CanCheckSorafsStreamTokenGateway" => {
            let gateway_id = if permission.name() == "CanOperateSorafsStreamTokenGateway" {
                decode!(executor_permission::sorafs::CanOperateSorafsStreamTokenGateway).gateway_id
            } else {
                decode!(executor_permission::sorafs::CanCheckSorafsStreamTokenGateway).gateway_id
            };
            let manager: Permission =
                executor_permission::sorafs::CanManageSorafsStreamTokenGateway.into();
            if state_transaction.world.accounts().get(authority).is_none()
                || !authority_has_permission(&state_transaction.world, authority, &manager)?
            {
                false
            } else {
                // A real same-network policy roots this exact scope. Admission eligibility is
                // deliberately separate: disabled or expired policies must still drain safely.
                crate::query::stream_token_gateway::storage::read_current(
                    state_transaction.world(),
                    state_transaction.network_id(),
                    gateway_id,
                )
                .map_err(|_| {
                    ValidationFail::NotPermitted(
                        "gateway permission requires an intact configured policy".to_owned(),
                    )
                })?
                .is_some()
            }
        }
        "CanUseContractPermission" => {
            contract_permission_delegation_allowed(state_transaction, authority, permission)?
        }
        "CanInvokeContractEntrypoint" => contract_entrypoint_authorization_delegation_allowed(
            state_transaction,
            authority,
            permission,
        )?,
        "CanPrepareAmx" => {
            let token = decode_exact_amx_approval_permission(permission)?;
            let scope =
                crate::sumeragi::lanes::routing::read_routing_root_scope(&state_transaction.world)
                    .map_err(crate::execution_attempt::ExecutionAttemptError::Deferred)?
                    .ok_or_else(|| {
                        invalid_initial_permission_payload(
                            permission,
                            "AMX approval requires immutable bank scope",
                        )
                    })?;
            let instance = scope
                .instance_id(
                    &crate::sumeragi::crypto::BlsCrypto::new(),
                    *state_transaction.network_id(),
                    state_transaction.chain_id().as_str(),
                )
                .map_err(|error| invalid_initial_permission_payload(permission, error))?;
            token
                .approval
                .validate_root(*state_transaction.network_id(), scope, instance.0)
                .map_err(|error| invalid_initial_permission_payload(permission, error))?;
            token.approval.debited_asset.account() == authority
        }
        "CanExecuteSettlement" => {
            let token = decode!(executor_permission::settlement::CanExecuteSettlement);
            token.debited_asset.account() == authority
        }
        "CanSetFxCorridorPolicy" => {
            let _ = decode!(executor_permission::settlement::CanSetFxCorridorPolicy);
            let manager: Permission = executor_permission::settlement::CanManageFxCorridors.into();
            authority_has_permission(&state_transaction.world, authority, &manager)?
        }
        "CanGrantDpnUserForAccountDomain" => {
            let token = decode!(executor_permission::dpn::CanGrantDpnUserForAccountDomain);
            let admin: Permission = executor_permission::dpn::DpnAdmin.into();
            authority_has_direct_permission(&state_transaction.world, authority, &admin)?
                && authority_owns_domain(&state_transaction.world, authority, &token.domain)?
                && crate::sns::active_domain_owner(
                    &state_transaction.world,
                    &token.domain,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .map_err(sns_permission_attempt_error)?
                .as_ref()
                    == Some(authority)
        }
        "DpnAdmin" => {
            let _ = decode!(executor_permission::dpn::DpnAdmin);
            let admin: Permission = executor_permission::dpn::DpnAdmin.into();
            authority_has_direct_permission(&state_transaction.world, authority, &admin)?
        }
        "DpnUser" => {
            let _ = decode!(executor_permission::dpn::DpnUser);
            let admin: Permission = executor_permission::dpn::DpnAdmin.into();
            authority_has_direct_permission(&state_transaction.world, authority, &admin)?
        }
        "DpnInori" => {
            let _ = decode!(executor_permission::dpn::DpnInori);
            let admin: Permission = executor_permission::dpn::DpnAdmin.into();
            authority_has_direct_permission(&state_transaction.world, authority, &admin)?
        }
        "DpnSettlement" => {
            let _ = decode!(executor_permission::dpn::DpnSettlement);
            let admin: Permission = executor_permission::dpn::DpnAdmin.into();
            authority_has_direct_permission(&state_transaction.world, authority, &admin)?
        }
        "DpnEprGuard" => {
            let _ = decode!(executor_permission::dpn::DpnEprGuard);
            let admin: Permission = executor_permission::dpn::DpnAdmin.into();
            authority_has_direct_permission(&state_transaction.world, authority, &admin)?
        }
        "CanPublishSpaceDirectoryManifest" => {
            let _ = decode!(executor_permission::nexus::CanPublishSpaceDirectoryManifest);
            false
        }
        "CanPublishSpaceDirectoryManifestForUaid" => {
            let token =
                decode!(executor_permission::nexus::CanPublishSpaceDirectoryManifestForUaid);
            let wide: Permission = executor_permission::nexus::CanPublishSpaceDirectoryManifest {
                dataspace: token.dataspace,
            }
            .into();
            authority_has_permission(&state_transaction.world, authority, &wide)?
        }
        "CanPublishSpaceDirectoryManifestForAccountDomain" => {
            let token = decode!(
                executor_permission::nexus::CanPublishSpaceDirectoryManifestForAccountDomain
            );
            let wide: Permission = executor_permission::nexus::CanPublishSpaceDirectoryManifest {
                dataspace: token.dataspace,
            }
            .into();
            authority_has_permission(&state_transaction.world, authority, &wide)?
        }
        "CanManageFeeSponsorProgram" => {
            let token = decode!(executor_permission::nexus::CanManageFeeSponsorProgram);
            token.sponsor == *authority
        }
        "CanEnrollFeeSponsorProgram" => {
            let token = decode!(executor_permission::nexus::CanEnrollFeeSponsorProgram);
            let manager: Permission = executor_permission::nexus::CanManageFeeSponsorProgram {
                sponsor: token.program_id.sponsor.clone(),
            }
            .into();
            token.program_id.sponsor == *authority
                || authority_has_permission(&state_transaction.world, authority, &manager)?
        }
        "CanProposeContractDeployment" => {
            let _ = decode!(executor_permission::governance::CanProposeContractDeployment);
            false
        }
        "CanProposeRuntimeChangeSet" => {
            let _ = decode!(executor_permission::governance::CanProposeRuntimeChangeSet);
            false
        }
        "CanSubmitGovernanceBallot" => {
            let _ = decode!(executor_permission::governance::CanSubmitGovernanceBallot);
            false
        }
        "CanSlashGovernanceLock" => {
            let _ = decode!(executor_permission::governance::CanSlashGovernanceLock);
            false
        }
        "CanRestituteGovernanceLock" => {
            let _ = decode!(executor_permission::governance::CanRestituteGovernanceLock);
            false
        }
        "CanIssueSoranetVpnQuote" => {
            let _ = decode!(executor_permission::soranet::CanIssueSoranetVpnQuote);
            let manager: Permission =
                executor_permission::soranet::CanManageSoranetVpnQuoteIssuers.into();
            authority_has_permission(&state_transaction.world, authority, &manager)?
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}
/// Only the current owner or exact holder may delegate a currently declared instance permission.
/// Suspension retains this declaration catalog so grants can be repaired before resumption.
fn contract_permission_delegation_allowed(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    let token = executor_permission::smart_contract::CanUseContractPermission::try_from(permission)
        .map_err(|error| permission_payload_attempt_error(permission, error))?;
    let manifest =
        retained_contract_authorization_manifest(&state_transaction.world, &token.contract)?;
    if !manifest.permissions().iter().any(|declaration| {
        declaration.name == token.permission
            && matches!(declaration.scope, ContractPermissionScopeV1::Instance)
    }) {
        return Err(ValidationFail::NotPermitted(
            "scoped contract grant must name an Instance permission declared by the current code"
                .to_owned(),
        )
        .into());
    }
    let binding = code::fetch_contract_lifecycle_binding(&state_transaction.world, &token.contract)
        .map_err(ValidationFail::NotPermitted)?;
    if authority_has_permission(&state_transaction.world, authority, permission)? {
        return Ok(binding.is_some());
    }
    Ok(binding.is_some_and(|binding| matches!(&binding.lifecycle.owner,
        iroha_data_model::smart_contract::ContractLifecycleOwnerV1::Account(owner) if owner == authority)))
}
/// Single native authority rule for exact contract-entrypoint permission mutation.
fn contract_entrypoint_authorization_delegation_allowed(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    let token =
        executor_permission::smart_contract::CanInvokeContractEntrypoint::try_from(permission)
            .map_err(|error| permission_payload_attempt_error(permission, error))?;
    if token.entrypoint.is_empty() || token.entrypoint.trim() != token.entrypoint {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint permission must use a non-empty canonical selector".to_owned(),
        )
        .into());
    }
    if !matches!(
        token.entrypoint.as_str(),
        "hajimari" | "始まり" | "kaizen" | "改善"
    ) {
        return Err(ValidationFail::NotPermitted(
            "CanInvokeContractEntrypoint authorizes only runtime lifecycle hooks".to_owned(),
        )
        .into());
    }
    let manifest =
        retained_contract_authorization_manifest(&state_transaction.world, &token.contract)?;
    if !matches!(
        manifest.authorization(&token.entrypoint),
        Some((_, EntrypointAuthorizationV1::RuntimeLifecycle))
    ) {
        return Err(ValidationFail::NotPermitted(
            "lifecycle grant must name a RuntimeLifecycle hook declared by the current code"
                .to_owned(),
        )
        .into());
    }
    if is_initial_genesis_context(state_transaction)
        || authority_has_permission(&state_transaction.world, authority, permission)?
        || authority_has_permission(
            &state_transaction.world,
            authority,
            &executor_permission::smart_contract::CanManageSmartContractCode.into(),
        )?
    {
        return Ok(true);
    }
    let binding = code::fetch_contract_lifecycle_binding(&state_transaction.world, &token.contract)
        .map_err(ValidationFail::NotPermitted)?;
    Ok(binding.is_some_and(|binding| {
        matches!(&binding.lifecycle.owner,
            iroha_data_model::smart_contract::ContractLifecycleOwnerV1::Account(owner) if owner == authority)
    }))
}
fn initial_permission_delegation_allowed(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if (permission.name() == "CanReadStateRow"
        && crate::runtime::keyed_state::selected(state_transaction.world.runtime_selection()))
        || (permission.name() == crate::runtime::state_scope_permission::NAME
            && crate::runtime::state_scope_permission::selected(
                state_transaction.world.runtime_selection(),
            ))
    {
        return Ok(authority_has_permission(
            &state_transaction.world,
            authority,
            &executor_permission::query::CanReadAllLedgerData.into(),
        )?);
    }
    if initial_permission_is_genesis_only(permission) {
        return Ok(false);
    }
    // Resolve and validate known payloads before consulting stored state. Otherwise a malformed
    // built-in token already present in state could be copied without ever decoding its scope.
    let capability_root =
        initial_permission_capability_root_authority(state_transaction, authority, permission)?;
    if permission.name() == "CanUseContractPermission" {
        return Ok(capability_root.unwrap_or(false));
    }
    let holder_delegable = if permission.name() == "CanManageAssetDefinitionAlias" {
        let token = executor_permission::asset_definition::CanManageAssetDefinitionAlias::try_from(
            permission,
        )
        .map_err(|error| permission_payload_attempt_error(permission, error))?;
        !matches!(
            token.scope,
            executor_permission::asset_definition::AssetDefinitionAliasPermissionScope::Alias(_)
        )
    } else {
        !matches!(
            permission.name(),
            "CanManageSmartContractCode"
                | "CanReadAccountData"
                | "CanReadCertifiedOriginals"
                | "CanResolveAccountAlias"
                | "CanIssueSoranetVpnQuote"
                | "CanExecuteSettlement"
                | "CanPrepareAmx"
                | "CanSetFxCorridorPolicy"
                | "CanManageFeeSponsorProgram"
                | "CanGrantDpnUserForAccountDomain"
                | "DpnAdmin"
                | "DpnUser"
                | "DpnInori"
                | "DpnSettlement"
                | "DpnEprGuard"
        )
    };
    if holder_delegable
        && authority_has_permission(&state_transaction.world, authority, permission)?
    {
        return Ok(true);
    }
    Ok(capability_root.unwrap_or(false))
}
/// The enrollment capability is direct, exact-domain and evaluated against current native SNS
/// ownership. Account registration alone or a stale alias index never confers this authority.
fn authority_can_enroll_dpn_account(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    destination: &AccountId,
    now_ms: u64,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    let account = match world.account(destination) {
        Ok(account) => account,
        Err(_) => return Ok(false),
    };
    let Some(uaid) = account.value().uaid() else {
        return Ok(false);
    };
    if world.uaid_accounts().get(uaid) != Some(destination) {
        return Ok(false);
    }
    let permissions = world.account_permissions_iter(authority).map_err(|error| {
        ValidationFail::InstructionFailed(InstructionExecutionError::Find(error))
    })?;
    for permission in permissions {
        if permission.name() != "CanGrantDpnUserForAccountDomain" {
            continue;
        }
        validate_initial_permission_payload_constraints(permission)?;
        let token = executor_permission::dpn::CanGrantDpnUserForAccountDomain::try_from(permission)
            .map_err(|error| permission_payload_attempt_error(permission, error))?;
        for alias in world.bound_account_aliases(destination) {
            if alias
                .domain_id(world.dataspace_catalog())
                .ok()
                .flatten()
                .as_ref()
                != Some(&token.domain)
            {
                continue;
            }
            if crate::sns::resolve_active_account_alias(
                world,
                world.dataspace_catalog(),
                &alias,
                now_ms,
            )
            .map_err(sns_permission_attempt_error)?
            .as_ref()
                == Some(destination)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
fn initial_permission_revocation_allowed(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if permission.name() == "CanGrantDpnUserForAccountDomain" {
        validate_initial_permission_payload_constraints(permission)?;
        let token = executor_permission::dpn::CanGrantDpnUserForAccountDomain::try_from(permission)
            .map_err(|error| permission_payload_attempt_error(permission, error))?;
        let admin: Permission = executor_permission::dpn::DpnAdmin.into();
        if authority_has_direct_permission(&state_transaction.world, authority, &admin)? {
            return Ok(true);
        }
        return Ok(
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
                && crate::sns::active_domain_owner(
                    &state_transaction.world,
                    &token.domain,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .map_err(sns_permission_attempt_error)?
                .as_ref()
                    == Some(authority),
        );
    }
    if permission.name() == "CanManageAssetDefinitionAlias" {
        let token = executor_permission::asset_definition::CanManageAssetDefinitionAlias::try_from(
            permission,
        )
        .map_err(|error| permission_payload_attempt_error(permission, error))?;
        if let executor_permission::asset_definition::AssetDefinitionAliasPermissionScope::Alias(
            alias,
        ) = &token.scope
        {
            // An exact token retains the alias and dataspace identity after clear, but not the
            // former definition or grant issuer. Only the native namespace root is therefore a
            // provable lifecycle authority once the active binding is gone.
            return initial_asset_definition_alias_namespace_root_authority(
                state_transaction,
                authority,
                alias,
            );
        }
    }
    initial_permission_delegation_allowed(state_transaction, authority, permission)
}
/// The successor grants only from current ledger-backed ownership, never from token possession.
fn restricted_dataspace_read_owner(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    let token = executor_permission::query::CanReadRestrictedDataspace::try_from(permission)
        .map_err(|error| permission_payload_attempt_error(permission, error))?;
    if Permission::from(token) != *permission {
        return Err(invalid_initial_permission_payload(
            permission,
            "requires an exact data space scope",
        )
        .into());
    }
    Ok(crate::sns::active_dataspace_owner_by_id(
        &state_transaction.world,
        state_transaction.world.dataspace_catalog(),
        token.dataspace,
        state_transaction.block_unix_timestamp_ms(),
    )
    .map_err(sns_permission_attempt_error)?
    .as_ref()
        == Some(authority))
}

/// Dispatch permission authority with the instruction's selected implementation. The frozen
/// baseline helper remains genesis-only for restricted reads, including unselected role paths.
fn selected_permission_mutation_allowed(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &InstructionBox,
    permission: &Permission,
    is_revoke: bool,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if permission.name() == "CanReadRestrictedDataspace"
        && crate::runtime::restricted_dataspace_read::selected_for(
            state_transaction.world.runtime_selection(),
            instruction,
        )
    {
        return restricted_dataspace_read_owner(state_transaction, authority, permission);
    }
    if permission.name() == crate::runtime::soracloud_service_permission::NAME
        && crate::runtime::soracloud_service_permission::selected(
            state_transaction.world.runtime_selection(),
        )
    {
        return Ok(
            crate::runtime::soracloud_service_permission::guard_account_change(
                &state_transaction.world,
                authority,
                permission,
                is_revoke,
            )
            .is_ok(),
        );
    }
    if permission.name() == crate::runtime::content_publish_permission::NAME
        && crate::runtime::content_publish_permission::selected(
            state_transaction.world.runtime_selection(),
        )
    {
        return content_publish_permission_issuer(
            state_transaction,
            authority,
            permission,
            is_revoke,
        );
    }
    if is_revoke {
        initial_permission_revocation_allowed(state_transaction, authority, permission)
    } else {
        initial_permission_delegation_allowed(state_transaction, authority, permission)
    }
}

/// On a root that selected the governed content-publishing permission
/// (`crate::runtime::content_publish_permission`), only the parameter authority issues or
/// withdraws it, and only in its exact unit form; holding it never authorizes delegation. While
/// any restriction names the definition, nothing new is issued, so its grants only shrink.
fn content_publish_permission_issuer(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
    is_revoke: bool,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if *permission != crate::runtime::content_publish_permission::token() {
        return Err(invalid_initial_permission_payload(
            permission,
            "permission requires the unit payload",
        )
        .into());
    }
    if !is_revoke
        && !crate::runtime::content_publish_permission::active(
            state_transaction.world.runtime_selection(),
        )
    {
        return Err(ValidationFail::NotPermitted(
            "content publishing is restricted; CanPublishContentBundle cannot be granted"
                .to_owned(),
        )
        .into());
    }
    Ok(authority_has_permission(
        &state_transaction.world,
        authority,
        &executor_permission::parameter::CanSetParameters.into(),
    )?)
}

/// Enforce the selected native successor even for an installed user executor. Other permission
/// semantics stay with that executor; wrapping a restricted read in a role cannot bypass its
/// owner authority. The caller has already resolved the instruction's selected implementation.
pub(crate) fn validate_selected_restricted_read_mutation(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &InstructionBox,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if is_initial_genesis_context(state_transaction)
        || !crate::runtime::restricted_dataspace_read::selected_for(
            state_transaction.world.runtime_selection(),
            instruction,
        )
    {
        return Ok(());
    }
    let check = |permission: &Permission| -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
        if permission.name() == "CanReadRestrictedDataspace"
            && !restricted_dataspace_read_owner(state_transaction, authority, permission)?
        {
            return Err(ValidationFail::NotPermitted(
                "only the active data space owner may mutate CanReadRestrictedDataspace".to_owned(),
            )
            .into());
        }
        Ok(())
    };
    match extract_permission_or_role_mutation(instruction) {
        Some(
            PermissionOrRoleMutation::AccountPermission { permission, .. }
            | PermissionOrRoleMutation::RolePermission { permission, .. },
        ) => check(permission)?,
        Some(PermissionOrRoleMutation::AccountRole { role, .. }) => {
            if let Some(role) = state_transaction.world.roles().get(role) {
                for permission in role.permissions() {
                    check(permission)?;
                }
            }
        }
        None => {}
    }
    if let Some(register) = extract_register_role(instruction) {
        for permission in register.object().inner().permissions() {
            check(permission)?;
        }
    }
    if let Some(unregister) = extract_unregister_role(instruction)
        && let Some(role) = state_transaction.world.roles().get(unregister.object())
    {
        for permission in role.permissions() {
            check(permission)?;
        }
    }
    Ok(())
}

fn validate_initial_account_permission_destination(
    _state_transaction: &StateTransaction<'_, '_>,
    permission: &Permission,
    _destination: &AccountId,
    is_genesis: bool,
    _is_revoke: bool,
) -> Result<(), ValidationFail> {
    if permission.name() == "CanPrepareAmx" && is_genesis {
        return Err(ValidationFail::NotPermitted(
            "AMX debit approval requires a post-genesis owner grant".to_owned(),
        ));
    }
    if is_genesis
        && matches!(
            permission.name(),
            "CanOperateSorafsStreamTokenGateway" | "CanCheckSorafsStreamTokenGateway"
        )
    {
        return Err(ValidationFail::NotPermitted(
            "gateway scoped permissions require a configured post-genesis scope".to_owned(),
        ));
    }
    Ok(())
}
fn validate_initial_permission_or_role_mutation(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &InstructionBox,
    is_genesis: bool,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    let mutation = extract_permission_or_role_mutation(instruction);
    let Some(mutation) = mutation else {
        return Ok(());
    };
    match mutation {
        PermissionOrRoleMutation::AccountPermission {
            permission,
            destination,
            is_revoke,
        } => {
            validate_initial_permission_payload_constraints(permission)?;
            validate_initial_account_permission_destination(
                state_transaction,
                permission,
                destination,
                is_genesis,
                is_revoke,
            )?;
            let allowed = selected_permission_mutation_allowed(
                state_transaction,
                authority,
                instruction,
                permission,
                is_revoke,
            )?;
            // A holder may renounce its own governed content-publishing grant.
            let renunciation = !is_genesis
                && !allowed
                && is_revoke
                && destination == authority
                && permission.name() == crate::runtime::content_publish_permission::NAME
                && crate::runtime::content_publish_permission::selected(
                    state_transaction.world.runtime_selection(),
                );
            let scoped_enrollment = !is_genesis
                && !allowed
                && !is_revoke
                && permission == &Permission::from(executor_permission::dpn::DpnUser)
                && authority_can_enroll_dpn_account(
                    &state_transaction.world,
                    authority,
                    destination,
                    state_transaction.block_unix_timestamp_ms(),
                )?;
            if is_genesis || allowed || renunciation || scoped_enrollment {
                return Ok(());
            }
            Err(ValidationFail::NotPermitted(format!(
                "authority cannot grant or revoke permission `{}`",
                permission.name()
            ))
            .into())
        }
        PermissionOrRoleMutation::AccountRole {
            role: role_id,
            is_revoke,
        } => {
            if !is_genesis && !authority_has_role(&state_transaction.world, authority, role_id) {
                return Err(ValidationFail::NotPermitted(
                    "authority cannot grant or revoke a role it does not hold".to_owned(),
                )
                .into());
            }
            let role = state_transaction
                .world
                .roles()
                .get(role_id)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted("cannot delegate an unknown role".to_owned())
                })?;
            for permission in role.permissions() {
                let normalized =
                    normalize_role_permission_for_initial_executor(state_transaction, permission)?;
                if !is_genesis {
                    let allowed = selected_permission_mutation_allowed(
                        state_transaction,
                        authority,
                        instruction,
                        &normalized,
                        is_revoke,
                    )?;
                    if !allowed {
                        return Err(ValidationFail::NotPermitted(format!(
                            "authority cannot grant or revoke role `{role_id}` because it cannot delegate contained permission `{}`",
                            normalized.name()
                        )).into());
                    }
                }
            }
            Ok(())
        }
        PermissionOrRoleMutation::RolePermission {
            permission,
            role,
            is_revoke,
        } => {
            let normalized =
                normalize_role_permission_for_initial_executor(state_transaction, permission)?;
            if is_genesis {
                return Ok(());
            }
            // A new native SNS owner must be able to remove its exact read capability from
            // roles created by a previous owner, without first receiving those roles.
            let owner_revoke = is_revoke
                && normalized.name() == "CanReadRestrictedDataspace"
                && crate::runtime::restricted_dataspace_read::selected_for(
                    state_transaction.world.runtime_selection(),
                    instruction,
                );
            if !authority_has_role(&state_transaction.world, authority, role) && !owner_revoke {
                return Err(ValidationFail::NotPermitted(
                    "authority cannot modify a role it does not hold".to_owned(),
                )
                .into());
            }
            let allowed = selected_permission_mutation_allowed(
                state_transaction,
                authority,
                instruction,
                &normalized,
                is_revoke,
            )?;
            if !allowed {
                return Err(ValidationFail::NotPermitted(format!(
                    "authority cannot grant or revoke role permission `{}`",
                    normalized.name()
                ))
                .into());
            }
            Ok(())
        }
    }
}
fn initial_authority_has_exact_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
) -> Result<bool, ValidationFail> {
    authority_has_permission(&state_transaction.world, authority, permission)
}
fn can_unregister_domain_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    domain: &DomainId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, domain)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::domain::CanUnregisterDomain {
            domain: domain.clone(),
        }
        .into()),
    )
}
fn can_modify_domain_metadata_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    domain: &DomainId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, domain)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::domain::CanModifyDomainMetadata {
            domain: domain.clone(),
        }
        .into()),
    )
}
fn can_unregister_account_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    account: &AccountId,
) -> Result<bool, ValidationFail> {
    if authority == account {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::account::CanUnregisterAccount {
            account: account.clone(),
        }
        .into()),
    )
}
fn can_replace_account_controller_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    account: &AccountId,
) -> Result<bool, ValidationFail> {
    if authority == account {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::account::CanReplaceAccountController {
            account: account.clone(),
        }
        .into()),
    )
}
fn initial_accounts_share_active_lineage(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    target: &AccountId,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if authority == target {
        return Ok(true);
    }
    let now_ms = state_transaction.block_unix_timestamp_ms();
    let Some(authority) = crate::sns::resolve_active_account_id_rekey_lineage(
        &state_transaction.world,
        state_transaction.world.dataspace_catalog(),
        authority,
        now_ms,
    )
    .map_err(sns_permission_attempt_error)?
    else {
        return Ok(false);
    };
    let Some(target) = crate::sns::resolve_active_account_id_rekey_lineage(
        &state_transaction.world,
        state_transaction.world.dataspace_catalog(),
        target,
        now_ms,
    )
    .map_err(sns_permission_attempt_error)?
    else {
        return Ok(false);
    };
    Ok(authority == target)
}
fn can_unregister_asset_definition_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    asset_definition: &AssetDefinitionId,
) -> Result<bool, ValidationFail> {
    if authority_owns_asset_definition(&state_transaction.world, authority, asset_definition)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::asset_definition::CanUnregisterAssetDefinition {
            asset_definition: asset_definition.clone(),
        }
        .into()),
    )
}
fn can_register_nft_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    domain: &DomainId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, domain)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::nft::CanRegisterNft {
            domain: domain.clone(),
        }
        .into()),
    )
}
fn can_unregister_nft_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    nft: &iroha_data_model::nft::NftId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, nft.domain())? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::nft::CanUnregisterNft { nft: nft.clone() }.into()),
    )
}
fn can_modify_nft_metadata_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    nft: &iroha_data_model::nft::NftId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, nft.domain())? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::nft::CanModifyNftMetadata { nft: nft.clone() }.into()),
    )
}
/// Whether a direct or role grant of `authority` carries the payload of `CanModifyNftMetadata`
/// for `nft_id`.
fn has_modify_nft_metadata_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    nft_id: &iroha_data_model::nft::NftId,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    // A payload of another shape is not this grant; an unfinished read says nothing.
    let is_target_permission = |permission: &Permission| {
        crate::execution_attempt::metadata_hint::<executor_permission::nft::CanModifyNftMetadata>(
            Some(permission.payload()),
        )
        .map(|token| token.is_some_and(|token| token.nft == *nft_id))
        .map_err(crate::execution_attempt::ExecutionAttemptError::Deferred)
    };
    let permissions = state_transaction
        .world
        .account_permissions_iter(authority)
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))?;
    for permission in permissions {
        if is_target_permission(permission)? {
            return Ok(true);
        }
    }
    for role_id in state_transaction.world.account_roles_iter(authority) {
        if let Some(role) = state_transaction.world.roles.get(role_id) {
            for permission in &role.permissions {
                if is_target_permission(permission)? {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}
fn can_modify_trigger_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    if initial_trigger_authority(state_transaction, authority, trigger)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::trigger::CanModifyTrigger {
            trigger: trigger.clone(),
        }
        .into()),
    )
}
fn can_unregister_trigger_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    if initial_trigger_authority(state_transaction, authority, trigger)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::trigger::CanUnregisterTrigger {
            trigger: trigger.clone(),
        }
        .into()),
    )
}
fn can_execute_trigger_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    if initial_trigger_authority(state_transaction, authority, trigger)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::trigger::CanExecuteTrigger {
            trigger: trigger.clone(),
        }
        .into()),
    )
}
fn can_modify_trigger_metadata_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    if initial_trigger_authority(state_transaction, authority, trigger)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::trigger::CanModifyTriggerMetadata {
            trigger: trigger.clone(),
        }
        .into()),
    )
}
fn can_burn_asset_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    asset: &AssetId,
) -> Result<bool, ValidationFail> {
    if asset.account() == authority
        || authority_owns_asset_definition(&state_transaction.world, authority, asset.definition())?
    {
        return Ok(true);
    }
    let exact: Permission = executor_permission::asset::CanBurnAsset {
        asset: asset.clone(),
    }
    .into();
    if authority_has_permission(&state_transaction.world, authority, &exact)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::asset::CanBurnAssetWithDefinition {
            asset_definition: asset.definition().clone(),
        }
        .into()),
    )
}
fn can_modify_asset_metadata_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    asset: &AssetId,
) -> Result<bool, ValidationFail> {
    if asset.account() == authority
        || authority_owns_asset_definition(&state_transaction.world, authority, asset.definition())?
    {
        return Ok(true);
    }
    let exact: Permission = executor_permission::asset::CanModifyAssetMetadata {
        asset: asset.clone(),
    }
    .into();
    if authority_has_permission(&state_transaction.world, authority, &exact)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        &(executor_permission::asset::CanModifyAssetMetadataWithDefinition {
            asset_definition: asset.definition().clone(),
        }
        .into()),
    )
}
fn initial_native_instruction_is_explicitly_admitted(instruction: &InstructionBox) -> bool {
    use iroha_data_model::isi::{BurnBox, MintBox, RegisterBox, UnregisterBox};
    if let Some(admission) =
        crate::smartcontracts::isi::registered_native_instruction_initial_admission(instruction)
    {
        return admission
            == crate::smartcontracts::isi::InitialNativeInstructionAdmission::CoreAuthorized;
    }
    let any = instruction.as_any();
    macro_rules! is_any {
        ($($ty:ty),+ $(,)?) => {
            false $(|| any.downcast_ref::<$ty>().is_some())+
        };
    }
    // Standard ISIs are authorized by the native parity gates above.
    if is_any!(
        iroha_data_model::isi::SetParameter,
        iroha_data_model::isi::Log,
        iroha_data_model::isi::ExecuteTrigger,
        BurnBox,
        GrantBox,
        MintBox,
        RegisterBox,
        RemoveKeyValueBox,
        RevokeBox,
        SetKeyValueBox,
        TransferBox,
        iroha_data_model::isi::TransferAssetBatch,
        UnregisterBox,
        iroha_data_model::isi::Upgrade,
        iroha_data_model::isi::register::RegisterPeerWithPop,
        iroha_data_model::isi::register::RegisterCommitteePeerWithPop,
    ) {
        return true;
    }
    // CBDC account control, native multisig/consensus-key lifecycle, and alias lifecycle.
    // Threshold-key lifecycle certificates carry their own exact-roster quorum
    // authorization, which Core verifies before changing either key family.
    if is_any!(
        iroha_data_model::isi::AddSignatory,
        iroha_data_model::isi::RemoveSignatory,
        iroha_data_model::isi::SetAccountQuorum,
        iroha_data_model::isi::ReplaceAccountController,
        iroha_data_model::isi::SetAccountRecoveryPolicy,
        iroha_data_model::isi::ClearAccountRecoveryPolicy,
        iroha_data_model::isi::ProposeAccountRecovery,
        iroha_data_model::isi::ApproveAccountRecovery,
        iroha_data_model::isi::CancelAccountRecovery,
        iroha_data_model::isi::FinalizeAccountRecovery,
        iroha_data_model::isi::alias_setup::EnsureAlias,
        iroha_data_model::isi::alias_setup::RenewAliasLease,
        iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew,
        iroha_data_model::isi::alias_setup::RebindAccountAlias,
        iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias,
        iroha_data_model::isi::consensus_keys::RegisterConsensusKey,
        iroha_data_model::isi::consensus_keys::RotateConsensusKey,
        iroha_data_model::isi::consensus_keys::DisableConsensusKey,
        iroha_data_model::isi::consensus_keys::ApplyThresholdKeyLifecycleCertificateV1,
    ) {
        return true;
    }
    // Asset controls and CBDC policy records have Core owner/scope checks.
    if is_any!(
        iroha_data_model::isi::RegisterDataspaceAssetDefinition,
        iroha_data_model::isi::SetAssetKeyValue,
        iroha_data_model::isi::RemoveAssetKeyValue,
        iroha_data_model::isi::SetAssetTransferAvailability,
        iroha_data_model::isi::SetAssetTransferControl,
        iroha_data_model::isi::SetAssetHoldingLimit,
        iroha_data_model::isi::SetAssetTransferBlacklist,
        iroha_data_model::isi::asset_alias::SetAssetDefinitionAlias,
        iroha_data_model::isi::nexus::CreateFeeSponsorProgram,
        iroha_data_model::isi::nexus::StageFeeSponsorProgramRevision,
        iroha_data_model::isi::nexus::ActivateFeeSponsorProgramRevision,
        iroha_data_model::isi::nexus::PauseFeeSponsorProgram,
        iroha_data_model::isi::nexus::BeginCloseFeeSponsorProgram,
        iroha_data_model::isi::nexus::CloseFeeSponsorProgram,
        iroha_data_model::isi::nexus::EnrollFeeSponsorBeneficiary,
        iroha_data_model::isi::nexus::UnenrollFeeSponsorBeneficiary,
        iroha_data_model::isi::nexus::FundFeeSponsorProgram,
        iroha_data_model::isi::nexus::WithdrawFeeSponsorProgram,
    ) {
        return true;
    }
    // Smart-contract deployment and instance lifecycle enforce immutable subject,
    // code, nonce, and deployment permissions inside Core.
    if is_any!(
        iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode,
        iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1,
        iroha_data_model::isi::smart_contract_code::DeactivateContractInstance,
        iroha_data_model::isi::smart_contract_code::ActivateContractInstance,
        iroha_data_model::isi::smart_contract_code::SetContractParliamentDelegation,
        iroha_data_model::isi::smart_contract_code::OfferContractOwnership,
        iroha_data_model::isi::smart_contract_code::AcceptContractOwnership,
        iroha_data_model::isi::smart_contract_code::CancelContractOwnershipOffer,
        iroha_data_model::isi::smart_contract_code::CommitContractDeployment,
        iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes,
        iroha_data_model::isi::smart_contract_code::UploadSmartContractCodeChunk,
        iroha_data_model::isi::smart_contract_code::FinalizeSmartContractCodeUpload,
        iroha_data_model::isi::smart_contract_code::CancelSmartContractCodeUpload,
        iroha_data_model::isi::smart_contract_code::RemoveSmartContractBytes,
        iroha_data_model::isi::contract_alias::SetContractAlias,
    ) {
        return true;
    }
    // Native race handlers enforce wallet debits, gameplay signatures and proof settlement.
    if is_any!(
        iroha_data_model::isi::game::RegisterExecutionProofProfileV1,
        iroha_data_model::isi::game::VerifyExecutionProofV1,
        iroha_data_model::isi::game::SettleGameSessionV1,
        iroha_data_model::isi::game::SettleStockSessionV1,
        iroha_data_model::isi::game::OpenGameSessionV1,
        iroha_data_model::isi::game::JoinGameSessionV1,
        iroha_data_model::isi::game::StartGameSessionV1,
        iroha_data_model::isi::game::CommitGameCheckpointV1,
        iroha_data_model::isi::game::CommitStockCheckpointV1,
        iroha_data_model::isi::game::ChallengeGameSessionV1,
        iroha_data_model::isi::game::CommitGameInputsV1,
        iroha_data_model::isi::game::RevealGameInputsV1,
        iroha_data_model::isi::game::AdvanceGameDeadlineV1,
        iroha_data_model::isi::game::ExpireGameSessionV1,
        iroha_data_model::isi::game::ClaimGamePayoutV1,
        iroha_data_model::isi::game::StakeGameItemV1,
    ) {
        return true;
    }
    // Marketplace escrow handlers authenticate the seller, buyer, or dispute
    // resolver in Core and enforce the native asset-transfer controls. Admit
    // the complete lifecycle so opening custody always has a terminal path.
    if is_any!(
        iroha_data_model::isi::escrow::OpenAssetEscrow,
        iroha_data_model::isi::escrow::AcceptAssetEscrow,
        iroha_data_model::isi::escrow::MarkEscrowPaymentSent,
        iroha_data_model::isi::escrow::ReleaseAssetEscrow,
        iroha_data_model::isi::escrow::CancelAssetEscrow,
        iroha_data_model::isi::escrow::OpenEscrowDispute,
        iroha_data_model::isi::escrow::ResolveEscrowDispute,
    ) {
        return true;
    }
    // Generic locks debit only the signed opener. Core checks the destination or
    // release authority for drawdowns, the opener for cancellation, exact
    // remaining amounts, and the committed deadline for permissionless expiry.
    // Admit every terminal path while retaining those native custody checks.
    if is_any!(
        iroha_data_model::isi::escrow::OpenAssetLock,
        iroha_data_model::isi::escrow::DrawdownAssetLock,
        iroha_data_model::isi::escrow::CancelAssetLock,
        iroha_data_model::isi::escrow::ExpireAssetLock,
    ) {
        return true;
    }
    // Conditional escrows fund custody only from the signed opener's own
    // balance. Core accepts an attestation only from the exact configured
    // attestor, in strict sequence and strictly before the committed expiry,
    // and releases to the immutable beneficiary after the final condition.
    // Refund at or after expiry is permissionless and always returns custody
    // to the opener. Admit every terminal path while retaining those checks.
    if is_any!(
        iroha_data_model::isi::escrow::OpenConditionalEscrow,
        iroha_data_model::isi::escrow::AttestEscrowCondition,
        iroha_data_model::isi::escrow::ExpireConditionalEscrow,
    ) {
        return true;
    }
    // The repo lifecycle is admitted only through its registered outer box;
    // leaf wire identifiers stay unregistered. Core requires the initiator to
    // be the signer and to hold both exact whole-proposal settlement consents,
    // and accepts reverse and margin calls only from recorded participants.
    if is_any!(iroha_data_model::isi::repo::RepoInstructionBox) {
        return true;
    }
    // The bond-servicing kernel is admitted only through its registered outer
    // box; leaf wire identifiers stay unregistered. Core binds registration,
    // calls, paying-agent replacement and treasury retirement (a burn of the
    // issuer's own balance) to the issuer owning the scale-0 definition,
    // closing and defaults to the registered paying agent, funding to
    // the paying agent or issuer debiting its own balance, and claims to the
    // holder or a paying-agent push that always pays the holder. Recording is
    // open to any signer: the books are closed from the record date, so the
    // recorded entitlements do not depend on who records or when. Committed block
    // time gates every date.
    if is_any!(iroha_data_model::isi::bond::BondInstructionBox) {
        return true;
    }
    // Admit the complete native VPN escrow lifecycle so every lease retains
    // its settlement and timeout-refund terminal paths.
    if is_any!(
        iroha_data_model::isi::vpn::OpenVpnLeaseEscrow,
        iroha_data_model::isi::vpn::SettleVpnLease,
        iroha_data_model::isi::vpn::RefundExpiredVpnLease,
    ) {
        return true;
    }
    // Kaigi lifecycle, usage, and relay mutations enforce their host,
    // participant, relay, proof, and governance checks inside Core. The Initial
    // executor additionally protects each domain-owned call namespace above.
    if is_any!(
        iroha_data_model::isi::kaigi::CreateKaigi,
        iroha_data_model::isi::kaigi::JoinKaigi,
        iroha_data_model::isi::kaigi::LeaveKaigi,
        iroha_data_model::isi::kaigi::EndKaigi,
        iroha_data_model::isi::kaigi::RecordKaigiUsage,
        iroha_data_model::isi::kaigi::SetKaigiRelayManifest,
        iroha_data_model::isi::kaigi::RegisterKaigiRelay,
        iroha_data_model::isi::kaigi::UnregisterKaigiRelay,
        iroha_data_model::isi::kaigi::ReportKaigiRelayHealth,
        iroha_data_model::isi::kaigi_session::SetKaigiMediaKeyV1,
        iroha_data_model::isi::kaigi_session::PruneKaigiV1,
        iroha_data_model::isi::kaigi_session::SetKaigiTariffV1,
        iroha_data_model::isi::kaigi_session::FundKaigiUsageV1,
        iroha_data_model::isi::kaigi_session::ClaimKaigiUsageV1,
        iroha_data_model::isi::kaigi_session::RefundKaigiUsageV1,
    ) {
        return true;
    }
    // Cross-border settlement, relays, scoped governance mutations, and
    // authority-bound public agenda intake reach Core only where it enforces an
    // exact permission or proof, or persists the exact signed authority after
    // canonical payload validation. Keep the signed governance draft surface
    // usable while the fail-safe Initial executor is active; the lower-level
    // `zk::SubmitBallot` vendor instruction remains IVM-latch-only below.
    // Runtime support attestations and emergency containment carry their own
    // authority: Core verifies the validator's signature against the current
    // committee and the panel's endorsements against the committed panel.
    if is_any!(
        iroha_data_model::isi::runtime_upgrade::AttestRuntimeSupportV1,
        iroha_data_model::isi::runtime_upgrade::ContainRuntimeV1,
        iroha_data_model::isi::settlement::SettlementInstructionBox,
        iroha_data_model::isi::bridge::SubmitBridgeProof,
        iroha_data_model::isi::bridge::RecordBridgeReceipt,
        iroha_data_model::isi::governance::ProposeDeployContract,
        iroha_data_model::isi::governance::ProposeContractLifecycleGovernance,
        iroha_data_model::isi::governance::ProposeContractEmergencyHold,
        iroha_data_model::isi::governance::ProposeGlobalDataTriggerPermissionGovernance,
        iroha_data_model::isi::governance::ProposeRuntimeUpgradeProposal,
        iroha_data_model::isi::governance::ProposeEndorsedRuntimeUpgradeProposal,
        iroha_data_model::isi::governance::ProposeSccpRouteGovernance,
        iroha_data_model::isi::governance::ProposeSorafsProviderGovernance,
        iroha_data_model::isi::governance::ProposeValidationFeePayoutLifecycle,
        iroha_data_model::isi::governance::ProposeValidationFeePolicy,
        iroha_data_model::isi::governance::CreateParliamentGovernanceAttemptV1,
        iroha_data_model::isi::governance::SubmitParliamentLifecycleTransitionV1,
        iroha_data_model::isi::governance::CastZkBallot,
        iroha_data_model::isi::governance::CastPlainBallot,
        iroha_data_model::isi::governance::UpdatePlainConviction,
        iroha_data_model::isi::governance::SlashGovernanceLock,
        iroha_data_model::isi::governance::RestituteGovernanceLock,
        iroha_data_model::isi::ministry::SubmitAgendaProposal,
        iroha_data_model::isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation,
    ) {
        return true;
    }
    // Citizenship is a self-owned bonded lifecycle. Core binds the owner to the
    // signer and enforces the minimum bond, monotonic top-ups, and retained-bond
    // restrictions before allowing registration or release.
    if is_any!(
        iroha_data_model::isi::governance::RegisterCitizen,
        iroha_data_model::isi::governance::UnregisterCitizen,
        // Every economic action checks its exact committed role and prior revision in Core.
        iroha_data_model::isi::producer_finance::ExecuteEconomicOperationV1,
        // Creating a referendum takes a citizenship record at the configured bond.
        iroha_data_model::isi::citizen_referendum::CreateCitizenReferendumV1,
    ) {
        return true;
    }
    // Retail identifier policies and claims are bound to their signed policy and
    // RAM-LFE proof state by Core.
    if is_any!(
        iroha_data_model::isi::identifier::RegisterIdentifierPolicy,
        iroha_data_model::isi::identifier::ActivateIdentifierPolicy,
        iroha_data_model::isi::identifier::ClaimIdentifier,
        iroha_data_model::isi::identifier::RevokeIdentifier,
        iroha_data_model::isi::ram_lfe::RegisterRamLfeProgramPolicy,
        iroha_data_model::isi::ram_lfe::ActivateRamLfeProgramPolicy,
        iroha_data_model::isi::ram_lfe::DeactivateRamLfeProgramPolicy,
    ) {
        return true;
    }
    // Self-owned validator lifecycle reaches the exact ownership, lane policy,
    // consensus-key, custody, and election checks in Core.
    if is_any!(
        iroha_data_model::isi::staking::RegisterPublicLaneCandidate,
        iroha_data_model::isi::staking::RegisterPublicLaneValidator,
        iroha_data_model::isi::staking::ActivatePublicLaneValidator,
        iroha_data_model::isi::staking::ExitPublicLaneValidator,
    ) {
        return true;
    }
    // User-owned staking and reward actions bind the signed authority to the
    // validator, staker, or reward recipient inside Core. They must reach those
    // exact stateful checks while the fail-safe Initial executor is installed.
    if is_any!(
        iroha_data_model::isi::staking::RebindPublicLaneValidatorPeer,
        iroha_data_model::isi::staking::BondPublicLaneStake,
        iroha_data_model::isi::staking::SchedulePublicLaneUnbond,
        iroha_data_model::isi::staking::FinalizePublicLaneUnbond,
        iroha_data_model::isi::staking::ClaimPublicLaneRewards,
    ) {
        return true;
    }
    // Archive registration enforces the registry policy/revision, exact signed
    // publisher/network/body binding, admitted provider owner and receipt proof
    // inside Core. Replay also requires the immutable original registrant.
    if is_any!(iroha_data_model::isi::musubi::RegisterMusubiArchiveV1) {
        return true;
    }
    // Sole direct signed native operations can ratchet or challenge only their authority's
    // network-bound outbox. Core owns the exact origin, lineage, floor, and current row checks.
    if is_any!(
        iroha_data_model::isi::musubi::AdvanceMusubiPinOutboxV1,
        iroha_data_model::isi::musubi::CheckMusubiPinOutboxV1
    ) {
        return true;
    }
    // The Initial executor is a deliberately narrow CBDC bootstrap profile.
    // Proof-bound social, endorsement, ZK, and other Musubi operations are not part of
    // the PK release surface and remain closed until an installed executor
    // explicitly admits them.
    false
}
fn initial_genesis_instruction_is_explicitly_admitted(instruction: &InstructionBox) -> bool {
    let any = instruction.as_any();
    macro_rules! is_any {
        ($($ty:ty),+ $(,)?) => {
            false $(|| any.downcast_ref::<$ty>().is_some())+
        };
    }
    // Genesis has a small, explicit bootstrap-only surface in addition to the
    // ordinary Initial-executor surface. Never treat "genesis" as permission to
    // execute an otherwise unclassified native instruction: several instruction
    // families consult process-local policy and would make the signed bootstrap
    // state depend on the node which happened to execute it.
    is_any!(
        iroha_data_model::isi::verifying_keys::RegisterVerifyingKey,
        iroha_data_model::isi::verifying_keys::UpdateVerifyingKey,
        iroha_data_model::isi::soradns::PublishDirectory,
        iroha_data_model::isi::soradns::RevokeResolver,
        iroha_data_model::isi::soradns::UnrevokeResolver,
        iroha_data_model::isi::soradns::AddReleaseSigner,
        iroha_data_model::isi::soradns::RemoveReleaseSigner,
        iroha_data_model::isi::soradns::SetDirectoryRotationPolicy,
        iroha_data_model::isi::content::PublishContentBundle,
        iroha_data_model::isi::content::RetireContentBundle,
        iroha_data_model::isi::zk::RegisterZkAsset,
        iroha_data_model::isi::zk::ScheduleConfidentialPolicyTransition,
        iroha_data_model::isi::zk::CancelConfidentialPolicyTransition,
        iroha_data_model::isi::staking::SlashPublicLaneValidator,
    )
}
/// The existing reference feed needs registration and signed observations
/// after genesis. Only aggregation needs the governed oracle host. Consult
/// the current root lazily and never cache activation across root changes.
fn initial_oracle_input(
    instruction: &InstructionBox,
    is_genesis: bool,
    oracle_selected: impl FnOnce() -> bool,
) -> bool {
    use iroha_data_model::isi::oracle::{
        AggregateOracleFeed, RegisterOracleFeed, SubmitOracleObservation,
    };

    let any = instruction.as_any();
    !is_genesis
        && (any.is::<RegisterOracleFeed>()
            || any.is::<SubmitOracleObservation>()
            || (any.is::<AggregateOracleFeed>() && oracle_selected()))
}

#[allow(clippy::too_many_lines)]
fn validate_initial_native_instruction_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &InstructionBox,
    is_genesis: bool,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    use iroha_data_model::isi::{BurnBox, MintBox, RegisterBox, UnregisterBox};
    let any = instruction.as_any();
    let deny = |message: &'static str| Err(ValidationFail::NotPermitted(message.to_owned()).into());
    if let Some(mutation) =
        any.downcast_ref::<iroha_data_model::isi::sorafs::MutateSorafsStreamTokenCustody>()
    {
        let permission = executor_permission::sorafs::CanManageSorafsStreamTokenCustody {
            provider_id: mutation.provider_id,
        };
        if initial_authority_has_exact_permission(
            state_transaction,
            authority,
            &(permission.into()),
        )? {
            return Ok(());
        }
        return deny("Exact provider-scoped stream-token custody permission is required");
    }
    if let Some(mutation) =
        any.downcast_ref::<iroha_data_model::isi::sorafs::MutateSorafsFinalPromotionAuthority>()
    {
        use iroha_data_model::sorafs::final_promotion_authority::FinalPromotionAuthorityActionV1;
        if let FinalPromotionAuthorityActionV1::Check(check) = &mutation.action
            && authority == &check.expected_operator
        {
            return deny("Receipt observer must differ from the expected operator");
        }
        let permission: Permission = match &mutation.action {
            FinalPromotionAuthorityActionV1::Configure(_)
            | FinalPromotionAuthorityActionV1::Enroll(_)
            | FinalPromotionAuthorityActionV1::Revoke(_) => {
                executor_permission::sorafs::CanManageSorafsFinalPromotionCustody {
                    deployment_id: mutation.deployment_id.clone(),
                }
                .into()
            }
            FinalPromotionAuthorityActionV1::Reserve(_)
            | FinalPromotionAuthorityActionV1::Complete(_)
            | FinalPromotionAuthorityActionV1::Expire(_) => {
                executor_permission::sorafs::CanOperateSorafsFinalPromotion {
                    deployment_id: mutation.deployment_id.clone(),
                }
                .into()
            }
            FinalPromotionAuthorityActionV1::Check(_) => {
                executor_permission::sorafs::CanCheckSorafsFinalPromotion {
                    deployment_id: mutation.deployment_id.clone(),
                }
                .into()
            }
        };
        if initial_authority_has_exact_permission(state_transaction, authority, &(permission))? {
            return Ok(());
        }
        return deny("Exact deployment-scoped final-promotion action permission is required");
    }
    if let Some(mutation) = any
        .downcast_ref::<iroha_data_model::isi::sorafs::MutateSorafsFinalPromotionAccountCustody>(
    ) {
        use iroha_data_model::sorafs::final_promotion_account_custody::FinalPromotionAccountCustodyActionV1;
        if let FinalPromotionAccountCustodyActionV1::Check(check) = &mutation.action
            && authority == &check.expected_account
        {
            return deny("Account-custody observer must differ from the target account");
        }
        let permission: Permission = match &mutation.action {
            FinalPromotionAccountCustodyActionV1::Configure(_)
            | FinalPromotionAccountCustodyActionV1::Enroll(_)
            | FinalPromotionAccountCustodyActionV1::Revoke(_) => {
                executor_permission::sorafs::CanManageSorafsFinalPromotionAccountCustody {
                    deployment_id: mutation.deployment_id.clone(),
                }
                .into()
            }
            FinalPromotionAccountCustodyActionV1::Check(_) => {
                executor_permission::sorafs::CanCheckSorafsFinalPromotionAccountCustody {
                    deployment_id: mutation.deployment_id.clone(),
                }
                .into()
            }
        };
        if initial_authority_has_exact_permission(state_transaction, authority, &(permission))? {
            return Ok(());
        }
        return deny("Exact deployment-scoped account-custody action permission is required");
    }
    if let Some(create) = any.downcast_ref::<iroha_data_model::isi::kaigi::CreateKaigi>()
        && !is_genesis
        && !can_modify_domain_metadata_initial(
            state_transaction,
            authority,
            &create.call.id.domain_id,
        )?
    {
        return deny("authority cannot create a Kaigi in this domain");
    }
    // Direct multisig mutations are accepted only from the account being changed
    // (including its active rekey lineage), or from an exact controller delegate.
    // The transaction layer still applies the native multisig proposal/quorum flow
    // before the instruction reaches this gate.
    let direct_multisig_target = any
        .downcast_ref::<iroha_data_model::isi::AddSignatory>()
        .map(|instruction| &instruction.account)
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::RemoveSignatory>()
                .map(|instruction| &instruction.account)
        })
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::SetAccountQuorum>()
                .map(|instruction| &instruction.account)
        });
    if let Some(target) = direct_multisig_target
        && !is_genesis
        && !initial_accounts_share_active_lineage(state_transaction, authority, target)?
        && !can_replace_account_controller_initial(state_transaction, authority, target)?
    {
        return deny("authority cannot mutate another account's multisig controller");
    }
    if let Some(set_parameter) = any.downcast_ref::<iroha_data_model::isi::SetParameter>() {
        if matches!(
            set_parameter.inner(),
            iroha_data_model::parameter::Parameter::Custom(parameter)
                if parameter.id() == &iroha_data_model::nexus::ValidatorCommitteeOperationV1::parameter_id()
        ) {
            // This reserved envelope is a native preparation command. Its Core
            // handler checks the exact staked owner, generation, frozen attempt
            // and possession/readiness proofs; it never writes a generic parameter.
            return Ok(());
        }
        if matches!(
            set_parameter.inner(),
            iroha_data_model::parameter::Parameter::Custom(parameter)
                if parameter.id().name().as_ref()
                    == iroha_data_model::nexus::DataSpaceRetirementRequestV1::PARAMETER_ID_STR
        ) {
            // Owner-signed dataspace retirement. Its Core handler requires the signer to be
            // the exact active SNS owner and generation of the catalogued dataspace and writes
            // only the protected retirement record; it never stores this request.
            return Ok(());
        }
        if matches!(
            set_parameter.inner(),
            iroha_data_model::parameter::Parameter::Custom(parameter)
                if iroha_data_model::hijiri::is_hijiri_parameter_id(parameter.id())
        ) {
            if is_genesis
                || initial_authority_has_exact_permission(
                    state_transaction,
                    authority,
                    &(executor_permission::parameter::CanSetHijiriParameters.into()),
                )?
            {
                return Ok(());
            }
            return deny("Can't set Hijiri parameters without CanSetHijiriParameters");
        }
        if matches!(
            set_parameter.inner(),
            iroha_data_model::parameter::Parameter::Custom(parameter)
                if iroha_data_model::validation_fee::is_reserved_validation_fee_parameter_id(
                    parameter.id()
                )
        ) {
            return deny(
                "validation-fee governance parameters can only be changed by an enacted SORA Parliament proposal",
            );
        }
        if is_genesis
            || initial_authority_has_exact_permission(
                state_transaction,
                authority,
                &(executor_permission::parameter::CanSetParameters.into()),
            )?
        {
            return Ok(());
        }
        return deny("Can't set network parameters without CanSetParameters");
    }
    if any
        .downcast_ref::<iroha_data_model::isi::Upgrade>()
        .is_some()
    {
        if is_genesis
            || initial_authority_has_exact_permission(
                state_transaction,
                authority,
                &(executor_permission::executor::CanUpgradeExecutor.into()),
            )?
        {
            return Ok(());
        }
        return deny("Can't upgrade executor without CanUpgradeExecutor");
    }
    // A root that selected the governed content-publishing permission admits content bundles
    // after genesis (`crate::runtime::content_publish_permission`); every other root keeps the
    // baseline's genesis-only rule below.
    if !is_genesis
        && crate::runtime::content_publish_permission::selected(
            state_transaction.world.runtime_selection(),
        )
    {
        if any
            .downcast_ref::<iroha_data_model::isi::content::RetireContentBundle>()
            .is_some()
        {
            // Core lets only the bundle's creator retire it.
            return Ok(());
        }
        if any
            .downcast_ref::<iroha_data_model::isi::content::PublishContentBundle>()
            .is_some()
        {
            if !crate::runtime::content_publish_permission::active(
                state_transaction.world.runtime_selection(),
            ) {
                return deny("content publishing is restricted on this root");
            }
            if authority_has_direct_permission(
                &state_transaction.world,
                authority,
                &crate::runtime::content_publish_permission::token(),
            )? {
                return Ok(());
            }
            return deny(
                "publishing a content bundle requires a direct CanPublishContentBundle grant",
            );
        }
    }
    // The default executor does not admit these authority-free administrative
    // instructions. Genesis may seed their state, but post-genesis callers must use
    // the corresponding governed lifecycle instead of falling through Core Execute.
    let default_denied_administrative_instruction =
        initial_genesis_instruction_is_explicitly_admitted(instruction);
    if !is_genesis && default_denied_administrative_instruction {
        return deny("administrative instruction requires an explicit governed lifecycle");
    }
    let validator_owner = any
        .downcast_ref::<iroha_data_model::isi::staking::RegisterPublicLaneCandidate>()
        .map(|isi| &isi.registration.validator)
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::staking::RegisterPublicLaneValidator>()
                .map(|isi| &isi.validator)
        })
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::staking::ActivatePublicLaneValidator>()
                .map(|isi| &isi.validator)
        })
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::staking::ExitPublicLaneValidator>()
                .map(|isi| &isi.validator)
        })
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::staking::RebindPublicLaneValidatorPeer>()
                .map(|isi| &isi.validator)
        });
    if !is_genesis && validator_owner.is_some_and(|owner| owner != authority) {
        return deny("public validator lifecycle requires the validator account authority");
    }

    if (any
        .downcast_ref::<iroha_data_model::isi::register::RegisterPeerWithPop>()
        .is_some()
        || any
            .downcast_ref::<iroha_data_model::isi::register::RegisterCommitteePeerWithPop>()
            .is_some())
        && !is_genesis
        && !initial_authority_has_exact_permission(
            state_transaction,
            authority,
            &(executor_permission::peer::CanManagePeers.into()),
        )?
    {
        return deny("peer registration requires CanManagePeers");
    }
    if let Some(register) = any.downcast_ref::<RegisterBox>() {
        if matches!(register, RegisterBox::Domain(_)) && !is_genesis {
            return deny("raw domain registration is reserved for genesis; use EnsureAlias");
        }
        let allowed = match register {
            RegisterBox::Peer(_) => {
                is_genesis
                    || initial_authority_has_exact_permission(
                        state_transaction,
                        authority,
                        &(executor_permission::peer::CanManagePeers.into()),
                    )?
            }
            RegisterBox::Domain(_)
            | RegisterBox::AssetDefinition(_)
            | RegisterBox::Role(_)
            | RegisterBox::Trigger(_) => true,
            RegisterBox::Nft(register) => can_register_nft_initial(
                state_transaction,
                authority,
                register.object().id().domain(),
            )?,
            RegisterBox::Account(register) => {
                if [
                    iroha_data_model::asset::ASSET_TRANSFER_CONTROL_METADATA_KEY,
                    iroha_data_model::validation_fee::RETAIL_FEE_ENROLLMENT_METADATA_KEY,
                    iroha_data_model::smart_contract::CONTRACT_DEPLOY_NONCE_METADATA_KEY,
                ]
                .into_iter()
                .any(|key| register.object().metadata.get(key).is_some())
                {
                    return deny("account registration cannot seed reserved native metadata");
                }
                true
            }
        };
        if !allowed {
            return deny("authority cannot register this resource");
        }
    }
    if let Some(unregister) = any.downcast_ref::<UnregisterBox>() {
        if let UnregisterBox::Account(unregister) = unregister
            && state_transaction
                .world
                .account(unregister.object())
                .is_ok_and(|account| {
                    account
                        .metadata()
                        .get(iroha_data_model::asset::ASSET_TRANSFER_CONTROL_METADATA_KEY)
                        .is_some()
                })
        {
            return deny(
                "account with native asset transfer-control state must clear it through dedicated instructions before removal",
            );
        }
        let allowed = match unregister {
            UnregisterBox::Peer(_) => {
                is_genesis
                    || initial_authority_has_exact_permission(
                        state_transaction,
                        authority,
                        &(executor_permission::peer::CanManagePeers.into()),
                    )?
            }
            UnregisterBox::Domain(unregister) => {
                is_genesis
                    || can_unregister_domain_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::Account(unregister) => {
                is_genesis
                    || can_unregister_account_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::AssetDefinition(unregister) => {
                is_genesis
                    || can_unregister_asset_definition_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::Nft(unregister) => {
                is_genesis
                    || can_unregister_nft_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::Trigger(unregister) => {
                is_genesis
                    || can_unregister_trigger_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::Role(_) => true,
        };
        if !allowed {
            return deny("authority cannot remove this resource");
        }
    }
    if let Some(mint) = any.downcast_ref::<MintBox>()
        && let MintBox::TriggerRepetitions(mint) = mint
        && !is_genesis
        && !can_modify_trigger_initial(state_transaction, authority, mint.destination())?
    {
        return deny("authority cannot modify trigger repetitions");
    }
    if let Some(burn) = any.downcast_ref::<BurnBox>() {
        let allowed = match burn {
            BurnBox::Asset(burn) => {
                is_genesis
                    || can_burn_asset_initial(state_transaction, authority, burn.destination())?
            }
            BurnBox::TriggerRepetitions(burn) => {
                is_genesis
                    || can_modify_trigger_initial(state_transaction, authority, burn.destination())?
            }
        };
        if !allowed {
            return deny("authority cannot burn this resource");
        }
    }
    if let Some(execute) = any.downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
        && !is_genesis
        && !can_execute_trigger_initial(state_transaction, authority, execute.trigger())?
    {
        return deny("authority cannot execute this trigger");
    }
    if let Some(set) = any.downcast_ref::<SetKeyValueBox>() {
        let allowed = match set {
            SetKeyValueBox::Domain(set) => {
                if crate::smartcontracts::isi::kaigi::is_reserved_kaigi_metadata_key(set.key()) {
                    return deny("native Kaigi metadata keys cannot be changed directly");
                }
                is_genesis
                    || can_modify_domain_metadata_initial(
                        state_transaction,
                        authority,
                        set.object(),
                    )?
            }
            SetKeyValueBox::Account(set) => {
                if crate::smartcontracts::isi::multisig::is_reserved_multisig_metadata_key(
                    set.key(),
                ) {
                    return deny("native multisig metadata keys cannot be changed directly");
                }
                // Native enrollment validates the issuer's exact registration domain and
                // protected wallet identity. Ordinary metadata ownership cannot grant it.
                set.key().as_ref()
                    == iroha_data_model::validation_fee::RETAIL_FEE_ENROLLMENT_METADATA_KEY
                    || is_genesis
                    || can_modify_account_metadata(
                        &state_transaction.world,
                        authority,
                        set.object(),
                    )?
            }
            SetKeyValueBox::AssetDefinition(set) => {
                is_genesis
                    || can_modify_asset_definition_metadata(
                        &state_transaction.world,
                        authority,
                        set.object(),
                    )?
            }
            SetKeyValueBox::Nft(set) => {
                is_genesis
                    || can_modify_nft_metadata_initial(state_transaction, authority, set.object())?
            }
            SetKeyValueBox::Trigger(set) => {
                is_genesis
                    || can_modify_trigger_metadata_initial(
                        state_transaction,
                        authority,
                        set.object(),
                    )?
            }
        };
        if !allowed {
            return deny("authority cannot modify this metadata");
        }
    }
    if let Some(remove) = any.downcast_ref::<RemoveKeyValueBox>() {
        let allowed = match remove {
            RemoveKeyValueBox::Domain(remove) => {
                if crate::smartcontracts::isi::kaigi::is_reserved_kaigi_metadata_key(remove.key()) {
                    return deny("native Kaigi metadata keys cannot be changed directly");
                }
                is_genesis
                    || can_modify_domain_metadata_initial(
                        state_transaction,
                        authority,
                        remove.object(),
                    )?
            }
            RemoveKeyValueBox::Account(remove) => {
                if crate::smartcontracts::isi::multisig::is_reserved_multisig_metadata_key(
                    remove.key(),
                ) {
                    return deny("native multisig metadata keys cannot be changed directly");
                }
                is_genesis
                    || can_modify_account_metadata(
                        &state_transaction.world,
                        authority,
                        remove.object(),
                    )?
            }
            RemoveKeyValueBox::AssetDefinition(remove) => {
                is_genesis
                    || can_modify_asset_definition_metadata(
                        &state_transaction.world,
                        authority,
                        remove.object(),
                    )?
            }
            RemoveKeyValueBox::Nft(remove) => {
                is_genesis
                    || can_modify_nft_metadata_initial(
                        state_transaction,
                        authority,
                        remove.object(),
                    )?
            }
            RemoveKeyValueBox::Trigger(remove) => {
                is_genesis
                    || can_modify_trigger_metadata_initial(
                        state_transaction,
                        authority,
                        remove.object(),
                    )?
            }
        };
        if !allowed {
            return deny("authority cannot remove this metadata");
        }
    }
    if let Some(set) = any.downcast_ref::<iroha_data_model::isi::SetAssetKeyValue>()
        && !is_genesis
        && !can_modify_asset_metadata_initial(state_transaction, authority, set.asset())?
    {
        return deny("authority cannot modify this asset metadata");
    }
    if let Some(remove) = any.downcast_ref::<iroha_data_model::isi::RemoveAssetKeyValue>()
        && !is_genesis
        && !can_modify_asset_metadata_initial(state_transaction, authority, remove.asset())?
    {
        return deny("authority cannot remove this asset metadata");
    }
    let recovery_account = any
        .downcast_ref::<iroha_data_model::isi::ReplaceAccountController>()
        .map(iroha_data_model::isi::ReplaceAccountController::account)
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::SetAccountRecoveryPolicy>()
                .map(iroha_data_model::isi::SetAccountRecoveryPolicy::account)
        })
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::ClearAccountRecoveryPolicy>()
                .map(iroha_data_model::isi::ClearAccountRecoveryPolicy::account)
        });
    if let Some(account) = recovery_account
        && !is_genesis
        && !can_replace_account_controller_initial(state_transaction, authority, account)?
    {
        return deny("authority cannot replace another account's controller or recovery policy");
    }
    if let Some(set_alias) =
        any.downcast_ref::<iroha_data_model::isi::asset_alias::SetAssetDefinitionAlias>()
        && !is_genesis
        && !authority_owns_asset_definition(
            &state_transaction.world,
            authority,
            &set_alias.asset_definition_id,
        )?
    {
        return deny("only the asset-definition owner may change its alias");
    }
    if matches!(
        crate::smartcontracts::isi::registered_native_instruction_initial_admission(instruction),
        Some(crate::smartcontracts::isi::InitialNativeInstructionAdmission::Closed)
    ) {
        return Err(ValidationFail::NotPermitted(
            crate::smartcontracts::isi::INITIAL_NATIVE_INSTRUCTION_CLOSED_REASON.to_owned(),
        )
        .into());
    }
    // Aggregate is a separate operation. Preserve the old root's admission
    // rules until the named oracle host is both implemented and selected.
    // The handler still checks feed membership, the window and quorum.
    let oracle_input = initial_oracle_input(instruction, is_genesis, || {
        static ABI: std::sync::OnceLock<Option<[u8; 32]>> = std::sync::OnceLock::new();
        ABI.get_or_init(ivm_abi::syscalls::oracle_reading_abi_hash)
            .as_ref()
            .is_some_and(|hash| {
                crate::smartcontracts::ivm::profile::resolve_abi_hash(
                    &state_transaction.world,
                    hash,
                )
                .is_some_and(|profile| !profile.is_implicit())
            })
    });
    if !(oracle_input
        || initial_native_instruction_is_explicitly_admitted(instruction)
        || is_genesis && initial_genesis_instruction_is_explicitly_admitted(instruction))
    {
        return Err(ValidationFail::NotPermitted(format!(
            "Initial executor does not admit unclassified native instruction `{}`",
            instruction.id()
        ))
        .into());
    }
    Ok(())
}
fn authority_owns_asset_definition(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    asset_definition_id: &AssetDefinitionId,
) -> Result<bool, ValidationFail> {
    world
        .asset_definition(asset_definition_id)
        .map(|definition| definition.owned_by() == authority)
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))
}
fn can_mint_asset(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    asset_id: &AssetId,
) -> Result<bool, ValidationFail> {
    if authority_owns_asset_definition(world, authority, asset_id.definition())? {
        return Ok(true);
    }
    let by_definition: Permission = executor_permission::asset::CanMintAssetWithDefinition {
        asset_definition: asset_id.definition().clone(),
    }
    .into();
    if authority_has_permission(world, authority, &by_definition)? {
        return Ok(true);
    }
    let exact_destination: Permission = executor_permission::asset::CanMintAssetToAccount {
        asset_definition: asset_id.definition().clone(),
        account: asset_id.account().clone(),
    }
    .into();
    authority_has_permission(world, authority, &exact_destination)
}
fn can_modify_asset_definition_metadata(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    asset_definition_id: &AssetDefinitionId,
) -> Result<bool, ValidationFail> {
    if authority_owns_asset_definition(world, authority, asset_definition_id)? {
        return Ok(true);
    }
    let required: Permission =
        executor_permission::asset_definition::CanModifyAssetDefinitionMetadata {
            asset_definition: asset_definition_id.clone(),
        }
        .into();
    authority_has_permission(world, authority, &required)
}
pub(crate) fn enforce_contract_entrypoint_authorization(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    context: &ContractCallExecutionContext,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    let authorization = context.entrypoint_authorization();
    if context.contract_address.is_none()
        && matches!(authorization, EntrypointAuthorizationV1::Anyone)
    {
        return Ok(());
    }
    let contract_address = context.contract_address.as_ref().ok_or_else(|| {
        ValidationFail::NotPermitted(
            "permissioned contract entrypoint is missing its immutable contract address".to_owned(),
        )
    })?;
    enforce_named_contract_entrypoint_authorization(
        world,
        authority,
        contract_address,
        context.entrypoint.as_deref().unwrap_or("main"),
        authorization,
    )
}
/// Authorize a prepared deployed-contract selector and capture its immutable apply snapshot.
pub(crate) fn authorize_prepared_contract_selector(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract: &ivm::PreparedContract,
    selector: &str,
    identity: &code::BoundContractIdentity,
) -> Result<
    ContractEntrypointAuthorizationSnapshot,
    crate::execution_attempt::ExecutionAttemptError<ValidationFail>,
> {
    let selector = selector.trim();
    if selector.is_empty() {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint must not be empty".to_owned(),
        )
        .into());
    }
    let (_, permission, _) = resolve_prepared_contract_entrypoint(contract, selector)?;
    let snapshot = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        selector.to_owned(),
        permission,
        identity,
    );
    snapshot.validate(world)?;
    Ok(snapshot)
}
/// Authorize a prepared deployed-contract read-only selector and capture its immutable snapshot.
pub(crate) fn authorize_prepared_contract_view_selector(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract: &ivm::PreparedContract,
    selector: &str,
    identity: &code::BoundContractIdentity,
) -> Result<
    ContractEntrypointAuthorizationSnapshot,
    crate::execution_attempt::ExecutionAttemptError<ValidationFail>,
> {
    let selector = selector.trim();
    if selector.is_empty() {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint must not be empty".to_owned(),
        )
        .into());
    }
    let (_, permission, _) = resolve_prepared_contract_view_entrypoint(contract, selector)?;
    let snapshot = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        selector.to_owned(),
        permission,
        identity,
    );
    snapshot.validate(world)?;
    Ok(snapshot)
}
/// Authorize a prepared raw-IVM selector and capture its immutable apply snapshot.
pub(crate) fn authorize_prepared_raw_contract_selector(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract: &ivm::PreparedContract,
    selector: &str,
    identity: &code::BoundContractIdentity,
) -> Result<
    ContractEntrypointAuthorizationSnapshot,
    crate::execution_attempt::ExecutionAttemptError<ValidationFail>,
> {
    let selector = selector.trim();
    if selector.is_empty() {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint must not be empty".to_owned(),
        )
        .into());
    }
    let (_, permission, _) = resolve_prepared_raw_contract_entrypoint(contract, selector)?;
    let snapshot = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        selector.to_owned(),
        permission,
        identity,
    );
    snapshot.validate(world)?;
    Ok(snapshot)
}
/// Enforce the compiler-verified permission attached to a named public entrypoint.
///
/// Overlay preparation, live overlay application, direct execution, triggers, and nested calls all
/// use this helper so none of those paths can drift into a weaker authorization policy.
///
/// # Errors
/// Returns a completed permission rejection or the original local refusal when an existing
/// permission payload could not be inspected. Read-only transports must expose the latter as
/// retryable capacity, never as a completed contract denial.
pub fn enforce_named_contract_entrypoint_authorization(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    entrypoint: &str,
    authorization: &EntrypointAuthorizationV1,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    let manifest = current_contract_authorization_manifest(world, contract_address)?;
    let (kind, declaration) = manifest.authorization(entrypoint).ok_or_else(|| {
        ValidationFail::NotPermitted(
            "contract entrypoint is not declared by the current code".to_owned(),
        )
    })?;
    if declaration != authorization {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint authorization differs from the current signed declaration"
                .to_owned(),
        )
        .into());
    }
    let granted = match authorization {
        EntrypointAuthorizationV1::Anyone => true,
        EntrypointAuthorizationV1::RuntimeLifecycle => {
            if !matches!(
                kind,
                iroha_data_model::smart_contract::manifest::EntryPointKind::Hajimari
                    | iroha_data_model::smart_contract::manifest::EntryPointKind::Kaizen
            ) {
                return Err(ValidationFail::NotPermitted(
                    "runtime lifecycle authorization requires a lifecycle hook".to_owned(),
                )
                .into());
            }
            authority_has_borrowed_permission(
                world,
                authority,
                "CanInvokeContractEntrypoint",
                |permission| {
                    #[derive(crate::json_macros::JsonDeserialize)]
                    #[norito(deny_unknown_fields)]
                    struct LifecycleGrant {
                        contract: iroha_data_model::smart_contract::ContractAddress,
                        entrypoint: String,
                    }
                    read_permission_payload::<LifecycleGrant>(permission).map(|grant| {
                        grant.is_some_and(|grant| {
                            grant.contract == *contract_address && grant.entrypoint == entrypoint
                        })
                    })
                },
            )?
        }
        EntrypointAuthorizationV1::Permission(name) => {
            let declaration = manifest
                .permissions()
                .iter()
                .find(|declaration| &declaration.name == name)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(
                        "contract authorization refers to an undeclared permission".to_owned(),
                    )
                })?;
            match &declaration.scope {
                ContractPermissionScopeV1::Instance => authority_has_borrowed_permission(
                    world,
                    authority,
                    "CanUseContractPermission",
                    |permission| {
                        #[derive(crate::json_macros::JsonDeserialize)]
                        #[norito(deny_unknown_fields)]
                        struct InstanceGrant {
                            contract: iroha_data_model::smart_contract::ContractAddress,
                            permission: iroha_model_base::name::Name,
                        }
                        read_permission_payload::<InstanceGrant>(permission).map(|grant| {
                            grant.is_some_and(|grant| {
                                grant.contract == *contract_address && &grant.permission == name
                            })
                        })
                    },
                )?,
                ContractPermissionScopeV1::Chain { permission_name } => {
                    authority_has_borrowed_permission(
                        world,
                        authority,
                        permission_name.as_ref(),
                        |permission| {
                            // Chain imports denote exactly the null token, never a typed builtin payload.
                            Ok(permission.payload().get() == "null")
                        },
                    )?
                }
            }
        }
    };
    if granted {
        Ok(())
    } else {
        let required = match authorization {
            EntrypointAuthorizationV1::Permission(name) => format!("permission `{name}`"),
            EntrypointAuthorizationV1::RuntimeLifecycle => {
                "CanInvokeContractEntrypoint lifecycle grant".to_owned()
            }
            EntrypointAuthorizationV1::Anyone => {
                unreachable!("anyone authorization is granted above")
            }
        };
        Err(ValidationFail::NotPermitted(format!(
            "contract entrypoint `{entrypoint}` on `{contract_address}` requires its declared exact authorization: {required}"
        )).into())
    }
}
/// Borrow the permission catalog for an active invocation only.
fn current_contract_authorization_manifest<'a>(
    world: &'a impl WorldReadOnly,
    contract: &iroha_data_model::smart_contract::ContractAddress,
) -> Result<code::registered_manifest::RegisteredManifest<'a>, ValidationFail> {
    world.contract_instances().get(contract).ok_or_else(|| {
        ValidationFail::NotPermitted("contract permission requires a live instance".to_owned())
    })?;
    retained_contract_authorization_manifest(world, contract)
}
/// Borrow the last bound artifact's catalog for permission mutation, including suspension.
/// Binding validation rejects mismatched active and retained identities before any catalog read.
fn retained_contract_authorization_manifest<'a>(
    world: &'a impl WorldReadOnly,
    contract: &iroha_data_model::smart_contract::ContractAddress,
) -> Result<code::registered_manifest::RegisteredManifest<'a>, ValidationFail> {
    let code_hash = code::fetch_contract_lifecycle_binding(world, contract)
        .map_err(ValidationFail::NotPermitted)?
        .and_then(|binding| binding.lifecycle.retained_code_hash)
        .ok_or_else(|| {
            ValidationFail::NotPermitted(
                "contract permission requires a retained artifact binding".to_owned(),
            )
        })?;
    let dataspace = contract
        .dataspace_id()
        .map_err(|_| ValidationFail::NotPermitted("invalid contract dataspace".to_owned()))?;
    code::registered_manifest::RegisteredManifest::get(
        world,
        &iroha_data_model::smart_contract::ContractArtifactId::new(dataspace, code_hash),
    )
    .ok_or_else(|| {
        ValidationFail::NotPermitted(
            "contract permission requires the current signed manifest".to_owned(),
        )
    })
}

fn enforce_transaction_contract_permission_before_proof_verification<R>(
    state: &R,
    authority: &AccountId,
    transaction: &SignedTransaction,
    ivm_cache: &mut IvmCache,
    execution_height: u64,
    execution_dataspace: DataSpaceId,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<ValidationFail>>
where
    R: StateReadOnly,
{
    match transaction.instructions() {
        // Batch calls are authorized immediately before each ordered invocation. A preceding
        // item may legitimately install or update the binding which a later call observes, so
        // validating every call against the pre-batch world would break atomic state visibility.
        Executable::Instructions(_) | Executable::Batch(_) => Ok(()),
        Executable::ContractCall(call) => {
            root_scope::ensure_committed_contract_scope(state.world(), &call.contract_address)?;
            code::ensure_contract_execution_allowed(
                state.world(),
                &call.contract_address,
                execution_height,
            )
            .map_err(ValidationFail::NotPermitted)?;
            let identity = code::fetch_bound_contract_identity(state, &call.contract_address)?
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` not found in WSV",
                        call.contract_address
                    ))
                })?;
            ensure_contract_invocation_code_hash(call, identity.code_hash)?;
            let artifact_id = iroha_data_model::smart_contract::ContractArtifactId::for_address(
                &identity.contract_address,
                identity.code_hash,
            )
            .map_err(|_| ValidationFail::NotPermitted("invalid contract dataspace".into()))?;
            let c10 = code::registered_manifest::RegisteredManifest::captured_c10(
                state.world(),
                &artifact_id,
            )?;
            let code_bytes = state
                .world()
                .contract_code()
                .get(&artifact_id)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract bytecode `{}` not found in WSV",
                        identity.code_hash
                    ))
                })?;
            let profile = if c10 {
                crate::smartcontracts::ivm::host_profile::ensure_at_height(
                    state.world(),
                    ivm::IvmProfileId::C10_ABI_V1,
                    execution_height,
                )?;
                ivm::IvmProfileId::C10_ABI_V1
            } else {
                crate::smartcontracts::ivm::profile::resolve_artifact(state.world(), code_bytes)
                    .id()
            };
            let summary = ivm_cache
                .summarize_program_with_hash_for_profile(identity.code_hash, code_bytes, profile)
                .map_err(|error| {
                    crate::execution_attempt::vm_attempt_error(error, |error| {
                        ValidationFail::InternalError(error.to_string())
                    })
                })?;
            if summary.prepared_contract().artifact() != code_bytes.as_slice() {
                return Err(ValidationFail::NotPermitted(format!(
                    "cached contract bytecode `{}` does not match live WSV",
                    identity.code_hash
                ))
                .into());
            }
            authorize_prepared_contract_selector(
                state.world(),
                authority,
                summary.prepared_contract(),
                &call.entrypoint,
                &identity,
            )
            .map(drop)?;
            ensure_contract_invocation_metadata_binding(
                call,
                transaction.metadata(),
                summary.prepared_contract(),
                identity.contract_alias.as_ref(),
            )?;
            validate_prepared_ivm_execution_policy(state, &summary.metadata)?;
            let manifest =
                code::registered_manifest::RegisteredManifest::get(state.world(), &artifact_id)
                    .ok_or_else(|| {
                        ValidationFail::NotPermitted(format!(
                            "contract instance `{}` has no manifest",
                            identity.contract_address
                        ))
                    })?;
            crate::smartcontracts::ivm::validate_manifest_hash_fields(
                manifest.hashes(),
                summary.code_hash,
                summary.abi_hash,
            )
            .map_err(|error| ValidationFail::IvmAdmission(error).into())
        }
        Executable::Ivm(bytecode) => {
            let admitted = ivm_cache
                .summarize_executable(bytecode.as_ref())
                .map_err(|error| {
                    crate::execution_attempt::vm_attempt_error(
                        error,
                        crate::smartcontracts::ivm::program_admission_error,
                    )
                })?;
            let summary = match admitted {
                ExecutableProgramSummary::Generic(summary) => {
                    crate::smartcontracts::ivm::validate_generic_execution_context(
                        state.world(),
                        transaction.metadata(),
                        iroha_data_model::smart_contract::ContractArtifactId::new(
                            execution_dataspace,
                            summary.code_hash,
                        ),
                    )?;
                    validate_prepared_ivm_execution_policy(state, &summary.metadata)?;
                    return Ok(());
                }
                ExecutableProgramSummary::Contract(summary) => summary,
            };
            let selector = requested_contract_entrypoint(transaction.metadata())?.ok_or_else(|| {
                ValidationFail::NotPermitted(
                    "self-describing raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                        .to_owned(),
                )
            })?;
            let identity = require_raw_contract_runtime_identity(
                state.world(),
                summary.code_hash,
                transaction.metadata(),
            )?;
            code::ensure_contract_execution_allowed(
                state.world(),
                &identity.contract_address,
                execution_height,
            )
            .map_err(ValidationFail::NotPermitted)?;
            authorize_prepared_raw_contract_selector(
                state.world(),
                authority,
                summary.prepared_contract(),
                &selector,
                &identity,
            )?;
            validate_prepared_ivm_execution_policy(state, &summary.metadata)?;
            crate::pipeline::overlay::validate_contract_binding(
                state,
                transaction.payload(),
                &summary,
            )
            .map_err(overlay_permission_error)?;
            Ok(())
        }
        Executable::IvmProved(proved) => {
            let summary = ivm_cache
                .summarize_program(proved.bytecode.as_ref())
                .map_err(|error| ValidationFail::InternalError(error.to_string()))?;
            let selector = requested_contract_entrypoint(transaction.metadata())?.ok_or_else(|| {
                ValidationFail::NotPermitted(
                    "self-describing proved raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                        .to_owned(),
                )
            })?;
            let identity = require_raw_contract_runtime_identity(
                state.world(),
                summary.code_hash,
                transaction.metadata(),
            )?;
            authorize_prepared_raw_contract_selector(
                state.world(),
                authority,
                summary.prepared_contract(),
                &selector,
                &identity,
            )?;
            validate_governed_ivm_proved_execution_policy(state, &summary.metadata)?;
            crate::pipeline::overlay::validate_contract_binding(
                state,
                transaction.payload(),
                &summary,
            )
            .map_err(overlay_permission_error)?;
            Ok(())
        }
    }
}
fn can_modify_account_metadata(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    account_id: &AccountId,
) -> Result<bool, ValidationFail> {
    if authority == account_id {
        return Ok(true);
    }
    let required: Permission = executor_permission::account::CanModifyAccountMetadata {
        account: account_id.clone(),
    }
    .into();
    authority_has_permission(world, authority, &required)
}
fn authority_owns_domain(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    domain_id: &DomainId,
) -> Result<bool, ValidationFail> {
    let owner = world
        .domain(domain_id)
        .map(|domain| domain.owned_by().clone())
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))?;
    Ok(&owner == authority)
}
fn authority_owns_any_alias_domain(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    subject: &AccountId,
    now_ms: u64,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    for alias in world.bound_account_aliases(subject) {
        if crate::sns::resolve_active_account_alias(
            world,
            world.dataspace_catalog(),
            &alias,
            now_ms,
        )
        .map_err(sns_permission_attempt_error)?
        .as_ref()
            != Some(subject)
        {
            continue;
        }
        let Some(domain_id) = alias.domain_id(world.dataspace_catalog()).map_err(|err| {
            ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(
                err.to_string().into(),
            ))
        })?
        else {
            continue;
        };
        if authority_owns_domain(world, authority, &domain_id)? {
            return Ok(true);
        }
    }
    Ok(false)
}
fn can_transfer_domain(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    transfer: &Transfer<Account, DomainId, Account>,
    now_ms: u64,
) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if transfer.source() == authority {
        return Ok(true);
    }
    if authority_owns_any_alias_domain(world, authority, transfer.source(), now_ms)? {
        return Ok(true);
    }
    authority_owns_domain(world, authority, transfer.object()).map_err(Into::into)
}
fn can_transfer_asset_definition(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    transfer: &Transfer<Account, AssetDefinitionId, Account>,
) -> Result<bool, ValidationFail> {
    if transfer.source() == authority {
        return Ok(true);
    }
    let owner = world
        .asset_definition(transfer.object())
        .map(|definition| definition.owned_by().clone())
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))?;
    Ok(&owner == authority)
}
fn can_transfer_nft(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    transfer: &Transfer<Account, iroha_data_model::NftId, Account>,
) -> Result<bool, ValidationFail> {
    if transfer.source() == authority {
        return Ok(true);
    }
    if authority_owns_domain(world, authority, transfer.object().domain())? {
        return Ok(true);
    }
    let required: Permission = executor_permission::nft::CanTransferNft {
        nft: transfer.object().clone(),
    }
    .into();
    authority_has_permission(world, authority, &required)
}
fn can_transfer_asset(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
    transfer: &Transfer<Asset, Quantity, Account>,
) -> Result<bool, ValidationFail> {
    if !valid_contract_runtime_subject(world, authority, contract_runtime_context) {
        return Ok(false);
    }
    if transfer.source().account() == authority {
        return Ok(true);
    }
    let asset = transfer.source().clone();
    let specific: Permission = executor_permission::asset::CanTransferAsset {
        asset: asset.clone(),
    }
    .into();
    if authority_has_permission(world, authority, &specific)? {
        return Ok(true);
    }
    let by_definition: Permission = executor_permission::asset::CanTransferAssetWithDefinition {
        asset_definition: asset.definition().clone(),
    }
    .into();
    authority_has_permission(world, authority, &by_definition)
}
pub(crate) fn valid_contract_runtime_subject(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
) -> bool {
    valid_contract_runtime_subject_for_admission(world, authority, contract_runtime_context)
        .unwrap_or(false)
}
/// Retain an unfinished native binding read without granting runtime authority.
/// Completed scope or binding rejection remains false; local refusal keeps its original owner.
pub(crate) fn valid_contract_runtime_subject_for_admission(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
) -> Result<bool, crate::execution_attempt::ExecutionDeferred> {
    let Some(context) = contract_runtime_context else {
        return Ok(true);
    };
    let live_subject = match code::try_borrow_bound_contract_subject_from_world(
        world,
        &context.contract_address,
    ) {
        Ok(subject) => subject,
        Err(crate::execution_attempt::ExecutionAttemptError::Rejected(_)) => return Ok(false),
        Err(crate::execution_attempt::ExecutionAttemptError::Deferred(original)) => {
            return Err(original);
        }
    };
    Ok(context.contract_subject == *authority
        && context.contract_address.subject_id() == context.contract_subject
        && live_subject == Some(authority)
        && world.contract_subject_addresses().get(authority) == Some(&context.contract_address))
}
fn normalize_role_permission_for_initial_executor(
    state_transaction: &StateTransaction<'_, '_>,
    permission: &Permission,
) -> Result<Permission, crate::execution_attempt::ExecutionAttemptError<ValidationFail>> {
    if crate::runtime::soracloud_service_permission::guard_role_grant(
        &state_transaction.world,
        permission,
    )
    .is_err()
    {
        return Err(ValidationFail::NotPermitted(
            "CanManageSoracloudService is a direct account permission".to_owned(),
        )
        .into());
    }
    // The governed content-publishing permission is a direct account permission wherever the
    // root selected it; elsewhere its name stays unknown, as on the frozen baseline.
    if permission.name() == crate::runtime::content_publish_permission::NAME
        && crate::runtime::content_publish_permission::selected(
            state_transaction.world.runtime_selection(),
        )
    {
        return Err(ValidationFail::NotPermitted(
            "CanPublishContentBundle is a direct account permission".to_owned(),
        )
        .into());
    }
    let known_permission = state_transaction
        .world
        .executor_data_model
        .get()
        .permissions()
        .iter()
        .any(|known| known.as_str() == permission.name())
        || is_builtin_initial_permission_name(permission.name());
    if !known_permission {
        return Err(ValidationFail::NotPermitted(format!(
            "{permission:?}: Unknown permission",
            permission = crate::stable_debug::Ascii(&permission),
        ))
        .into());
    }
    if permission.name() == "CanPrepareAmx" {
        return Err(ValidationFail::NotPermitted(
            "AMX debit approval requires a direct owner-issued account permission".to_owned(),
        )
        .into());
    }
    validate_initial_permission_payload_constraints(permission)?;
    if is_initial_genesis_context(state_transaction)
        && matches!(
            permission.name(),
            "CanOperateSorafsStreamTokenGateway" | "CanCheckSorafsStreamTokenGateway"
        )
    {
        return Err(ValidationFail::NotPermitted(
            "gateway scoped permissions require a configured post-genesis scope".to_owned(),
        )
        .into());
    }
    if permission.name() == "CanTransferAsset" {
        let normalized = executor_permission::asset::CanTransferAsset::try_from(permission)
            .map_err(|error| permission_payload_attempt_error(permission, error))?;
        return Ok(normalized.into());
    }
    Ok(permission.clone())
}
fn instruction_has_concrete_type<T: 'static>(instruction: &InstructionBox) -> bool {
    instruction.id() == core::any::type_name::<T>()
}
/// Permission names the Initial executor recognizes; the live-upgrade baseline publishes one
/// permission definition for each (`crate::runtime::catalog`).
pub(crate) const INITIAL_EXECUTOR_PERMISSION_NAMES: &[&str] = &[
    "CanManagePeers",
    "CanRegisterDomain",
    "CanUnregisterDomain",
    "CanModifyDomainMetadata",
    "CanUnregisterAssetDefinition",
    "CanModifyAssetDefinitionMetadata",
    "CanManageAssetDefinitionConfidentialPolicy",
    "CanManageKagemushaWallet",
    "CanRegisterAccount",
    "CanUnregisterAccount",
    "CanModifyAccountMetadata",
    "CanReplaceAccountController",
    "CanManageAccountAlias",
    "CanManageAssetDefinitionAlias",
    "CanDelegateAccountAliasResolution",
    "CanResolveAccountAlias",
    "CanReadAllLedgerData",
    "CanReadCertifiedOriginals",
    "CanReadAccountData",
    "CanReadRestrictedDataspace",
    "CanMintAssetWithDefinition",
    "CanBurnAssetWithDefinition",
    "CanTransferAssetWithDefinition",
    "CanMintAssetToAccount",
    "CanBurnAsset",
    "CanTransferAsset",
    "CanModifyAssetMetadataWithDefinition",
    "CanModifyAssetMetadata",
    "CanSetAssetTransferAvailability",
    "CanSetAssetTransferDailyLimit",
    "CanSetAssetHoldingLimit",
    "CanRegisterNft",
    "CanUnregisterNft",
    "CanTransferNft",
    "CanModifyNftMetadata",
    "CanRegisterTrigger",
    "CanUnregisterTrigger",
    "CanModifyTrigger",
    "CanExecuteTrigger",
    "CanModifyTriggerMetadata",
    "CanSetParameters",
    "CanSetHijiriParameters",
    "CanManageVerifyingKeys",
    "CanManageConsensusKeys",
    "CanManageConfidentialParams",
    "CanProposeSccpRouteGovernance",
    "CanManageRoles",
    "CanUpgradeExecutor",
    "CanManageSmartContractCode",
    "CanGrantSmartContractCodeManagement",
    "CanInvokeContractEntrypoint",
    "CanUseContractPermission",
    "CanExecuteSettlement",
    "CanPrepareAmx",
    "CanManageFxCorridors",
    "CanSetFxCorridorPolicy",
    "CanGrantDpnUserForAccountDomain",
    "CanPublishSpaceDirectoryManifest",
    "CanPublishSpaceDirectoryManifestForUaid",
    "CanPublishSpaceDirectoryManifestForAccountDomain",
    "CanManageFeeSponsorProgram",
    "CanEnrollFeeSponsorProgram",
    "CanProposeContractDeployment",
    "CanProposeRuntimeChangeSet",
    "CanSubmitGovernanceBallot",
    "CanEnactGovernance",
    "CanManageParliament",
    "CanSlashGovernanceLock",
    "CanRestituteGovernanceLock",
    "CanManageSoracloud",
    "CanGovernSoracloudFhe",
    "CanBindSorafsAlias",
    "CanDeclareSorafsCapacity",
    "CanSubmitSorafsTelemetry",
    "CanFileSorafsCapacityDispute",
    "CanIssueSorafsReplicationOrder",
    "CanCompleteSorafsReplicationOrder",
    "CanSetSorafsPricing",
    "CanSetSorafsReservePolicy",
    "CanManageSorafsModeration",
    "CanManageSorafsPopRegistry",
    "CanOperateSorafsPopIssuer",
    "CanUpsertSorafsProviderCredit",
    "CanManageSorafsStreamTokenCustody",
    "CanManageSorafsStreamTokenGateway",
    "CanOperateSorafsStreamTokenGateway",
    "CanCheckSorafsStreamTokenGateway",
    "CanManageSorafsFinalPromotionCustody",
    "CanOperateSorafsFinalPromotion",
    "CanCheckSorafsFinalPromotion",
    "CanManageSorafsFinalPromotionAccountCustody",
    "CanCheckSorafsFinalPromotionAccountCustody",
    "CanOperateSorafsRepair",
    "CanManageSorafsProofOutcomePolicy",
    "CanRecordSorafsProofOutcome",
    "CanManageSorafsReputationJournalPolicy",
    "CanRecordSorafsReputationJournal",
    "CanResolveSorafsCapacityDispute",
    "CanManageSoranetVpnQuoteIssuers",
    "CanIssueSoranetVpnQuote",
    "CanIngestSoranetPrivacy",
    "CanRegisterOracleFeed",
    "CanProposeOracleChange",
    "CanVoteOracleChangeStage",
    "CanRollbackOracleChange",
    "CanResolveOracleDispute",
    "CanManageTwitterBindings",
    "CanResolveEscrowDispute",
];

#[cfg(test)]
mod kagemusha_permission_tests {
    use super::*;
    use iroha_data_model::{
        Registrable,
        asset::{AssetBalancePolicy, AssetDefinition},
        permission::Permissions,
    };
    #[test]
    fn kagemusha_management_delegates_only_from_exact_asset_owner_or_holder() {
        let account = |seed| {
            AccountId::new(
                iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            )
        };
        let owner = account(81);
        let delegate = account(82);
        let stranger = account(83);
        let definition = |name: &str| {
            AssetDefinitionId::derive_from_components(
                iroha_model_base::domain::DomainId::try_new("kg", "universal").unwrap(),
                name.parse().unwrap(),
            )
        };
        let asset = definition("one");
        let other = definition("two");
        let mut world = crate::state::World::with_assets(
            [],
            [
                Account::new(owner.clone()).build(&owner),
                Account::new(delegate.clone()).build(&delegate),
                Account::new(stranger.clone()).build(&stranger),
            ],
            [
                AssetDefinition::numeric(asset.clone(), "one", AssetBalancePolicy::Global, None)
                    .build(&owner),
                AssetDefinition::numeric(other.clone(), "two", AssetBalancePolicy::Global, None)
                    .build(&stranger),
            ],
            [],
            [],
        );
        let permission: Permission =
            executor_permission::asset_definition::CanManageKagemushaWallet {
                asset_definition: asset.clone(),
            }
            .into();
        let unrelated: Permission =
            executor_permission::asset_definition::CanManageKagemushaWallet {
                asset_definition: other.clone(),
            }
            .into();
        world.account_permissions.insert(
            delegate.clone(),
            Permissions::from_iter([permission.clone()]),
        );
        let state = crate::state::State::new_for_testing(
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            1.try_into().unwrap(),
            None,
            None,
            1000,
            0,
        ));
        let tx = block.transaction();
        assert!(initial_permission_delegation_allowed(&tx, &owner, &permission).unwrap());
        assert!(initial_permission_delegation_allowed(&tx, &delegate, &permission).unwrap());
        assert!(!initial_permission_delegation_allowed(&tx, &stranger, &permission).unwrap());
        assert!(!initial_permission_delegation_allowed(&tx, &delegate, &unrelated).unwrap());
        assert!(initial_permission_revocation_allowed(&tx, &owner, &permission).unwrap());
    }
}

/// A local refusal while a permission payload is read is unfinished work, never a committed
/// refusal or a missing grant (mutation HC30).
#[cfg(test)]
mod permission_payload_deferral_tests {
    use super::*;
    use crate::execution_attempt::ExecutionAttemptError;
    use iroha_data_model::{
        Registrable,
        asset::{AssetDefinitionId, AssetId},
        smart_contract::ContractAddress,
    };
    use iroha_executor_data_model::TryFromDataModelObjectError;
    use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    /// Run `read` in a live scope that admits no allocation. Another node, or this one outside
    /// the scope, completes the same read.
    fn without_memory<R>(read: impl FnOnce() -> R) -> R {
        norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
            read,
        )
    }

    fn deferred<T>(result: &Result<T, ExecutionAttemptError<ValidationFail>>) -> bool {
        matches!(result, Err(ExecutionAttemptError::Deferred(_)))
    }

    fn rejected<T>(result: &Result<T, ExecutionAttemptError<ValidationFail>>) -> bool {
        matches!(result, Err(ExecutionAttemptError::Rejected(_)))
    }

    fn contract() -> ContractAddress {
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"deferral")),
        );
        ContractAddress::derive(&network, &ALICE_ID, 1, DataSpaceId::UNIVERSAL).unwrap()
    }

    fn use_contract() -> Permission {
        executor_permission::smart_contract::CanUseContractPermission {
            contract: contract(),
            permission: "write".parse().unwrap(),
        }
        .into()
    }

    fn invoke_contract() -> Permission {
        executor_permission::smart_contract::CanInvokeContractEntrypoint {
            contract: contract(),
            entrypoint: "hajimari".to_owned(),
        }
        .into()
    }

    fn transfer_asset(owner: &AccountId) -> Permission {
        let definition = AssetDefinitionId::derive_from_components(
            DomainId::try_new("deferral", "universal").unwrap(),
            "cash".parse().unwrap(),
        );
        executor_permission::asset::CanTransferAsset {
            asset: AssetId::new(definition, owner.clone()),
        }
        .into()
    }

    fn fhe_scope() -> Permission {
        Permission::new(
            "CanGovernSoracloudFhe".to_owned(),
            Json::new(iroha_data_model::soracloud::SoracloudFheGovernancePermissionScopeV1 {
                schema_version:
                    iroha_data_model::soracloud::SORACLOUD_FHE_GOVERNANCE_PERMISSION_SCOPE_VERSION_V1,
                service_name: "service_with_a_name_longer_than_any_inline_buffer".parse().unwrap(),
                policy_name: "policy_with_a_name_longer_than_any_inline_buffer".parse().unwrap(),
            }),
        )
    }

    fn state() -> crate::state::State {
        crate::state::State::new_for_testing(
            crate::state::World::with(
                [],
                [
                    Account::new(ALICE_ID.clone()).build(&ALICE_ID),
                    Account::new(BOB_ID.clone()).build(&BOB_ID),
                ],
                [],
            ),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        )
    }

    fn header() -> iroha_data_model::block::BlockHeader {
        iroha_data_model::block::BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0)
    }

    #[test]
    fn payload_refusal_keeps_the_committed_text_and_defers_an_allocator_failure() {
        let malformed = Permission::new("CanTransferAsset".to_owned(), Json::new(5_u32));
        let error =
            || executor_permission::asset::CanTransferAsset::try_from(&malformed).unwrap_err();
        let ExecutionAttemptError::Rejected(refusal) =
            permission_payload_attempt_error(&malformed, error())
        else {
            panic!("a malformed payload is every node's refusal")
        };
        assert_eq!(
            refusal,
            invalid_initial_permission_payload(&malformed, error()),
            "the committed text is unchanged"
        );
        assert!(matches!(
            permission_payload_attempt_error(
                &malformed,
                TryFromDataModelObjectError::UnknownIdent("CanTransferAsset".to_owned()),
            ),
            ExecutionAttemptError::Rejected(ValidationFail::NotPermitted(_))
        ));
        assert!(matches!(
            permission_payload_attempt_error(
                &malformed,
                TryFromDataModelObjectError::Deserialize(norito::json::Error::AllocationFailed),
            ),
            ExecutionAttemptError::Deferred(reason)
                if reason.reason() == ivm::error::ExecutionDeferral::AllocationUnavailable
        ));
    }

    #[test]
    fn token_lookup_defers_instead_of_reporting_another_permission() {
        use executor_permission::asset::CanTransferAsset;
        let token = transfer_asset(&ALICE_ID);
        assert!(matches!(
            permission_token_attempt::<CanTransferAsset>(&token),
            Ok(Some(_))
        ));
        assert!(matches!(
            permission_token_attempt::<CanTransferAsset>(&use_contract()),
            Ok(None)
        ));
        let malformed = Permission::new("CanTransferAsset".to_owned(), Json::new(5_u32));
        assert!(matches!(
            permission_token_attempt::<CanTransferAsset>(&malformed),
            Ok(None)
        ));
        assert!(deferred(&without_memory(|| {
            permission_token_attempt::<CanTransferAsset>(&token)
        })));
    }

    #[test]
    fn payload_constraints_defer_a_local_refusal() {
        for permission in [use_contract(), fhe_scope()] {
            validate_initial_permission_payload_constraints(&permission).unwrap();
            assert!(
                deferred(&without_memory(|| {
                    validate_initial_permission_payload_constraints(&permission)
                })),
                "{permission:?}"
            );
            let malformed = Permission::new(permission.name().to_owned(), Json::new(5_u32));
            assert!(rejected(&validate_initial_permission_payload_constraints(
                &malformed
            )));
        }
    }

    #[test]
    fn role_permission_normalization_defers_a_local_refusal() {
        let state = state();
        let mut block = state.block(header());
        let tx = block.transaction();
        let token = transfer_asset(&ALICE_ID);
        assert_eq!(
            normalize_role_permission_for_initial_executor(&tx, &token).unwrap(),
            token
        );
        assert!(deferred(&without_memory(|| {
            normalize_role_permission_for_initial_executor(&tx, &token)
        })));
    }

    #[test]
    fn contract_delegation_defers_a_local_refusal() {
        let state = state();
        let mut block = state.block(header());
        let tx = block.transaction();
        // No contract is deployed, so a completed read is refused.
        let (usage, invocation) = (use_contract(), invoke_contract());
        let delegate_usage = || contract_permission_delegation_allowed(&tx, &ALICE_ID, &usage);
        let delegate_invocation =
            || contract_entrypoint_authorization_delegation_allowed(&tx, &ALICE_ID, &invocation);
        assert!(rejected(&delegate_usage()));
        assert!(rejected(&delegate_invocation()));
        assert!(deferred(&without_memory(delegate_usage)));
        assert!(deferred(&without_memory(delegate_invocation)));
        for permission in [usage, invocation] {
            let grant: InstructionBox =
                Grant::account_permission(permission, BOB_ID.clone()).into();
            assert!(rejected(
                &ensure_contract_entrypoint_authorization_mutation_allowed(&tx, &ALICE_ID, &grant)
            ));
            assert!(deferred(&without_memory(|| {
                ensure_contract_entrypoint_authorization_mutation_allowed(&tx, &ALICE_ID, &grant)
            })));
        }
    }

    /// The two code-management tokens carry a unit payload, whose decode owns no memory. Their
    /// completed refusals stay rejections.
    #[test]
    fn code_management_refusals_stay_completed() {
        let state = state();
        let mut block = state.block(header());
        let tx = block.transaction();
        for name in [
            "CanManageSmartContractCode",
            "CanGrantSmartContractCodeManagement",
        ] {
            for payload in [Json::new(()), Json::new(5_u32)] {
                let permission = Permission::new(name.to_owned(), payload);
                assert!(rejected(
                    &ensure_contract_code_management_permission_lifecycle(
                        &tx,
                        &ALICE_ID,
                        &permission
                    )
                ));
                let grant: InstructionBox =
                    Grant::account_permission(permission, BOB_ID.clone()).into();
                assert!(rejected(
                    &ensure_contract_deployment_permission_mutation_allowed(&tx, &ALICE_ID, &grant)
                ));
            }
        }
    }

    #[test]
    fn contract_runtime_grant_defers_a_local_refusal() {
        let state = state();
        let mut block = state.block(header());
        let tx = block.transaction();
        let address = contract();
        let subject = address.subject_id();
        let context = ContractRuntimeExecutionContext {
            contract_subject: subject.clone(),
            contract_address: address,
            contract_alias: None,
            entrypoint: "write".to_owned(),
        };
        let grant = |permission: Permission| -> InstructionBox {
            Grant::account_permission(permission, BOB_ID.clone()).into()
        };
        let check = |instruction: &InstructionBox| {
            ensure_contract_runtime_permission_mutation_allowed(
                &tx.world,
                &subject,
                instruction,
                Some(&context),
            )
        };
        let own = grant(use_contract());
        let foreign = grant(transfer_asset(&ALICE_ID));
        let trigger = grant(
            executor_permission::trigger::CanExecuteTrigger {
                trigger: "trigger_with_a_name_longer_than_any_inline_buffer"
                    .parse()
                    .unwrap(),
            }
            .into(),
        );
        check(&own).unwrap();
        assert!(rejected(&check(&foreign)));
        assert!(rejected(&check(&trigger)));
        for instruction in [&own, &foreign, &trigger] {
            assert!(deferred(&without_memory(|| check(instruction))));
        }
    }

    #[test]
    fn nft_metadata_grant_lookup_defers_a_local_refusal() {
        let state = state();
        let mut block = state.block(header());
        let mut tx = block.transaction();
        let nft: iroha_data_model::nft::NftId = "ticket$users.universal".parse().unwrap();
        let other: iroha_data_model::nft::NftId = "other$users.universal".parse().unwrap();
        tx.world.add_account_permission(
            &ALICE_ID,
            executor_permission::nft::CanModifyNftMetadata { nft: nft.clone() }.into(),
        );
        assert!(has_modify_nft_metadata_permission(&tx, &ALICE_ID, &nft).unwrap());
        assert!(!has_modify_nft_metadata_permission(&tx, &ALICE_ID, &other).unwrap());
        assert!(!has_modify_nft_metadata_permission(&tx, &BOB_ID, &nft).unwrap());
        assert!(deferred(&without_memory(|| {
            has_modify_nft_metadata_permission(&tx, &ALICE_ID, &nft)
        })));
    }
}
#[cfg(test)]
mod initial_amx_approval_permission_tests {
    use super::*;

    #[test]
    fn exact_amx_grant_codec_refusal_is_deferred_and_extra_fields_are_rejected() {
        use iroha_data_model::{
            asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
            sumeragi_amx::AmxDebitApprovalV1,
        };
        use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
        let dataspace = DataSpaceId::new(7);
        let approval = AmxDebitApprovalV1 {
            global_network: iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"parent")),
            ),
            participant_network: iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"bank")),
            ),
            participant_instance: [7; 32],
            dataspace,
            transaction_id: [8; 32],
            debited_asset: AssetId::with_scope(
                AssetDefinitionId::derive_from_components(
                    DomainId::try_new("bank", "universal").unwrap(),
                    "cash".parse().unwrap(),
                ),
                iroha_test_samples::ALICE_ID.clone(),
                AssetBalanceScope::Dataspace(dataspace),
            ),
        };
        let permission = approval.permission().unwrap();
        assert_eq!(
            decode_exact_amx_approval_permission(&permission)
                .unwrap()
                .approval,
            approval
        );
        let result = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
            || decode_exact_amx_approval_permission(&permission),
        );
        assert!(
            matches!(
                result,
                Err(crate::execution_attempt::ExecutionAttemptError::Deferred(_))
            ),
            "a local approval decode refusal cannot become a committed permission rejection"
        );
        let mut value: norito::json::Value = permission.payload().try_into_any().unwrap();
        value
            .as_object_mut()
            .unwrap()
            .insert("extra".into(), norito::json::Value::Bool(true));
        let extra = Permission::new("CanPrepareAmx".into(), Json::try_new(value).unwrap());
        assert!(matches!(
            decode_exact_amx_approval_permission(&extra),
            Err(crate::execution_attempt::ExecutionAttemptError::Rejected(_))
        ));
    }
}

#[cfg(test)]
mod stable_rejection_text_tests {
    use super::*;

    fn refusal(payload: &str) -> String {
        let state = crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            1.try_into().unwrap(),
            None,
            None,
            1000,
            0,
        ));
        let tx = block.transaction();
        let permission = Permission::new(
            "CanTransferAsset".parse().unwrap(),
            Json::from_raw_json(payload.to_owned()).expect("canonical payload"),
        );
        match normalize_role_permission_for_initial_executor(&tx, &permission) {
            Err(crate::execution_attempt::ExecutionAttemptError::Rejected(
                ValidationFail::NotPermitted(text),
            )) => text,
            other => panic!("expected a payload refusal: {other:?}"),
        }
    }

    /// The committed refusal of a `CanTransferAsset` payload writes every
    /// non-ASCII character as `\u{h}`, so the six characters whose `Debug` form
    /// differs between Rust 1.95 and 1.99.1 commit one text under both. The
    /// Makoto peer writes the same bytes (conformance/transfer_payload).
    #[test]
    fn payload_refusals_write_non_ascii_characters_as_unicode_escapes() {
        assert_eq!(
            refusal("{\"a\":\"\u{ff9e}\u{3164}\u{7f}\",\"asset\":5}"),
            "Permission { name: \"CanTransferAsset\", payload: Json(\"{\\\"a\\\":\\\"\\u{ff9e}\\u{3164}\\u{7f}\\\",\\\"asset\\\":5}\") }: \
             Invalid permission payload (Deserialize(UnexpectedCharacter { found: Char('5'), byte: 23, line: 1, col: 24 }))"
        );
        for character in [
            '\u{115f}', '\u{1160}', '\u{3164}', '\u{ff9e}', '\u{ff9f}', '\u{ffa0}', 'é',
        ] {
            let text = refusal(&format!("{{\"a\":\"{character}\"}}"));
            assert!(text.is_ascii(), "{text}");
            assert!(
                text.contains(&format!("\\u{{{:x}}}", u32::from(character))),
                "{text}"
            );
        }
    }
}

#[cfg(test)]
mod oracle_profile_admission_tests {
    use super::initial_oracle_input;
    use iroha_crypto::Hash;
    use iroha_data_model::isi::{InstructionBox, oracle::AggregateOracleFeed};

    #[test]
    fn aggregation_tracks_the_current_root_and_never_runs_at_genesis() {
        let aggregate: InstructionBox = AggregateOracleFeed {
            feed_id: "price_dai_usd".parse().expect("feed id"),
            slot: 10,
            request_hash: Hash::new(b"oracle profile test"),
            evidence_hashes: Vec::new(),
        }
        .into();
        assert!(!initial_oracle_input(&aggregate, true, || panic!(
            "genesis"
        )));
        for selected in [false, true, false] {
            assert_eq!(
                initial_oracle_input(&aggregate, false, || selected),
                selected
            );
        }
    }
}
