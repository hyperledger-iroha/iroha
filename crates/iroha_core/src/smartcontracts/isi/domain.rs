//! This module contains [`Domain`] structure and related implementations and trait implementations.

use eyre::Result;
use iroha_data_model::{account::rekey::AccountRekeyRecord, prelude::*, query::error::FindError};
use iroha_telemetry::metrics;

use super::super::isi::prelude::*;

/// ISI module contains all instructions related to domains:
/// - creating/changing assets
/// - registering/unregistering accounts
/// - update metadata
/// - transfer, etc.
pub mod isi {
    use std::{
        collections::{BTreeSet, btree_map::Entry},
        str::FromStr,
    };

    use iroha_crypto::{Algorithm, PublicKey};
    use iroha_data_model::{
        ChainId, IntoKeyValue,
        account::{
            AccountController,
            curve::{CurveId, CurveRegistryError},
        },
        alias_setup::{AccountAliasRoleV1, AliasAccountIntentV1},
        asset::definition::{
            validate_asset_alias_against_names, validate_asset_description, validate_asset_name,
        },
        asset::{AssetBalancePolicy, AssetBalanceScope},
        events::data::prelude::AssetChanged,
        governance::types::ProposalKind,
        isi::error::{InstructionExecutionError, InvalidParameterError, RepetitionError},
        metadata::Metadata,
        name::Name,
        nexus::{DataSpaceCatalog, DataSpaceId, LaneVisibility},
        offline::OFFLINE_ASSET_ENABLED_METADATA_KEY,
        validation_fee::ValidationFeePlainElectorateRulesV1,
    };
    use iroha_logger::prelude::*;
    use norito::codec::Decode as _;

    use super::*;
    use crate::{
        alias::{authority_can_manage_account_alias, authority_can_manage_account_alias_scope},
        state::{
            WorldReadOnly as _, account_label_is_pii, public_lane_reward_record_matches_key,
            public_lane_stake_share_matches_key, public_lane_validator_record_matches_key,
        },
    };

    /// Alias grace window after lease expiry (369 hours).
    const ASSET_ALIAS_GRACE_MS: u64 = 369u64 * 60 * 60 * 1_000;

    fn retained_validation_fee_plain_electorate_rules(
        proposal: &crate::state::GovernanceProposalRecord,
    ) -> Option<&ValidationFeePlainElectorateRulesV1> {
        if !matches!(
            proposal.status,
            crate::state::GovernanceProposalStatus::Proposed
                | crate::state::GovernanceProposalStatus::Approved
        ) {
            return None;
        }
        match &proposal.kind {
            ProposalKind::ValidationFeePolicy(payload) => Some(&payload.plain_electorate_rules),
            ProposalKind::ValidationFeePayoutLifecycle(payload) => {
                Some(&payload.plain_electorate_rules)
            }
            ProposalKind::DeployContract(_)
            | ProposalKind::RuntimeUpgrade(_)
            | ProposalKind::SccpRouteGovernance(_) => None,
        }
    }

    fn alias_grace_until_ms(lease_expiry_ms: Option<u64>) -> Option<u64> {
        lease_expiry_ms.map(|expiry| expiry.saturating_add(ASSET_ALIAS_GRACE_MS))
    }

    fn validate_alias_for_asset_definition(
        alias: Option<&AssetDefinitionAlias>,
        definition: &AssetDefinition,
    ) -> Result<(), InstructionExecutionError> {
        let mut allowed_stems = vec![definition.name().as_str()];
        if let Some(projected_name) = definition.id().try_name() {
            allowed_stems.push(projected_name.as_ref());
        }
        validate_asset_alias_against_names(alias, allowed_stems).map_err(|err| {
            InstructionExecutionError::InvariantViolation(
                format!("invalid asset definition alias: {err}").into(),
            )
        })
    }

    fn dataspace_id_for_alias_segment(
        state_transaction: &StateTransaction<'_, '_>,
        dataspace_alias: &str,
    ) -> Option<DataSpaceId> {
        crate::sns::active_dataspace_id_by_alias(
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            dataspace_alias,
            state_transaction.block_unix_timestamp_ms(),
        )
        .or_else(|| {
            if dataspace_alias.eq_ignore_ascii_case("universal") {
                Some(DataSpaceId::UNIVERSAL)
            } else {
                state_transaction
                    .nexus
                    .dataspace_catalog
                    .by_alias(dataspace_alias)
                    .map(|entry| entry.id)
            }
        })
    }

    fn asset_definition_home_dataspace_for_alias(
        state_transaction: &StateTransaction<'_, '_>,
        definition: &AssetDefinition,
        alias: Option<&AssetDefinitionAlias>,
    ) -> Option<DataSpaceId> {
        let dataspace_alias = alias
            .map(|alias| alias.dataspace_segment().to_owned())
            .or_else(|| {
                definition
                    .id()
                    .try_domain()
                    .map(|domain| domain.dataspace().as_ref().to_owned())
            });

        match dataspace_alias {
            Some(alias) => dataspace_id_for_alias_segment(state_transaction, &alias),
            None if definition.balance_scope_policy() == AssetBalancePolicy::Global => {
                Some(DataSpaceId::UNIVERSAL)
            }
            None => None,
        }
    }

    fn asset_definition_declared_home_dataspace(
        state_transaction: &StateTransaction<'_, '_>,
        definition: &AssetDefinition,
    ) -> Option<DataSpaceId> {
        asset_definition_home_dataspace_for_alias(
            state_transaction,
            definition,
            definition.alias().as_ref(),
        )
    }

    fn dataspace_is_public_or_universal(
        state_transaction: &StateTransaction<'_, '_>,
        dataspace_id: DataSpaceId,
    ) -> bool {
        dataspace_id == DataSpaceId::UNIVERSAL
            || state_transaction
                .nexus
                .lane_catalog
                .lanes()
                .iter()
                .any(|lane| {
                    lane.dataspace_id == dataspace_id && lane.visibility == LaneVisibility::Public
                })
    }

    fn ensure_global_asset_definition_home_is_public_or_universal(
        state_transaction: &StateTransaction<'_, '_>,
        definition: &AssetDefinition,
        alias: Option<&AssetDefinitionAlias>,
    ) -> Result<(), InstructionExecutionError> {
        if state_transaction.replay_compatibility {
            return Ok(());
        }
        if definition.balance_scope_policy() != AssetBalancePolicy::Global {
            return Ok(());
        }

        let home_dataspace =
            asset_definition_home_dataspace_for_alias(state_transaction, definition, alias)
                .unwrap_or(DataSpaceId::UNIVERSAL);

        if !dataspace_is_public_or_universal(state_transaction, home_dataspace) {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "global asset definition {} cannot be registered in restricted dataspace {}; use DataspaceRestricted balance policy",
                    definition.id(),
                    home_dataspace.as_u64()
                )
                .into(),
            ));
        }

        Ok(())
    }

    fn ensure_global_asset_definition_registered_on_authoritative_route(
        state_transaction: &StateTransaction<'_, '_>,
        definition: &AssetDefinition,
    ) -> Result<(), InstructionExecutionError> {
        if state_transaction.replay_compatibility {
            return Ok(());
        }
        ensure_global_asset_definition_home_is_public_or_universal(
            state_transaction,
            definition,
            definition.alias().as_ref(),
        )?;

        let home_dataspace =
            asset_definition_declared_home_dataspace(state_transaction, definition)
                .unwrap_or(DataSpaceId::UNIVERSAL);
        let route_dataspace = state_transaction
            .current_dataspace_id
            .or(state_transaction.world.current_dataspace_id);

        if let Some(route_dataspace) = route_dataspace
            && route_dataspace != home_dataspace
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "global asset definition {} must be registered on its authoritative dataspace {}; current route is {}",
                    definition.id(),
                    home_dataspace.as_u64(),
                    route_dataspace.as_u64()
                )
                .into(),
            ));
        }

        Ok(())
    }

    /// Restore or retarget the continuity record for an already validated alias binding.
    ///
    /// # Errors
    ///
    /// Returns an invariant violation when persisted continuity state is malformed.
    pub(crate) fn upsert_account_rekey_record(
        state_transaction: &mut StateTransaction<'_, '_>,
        label: &AccountAlias,
        account: &AccountId,
    ) -> Result<(), InstructionExecutionError> {
        let record = match state_transaction
            .world
            .account_rekey_records
            .get(label)
            .cloned()
        {
            Some(record) => {
                if &record.label != label {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "cannot reassign an account alias with a mismatched continuity record"
                            .into(),
                    ));
                }
                record
                    .reassign_alias_to_account(account.clone())
                    .map_err(|error| {
                        InstructionExecutionError::InvariantViolation(
                            format!("cannot reassign malformed account alias history: {error}")
                                .into(),
                        )
                    })?
            }
            None => AccountRekeyRecord::new(label.clone(), account.clone()),
        };
        state_transaction
            .world
            .account_rekey_records
            .insert(label.clone(), record);
        Ok(())
    }

    /// Restore only the missing binding/index state of an exact account-alias setup intent.
    ///
    /// The declarative classifier must run immediately before this helper. The
    /// checks here are repeated defensively so repair can never overwrite a
    /// different binding or primary alias.
    pub(crate) fn repair_account_alias_setup_state(
        state_transaction: &mut StateTransaction<'_, '_>,
        intent: &AliasAccountIntentV1,
    ) -> Result<(), InstructionExecutionError> {
        let alias = intent.alias.account_alias();
        if account_label_is_pii(&alias) {
            return Err(InstructionExecutionError::InvariantViolation(
                "Account alias looks like raw PII; use UAID/opaque identifiers instead"
                    .to_owned()
                    .into(),
            ));
        }
        let current_primary = state_transaction
            .world
            .account(&intent.target_account)?
            .label()
            .cloned();
        match (intent.role, current_primary.as_ref()) {
            (AccountAliasRoleV1::Primary, Some(existing)) if existing != &alias => {
                return Err(InstructionExecutionError::InvariantViolation(
                    "alias.primary.conflict: target account has a different primary alias"
                        .to_owned()
                        .into(),
                ));
            }
            (AccountAliasRoleV1::Additional, Some(existing)) if existing == &alias => {
                return Err(InstructionExecutionError::InvariantViolation(
                    "alias.primary.conflict: alias is primary but was requested as additional"
                        .to_owned()
                        .into(),
                ));
            }
            _ => {}
        }
        if let Some(existing) = state_transaction.world.account_aliases.get(&alias)
            && existing != &intent.target_account
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "alias.binding.conflict: account alias is already bound to another account"
                    .to_owned()
                    .into(),
            ));
        }
        if let Some(record) = state_transaction.world.account_rekey_records.get(&alias)
            && record.active_account_id != intent.target_account
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "alias.binding.conflict: account rekey record targets another account"
                    .to_owned()
                    .into(),
            ));
        }

        ensure_single_sbp_retail_fi_home(state_transaction, &intent.target_account, &alias)?;
        ensure_contract_alias_namespace_available(state_transaction, &alias)?;
        state_transaction
            .world
            .insert_account_alias_binding(alias.clone(), intent.target_account.clone());
        upsert_account_rekey_record(state_transaction, &alias, &intent.target_account)?;
        if matches!(intent.role, AccountAliasRoleV1::Primary) && current_primary.is_none() {
            state_transaction
                .world
                .account_mut(&intent.target_account)?
                .set_label(Some(alias));
        }
        Ok(())
    }

    fn purge_stale_account_label_state(
        state_transaction: &mut StateTransaction<'_, '_>,
        label: &AccountAlias,
    ) {
        if let Some(existing_owner) = state_transaction.world.account_aliases.get(label).cloned()
            && state_transaction.world.account(&existing_owner).is_err()
        {
            warn!(
                "purging stale account alias binding label={:?} missing_owner={}",
                label, existing_owner
            );
            state_transaction.world.remove_account_alias_binding(label);
        }

        if let Some(record) = state_transaction
            .world
            .account_rekey_records
            .get(label)
            .cloned()
            && state_transaction
                .world
                .account(&record.active_account_id)
                .is_err()
        {
            warn!(
                "purging stale account rekey record label={:?} missing_owner={}",
                label, record.active_account_id
            );
            state_transaction
                .world
                .account_rekey_records
                .remove(label.clone());
        }
    }

    /// Reject a primary-alias change while recovery state still depends on the alias.
    ///
    /// # Errors
    ///
    /// Returns an invariant violation for a pending recovery request or policy.
    pub(crate) fn ensure_alias_can_change_recovery_binding(
        state_transaction: &StateTransaction<'_, '_>,
        label: &AccountAlias,
    ) -> Result<(), InstructionExecutionError> {
        if state_transaction
            .world
            .account_recovery_requests
            .get(label)
            .is_some_and(|request| request.is_pending())
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "cannot change primary account alias {label:?}: a recovery request is pending"
                )
                .into(),
            ));
        }
        if state_transaction
            .world
            .account_recovery_policies
            .get(label)
            .is_some()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "cannot change primary account alias {label:?}: clear the account recovery policy first"
                )
                .into(),
            ));
        }
        Ok(())
    }

    fn ensure_account_alias_lease(
        state_transaction: &mut StateTransaction<'_, '_>,
        owner: &AccountId,
        label: &AccountAlias,
    ) -> Result<(), InstructionExecutionError> {
        crate::sns::ensure_account_alias_lease(state_transaction, owner, label)
            .map_err(|e| InstructionExecutionError::InvariantViolation(e.to_string().into()))
    }

    fn sbp_retail_fi_home_domain(
        alias: &AccountAlias,
        catalog: &DataSpaceCatalog,
    ) -> Option<DomainId> {
        let domain = alias.domain_id(catalog).ok().flatten()?;
        if domain.dataspace().as_ref() == "sbp" && matches!(domain.name().as_ref(), "hbl" | "ubl") {
            Some(domain)
        } else {
            None
        }
    }

    fn ensure_single_sbp_retail_fi_home(
        state_transaction: &StateTransaction<'_, '_>,
        account: &AccountId,
        requested_alias: &AccountAlias,
    ) -> Result<(), InstructionExecutionError> {
        let Some(requested_home) =
            sbp_retail_fi_home_domain(requested_alias, &state_transaction.nexus.dataspace_catalog)
        else {
            return Ok(());
        };

        for existing_alias in state_transaction.world.bound_account_aliases(account) {
            if existing_alias == *requested_alias
                || crate::sns::resolve_active_account_alias(
                    &state_transaction.world,
                    &state_transaction.nexus.dataspace_catalog,
                    &existing_alias,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .as_ref()
                    != Some(account)
            {
                continue;
            }
            let Some(existing_home) = sbp_retail_fi_home_domain(
                &existing_alias,
                &state_transaction.nexus.dataspace_catalog,
            ) else {
                continue;
            };
            if existing_home != requested_home {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "account already belongs to retail FI home domain `{existing_home}`; cross-FI alias binding to `{requested_home}` requires an explicit jointly-authorized migration"
                    )
                    .into(),
                ));
            }
        }

        Ok(())
    }

    fn contract_alias_matches_account_label(
        alias: &ContractAlias,
        label: &AccountAlias,
        catalog: &DataSpaceCatalog,
    ) -> bool {
        let Some(dataspace_alias) = catalog
            .by_id(label.dataspace)
            .map(|entry| entry.alias.as_str())
        else {
            return false;
        };
        alias.name_segment() == label.label.as_ref()
            && alias.domain_segment() == label.domain.as_ref().map(|domain| domain.name().as_ref())
            && alias.dataspace_segment() == dataspace_alias
    }

    fn ensure_contract_alias_namespace_available(
        state_transaction: &StateTransaction<'_, '_>,
        label: &AccountAlias,
    ) -> Result<(), InstructionExecutionError> {
        let now_ms = state_transaction.block_unix_timestamp_ms();
        let catalog = &state_transaction.nexus.dataspace_catalog;
        let has_conflict = state_transaction
            .world
            .contract_alias_bindings()
            .iter()
            .any(|(_, binding)| {
                !binding.is_grace_expired_at(now_ms)
                    && contract_alias_matches_account_label(&binding.alias, label, catalog)
            });
        if has_conflict {
            Err(InstructionExecutionError::InvariantViolation(
                "account alias collides with an active contract alias"
                    .to_owned()
                    .into(),
            ))
        } else {
            Ok(())
        }
    }

    pub(crate) fn resolve_contract_alias_components(
        state_transaction: &StateTransaction<'_, '_>,
        alias: &ContractAlias,
    ) -> Result<(Name, Option<AccountAliasDomain>, DataSpaceId), InstructionExecutionError> {
        let label_name = alias.name_segment().parse::<Name>().map_err(|_| {
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                "contract alias name segment is invalid".into(),
            ))
        })?;
        let domain = alias
            .domain_segment()
            .map(str::parse::<AccountAliasDomain>)
            .map(|result| {
                result.map_err(|_| {
                    InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(
                            "contract alias domain segment is invalid".into(),
                        ),
                    )
                })
            })
            .transpose()?;
        let dataspace =
            dataspace_id_for_alias_segment(state_transaction, alias.dataspace_segment())
                .ok_or_else(|| {
                    InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(
                            format!(
                                "unknown or inactive dataspace alias `{}` in contract alias",
                                alias.dataspace_segment()
                            )
                            .into(),
                        ),
                    )
                })?;
        Ok((label_name, domain, dataspace))
    }

    pub(crate) fn ensure_authority_can_manage_contract_alias(
        state_transaction: &StateTransaction<'_, '_>,
        authority: &AccountId,
        alias: &ContractAlias,
    ) -> Result<(), InstructionExecutionError> {
        if state_transaction.replay_compatibility {
            return Ok(());
        }
        let (label, domain, dataspace) =
            resolve_contract_alias_components(state_transaction, alias)?;
        let account_alias = AccountAlias::new_in_dataspace(label, domain, dataspace);
        if authority_can_manage_account_alias(&state_transaction.world, authority, &account_alias) {
            return Ok(());
        }
        Err(InstructionExecutionError::InvariantViolation(
            format!("authority is not permitted to manage contract alias `{alias}`").into(),
        ))
    }

    fn ensure_authority_can_manage_stale_contract_alias(
        state_transaction: &StateTransaction<'_, '_>,
        authority: &AccountId,
        contract_address: &ContractAddress,
        alias: &ContractAlias,
    ) -> Result<(), InstructionExecutionError> {
        if state_transaction.replay_compatibility {
            return Ok(());
        }
        let dataspace = contract_address.dataspace_id().map_err(|err| {
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                err.to_string().into(),
            ))
        })?;
        let domain = alias
            .domain_segment()
            .map(|name| DomainId::try_new(name, alias.dataspace_segment()))
            .transpose()
            .map_err(|err| {
                InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                    err.to_string().into(),
                ))
            })?;
        if authority_can_manage_account_alias_scope(
            &state_transaction.world,
            authority,
            dataspace,
            domain.as_ref(),
        ) {
            return Ok(());
        }
        Err(InstructionExecutionError::InvariantViolation(
            format!("authority is not permitted to manage contract alias `{alias}`").into(),
        ))
    }

    fn account_alias_selector_for_contract_alias(
        alias: &ContractAlias,
    ) -> Result<iroha_data_model::sns::NameSelectorV1, InstructionExecutionError> {
        let account_alias_literal = alias.domain_segment().map_or_else(
            || format!("{}@{}", alias.name_segment(), alias.dataspace_segment()),
            |domain| {
                format!(
                    "{}@{}.{}",
                    alias.name_segment(),
                    domain,
                    alias.dataspace_segment()
                )
            },
        );
        Ok(iroha_data_model::sns::NameSelectorV1 {
            version: iroha_data_model::sns::NameSelectorV1::VERSION,
            suffix_id: crate::sns::ACCOUNT_ALIAS_SUFFIX_ID,
            label: account_alias_literal,
        })
    }

    pub(crate) fn ensure_account_alias_namespace_available_for_contract_alias(
        state_transaction: &StateTransaction<'_, '_>,
        alias: &ContractAlias,
    ) -> Result<(), InstructionExecutionError> {
        resolve_contract_alias_components(state_transaction, alias)?;
        let selector = account_alias_selector_for_contract_alias(alias)?;
        let storage_key = crate::sns::record_storage_key(&selector);
        let Some(bytes) = state_transaction
            .world
            .smart_contract_state
            .get(&storage_key)
        else {
            return Ok(());
        };
        let mut slice = bytes.as_slice();
        let record = NameRecordV1::decode(&mut slice).map_err(|err| {
            InstructionExecutionError::InvariantViolation(
                format!("failed to decode account alias SNS record: {err}").into(),
            )
        })?;
        let status =
            crate::sns::effective_status(&record, state_transaction.block_unix_timestamp_ms());
        if matches!(
            status,
            iroha_data_model::sns::NameStatus::Active
                | iroha_data_model::sns::NameStatus::GracePeriod
        ) {
            Err(InstructionExecutionError::InvariantViolation(
                "contract alias collides with an active account alias"
                    .to_owned()
                    .into(),
            ))
        } else {
            Ok(())
        }
    }

    fn account_created_event_domain(
        state_transaction: &StateTransaction<'_, '_>,
        account_id: &AccountId,
    ) -> Option<DomainId> {
        state_transaction
            .world
            .bound_account_aliases(account_id)
            .into_iter()
            .filter(|alias| {
                crate::sns::resolve_active_account_alias(
                    &state_transaction.world,
                    &state_transaction.nexus.dataspace_catalog,
                    alias,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .as_ref()
                    == Some(account_id)
            })
            .find_map(|alias| {
                alias
                    .domain_id(&state_transaction.nexus.dataspace_catalog)
                    .expect("bound account alias dataspace must exist in catalog")
            })
            .or_else(|| {
                DomainId::try_new(
                    crate::sns::RESERVED_UNIVERSAL_DATASPACE_ALIAS,
                    crate::sns::RESERVED_UNIVERSAL_DATASPACE_ALIAS,
                )
                .ok()
            })
    }

    fn ensure_asset_definition_human_fields(
        asset_definition: &AssetDefinition,
    ) -> Result<(), InstructionExecutionError> {
        validate_asset_name(asset_definition.name()).map_err(|err| {
            InstructionExecutionError::InvariantViolation(
                format!("invalid asset definition name: {err}").into(),
            )
        })?;
        validate_asset_description(asset_definition.description().as_deref()).map_err(|err| {
            InstructionExecutionError::InvariantViolation(
                format!("invalid asset definition description: {err}").into(),
            )
        })?;
        validate_alias_for_asset_definition(asset_definition.alias().as_ref(), asset_definition)?;
        Ok(())
    }

    /// Read the `offline.enabled` metadata flag from an asset definition.
    pub(crate) fn asset_definition_offline_enabled(
        metadata: &Metadata,
    ) -> Result<bool, InstructionExecutionError> {
        let key = Name::from_str(OFFLINE_ASSET_ENABLED_METADATA_KEY).map_err(|err| {
            InstructionExecutionError::InvariantViolation(
                format!("invalid metadata key `{OFFLINE_ASSET_ENABLED_METADATA_KEY}`: {err}")
                    .into(),
            )
        })?;
        let Some(value) = metadata.get(&key) else {
            return Ok(false);
        };

        if let Ok(flag) = value.try_into_any::<bool>() {
            return Ok(flag);
        }
        if let Ok(text) = value.try_into_any::<String>() {
            let trimmed = text.trim();
            if trimmed.eq_ignore_ascii_case("true") {
                return Ok(true);
            }
            if trimmed.eq_ignore_ascii_case("false") {
                return Ok(false);
            }
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "metadata entry `{OFFLINE_ASSET_ENABLED_METADATA_KEY}` must be `true` or `false`"
                )
                .into(),
            ));
        }

        Err(InstructionExecutionError::InvariantViolation(
            format!(
                "metadata entry `{OFFLINE_ASSET_ENABLED_METADATA_KEY}` must be a boolean or string"
            )
            .into(),
        ))
    }

    /// Derive the deterministic offline escrow account for an asset definition.
    pub(crate) fn offline_escrow_account_id(
        chain_id: &ChainId,
        definition_id: &AssetDefinitionId,
    ) -> AccountId {
        iroha_data_model::offline::offline_escrow_account_id(chain_id, definition_id)
    }

    pub(crate) fn ensure_offline_escrow_account(
        asset_definition: &AssetDefinition,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if !asset_definition_offline_enabled(asset_definition.metadata())? {
            return Ok(());
        }

        let definition_id = asset_definition.id();
        let derived = offline_escrow_account_id(state_transaction.chain_id(), definition_id);
        let escrow_account = match state_transaction
            .settlement
            .offline
            .escrow_accounts
            .entry(definition_id.clone())
        {
            Entry::Vacant(entry) => entry.insert(derived.clone()).clone(),
            Entry::Occupied(mut entry) => {
                if entry.get() != &derived {
                    warn!(
                        definition = %definition_id,
                        configured = %entry.get(),
                        derived = %derived,
                        "offline escrow account overridden by deterministic derivation"
                    );
                    entry.insert(derived.clone());
                }
                entry.get().clone()
            }
        };

        ensure_controller_capabilities(
            escrow_account.controller(),
            &state_transaction.crypto.allowed_signing,
            &state_transaction.crypto.allowed_curve_ids,
        )?;

        if state_transaction.world.account(&escrow_account).is_ok() {
            return Ok(());
        }

        let account = Account {
            id: escrow_account.clone(),
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let (account_id, account_value) = account.clone().into_key_value();
        state_transaction
            .world
            .accounts
            .insert(account_id.clone(), account_value);

        Ok(())
    }

    fn account_subject_matches(left: &AccountId, right: &AccountId) -> bool {
        left.subject_id() == right.subject_id()
    }

    fn is_permission_account_associated(permission: &Permission, account_id: &AccountId) -> bool {
        if let Ok(permission) =
            iroha_executor_data_model::permission::nexus::CanManageFeeSponsorProgram::try_from(
                permission,
            )
        {
            return account_subject_matches(&permission.sponsor, account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::nexus::CanEnrollFeeSponsorProgram::try_from(
                permission,
            )
        {
            return account_subject_matches(&permission.program_id.sponsor, account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::nexus::CanWithdrawFeeSponsorProgram::try_from(
                permission,
            )
        {
            return account_subject_matches(&permission.program_id.sponsor, account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanMintAsset::try_from(permission)
        {
            return account_subject_matches(permission.asset.account(), account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanBurnAsset::try_from(permission)
        {
            return account_subject_matches(permission.asset.account(), account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanTransferAsset::try_from(permission)
        {
            return account_subject_matches(permission.asset.account(), account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanModifyAssetMetadata::try_from(
                permission,
            )
        {
            return account_subject_matches(permission.asset.account(), account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::account::CanUnregisterAccount::try_from(
                permission,
            )
        {
            return account_subject_matches(&permission.account, account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::account::CanModifyAccountMetadata::try_from(
                permission,
            )
        {
            return account_subject_matches(&permission.account, account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::query::CanReadAccountData::try_from(permission)
        {
            return account_subject_matches(&permission.account, account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::trigger::CanRegisterTrigger::try_from(permission)
        {
            return account_subject_matches(&permission.authority, account_id);
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::governance::CanRecordCitizenService::try_from(
                permission,
            )
        {
            return account_subject_matches(&permission.owner, account_id);
        }

        false
    }

    fn remove_account_associated_permissions(
        state_transaction: &mut StateTransaction<'_, '_>,
        account_id: &AccountId,
    ) {
        let account_ids: Vec<AccountId> = state_transaction
            .world
            .account_permissions
            .iter()
            .map(|(holder, _)| holder.clone())
            .collect();

        for holder in account_ids {
            let should_remove = state_transaction
                .world
                .account_permissions
                .get(&holder)
                .is_some_and(|permissions| {
                    permissions
                        .iter()
                        .any(|permission| is_permission_account_associated(permission, account_id))
                });
            if !should_remove {
                continue;
            }

            let remove_entry = if let Some(permissions) =
                state_transaction.world.account_permissions.get_mut(&holder)
            {
                permissions
                    .retain(|permission| !is_permission_account_associated(permission, account_id));
                permissions.is_empty()
            } else {
                false
            };

            if remove_entry {
                state_transaction
                    .world
                    .account_permissions
                    .remove(holder.clone());
            }

            state_transaction.invalidate_permission_cache_for_account(&holder);
        }

        let role_ids: Vec<RoleId> = state_transaction
            .world
            .roles
            .iter()
            .map(|(role_id, _)| role_id.clone())
            .collect();

        for role_id in role_ids {
            let should_remove = state_transaction
                .world
                .roles
                .get(&role_id)
                .is_some_and(|role| {
                    role.permissions()
                        .any(|permission| is_permission_account_associated(permission, account_id))
                });
            if !should_remove {
                continue;
            }

            let impacted_accounts = state_transaction.accounts_with_role(&role_id);

            if let Some(role) = state_transaction.world.roles.get_mut(&role_id) {
                role.permissions
                    .retain(|permission| !is_permission_account_associated(permission, account_id));
                role.permission_epochs
                    .retain(|permission, _| role.permissions.contains(permission));
            }

            if !impacted_accounts.is_empty() {
                state_transaction.invalidate_permission_cache_for(impacted_accounts.iter());
            }
        }
    }

    fn is_permission_asset_definition_associated(
        permission: &Permission,
        asset_definition_id: &AssetDefinitionId,
    ) -> bool {
        if let Ok(permission) = iroha_executor_data_model::permission::asset_definition::CanUnregisterAssetDefinition::try_from(permission) {
            return &permission.asset_definition == asset_definition_id;
        }
        if let Ok(permission) = iroha_executor_data_model::permission::asset_definition::CanModifyAssetDefinitionMetadata::try_from(permission) {
            return &permission.asset_definition == asset_definition_id;
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanMintAssetWithDefinition::try_from(
                permission,
            )
        {
            return &permission.asset_definition == asset_definition_id;
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanBurnAssetWithDefinition::try_from(
                permission,
            )
        {
            return &permission.asset_definition == asset_definition_id;
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition::try_from(
                permission,
            )
        {
            return &permission.asset_definition == asset_definition_id;
        }
        if let Ok(permission) = iroha_executor_data_model::permission::asset::CanModifyAssetMetadataWithDefinition::try_from(permission) {
            return &permission.asset_definition == asset_definition_id;
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanMintAsset::try_from(permission)
        {
            return permission.asset.definition() == asset_definition_id;
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanBurnAsset::try_from(permission)
        {
            return permission.asset.definition() == asset_definition_id;
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanTransferAsset::try_from(permission)
        {
            return permission.asset.definition() == asset_definition_id;
        }
        if let Ok(permission) =
            iroha_executor_data_model::permission::asset::CanModifyAssetMetadata::try_from(
                permission,
            )
        {
            return permission.asset.definition() == asset_definition_id;
        }

        false
    }

    fn remove_asset_definition_associated_permissions(
        state_transaction: &mut StateTransaction<'_, '_>,
        asset_definition_id: &AssetDefinitionId,
    ) {
        let account_ids: Vec<AccountId> = state_transaction
            .world
            .account_permissions
            .iter()
            .map(|(holder, _)| holder.clone())
            .collect();

        for holder in account_ids {
            let should_remove = state_transaction
                .world
                .account_permissions
                .get(&holder)
                .is_some_and(|permissions| {
                    permissions.iter().any(|permission| {
                        is_permission_asset_definition_associated(permission, asset_definition_id)
                    })
                });
            if !should_remove {
                continue;
            }

            let remove_entry = if let Some(permissions) =
                state_transaction.world.account_permissions.get_mut(&holder)
            {
                permissions.retain(|permission| {
                    !is_permission_asset_definition_associated(permission, asset_definition_id)
                });
                permissions.is_empty()
            } else {
                false
            };

            if remove_entry {
                state_transaction
                    .world
                    .account_permissions
                    .remove(holder.clone());
            }

            state_transaction.invalidate_permission_cache_for_account(&holder);
        }

        let role_ids: Vec<RoleId> = state_transaction
            .world
            .roles
            .iter()
            .map(|(role_id, _)| role_id.clone())
            .collect();

        for role_id in role_ids {
            let should_remove = state_transaction
                .world
                .roles
                .get(&role_id)
                .is_some_and(|role| {
                    role.permissions().any(|permission| {
                        is_permission_asset_definition_associated(permission, asset_definition_id)
                    })
                });
            if !should_remove {
                continue;
            }

            let impacted_accounts = state_transaction.accounts_with_role(&role_id);

            if let Some(role) = state_transaction.world.roles.get_mut(&role_id) {
                role.permissions.retain(|permission| {
                    !is_permission_asset_definition_associated(permission, asset_definition_id)
                });
                role.permission_epochs
                    .retain(|permission, _| role.permissions.contains(permission));
            }

            if !impacted_accounts.is_empty() {
                state_transaction.invalidate_permission_cache_for(impacted_accounts.iter());
            }
        }
    }

    fn resolve_config_account_literal(
        world: &impl crate::state::WorldReadOnly,
        dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
        raw: &str,
        field_path: &'static str,
        now_ms: u64,
    ) -> Result<AccountId, Error> {
        crate::block::parse_account_literal_with_world(world, dataspace_catalog, raw, now_ms)
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "invalid {field_path} account literal `{raw}`: expected canonical I105 account id or on-chain alias"
                    )
                    .into(),
                )
                .into()
            })
    }

    fn config_account_matches(
        world: &impl crate::state::WorldReadOnly,
        dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
        raw: &str,
        account_id: &AccountId,
        field_path: &'static str,
        now_ms: u64,
    ) -> Result<bool, Error> {
        let configured =
            resolve_config_account_literal(world, dataspace_catalog, raw, field_path, now_ms)?;
        Ok(configured == *account_id)
    }

    fn parse_config_asset_definition_id(
        world: &impl crate::state::WorldReadOnly,
        raw: &str,
        now_ms: u64,
    ) -> Option<AssetDefinitionId> {
        crate::block::parse_asset_definition_literal_with_world(world, raw, now_ms)
    }

    impl Execute for Register<Account> {
        #[metrics(+"register_account")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let account: Account = self.object().clone().build(authority);
            ensure_controller_capabilities(
                account.controller(),
                &state_transaction.crypto.allowed_signing,
                &state_transaction.crypto.allowed_curve_ids,
            )?;
            let (account_id, account_value) = account.clone().into_key_value();
            if state_transaction.world.account(&account_id).is_ok() {
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::AccountId(account_id),
                }
                .into());
            }
            if let Some(uaid) = account.uaid() {
                if let Some(existing) = state_transaction.world.uaid_accounts.get(uaid) {
                    return Err(InstructionExecutionError::InvariantViolation(
                        format!("UAID {uaid} already bound to account {existing}").into(),
                    ));
                }
            } else if !account.opaque_ids().is_empty() {
                return Err(InstructionExecutionError::InvariantViolation(
                    "Opaque identifiers require a UAID".to_owned().into(),
                ));
            }

            if let Some(label) = account.label() {
                if account_label_is_pii(label) {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "Account label looks like raw PII; use UAID/opaque identifiers instead"
                            .to_owned()
                            .into(),
                    ));
                }
                if !authority_can_manage_account_alias(&state_transaction.world, authority, label) {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "authority is not permitted to register this account label"
                            .to_owned()
                            .into(),
                    ));
                }
                ensure_account_alias_lease(state_transaction, &account_id, label)?;
                purge_stale_account_label_state(state_transaction, label);
                if state_transaction.world.account_aliases.get(label).is_some()
                    || state_transaction
                        .world
                        .account_rekey_records
                        .get(label)
                        .is_some()
                {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "Account label already registered".to_owned().into(),
                    ));
                }
            }

            if account.uaid().is_some() {
                let mut seen = BTreeSet::new();
                for opaque in account.opaque_ids() {
                    if !seen.insert(*opaque) {
                        return Err(InstructionExecutionError::InvariantViolation(
                            format!(
                                "Account {account_id} contains duplicate opaque identifier {opaque}"
                            )
                            .into(),
                        ));
                    }
                    if let Some(existing) = state_transaction.world.opaque_uaids.get(opaque) {
                        return Err(InstructionExecutionError::InvariantViolation(
                            format!("Opaque identifier {opaque} already bound to UAID {existing}")
                                .into(),
                        ));
                    }
                }
            }
            state_transaction
                .world
                .accounts
                .insert(account_id.clone(), account_value);

            if let Some(uaid) = account.uaid() {
                state_transaction
                    .world
                    .uaid_accounts
                    .insert(*uaid, account_id.clone());
                state_transaction.rebuild_space_directory_bindings(*uaid);
            }

            if let Some(label) = account.label() {
                if state_transaction
                    .world
                    .insert_account_alias_binding(label.clone(), account_id.clone())
                    .is_some()
                {
                    state_transaction.world.accounts.remove(account_id.clone());
                    if let Some(uaid) = account.uaid() {
                        state_transaction.world.uaid_accounts.remove(*uaid);
                        state_transaction.rebuild_space_directory_bindings(*uaid);
                    }
                    return Err(InstructionExecutionError::InvariantViolation(
                        "Account label already registered".to_owned().into(),
                    ));
                }
            }

            if let Some(uaid) = account.uaid() {
                for opaque in account.opaque_ids() {
                    if state_transaction
                        .world
                        .opaque_uaids
                        .insert(*opaque, *uaid)
                        .is_some()
                    {
                        state_transaction.world.accounts.remove(account_id.clone());
                        state_transaction.world.uaid_accounts.remove(*uaid);
                        if let Some(label) = account.label() {
                            state_transaction.world.remove_account_alias_binding(label);
                        }
                        for inserted in account.opaque_ids() {
                            state_transaction.world.opaque_uaids.remove(*inserted);
                        }
                        state_transaction.rebuild_space_directory_bindings(*uaid);
                        return Err(InstructionExecutionError::InvariantViolation(
                            "Opaque identifier already registered".to_owned().into(),
                        ));
                    }
                }
            }

            if let Some(record) = AccountRekeyRecord::from_account(&account)
                && state_transaction
                    .world
                    .account_rekey_records
                    .insert(record.label.clone(), record)
                    .is_some()
            {
                state_transaction.world.accounts.remove(account_id.clone());
                if let Some(uaid) = account.uaid() {
                    state_transaction.world.uaid_accounts.remove(*uaid);
                    state_transaction.rebuild_space_directory_bindings(*uaid);
                }
                if let Some(label) = account.label() {
                    state_transaction.world.remove_account_alias_binding(label);
                }
                for opaque in account.opaque_ids() {
                    state_transaction.world.opaque_uaids.remove(*opaque);
                }
                return Err(InstructionExecutionError::InvariantViolation(
                    "Account label already registered".to_owned().into(),
                ));
            }

            if let Some(created_domain) =
                account_created_event_domain(state_transaction, &account_id)
            {
                state_transaction
                    .world
                    .emit_events(Some(DomainEvent::Account(AccountEvent::Created(
                        AccountCreated::new(account, created_domain),
                    ))));
            }

            Ok(())
        }
    }

    impl Execute for Unregister<Account> {
        #[metrics(+"unregister_account")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let account_id = self.object().clone();

            if crate::smartcontracts::isi::asset::isi::is_sccp_custody_account(
                state_transaction,
                &account_id,
            ) {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!("cannot unregister account {account_id}: it is governed SCCP custody")
                        .into(),
                )
                .into());
            }

            let contract_deploy_nonce_key = Name::from_str(
                iroha_data_model::smart_contract::CONTRACT_DEPLOY_NONCE_METADATA_KEY,
            )
            .expect("contract deployment nonce metadata key must remain valid");
            if state_transaction
                .world
                .account(&account_id)?
                .metadata()
                .contains(&contract_deploy_nonce_key)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has native contract deployment nonce state; retain the account to preserve deployment address monotonicity and audit history"
                    )
                    .into(),
                )
                .into());
            }

            let orchard_pool_references =
                crate::privacy_state::load_privacy_orchard_pool_references_v1(
                    &state_transaction.world.privacy_commitments,
                )
                .map_err(|message| {
                    InstructionExecutionError::InvariantViolation(
                        format!(
                            "cannot unregister account {account_id}: persisted Orchard pool state is invalid: {message}"
                        )
                        .into(),
                    )
                })?;
            if let Some(reference) = orchard_pool_references
                .iter()
                .find(|reference| reference.reserve_account() == &account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is the reserve account for governed Orchard pool {:?}",
                        reference.namespace()
                    )
                    .into(),
                )
                .into());
            }

            if let Some(primary_label) = state_transaction.world.account(&account_id)?.label() {
                ensure_alias_can_change_recovery_binding(state_transaction, primary_label)?;
            }

            if let Some(owned_domain_id) = state_transaction
                .world
                .domains_by_owner
                .get(&account_id)
                .and_then(|domains| domains.iter().next())
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it owns domain {owned_domain_id}; transfer ownership first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some(owned_definition_id) = state_transaction
                .world
                .asset_definitions_by_owner
                .get(&account_id)
                .and_then(|definitions| definitions.iter().next())
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it owns asset definition {owned_definition_id}; transfer ownership first"
                    )
                    .into(),
                )
                .into());
            }
            if account_id == state_transaction.gov.bond_escrow_account {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as governance bond escrow account (`gov.bond_escrow_account`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if account_id == state_transaction.gov.citizenship_escrow_account {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as governance citizenship escrow account (`gov.citizenship_escrow_account`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if account_id == state_transaction.gov.slash_receiver_account {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as governance slash receiver account (`gov.slash_receiver_account`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((referendum_id, _)) =
                state_transaction
                    .world
                    .governance_locks
                    .iter()
                    .find(|(_, locks)| {
                        locks.locks.values().any(|record| {
                            record.custody.as_ref().is_some_and(|custody| {
                                custody.bond_escrow_account == account_id
                                    || custody.slash_receiver_account == account_id
                            })
                        })
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is retained by immutable governance lock custody (referendum {referendum_id}); clear the governance locks first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((proposal_id, _)) = state_transaction
                .world
                .governance_proposals
                .iter()
                .find(|(_, proposal)| {
                    retained_validation_fee_plain_electorate_rules(proposal).is_some_and(|rules| {
                        rules.bond_escrow_account == account_id
                            || rules.slash_receiver_account == account_id
                    })
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is retained by immutable validation-fee proposal custody (proposal {proposal_id:?}); reject or supersede the proposal first"
                    )
                    .into(),
                )
                .into());
            }
            if account_id
                == state_transaction
                    .gov
                    .viral_incentives
                    .incentive_pool_account
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as governance viral incentive pool account (`gov.viral_incentives.incentive_pool_account`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if account_id == state_transaction.gov.viral_incentives.escrow_account {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as governance viral escrow account (`gov.viral_incentives.escrow_account`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if account_id == state_transaction.oracle.economics.reward_pool {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as oracle reward pool account (`oracle.economics.reward_pool`); update oracle config first"
                    )
                    .into(),
                )
                .into());
            }
            if account_id == state_transaction.oracle.economics.slash_receiver {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as oracle slash receiver account (`oracle.economics.slash_receiver`); update oracle config first"
                    )
                    .into(),
                )
                .into());
            }
            let nexus_fee_sink_matches = config_account_matches(
                &state_transaction.world,
                &state_transaction.nexus.dataspace_catalog,
                &state_transaction.nexus.fees.fee_sink_account_id,
                &account_id,
                "nexus.fees.fee_sink_account_id",
                state_transaction.block_unix_timestamp_ms(),
            )?;
            let nexus_stake_escrow_matches = config_account_matches(
                &state_transaction.world,
                &state_transaction.nexus.dataspace_catalog,
                &state_transaction.nexus.staking.stake_escrow_account_id,
                &account_id,
                "nexus.staking.stake_escrow_account_id",
                state_transaction.block_unix_timestamp_ms(),
            )?;
            let nexus_slash_sink_matches = config_account_matches(
                &state_transaction.world,
                &state_transaction.nexus.dataspace_catalog,
                &state_transaction.nexus.staking.slash_sink_account_id,
                &account_id,
                "nexus.staking.slash_sink_account_id",
                state_transaction.block_unix_timestamp_ms(),
            )?;

            if nexus_fee_sink_matches {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as nexus fee sink account (`nexus.fees.fee_sink_account_id`); update nexus config first"
                    )
                    .into(),
                )
                .into());
            }
            if nexus_stake_escrow_matches {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as nexus staking escrow account (`nexus.staking.stake_escrow_account_id`); update nexus config first"
                    )
                    .into(),
                )
                .into());
            }
            if nexus_slash_sink_matches {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as nexus staking slash sink account (`nexus.staking.slash_sink_account_id`); update nexus config first"
                    )
                    .into(),
                )
                .into());
            }
            let chain_id = state_transaction.chain_id().clone();
            for (definition_id, asset_definition) in
                state_transaction.world.asset_definitions.iter()
            {
                if asset_definition_offline_enabled(asset_definition.metadata())? {
                    let derived = offline_escrow_account_id(&chain_id, definition_id);
                    if derived == account_id {
                        return Err(InstructionExecutionError::InvariantViolation(
                            format!(
                                "cannot unregister account {account_id}: it is the deterministic offline escrow account for active asset definition {definition_id} (`offline.enabled` metadata); update asset definition metadata first"
                            )
                            .into(),
                        )
                        .into());
                    }
                }
            }
            for (definition_id, escrow_account) in
                &state_transaction.settlement.offline.escrow_accounts
            {
                if escrow_account != &account_id {
                    continue;
                }
                let Some(asset_definition) =
                    state_transaction.world.asset_definitions.get(definition_id)
                else {
                    continue;
                };
                if asset_definition_offline_enabled(asset_definition.metadata())? {
                    continue;
                }
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as offline escrow account for active asset definition {definition_id} (`settlement.offline.escrow_accounts`); update settlement config first"
                    )
                    .into(),
                )
                .into());
            }
            if state_transaction
                .content
                .publish_allow_accounts
                .iter()
                .any(|publisher| publisher == &account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as content publish allow-list account (`content.publish_allow_accounts`); update content config first"
                    )
                    .into(),
                )
                .into());
            }
            if state_transaction
                .gov
                .sorafs_telemetry
                .submitters
                .iter()
                .any(|submitter| submitter == &account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as SoraFS telemetry submitter (`gov.sorafs_telemetry.submitters`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((provider_id, _)) = state_transaction
                .gov
                .sorafs_telemetry
                .per_provider_submitters
                .iter()
                .find(|(_, submitters)| submitters.iter().any(|submitter| submitter == &account_id))
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as per-provider SoraFS telemetry submitter for provider {} (`gov.sorafs_telemetry.per_provider_submitters`); update governance config first",
                        hex::encode(provider_id.as_bytes())
                    )
                    .into(),
                )
                .into());
            }
            if let Some((provider_id, _)) = state_transaction
                .gov
                .sorafs_provider_owners
                .iter()
                .find(|(_, owner)| *owner == &account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is configured as SoraFS provider owner for provider {} (`gov.sorafs_provider_owners`); update governance config first",
                        hex::encode(provider_id.as_bytes())
                    )
                    .into(),
                )
                .into());
            }
            if let Some((provider_id, _)) = state_transaction
                .world
                .provider_owners
                .iter()
                .find(|(_, owner)| *owner == &account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it owns SoraFS provider {}; unregister or reassign provider owner first",
                        hex::encode(provider_id.as_bytes())
                    )
                    .into(),
                )
                .into());
            }
            if state_transaction.world.citizens.get(&account_id).is_some() {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has an active citizenship record; revoke citizenship first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some(((lane_id, validator), _)) = state_transaction
                .world
                .public_lane_validators
                .iter()
                .find(|(key, record)| {
                    public_lane_validator_record_matches_key(key, record)
                        && (key.1 == account_id || record.stake_account == account_id)
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active public-lane validator stake state (lane {lane_id}, validator {validator}); exit validator first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some(((lane_id, validator, staker), _)) = state_transaction
                .world
                .public_lane_stake_shares
                .iter()
                .find(|(key, record)| {
                    public_lane_stake_share_matches_key(key, record)
                        && (key.1 == account_id
                            || key.2 == account_id
                            || record.validator == account_id
                            || record.staker == account_id)
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active public-lane stake share state (lane {lane_id}, validator {validator}, staker {staker}); unbond first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some(((lane_id, epoch), _)) = state_transaction
                .world
                .public_lane_rewards
                .iter()
                .find(|(key, record)| {
                    public_lane_reward_record_matches_key(key, record)
                        && (record.asset.account() == &account_id
                            || record
                                .shares
                                .iter()
                                .any(|share| share.account == account_id))
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active public-lane reward ledger state (lane {lane_id}, epoch {epoch}); settle or prune rewards first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some(((lane_id, claimant, asset_id), _)) = state_transaction
                .world
                .public_lane_reward_claims
                .iter()
                .find(|((_, claimant, asset_id), _)| {
                    claimant == &account_id || asset_id.account() == &account_id
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has pending public-lane reward claim state as claimant or reward-asset owner (lane {lane_id}, account {claimant}, asset {asset_id}); claim or clear rewards first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((feed_id, _)) =
                state_transaction
                    .world
                    .oracle_feeds
                    .iter()
                    .find(|(_, feed)| {
                        feed.providers
                            .iter()
                            .any(|provider| provider == &account_id)
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active oracle feed provider state (feed {feed_id}); update feed providers first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((change_id, _)) =
                state_transaction
                    .world
                    .oracle_changes
                    .iter()
                    .find(|(_, change)| {
                        change.proposer == account_id
                            || change
                                .feed
                                .providers
                                .iter()
                                .any(|provider| provider == &account_id)
                            || change.stages.iter().any(|stage| {
                                stage.approvals.contains(&account_id)
                                    || stage.rejections.contains(&account_id)
                            })
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active oracle governance state (change {change_id:?}); resolve or prune oracle change state first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((dispute_id, _)) =
                state_transaction
                    .world
                    .oracle_disputes
                    .iter()
                    .find(|(_, dispute)| {
                        dispute.challenger == account_id || dispute.target == account_id
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active oracle dispute state (dispute {dispute_id:?}); resolve dispute first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((provider_key, _)) = state_transaction
                .world
                .oracle_provider_stats
                .iter()
                .find(|(provider_key, _)| provider_key.provider_id == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active oracle provider stats state (feed {}); clear provider stats first",
                        provider_key.feed_id
                    )
                    .into(),
                )
                .into());
            }
            if let Some((observation_key, _)) = state_transaction
                .world
                .oracle_observations
                .iter()
                .find(|(_, window)| window.observations.contains_key(&account_id))
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active oracle observation window state ({observation_key:?}); clear observation state first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((feed_id, _)) =
                state_transaction
                    .world
                    .oracle_history
                    .iter()
                    .find(|(_, history)| {
                        history.iter().any(|record| {
                            matches!(
                                &record.event.outcome,
                                iroha_data_model::oracle::FeedEventOutcome::Success(success)
                                    if success
                                        .entries
                                        .iter()
                                        .any(|entry| entry.oracle_id == account_id)
                            )
                        })
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active oracle feed history state (feed {feed_id}); retain provider account for oracle audit references"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((agreement_id, _)) =
                state_transaction
                    .world
                    .repo_agreements
                    .iter()
                    .find(|(_, agreement)| {
                        agreement.initiator == account_id
                            || agreement.counterparty == account_id
                            || agreement
                                .custodian
                                .as_ref()
                                .is_some_and(|custodian| custodian == &account_id)
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is referenced by repo agreement state ({agreement_id}); retain account for settlement audit references"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((settlement_id, _)) = state_transaction
                .world
                .settlement_receipts
                .iter()
                .find(|(_, receipt)| {
                    receipt.authority == account_id
                        || receipt
                            .legs
                            .iter()
                            .any(|leg| leg.leg.from == account_id || leg.leg.to == account_id)
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is referenced by committed settlement receipt {settlement_id}"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((proposal_id, _)) = state_transaction
                .world
                .governance_proposals
                .iter()
                .find(|(_, record)| record.proposer == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active governance proposal state (proposal {}); retain proposer account for governance audit references",
                        hex::encode(*proposal_id)
                    )
                    .into(),
                )
                .into());
            }
            if let Some((referendum_id, _)) = state_transaction
                .world
                .governance_stage_approvals
                .iter()
                .find(|(_, approvals)| {
                    approvals
                        .stages
                        .values()
                        .any(|stage| stage.approvers.contains(&account_id))
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active governance stage approval state (referendum {referendum_id}); retain approver account for governance audit references"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((referendum_id, _)) =
                state_transaction
                    .world
                    .governance_locks
                    .iter()
                    .find(|(_, locks)| {
                        locks.locks.iter().any(|(owner, record)| {
                            owner == &account_id || record.owner == account_id
                        })
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active governance lock state (referendum {referendum_id}); unlock governance bonds first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((referendum_id, _)) = state_transaction
                .world
                .governance_slashes
                .iter()
                .find(|(_, slashes)| slashes.slashes.keys().any(|owner| owner == &account_id))
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active governance slash ledger state (referendum {referendum_id}); retain account for governance audit references"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((epoch, _)) = state_transaction.world.council.iter().find(|(_, term)| {
                term.members.contains(&account_id) || term.alternates.contains(&account_id)
            }) {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is present in governance council roster state (epoch {epoch}); rotate roster first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((epoch, _)) =
                state_transaction
                    .world
                    .parliament_bodies
                    .iter()
                    .find(|(_, bodies)| {
                        bodies.rosters.values().any(|roster| {
                            roster.members.contains(&account_id)
                                || roster.alternates.contains(&account_id)
                        })
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is present in governance parliament roster state (epoch {epoch}); rotate roster first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((bundle_id, _)) = state_transaction
                .world
                .content_bundles
                .iter()
                .find(|(_, bundle)| bundle.created_by == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is referenced by content bundle state ({bundle_id}); retain account for content audit references"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((upgrade_id, _)) = state_transaction
                .world
                .runtime_upgrades
                .iter()
                .find(|(_, record)| record.proposer == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active runtime upgrade proposal state (upgrade 0x{}); retain proposer account for governance audit references",
                        hex::encode(upgrade_id.0)
                    )
                    .into(),
                )
                .into());
            }
            if let Some((binding_digest, _)) = state_transaction
                .world
                .twitter_bindings
                .iter()
                .find(|(_, record)| record.provider == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active twitter binding oracle provider state (binding {binding_digest}); revoke binding or rotate provider first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((binding_digest, _)) = state_transaction
                .world
                .viral_escrows
                .iter()
                .find(|(_, record)| record.sender == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active viral escrow state (binding {binding_digest}); settle escrow first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((digest, _)) = state_transaction
                .world
                .pin_manifests
                .iter()
                .find(|(_, record)| record.submitted_by == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active SoraFS pin manifest state (digest 0x{}); retain submitter account for storage audit references",
                        hex::encode(digest.as_bytes())
                    )
                    .into(),
                )
                .into());
            }
            if let Some((alias_id, _)) = state_transaction
                .world
                .manifest_aliases
                .iter()
                .find(|(_, record)| record.bound_by == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active SoraFS manifest alias state (alias {}/{}) bound by this account; rotate alias binding first",
                        alias_id.namespace, alias_id.name
                    )
                    .into(),
                )
                .into());
            }
            if let Some((order_id, _)) = state_transaction
                .world
                .replication_orders
                .iter()
                .find(|(_, record)| record.issued_by == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active SoraFS replication order state (order {}); retain issuer account for storage audit references",
                        hex::encode(order_id.as_bytes())
                    )
                    .into(),
                )
                .into());
            }
            if let Some((ticket_id, record)) = state_transaction
                .world
                .da_pin_intents_by_ticket
                .iter()
                .find(|(_, record)| {
                    record
                        .intent
                        .owner
                        .as_ref()
                        .is_some_and(|owner| owner == &account_id)
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it has active DA pin intent owner state (ticket 0x{}, block {} index {}); clear DA pin intent ownership first",
                        hex::encode(ticket_id.as_bytes()),
                        record.location.block_height,
                        record.location.index_in_bundle
                    )
                    .into(),
                )
                .into());
            }
            if let Some((proposal_id, _)) = state_transaction
                .world
                .governance_proposals
                .iter()
                .find(|(_, proposal)| {
                    proposal
                        .parliament_snapshot
                        .as_ref()
                        .is_some_and(|snapshot| {
                            snapshot.bodies.rosters.values().any(|roster| {
                                roster.members.contains(&account_id)
                                    || roster.alternates.contains(&account_id)
                            })
                        })
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is present in governance proposal parliament snapshot state (proposal {}); retain account for governance audit references",
                        hex::encode(*proposal_id)
                    )
                    .into(),
                )
                .into());
            }
            if let Some((rwa_id, _)) = state_transaction
                .world
                .rwas
                .iter()
                .find(|(_, rwa)| rwa.owned_by == account_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it owns RWA {rwa_id}; transfer or redeem the lot first"
                    )
                    .into(),
                )
                .into());
            }

            remove_account_associated_permissions(state_transaction, &account_id);

            state_transaction
                .world()
                .triggers()
                .inspect_by_action(
                    |action| action.authority() == &account_id,
                    |trigger_id, _| trigger_id.clone(),
                )
                .collect::<Vec<_>>()
                .into_iter()
                .for_each(|trigger_id| {
                    let removed = state_transaction.world.triggers.remove(&trigger_id);
                    removed.then_some(()).expect("should succeed");
                    crate::smartcontracts::isi::triggers::isi::remove_trigger_associated_permissions(
                        state_transaction,
                        &trigger_id,
                    );
                });

            state_transaction
                .world
                .account_permissions
                .remove(account_id.clone());

            state_transaction.world.remove_account_roles(&account_id);

            let remove_assets: Vec<AssetId> = state_transaction
                .world
                .assets_in_account_iter(&account_id)
                .map(|ad| ad.id().clone())
                .collect();
            for asset_id in remove_assets {
                state_transaction
                    .world
                    .remove_asset_and_metadata_with_total(&asset_id)?;
            }

            let mut remove_nfts: BTreeSet<NftId> = state_transaction
                .world
                .nfts_in_account_iter(&account_id)
                .map(|nft| nft.id().clone())
                .collect();
            remove_nfts.extend(
                state_transaction
                    .world
                    .nfts
                    .iter()
                    .filter_map(|(nft_id, nft)| {
                        (nft.owned_by == account_id).then(|| nft_id.clone())
                    }),
            );
            for nft_id in remove_nfts {
                crate::smartcontracts::isi::nft::isi::remove_nft_associated_permissions(
                    state_transaction,
                    &nft_id,
                );
                state_transaction.world.remove_nft_entry(&nft_id);
                state_transaction
                    .world
                    .emit_events(Some(DomainEvent::Nft(NftEvent::Deleted(nft_id))));
            }

            let removed = state_transaction.world.accounts.remove(account_id.clone());
            let Some(account_value) = removed else {
                return Err(FindError::Account(account_id).into());
            };

            state_transaction
                .world
                .tx_sequences
                .remove(account_id.clone());

            for label in state_transaction
                .world
                .remove_account_alias_bindings_for_account(&account_id)
            {
                state_transaction
                    .world
                    .account_rekey_records
                    .remove(label.clone());
            }

            if let Some(uaid) = account_value.uaid().copied() {
                state_transaction.world.uaid_accounts.remove(uaid);
                for opaque in account_value.opaque_ids() {
                    state_transaction.world.opaque_uaids.remove(*opaque);
                    state_transaction.world.identifier_claims.remove(*opaque);
                }
                state_transaction.rebuild_space_directory_bindings(uaid);
            } else {
                for opaque in account_value.opaque_ids() {
                    state_transaction.world.opaque_uaids.remove(*opaque);
                    state_transaction.world.identifier_claims.remove(*opaque);
                }
            }

            state_transaction
                .world
                .emit_events(Some(AccountEvent::Deleted(account_id)));

            Ok(())
        }
    }

    impl Execute for Register<AssetDefinition> {
        #[metrics(+"register_asset_definition")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let asset_definition = self.object().clone().build(authority);
            ensure_asset_definition_human_fields(&asset_definition)?;
            ensure_global_asset_definition_registered_on_authoritative_route(
                state_transaction,
                &asset_definition,
            )?;

            let asset_definition_id = asset_definition.id().clone();
            if state_transaction
                .world
                .asset_definition(&asset_definition_id)
                .is_ok()
            {
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::AssetDefinitionId(asset_definition_id),
                }
                .into());
            }
            if let Some(alias) = asset_definition.alias()
                && let Some(existing) = state_transaction
                    .world
                    .asset_definition_aliases
                    .get(alias)
                    .cloned()
                && existing != asset_definition_id
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!("asset definition alias `{alias}` is already bound").into(),
                )
                .into());
            }
            asset_definition_offline_enabled(asset_definition.metadata())?;
            let mut stored_definition = asset_definition.clone();
            stored_definition.alias = None;
            state_transaction
                .world
                .insert_asset_definition_entry(asset_definition_id.clone(), stored_definition);
            if let Some(alias) = asset_definition.alias().as_ref().cloned() {
                let bound_at_ms = state_transaction.block_unix_timestamp_ms();
                state_transaction.world.bind_asset_definition_alias(
                    &asset_definition_id,
                    alias,
                    None,
                    None,
                    bound_at_ms,
                )?;
            }

            ensure_offline_escrow_account(&asset_definition, authority, state_transaction)?;

            state_transaction
                .world
                .emit_events(Some(DomainEvent::AssetDefinition(
                    AssetDefinitionEvent::Created(asset_definition),
                )));

            Ok(())
        }
    }

    impl Execute for Unregister<AssetDefinition> {
        #[metrics(+"unregister_asset_definition")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let asset_definition_id = self.object().clone();

            if crate::smartcontracts::isi::asset::isi::is_sccp_settlement_asset_definition(
                state_transaction,
                &asset_definition_id,
            ) {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is governed SCCP settlement backing"
                    )
                    .into(),
                )
                .into());
            }

            let orchard_pool_references =
                crate::privacy_state::load_privacy_orchard_pool_references_v1(
                    &state_transaction.world.privacy_commitments,
                )
                .map_err(|message| {
                    InstructionExecutionError::InvariantViolation(
                        format!(
                            "cannot unregister asset definition {asset_definition_id}: persisted Orchard pool state is invalid: {message}"
                        )
                        .into(),
                    )
                })?;
            if let Some(reference) = orchard_pool_references
                .iter()
                .find(|reference| reference.asset_definition_id() == &asset_definition_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it backs governed Orchard pool {:?}",
                        reference.namespace()
                    )
                    .into(),
                )
                .into());
            }

            if asset_definition_id == state_transaction.gov.voting_asset_id {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as governance voting asset definition (`gov.voting_asset_id`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((referendum_id, _)) =
                state_transaction
                    .world
                    .governance_locks
                    .iter()
                    .find(|(_, locks)| {
                        locks.locks.values().any(|record| {
                            record.custody.as_ref().is_some_and(|custody| {
                                custody.asset_definition_id == asset_definition_id
                            })
                        })
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is retained by immutable governance lock custody (referendum {referendum_id}); clear the governance locks first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((proposal_id, _)) = state_transaction
                .world
                .governance_proposals
                .iter()
                .find(|(_, proposal)| {
                    retained_validation_fee_plain_electorate_rules(proposal)
                        .is_some_and(|rules| rules.voting_asset_id == asset_definition_id)
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is retained by immutable validation-fee proposal custody (proposal {proposal_id:?}); reject or supersede the proposal first"
                    )
                    .into(),
                )
                .into());
            }
            if asset_definition_id == state_transaction.gov.citizenship_asset_id {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as governance citizenship asset definition (`gov.citizenship_asset_id`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if asset_definition_id == state_transaction.gov.parliament_eligibility_asset_id {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as governance parliament eligibility asset definition (`gov.parliament_eligibility_asset_id`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if asset_definition_id
                == state_transaction
                    .gov
                    .viral_incentives
                    .reward_asset_definition_id
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as governance viral reward asset definition (`gov.viral_incentives.reward_asset_definition_id`); update governance config first"
                    )
                    .into(),
                )
                .into());
            }
            if asset_definition_id == state_transaction.oracle.economics.reward_asset {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as oracle reward asset definition (`oracle.economics.reward_asset`); update oracle config first"
                    )
                    .into(),
                )
                .into());
            }
            if asset_definition_id == state_transaction.oracle.economics.slash_asset {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as oracle slash asset definition (`oracle.economics.slash_asset`); update oracle config first"
                    )
                    .into(),
                )
                .into());
            }
            if asset_definition_id == state_transaction.oracle.economics.dispute_bond_asset {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as oracle dispute bond asset definition (`oracle.economics.dispute_bond_asset`); update oracle config first"
                    )
                    .into(),
                )
                .into());
            }
            if parse_config_asset_definition_id(
                &state_transaction.world,
                &state_transaction.nexus.fees.fee_asset_id,
                state_transaction.block_unix_timestamp_ms(),
            )
            .is_some_and(|configured| configured == asset_definition_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as nexus fee asset definition (`nexus.fees.fee_asset_id`); update nexus config first"
                    )
                    .into(),
                )
                .into());
            }
            if parse_config_asset_definition_id(
                &state_transaction.world,
                &state_transaction.nexus.staking.stake_asset_id,
                state_transaction.block_unix_timestamp_ms(),
            )
            .is_some_and(|configured| configured == asset_definition_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is configured as nexus staking asset definition (`nexus.staking.stake_asset_id`); update nexus config first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((agreement_id, _)) =
                state_transaction
                    .world
                    .repo_agreements
                    .iter()
                    .find(|(_, agreement)| {
                        agreement.cash_leg().asset_definition_id() == &asset_definition_id
                            || agreement.collateral_leg().asset_definition_id()
                                == &asset_definition_id
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is referenced by repo agreement state ({agreement_id}); retain asset definition for settlement audit references"
                    )
                    .into(),
                )
                .into());
            }
            if let Some((settlement_id, _)) = state_transaction
                .world
                .settlement_receipts
                .iter()
                .find(|(_, receipt)| {
                    receipt
                        .legs
                        .iter()
                        .any(|leg| leg.leg.asset_definition_id() == &asset_definition_id)
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is referenced by committed settlement receipt {settlement_id}"
                    )
                    .into(),
                )
                .into());
            }
            if let Some(((lane_id, epoch), _)) = state_transaction
                .world
                .public_lane_rewards
                .iter()
                .find(|(key, record)| {
                    public_lane_reward_record_matches_key(key, record)
                        && record.asset.definition() == &asset_definition_id
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it has active public-lane reward ledger state (lane {lane_id}, epoch {epoch}); settle or prune rewards first"
                    )
                    .into(),
                )
                .into());
            }
            if let Some(((lane_id, claimant, asset_id), _)) = state_transaction
                .world
                .public_lane_reward_claims
                .iter()
                .find(|((_, _, asset_id), _)| asset_id.definition() == &asset_definition_id)
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it has pending public-lane reward claim state (lane {lane_id}, account {claimant}, asset {asset_id}); claim or clear rewards first"
                    )
                    .into(),
                )
                .into());
            }
            remove_asset_definition_associated_permissions(state_transaction, &asset_definition_id);

            let mut assets_to_remove = Vec::new();
            assets_to_remove.extend(
                state_transaction
                    .world
                    .assets
                    .iter()
                    .filter(|(asset_id, _)| asset_id.definition() == &asset_definition_id)
                    .map(|(asset_id, _)| asset_id)
                    .cloned(),
            );

            let mut events = Vec::with_capacity(assets_to_remove.len() + 1);
            for asset_id in assets_to_remove {
                if state_transaction
                    .world
                    .remove_asset_and_metadata_with_total(&asset_id)?
                    .is_none()
                {
                    error!(%asset_id, "asset not found. This is a bug");
                }

                events.push(AssetEvent::Deleted(asset_id).into());
            }

            if state_transaction
                .world
                .remove_asset_definition_entry(&asset_definition_id)
                .is_none()
            {
                return Err(FindError::AssetDefinition(asset_definition_id).into());
            }
            state_transaction
                .world
                .clear_asset_definition_alias(&asset_definition_id);
            state_transaction
                .world
                .zk_assets
                .remove(asset_definition_id.clone());
            state_transaction
                .settlement
                .offline
                .escrow_accounts
                .remove(&asset_definition_id);

            events.push(DataEvent::from(AssetDefinitionEvent::Deleted(
                asset_definition_id,
            )));

            state_transaction.world.emit_events(events);

            Ok(())
        }
    }

    impl Execute for SetAssetDefinitionAlias {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let SetAssetDefinitionAlias {
                asset_definition_id,
                alias,
                lease_expiry_ms,
            } = self;

            if alias.is_none() && lease_expiry_ms.is_some() {
                return Err(InstructionExecutionError::InvalidParameter(
                    InvalidParameterError::SmartContract(
                        "lease_expiry_ms requires alias binding".into(),
                    ),
                )
                .into());
            }

            // Ensure definition exists and validate the alias against the display label and any
            // projected ID name carried by the stored definition.
            let definition = state_transaction
                .world
                .asset_definition(&asset_definition_id)
                .map_err(Error::from)?;
            validate_alias_for_asset_definition(alias.as_ref(), &definition)?;
            ensure_global_asset_definition_home_is_public_or_universal(
                state_transaction,
                &definition,
                alias.as_ref(),
            )?;

            if let Some(alias) = alias {
                let bound_at_ms = state_transaction.block_unix_timestamp_ms();
                if lease_expiry_ms.is_some_and(|lease_expiry_ms| lease_expiry_ms <= bound_at_ms) {
                    return Err(InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(
                            "lease_expiry_ms must be greater than the current block timestamp"
                                .into(),
                        ),
                    )
                    .into());
                }
                let grace_until_ms = alias_grace_until_ms(lease_expiry_ms);
                state_transaction.world.bind_asset_definition_alias(
                    &asset_definition_id,
                    alias,
                    lease_expiry_ms,
                    grace_until_ms,
                    bound_at_ms,
                )?;
            } else {
                state_transaction
                    .world
                    .clear_asset_definition_alias(&asset_definition_id);
            }

            Ok(())
        }
    }

    fn migrate_global_asset_balances_to_dataspace(
        state_transaction: &mut StateTransaction<'_, '_>,
        asset_definition_id: &AssetDefinitionId,
        dataspace_id: DataSpaceId,
    ) -> Result<(), Error> {
        let global_asset_ids = state_transaction
            .world
            .assets
            .iter()
            .filter_map(|(asset_id, _)| {
                (asset_id.definition() == asset_definition_id
                    && matches!(asset_id.scope(), AssetBalanceScope::Global))
                .then_some(asset_id.clone())
            })
            .collect::<Vec<_>>();

        // Preflight the complete migration before removing any global bucket. In particular, a
        // pre-existing scoped bucket must be checked against its full post-merge balance rather
        // than only the amount moving out of the global bucket.
        let mut migrations = Vec::with_capacity(global_asset_ids.len());
        for global_asset_id in global_asset_ids {
            let Some(source_value) = state_transaction
                .world
                .assets
                .get(&global_asset_id)
                .cloned()
            else {
                return Err(FindError::Asset(global_asset_id.into()).into());
            };
            let source_amount = source_value.clone().into_inner();
            let scoped_asset_id = AssetId::with_scope(
                asset_definition_id.clone(),
                global_asset_id.account().clone(),
                AssetBalanceScope::Dataspace(dataspace_id),
            );
            let destination_existed = state_transaction
                .world
                .assets
                .get(&scoped_asset_id)
                .is_some();
            let merged_amount = state_transaction
                .world
                .precheck_numeric_asset_credit_exact(&scoped_asset_id, &source_amount)?;

            if state_transaction
                .world
                .asset_metadata
                .get(&global_asset_id)
                .is_some()
                && state_transaction
                    .world
                    .asset_metadata
                    .get(&scoped_asset_id)
                    .is_some()
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot migrate global asset bucket {global_asset_id}: dataspace bucket {scoped_asset_id} already has metadata"
                    )
                    .into(),
                )
                    .into());
            }

            migrations.push((
                global_asset_id,
                source_value,
                source_amount,
                scoped_asset_id,
                destination_existed,
                merged_amount,
            ));
        }

        for (
            global_asset_id,
            source_value,
            source_amount,
            scoped_asset_id,
            destination_existed,
            merged_amount,
        ) in migrations
        {
            let source_metadata = state_transaction
                .world
                .asset_metadata
                .get(&global_asset_id)
                .cloned();
            let removed = state_transaction
                .world
                .remove_asset_and_metadata(&global_asset_id)
                .expect("preflighted global migration source must remain present");
            debug_assert_eq!(removed, source_value);

            if destination_existed {
                let destination_value = state_transaction
                    .world
                    .assets
                    .get_mut(&scoped_asset_id)
                    .expect("destination balance exists");
                **destination_value = merged_amount;
            } else {
                state_transaction
                    .world
                    .assets
                    .insert(scoped_asset_id.clone(), source_value);
                state_transaction.world.track_asset_holder(&scoped_asset_id);
            }
            state_transaction
                .world
                .refresh_nonzero_asset_holder(&scoped_asset_id);
            if let Some(source_metadata) = source_metadata {
                state_transaction
                    .world
                    .asset_metadata
                    .insert(scoped_asset_id.clone(), source_metadata);
            }

            state_transaction.world.emit_events([
                AssetEvent::Removed(AssetChanged {
                    asset: global_asset_id,
                    amount: source_amount.clone(),
                }),
                AssetEvent::Added(AssetChanged {
                    asset: scoped_asset_id,
                    amount: source_amount,
                }),
            ]);
        }

        Ok(())
    }

    impl Execute for SetAssetDefinitionBalancePolicy {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let SetAssetDefinitionBalancePolicy {
                asset_definition_id,
                balance_scope_policy,
                migrate_global_balances_to_dataspace,
            } = self;

            let current_policy = state_transaction
                .world
                .asset_definition(&asset_definition_id)
                .map_err(Error::from)?
                .balance_scope_policy();

            if current_policy == balance_scope_policy {
                if migrate_global_balances_to_dataspace.is_some() {
                    return Err(InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(
                            "migration dataspace is only accepted when changing Global to DataspaceRestricted"
                                .into(),
                        ),
                    )
                    .into());
                }
                return Ok(());
            }

            match (current_policy, balance_scope_policy) {
                (AssetBalancePolicy::Global, AssetBalancePolicy::DataspaceRestricted) => {
                    let dataspace_id = migrate_global_balances_to_dataspace.ok_or_else(|| {
                        InstructionExecutionError::InvalidParameter(
                            InvalidParameterError::SmartContract(
                                "Global to DataspaceRestricted migration requires migrate_global_balances_to_dataspace"
                                    .into(),
                            ),
                        )
                    })?;
                    if state_transaction
                        .nexus
                        .dataspace_catalog
                        .by_id(dataspace_id)
                        .is_none()
                    {
                        return Err(InstructionExecutionError::InvalidParameter(
                            InvalidParameterError::SmartContract(
                                format!("unknown migration dataspace {}", dataspace_id.as_u64())
                                    .into(),
                            ),
                        )
                        .into());
                    }

                    let referenced_by_revision = state_transaction
                        .world
                        .fee_sponsor_program_revisions
                        .iter()
                        .any(|(_, revision)| {
                            revision
                                .asset_budgets
                                .iter()
                                .any(|budget| budget.asset_definition_id == asset_definition_id)
                        });
                    let referenced_by_vault = state_transaction
                        .world
                        .fee_sponsor_vaults
                        .iter()
                        .any(|(key, _)| key.asset_definition_id == asset_definition_id);
                    // Verified relay leases bind an immutable revision and funded vault, so these
                    // two indexes also transitively cover every valid live sponsor allocation.
                    if referenced_by_revision || referenced_by_vault {
                        return Err(InstructionExecutionError::InvalidParameter(
                            InvalidParameterError::SmartContract(
                                format!(
                                    "asset definition {asset_definition_id} cannot become DataspaceRestricted while referenced by a fee sponsor revision, vault, or relay lease"
                                )
                                .into(),
                            ),
                        )
                        .into());
                    }

                    migrate_global_asset_balances_to_dataspace(
                        state_transaction,
                        &asset_definition_id,
                        dataspace_id,
                    )?;
                    state_transaction
                        .world
                        .asset_definition_mut(&asset_definition_id)
                        .map_err(Error::from)?
                        .balance_scope_policy = AssetBalancePolicy::DataspaceRestricted;
                }
                (AssetBalancePolicy::DataspaceRestricted, AssetBalancePolicy::Global) => {
                    return Err(InstructionExecutionError::InvariantViolation(
                        format!(
                            "asset definition {asset_definition_id} cannot be promoted from DataspaceRestricted to Global"
                        )
                        .into(),
                    )
                    .into());
                }
                (AssetBalancePolicy::Global, AssetBalancePolicy::Global)
                | (
                    AssetBalancePolicy::DataspaceRestricted,
                    AssetBalancePolicy::DataspaceRestricted,
                ) => {}
            }

            Ok(())
        }
    }

    impl Execute for SetContractAlias {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let SetContractAlias {
                contract_address,
                alias,
                lease_expiry_ms,
            } = self;

            if alias.is_none() && lease_expiry_ms.is_some() {
                return Err(InstructionExecutionError::InvalidParameter(
                    InvalidParameterError::SmartContract(
                        "lease_expiry_ms requires alias binding".into(),
                    ),
                )
                .into());
            }

            if let Some(alias) = alias {
                let contract_dataspace_id = contract_address.dataspace_id().map_err(|err| {
                    InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(err.to_string().into()),
                    )
                })?;
                let contract_deployed = state_transaction
                    .world
                    .contract_instances()
                    .get(&contract_address)
                    .is_some();
                if !contract_deployed
                    && state_transaction
                        .nexus
                        .dataspace_catalog
                        .by_id(contract_dataspace_id)
                        .is_none()
                {
                    return Err(InstructionExecutionError::InvariantViolation(
                        "contract address dataspace is unknown".to_owned().into(),
                    )
                    .into());
                }
                if !contract_deployed {
                    return Err(InstructionExecutionError::InvariantViolation(
                        format!("contract {contract_address} is not deployed").into(),
                    )
                    .into());
                }

                let (_, _, alias_dataspace_id) =
                    resolve_contract_alias_components(state_transaction, &alias)?;
                if alias_dataspace_id != contract_dataspace_id {
                    return Err(InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(
                            "contract alias dataspace must match contract address dataspace".into(),
                        ),
                    )
                    .into());
                }

                ensure_authority_can_manage_contract_alias(state_transaction, authority, &alias)?;

                ensure_account_alias_namespace_available_for_contract_alias(
                    state_transaction,
                    &alias,
                )?;

                let bound_at_ms = state_transaction.block_unix_timestamp_ms();
                if lease_expiry_ms.is_some_and(|lease_expiry_ms| lease_expiry_ms <= bound_at_ms) {
                    return Err(InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(
                            "lease_expiry_ms must be greater than the current block timestamp"
                                .into(),
                        ),
                    )
                    .into());
                }
                let grace_until_ms = alias_grace_until_ms(lease_expiry_ms);
                state_transaction.world.bind_contract_alias(
                    &contract_address,
                    alias,
                    lease_expiry_ms,
                    grace_until_ms,
                    bound_at_ms,
                )?;
            } else {
                if let Some(binding) = state_transaction
                    .world
                    .contract_alias_bindings()
                    .get(&contract_address)
                {
                    if ensure_authority_can_manage_contract_alias(
                        state_transaction,
                        authority,
                        &binding.alias,
                    )
                    .is_err()
                    {
                        ensure_authority_can_manage_stale_contract_alias(
                            state_transaction,
                            authority,
                            &contract_address,
                            &binding.alias,
                        )?;
                    }
                }
                state_transaction
                    .world
                    .clear_contract_alias(&contract_address);
            }

            Ok(())
        }
    }

    impl Execute for SetKeyValue<AssetDefinition> {
        #[metrics(+"set_key_value_asset_definition")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let SetKeyValue {
                object: asset_definition_id,
                key,
                value,
            } = self;
            let updates_offline_enabled = key.as_ref() == OFFLINE_ASSET_ENABLED_METADATA_KEY;
            crate::smartcontracts::limits::enforce_json_size(
                state_transaction,
                &value,
                "max_metadata_value_bytes",
                crate::smartcontracts::limits::DEFAULT_JSON_LIMIT,
            )?;

            let offline_enabled = if updates_offline_enabled {
                let mut proposed_definition = state_transaction
                    .world
                    .asset_definition(&asset_definition_id)
                    .map_err(Error::from)?;
                proposed_definition
                    .metadata_mut()
                    .insert(key.clone(), value.clone());
                Some(asset_definition_offline_enabled(
                    proposed_definition.metadata(),
                )?)
            } else {
                None
            };

            state_transaction
                .world
                .asset_definition_mut(&asset_definition_id)
                .map_err(Error::from)
                .map(|asset_definition| {
                    asset_definition
                        .metadata_mut()
                        .insert(key.clone(), value.clone())
                })?;

            if offline_enabled == Some(true) {
                let asset_definition = state_transaction
                    .world
                    .asset_definition(&asset_definition_id)
                    .map_err(Error::from)?;
                ensure_offline_escrow_account(&asset_definition, authority, state_transaction)?;
            } else if offline_enabled == Some(false) {
                // Deactivation removes the asset from the active offline-cash scope without
                // deleting its deterministic escrow account or any reserves held there.
                state_transaction
                    .settlement
                    .offline
                    .escrow_accounts
                    .remove(&asset_definition_id);
            }

            state_transaction
                .world
                .emit_events(Some(AssetDefinitionEvent::MetadataInserted(
                    MetadataChanged {
                        target: asset_definition_id,
                        key,
                        value,
                    },
                )));

            Ok(())
        }
    }

    impl Execute for RemoveKeyValue<AssetDefinition> {
        #[metrics(+"remove_key_value_asset_definition")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let asset_definition_id = self.object().clone();
            let removes_offline_enabled = self.key().as_ref() == OFFLINE_ASSET_ENABLED_METADATA_KEY;

            let value = state_transaction
                .world
                .asset_definition_mut(&asset_definition_id)
                .and_then(|asset_definition| {
                    asset_definition
                        .metadata_mut()
                        .remove(self.key().as_ref())
                        .ok_or_else(|| FindError::MetadataKey(self.key().clone()))
                })?;

            if removes_offline_enabled {
                // Removing the opt-in marker has the same active-scope semantics as setting it
                // to false. Preserve the escrow account and its balances for safe recovery.
                state_transaction
                    .settlement
                    .offline
                    .escrow_accounts
                    .remove(&asset_definition_id);
            }

            state_transaction
                .world
                .emit_events(Some(AssetDefinitionEvent::MetadataRemoved(
                    MetadataChanged {
                        target: asset_definition_id,
                        key: self.key().clone(),
                        value,
                    },
                )));

            Ok(())
        }
    }

    impl Execute for SetKeyValue<Domain> {
        #[metrics(+"set_domain_key_value")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let SetKeyValue {
                object: domain_id,
                key,
                value,
            } = self;
            crate::smartcontracts::limits::enforce_json_size(
                state_transaction,
                &value,
                "max_metadata_value_bytes",
                crate::smartcontracts::limits::DEFAULT_JSON_LIMIT,
            )?;

            let domain = state_transaction.world.domain_mut(&domain_id)?;
            domain.metadata_mut().insert(key.clone(), value.clone());

            state_transaction
                .world
                .emit_events(Some(DomainEvent::MetadataInserted(MetadataChanged {
                    target: domain_id,
                    key,
                    value,
                })));

            Ok(())
        }
    }

    // centralized in smartcontracts::limits

    impl Execute for RemoveKeyValue<Domain> {
        #[metrics(+"remove_domain_key_value")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let domain_id = self.object().clone();

            let domain = state_transaction.world.domain_mut(&domain_id)?;
            let value = domain
                .metadata_mut()
                .remove(self.key().as_ref())
                .ok_or_else(|| FindError::MetadataKey(self.key().clone()))?;

            state_transaction
                .world
                .emit_events(Some(DomainEvent::MetadataRemoved(MetadataChanged {
                    target: domain_id,
                    key: self.key().clone(),
                    value,
                })));

            Ok(())
        }
    }

    impl Execute for Transfer<Account, DomainId, Account> {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let Transfer {
                source,
                object,
                destination,
            } = self;

            let _ = state_transaction.world.account(&source)?;
            let _ = state_transaction.world.account(&destination)?;

            let authority_is_source_owner = authority == &source;
            let authority_is_transferred_domain_owner =
                state_transaction.world.domain(&object)?.owned_by() == authority;
            if !(authority_is_source_owner || authority_is_transferred_domain_owner) {
                return Err(Error::InvariantViolation(
                    "Can't transfer domain of another account".to_owned().into(),
                ));
            }

            {
                let domain = state_transaction.world.domain_mut(&object)?;

                if domain.owned_by() != &source {
                    return Err(Error::InvariantViolation(
                        format!("Can't transfer domain {domain} since {source} doesn't own it",)
                            .into(),
                    ));
                }

                domain.set_owned_by(destination.clone());
            }
            state_transaction
                .world
                .replace_domain_owner_index(&object, &source, &destination);
            state_transaction
                .world
                .emit_events(Some(DomainEvent::OwnerChanged(DomainOwnerChanged {
                    domain: object,
                    new_owner: destination,
                })));

            Ok(())
        }
    }

    pub(crate) fn ensure_controller_capabilities(
        controller: &AccountController,
        allowed_algorithms: &[Algorithm],
        allowed_curve_ids: &[u8],
    ) -> Result<(), InstructionExecutionError> {
        if let Some(disallowed) = first_disallowed_algorithm(controller, allowed_algorithms)? {
            let allowed_summary = if allowed_algorithms.is_empty() {
                "none".to_string()
            } else {
                allowed_algorithms
                    .iter()
                    .copied()
                    .map(Algorithm::as_static_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "account controller uses signing algorithm {disallowed} which is not \
                     permitted by crypto.allowed_signing (allowed: {allowed_summary})"
                )
                .into(),
            ));
        }

        match first_disallowed_curve(controller, allowed_curve_ids)? {
            Some(curve) => {
                let algo = curve.algorithm();
                let curve_code: u8 = curve.into();
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "account controller uses curve id {curve_code:#04X} ({}) which is not \
                         permitted by crypto.curves.allowed_curve_ids",
                        algo.as_static_str()
                    )
                    .into(),
                ));
            }
            None => {}
        }

        Ok(())
    }

    fn first_disallowed_algorithm(
        controller: &AccountController,
        allowed: &[Algorithm],
    ) -> Result<Option<Algorithm>, InstructionExecutionError> {
        match controller {
            AccountController::Single(signatory) => Ok(algorithm_if_disallowed(
                controller_algorithm(signatory)?,
                allowed,
            )),
            AccountController::Multisig(policy) => {
                for member in policy.members() {
                    if let Some(disallowed) =
                        algorithm_if_disallowed(controller_algorithm(member.public_key())?, allowed)
                    {
                        return Ok(Some(disallowed));
                    }
                }
                Ok(None)
            }
        }
    }

    fn controller_algorithm(
        public_key: &PublicKey,
    ) -> Result<Algorithm, InstructionExecutionError> {
        public_key.try_algorithm().map_err(|err| {
            InstructionExecutionError::InvariantViolation(
                format!("account controller public key is malformed: {err}").into(),
            )
        })
    }

    fn algorithm_if_disallowed(algo: Algorithm, allowed: &[Algorithm]) -> Option<Algorithm> {
        if allowed.contains(&algo) || is_bls_algorithm(algo) {
            None
        } else {
            Some(algo)
        }
    }

    fn first_disallowed_curve(
        controller: &AccountController,
        allowed_curve_ids: &[u8],
    ) -> Result<Option<CurveId>, InstructionExecutionError> {
        match controller {
            AccountController::Single(signatory) => {
                let algo = controller_algorithm(signatory)?;
                curve_if_disallowed(algo, allowed_curve_ids).map_err(|err| {
                    InstructionExecutionError::InvariantViolation(
                        format!(
                            "account controller uses signing algorithm {} which is not registered in \
                             the account curve registry: {err}",
                            algo.as_static_str()
                        )
                        .into(),
                    )
                })
            }
            AccountController::Multisig(policy) => {
                for member in policy.members() {
                    let algo = controller_algorithm(member.public_key())?;
                    match curve_if_disallowed(algo, allowed_curve_ids) {
                        Ok(Some(curve)) => return Ok(Some(curve)),
                        Ok(None) => {}
                        Err(err) => {
                            return Err(InstructionExecutionError::InvariantViolation(
                                format!(
                                    "account controller uses signing algorithm {} which is not registered in \
                                     the account curve registry: {err}",
                                    algo.as_static_str()
                                )
                                .into(),
                            ));
                        }
                    }
                }
                Ok(None)
            }
        }
    }

    fn curve_if_disallowed(
        algo: Algorithm,
        allowed_curve_ids: &[u8],
    ) -> Result<Option<CurveId>, CurveRegistryError> {
        if is_bls_algorithm(algo) {
            // Consensus validators rely on BLS controller keys even when admission is restricted.
            return Ok(None);
        }
        let curve = CurveId::try_from_algorithm(algo)?;
        if allowed_curve_ids.contains(&curve.as_u8()) {
            Ok(None)
        } else {
            Ok(Some(curve))
        }
    }

    fn is_bls_algorithm(algo: Algorithm) -> bool {
        #[cfg(feature = "bls")]
        {
            matches!(algo, Algorithm::BlsNormal | Algorithm::BlsSmall)
        }
        #[cfg(not(feature = "bls"))]
        {
            let _ = algo;
            false
        }
    }
}

/// Implementations for domain queries.
pub mod query {
    use std::collections::BTreeSet;

    use iroha_data_model::{
        domain::Domain,
        query::{
            dsl::{CompoundPredicate, EvaluatePredicate},
            error::QueryExecutionFail,
            json::PredicateJson,
        },
    };
    use norito::json::Value;

    use super::*;
    use crate::{
        smartcontracts::{ValidQuery, ValidSingularQuery},
        state::{StateReadOnly, WorldReadOnly},
    };

    #[derive(Debug, Default)]
    struct DomainPredicateView {
        ids: BTreeSet<DomainId>,
        owners: BTreeSet<AccountId>,
    }

    impl DomainPredicateView {
        fn from_predicate(predicate: &CompoundPredicate<Domain>) -> Self {
            let mut view = Self::default();
            let Some(raw) = predicate.json_payload() else {
                return view;
            };
            let Ok(predicate) = norito::json::from_str::<PredicateJson>(raw) else {
                return view;
            };

            for condition in predicate.equals {
                view.push_field_value(&condition.field, &condition.value);
            }
            for membership in predicate.r#in {
                for value in membership.values {
                    view.push_field_value(&membership.field, &value);
                }
            }

            view
        }

        fn push_field_value(&mut self, field: &str, value: &Value) {
            let Value::String(raw) = value else {
                return;
            };

            match field {
                "id" | "domain" | "domain_id" => {
                    if let Some(domain_id) = parse_domain_predicate_value(raw) {
                        self.ids.insert(domain_id);
                    }
                }
                "owner" | "owned_by" | "account" | "account_id" => {
                    if let Ok(account_id) = AccountId::parse_encoded(raw)
                        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                    {
                        self.owners.insert(account_id.subject_id());
                    }
                }
                _ => {}
            }
        }

        fn plan(&self) -> DomainQueryPlan {
            let mut ids = self.ids.iter().cloned().collect::<Vec<_>>();
            ids.sort();
            let mut owners = self.owners.iter().cloned().collect::<Vec<_>>();
            owners.sort();

            if !ids.is_empty() {
                return DomainQueryPlan::Ids(ids);
            }
            if !owners.is_empty() {
                return DomainQueryPlan::Owners(owners);
            }
            DomainQueryPlan::Full
        }
    }

    #[derive(Debug)]
    enum DomainQueryPlan {
        Ids(Vec<DomainId>),
        Owners(Vec<AccountId>),
        Full,
    }

    fn parse_domain_predicate_value(raw: &str) -> Option<DomainId> {
        DomainId::parse_fully_qualified(raw)
            .ok()
            .or_else(|| DomainId::try_new(raw, "universal").ok())
    }

    fn domain_alias_values(domain: &Domain, field: &str) -> Vec<String> {
        match field {
            "id" | "domain" | "domain_id" => {
                let canonical = domain.id().to_string();
                let shorthand = domain.id().name().to_string();
                if canonical == shorthand {
                    vec![canonical]
                } else {
                    vec![canonical, shorthand]
                }
            }
            "owner" | "owned_by" | "account" | "account_id" => {
                vec![domain.owned_by().to_string()]
            }
            _ => Vec::new(),
        }
    }

    fn predicate_matches_domain(predicate: &PredicateJson, domain: &Domain) -> bool {
        crate::smartcontracts::isi::predicate_matches_json_aliases(
            predicate,
            domain,
            domain_alias_values,
        )
    }

    impl ValidSingularQuery for FindDomainById {
        #[metrics(+"find_domain_by_id")]
        fn execute(
            &self,
            state_ro: &impl StateReadOnly,
        ) -> std::result::Result<Domain, QueryExecutionFail> {
            state_ro
                .world()
                .domain(self.domain_id())
                .cloned()
                .map_err(QueryExecutionFail::from)
        }
    }

    impl ValidQuery for FindDomains {
        #[metrics(+"find_domains")]
        fn execute(
            self,
            filter: CompoundPredicate<Domain>,
            state_ro: &impl StateReadOnly,
        ) -> std::result::Result<impl Iterator<Item = Domain>, QueryExecutionFail> {
            let world = state_ro.world();
            let predicate_view = DomainPredicateView::from_predicate(&filter);
            let predicate_json = filter
                .json_payload()
                .and_then(|raw| norito::json::from_str::<PredicateJson>(raw).ok());

            let iter: Box<dyn Iterator<Item = Domain> + '_> = match predicate_view.plan() {
                DomainQueryPlan::Ids(ids) => Box::new(
                    ids.into_iter()
                        .filter_map(move |domain_id| world.domain(&domain_id).ok().cloned()),
                ),
                DomainQueryPlan::Owners(owners) => {
                    Box::new(owners.into_iter().flat_map(move |owner| {
                        world
                            .domains_by_owner()
                            .get(&owner)
                            .cloned()
                            .into_iter()
                            .flatten()
                            .filter_map(move |domain_id| world.domain(&domain_id).ok().cloned())
                    }))
                }
                DomainQueryPlan::Full => Box::new(world.domains_iter().cloned()),
            };

            Ok(iter.filter(move |domain| {
                if let Some(predicate) = predicate_json.as_ref() {
                    predicate_matches_domain(predicate, domain)
                } else {
                    filter.applies(domain)
                }
            }))
        }
    }

    impl ValidQuery for FindDomainsByAccountId {
        #[metrics(+"find_domains_by_account_id")]
        fn execute(
            self,
            filter: CompoundPredicate<Domain>,
            state_ro: &impl StateReadOnly,
        ) -> std::result::Result<impl Iterator<Item = Domain>, QueryExecutionFail> {
            let account_id = self.account_id().clone();
            state_ro.world().account(&account_id)?;

            let domains = state_ro
                .world()
                .domains_owned_by_iter(&account_id)
                .cloned()
                .collect::<Vec<_>>();
            Ok(domains
                .into_iter()
                .filter(move |domain| filter.applies(domain)))
        }
    }
}

#[cfg(test)]
mod tests;
