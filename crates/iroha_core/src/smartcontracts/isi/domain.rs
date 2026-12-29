//! This module contains [`Domain`] structure and related implementations and trait implementations.

#[cfg(test)]
macro_rules! domain_isi_exact_check {
    (bool => $($args:tt)+) => {
        assert!($($args)+)
    };
    (eq => $($args:tt)+) => {
        assert_eq!($($args)+)
    };
    (ne => $($args:tt)+) => {
        assert_ne!($($args)+)
    };
}

#[cfg(test)]
const _: (
    &str,
    &str,
    &str,
    &str,
    &str,
    &str,
    &str,
    &str,
    &str,
    &str,
    usize,
) = (
    include_str!("domain/core_domain_logical_case_inventory.v1.tsv"),
    "458e1b92b923f9a96a8061c7ca810e29bbcd88d0b4b2aa33adacdd23ad037dd3",
    "d384fcba86f0f5727a3cb24ac36af33f2e5486d1ad063817c2ed8ea7783231d2",
    "65a2960116a1814782bfbea68d897102dc47c0bb02757844671b13dbdc2f3275",
    "4445ec789603fad345869ef1bca95e140f740949a5cc1afcd4ded5f091f7e435",
    "72f831e109cb57ad6f82820cefbc677c628e8ae017397628a080e060c0d0be5e",
    "5072034ae083e2444b186780dbdc6ddd76d7a6e86dca89753c71dfe37ab55acf",
    "d1b2bc935b0ae0c51b2cff64f648fda7a05509cf54dc9c377bdba09e14ba6d10",
    "f281ecdf07fdbc72cb9b8867b81197ad4a7ccbf0313fe7505415592e41435d10",
    "74059fa8e65d71521bcaa345fa5ff92172f14feabf507813d5c25c479241bc45",
    154,
);

#[cfg(test)]
macro_rules! core_domain_logical_case {
    ($(#[$attr:meta])* sync $id:ident, $opening_name:literal, $path:literal, $ordinal:literal, $attr_sha:literal, $signature_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
        $(#[$attr])*
        fn $id() $body
    };
}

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
        IntoKeyValue, NetworkId,
        account::{
            AccountController,
            curve::{CurveId, CurveRegistryError},
        },
        alias_setup::{AccountAliasRoleV1, AliasAccountIntentV1},
        asset::AssetBalancePolicy,
        asset::definition::{
            validate_asset_alias_against_names, validate_asset_description, validate_asset_name,
        },
        governance::types::ProposalKind,
        isi::error::{InstructionExecutionError, InvalidParameterError, RepetitionError},
        metadata::Metadata,
        name::Name,
        nexus::{DataSpaceCatalog, DataSpaceId, LaneVisibility},
        validation_fee::ValidationFeePlainElectorateRulesV1,
    };
    use iroha_logger::prelude::*;
    use norito::codec::Decode as _;

    use super::*;
    use crate::{
        alias::{
            authority_can_manage_account_alias, authority_can_manage_account_alias_scope,
            authority_can_manage_asset_definition_alias,
        },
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
            | ProposalKind::SccpRouteGovernance(_)
            | ProposalKind::SorafsProviderGovernance(_)
            | ProposalKind::MusubiRegistryGovernance(_) => None,
        }
    }

    include!("domain/asset_alias_scope.rs");

    fn ensure_global_asset_definition_registered_on_authoritative_route(
        state_transaction: &StateTransaction<'_, '_>,
        definition: &AssetDefinition,
    ) -> Result<(), InstructionExecutionError> {
        if state_transaction.replay_compatibility {
            return Ok(());
        }
        ensure_global_asset_definition_home_is_public_or_universal(state_transaction, definition)?;

        let home_dataspace = asset_definition_home_dataspace(state_transaction, definition)
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "asset definition {} owning domain has no active dataspace",
                        definition.id()
                    )
                    .into(),
                )
            })?;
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

    fn validate_asset_definition_alias_route(
        state_transaction: &StateTransaction<'_, '_>,
        alias: Option<&AssetDefinitionAlias>,
    ) -> Result<(), InstructionExecutionError> {
        let Some(alias) = alias else {
            return Ok(());
        };
        if dataspace_id_for_alias_segment(state_transaction, alias.dataspace_segment()).is_none() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "asset definition alias `{alias}` references an unknown or inactive dataspace"
                )
                .into(),
            ));
        }
        let Some(domain) = alias.domain_segment() else {
            return Ok(());
        };
        let domain_id = DomainId::try_new(domain, alias.dataspace_segment()).map_err(|err| {
            InstructionExecutionError::InvariantViolation(
                format!("asset definition alias `{alias}` has invalid domain context: {err}")
                    .into(),
            )
        })?;
        if state_transaction.world.domains.get(&domain_id).is_none() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("asset definition alias `{alias}` references missing domain {domain_id}")
                    .into(),
            ));
        }
        Ok(())
    }

    fn ensure_authority_can_manage_asset_definition_alias(
        state_transaction: &StateTransaction<'_, '_>,
        authority: &AccountId,
        asset_definition_id: &AssetDefinitionId,
        alias: &AssetDefinitionAlias,
    ) -> Result<(), InstructionExecutionError> {
        // Genesis is the trusted namespace bootstrap. Every post-genesis mutation must carry the
        // independent asset-definition-alias capability; replay compatibility deliberately does
        // not bypass this first-release authorization boundary.
        if state_transaction._curr_block.is_genesis() {
            return Ok(());
        }
        let dataspace =
            dataspace_id_for_alias_segment(state_transaction, alias.dataspace_segment())
                .ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                format!(
                    "asset definition alias `{alias}` references an unknown or inactive dataspace"
                )
                .into(),
            )
                })?;
        let domain = alias
            .domain_segment()
            .map(|domain| DomainId::try_new(domain, alias.dataspace_segment()))
            .transpose()
            .map_err(|err| {
                InstructionExecutionError::InvariantViolation(
                    format!("asset definition alias `{alias}` has invalid domain context: {err}")
                        .into(),
                )
            })?;
        if authority_can_manage_asset_definition_alias(
            &state_transaction.world,
            authority,
            asset_definition_id,
            alias,
            dataspace,
            domain.as_ref(),
        ) {
            return Ok(());
        }
        Err(InstructionExecutionError::InvariantViolation(
            format!(
                "authority {authority} lacks exact CanManageAssetDefinitionAlias scope for asset definition alias `{alias}`"
            )
            .into(),
        ))
    }

    fn ensure_asset_definition_domain_context(
        state_transaction: &StateTransaction<'_, '_>,
        authority: &AccountId,
        asset_definition: &AssetDefinition,
    ) -> Result<(), InstructionExecutionError> {
        let owning_domain = asset_definition.owning_domain().as_ref();
        if asset_definition.balance_scope_policy() == AssetBalancePolicy::DataspaceRestricted
            && owning_domain.is_none()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "dataspace-restricted asset definition {} requires an explicit owning domain",
                    asset_definition.id()
                )
                .into(),
            ));
        }
        let Some(domain_id) = owning_domain else {
            return Ok(());
        };
        let domain = state_transaction.world.domain(domain_id).map_err(|_| {
            InstructionExecutionError::InvariantViolation(
                format!(
                    "asset definition {} references missing owning domain {domain_id}",
                    asset_definition.id(),
                )
                .into(),
            )
        })?;
        if domain.owned_by() != authority {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("authority {authority} does not own asset definition domain {domain_id}")
                    .into(),
            ));
        }
        Ok(())
    }

    /// Derive the deterministic offline escrow account for an asset definition.
    pub(crate) fn offline_escrow_account_id(
        network_id: &NetworkId,
        definition_id: &AssetDefinitionId,
    ) -> AccountId {
        iroha_data_model::offline::offline_escrow_account_id(network_id, definition_id)
    }

    pub(crate) fn ensure_offline_escrow_account(
        asset_definition: &AssetDefinition,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let definition_id = asset_definition.id();
        let derived = offline_escrow_account_id(state_transaction.network_id(), definition_id);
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
            iroha_executor_data_model::permission::asset::CanMintAssetToAccount::try_from(
                permission,
            )
        {
            return account_subject_matches(&permission.account, account_id);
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
        if let Ok(permission) = iroha_executor_data_model::permission::asset_definition::CanManageAssetDefinitionConfidentialPolicy::try_from(permission) {
            return &permission.asset_definition == asset_definition_id;
        }
        if let Ok(permission) = iroha_executor_data_model::permission::asset_definition::CanManageAssetDefinitionAlias::try_from(permission)
            && let iroha_executor_data_model::permission::asset_definition::AssetDefinitionAliasPermissionScope::Alias(alias) = permission.scope
        {
            return &alias.asset_definition_id == asset_definition_id;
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
            iroha_executor_data_model::permission::asset::CanMintAssetToAccount::try_from(
                permission,
            )
        {
            return &permission.asset_definition == asset_definition_id;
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
            if crate::smartcontracts::isi::asset::isi::is_sccp_custody_account(
                state_transaction,
                &account_id,
            ) {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot register account {account_id}: its identity is reserved for deterministic SCCP route protocol escrow"
                    )
                    .into(),
                )
                .into());
            }
            if crate::smartcontracts::isi::asset::isi::is_fx_corridor_escrow_account(
                state_transaction,
                &account_id,
            )? {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot register account {account_id}: its identity is reserved for deterministic FX corridor protocol escrow"
                    )
                    .into(),
                )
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

            let created = AccountEvent::Created(AccountCreated::new(account));
            state_transaction.world.emit_events(Some(created));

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

            if let Some((program_id, _)) =
                state_transaction
                    .world
                    .fee_sponsor_programs
                    .iter()
                    .find(|(_, program)| {
                        program.payout_account == account_id
                            && program.lifecycle
                                != iroha_data_model::nexus::FeeSponsorProgramLifecycle::Closed
                    })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is the immutable payout account for fee sponsor program {program_id}"
                    )
                    .into(),
                )
                .into());
            }

            if crate::smartcontracts::isi::asset::isi::is_sccp_custody_account(
                state_transaction,
                &account_id,
            ) || crate::smartcontracts::isi::asset::isi::is_sccp_custody_owner(
                state_transaction,
                &account_id,
            ) {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is retained SCCP protocol escrow or an immutable route custody owner"
                    )
                    .into(),
                )
                .into());
            }
            if crate::smartcontracts::isi::asset::isi::is_fx_corridor_escrow_account(
                state_transaction,
                &account_id,
            )? {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is retained FX protocol escrow"
                    )
                    .into(),
                )
                .into());
            }

            if crate::smartcontracts::isi::sorafs_reserve::is_reserve_custody_account(
                state_transaction.world(),
                &account_id,
            )? {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is active SoraFS reserve custody"
                    )
                    .into(),
                )
                    .into());
            }

            if crate::smartcontracts::isi::escrow::is_protocol_escrow_custody_account(
                state_transaction,
                &account_id,
            ) {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is retained native escrow or VPN lease custody"
                    )
                    .into(),
                )
                    .into());
            }
            if crate::smartcontracts::isi::vpn::is_active_vpn_client(
                &state_transaction.world,
                &account_id,
            ) {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it funds an active operator-signed VPN lease"
                    )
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
            for (definition_id, escrow_account) in
                &state_transaction.settlement.offline.escrow_accounts
            {
                if escrow_account != &account_id {
                    continue;
                }
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is the lazily derived offline escrow account for asset definition {definition_id}"
                    )
                    .into(),
                )
                .into());
            }
            let network_id = *state_transaction.network_id();
            if let Some(definition_id) = state_transaction
                .world
                .assets_in_account_iter(&account_id)
                .find_map(|asset| {
                    let definition_id = asset.id().definition();
                    (offline_escrow_account_id(&network_id, definition_id) == account_id)
                        .then(|| definition_id.clone())
                })
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister account {account_id}: it is the deterministic offline escrow account holding live assets for asset definition {definition_id}"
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
                .find(|(_, record)| record.intent.authorization.owner == account_id)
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
            validate_asset_definition_alias_route(
                state_transaction,
                asset_definition.alias().as_ref(),
            )?;
            if let Some(alias) = asset_definition.alias().as_ref() {
                ensure_authority_can_manage_asset_definition_alias(
                    state_transaction,
                    authority,
                    asset_definition.id(),
                    alias,
                )?;
            }
            ensure_asset_definition_domain_context(
                state_transaction,
                authority,
                &asset_definition,
            )?;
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

            state_transaction
                .world
                .emit_asset_definition_event(AssetDefinitionEvent::Created(asset_definition));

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
            if crate::smartcontracts::isi::asset::isi::is_fx_corridor_asset_definition(
                state_transaction,
                &asset_definition_id,
            )? {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it is retained native FX corridor backing"
                    )
                    .into(),
                )
                .into());
            }

            if crate::smartcontracts::isi::sorafs_reserve::is_reserve_asset_definition(
                state_transaction.world(),
                &asset_definition_id,
            )? {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot unregister asset definition {asset_definition_id}: it backs active SoraFS reserve custody"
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

            let domain = state_transaction
                .world
                .asset_definition_domains
                .get(&asset_definition_id)
                .cloned();
            let mut events = Vec::with_capacity(assets_to_remove.len() + 1);
            for asset_id in assets_to_remove {
                if state_transaction
                    .world
                    .remove_asset_and_metadata_with_total(&asset_id)?
                    .is_none()
                {
                    error!(%asset_id, "asset not found. This is a bug");
                }

                events.push(DataEvent::asset(
                    AssetEvent::Deleted(asset_id),
                    domain.clone(),
                ));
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

            events.push(DataEvent::asset_definition(
                AssetDefinitionEvent::Deleted(asset_definition_id),
                domain,
            ));

            state_transaction.world.emit_events(events);

            Ok(())
        }
    }

    impl Execute for SetAssetDefinitionAlias {
        fn execute(
            self,
            authority: &AccountId,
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
            // explicit human-readable name carried by the stored definition.
            let definition = state_transaction
                .world
                .asset_definition(&asset_definition_id)
                .map_err(Error::from)?;
            if definition.owned_by() != authority {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "only asset-definition owner {} may change alias for {asset_definition_id}",
                        definition.owned_by()
                    )
                    .into(),
                )
                .into());
            }
            validate_alias_for_asset_definition(alias.as_ref(), &definition)?;
            validate_asset_definition_alias_route(state_transaction, alias.as_ref())?;
            let existing_alias = state_transaction
                .world
                .asset_definition_alias_bindings
                .get(&asset_definition_id)
                .map(|binding| binding.alias.clone());
            if let Some(alias) = alias.as_ref() {
                ensure_authority_can_manage_asset_definition_alias(
                    state_transaction,
                    authority,
                    &asset_definition_id,
                    alias,
                )?;
            }
            if let Some(existing_alias) = existing_alias.as_ref()
                && alias.as_ref() != Some(existing_alias)
            {
                ensure_authority_can_manage_asset_definition_alias(
                    state_transaction,
                    authority,
                    &asset_definition_id,
                    existing_alias,
                )?;
            }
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
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let SetKeyValue {
                object: asset_definition_id,
                key,
                value,
            } = self;
            crate::smartcontracts::limits::enforce_json_size(
                state_transaction,
                &value,
                "max_metadata_value_bytes",
                crate::smartcontracts::limits::DEFAULT_JSON_LIMIT,
            )?;

            state_transaction
                .world
                .asset_definition_mut(&asset_definition_id)
                .map_err(Error::from)
                .map(|asset_definition| {
                    asset_definition
                        .metadata_mut()
                        .insert(key.clone(), value.clone())
                })?;

            state_transaction.world.emit_asset_definition_event(
                AssetDefinitionEvent::MetadataInserted(MetadataChanged {
                    target: asset_definition_id,
                    key,
                    value,
                }),
            );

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
            let value = state_transaction
                .world
                .asset_definition_mut(&asset_definition_id)
                .and_then(|asset_definition| {
                    asset_definition
                        .metadata_mut()
                        .remove(self.key().as_ref())
                        .ok_or_else(|| FindError::MetadataKey(self.key().clone()))
                })?;

            state_transaction.world.emit_asset_definition_event(
                AssetDefinitionEvent::MetadataRemoved(MetadataChanged {
                    target: asset_definition_id,
                    key: self.key().clone(),
                    value,
                }),
            );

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

            let next_musubi_owner_generation = (source != destination)
                .then(|| {
                    let current_generation = match state_transaction
                        .world
                        .musubi_domain_ownership_generations()
                        .get(&object)
                        .copied()
                    {
                        None => 1,
                        Some(generation) if generation >= 2 => generation,
                        Some(_) => {
                            return Err(Error::InvariantViolation(
                                "Musubi domain ownership generation is noncanonical".into(),
                            ));
                        }
                    };
                    current_generation.checked_add(1).ok_or_else(|| {
                        Error::InvariantViolation(
                            "Musubi domain ownership generation overflow".into(),
                        )
                    })
                })
                .transpose()?;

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
            if let Some(next_generation) = next_musubi_owner_generation {
                state_transaction
                    .world
                    .musubi_domain_ownership_generations_mut()
                    .insert(object.clone(), next_generation);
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

    fn predicate_value_at_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
        if path.is_empty() {
            return None;
        }
        let mut current = value;
        for segment in path.split('.') {
            if segment.is_empty() {
                return None;
            }
            match current {
                Value::Object(map) => current = map.get(segment)?,
                _ => return None,
            }
        }
        Some(current)
    }

    fn predicate_value_equals_str(value: &Value, expected: &str) -> bool {
        matches!(value, Value::String(raw) if raw == expected)
    }

    fn predicate_values_contain_str(values: &[Value], expected: &str) -> bool {
        values
            .iter()
            .any(|value| matches!(value, Value::String(raw) if raw == expected))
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

    fn domain_json_value<'a>(cache: &'a mut Option<Value>, domain: &Domain) -> Option<&'a Value> {
        if cache.is_none() {
            *cache = norito::json::to_value(domain).ok();
        }
        cache.as_ref()
    }

    fn predicate_matches_domain(predicate: &PredicateJson, domain: &Domain) -> bool {
        let mut domain_json = None;

        for cond in &predicate.equals {
            let aliases = domain_alias_values(domain, &cond.field);
            if !aliases.is_empty() {
                if !aliases
                    .iter()
                    .any(|alias| predicate_value_equals_str(&cond.value, alias))
                {
                    return false;
                }
                continue;
            }
            let Some(value) = domain_json_value(&mut domain_json, domain) else {
                continue;
            };
            let Some(actual) = predicate_value_at_path(value, &cond.field) else {
                return false;
            };
            if actual != &cond.value {
                return false;
            }
        }

        for cond in &predicate.r#in {
            let aliases = domain_alias_values(domain, &cond.field);
            if !aliases.is_empty() {
                if !aliases
                    .iter()
                    .any(|alias| predicate_values_contain_str(&cond.values, alias))
                {
                    return false;
                }
                continue;
            }
            let Some(value) = domain_json_value(&mut domain_json, domain) else {
                continue;
            };
            let Some(actual) = predicate_value_at_path(value, &cond.field) else {
                return false;
            };
            if !cond.values.iter().any(|candidate| candidate == actual) {
                return false;
            }
        }

        for field in &predicate.exists {
            if !domain_alias_values(domain, field).is_empty() {
                continue;
            }
            let Some(value) = domain_json_value(&mut domain_json, domain) else {
                continue;
            };
            let Some(actual) = predicate_value_at_path(value, field) else {
                return false;
            };
            if actual.is_null() {
                return false;
            }
        }

        true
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
mod tests {
    include!("domain_restricted_asset_definition_tests.rs");

    use std::sync::Arc;

    use iroha_crypto::{
        Algorithm, Hash, KeyPair,
        blake2::{Blake2b512, digest::Digest as _},
    };
    use iroha_data_model::{
        ChainId, IntoKeyValue,
        account::{
            Account, AccountAddress, NewAccount, OpaqueAccountId,
            controller::{MultisigMember, MultisigPolicy},
            rekey::{AccountAlias, AccountRekeyRecord, AccountRekeyTransitionProvenance},
        },
        alias_setup::{
            AccountAliasName, AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1,
            AliasIntentV1, AliasLeaseAcquisitionV1, AliasQuoteGuardV1, ResolvedAccountAliasV1,
        },
        asset::{
            Asset, AssetDefinition, AssetDefinitionAlias, AssetDefinitionId, AssetId, Mintable,
            NewAssetDefinition, ResolvedAssetDefinitionAliasV1,
        },
        block::BlockHeader,
        events::data::space_directory::{
            SpaceDirectoryEvent, SpaceDirectoryManifestActivated, SpaceDirectoryManifestRevoked,
        },
        governance::types::{
            GovernanceFinalizationEvidence, ParliamentBodies, ParliamentBody, ParliamentRoster,
            ProposalKind, ValidationFeePayoutLifecycleProposal, ValidationFeePolicyProposal,
        },
        isi::{
            alias_setup::{CompareAndSetPrimaryAccountAlias, EnsureAlias, RebindAccountAlias},
            error::{InstructionExecutionError, InvalidParameterError, RepetitionError},
            governance::{CouncilDerivationKind, VotingMode},
        },
        metadata::Metadata,
        name::Name,
        nexus::{
            AssetPermissionManifest, DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, LaneCatalog,
            LaneConfig, LaneId, LaneVisibility, ManifestVersion, UniversalAccountId,
        },
        nft::{Nft, NftId},
        permission::Permission,
        prelude::Domain,
        privacy::{
            PrivacyNamespaceScopeV1, PrivacyNamespaceV1, PrivacyPoolIdV1, PrivacyPoolNamespaceV1,
            PrivacyProtocolIdV1,
        },
        role::{Role, RoleId},
        smart_contract::ContractAddress,
        sns::{NameControllerV1, NameRecordV1},
        validation_fee::{
            VALIDATION_FEE_DS_SCALE, VALIDATION_FEE_PLAIN_MAX_MEMBERS_V1,
            VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS, VALIDATION_FEE_POLICY_SCHEMA_VERSION,
            ValidationFeeChargingMode, ValidationFeePlainElectorateEligibilityRuleV1,
            ValidationFeePlainElectorateMemberV1, ValidationFeePlainElectorateRulesV1,
            ValidationFeePlainElectorateSnapshotV1, ValidationFeePolicyV1,
            ValidationFeeTreasuryPayoutBindingV1, ValidationFeeTreasuryPayoutRecipientV1,
        },
    };
    use iroha_executor_data_model::permission::account::{
        AccountAliasPermissionScope, CanManageAccountAlias, CanRegisterAccount,
    };
    use iroha_executor_data_model::permission::asset_definition::{
        AssetDefinitionAliasPermissionScope, CanManageAssetDefinitionAlias,
    };
    use iroha_primitives::{
        json::Json,
        numeric::{NumericSpec, Quantity},
    };
    use iroha_test_samples::{ALICE_ID, BOB_ID};
    use nonzero_ext::nonzero;

    use super::isi::upsert_account_rekey_record;
    use super::*;
    use crate::{
        kura::Kura,
        nexus::space_directory::{SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet},
        prelude::World,
        query::store::LiveQueryStore,
        smartcontracts::{ValidQuery, ValidSingularQuery},
        state::{
            GovernanceLockCustody, GovernanceLockRecord, GovernanceLocksForReferendum,
            GovernanceParliamentSnapshot, GovernancePipeline, GovernanceProposalRecord,
            GovernanceProposalStatus, GovernanceReferendumMode, GovernanceReferendumRecord,
            GovernanceReferendumStatus, GovernanceStageApprovals, State, WorldReadOnly,
        },
    };

    fn test_state() -> State {
        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        State::new_for_testing(World::default(), kura, query)
    }

    fn fixture_keypair(seed: u8, algorithm: Algorithm) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], algorithm)
            .expect("fixture seed must derive a valid keypair")
    }

    fn checked_keypair() -> KeyPair {
        KeyPair::try_random().expect("domain ISI fixture key generation should succeed")
    }

    fn checked_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
        KeyPair::try_random_with_algorithm(algorithm)
            .expect("domain ISI fixture key generation for requested algorithm should succeed")
    }

    fn install_orchard_pool_dependency_guard(
        state_transaction: &mut crate::state::StateTransaction<'_, '_>,
        asset_definition_id: AssetDefinitionId,
        reserve_account: AccountId,
    ) -> crate::privacy_state::PrivacyCommitmentKeyV1 {
        let namespace = PrivacyNamespaceV1::new(
            PrivacyProtocolIdV1::OrchardHalo2ActionsV1,
            PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
                pool_id: PrivacyPoolIdV1::new([0xD1; 32]),
            }),
        );
        let bootstrap = iroha_data_model::privacy::PrivacyOrchardPoolBootstrapV1::new(
            PrivacyPoolIdV1::new([0xD1; 32]),
            asset_definition_id,
            iroha_data_model::asset::AssetBalanceScope::Global,
            reserve_account,
        )
        .expect("canonical Orchard dependency-guard bootstrap");
        let pool_state = crate::privacy_state::PrivacyOrchardPoolStateV1::bootstrap(bootstrap)
            .expect("canonical Orchard dependency-guard state");
        let key = crate::privacy_state::PrivacyCommitmentKeyV1::orchard_pool_state(namespace)
            .expect("canonical Orchard dependency-guard key");
        let record = crate::privacy_state::PrivacyStateItemRecordV1::orchard_pool_state(pool_state)
            .expect("canonical Orchard dependency-guard record");
        domain_isi_exact_check!(bool => state_transaction .world .privacy_commitments .insert(key, record) .is_none());
        key
    }

    #[derive(Clone, Copy, Debug)]
    enum ValidationFeeProposalFixtureKind {
        Policy,
        PayoutLifecycle,
    }

    #[derive(Clone, Debug)]
    struct ValidationFeeUnregisterTargets {
        domain_id: DomainId,
        voting_asset_id: AssetDefinitionId,
        bond_escrow_account: AccountId,
        slash_receiver_account: AccountId,
    }

    fn fixture_account(seed: u8) -> AccountId {
        AccountId::new(
            fixture_keypair(seed, Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    }

    fn register_validation_fee_unregister_targets(
        authority: &AccountId,
        state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    ) -> ValidationFeeUnregisterTargets {
        let domain_id =
            DomainId::try_new("validation", "guard").expect("validation-fee guard domain");
        Register::domain(Domain::new(domain_id.clone()))
            .execute(authority, state_transaction)
            .expect("register validation-fee guard domain");
        if state_transaction.world.accounts.get(authority).is_none() {
            Register::account(NewAccount::new(authority.clone()))
                .execute(authority, state_transaction)
                .expect("register validation-fee proposal operator");
        }
        let active_domain_id =
            DomainId::try_new("active", "guard").expect("active governance guard domain");
        Register::domain(Domain::new(active_domain_id.clone()))
            .execute(authority, state_transaction)
            .expect("register active governance guard domain");
        let active_voting_asset_id = AssetDefinitionId::derive_from_components(
            active_domain_id,
            "replacement".parse().expect("replacement asset name"),
        );
        Register::asset_definition(AssetDefinition::numeric(
            active_voting_asset_id.clone(),
            "replacement".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        ))
        .execute(authority, state_transaction)
        .expect("register replacement governance voting asset");
        let voting_asset_id = AssetDefinitionId::derive_from_components(
            domain_id.clone(),
            "xor".parse().expect("asset name"),
        );
        Register::asset_definition(AssetDefinition::numeric(
            voting_asset_id.clone(),
            "xor".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        ))
        .execute(authority, state_transaction)
        .expect("register retained validation-fee voting asset");
        let bond_escrow_account = fixture_account(0x91);
        let slash_receiver_account = fixture_account(0x92);
        let active_bond_escrow_account = fixture_account(0xB1);
        let active_slash_receiver_account = fixture_account(0xB2);
        for account_id in [
            &bond_escrow_account,
            &slash_receiver_account,
            &active_bond_escrow_account,
            &active_slash_receiver_account,
        ] {
            Register::account(NewAccount::new(account_id.clone()))
                .execute(authority, state_transaction)
                .expect("register validation-fee custody account");
        }
        ValidationFeeUnregisterTargets {
            domain_id,
            voting_asset_id,
            bond_escrow_account,
            slash_receiver_account,
        }
    }

    fn validation_fee_unregister_rules(
        targets: &ValidationFeeUnregisterTargets,
    ) -> ValidationFeePlainElectorateRulesV1 {
        let rules = ValidationFeePlainElectorateRulesV1 {
            voting_asset_id: targets.voting_asset_id.clone(),
            bond_escrow_account: targets.bond_escrow_account.clone(),
            slash_receiver_account: targets.slash_receiver_account.clone(),
            ballot_amount: Quantity::from(150_u32),
            ballot_duration_blocks: 3_600,
            citizenship_amount: Quantity::from(10_000_u32),
            max_members: VALIDATION_FEE_PLAIN_MAX_MEMBERS_V1,
            conviction_step_blocks: 100,
            max_conviction: 6,
            min_turnout: 1,
            approval_threshold_numerator: 1,
            approval_threshold_denominator: 2,
            eligibility_rule: ValidationFeePlainElectorateEligibilityRuleV1::
                ProposalOperatorAtOrBeforeGateOthersAfterGate,
        };
        domain_isi_exact_check!(eq => rules.invariant_error(), None, "unregister guard rules must be structurally valid");
        rules
    }

    fn validation_fee_guard_sbd_asset_id() -> AssetDefinitionId {
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("sbd", "guard").expect("SBD guard domain"),
            "sbd".parse().expect("SBD asset name"),
        )
    }

    fn validation_fee_guard_network_id() -> iroha_data_model::NetworkId {
        "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .expect("canonical validation-fee guard network id")
    }

    fn validation_fee_guard_payout_binding(
        rules: &ValidationFeePlainElectorateRulesV1,
    ) -> ValidationFeeTreasuryPayoutBindingV1 {
        let controller = fixture_account(0xA0);
        let contract_address = ContractAddress::derive(
            &validation_fee_guard_network_id(),
            &controller,
            91,
            DataSpaceId::UNIVERSAL,
        )
        .expect("derive validation-fee payout contract address");
        let binding = ValidationFeeTreasuryPayoutBindingV1 {
            treasury_account_id: contract_address.subject_id(),
            contract_address,
            code_hash: [0xA5; 32],
            entrypoint: "autonomous_validation_fee_tick"
                .parse()
                .expect("payout entrypoint"),
            sbd_asset_id: validation_fee_guard_sbd_asset_id(),
            xor_asset_id: rules.voting_asset_id.clone(),
            pool_vault_account_id: fixture_account(0xA2),
            batch_sbd: iroha_data_model::validation_fee::validation_fee_payout_batch_sbd(),
            min_xor_out: iroha_data_model::validation_fee::validation_fee_payout_min_xor(),
            max_xor_out: iroha_data_model::validation_fee::validation_fee_payout_max_xor(),
            recipients: (0xA3..=0xA6)
                .map(|seed| ValidationFeeTreasuryPayoutRecipientV1 {
                    account_id: fixture_account(seed),
                    share: iroha_data_model::validation_fee::validation_fee_payout_recipient_share(
                    ),
                })
                .collect(),
        };
        domain_isi_exact_check!(eq => binding.invariant_error(), None, "unregister guard payout binding must be structurally valid");
        binding
    }

    fn validation_fee_unregister_proposal_kind(
        fixture_kind: ValidationFeeProposalFixtureKind,
        rules: &ValidationFeePlainElectorateRulesV1,
    ) -> ProposalKind {
        match fixture_kind {
            ValidationFeeProposalFixtureKind::Policy => {
                let policy = ValidationFeePolicyV1 {
                    schema_version: VALIDATION_FEE_POLICY_SCHEMA_VERSION,
                    network_id: validation_fee_guard_network_id(),
                    policy_version: 1,
                    previous_policy_hash: None,
                    ds_asset_id: validation_fee_guard_sbd_asset_id(),
                    ds_scale: VALIDATION_FEE_DS_SCALE,
                    fee: Quantity::zero(),
                    treasury_account_id: fixture_account(0xA7),
                    charging_mode: ValidationFeeChargingMode::Disabled,
                    effective_from_height: VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS + 3_601,
                    expires_after_height: None,
                    exemption_classes: Vec::new(),
                    treasury_payout_binding: None,
                };
                domain_isi_exact_check!(eq => policy.policy_invariant_error(), None, "unregister guard policy must be structurally valid");
                ProposalKind::ValidationFeePolicy(ValidationFeePolicyProposal {
                    policy,
                    payout_lifecycle_proposal_id: None,
                    plain_electorate_rules: rules.clone(),
                })
            }
            ValidationFeeProposalFixtureKind::PayoutLifecycle => {
                ProposalKind::ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal {
                    payout_binding: validation_fee_guard_payout_binding(rules),
                    plain_electorate_rules: rules.clone(),
                })
            }
        }
    }

    const VALIDATION_FEE_PARLIAMENT_BODIES: [ParliamentBody; 7] = [
        ParliamentBody::RulesCommittee,
        ParliamentBody::AgendaCouncil,
        ParliamentBody::InterestPanel,
        ParliamentBody::ReviewPanel,
        ParliamentBody::PolicyJury,
        ParliamentBody::OversightCommittee,
        ParliamentBody::FmaCommittee,
    ];

    fn validation_fee_unregister_parliament_snapshot() -> GovernanceParliamentSnapshot {
        let rosters = VALIDATION_FEE_PARLIAMENT_BODIES
            .into_iter()
            .map(|body| {
                (
                    body,
                    ParliamentRoster {
                        body,
                        epoch: 1,
                        members: vec![(*ALICE_ID).clone()],
                        alternates: Vec::new(),
                        candidate_count: 1,
                        derived_by: CouncilDerivationKind::Manual,
                    },
                )
            })
            .collect();
        let bodies = ParliamentBodies {
            selection_epoch: 1,
            rosters,
        };
        let encoded = norito::to_bytes(&bodies).expect("encode unregister guard Parliament bodies");
        let digest = Blake2b512::digest(encoded);
        let mut roster_root = [0_u8; 32];
        roster_root.copy_from_slice(&digest[..32]);
        GovernanceParliamentSnapshot {
            selection_epoch: 1,
            beacon: [0x55; 32],
            roster_root,
            bodies,
        }
    }

    fn insert_validation_fee_unregister_proposal(
        state_transaction: &mut crate::state::StateTransaction<'_, '_>,
        fixture_kind: ValidationFeeProposalFixtureKind,
        status: GovernanceProposalStatus,
        rules: &ValidationFeePlainElectorateRulesV1,
    ) -> [u8; 32] {
        let kind = validation_fee_unregister_proposal_kind(fixture_kind, rules);
        let proposal_id = kind.fingerprint();
        let referendum_status = match status {
            GovernanceProposalStatus::Proposed => GovernanceReferendumStatus::Proposed,
            GovernanceProposalStatus::Approved => GovernanceReferendumStatus::Closed,
            GovernanceProposalStatus::Rejected
            | GovernanceProposalStatus::Enacted
            | GovernanceProposalStatus::Superseded => {
                panic!("unregister guard fixture only supports retained proposal statuses")
            }
        };
        let finalization_evidence = (status == GovernanceProposalStatus::Approved).then_some(
            GovernanceFinalizationEvidence {
                proposal_id,
                referendum_id: proposal_id,
                finalized_at_height: 3_601,
                mode: VotingMode::Plain,
                approve: 1,
                reject: 0,
                abstain: 0,
                min_turnout: rules.min_turnout,
                approval_threshold_numerator: rules.approval_threshold_numerator,
                approval_threshold_denominator: rules.approval_threshold_denominator,
                approved: true,
            },
        );
        state_transaction.world.put_governance_proposal(
            proposal_id,
            GovernanceProposalRecord {
                proposer: (*ALICE_ID).clone(),
                kind,
                created_height: 1,
                status,
                pipeline: GovernancePipeline::default(),
                parliament_snapshot: Some(validation_fee_unregister_parliament_snapshot()),
                finalization_evidence,
                enacted_at_height: None,
            },
        );
        let referendum_id = hex::encode(proposal_id);
        state_transaction.world.governance_referenda.insert(
            referendum_id.clone(),
            GovernanceReferendumRecord {
                h_start: 2,
                h_end: 3_601,
                status: referendum_status,
                mode: GovernanceReferendumMode::Plain,
            },
        );
        if status == GovernanceProposalStatus::Approved {
            let electorate = ValidationFeePlainElectorateSnapshotV1::from_canonical_members(
                proposal_id,
                (*ALICE_ID).clone(),
                2,
                1,
                vec![ValidationFeePlainElectorateMemberV1 {
                    account_id: (*ALICE_ID).clone(),
                    bonded_height: 1,
                    bonded_amount: rules.citizenship_amount.clone(),
                }],
            )
            .expect("build unregister guard frozen electorate");
            domain_isi_exact_check!(eq => electorate.context_error(proposal_id, &ALICE_ID, rules), None, "unregister guard electorate must be valid for its proposal");
            let mut approvals = GovernanceStageApprovals::default();
            for body in VALIDATION_FEE_PARLIAMENT_BODIES {
                approvals
                    .ensure_stage(body, 1, 1, 10_000)
                    .record((*ALICE_ID).clone());
            }
            approvals.approval_gate_height = Some(1);
            approvals.validation_fee_plain_electorate_snapshot = Some(electorate);
            state_transaction
                .world
                .governance_stage_approvals
                .insert(referendum_id, approvals);
        }
        proposal_id
    }

    fn drift_validation_fee_governance_config(
        state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    ) {
        state_transaction.gov.voting_asset_id = AssetDefinitionId::derive_from_components(
            DomainId::try_new("active", "guard").expect("active guard domain"),
            "replacement".parse().expect("replacement asset name"),
        );
        state_transaction.gov.bond_escrow_account = fixture_account(0xB1);
        state_transaction.gov.slash_receiver_account = fixture_account(0xB2);
    }

    fn assert_validation_fee_governance_config_drift(
        state_transaction: &crate::state::StateTransaction<'_, '_>,
        rules: &ValidationFeePlainElectorateRulesV1,
    ) {
        assert_ne!(state_transaction.gov.voting_asset_id, rules.voting_asset_id);
        domain_isi_exact_check!(ne => state_transaction.gov.bond_escrow_account, rules.bond_escrow_account);
        domain_isi_exact_check!(ne => state_transaction.gov.slash_receiver_account, rules.slash_receiver_account);
    }

    fn instruction_error_contains(error: &InstructionExecutionError, expected: &str) -> bool {
        match error {
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                message,
            )) => message.contains(expected),
            InstructionExecutionError::InvariantViolation(message) => message.contains(expected),
            _ => false,
        }
    }

    core_domain_logical_case!(#[test] sync core_domain_case_0001, "checked_keypair_helpers_preserve_requested_algorithms", "domain.rs", 1, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "fa41a3e2faac89b524b1d4b48a9baba7aab5783ee0cb013f6f06f08b097db8ff", "a2686423a4d6c093108a37153f05a62a4221c9f7a52a1ca9341b8bab06c98e42", 2 => { assert_eq!(checked_keypair().algorithm(), Algorithm::default()); for algorithm in [Algorithm::Secp256k1, Algorithm::BlsNormal] { domain_isi_exact_check!(eq => checked_keypair_with_algorithm(algorithm).algorithm(), algorithm); } });

    fn seed_domain(state: &mut State, domain_id: &DomainId, owner: &AccountId) {
        let domain = Domain {
            id: domain_id.clone(),
            logo: None,
            metadata: Metadata::default(),
            owned_by: owner.clone(),
        };
        state.world.domains.insert(domain_id.clone(), domain);
        let mut domains = state
            .world
            .domains_by_owner
            .view()
            .get(owner)
            .cloned()
            .unwrap_or_default();
        domains.insert(domain_id.clone());
        state.world.domains_by_owner.insert(owner.clone(), domains);
    }

    fn seed_account(state: &mut State, account_id: &AccountId, domain_id: &DomainId) {
        let account = Account {
            id: account_id.clone(),
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let _ = domain_id;
        let (account_id, account_value) = account.into_key_value();
        state.world.accounts.insert(account_id, account_value);
    }

    fn test_state_with_authority(authority: &AccountId) -> State {
        let mut state = test_state();
        let domain_id = DomainId::try_new("authority", "universal").expect("domain id");
        seed_domain(&mut state, &domain_id, authority);
        seed_account(&mut state, authority, &domain_id);
        state
    }

    core_domain_logical_case!(#[test] sync core_domain_case_0002, "unregister_account_rejects_governed_orchard_reserve_dependency_atomically", "domain.rs", 2, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "30ca8c1b69bdf1736c9f64c841a3ee7d03b9ca86cc9246e5c113f0b9cbde2aae", "b19100fcc866ff93742f21c10141b60b7072483c80634d1951f0c64fd95ed23e", 3 => { let authority = (*ALICE_ID).clone(); let mut state = test_state_with_authority(&authority); let domain_id = DomainId::try_new("orchard_account", "guard").expect("Orchard guard domain"); seed_domain(&mut state, &domain_id, &authority); let reserve_account = AccountId::new(checked_keypair().public_key().clone()); let asset_definition_id = AssetDefinitionId::derive_from_components( domain_id, "coin".parse().expect("asset name"), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut transaction = block.transaction(); Register::account(NewAccount::new(reserve_account.clone())) .execute(&authority, &mut transaction) .expect("register Orchard reserve account"); Register::asset_definition(AssetDefinition::numeric( asset_definition_id.clone(), "coin".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, )) .execute(&authority, &mut transaction) .expect("register Orchard backing definition"); let state_key = install_orchard_pool_dependency_guard( &mut transaction, asset_definition_id, reserve_account.clone(), ); let error = Unregister::account(reserve_account.clone()) .execute(&authority, &mut transaction) .expect_err("governed Orchard reserve account must remain registered"); domain_isi_exact_check!(bool => error .to_string() .contains("reserve account for governed Orchard pool"), "{error}"); assert!(transaction.world.accounts.get(&reserve_account).is_some()); domain_isi_exact_check!(bool => transaction .world .privacy_commitments .get(&state_key) .is_some()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0003, "unregister_asset_definition_rejects_governed_orchard_dependency_atomically", "domain.rs", 3, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "1a77cdc7216bf04b2e8ec3b69855306293968c78dce95114b2bbe6c68bf0653f", "75211964d53303c53b3521c877c39ef021995aaad707484396b31416c19ba591", 3 => { let authority = (*ALICE_ID).clone(); let mut state = test_state_with_authority(&authority); let domain_id = DomainId::try_new("orchard_asset", "guard").expect("Orchard guard domain"); seed_domain(&mut state, &domain_id, &authority); let reserve_account = AccountId::new(checked_keypair().public_key().clone()); let asset_definition_id = AssetDefinitionId::derive_from_components( domain_id, "coin".parse().expect("asset name"), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut transaction = block.transaction(); Register::account(NewAccount::new(reserve_account.clone())) .execute(&authority, &mut transaction) .expect("register Orchard reserve account"); Register::asset_definition(AssetDefinition::numeric( asset_definition_id.clone(), "coin".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, )) .execute(&authority, &mut transaction) .expect("register Orchard backing definition"); let state_key = install_orchard_pool_dependency_guard( &mut transaction, asset_definition_id.clone(), reserve_account, ); let error = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut transaction) .expect_err("governed Orchard backing definition must remain registered"); domain_isi_exact_check!(bool => error.to_string().contains("backs governed Orchard pool"), "{error}"); domain_isi_exact_check!(bool => transaction .world .asset_definitions .get(&asset_definition_id) .is_some()); domain_isi_exact_check!(bool => transaction .world .privacy_commitments .get(&state_key) .is_some()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0004, "unregister_domain_rejects_governed_orchard_asset_cascade_before_mutation", "domain.rs", 4, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "63068adab7d76ba4999f98c96c42d97c9123c129443038e0acc9552169cc27d0", "b9d677d5aa62858163ce4dcdcbf9af717c7ab359dc72615564958adefe04e2f8", 5 => { let authority = (*ALICE_ID).clone(); let mut state = test_state_with_authority(&authority); let domain_id = DomainId::try_new("orchard_domain", "guard").expect("Orchard guard domain"); seed_domain(&mut state, &domain_id, &authority); let reserve_account = AccountId::new(checked_keypair().public_key().clone()); let asset_definition_id = AssetDefinitionId::derive_from_components( domain_id.clone(), "coin".parse().expect("asset name"), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut transaction = block.transaction(); Register::account(NewAccount::new(reserve_account.clone())) .execute(&authority, &mut transaction) .expect("register Orchard reserve account"); Register::asset_definition(AssetDefinition::numeric( asset_definition_id.clone(), "coin".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, )) .execute(&authority, &mut transaction) .expect("register Orchard backing definition"); let state_key = install_orchard_pool_dependency_guard( &mut transaction, asset_definition_id.clone(), reserve_account.clone(), ); let error = Unregister::domain(domain_id.clone()) .execute(&authority, &mut transaction) .expect_err("domain cascade must retain governed Orchard backing definition"); domain_isi_exact_check!(bool => error.to_string().contains("backs governed Orchard pool"), "{error}"); assert!(transaction.world.domains.get(&domain_id).is_some()); domain_isi_exact_check!(bool => transaction .world .asset_definitions .get(&asset_definition_id) .is_some()); assert!(transaction.world.accounts.get(&reserve_account).is_some()); domain_isi_exact_check!(bool => transaction .world .privacy_commitments .get(&state_key) .is_some()); });

    #[test]
    fn domain_controller_capabilities_check_multisig_members_with_checked_algorithm_access() {
        let allowed = [Algorithm::Ed25519];
        let allowed_curve_ids =
            iroha_config::parameters::defaults::crypto::derive_curve_ids_from_algorithms(&allowed);
        let ed25519 = fixture_keypair(0x51, Algorithm::Ed25519);
        let secp256k1 = fixture_keypair(0x52, Algorithm::Secp256k1);

        let allowed_policy = MultisigPolicy::new(
            1,
            vec![MultisigMember::new(ed25519.public_key().clone(), 1).expect("member")],
        )
        .expect("policy");
        super::isi::ensure_controller_capabilities(
            &AccountController::Multisig(allowed_policy),
            &allowed,
            &allowed_curve_ids,
        )
        .expect("Ed25519 multisig member should be accepted");

        let disallowed_policy = MultisigPolicy::new(
            1,
            vec![MultisigMember::new(secp256k1.public_key().clone(), 1).expect("member")],
        )
        .expect("policy");
        let err = super::isi::ensure_controller_capabilities(
            &AccountController::Multisig(disallowed_policy),
            &allowed,
            &allowed_curve_ids,
        )
        .expect_err("Secp256k1 multisig member should be rejected");

        domain_isi_exact_check!(bool => matches!( err, InstructionExecutionError::InvariantViolation(_) ));
    }

    #[test]
    fn fixture_keypair_uses_checked_seed_derivation() {
        domain_isi_exact_check!(eq => fixture_keypair(0x53, Algorithm::Ed25519).algorithm(), Algorithm::Ed25519);
        domain_isi_exact_check!(bool => KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(), "checked Ed25519 seed derivation must reject weak all-zero fixture seeds");
    }

    core_domain_logical_case!(#[test] sync core_domain_case_0005, "find_domain_by_id_returns_registered_domain", "domain.rs", 7, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "108f7ecfd9718aa3468abd523f5ae49550c63ca14d57a368d26c5e6d5c953915", "0d243d4fe3c58d9ab053d881a152e22266c317ec801a46b1286643c668fcbb2f", 2 => { let mut state = test_state(); let domain_id = DomainId::try_new("banka", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &ALICE_ID); let view = state.view(); let domain = FindDomainById::new(domain_id.clone()) .execute(&view) .unwrap(); assert_eq!(domain.id(), &domain_id); assert_eq!(domain.owned_by(), &*ALICE_ID); });

    core_domain_logical_case!(#[test] sync core_domain_case_0006, "find_domains_by_account_id_returns_owned_domains_only", "domain.rs", 8, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "1301644ed77553fe846d56cf06969efcfa4ed322dfa833858e793c10e1fe2574", "c7c23d32d929d7d81b46c61e5bdf21f20fceb0eb7042683a69d2a89015e2b1f2", 1 => { use std::collections::BTreeSet; let mut state = test_state(); let owner_domain = DomainId::try_new("owner", "universal").expect("domain id"); let alice_owned = DomainId::try_new("banka", "universal").expect("domain id"); let bob_owned = DomainId::try_new("bankb", "universal").expect("domain id"); let bob_id = AccountId::new(checked_keypair().public_key().clone()); seed_domain(&mut state, &owner_domain, &ALICE_ID); seed_account(&mut state, &ALICE_ID, &owner_domain); seed_account(&mut state, &bob_id, &owner_domain); seed_domain(&mut state, &alice_owned, &ALICE_ID); seed_domain(&mut state, &bob_owned, &bob_id); let view = state.view(); let domains: Vec<_> = FindDomainsByAccountId::new(ALICE_ID.clone()) .execute(CompoundPredicate::PASS, &view) .unwrap() .map(|domain| domain.id().clone()) .collect(); domain_isi_exact_check!(eq => domains.into_iter().collect::<BTreeSet<_>>(), BTreeSet::from([owner_domain, alice_owned])); });

    core_domain_logical_case!(#[test] sync core_domain_case_0007, "find_domains_filters_owner_with_owner_index", "domain.rs", 9, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "f11d90930fc8fff7d38ab661fcb383766dd08f50a499bb06ea24d6c8ace5b214", "67a0101c052a8239284ed3b4a10f9d42f02020b38b461d45aeffcd7eabb381f5", 2 => { use std::collections::BTreeSet; let mut state = test_state(); let alice_owned = DomainId::try_new("banka", "universal").expect("domain id"); let alice_owned_two = DomainId::try_new("cards", "universal").expect("domain id"); let bob_owned = DomainId::try_new("bankb", "universal").expect("domain id"); let bob_id = AccountId::new(checked_keypair().public_key().clone()); seed_domain(&mut state, &alice_owned, &ALICE_ID); seed_domain(&mut state, &alice_owned_two, &ALICE_ID); seed_domain(&mut state, &bob_owned, &bob_id); let view = state.view(); domain_isi_exact_check!(eq => view.world() .domains_owned_by_iter(&ALICE_ID) .map(|domain| domain.id().clone()) .collect::<BTreeSet<_>>(), BTreeSet::from([alice_owned.clone(), alice_owned_two.clone()]), "fixture should populate the owner index used by the query planner",); let predicate = CompoundPredicate::<Domain>::build(|p| p.equals("owned_by", ALICE_ID.to_string())); let domains: Vec<_> = FindDomains .execute(predicate, &view) .unwrap() .map(|domain| domain.id().clone()) .collect(); domain_isi_exact_check!(eq => domains.into_iter().collect::<BTreeSet<_>>(), BTreeSet::from([alice_owned, alice_owned_two])); });

    core_domain_logical_case!(#[test] sync core_domain_case_0008, "domain_owner_index_tracks_insert_transfer_and_remove", "domain.rs", 10, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "def206ebd088c6bfbd64ea1ceb6b74f7adb6ebb25f3d7d545295e56594bfd6d1", "e3f6dd7b29a603ee532f4e3c8785983c61aa5d06aed57384c732c31180976168", 4 => { let state = test_state(); let owner = (*ALICE_ID).clone(); let new_owner = AccountId::new(checked_keypair().public_key().clone()); let domain_id = DomainId::try_new("indexed", "universal").expect("domain id"); let domain = Domain { id: domain_id.clone(), logo: None, metadata: Metadata::default(), owned_by: owner.clone(), }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world.insert_domain_entry(domain_id.clone(), domain); let owned = tx .world .domains_owned_by_iter(&owner) .map(|domain| domain.id().clone()) .collect::<Vec<_>>(); assert_eq!(owned, vec![domain_id.clone()]); { let domain = tx.world.domain_mut(&domain_id).expect("domain exists"); domain.set_owned_by(new_owner.clone()); } tx.world .replace_domain_owner_index(&domain_id, &owner, &new_owner); domain_isi_exact_check!(bool => tx.world.domains_owned_by_iter(&owner).next().is_none(), "owner index should remove transferred domain from previous owner",); let owned_by_new_owner = tx .world .domains_owned_by_iter(&new_owner) .map(|domain| domain.id().clone()) .collect::<Vec<_>>(); assert_eq!(owned_by_new_owner, vec![domain_id.clone()]); tx.world.remove_domain_entry(&domain_id); domain_isi_exact_check!(bool => tx.world.domains_owned_by_iter(&new_owner).next().is_none(), "owner index should remove unregistered domain",); });

    fn alias_domain(domain: &DomainId) -> AccountAliasDomain {
        AccountAliasDomain::new(domain.name().clone())
    }

    fn alias_in_domain(domain: &DomainId, label: Name) -> AccountAlias {
        AccountAlias::new(label, Some(alias_domain(domain)), DataSpaceId::UNIVERSAL)
    }

    fn alias_in_dataspace_domain(
        domain: &DomainId,
        dataspace: DataSpaceId,
        label: Name,
    ) -> AccountAlias {
        AccountAlias::new_in_dataspace(label, Some(alias_domain(domain)), dataspace)
    }

    fn resolved_account_alias(
        tx: &StateTransaction<'_, '_>,
        alias: &AccountAlias,
    ) -> ResolvedAccountAliasV1 {
        let literal = alias
            .to_literal(&tx.nexus.dataspace_catalog)
            .expect("test alias must resolve through the live catalog");
        ResolvedAccountAliasV1::new(
            literal
                .parse::<AccountAliasName>()
                .expect("test alias literal must be canonical"),
            alias.dataspace,
        )
    }

    fn repair_only_quote_guard() -> AliasQuoteGuardV1 {
        AliasQuoteGuardV1 {
            expected_policy_version: 0,
            expected_payment_asset: AssetDefinitionId::derive_from_components(
                DomainId::try_new("assets", "universal").expect("fixture asset domain"),
                "xor".parse().expect("fixture asset name"),
            ),
            max_amount: Quantity::zero(),
            valid_until_ms: 0,
        }
    }

    /// Test adapter for exercising declarative setup repair against pre-seeded leases.
    struct EnsureTestAccountAliasBinding {
        account: AccountId,
        alias: Option<AccountAlias>,
        lease_expiry_ms: Option<u64>,
    }

    impl EnsureTestAccountAliasBinding {
        fn bind(account: AccountId, alias: AccountAlias, lease_expiry_ms: Option<u64>) -> Self {
            Self {
                account,
                alias: Some(alias),
                lease_expiry_ms,
            }
        }

        fn clear(account: AccountId) -> Self {
            Self {
                account,
                alias: None,
                lease_expiry_ms: None,
            }
        }
    }

    impl Execute for EnsureTestAccountAliasBinding {
        fn execute(
            self,
            authority: &AccountId,
            tx: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if self.lease_expiry_ms.is_some() {
                return Err(InstructionExecutionError::InvalidParameter(
                    InvalidParameterError::SmartContract(
                        "alias setup never accepts lease expiry; use RenewAliasLease".into(),
                    ),
                )
                .into());
            }
            let alias = self.alias.ok_or_else(|| {
                InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                    "broad alias clearing was removed; use explicit lifecycle CAS operations"
                        .into(),
                ))
            })?;
            let resolved = resolved_account_alias(tx, &alias);
            EnsureAlias::new(
                AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
                    alias: resolved,
                    target_account: self.account,
                    provision: AccountProvisionV1::Existing,
                    role: AccountAliasRoleV1::Additional,
                }),
                AliasLeaseAcquisitionV1::new(1, None),
                repair_only_quote_guard(),
            )
            .execute(authority, tx)
        }
    }

    /// Test adapter for exercising explicit primary-alias compare-and-set semantics.
    struct CasTestPrimaryAccountAlias {
        account: AccountId,
        alias: Option<AccountAlias>,
        lease_expiry_ms: Option<u64>,
    }

    impl CasTestPrimaryAccountAlias {
        fn bind(account: AccountId, alias: AccountAlias, lease_expiry_ms: Option<u64>) -> Self {
            Self {
                account,
                alias: Some(alias),
                lease_expiry_ms,
            }
        }

        fn clear(account: AccountId) -> Self {
            Self {
                account,
                alias: None,
                lease_expiry_ms: None,
            }
        }
    }

    impl Execute for CasTestPrimaryAccountAlias {
        fn execute(
            self,
            authority: &AccountId,
            tx: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if self.lease_expiry_ms.is_some() {
                return Err(InstructionExecutionError::InvalidParameter(
                    InvalidParameterError::SmartContract(
                        "primary-alias CAS never accepts lease expiry; use RenewAliasLease".into(),
                    ),
                )
                .into());
            }
            let current = tx.world.account(&self.account)?.label().cloned();
            if let Some(alias) = current.as_ref() {
                seed_account_alias_lease_record(tx, &self.account, alias);
            }
            let expected = current
                .as_ref()
                .map(|alias| resolved_account_alias(tx, alias));
            let new_alias = self
                .alias
                .as_ref()
                .map(|alias| resolved_account_alias(tx, alias));

            if let Some(alias) = self.alias
                && current.as_ref() != Some(&alias)
            {
                EnsureTestAccountAliasBinding::bind(self.account.clone(), alias, None)
                    .execute(authority, tx)?;
            }

            CompareAndSetPrimaryAccountAlias::new(self.account, expected, new_alias)
                .execute(authority, tx)
        }
    }

    fn install_retail_dataspace_catalog(
        tx: &mut StateTransaction<'_, '_>,
    ) -> (DataSpaceId, DataSpaceId) {
        let paynet = DataSpaceId::new(12);
        let cbuae = DataSpaceId::new(13);
        let catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: paynet,
                alias: "paynet".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
            DataSpaceMetadata {
                id: cbuae,
                alias: "cbuae".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("retail dataspace catalog");
        tx.nexus.dataspace_catalog = catalog.clone();
        tx.world.dataspace_catalog = catalog;
        (paynet, cbuae)
    }

    fn install_dataspace_catalog_with_lane(
        tx: &mut StateTransaction<'_, '_>,
        dataspace: DataSpaceId,
        alias: &str,
        visibility: LaneVisibility,
    ) {
        let catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: dataspace,
                alias: alias.to_owned(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("dataspace catalog");
        tx.nexus.dataspace_catalog = catalog.clone();
        tx.world.dataspace_catalog = catalog;
        tx.nexus.lane_catalog = LaneCatalog::new(
            nonzero!(2_u32),
            vec![
                LaneConfig::default(),
                LaneConfig {
                    id: LaneId::new(1),
                    dataspace_id: dataspace,
                    alias: alias.to_owned(),
                    visibility,
                    ..LaneConfig::default()
                },
            ],
        )
        .expect("lane catalog");
    }

    fn seed_account_alias_manage_permissions(
        tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        alias: &AccountAlias,
    ) {
        if tx.world.account(authority).is_err() {
            let account = Account {
                id: authority.clone(),
                metadata: Metadata::default(),
                label: None,
                uaid: None,
                opaque_ids: Vec::new(),
            };
            let (account_id, account_value) = account.into_key_value();
            tx.world.accounts.insert(account_id, account_value);
        }
        tx.world.add_account_permission(
            authority,
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Dataspace(alias.dataspace),
            }),
        );
        if let Some(domain_id) = alias
            .domain_id(&tx.nexus.dataspace_catalog)
            .expect("alias domain id")
        {
            tx.world.add_account_permission(
                authority,
                Permission::from(CanManageAccountAlias {
                    scope: AccountAliasPermissionScope::Domain(domain_id),
                }),
            );
        }
    }

    fn seed_contract_alias_manage_permissions(
        tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        alias: &ContractAlias,
    ) {
        let (label, domain, dataspace) = super::isi::resolve_contract_alias_components(tx, alias)
            .expect("contract alias components");
        seed_contract_alias_manage_permissions_in_dataspace(
            tx, authority, label, domain, dataspace,
        );
    }

    fn seed_contract_alias_manage_permissions_in_dataspace(
        tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        label: Name,
        domain: Option<AccountAliasDomain>,
        dataspace: DataSpaceId,
    ) {
        seed_account_alias_manage_permissions(
            tx,
            authority,
            &AccountAlias::new_in_dataspace(label, domain, dataspace),
        );
    }

    fn retail_account_aliases(paynet: DataSpaceId, cbuae: DataSpaceId) -> Vec<AccountAlias> {
        let hbl = DomainId::try_new("hbl", "paynet").expect("hbl domain");
        let ubl = DomainId::try_new("ubl", "paynet").expect("ubl domain");
        vec![
            AccountAlias::domainless("retailpaynet".parse::<Name>().expect("label"), paynet),
            alias_in_dataspace_domain(&hbl, paynet, "retailhbl".parse::<Name>().expect("label")),
            alias_in_dataspace_domain(&ubl, paynet, "retailubl".parse::<Name>().expect("label")),
            AccountAlias::domainless("retailcbuae".parse::<Name>().expect("label"), cbuae),
        ]
    }

    fn seed_account_alias_lease(
        tx: &mut StateTransaction<'_, '_>,
        owner: &AccountId,
        alias: &AccountAlias,
    ) {
        seed_account_alias_lease_record(tx, owner, alias);
        if tx.world.account(owner).is_err() {
            let account = Account {
                id: owner.clone(),
                metadata: Metadata::default(),
                label: None,
                uaid: None,
                opaque_ids: Vec::new(),
            };
            let (account_id, account_value) = account.into_key_value();
            tx.world.accounts.insert(account_id, account_value);
        }
        tx.world.add_account_permission(
            owner,
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Dataspace(alias.dataspace),
            }),
        );
        if let Some(domain_id) = alias
            .domain_id(&tx.nexus.dataspace_catalog)
            .expect("domain id")
        {
            tx.world.add_account_permission(
                owner,
                Permission::from(CanManageAccountAlias {
                    scope: AccountAliasPermissionScope::Domain(domain_id),
                }),
            );
        }
    }

    fn seed_account_alias_lease_record(
        tx: &mut StateTransaction<'_, '_>,
        owner: &AccountId,
        alias: &AccountAlias,
    ) {
        let dataspace_name = tx
            .nexus
            .dataspace_catalog
            .by_id(alias.dataspace)
            .expect("fixture alias dataspace must be catalogued")
            .alias
            .clone();
        let dataspace_selector =
            crate::sns::selector_for_dataspace_alias(&dataspace_name).expect("dataspace selector");
        let dataspace_key = crate::sns::record_storage_key(&dataspace_selector);
        if tx.world.smart_contract_state.get(&dataspace_key).is_none() {
            let address = AccountAddress::from_account_id(owner).expect("account address");
            let mut metadata = Metadata::default();
            metadata.insert(
                crate::sns::SNS_DATASPACE_ID_METADATA_KEY
                    .parse()
                    .expect("static dataspace metadata key"),
                Json::new(alias.dataspace.as_u64()),
            );
            let record = NameRecordV1::new(
                dataspace_selector,
                owner.clone(),
                vec![NameControllerV1::account(&address)],
                0,
                0,
                u64::MAX,
                u64::MAX,
                u64::MAX,
                metadata,
            );
            tx.world
                .smart_contract_state
                .insert(dataspace_key, norito::codec::Encode::encode(&record));
        }

        if let Some(domain_id) = alias
            .domain_id(&tx.nexus.dataspace_catalog)
            .expect("fixture alias domain")
        {
            let domain_owner = tx
                .world
                .domains
                .get(&domain_id)
                .map(|domain| domain.owned_by().clone())
                .unwrap_or_else(|| owner.clone());
            if tx.world.domains.get(&domain_id).is_none() {
                let domain = Domain::new(domain_id.clone()).build(&domain_owner);
                tx.world.insert_domain_entry(domain_id.clone(), domain);
                tx.world.track_domain_owner(&domain_id, &domain_owner);
            }
            let selector =
                crate::sns::selector_for_domain(&domain_id).expect("SNS domain selector");
            let storage_key = crate::sns::record_storage_key(&selector);
            if tx.world.smart_contract_state.get(&storage_key).is_none() {
                let address =
                    AccountAddress::from_account_id(&domain_owner).expect("domain owner address");
                let record = NameRecordV1::new(
                    selector,
                    domain_owner,
                    vec![NameControllerV1::account(&address)],
                    0,
                    0,
                    u64::MAX,
                    u64::MAX,
                    u64::MAX,
                    Metadata::default(),
                );
                tx.world
                    .smart_contract_state
                    .insert(storage_key, norito::codec::Encode::encode(&record));
            }
        }

        let selector = crate::sns::selector_for_account_alias(alias, &tx.nexus.dataspace_catalog)
            .expect("selector");
        let address = AccountAddress::from_account_id(owner).expect("account address");
        let record = NameRecordV1::new(
            selector.clone(),
            owner.clone(),
            vec![NameControllerV1::account(&address)],
            0,
            0,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            Metadata::default(),
        );
        tx.world.smart_contract_state.insert(
            crate::sns::record_storage_key(&selector),
            norito::codec::Encode::encode(&record),
        );
    }

    fn seed_expired_account_alias_lease_record(
        tx: &mut StateTransaction<'_, '_>,
        owner: &AccountId,
        alias: &AccountAlias,
    ) {
        // Seed the active parent dataspace/domain records first, then replace only
        // the account-alias leaf with an expired lifecycle fixture.
        seed_account_alias_lease_record(tx, owner, alias);
        let selector = crate::sns::selector_for_account_alias(alias, &tx.nexus.dataspace_catalog)
            .expect("selector");
        let address = AccountAddress::from_account_id(owner).expect("account address");
        let record = NameRecordV1::new(
            selector.clone(),
            owner.clone(),
            vec![NameControllerV1::account(&address)],
            0,
            0,
            1,
            2,
            3,
            Metadata::default(),
        );
        tx.world.smart_contract_state.insert(
            crate::sns::record_storage_key(&selector),
            norito::codec::Encode::encode(&record),
        );
    }

    fn seed_dataspace_alias_lease(
        tx: &mut StateTransaction<'_, '_>,
        owner: &AccountId,
        alias: &str,
    ) {
        let selector = crate::sns::selector_for_dataspace_alias(alias).expect("selector");
        let address = AccountAddress::from_account_id(owner).expect("account address");
        let record = NameRecordV1::new(
            selector.clone(),
            owner.clone(),
            vec![NameControllerV1::account(&address)],
            0,
            0,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            Metadata::default(),
        );
        tx.world.smart_contract_state.insert(
            crate::sns::record_storage_key(&selector),
            norito::codec::Encode::encode(&record),
        );
    }

    fn seed_domainful_alias_manage_permissions(
        tx: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        domain: &DomainId,
    ) {
        tx.world.add_account_permission(
            authority,
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Domain(domain.clone()),
            }),
        );
        tx.world.add_account_permission(
            authority,
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL),
            }),
        );
    }

    fn seed_manifest_record<F>(
        world: &mut World,
        uaid: UniversalAccountId,
        dataspace: DataSpaceId,
        configure: F,
    ) -> Hash
    where
        F: FnOnce(&mut SpaceDirectoryManifestRecord),
    {
        let manifest = AssetPermissionManifest {
            version: ManifestVersion::default(),
            uaid,
            dataspace,
            issued_ms: 0,
            activation_epoch: 0,
            expiry_epoch: None,
            entries: Vec::new(),
        };
        let mut record = SpaceDirectoryManifestRecord::new(manifest);
        configure(&mut record);
        let manifest_hash = record.manifest_hash;
        let mut set = SpaceDirectoryManifestSet::default();
        set.upsert(record);
        world.space_directory_manifests.insert(uaid, set);
        manifest_hash
    }

    core_domain_logical_case!(#[test] sync core_domain_case_0009, "account_label_registration_and_cleanup", "domain.rs", 11, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "9d9ec60a96813104d1c3319ef7af81dff8c97e6e47d65440a7d827a5b5b2cdde", "80ebfa1ce4f81a7af64eb01a6a03437c9e584068582e13def547fb9a3ad95bc4", 6 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let account_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap()); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let new_account = Account::new(account_id.clone()).with_label(Some(account_label.clone())); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); seed_account_alias_lease_record(&mut tx, &account_id, &account_label); Register::account(new_account) .execute(&authority, &mut tx) .expect("register account with label"); domain_isi_exact_check!(bool => tx.world.account_rekey_records.get(&account_label).is_some(), "rekey record should be inserted"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&account_label), Some(&account_id), "alias index should be inserted"); let second_keypair = checked_keypair(); let second_id = AccountId::new(second_keypair.public_key().clone()); let dup_account = Account::new(second_id.clone()).with_label(Some(account_label.clone())); let err = Register::account(dup_account).execute(&authority, &mut tx); assert!(err.is_err(), "duplicate label must raise error"); Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect("unregister account"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_none(), "account should be removed from world"); domain_isi_exact_check!(bool => tx.world.account_rekey_records.get(&account_label).is_none(), "label record must be removed on unregister"); domain_isi_exact_check!(bool => tx.world.account_aliases.get(&account_label).is_none(), "alias index must be removed on unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0010, "register_domainless_account_indexes_alias", "domain.rs", 12, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "8fb0899c20dc56a19dda6497f9f472e1b921f7fd53e2dcd43d2c4cf5aa51b398", "a8fc238fc7ecac26240d2c2c98a940807f29e49c7bd616c29d4c8eeabe693494", 2 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let account_id = AccountId::new(checked_keypair().public_key().clone()); let account_label = AccountAlias::domainless( "primary".parse::<Name>().expect("label"), DataSpaceId::UNIVERSAL, ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_account_alias_manage_permissions(&mut tx, &authority, &account_label); seed_account_alias_lease_record(&mut tx, &account_id, &account_label); Register::account(Account::new(account_id.clone()).with_label(Some(account_label.clone()))) .execute(&authority, &mut tx) .expect("register domainless account"); let account = tx.world.account(&account_id).expect("account should exist"); assert_eq!(account.label(), Some(&account_label)); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&account_label), Some(&account_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0011, "register_domainless_account_emits_direct_created_event", "domain.rs", 13, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "c56bb82022d200a5c33d12f64f75a5e914f0c1f579cc2c3b602864f81a42e9a9", "7c16b776f999a460cee6774e260bce9faaf10831d1fa2dd5e9fc6cf634528fab", 2 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register domainless account"); let created = tx .world .internal_event_buf .iter() .find_map(|event| match event.as_ref() { DataEvent::Account(AccountEvent::Created(created)) if created.account.id() == &account_id => { Some(created.clone()) } _ => None, }) .expect("account created event"); assert_eq!(created.account.id(), &account_id); domain_isi_exact_check!(bool => tx.world.internal_event_buf.iter().all(|event| { !matches!(event.as_ref(), DataEvent::Domain(DomainEvent::Account(_))) })); });

    core_domain_logical_case!(#[test] sync core_domain_case_0012, "register_existing_plain_account_returns_repetition_error", "domain.rs", 14, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "40eae3dfe1d1b108fa7c03acf090ed51c7a149dfb4cdf7f9685b3a8437e4442b", "a1cde6b6e79f50b93be9d8867a885800806d02defb1161b11ed47dae0a037e88", 1 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let error = Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect_err("explicit duplicate registration must fail"); domain_isi_exact_check!(eq => error, InstructionExecutionError::Repetition(RepetitionError { instruction: InstructionType::Register, id: IdBox::AccountId(account_id), })); });

    core_domain_logical_case!(#[test] sync core_domain_case_0013, "register_account_with_label_still_emits_direct_created_event", "domain.rs", 15, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "0100f83f4f5432e2b327f54f54920e25679b5c65cc735ced505770556bdb0604", "7c16b776f999a460cee6774e260bce9faaf10831d1fa2dd5e9fc6cf634528fab", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let account_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap()); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); seed_account_alias_lease_record(&mut tx, &account_id, &account_label); Register::account(Account::new(account_id.clone()).with_label(Some(account_label))) .execute(&authority, &mut tx) .expect("register account with label"); let created = tx .world .internal_event_buf .iter() .find_map(|event| match event.as_ref() { DataEvent::Account(AccountEvent::Created(created)) if created.account.id() == &account_id => { Some(created.clone()) } _ => None, }) .expect("account created event"); assert_eq!(created.account.id(), &account_id); domain_isi_exact_check!(bool => tx.world.internal_event_buf.iter().all(|event| { !matches!(event.as_ref(), DataEvent::Domain(DomainEvent::Account(_))) })); });

    core_domain_logical_case!(#[test] sync core_domain_case_0014, "register_account_with_label_requires_active_sns_lease", "domain.rs", 16, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "0fd4adb85f70b5857335b7e777d9e9419d193ea6ed4b35635f84888ba912809e", "03a298c8c8ab32dc3ac9c91e230026350631b8536263140376dba343c3d4dae6", 1 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap()); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); let err = Register::account(Account::new(account_id.clone()).with_label(Some(label))) .execute(&authority, &mut tx) .expect_err("alias lease should be required"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "active SNS lease"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0015, "register_account_with_label_rejects_lease_owned_by_another_account", "domain.rs", 17, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "8717e38461af1ce1e5ce9aa3e20d37e03e8b7ff5d1593eb44864c87885ecca55", "e96bafe2a4f661e4ef2af85c95e1757cf58c02baa871fb1cb0cefa26487cf253", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); let lease_owner = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap()); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); seed_account_alias_lease(&mut tx, &lease_owner, &label); let err = Register::account(Account::new(account_id.clone()).with_label(Some(label.clone()))) .execute(&authority, &mut tx) .expect_err("another account's lease must not authorize registration"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "owned by another account"), "unexpected error: {err}"); assert!(tx.world.account(&account_id).is_err()); assert!(tx.world.account_aliases.get(&label).is_none()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0016, "register_account_with_retail_aliases_requires_active_sns_lease", "domain.rs", 18, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "a7b2435028b28eb383224c87f84664e637be71abd620c2fa4b76e3fb06c2242d", "acbb2d88f655b978bdbb60bd634aae60fffb23d176a0083052b30327ccf26f77", 2 => { let authority = (*ALICE_ID).clone(); let state = test_state_with_authority(&authority); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let (paynet, cbuae) = install_retail_dataspace_catalog(&mut tx); for alias in retail_account_aliases(paynet, cbuae) { let account_id = AccountId::new(checked_keypair().public_key().clone()); seed_account_alias_manage_permissions(&mut tx, &authority, &alias); let err = Register::account(Account::new(account_id.clone()).with_label(Some(alias.clone()))) .execute(&authority, &mut tx) .expect_err("retail aliases must require an SNS lease"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "active SNS lease"), "unexpected error for {alias:?}: {err}"); assert!(tx.world.account_aliases.get(&alias).is_none()); } });

    core_domain_logical_case!(#[test] sync core_domain_case_0017, "set_account_label_relabels_existing_single_key_account", "domain.rs", 19, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "9be2ac4af606dc9a4df3020f8d32903d1aaf2ffff75916e93b5d61e3a57b75c5", "52389917e43dd97f4b09f2d0ed3059a0f3c214bf5c6da9084b378e09691e25f8", 5 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let old_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap()); let new_label = alias_in_domain(&domain_id, "treasury".parse::<Name>().unwrap()); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let new_account = Account::new(account_id.clone()).with_label(Some(old_label.clone())); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_account_alias_manage_permissions(&mut tx, &authority, &old_label); seed_account_alias_lease_record(&mut tx, &account_id, &old_label); seed_account_alias_lease_record(&mut tx, &account_id, &new_label); Register::account(new_account) .execute(&authority, &mut tx) .expect("register account with initial label"); CasTestPrimaryAccountAlias { account: account_id.clone(), alias: Some(new_label.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("relabel existing account"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&old_label), Some(&account_id), "primary CAS must retain the former alias as an additional binding"); domain_isi_exact_check!(bool => tx.world.account_rekey_records.get(&old_label).is_some(), "primary CAS must retain former alias continuity"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&new_label), Some(&account_id), "new alias index should be inserted"); domain_isi_exact_check!(bool => tx.world.account_rekey_records.get(&new_label).is_some(), "new rekey record should be inserted"); domain_isi_exact_check!(eq => tx.world .account(&account_id) .expect("account should exist") .label(), Some(&new_label), "account should expose the updated label"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0018, "primary_alias_cas_allows_domainful_alias_without_domain_link", "domain.rs", 20, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "f386a5425d0c6d5d31e62224af49f8eb253b2dd7228f80357300863a59067c60", "da6d7d2b665e51d4702afbcac7e4a0c11347740fcff7ba60de5ec0341b09b819", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let account_id = AccountId::new(checked_keypair().public_key().clone()); let label = alias_in_domain(&domain_id, "treasury".parse::<Name>().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register domainless account"); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); seed_account_alias_lease_record(&mut tx, &account_id, &label); CasTestPrimaryAccountAlias { account: account_id.clone(), alias: Some(label.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("domainful alias should no longer require a domain link"); assert_eq!(tx.world.account_aliases.get(&label), Some(&account_id)); domain_isi_exact_check!(eq => tx.world .account(&account_id) .expect("account should exist") .label(), Some(&label)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0019, "primary_alias_setup_rejects_stale_non_empty_binding", "domain.rs", 21, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "df81c1e5852a25ad7c5e067500dc520aa86bd53d7350cae8b5e46ae37f521f92", "6a93b0c897bee3f0b2a6e5039338146633d286bfd55a9c0f8a6876d8b72f16be", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap()); let stale_owner = AccountId::new(checked_keypair().public_key().clone()); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world .account_aliases .insert(label.clone(), stale_owner.clone()); tx.world.account_rekey_records.insert( label.clone(), AccountRekeyRecord::new(label.clone(), stale_owner.clone()), ); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); seed_account_alias_lease_record(&mut tx, &account_id, &label); let error = CasTestPrimaryAccountAlias { account: account_id.clone(), alias: Some(label.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("declarative setup must not reclaim a non-empty binding"); assert!(instruction_error_contains(&error, "alias.binding.conflict")); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&label), Some(&stale_owner), "conflicting setup must preserve the stale binding for explicit remediation"); domain_isi_exact_check!(eq => tx.world .account_rekey_records .get(&label) .expect("rekey record should exist") .active_account_id, stale_owner, "conflicting setup must preserve continuity state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0020, "bind_account_alias_requires_active_sns_lease", "domain.rs", 22, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "952928b13961bf0d11a99b8fd15b4240db816b86ededdca82ee578df657076b1", "fbde019dd2520b530ca225afa5a19e4b37fc87c27eef15c2e54a7a486e7bc4f3", 1 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap()); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let err = RebindAccountAlias::new( resolved_account_alias(&tx, &alias), account_id.clone(), account_id, ) .execute(&authority, &mut tx) .expect_err("alias lease should be required"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "not found"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0021, "alias_binding_and_primary_alias_reject_lease_owned_by_another_account", "domain.rs", 23, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "7ec591d01719de4d6addfac32dc050ab209c7034e71789f6b5151e2f8bdc9eb4", "9a602c45098b4234f3de50dedfd3fb0cdf95c3c1d89f138287eca5f5afe59c95", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); let lease_owner = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap()); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); seed_account_alias_lease(&mut tx, &lease_owner, &alias); for err in [ EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("another account's lease must not authorize an alias binding"), CasTestPrimaryAccountAlias { account: account_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("another account's lease must not authorize a primary alias"), ] { domain_isi_exact_check!(bool => instruction_error_contains(&err, "alias.owner.conflict"), "unexpected error: {err}"); } assert!(tx.world.account_aliases.get(&alias).is_none()); domain_isi_exact_check!(bool => tx.world .account(&account_id) .expect("account") .label() .is_none()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0022, "account_alias_mutations_reject_expired_leases_even_during_replay", "domain.rs", 24, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "5e15a6f0cb0b0750ca66b136268a20b25f73b9652e46b457d33e2027a9583bf4", "721278dc2d21b89b7e3e7de98564ff02aee600cef4f0be0a48d66b571a8c2dff", 8 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let existing_id = AccountId::new(checked_keypair().public_key().clone()); let registration_id = AccountId::new(checked_keypair().public_key().clone()); let registration_alias = alias_in_domain(&domain_id, "register_expired".parse::<Name>().unwrap()); let binding_alias = alias_in_domain(&domain_id, "binding_expired".parse::<Name>().unwrap()); let primary_alias = alias_in_domain(&domain_id, "primary_expired".parse::<Name>().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.replay_compatibility = true; seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); Register::account(Account::new(existing_id.clone())) .execute(&authority, &mut tx) .expect("register existing account"); seed_expired_account_alias_lease_record(&mut tx, &registration_id, &registration_alias); seed_expired_account_alias_lease_record(&mut tx, &existing_id, &binding_alias); seed_expired_account_alias_lease_record(&mut tx, &existing_id, &primary_alias); let registration_err = Register::account( Account::new(registration_id.clone()).with_label(Some(registration_alias.clone())), ) .execute(&authority, &mut tx) .expect_err("replay must not bypass an expired registration lease"); domain_isi_exact_check!(bool => instruction_error_contains(&registration_err, "active SNS lease"), "unexpected registration error: {registration_err}"); let binding_err = EnsureTestAccountAliasBinding::bind(existing_id.clone(), binding_alias.clone(), None) .execute(&authority, &mut tx) .expect_err("replay must not bypass an expired binding lease"); let InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract( binding_message, )) = &binding_err else { panic!("unexpected expired-binding error: {binding_err:?}"); }; domain_isi_exact_check!(bool => binding_message.contains("alias.lifecycle.conflict"), "unexpected expired-binding payload: {binding_message}"); let primary_err = CasTestPrimaryAccountAlias::bind(existing_id.clone(), primary_alias.clone(), None) .execute(&authority, &mut tx) .expect_err("replay must not bypass an expired primary-alias lease"); let InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract( primary_message, )) = &primary_err else { panic!("unexpected expired-primary error: {primary_err:?}"); }; domain_isi_exact_check!(bool => primary_message.contains("alias.lifecycle.conflict"), "unexpected expired-primary payload: {primary_message}"); assert!(tx.world.account(&registration_id).is_err()); assert!(tx.world.account_aliases.get(&registration_alias).is_none()); assert!(tx.world.account_aliases.get(&binding_alias).is_none()); assert!(tx.world.account_aliases.get(&primary_alias).is_none()); domain_isi_exact_check!(bool => tx.world .account(&existing_id) .expect("existing account") .label() .is_none()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0023, "account_alias_binding_instructions_cannot_bypass_paid_sns_renewal", "domain.rs", 25, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "ce75a083443c371747f2969f46ed668ae1c6c553ea050a7a1137cfdf943c409d", "8962af35975bfb4b4751d561b558232385aae897b467b646cbb3fb02929008c0", 4 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let account_id = AccountId::new(checked_keypair().public_key().clone()); let alias = alias_in_domain(&domain_id, "renewal".parse::<Name>().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); seed_account_alias_lease_record(&mut tx, &account_id, &alias); for err in [ EnsureTestAccountAliasBinding::bind(account_id.clone(), alias.clone(), Some(20)) .execute(&authority, &mut tx) .expect_err("binding must not renew an SNS lease"), CasTestPrimaryAccountAlias::bind(account_id.clone(), alias.clone(), Some(20)) .execute(&authority, &mut tx) .expect_err("primary binding must not renew an SNS lease"), EnsureTestAccountAliasBinding { account: account_id.clone(), alias: None, lease_expiry_ms: Some(20), } .execute(&authority, &mut tx) .expect_err("clear plus lease expiry must be rejected"), CasTestPrimaryAccountAlias { account: account_id.clone(), alias: None, lease_expiry_ms: Some(20), } .execute(&authority, &mut tx) .expect_err("primary clear plus lease expiry must be rejected"), ] { let InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract( message, )) = err else { panic!("unexpected error: {err:?}"); }; domain_isi_exact_check!(bool => message.contains("RenewAliasLease") || message.contains("requires alias binding"), "unexpected error: {message}"); } assert!(tx.world.account_aliases.get(&alias).is_none()); domain_isi_exact_check!(bool => tx.world .account(&account_id) .expect("account") .label() .is_none()); let selector = crate::sns::selector_for_account_alias(&alias, &tx.nexus.dataspace_catalog) .expect("selector"); let bytes = tx .world .smart_contract_state .get(&crate::sns::record_storage_key(&selector)) .expect("lease record"); let mut slice = bytes.as_slice(); let record = NameRecordV1::decode(&mut slice).expect("decode lease record"); assert_eq!(record.expires_at_ms, u64::MAX); });

    core_domain_logical_case!(#[test] sync core_domain_case_0024, "bind_account_alias_in_retail_namespace_requires_active_sns_lease", "domain.rs", 26, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "2f3f680e4887008c1ff3ce88fc61e3d6dddfa8cbf4d91e9b6be87aa8e1d8bd71", "88464dfdeb0f9e570ce717bebb04641c420ebc7466181a61401b6669e535d743", 2 => { let authority = (*ALICE_ID).clone(); let state = test_state_with_authority(&authority); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let (paynet, _) = install_retail_dataspace_catalog(&mut tx); let account_id = AccountId::new(checked_keypair().public_key().clone()); let alias = AccountAlias::domainless("bindretail".parse::<Name>().expect("label"), paynet); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); seed_account_alias_manage_permissions(&mut tx, &authority, &alias); let err = RebindAccountAlias::new( resolved_account_alias(&tx, &alias), account_id.clone(), account_id.clone(), ) .execute(&authority, &mut tx) .expect_err("retail alias binding must require an SNS lease"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "not found"), "unexpected error: {err}"); assert!(tx.world.account_aliases.get(&alias).is_none()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0025, "retail_account_alias_rejects_asset_alias_permission", "domain.rs", 27, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "ae4e823ff43fbcb9f5351cc337fd5005128da3880d857fd93a5e47034df0bb02", "1402eb1a050ab9f89056b37a397c545c638cf6f0359bec583607ecc123f7e97f", 4 => { let state = test_state(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let (paynet, _) = install_retail_dataspace_catalog(&mut tx); let hbl = DomainId::try_new("hbl", "paynet").expect("hbl domain"); let alias = alias_in_dataspace_domain(&hbl, paynet, "cbdc".parse::<Name>().expect("label")); let current_account_id = AccountId::new(checked_keypair().public_key().clone()); let replacement_account_id = AccountId::new(checked_keypair().public_key().clone()); for account_id in [&current_account_id, &replacement_account_id] { let account = Account { id: account_id.clone(), metadata: Metadata::default(), label: None, uaid: None, opaque_ids: Vec::new(), }; let (account_id, account_value) = account.into_key_value(); tx.world.accounts.insert(account_id, account_value); } tx.world .insert_account_alias_binding(alias.clone(), current_account_id.clone()); tx.world.account_rekey_records.insert( alias.clone(), AccountRekeyRecord::new(alias.clone(), current_account_id.clone()), ); seed_account_alias_lease_record(&mut tx, &replacement_account_id, &alias); tx.world.add_account_permission( &current_account_id, Permission::from(CanManageAssetDefinitionAlias { scope: AssetDefinitionAliasPermissionScope::Domain(hbl.clone()), }), ); let err = RebindAccountAlias::new( resolved_account_alias(&tx, &alias), current_account_id.clone(), replacement_account_id.clone(), ) .execute(&current_account_id, &mut tx) .expect_err("asset-definition alias permission must not authorize account aliases"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "exact management permission"), "unexpected error: {err}"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&current_account_id), "rejected mutation must preserve the original alias binding"); tx.world.add_account_permission( &current_account_id, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(hbl), }), ); RebindAccountAlias::new( resolved_account_alias(&tx, &alias), current_account_id.clone(), replacement_account_id.clone(), ) .execute(&current_account_id, &mut tx) .expect("exact domain permission should authorize the alias mutation"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&replacement_account_id)); domain_isi_exact_check!(eq => tx.world .account_rekey_records .get(&alias) .expect("rekey record should follow alias") .active_account_id, replacement_account_id); });

    core_domain_logical_case!(#[test] sync core_domain_case_0026, "cbdc_fi_account_alias_management_isolated_by_exact_domain", "domain.rs", 28, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e46d4394fd1e191ad206cc708fd05625e9d8f5107e1f81613f188d18dd82e19d", "3815cb048664a26d706b70d98a2a3c76b09978092dd2f2fe77b3d19f8167aec9", 11 => { let authority = (*ALICE_ID).clone(); let state = test_state_with_authority(&authority); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let retail = DataSpaceId::new(10); install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public); let hbl = DomainId::try_new("hbl", "sbp").expect("HBL alias domain"); let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain"); let hbl_alias = alias_in_dataspace_domain( &hbl, retail, "customerhbl".parse::<Name>().expect("HBL alias label"), ); let ubl_alias = alias_in_dataspace_domain( &ubl, retail, "customerubl".parse::<Name>().expect("UBL alias label"), ); let hbl_secondary_alias = alias_in_dataspace_domain( &hbl, retail, "secondaryhbl" .parse::<Name>() .expect("secondary HBL alias label"), ); let domainless_alias = AccountAlias::domainless("retailroot".parse::<Name>().expect("root alias"), retail); let target = AccountId::new(checked_keypair().public_key().clone()); let replacement = AccountId::new(checked_keypair().public_key().clone()); for account in [&target, &replacement] { Register::account(Account::new(account.clone())) .execute(&authority, &mut tx) .expect("register alias target"); } for alias in [ &hbl_alias, &ubl_alias, &hbl_secondary_alias, &domainless_alias, ] { seed_account_alias_lease_record(&mut tx, &target, alias); } let hbl_permission: Permission = CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(hbl.clone()), } .into(); tx.world .add_account_permission(&authority, hbl_permission.clone()); EnsureTestAccountAliasBinding { account: target.clone(), alias: Some(hbl_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("exact HBL domain permission must authorize an HBL alias"); for forbidden_alias in [&ubl_alias, &domainless_alias] { let err = EnsureTestAccountAliasBinding { account: target.clone(), alias: Some(forbidden_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("HBL domain permission must not authorize another alias scope"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "alias.setup.authority_forbidden"), "unexpected cross-scope error: {err}"); domain_isi_exact_check!(bool => tx.world.account_aliases.get(forbidden_alias).is_none(), "rejected cross-scope alias must remain unbound"); } tx.world .insert_account_alias_binding(ubl_alias.clone(), target.clone()); tx.world.account_rekey_records.insert( ubl_alias.clone(), AccountRekeyRecord::new(ubl_alias.clone(), target.clone()), ); let err = RebindAccountAlias::new( resolved_account_alias(&tx, &ubl_alias), target.clone(), replacement, ) .execute(&authority, &mut tx) .expect_err("HBL authority must not rebind a UBL secondary alias"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "exact management permission"), "unexpected secondary-rebind error: {err}"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&hbl_alias), Some(&target), "secondary rebind must preflight every alias before mutating"); assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&target)); tx.world.remove_account_alias_binding(&ubl_alias); tx.world.account_rekey_records.remove(ubl_alias.clone()); domain_isi_exact_check!(bool => tx.world .remove_account_permission(&authority, &hbl_permission), "HBL permission fixture should be removable"); tx.world.add_account_permission( &authority, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Dataspace(retail), }), ); for forbidden_alias in [&hbl_secondary_alias, &ubl_alias] { let err = EnsureTestAccountAliasBinding { account: target.clone(), alias: Some(forbidden_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("dataspace permission must not authorize a domainful FI alias"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "alias.setup.authority_forbidden"), "unexpected domainful-alias error: {err}"); } EnsureTestAccountAliasBinding { account: target.clone(), alias: Some(domainless_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("dataspace permission must authorize a domainless alias"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&domainless_alias), Some(&target)); assert_eq!(tx.world.account_aliases.get(&hbl_alias), Some(&target)); assert!(tx.world.account_aliases.get(&hbl_secondary_alias).is_none()); assert!(tx.world.account_aliases.get(&ubl_alias).is_none()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0027, "cbdc_retail_account_rejects_cross_fi_secondary_alias_and_repoint", "domain.rs", 29, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "80d137df2912a2d55e0d229ca5c10fca8af348b3cf188ddfaab90ab6ff6ead79", "f39fca9a565dfb1dcf6bf5a866658544bf42602a156312889f03850cf233fa31", 7 => { let authority = (*ALICE_ID).clone(); let state = test_state_with_authority(&authority); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let retail = DataSpaceId::new(10); install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public); let hbl = DomainId::try_new("hbl", "sbp").expect("HBL alias domain"); let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain"); let hbl_home_alias = alias_in_dataspace_domain( &hbl, retail, "homehbl".parse::<Name>().expect("HBL home alias label"), ); let hbl_secondary_alias = alias_in_dataspace_domain( &hbl, retail, "secondaryhbl" .parse::<Name>() .expect("HBL secondary alias label"), ); let hbl_foreign_target_alias = alias_in_dataspace_domain( &hbl, retail, "foreignhbl" .parse::<Name>() .expect("HBL foreign-target alias label"), ); let ubl_home_alias = alias_in_dataspace_domain( &ubl, retail, "homeubl".parse::<Name>().expect("UBL home alias label"), ); let hbl_account = AccountId::new(checked_keypair().public_key().clone()); let ubl_account = AccountId::new(checked_keypair().public_key().clone()); let unhomed_account = AccountId::new(checked_keypair().public_key().clone()); for account in [&hbl_account, &ubl_account, &unhomed_account] { Register::account(Account::new(account.clone())) .execute(&authority, &mut tx) .expect("register retail account"); } for alias in [&hbl_home_alias, &hbl_secondary_alias] { seed_account_alias_lease_record(&mut tx, &hbl_account, alias); } seed_account_alias_lease_record(&mut tx, &ubl_account, &hbl_foreign_target_alias); tx.world.add_account_permission( &authority, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(hbl), }), ); EnsureTestAccountAliasBinding { account: hbl_account.clone(), alias: Some(hbl_home_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("bind HBL home alias"); EnsureTestAccountAliasBinding { account: hbl_account.clone(), alias: Some(hbl_secondary_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("same-FI secondary aliases remain supported"); tx.world .insert_account_alias_binding(ubl_home_alias.clone(), ubl_account.clone()); tx.world.account_rekey_records.insert( ubl_home_alias.clone(), AccountRekeyRecord::new(ubl_home_alias.clone(), ubl_account.clone()), ); seed_account_alias_lease_record(&mut tx, &ubl_account, &ubl_home_alias); let err = EnsureTestAccountAliasBinding { account: ubl_account.clone(), alias: Some(hbl_foreign_target_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("HBL must not add a secondary alias to a UBL-home account"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "jointly-authorized migration"), "unexpected cross-FI secondary-binding error: {err}"); domain_isi_exact_check!(bool => tx.world .account_aliases .get(&hbl_foreign_target_alias) .is_none(), "rejected foreign-home secondary alias must remain unbound"); let err = EnsureTestAccountAliasBinding { account: ubl_account.clone(), alias: Some(hbl_home_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("HBL must not repoint an existing alias to a UBL-home account"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "alias.owner.conflict"), "unexpected cross-FI repoint error: {err}"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&hbl_home_alias), Some(&hbl_account), "rejected cross-FI repoint must preserve the HBL binding"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&ubl_home_alias), Some(&ubl_account), "rejected cross-FI repoint must preserve the UBL home"); tx.world.remove_account_alias_binding(&hbl_secondary_alias); tx.world .account_rekey_records .remove(hbl_secondary_alias.clone()); let err = EnsureTestAccountAliasBinding { account: unhomed_account, alias: Some(hbl_home_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("repointing must not strand the previous account without an FI home"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "alias.owner.conflict"), "unexpected last-home repoint error: {err}"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&hbl_home_alias), Some(&hbl_account), "rejected last-home repoint must preserve its source binding"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0028, "clearing_primary_status_keeps_retail_home_binding_and_blocks_cross_fi_setup", "domain.rs", 30, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e6615d544a245ad9c54c9191754fb91baaee8ed58d0b74c8de7082620a51be3c", "46d0b97e3bd594345f0638cbb8cc74b486905b70c938bd4c1ac1fe33d3d5c56f", 5 => { let state = test_state(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let retail = DataSpaceId::new(10); install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public); let hbl = DomainId::try_new("hbl", "sbp").expect("HBL alias domain"); let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain"); let hbl_manager = AccountId::new(checked_keypair().public_key().clone()); let ubl_manager = AccountId::new(checked_keypair().public_key().clone()); let customer = AccountId::new(checked_keypair().public_key().clone()); for account in [&hbl_manager, &ubl_manager, &customer] { Register::account(Account::new(account.clone())) .execute(&hbl_manager, &mut tx) .expect("register CBDC alias fixture account"); } let hbl_alias = alias_in_dataspace_domain( &hbl, retail, "switchhbl".parse::<Name>().expect("HBL alias label"), ); let ubl_alias = alias_in_dataspace_domain( &ubl, retail, "homeubl".parse::<Name>().expect("UBL alias label"), ); tx.world .account_mut(&customer) .expect("customer account") .set_label(Some(ubl_alias.clone())); tx.world .insert_account_alias_binding(ubl_alias.clone(), customer.clone()); tx.world.account_rekey_records.insert( ubl_alias.clone(), AccountRekeyRecord::new(ubl_alias.clone(), customer.clone()), ); tx.world.add_account_permission( &ubl_manager, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(ubl), }), ); tx.world.add_account_permission( &hbl_manager, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(hbl), }), ); seed_account_alias_lease_record(&mut tx, &customer, &hbl_alias); CasTestPrimaryAccountAlias::clear(customer.clone()) .execute(&ubl_manager, &mut tx) .expect("explicit primary CAS may clear status without unbinding the FI home"); assert_eq!(tx.world.account(&customer).expect("customer").label(), None); assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&customer)); let bind_err = EnsureTestAccountAliasBinding { account: customer.clone(), alias: Some(hbl_alias.clone()), lease_expiry_ms: None, } .execute(&hbl_manager, &mut tx) .expect_err("HBL manager must not bind while the UBL home remains bound"); domain_isi_exact_check!(bool => bind_err .to_string() .contains("jointly-authorized migration"), "unexpected cross-FI bind error: {bind_err}"); assert!(tx.world.account_aliases.get(&hbl_alias).is_none()); assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&customer)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0029, "cbdc_retail_same_fi_primary_rotation_remains_supported", "domain.rs", 31, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "4bb1ccc1bf485702fdabe00f8bc6ade4e19221ae82f3c5e4e6441a74b56e6e65", "5ec688124f4c03469902ae57b3e521dc9c82a907078ea3dba33e1d83c04db64f", 3 => { let authority = (*ALICE_ID).clone(); let state = test_state_with_authority(&authority); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let retail = DataSpaceId::new(10); install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public); let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain"); let old_alias = alias_in_dataspace_domain( &ubl, retail, "oldubl".parse::<Name>().expect("old UBL alias label"), ); let new_alias = alias_in_dataspace_domain( &ubl, retail, "newubl".parse::<Name>().expect("new UBL alias label"), ); let customer = AccountId::new(checked_keypair().public_key().clone()); Register::account(Account::new(customer.clone())) .execute(&authority, &mut tx) .expect("register UBL customer"); tx.world .account_mut(&customer) .expect("customer account") .set_label(Some(old_alias.clone())); tx.world .insert_account_alias_binding(old_alias.clone(), customer.clone()); tx.world.account_rekey_records.insert( old_alias.clone(), AccountRekeyRecord::new(old_alias.clone(), customer.clone()), ); seed_account_alias_lease_record(&mut tx, &customer, &new_alias); tx.world.add_account_permission( &authority, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(ubl), }), ); EnsureTestAccountAliasBinding { account: customer.clone(), alias: Some(new_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("add a same-FI secondary alias before rotation"); CasTestPrimaryAccountAlias { account: customer.clone(), alias: Some(new_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("atomically rotate the primary alias within UBL"); domain_isi_exact_check!(eq => tx.world.account(&customer).expect("customer").label(), Some(&new_alias)); assert_eq!(tx.world.account_aliases.get(&old_alias), Some(&customer)); assert_eq!(tx.world.account_aliases.get(&new_alias), Some(&customer)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0030, "cleared_primary_status_does_not_enable_cross_fi_replacement", "domain.rs", 32, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "9f5f074ee0e9ac9b934dae19b1a05a0480e36bcf80d9def49e5d1f075c6664a5", "aacff074fe369063d8e7f5eb5f9e4cb0525191dfc14366848aebb5f95e903999", 10 => { let authority = (*ALICE_ID).clone(); let state = test_state_with_authority(&authority); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let retail = DataSpaceId::new(10); install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public); let hbl = DomainId::try_new("hbl", "sbp").expect("HBL alias domain"); let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain"); let hbl_alias = alias_in_dataspace_domain( &hbl, retail, "replacementhbl".parse::<Name>().expect("HBL alias label"), ); let ubl_alias = alias_in_dataspace_domain( &ubl, retail, "primaryubl".parse::<Name>().expect("UBL alias label"), ); let target = AccountId::new(checked_keypair().public_key().clone()); Register::account(Account::new(target.clone())) .execute(&authority, &mut tx) .expect("register alias target"); tx.world .account_mut(&target) .expect("alias target") .set_label(Some(ubl_alias.clone())); tx.world .insert_account_alias_binding(ubl_alias.clone(), target.clone()); tx.world.account_rekey_records.insert( ubl_alias.clone(), AccountRekeyRecord::new(ubl_alias.clone(), target.clone()), ); seed_account_alias_lease_record(&mut tx, &target, &hbl_alias); tx.world.add_account_permission( &authority, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(hbl), }), ); let err = CasTestPrimaryAccountAlias { account: target.clone(), alias: Some(hbl_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("HBL permission must not remove an existing UBL primary alias"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "jointly-authorized migration"), "unexpected primary-replacement error: {err}"); domain_isi_exact_check!(eq => tx.world.account(&target).expect("alias target").label(), Some(&ubl_alias)); assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&target)); assert!(tx.world.account_aliases.get(&hbl_alias).is_none()); let err = CasTestPrimaryAccountAlias { account: target.clone(), alias: None, lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("HBL permission must not clear an existing UBL primary alias"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "exact management permission"), "unexpected primary-clear error: {err}"); assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&target)); tx.world.add_account_permission( &authority, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(ubl), }), ); CasTestPrimaryAccountAlias::clear(target.clone()) .execute(&authority, &mut tx) .expect("primary status may clear while the UBL home binding remains"); let err = CasTestPrimaryAccountAlias { account: target.clone(), alias: Some(hbl_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("cross-FI primary migration requires an explicit joint instruction"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "jointly-authorized migration"), "unexpected cross-FI primary migration error: {err}"); domain_isi_exact_check!(eq => tx.world.account(&target).expect("alias target").label(), None); assert!(tx.world.account_aliases.get(&hbl_alias).is_none()); assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&target)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0031, "primary_alias_cas_in_retail_namespace_requires_active_sns_lease", "domain.rs", 33, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e1fa49d05658af121986973b761acdd4ebb86a3db962c1895f83c4ab3303e1c1", "88464dfdeb0f9e570ce717bebb04641c420ebc7466181a61401b6669e535d743", 2 => { let authority = (*ALICE_ID).clone(); let state = test_state_with_authority(&authority); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let (_, cbuae) = install_retail_dataspace_catalog(&mut tx); let account_id = AccountId::new(checked_keypair().public_key().clone()); let alias = AccountAlias::domainless("primaryretail".parse::<Name>().expect("label"), cbuae); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); seed_account_alias_manage_permissions(&mut tx, &authority, &alias); let err = CompareAndSetPrimaryAccountAlias::new( account_id.clone(), None, Some(resolved_account_alias(&tx, &alias)), ) .execute(&authority, &mut tx) .expect_err("retail primary alias must require an SNS lease"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "not found"), "unexpected error: {err}"); assert!(tx.world.account_aliases.get(&alias).is_none()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0032, "set_account_label_binds_existing_multisig_account_with_rekey_record", "domain.rs", 34, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "11d78bf234454a37e345ff8f46fb14da994f539bebcf94126b11ed58409da9c0", "7e2f2cab7986c260b9effee62754cf15438a448cbe40b2158fb950abed922aa1", 4 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let member_a = MultisigMember::new(checked_keypair().public_key().clone(), 1) .expect("multisig member"); let member_b = MultisigMember::new(checked_keypair().public_key().clone(), 1) .expect("multisig member"); let policy = MultisigPolicy::new(2, vec![member_a, member_b]).expect("multisig policy"); let account_id = AccountId::new_multisig(policy); let account_label = alias_in_domain(&domain_id, "cbdc".parse::<Name>().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register unlabeled multisig account"); seed_account_alias_lease(&mut tx, &account_id, &account_label); CasTestPrimaryAccountAlias { account: account_id.clone(), alias: Some(account_label.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("bind label to existing multisig account"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&account_label), Some(&account_id), "multisig alias index should be inserted"); let rekey_record = tx .world .account_rekey_records .get(&account_label) .expect("multisig aliases should create rekey records"); domain_isi_exact_check!(eq => rekey_record.active_account_id, account_id, "rekey record should point at the multisig account"); domain_isi_exact_check!(bool => rekey_record.active_signatory.is_none(), "multisig rekey records should not invent a single-key signatory"); domain_isi_exact_check!(eq => tx.world .account(&account_id) .expect("account should exist") .label(), Some(&account_label), "multisig account should expose the bound label"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0033, "account_rekey_upsert_records_alias_reassignment_provenance", "domain.rs", 35, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "242f9a50f6e990ccec468dde149088cde1b3626a8338387dc008fa236a7557cd", "e896b5e8fdbac7ea5338e2731a14103033b837881fec7e877400e26c8ee5b662", 4 => { let state = test_state(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let alias = AccountAlias::domainless( "direct-reassignment".parse().expect("alias label"), DataSpaceId::UNIVERSAL, ); let first = AccountId::new(checked_keypair().public_key().clone()); let second = AccountId::new(checked_keypair().public_key().clone()); upsert_account_rekey_record(&mut tx, &alias, &first).expect("initial continuity record"); upsert_account_rekey_record(&mut tx, &alias, &second).expect("alias reassignment"); let record = tx .world .account_rekey_records .get(&alias) .expect("updated continuity record"); assert_eq!(record.active_account_id, second); assert_eq!(record.previous_account_ids, vec![first]); domain_isi_exact_check!(eq => record.transition_provenance, vec![AccountRekeyTransitionProvenance::AliasReassignment]); let active_account_id = record.active_account_id.clone(); let mismatched_alias = AccountAlias::domainless( "mismatched".parse().expect("alias label"), DataSpaceId::UNIVERSAL, ); tx.world.account_rekey_records.insert( alias.clone(), AccountRekeyRecord::new(mismatched_alias, active_account_id), ); let replacement = AccountId::new(checked_keypair().public_key().clone()); let error = upsert_account_rekey_record(&mut tx, &alias, &replacement) .expect_err("mismatched embedded alias must fail closed"); assert!(error.to_string().contains("mismatched continuity record")); });

    core_domain_logical_case!(#[test] sync core_domain_case_0034, "set_account_label_rejects_account_registrar_repointing_existing_alias", "domain.rs", 36, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "741d3cf91f09311d9cf4f37a35b4078185ef47ecacf79b3bfae11c5d9f4baa5b", "5be0897626e98e9108bbef1320b1c62050de6fd47b457fa71500dd1e1d5736a7", 8 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let domain_owner = (*ALICE_ID).clone(); let registrar = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &domain_owner); seed_account(&mut state, &registrar, &domain_id); let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap()); let first_keypair = checked_keypair(); let first_id = AccountId::new(first_keypair.public_key().clone()); let second_keypair = checked_keypair(); let second_id = AccountId::new(second_keypair.public_key().clone()); let permission: Permission = CanRegisterAccount { domain: domain_id.clone(), } .into(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Grant::account_permission(permission, registrar.clone()) .execute(&domain_owner, &mut tx) .expect("grant registrar permission"); seed_domainful_alias_manage_permissions(&mut tx, &registrar, &domain_id); seed_account_alias_manage_permissions(&mut tx, &domain_owner, &alias); Register::account(Account::new(first_id.clone())) .execute(&domain_owner, &mut tx) .expect("register first account"); Register::account(Account::new(second_id.clone())) .execute(&domain_owner, &mut tx) .expect("register second account"); seed_account_alias_lease(&mut tx, &first_id, &alias); CasTestPrimaryAccountAlias { account: first_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&domain_owner, &mut tx) .expect("seed alias on first account"); seed_account_alias_lease(&mut tx, &second_id, &alias); let error = CasTestPrimaryAccountAlias { account: second_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&registrar, &mut tx) .expect_err("registrar must use an explicit CAS rebind operation"); domain_isi_exact_check!(bool => instruction_error_contains(&error, "alias.binding.conflict"), "unexpected error: {error}"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&first_id), "conflicting setup must preserve the existing binding"); domain_isi_exact_check!(eq => tx.world .account(&first_id) .expect("first account should exist") .label(), Some(&alias), "conflicting setup must preserve the existing primary alias"); domain_isi_exact_check!(eq => tx.world .account(&second_id) .expect("second account should exist") .label(), None, "conflicting setup must not modify the requested target"); let rekey_record = tx .world .account_rekey_records .get(&alias) .expect("existing binding should retain its continuity record"); domain_isi_exact_check!(eq => rekey_record.active_account_id, first_id, "rekey record must retain the existing account"); assert!(rekey_record.previous_account_ids.is_empty()); assert!(rekey_record.transition_provenance.is_empty()); domain_isi_exact_check!(eq => rekey_record.active_signatory, Some(first_keypair.public_key().clone()), "rekey record must retain the existing controller"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0035, "set_account_label_rejects_global_registrar_repointing_existing_alias", "domain.rs", 37, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "911578515964acce5c41c79a034db543453ad8d64db5588eac41e4957b58b078", "61e02724efc8e0751c60e06f9b6e00f8aae02478ca8c6cb8fb49fdec616486c4", 4 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let domain_owner = (*ALICE_ID).clone(); let registrar = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &domain_owner); seed_account(&mut state, &registrar, &domain_id); let alias = alias_in_domain(&domain_id, "issuance".parse::<Name>().unwrap()); let first_keypair = checked_keypair(); let first_id = AccountId::new(first_keypair.public_key().clone()); let second_keypair = checked_keypair(); let second_id = AccountId::new(second_keypair.public_key().clone()); let permission = Permission::new( "CanRegisterAccount".parse().expect("permission name"), iroha_primitives::json::Json::new(()), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Grant::account_permission(permission, registrar.clone()) .execute(&domain_owner, &mut tx) .expect("grant global registrar permission"); seed_domainful_alias_manage_permissions(&mut tx, &registrar, &domain_id); seed_account_alias_manage_permissions(&mut tx, &domain_owner, &alias); Register::account(Account::new(first_id.clone())) .execute(&domain_owner, &mut tx) .expect("register first account"); Register::account(Account::new(second_id.clone())) .execute(&domain_owner, &mut tx) .expect("register second account"); seed_account_alias_lease(&mut tx, &first_id, &alias); CasTestPrimaryAccountAlias { account: first_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&domain_owner, &mut tx) .expect("seed alias on first account"); seed_account_alias_lease(&mut tx, &second_id, &alias); let error = CasTestPrimaryAccountAlias { account: second_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&registrar, &mut tx) .expect_err("global registrar must use an explicit CAS rebind operation"); assert!(instruction_error_contains(&error, "alias.binding.conflict")); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&first_id), "conflicting setup must preserve the existing binding"); domain_isi_exact_check!(eq => tx.world .account(&first_id) .expect("first account should exist") .label(), Some(&alias), "conflicting setup must preserve the existing primary alias"); domain_isi_exact_check!(eq => tx.world .account(&second_id) .expect("second account should exist") .label(), None, "conflicting setup must not modify the requested target"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0036, "bind_account_alias_adds_multiple_aliases_to_existing_multisig_account", "domain.rs", 38, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "b710d86317d72556f1cb792f32eabefe3d26a64f0edc85616aa31b0b41b66b4d", "f6da149eadd1f9fb9127e5c230cefa03e62f56d79ab8bc48d2cee99eee2ac3a7", 7 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let member_a = MultisigMember::new(checked_keypair().public_key().clone(), 1) .expect("multisig member"); let member_b = MultisigMember::new(checked_keypair().public_key().clone(), 1) .expect("multisig member"); let policy = MultisigPolicy::new(2, vec![member_a, member_b]).expect("multisig policy"); let account_id = AccountId::new_multisig(policy); let banking_label = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap()); let issuance_label = alias_in_domain(&domain_id, "issuance".parse::<Name>().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register unlabeled multisig account"); seed_account_alias_lease(&mut tx, &account_id, &banking_label); seed_account_alias_lease(&mut tx, &account_id, &issuance_label); EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(banking_label.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("bind banking alias"); EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(issuance_label.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("bind issuance alias"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&banking_label), Some(&account_id), "banking alias should resolve to the multisig account"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&issuance_label), Some(&account_id), "issuance alias should resolve to the same multisig account"); let banking_record = tx .world .account_rekey_records .get(&banking_label) .expect("banking alias should create a rekey record"); domain_isi_exact_check!(eq => banking_record.active_account_id, account_id, "banking rekey record should resolve to the multisig account"); domain_isi_exact_check!(bool => banking_record.active_signatory.is_none(), "multisig alias records should not expose a single-key signatory"); let issuance_record = tx .world .account_rekey_records .get(&issuance_label) .expect("issuance alias should create a rekey record"); domain_isi_exact_check!(eq => issuance_record.active_account_id, account_id, "issuance rekey record should resolve to the multisig account"); domain_isi_exact_check!(bool => issuance_record.active_signatory.is_none(), "multisig alias records should not expose a single-key signatory"); domain_isi_exact_check!(bool => tx.world .account(&account_id) .expect("account should exist") .label() .is_none(), "binding extra aliases should not overwrite the account's canonical label"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0037, "unregister_account_removes_all_bound_aliases", "domain.rs", 39, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "9524e5be51a1ef65ea4daf587615fa56e69a6f41b0abbf1744221b891e14fc10", "6b938fb6cdcb11effab1b7d9ced29fe3aa62070c8c5ae0b27cbce220558ddb0e", 5 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let primary_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap()); let bound_label = AccountAlias::domainless("public".parse::<Name>().unwrap(), DataSpaceId::UNIVERSAL); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); seed_account_alias_lease_record(&mut tx, &account_id, &primary_label); seed_account_alias_lease_record(&mut tx, &account_id, &bound_label); Register::account(Account::new(account_id.clone()).with_label(Some(primary_label.clone()))) .execute(&authority, &mut tx) .expect("register account with primary label"); EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(bound_label.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("bind additional alias"); Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect("unregister account"); assert!(tx.world.account_aliases.get(&primary_label).is_none()); assert!(tx.world.account_aliases.get(&bound_label).is_none()); assert!(tx.world.account_rekey_records.get(&primary_label).is_none()); assert!(tx.world.account_rekey_records.get(&bound_label).is_none()); domain_isi_exact_check!(bool => tx.world .account_aliases_by_account .get(&account_id) .is_none(), "reverse alias index must be cleared on unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0038, "broad_account_alias_binding_clear_is_rejected_without_mutation", "domain.rs", 40, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "5bb3dea11eb26b2a37b468a783f5aba87ae27646e87d747837ae43ff1f25b825", "f4d8469ff3ff0535ce692344822bdf5a5b535b2b0f5b070536aaf72685b01420", 11 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); seed_account(&mut state, &authority, &domain_id); let primary_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap()); let root_alias = AccountAlias::domainless("public".parse::<Name>().unwrap(), DataSpaceId::UNIVERSAL); let domain_alias = alias_in_domain(&domain_id, "issuance".parse::<Name>().unwrap()); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); seed_account_alias_lease_record(&mut tx, &account_id, &primary_label); seed_account_alias_lease_record(&mut tx, &account_id, &root_alias); seed_account_alias_lease_record(&mut tx, &account_id, &domain_alias); Register::account(Account::new(account_id.clone()).with_label(Some(primary_label.clone()))) .execute(&authority, &mut tx) .expect("register account with primary label"); EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(root_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("bind root alias"); EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(domain_alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect("bind domain alias"); let error = EnsureTestAccountAliasBinding::clear(account_id.clone()) .execute(&authority, &mut tx) .expect_err("broad secondary-alias clearing is not a lifecycle CAS operation"); domain_isi_exact_check!(bool => instruction_error_contains( &error, "broad alias clearing was removed" )); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&primary_label), Some(&account_id), "primary alias binding must remain"); assert_eq!(tx.world.account_aliases.get(&root_alias), Some(&account_id)); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&domain_alias), Some(&account_id)); assert!(tx.world.account_rekey_records.get(&root_alias).is_some()); assert!(tx.world.account_rekey_records.get(&domain_alias).is_some()); domain_isi_exact_check!(eq => tx.world .account(&account_id) .expect("account should exist") .label(), Some(&primary_label), "clear must not remove the primary alias"); let remaining_aliases = tx .world .account_aliases_by_account .get(&account_id) .expect("reverse index should remain intact"); assert_eq!(remaining_aliases.len(), 3); assert!(remaining_aliases.contains(&primary_label)); assert!(remaining_aliases.contains(&root_alias)); assert!(remaining_aliases.contains(&domain_alias)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0039, "alias_setup_rejects_stale_non_empty_binding", "domain.rs", 41, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "255d6627c71ea89caab7f77c916f93e52317ba4ff0e2839f99481b0000982f6e", "ed7d2bb094184dfa8d3f2e50294b043cc8b427e5d03ec638aceb3adac9525770", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap()); let stale_owner = AccountId::new(checked_keypair().public_key().clone()); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world .account_aliases .insert(alias.clone(), stale_owner.clone()); tx.world.account_rekey_records.insert( alias.clone(), AccountRekeyRecord::new(alias.clone(), stale_owner.clone()), ); Register::account(Account::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id); seed_account_alias_lease_record(&mut tx, &account_id, &alias); let error = EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("declarative setup must reject stale non-empty binding drift"); assert!(instruction_error_contains(&error, "alias.binding.conflict")); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&stale_owner), "conflicting setup must preserve the existing binding"); domain_isi_exact_check!(eq => tx.world .account_rekey_records .get(&alias) .expect("rekey record should exist") .active_account_id, stale_owner, "conflicting setup must preserve continuity state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0040, "bind_account_alias_allows_account_registrar_for_domain", "domain.rs", 42, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "72ebe73c5f9b26da5e201686d39ba73901f906433eef7635bd8cc17cd2789f02", "d7e920eb90ec2d8b14fc8f54b9a19d5b549a1886be4d330dffc02ba35e52dfe2", 1 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let domain_owner = (*ALICE_ID).clone(); let registrar = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &domain_owner); seed_account(&mut state, &registrar, &domain_id); let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap()); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let permission: Permission = CanRegisterAccount { domain: domain_id.clone(), } .into(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Grant::account_permission(permission, registrar.clone()) .execute(&domain_owner, &mut tx) .expect("grant registrar permission"); seed_domainful_alias_manage_permissions(&mut tx, &registrar, &domain_id); Register::account(Account::new(account_id.clone())) .execute(&domain_owner, &mut tx) .expect("register account"); seed_account_alias_lease(&mut tx, &account_id, &alias); EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&registrar, &mut tx) .expect("registrar should bind alias"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&account_id), "registrar-bound alias should resolve to the target account"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0041, "bind_account_alias_allows_global_account_registrar", "domain.rs", 43, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "f90e36e0a501eaf711ef7a9de1b4e5c8657533ea8410b3de59f4f785ce2ee258", "767c9c71210ace8ae9e06eb5ac4c542bacd6d7fae11430cb61c5802e5d325dd3", 1 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let domain_owner = (*ALICE_ID).clone(); let registrar = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &domain_owner); seed_account(&mut state, &registrar, &domain_id); let alias = alias_in_domain(&domain_id, "issuance".parse::<Name>().unwrap()); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let permission = Permission::new( "CanRegisterAccount".parse().expect("permission name"), iroha_primitives::json::Json::new(()), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Grant::account_permission(permission, registrar.clone()) .execute(&domain_owner, &mut tx) .expect("grant global registrar permission"); seed_domainful_alias_manage_permissions(&mut tx, &registrar, &domain_id); Register::account(Account::new(account_id.clone())) .execute(&domain_owner, &mut tx) .expect("register account"); seed_account_alias_lease(&mut tx, &account_id, &alias); EnsureTestAccountAliasBinding { account: account_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&registrar, &mut tx) .expect("global registrar should bind alias"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&account_id), "global-registrar-bound alias should resolve to the target account"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0042, "bind_account_alias_rejects_alias_owned_by_different_account_without_registrar_rights", "domain.rs", 44, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "f607c8becd4a25b7bfa640083a79bf4811aef7f55994b59c7311d3fedab5f504", "56dad3a40b569fb88065a677dc1f64028b87b8936bd616324ff3f89724eb4b45", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let domain_owner = (*ALICE_ID).clone(); let unauthorized = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &domain_owner); seed_account(&mut state, &unauthorized, &domain_id); let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap()); let first_keypair = checked_keypair(); let first_id = AccountId::new(first_keypair.public_key().clone()); let second_keypair = checked_keypair(); let second_id = AccountId::new(second_keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_account_alias_manage_permissions(&mut tx, &domain_owner, &alias); Register::account(Account::new(first_id.clone())) .execute(&domain_owner, &mut tx) .expect("register first account"); Register::account(Account::new(second_id.clone())) .execute(&domain_owner, &mut tx) .expect("register second account"); seed_account_alias_lease(&mut tx, &first_id, &alias); EnsureTestAccountAliasBinding { account: first_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&domain_owner, &mut tx) .expect("bind alias to first account"); let err = EnsureTestAccountAliasBinding { account: second_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&unauthorized, &mut tx) .expect_err("alias collision should be rejected"); domain_isi_exact_check!(bool => instruction_error_contains(&err, "alias.owner.conflict"), "error should preserve the existing lease-owner conflict: {err}"); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&first_id), "existing alias binding must remain unchanged"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0043, "bind_account_alias_rejects_account_registrar_repointing_existing_alias", "domain.rs", 45, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "432c62f5ccd6a0eba212641a1d1108fcb120eb18d4cc8488bd40e686ea1c079b", "e7b05912a6b095bf9ef4fca31163cdae861783ad38ba7defe7b4717904a8c738", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let domain_owner = (*ALICE_ID).clone(); let registrar = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &domain_owner); seed_account(&mut state, &registrar, &domain_id); let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap()); let first_keypair = checked_keypair(); let first_id = AccountId::new(first_keypair.public_key().clone()); let second_keypair = checked_keypair(); let second_id = AccountId::new(second_keypair.public_key().clone()); let permission: Permission = CanRegisterAccount { domain: domain_id.clone(), } .into(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Grant::account_permission(permission, registrar.clone()) .execute(&domain_owner, &mut tx) .expect("grant registrar permission"); seed_domainful_alias_manage_permissions(&mut tx, &registrar, &domain_id); seed_account_alias_manage_permissions(&mut tx, &domain_owner, &alias); Register::account(Account::new(first_id.clone())) .execute(&domain_owner, &mut tx) .expect("register first account"); Register::account(Account::new(second_id.clone())) .execute(&domain_owner, &mut tx) .expect("register second account"); seed_account_alias_lease(&mut tx, &first_id, &alias); EnsureTestAccountAliasBinding { account: first_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&domain_owner, &mut tx) .expect("seed alias on first account"); seed_account_alias_lease(&mut tx, &second_id, &alias); let error = EnsureTestAccountAliasBinding { account: second_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&registrar, &mut tx) .expect_err("registrar must use an explicit CAS rebind operation"); assert!(instruction_error_contains(&error, "alias.binding.conflict")); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&first_id), "conflicting setup must preserve the existing binding"); domain_isi_exact_check!(eq => tx.world .account(&first_id) .expect("first account should exist") .label(), None, "an additional alias conflict must not alter primary state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0044, "bind_account_alias_rejects_global_registrar_repointing_existing_alias", "domain.rs", 46, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "6a16154e6ee037fb8b75819b3fb2abbd70c406ab566a05b3e8cc6574385a528a", "e7b05912a6b095bf9ef4fca31163cdae861783ad38ba7defe7b4717904a8c738", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let domain_owner = (*ALICE_ID).clone(); let registrar = (*BOB_ID).clone(); seed_domain(&mut state, &domain_id, &domain_owner); seed_account(&mut state, &registrar, &domain_id); let alias = alias_in_domain(&domain_id, "issuance".parse::<Name>().unwrap()); let first_keypair = checked_keypair(); let first_id = AccountId::new(first_keypair.public_key().clone()); let second_keypair = checked_keypair(); let second_id = AccountId::new(second_keypair.public_key().clone()); let permission = Permission::new( "CanRegisterAccount".parse().expect("permission name"), iroha_primitives::json::Json::new(()), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Grant::account_permission(permission, registrar.clone()) .execute(&domain_owner, &mut tx) .expect("grant global registrar permission"); seed_domainful_alias_manage_permissions(&mut tx, &registrar, &domain_id); seed_account_alias_manage_permissions(&mut tx, &domain_owner, &alias); Register::account(Account::new(first_id.clone())) .execute(&domain_owner, &mut tx) .expect("register first account"); Register::account(Account::new(second_id.clone())) .execute(&domain_owner, &mut tx) .expect("register second account"); seed_account_alias_lease(&mut tx, &first_id, &alias); EnsureTestAccountAliasBinding { account: first_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&domain_owner, &mut tx) .expect("seed alias on first account"); seed_account_alias_lease(&mut tx, &second_id, &alias); let error = EnsureTestAccountAliasBinding { account: second_id.clone(), alias: Some(alias.clone()), lease_expiry_ms: None, } .execute(&registrar, &mut tx) .expect_err("global registrar must use an explicit CAS rebind operation"); assert!(instruction_error_contains(&error, "alias.binding.conflict")); domain_isi_exact_check!(eq => tx.world.account_aliases.get(&alias), Some(&first_id), "conflicting setup must preserve the existing binding"); domain_isi_exact_check!(eq => tx.world .account(&first_id) .expect("first account should exist") .label(), None, "an additional alias conflict must not alter primary state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0045, "register_account_rejects_phone_like_label", "domain.rs", 47, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e8048b739820d392542a485899c915c7db06f4387ebad2b3a0cea4c0d1b279b2", "6b89a2083307843fc36141e65a7fb711f849bb031bda5b57a4a071b3e2f97e8c", 1 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let account_label = alias_in_domain(&domain_id, "+819398553445".parse::<Name>().unwrap()); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let new_account = Account::new(account_id.clone()).with_label(Some(account_label)); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let err = Register::account(new_account) .execute(&authority, &mut tx) .expect_err("phone-like label should be rejected"); domain_isi_exact_check!(bool => err.to_string().contains("raw PII"), "error should mention raw PII: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0046, "transfer_domain_rejects_authority_without_ownership", "domain.rs", 48, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e282d8e9061baa082cab09926b2d4dca7d2c177c26a3148a0f40036cb13c0e3a", "e2726555f9599e5528da67c678b69d69dffbb41ce5ade74ab29fa4b55b954e49", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let users_domain_id: DomainId = DomainId::try_new("users", "universal").expect("users domain id"); let transferred_domain_id: DomainId = DomainId::try_new("foo", "universal").expect("foo domain id"); let user1 = AccountId::new(checked_keypair().public_key().clone()); let user2 = AccountId::new(checked_keypair().public_key().clone()); let authority_domain: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id"); seed_domain(&mut state, &authority_domain, &authority); seed_account(&mut state, &authority, &authority_domain); seed_domain(&mut state, &users_domain_id, &user1); seed_domain(&mut state, &transferred_domain_id, &user1); seed_account(&mut state, &user1, &users_domain_id); seed_account(&mut state, &user2, &users_domain_id); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let err = Transfer::domain(user1.clone(), transferred_domain_id.clone(), user2) .execute(&authority, &mut tx) .expect_err("transfer must fail for authority that does not own source or domain"); domain_isi_exact_check!(bool => err.to_string() .contains("Can't transfer domain of another account"), "unexpected transfer error: {err}"); domain_isi_exact_check!(eq => tx.world .domain(&transferred_domain_id) .expect("domain should still exist") .owned_by(), &user1); });

    core_domain_logical_case!(#[test] sync core_domain_case_0047, "transfer_domain_rejects_noncanonical_musubi_generation_before_owner_mutation", "domain.rs", 49, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "b79a32ad53b8ab6255684ec743af0a2cb8223484a0afcc21e1e449c3cabdfd1a", "55af88541f98f3c231e07e47ab4deb3964562bf9e7720221312aaf6c960846f0", 3 => { for generation in [0, 1] { let mut state = test_state(); let source = (*ALICE_ID).clone(); let destination = (*BOB_ID).clone(); let domain_id = DomainId::try_new("generation_guard", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &source); seed_account(&mut state, &source, &domain_id); seed_account(&mut state, &destination, &domain_id); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut transaction = block.transaction(); transaction .world .musubi_domain_ownership_generations_mut() .insert(domain_id.clone(), generation); let error = Transfer::domain(source.clone(), domain_id.clone(), destination.clone()) .execute(&source, &mut transaction) .expect_err("a noncanonical stored generation must fail before transfer"); domain_isi_exact_check!(bool => error .to_string() .contains("Musubi domain ownership generation is noncanonical"), "unexpected generation guard error: {error}"); domain_isi_exact_check!(eq => transaction .world .domain(&domain_id) .expect("domain remains registered") .owned_by(), &source); domain_isi_exact_check!(eq => transaction .world .musubi_domain_ownership_generations() .get(&domain_id), Some(&generation)); } });

    core_domain_logical_case!(#[test] sync core_domain_case_0048, "register_account_rejects_opaque_ids_without_uaid", "domain.rs", 50, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "7585b309a24af4e0de82574b4fe9b7442f9e590d20ef352d70c27505a10eba61", "4f34ae9cf4adc2c13028679338d3ce65c1eb90ac4d4202ff93e29619088e9c6c", 1 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("opaque", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let account_id = AccountId::new(checked_keypair().public_key().clone()); let opaque = OpaqueAccountId::from_hash(Hash::new("opaque::missing-uaid")); let new_account = NewAccount { id: account_id, metadata: Metadata::default(), label: None, uaid: None, opaque_ids: vec![opaque], }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let err = Register::account(new_account) .execute(&authority, &mut tx) .expect_err("opaque ids without UAID should be rejected"); domain_isi_exact_check!(bool => err.to_string() .contains("Opaque identifiers require a UAID"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0049, "register_account_rejects_duplicate_opaque_ids", "domain.rs", 51, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "2b01632ec8b4c1aed10c5836b6d469ee636572d5af30dd95ee51926d2278d1ef", "fca965345fe20f1b387564aa17307fe1b4c4868e837cbd3e72e13bbd23a265d3", 1 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("opaque", "dupes").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let account_id = AccountId::new(checked_keypair().public_key().clone()); let uaid = UniversalAccountId::from_hash(Hash::new("uaid::opaque-dupes")); let opaque = OpaqueAccountId::from_hash(Hash::new("opaque::dupe")); let new_account = NewAccount { id: account_id, metadata: Metadata::default(), label: None, uaid: Some(uaid), opaque_ids: vec![opaque, opaque], }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let err = Register::account(new_account) .execute(&authority, &mut tx) .expect_err("duplicate opaque ids should be rejected"); domain_isi_exact_check!(bool => err.to_string().contains("duplicate opaque identifier"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0050, "register_account_rejects_opaque_id_collisions", "domain.rs", 52, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "1cc7bd67acc9ab4bc480477dc656931ad5f3f88a55409a0f5b7d2863c8ee97be", "395ad51a0a0396c5e16724fa6d229f9768d23d75c546d499d6c450f7097deba3", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("opaque", "collide").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let opaque = OpaqueAccountId::from_hash(Hash::new("opaque::collide")); let first_id = AccountId::new(checked_keypair().public_key().clone()); let second_id = AccountId::new(checked_keypair().public_key().clone()); let first_uaid = UniversalAccountId::from_hash(Hash::new("uaid::opaque-collide-1")); let second_uaid = UniversalAccountId::from_hash(Hash::new("uaid::opaque-collide-2")); let first_account = NewAccount { id: first_id.clone(), metadata: Metadata::default(), label: None, uaid: Some(first_uaid), opaque_ids: vec![opaque], }; let second_account = NewAccount { id: second_id.clone(), metadata: Metadata::default(), label: None, uaid: Some(second_uaid), opaque_ids: vec![opaque], }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(first_account) .execute(&authority, &mut tx) .expect("register first account"); let err = Register::account(second_account) .execute(&authority, &mut tx) .expect_err("opaque id collisions should be rejected"); domain_isi_exact_check!(bool => err.to_string().contains("already bound to UAID"), "unexpected error: {err}"); domain_isi_exact_check!(eq => tx.world.opaque_uaids.get(&opaque), Some(&first_uaid), "opaque id should remain bound to first UAID"); domain_isi_exact_check!(bool => tx.world.accounts.get(&second_id).is_none(), "colliding account must not be inserted"); });

    #[test]
    fn register_account_rejects_disallowed_algorithms() {
        let mut state = test_state();
        let domain_id: DomainId = DomainId::try_new("disallowed", "curves").expect("domain id");
        let authority = (*ALICE_ID).clone();
        seed_domain(&mut state, &domain_id, &authority);
        {
            let mut guard = state.crypto.write();
            let mut cfg = (**guard).clone();
            cfg.allowed_signing = vec![Algorithm::Ed25519];
            cfg.allowed_curve_ids =
                iroha_config::parameters::defaults::crypto::derive_curve_ids_from_algorithms(
                    &cfg.allowed_signing,
                );
            *guard = Arc::new(cfg);
        }

        let secp_pair = checked_keypair_with_algorithm(Algorithm::Secp256k1);
        let account_id = AccountId::new(secp_pair.public_key().clone());
        let new_account = Account::new(account_id.clone());

        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut tx = block.transaction();
        let err = Register::account(new_account)
            .execute(&authority, &mut tx)
            .expect_err("registration with disallowed algorithm must fail");
        let err_string = err.to_string();
        domain_isi_exact_check!(bool => err_string.contains("crypto.allowed_signing"), "error should reference allowed_signing gating: {err_string}");
    }

    #[cfg(feature = "bls")]
    #[test]
    fn register_account_allows_bls_even_when_not_in_allowed_signing() {
        let mut state = test_state();
        let domain_id: DomainId = DomainId::try_new("bls", "allowed").expect("domain id");
        let authority = (*ALICE_ID).clone();
        seed_domain(&mut state, &domain_id, &authority);

        {
            let mut guard = state.crypto.write();
            let mut cfg = (**guard).clone();
            cfg.allowed_signing = vec![Algorithm::Ed25519];
            cfg.allowed_curve_ids =
                iroha_config::parameters::defaults::crypto::derive_curve_ids_from_algorithms(
                    &cfg.allowed_signing,
                );
            *guard = Arc::new(cfg);
        }

        let bls_pair = checked_keypair_with_algorithm(Algorithm::BlsNormal);
        let account_id = AccountId::new(bls_pair.public_key().clone());
        let new_account = Account::new(account_id.clone());

        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut tx = block.transaction();
        Register::account(new_account)
            .execute(&authority, &mut tx)
            .expect("BLS controllers should be allowed for consensus accounts");
    }

    #[test]
    fn register_account_rejects_disallowed_curve_ids() {
        let mut state = test_state();
        let domain_id: DomainId = DomainId::try_new("restricted", "curves").expect("domain id");
        let authority = (*ALICE_ID).clone();
        seed_domain(&mut state, &domain_id, &authority);

        {
            let mut guard = state.crypto.write();
            let mut cfg = (**guard).clone();
            cfg.allowed_curve_ids.clear();
            *guard = Arc::new(cfg);
        }

        let keypair = checked_keypair();
        let account_id = AccountId::new(keypair.public_key().clone());
        let new_account = Account::new(account_id.clone());

        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut tx = block.transaction();
        let err = Register::account(new_account)
            .execute(&authority, &mut tx)
            .expect_err("registration with disallowed curve ids must fail");
        let err_string = err.to_string();
        domain_isi_exact_check!(bool => err_string.contains("crypto.curves.allowed_curve_ids"), "error should reference curve gating: {err_string}");
    }

    core_domain_logical_case!(#[test] sync core_domain_case_0051, "register_account_updates_space_directory_bindings", "domain.rs", 56, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "de38c3626a843444e4aa91e1c23e72a2fec03da63870c9cc5aa8f157e1d003e7", "b2972fe547fc28c6de918a76f69de31ca0bcb63c51e7b2d118a4225ec2286c1f", 1 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("spaces", "bindings").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::register_bindings")); let dataspace = DataSpaceId::new(17); seed_manifest_record(&mut state.world, uaid, dataspace, |record| { record.lifecycle.mark_activated(5); }); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let new_account = NewAccount::new(account_id.clone()).with_uaid(Some(uaid)); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(new_account) .execute(&authority, &mut tx) .expect("register account with UAID"); tx.apply(); block.commit().unwrap(); let view = state.view(); let bindings = view .world() .uaid_dataspaces() .get(&uaid) .expect("bindings exist after registration"); let dataspace_entry = bindings .iter() .find(|(id, _)| **id == dataspace) .expect("dataspace should be present"); domain_isi_exact_check!(bool => dataspace_entry.1.contains(&account_id), "account must be bound to dataspace"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0052, "register_account_rejects_duplicate_uaid", "domain.rs", 57, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "d25e3ce3dc2f76851b144cb7427c8a9e92417cbefd99450890ddefa9ecb60b3a", "581aa1dfcbe20096716af4fa5340185008b557d052c07e2479442c090181511c", 4 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("uaid", "duplicates").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::duplicate")); let first_keypair = checked_keypair(); let first_id = AccountId::new(first_keypair.public_key().clone()); let first_account = NewAccount::new(first_id.clone()).with_uaid(Some(uaid)); let second_keypair = checked_keypair(); let second_id = AccountId::new(second_keypair.public_key().clone()); let second_account = NewAccount::new(second_id.clone()).with_uaid(Some(uaid)); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(first_account) .execute(&authority, &mut tx) .expect("register first account"); let err = Register::account(second_account) .execute(&authority, &mut tx) .expect_err("duplicate UAID must be rejected"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("UAID"), "error should reference UAID conflict: {err_string}"); domain_isi_exact_check!(eq => tx.world.uaid_accounts.get(&uaid), Some(&first_id), "UAID index must retain the first account"); domain_isi_exact_check!(bool => tx.world.accounts.get(&second_id).is_none(), "duplicate account should not be inserted"); tx.apply(); block.commit().expect("commit block"); let view = state.view(); assert_eq!(view.world().uaid_accounts().get(&uaid), Some(&first_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0053, "unregister_account_removes_space_directory_bindings", "domain.rs", 58, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "4fbbca32fd357caf8aa43308e1ac8e9033d5a7f08010d53874a61293cc24412d", "bd27f786fc17110ecb75b0efcbdd2f4420bf29b085a577d16140819540549333", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("spaces", "cleanup").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::unregister_bindings")); let dataspace = DataSpaceId::new(21); seed_manifest_record(&mut state.world, uaid, dataspace, |record| { record.lifecycle.mark_activated(3); }); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let new_account = NewAccount::new(account_id.clone()).with_uaid(Some(uaid)); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(new_account) .execute(&authority, &mut tx) .expect("register account"); Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect("unregister account"); tx.apply(); block.commit().unwrap(); let view = state.view(); domain_isi_exact_check!(bool => view.world().uaid_dataspaces().get(&uaid).is_none(), "bindings should be removed after account deletion"); domain_isi_exact_check!(bool => view.world().uaid_accounts().get(&uaid).is_none(), "UAID index should be cleared after account deletion"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0054, "unregister_account_removes_owned_nfts_and_asset_metadata", "domain.rs", 59, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e44b89ab627a0fcfef8d6320184a47ef82d044c7cf090121d6b4a13585d7fa18", "725afbeadd32fbbf0c64d342a05e1e1b1584780d6d627dd64e99df9beda4b3ac", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("cleanup", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let other_domain_id: DomainId = DomainId::try_new("other", "world").expect("domain id"); seed_domain(&mut state, &other_domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let asset_def_id: AssetDefinitionId = AssetDefinitionId::derive_from_components(domain_id.clone(), "rose".parse().unwrap()); Register::asset_definition({ let __asset_definition_id = asset_def_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "rose".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); let asset_id = AssetId::new(asset_def_id.clone(), account_id.clone()); let quantity = Quantity::from(5_u32); let asset = Asset::new(asset_id.clone(), quantity.clone()); let (asset_id, asset_value) = asset.into_key_value(); tx.world.assets.insert(asset_id.clone(), asset_value); tx.world.track_asset_holder(&asset_id); tx.world .increase_asset_total_amount(&asset_def_id, &quantity) .expect("fixture asset total must match the inserted balance"); let key: Name = "tag".parse().unwrap(); let value = Json::from(norito::json!("owned")); let mut metadata = Metadata::default(); metadata.insert(key, value); tx.world.asset_metadata.insert(asset_id.clone(), metadata); let nft_id = NftId::new(other_domain_id.clone(), "dragon".parse().unwrap()); let nft = Nft { id: nft_id.clone(), content: Metadata::default(), owned_by: account_id.clone(), }; let (nft_id, nft_value) = nft.into_key_value(); tx.world.insert_nft_entry(nft_id.clone(), nft_value); tx.nexus.fees.fee_sink_account_id = authority.to_string(); tx.nexus.staking.stake_escrow_account_id = authority.to_string(); tx.nexus.staking.slash_sink_account_id = authority.to_string(); Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect("unregister account"); domain_isi_exact_check!(bool => tx.world.assets.get(&asset_id).is_none(), "asset should be removed"); domain_isi_exact_check!(bool => tx.world.asset_metadata.get(&asset_id).is_none(), "asset metadata should be removed with asset"); domain_isi_exact_check!(bool => tx.world.nfts.get(&nft_id).is_none(), "owned NFT should be removed"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0055, "unregister_account_removes_foreign_nft_permissions_from_accounts_and_roles", "domain.rs", 60, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "5314803625d687bf57901b13d063921c6430f8058311413d1992a3cb9fd42e14", "d591a1726f0c818d0297c2f6f3217be8a812638a866789d2930ed4df0e3f57bf", 6 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("cleanup", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let foreign_domain_id: DomainId = DomainId::try_new("foreign", "world").expect("domain id"); seed_domain(&mut state, &foreign_domain_id, &authority); let holder_domain: DomainId = DomainId::try_new("holders", "world").expect("domain id"); seed_domain(&mut state, &holder_domain, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let holder_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register target account"); Register::account(NewAccount::new(holder_id.clone())) .execute(&authority, &mut tx) .expect("register holder account"); let nft_id = NftId::new(foreign_domain_id, "dragon".parse().unwrap()); let nft = Nft { id: nft_id.clone(), content: Metadata::default(), owned_by: account_id.clone(), }; let (nft_id, nft_value) = nft.into_key_value(); tx.world.insert_nft_entry(nft_id.clone(), nft_value); let permission: Permission = iroha_executor_data_model::permission::nft::CanTransferNft { nft: nft_id.clone(), } .into(); Grant::account_permission(permission.clone(), holder_id.clone()) .execute(&authority, &mut tx) .expect("grant permission to holder"); let role_id: RoleId = "NFT_CLEANUP".parse().expect("role id"); Register::role(Role::new(role_id.clone(), holder_id.clone())) .execute(&authority, &mut tx) .expect("register role"); Grant::role_permission(permission.clone(), role_id.clone()) .execute(&authority, &mut tx) .expect("grant permission to role"); domain_isi_exact_check!(bool => tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| perms.contains(&permission)), "holder should have permission before unregister"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => role.permissions().any(|perm| perm == &permission), "role should include permission before unregister"); Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect("unregister account"); domain_isi_exact_check!(bool => tx.world.nfts.get(&nft_id).is_none(), "foreign-domain NFT owned by removed account should be removed"); domain_isi_exact_check!(bool => !tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| perms.contains(&permission)), "holder permission should be removed"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => !role.permissions().any(|perm| perm == &permission), "role permission should be removed"); domain_isi_exact_check!(bool => !role.permission_epochs().contains_key(&permission), "permission epochs should be pruned"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0056, "unregister_account_rejects_when_account_owns_domain", "domain.rs", 61, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "0592e2659c02cf18c69d183dddbb8c17faebecba42173e3f4706267626c93248", "f689ec4874af307e6f436a4bf08552f2cad7339fc8cade33d29b1459547e258d", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let external_domain: DomainId = DomainId::try_new("external", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); seed_domain(&mut state, &external_domain, &account_id); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account owning a domain must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("owns domain"), "error should explain ownership conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0057, "unregister_account_rejects_immutable_governance_lock_custody_after_config_change", "domain.rs", 62, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "c3d995dc0885b4e51959a5137f4ff2367b026230eb060eef56fdc043a53dbe5c", "e98a83e7a6653f87ffc89aa9d302c41a6e67e6ae8e4d763d87926a74ca639887", 2 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let custody_account = AccountId::new(checked_keypair().public_key().clone()); let owner = (*BOB_ID).clone(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(custody_account.clone())) .execute(&authority, &mut tx) .expect("register retained custody account"); let mut locks = GovernanceLocksForReferendum::default(); locks.locks.insert( owner.clone(), GovernanceLockRecord { owner, amount: Quantity::from(150_u32), slashed: Quantity::zero(), expiry_height: 10, direction: 0, duration_blocks: 3_600, custody: Some(GovernanceLockCustody { escrowed: true, asset_definition_id: tx.gov.voting_asset_id.clone(), bond_escrow_account: custody_account.clone(), slash_receiver_account: custody_account.clone(), }), }, ); tx.world .put_governance_locks("retained-account-custody".to_owned(), locks); tx.gov.bond_escrow_account = authority.clone(); tx.gov.slash_receiver_account = authority.clone(); let err = Unregister::account(custody_account.clone()) .execute(&authority, &mut tx) .expect_err("immutable lock custody account must remain registered"); domain_isi_exact_check!(bool => err.to_string() .contains("retained by immutable governance lock custody"), "error should identify retained lock custody: {err}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&custody_account).is_some(), "custody account must remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0058, "unregister_account_rejects_zero_lock_validation_fee_proposal_custody_after_config_change", "domain.rs", 63, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "3ea0a3017b84c702af089f6d48dc07d9831882db8061f3a8c77be83f4252a4c3", "01cd1b37e48b851e3045b7491e4f9a8dd44857385cde4028943fc88efa84f778", 3 => { for fixture_kind in [ ValidationFeeProposalFixtureKind::Policy, ValidationFeeProposalFixtureKind::PayoutLifecycle, ] { for status in [ GovernanceProposalStatus::Proposed, GovernanceProposalStatus::Approved, ] { let state = test_state(); let authority = (*ALICE_ID).clone(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let targets = register_validation_fee_unregister_targets(&authority, &mut tx); let rules = validation_fee_unregister_rules(&targets); let proposal_id = insert_validation_fee_unregister_proposal( &mut tx, fixture_kind, status, &rules, ); domain_isi_exact_check!(bool => tx.world.governance_locks.iter().next().is_none(), "zero-lock regression fixture must not rely on ballot custody"); drift_validation_fee_governance_config(&mut tx); assert_validation_fee_governance_config_drift(&tx, &rules); for (reference, account_id) in [ ("bond escrow", &targets.bond_escrow_account), ("slash receiver", &targets.slash_receiver_account), ] { let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err( "retained validation-fee proposal custody must block account removal", ); assert!( err.to_string() .contains("retained by immutable validation-fee proposal custody"), "{fixture_kind:?} {status:?} proposal {proposal_id:?} must retain its \
                         {reference} account without locks: {err}" ); domain_isi_exact_check!(bool => tx.world.accounts.get(account_id).is_some(), "{reference} account must remain after rejected unregister"); } } } });

    core_domain_logical_case!(#[test] sync core_domain_case_0059, "unregister_asset_definition_rejects_zero_lock_validation_fee_proposal_rules_after_config_change", "domain.rs", 64, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "4f75f0976fdf1cab9c5932a4293802cd8af325a9a5eefc8590eb4b0e4ed0c180", "8713922b4abfe3e94438782180205a6a3ae4519d5bb7d763081b85d75d2f31fb", 3 => { for fixture_kind in [ ValidationFeeProposalFixtureKind::Policy, ValidationFeeProposalFixtureKind::PayoutLifecycle, ] { for status in [ GovernanceProposalStatus::Proposed, GovernanceProposalStatus::Approved, ] { let state = test_state(); let authority = (*ALICE_ID).clone(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let targets = register_validation_fee_unregister_targets(&authority, &mut tx); let rules = validation_fee_unregister_rules(&targets); let proposal_id = insert_validation_fee_unregister_proposal( &mut tx, fixture_kind, status, &rules, ); domain_isi_exact_check!(bool => tx.world.governance_locks.iter().next().is_none(), "zero-lock regression fixture must not rely on ballot custody"); drift_validation_fee_governance_config(&mut tx); assert_validation_fee_governance_config_drift(&tx, &rules); let err = Unregister::asset_definition(targets.voting_asset_id.clone()) .execute(&authority, &mut tx) .expect_err( "retained validation-fee proposal rules must block asset-definition removal", ); assert!( err.to_string() .contains("retained by immutable validation-fee proposal custody"), "{fixture_kind:?} {status:?} proposal {proposal_id:?} must retain its voting \
                     asset without locks: {err}" ); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&targets.voting_asset_id) .is_some(), "voting asset definition must remain after rejected unregister"); } } });

    core_domain_logical_case!(#[test] sync core_domain_case_0060, "unregister_domain_rejects_zero_lock_validation_fee_proposal_rules_after_config_change", "domain.rs", 65, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "899aad2a96b4b611f1b2530a40976105c7bda2b56762e857869e7b6ad55b3708", "3129d966cf91efbef4601bc695152447f25068be8c3fcdc89cd8741aaac2c745", 4 => { for fixture_kind in [ ValidationFeeProposalFixtureKind::Policy, ValidationFeeProposalFixtureKind::PayoutLifecycle, ] { for status in [ GovernanceProposalStatus::Proposed, GovernanceProposalStatus::Approved, ] { let state = test_state(); let authority = (*ALICE_ID).clone(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let targets = register_validation_fee_unregister_targets(&authority, &mut tx); let rules = validation_fee_unregister_rules(&targets); let proposal_id = insert_validation_fee_unregister_proposal( &mut tx, fixture_kind, status, &rules, ); domain_isi_exact_check!(bool => tx.world.governance_locks.iter().next().is_none(), "zero-lock regression fixture must not rely on ballot custody"); drift_validation_fee_governance_config(&mut tx); assert_validation_fee_governance_config_drift(&tx, &rules); let err = Unregister::domain(targets.domain_id.clone()) .execute(&authority, &mut tx) .expect_err( "domain removal must retain validation-fee proposal rule references", ); assert!( err.to_string() .contains("retained by immutable validation-fee proposal custody"), "{fixture_kind:?} {status:?} proposal {proposal_id:?} must retain its voting \
                     asset domain without locks: {err}" ); domain_isi_exact_check!(bool => tx.world.domains.get(&targets.domain_id).is_some(), "referenced domain must remain after rejected unregister"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&targets.voting_asset_id) .is_some(), "referenced asset definition must remain after rejected domain unregister"); } } });

    core_domain_logical_case!(#[test] sync core_domain_case_0061, "unregister_account_removes_account_read_permissions_from_accounts_and_roles", "domain.rs", 66, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "3b4fc9f2d9166b252f129a8d833a35b53db14fa2755f4e5aecbe6a07e74eb569", "b1653e34c96e4b94c464bd8e8da60a0472a3e8d7fb266d7e5ce1dd52d654027c", 6 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("cleanup", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let holder_domain: DomainId = DomainId::try_new("holders", "world").expect("domain id"); seed_domain(&mut state, &holder_domain, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let holder_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register target account"); Register::account(NewAccount::new(holder_id.clone())) .execute(&authority, &mut tx) .expect("register holder account"); let permission: Permission = iroha_executor_data_model::permission::query::CanReadAccountData { account: account_id.clone(), } .into(); domain_isi_exact_check!(bool => iroha_executor_data_model::permission::query::CanReadAccountData::try_from(&permission) .is_ok(), "permission should decode as CanReadAccountData"); Grant::account_permission(permission.clone(), holder_id.clone()) .execute(&authority, &mut tx) .expect("grant permission to holder"); let role_id: RoleId = "ACCOUNT_CLEANUP".parse().expect("role id"); Register::role(Role::new(role_id.clone(), holder_id.clone())) .execute(&authority, &mut tx) .expect("register role"); Grant::role_permission(permission.clone(), role_id.clone()) .execute(&authority, &mut tx) .expect("grant permission to role"); domain_isi_exact_check!(bool => tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| perms.contains(&permission)), "holder should have permission before unregister"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => role.permissions().any(|perm| perm == &permission), "role should include permission before unregister"); Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect("unregister account"); domain_isi_exact_check!(bool => !tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| perms.contains(&permission)), "holder permission should be removed"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => !role.permissions().any(|perm| perm == &permission), "role permission should be removed"); domain_isi_exact_check!(bool => !role.permission_epochs().contains_key(&permission), "permission epochs should be pruned"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0062, "unregister_account_removes_citizen_service_permissions_from_accounts_and_roles", "domain.rs", 67, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "3127945d0a9750044988676ca859ca8e766e90a4f8c64db29d7065a53266799f", "8f17f652e66ad35fb45fe0b920d6b84e599996a2042d21ee0d4c040ce8106e0f", 5 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("cleanup", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let holder_domain: DomainId = DomainId::try_new("holders", "world").expect("domain id"); seed_domain(&mut state, &holder_domain, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let holder_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register target account"); Register::account(NewAccount::new(holder_id.clone())) .execute(&authority, &mut tx) .expect("register holder account"); let permission: Permission = iroha_executor_data_model::permission::governance::CanRecordCitizenService { owner: account_id.clone(), } .into(); Grant::account_permission(permission.clone(), holder_id.clone()) .execute(&authority, &mut tx) .expect("grant permission to holder"); let role_id: RoleId = "CITIZEN_SERVICE_CLEANUP".parse().expect("role id"); Register::role(Role::new(role_id.clone(), holder_id.clone())) .execute(&authority, &mut tx) .expect("register role"); Grant::role_permission(permission.clone(), role_id.clone()) .execute(&authority, &mut tx) .expect("grant permission to role"); domain_isi_exact_check!(bool => tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| perms.contains(&permission)), "holder should have permission before unregister"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => role.permissions().any(|perm| perm == &permission), "role should include permission before unregister"); Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect("unregister account"); domain_isi_exact_check!(bool => !tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| perms.contains(&permission)), "holder permission should be removed"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => !role.permissions().any(|perm| perm == &permission), "role permission should be removed"); domain_isi_exact_check!(bool => !role.permission_epochs().contains_key(&permission), "permission epochs should be pruned"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0063, "unregister_account_removes_permissions_for_deleted_account", "domain.rs", 68, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "50d20c6cfffa74432ef62eb0979cf20c88b4f94d8446f8f2a2b4c83ddef96240", "8eac0d5c1345b748fd7c508e458ef2a7ffb82eb8771a6a26b5324ec08b7aac81", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("cleanup", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let retained_domain: DomainId = DomainId::try_new("retained", "world").expect("domain id"); seed_domain(&mut state, &retained_domain, &authority); let holder_domain: DomainId = DomainId::try_new("holders", "world").expect("domain id"); seed_domain(&mut state, &holder_domain, &authority); let keypair = checked_keypair(); let target_id = AccountId::new(keypair.public_key().clone()); let holder_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(target_id.clone())) .execute(&authority, &mut tx) .expect("register target account"); Register::account(NewAccount::new(holder_id.clone())) .execute(&authority, &mut tx) .expect("register holder account"); let permission: Permission = iroha_executor_data_model::permission::account::CanModifyAccountMetadata { account: target_id.clone(), } .into(); Grant::account_permission(permission.clone(), holder_id.clone()) .execute(&authority, &mut tx) .expect("grant permission to holder"); let role_id: RoleId = "CROSS_DOMAIN_PRESERVE".parse().expect("role id"); Register::role(Role::new(role_id.clone(), holder_id.clone())) .execute(&authority, &mut tx) .expect("register role"); Grant::role_permission(permission.clone(), role_id.clone()) .execute(&authority, &mut tx) .expect("grant permission to role"); Unregister::account(target_id.clone()) .execute(&authority, &mut tx) .expect("unregister target account"); domain_isi_exact_check!(bool => !tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| perms.contains(&permission)), "holder permission for removed subject should be pruned"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => !role.permissions().any(|perm| perm == &permission), "role permission for removed subject should be pruned"); domain_isi_exact_check!(bool => !role.permission_epochs().contains_key(&permission), "permission epoch should be pruned for removed subject"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0064, "unregister_account_rejects_when_account_owns_asset_definition", "domain.rs", 69, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "81dd80099e8e24a2264bfc62d86326f516ebe844383a90141e5faacc8ab0dad6", "1bdb4712f5c27af42773ebcd531909e1056c64de08192c485c39b9a235786bdd", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let asset_def_id: AssetDefinitionId = AssetDefinitionId::derive_from_components(domain_id.clone(), "bond".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); Register::asset_definition({ let __asset_definition_id = asset_def_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "bond".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.world .asset_definition_mut(&asset_def_id) .expect("definition exists") .set_owned_by(account_id.clone()); tx.world .replace_asset_definition_owner_index(&asset_def_id, &authority, &account_id); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account owning an asset definition must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("owns asset definition"), "error should explain ownership conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0065, "unregister_account_rejects_when_account_has_contract_deployment_nonce_state", "domain.rs", 70, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "6d5233bad7c2d5dc10769721b64d9ac8d0ae9710275e23cc397d44d50d7d533d", "ee3b0503f9f5a99585f1b7bb1caca04ebe0114faaae0569a9b6f5c36f3a00422", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("contract_deployer", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let nonce_key: Name = iroha_data_model::smart_contract::CONTRACT_DEPLOY_NONCE_METADATA_KEY .parse() .expect("contract deployment nonce key"); tx.world .account_mut(&account_id) .expect("registered account") .insert(nonce_key.clone(), Json::new(1_u64)); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("contract deployer identity must retain its monotonic nonce state"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("contract deployment nonce state") && err_string.contains("address monotonicity"), "error should explain the deployment replay invariant: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account and nonce must remain after rejected unregister"); domain_isi_exact_check!(eq => tx.world .account(&account_id) .expect("account remains") .metadata() .get(&nonce_key), Some(&Json::new(1_u64)), "deployment nonce must remain unchanged"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0066, "unregister_account_rejects_when_account_is_governance_bond_escrow_account", "domain.rs", 71, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "9cc5b75dc912a5ab3d705298d26a89a8538c610bf2339ff17a96e43e0fe346cc", "59493aa48ee7233442bc062565acb02132c74de678e2d3393f661e07102b0673", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.gov.bond_escrow_account = account_id.clone(); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("governance bond escrow account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("governance bond escrow account"), "error should explain governance bond escrow conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0067, "unregister_account_rejects_when_account_is_governance_viral_incentive_pool_account", "domain.rs", 72, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "b0901742e2ad9c0431be9b67e3f947da3a794eaaf6d451f77c34959d8b2ba5de", "c7aaeec9dd16384ee1b5a6b93566506c41016b6a0bbc464fccfa2b3ca58b306f", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.gov.viral_incentives.incentive_pool_account = account_id.clone(); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("governance viral incentive pool account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("governance viral incentive pool account"), "error should explain governance viral incentive pool conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0068, "unregister_account_rejects_when_account_is_oracle_reward_pool", "domain.rs", 73, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "3c0169bf619aef7fbe0193c56e8d60ccc9e481ac097af308ce467edf619232a7", "9f53aaf5447c2929224ba1ad82e12c6df09631d443e7aed5bdd4699e562a7e22", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.oracle.economics.reward_pool = account_id.clone(); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("oracle reward pool account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("oracle reward pool account"), "error should explain oracle reward-pool conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0069, "unregister_account_rejects_when_account_is_nexus_fee_sink_account", "domain.rs", 74, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "4ce6c4dd4139007d883d3b5a05dbbf8e7a1cae0fda55b41b3c3b0f0fefffbd67", "af40c1231db2652854bb9ed8189434feefc9035ebc81634f3c0072a903273c28", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let helper_account_id = AccountId::new(checked_keypair().public_key().clone()); Register::account(NewAccount::new(helper_account_id.clone())) .execute(&authority, &mut tx) .expect("register helper account"); tx.nexus.fees.fee_sink_account_id = account_id.to_string(); tx.nexus.staking.stake_escrow_account_id = helper_account_id.to_string(); tx.nexus.staking.slash_sink_account_id = helper_account_id.to_string(); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("nexus fee sink account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("nexus fee sink account"), "error should explain nexus fee-sink conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0070, "unregister_account_rejects_when_nexus_fee_sink_account_is_configured", "domain.rs", 75, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "82a864c0d232298acdcf814efd43a149310b910a9869241abaed851c6feeae45", "c42cef69f04c2e9811c87de330005e0a97f351ff2bbcd51b3cd33b0ee0c9b200", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let sink_domain: DomainId = DomainId::try_new("sink", "world").expect("domain id"); let remove_domain: DomainId = DomainId::try_new("remove", "world").expect("domain id"); seed_domain(&mut state, &sink_domain, &authority); seed_domain(&mut state, &remove_domain, &authority); let account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register configured account"); tx.nexus.fees.fee_sink_account_id = account_id.to_string(); tx.nexus.staking.stake_escrow_account_id = account_id.to_string(); tx.nexus.staking.slash_sink_account_id = account_id.to_string(); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("configured account must remain protected"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("nexus fee sink account"), "error should explain nexus fee-sink conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "configured sink account should remain"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0071, "unregister_account_rejects_when_nexus_fee_sink_literal_is_invalid", "domain.rs", 76, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "84115d49bac527ef89185744cfe2208a72180befb8c0c58838de5a2f82be2745", "5c9d261b7800a906efdebc6bcbb3ef5e48ba4096a2d3714dc0942167fcd258e2", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.nexus.fees.fee_sink_account_id = "not-an-account-literal".to_owned(); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("invalid nexus fee sink literal must fail closed"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("invalid nexus.fees.fee_sink_account_id account literal"), "error should explain invalid nexus fee-sink literal: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0072, "unregister_account_allows_unrelated_account_when_fee_sink_is_different_account", "domain.rs", 77, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "740baeb5b2592cba5f5f8f68541579c43f5cae8ca3c82f9a4b843f0eb250885d", "7ec999e415b49a6f34c0b9f727b7db9f64a916396e03ab0246afb098a691e76b", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let remove_domain: DomainId = DomainId::try_new("remove", "world").expect("domain id"); let sink_domain: DomainId = DomainId::try_new("sink", "world").expect("domain id"); seed_domain(&mut state, &remove_domain, &authority); seed_domain(&mut state, &sink_domain, &authority); let remove_account_id = AccountId::new(checked_keypair().public_key().clone()); let sink_account_id = AccountId::new(checked_keypair().public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(sink_account_id.clone())) .execute(&authority, &mut tx) .expect("register sink account"); Register::account(NewAccount::new(remove_account_id.clone())) .execute(&authority, &mut tx) .expect("register removal candidate account"); tx.nexus.fees.fee_sink_account_id = sink_account_id.to_string(); Unregister::account(remove_account_id.clone()) .execute(&authority, &mut tx) .expect("unrelated account should not be blocked by the configured sink account"); domain_isi_exact_check!(bool => tx.world.accounts.get(&remove_account_id).is_none(), "removal candidate should be deleted"); domain_isi_exact_check!(bool => tx.world.accounts.get(&sink_account_id).is_some(), "configured sink account should remain"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0073, "unregister_account_rejects_when_account_is_nexus_staking_escrow_account", "domain.rs", 78, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "5ea72ea7c344eadda7d25091f01717a7ae29b6f45823cca8b9c53ff4981a1c0d", "47a84747f6e6b38f53e55cb8dac852f8076e669688060006b76a71ca9e37f22d", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let helper_account_id = AccountId::new(checked_keypair().public_key().clone()); Register::account(NewAccount::new(helper_account_id.clone())) .execute(&authority, &mut tx) .expect("register helper account"); tx.nexus.fees.fee_sink_account_id = helper_account_id.to_string(); tx.nexus.staking.stake_escrow_account_id = account_id.to_string(); tx.nexus.staking.slash_sink_account_id = helper_account_id.to_string(); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("nexus staking escrow account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("nexus staking escrow account"), "error should explain nexus staking-escrow conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0074, "unregister_account_rejects_when_account_is_nexus_staking_slash_sink_account", "domain.rs", 79, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "a97ed28981dc0b9b9565e159eccd3ce3b5a8f6d3fcc0808940ce974992fcc914", "872e16fccfd18706d0315206fcd2757c4e438f31b86763ada58121ed3d449b15", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let helper_account_id = AccountId::new(checked_keypair().public_key().clone()); Register::account(NewAccount::new(helper_account_id.clone())) .execute(&authority, &mut tx) .expect("register helper account"); tx.nexus.fees.fee_sink_account_id = helper_account_id.to_string(); tx.nexus.staking.stake_escrow_account_id = helper_account_id.to_string(); tx.nexus.staking.slash_sink_account_id = account_id.to_string(); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("nexus staking slash sink account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("nexus staking slash sink account"), "error should explain nexus staking slash-sink conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0075, "unregister_account_rejects_when_account_is_offline_escrow_account", "domain.rs", 80, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "407bd5c1dc98e4f693bcc0e866e812a8a091f4addf8f15d74242cb3977d477bf", "6e9c23e684c211df3becd88e8107b0d155d8c3d3a8dc9ed45e2e6fe81cbd9cf7", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let asset_definition_id = AssetDefinitionId::derive_from_components(domain_id.clone(), "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.settlement .offline .escrow_accounts .insert(asset_definition_id, account_id.clone()); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("offline escrow account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("offline escrow account"), "error should explain offline escrow conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0076, "unregister_account_rejects_live_offline_escrow_after_transaction_boundary", "domain.rs", 81, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "a00846d2fb4ce634b6b117c3066cec1160e3c1fb0fe4006c492a710b8184e6ff", "c9dcca30df8cf1e403db0cb00875cb7c9de8338ac6e5ff47711944d83b2c8db6", 4 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components( domain_id, "usd".parse().expect("asset definition name"), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let escrow_account_id; let escrow_asset_id; { let mut first_tx = block.transaction(); Register::asset_definition({ let asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( asset_definition_id, "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut first_tx) .expect("register asset definition"); let asset_definition = first_tx .world .asset_definition(&asset_definition_id) .expect("registered asset definition"); super::isi::ensure_offline_escrow_account(&asset_definition, &authority, &mut first_tx) .expect("materialize deterministic offline escrow account"); escrow_account_id = super::isi::offline_escrow_account_id(first_tx.network_id(), &asset_definition_id); escrow_asset_id = AssetId::new(asset_definition_id.clone(), escrow_account_id.clone()); Mint::asset_quantity(5_u32, escrow_asset_id.clone()) .execute(&authority, &mut first_tx) .expect("mint live offline escrow backing"); first_tx.apply(); } let mut second_tx = block.transaction(); domain_isi_exact_check!(bool => second_tx.settlement.offline.escrow_accounts.is_empty(), "transaction-local escrow bindings must not be required for protection"); let err = Unregister::account(escrow_account_id.clone()) .execute(&authority, &mut second_tx) .expect_err("live offline escrow backing must survive account unregistration"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("offline escrow account"), "error should explain the live offline escrow conflict: {err_string}"); domain_isi_exact_check!(bool => second_tx.world.accounts.get(&escrow_account_id).is_some(), "offline escrow account should remain after rejected unregister"); domain_isi_exact_check!(eq => second_tx .world .asset(&escrow_asset_id) .expect("offline escrow backing should remain") .value() .as_ref() .clone(), Quantity::from(5_u32),); });

    core_domain_logical_case!(#[test] sync core_domain_case_0077, "ordinary_metadata_does_not_reserve_an_offline_escrow_account", "domain.rs", 82, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "c5410311782dfd832d36d1cc144e6ed5989b4686e0c5c3b0eefe14930aec3f3b", "463f3d0c64fc1d67320f4f24c74d0fcc751c3db2bf6929f7a8ae7f8a3a10ef69", 2 => { let chain_id = ChainId::from("offline-escrow-testnet"); let network_id = iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::< iroha_data_model::block::BlockHeader, >::from_untyped_unchecked( iroha_crypto::Hash::new(b"offline-escrow-test-network"), )); let domain_id: DomainId = DomainId::try_new("offline", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); let asset_definition_id = AssetDefinitionId::derive_from_components( domain_id.clone(), "usd".parse().expect("asset definition name"), ); let escrow_account_id = iroha_data_model::offline::offline_escrow_account_id(&network_id, &asset_definition_id); let mut metadata = Metadata::default(); metadata.insert( "offline.enabled".parse().expect("legacy metadata key"), Json::new(true), ); let mut asset_definition = AssetDefinition::numeric( asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&authority); asset_definition.metadata = metadata; let world = World::with_assets( [Domain::new(domain_id).build(&authority)], [Account::new(escrow_account_id.clone()).build(&authority)], [asset_definition], [], [], ); let kura = Kura::blank_kura_for_testing(); let query = LiveQueryStore::start_test(); let state = State::new_with_chain_and_network_id_for_testing( world, kura, query, chain_id, network_id, ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); domain_isi_exact_check!(bool => tx.settlement.offline.escrow_accounts.is_empty(), "ordinary asset metadata must not create an escrow binding"); Unregister::account(escrow_account_id.clone()) .execute(&authority, &mut tx) .expect("legacy-looking metadata must have no offline semantics"); domain_isi_exact_check!(bool => tx.world.accounts.get(&escrow_account_id).is_none(), "ordinary unbound account should be removable"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0078, "unregister_account_rejects_when_account_is_content_publish_allow_account", "domain.rs", 83, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "5f9721b08575fcfb71047d769ad571e0708fc8daff127319eccd8591444917f0", "479c5811a878125560d0b4089d3487b153ae3127d867f341ea7dcac1a1adc3ff", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.content.publish_allow_accounts = vec![account_id.clone()]; let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("content publish allow-list account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("content publish allow-list account"), "error should explain content publish-allow conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0079, "unregister_account_rejects_when_account_is_sorafs_telemetry_submitter", "domain.rs", 84, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "aac99148584bf95f493918856987aec1c4f33fc5a12fee351194c30c55c97156", "d471063a6146156f55a6e8c330b745a268470f54ae09b3df403f69a5268fe727", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.gov.sorafs_telemetry.submitters = vec![account_id.clone()]; let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("SoraFS telemetry submitter account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("SoraFS telemetry submitter"), "error should explain telemetry-submitter conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0080, "unregister_account_rejects_when_account_is_configured_sorafs_provider_owner", "domain.rs", 85, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "63b225e459864f748e7a4579ba81596d4db7beddf298da8a7dfa7cacc1814158", "96d28f05db28e9af1adaa602ef21e95cbfcacaf937d8cb7d5fbbd31cb61ca4e9", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let provider_id = iroha_data_model::sorafs::capacity::ProviderId::new([0xD4; 32]); tx.gov .sorafs_provider_owners .insert(provider_id, account_id.clone()); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("configured SoraFS provider-owner account must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("configured as SoraFS provider owner"), "error should explain configured provider-owner conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0081, "unregister_account_rejects_when_account_owns_sorafs_provider", "domain.rs", 86, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "33d8fb188ee1763bc2234efcd6d166b71f87e9509492a73787190e233c6c8d38", "ad6de25237ef720679b7f97248fd6b3845e7e3b85ce94ce33713576320f083d6", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let provider_id = iroha_data_model::sorafs::capacity::ProviderId::new([0xB1; 32]); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.world .provider_owners .insert(provider_id, account_id.clone()); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account owning a provider must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("owns SoraFS provider"), "error should explain ownership conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0082, "unregister_account_rejects_when_account_has_citizenship_record", "domain.rs", 87, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e0b27fb1209de8b38b2911ef43b57f3958240eafd29d6af05ad270e893afac7a", "24e72d9398fb302f614e0211e94eb5861b1ceedc95331e91bebba9358777171e", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.world.citizens.insert( account_id.clone(), crate::state::CitizenshipRecord::new(account_id.clone(), 100_u64.into(), 1), ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with citizenship record must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("active citizenship record"), "error should explain citizenship conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0083, "unregister_account_rejects_when_account_has_public_lane_validator_state", "domain.rs", 88, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "2125c5717729249777b1d58f58559f03fc53b18ff7d9a2041d73c8f43110d282", "ed86deeca1fa55fc8680aed67bf0a42a175c4717151961c51030725a754921b1", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.world.public_lane_validators.insert( (LaneId::SINGLE, account_id.clone()), iroha_data_model::nexus::PublicLaneValidatorRecord { lane_id: LaneId::SINGLE, validator: account_id.clone(), peer_id: PeerId::from(account_id.expect_single_signatory().clone()), stake_account: account_id.clone(), total_stake: Quantity::from(1_u32), self_stake: Quantity::from(1_u32), metadata: Metadata::default(), status: iroha_data_model::nexus::PublicLaneValidatorStatus::Active, activation_epoch: Some(1), activation_height: Some(1), last_reward_epoch: None, }, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with validator stake state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("public-lane validator stake state"), "error should explain staking conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    #[test]
    fn unregister_account_ignores_mismatched_public_lane_validator_row() {
        let mut state = test_state();
        let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id");
        let authority = (*ALICE_ID).clone();
        seed_domain(&mut state, &domain_id, &authority);

        let keypair = checked_keypair();
        let account_id = AccountId::new(keypair.public_key().clone());
        let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(header);
        let mut tx = block.transaction();
        Register::account(NewAccount::new(account_id.clone()))
            .execute(&authority, &mut tx)
            .expect("register account");
        tx.world.public_lane_validators.insert(
            (LaneId::SINGLE, account_id.clone()),
            iroha_data_model::nexus::PublicLaneValidatorRecord {
                lane_id: LaneId::new(1),
                validator: account_id.clone(),
                peer_id: PeerId::from(account_id.expect_single_signatory().clone()),
                stake_account: account_id.clone(),
                total_stake: Quantity::from(1_u32),
                self_stake: Quantity::from(1_u32),
                metadata: Metadata::default(),
                status: iroha_data_model::nexus::PublicLaneValidatorStatus::Active,
                activation_epoch: Some(1),
                activation_height: Some(1),
                last_reward_epoch: None,
            },
        );

        Unregister::account(account_id.clone())
            .execute(&authority, &mut tx)
            .expect("mismatched validator row must not block account unregister");

        domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_none(), "account should be unregistered when only malformed validator state references it");
        let record = tx
            .world
            .public_lane_validators
            .get(&(LaneId::SINGLE, account_id))
            .expect("malformed validator row remains as stored");
        assert_eq!(record.lane_id, LaneId::new(1));
        domain_isi_exact_check!(bool => matches!( record.status, iroha_data_model::nexus::PublicLaneValidatorStatus::Active ));
    }

    core_domain_logical_case!(#[test] sync core_domain_case_0084, "unregister_account_rejects_when_account_has_public_lane_reward_record_state", "domain.rs", 90, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "baf4dc65376711a4bda3eb647e38fdf9ceb6eb9ad1a68e073bef65c91652fc7f", "9e4130c03e73d9ea684860b1eebf2d044d6906525eaa6e9ef2e1bc99bc7f158d", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.world.public_lane_rewards.insert( (LaneId::SINGLE, 1), iroha_data_model::nexus::PublicLaneRewardRecord { lane_id: LaneId::SINGLE, epoch: 1, asset: AssetId::new( AssetDefinitionId::derive_from_components( domain_id.clone(), "fee".parse().unwrap(), ), account_id.clone(), ), total_reward: Quantity::from(1_u32), shares: vec![iroha_data_model::nexus::PublicLaneRewardShare { account: account_id.clone(), role: iroha_data_model::nexus::PublicLaneRewardRole::Validator, amount: Quantity::from(1_u32), }], metadata: Metadata::default(), }, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with public-lane reward state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("public-lane reward ledger state"), "error should explain reward-state conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0085, "unregister_account_rejects_when_account_is_reward_claim_asset_owner", "domain.rs", 91, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "ccb26f124e854054a2da3f27e25644dff7755da63bba442afd34e39cd5ae221f", "c83e30593350d151240c4576955afb2e62df0487a9fa327d47f54e4f2ef86f8d", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.world.public_lane_reward_claims.insert( ( LaneId::SINGLE, authority.clone(), AssetId::new( AssetDefinitionId::derive_from_components( domain_id.clone(), "fee".parse().unwrap(), ), account_id.clone(), ), ), 1, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account referenced by reward-claim asset owner must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("public-lane reward claim state"), "error should explain reward-claim conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0086, "unregister_account_ignores_mismatched_public_lane_economic_rows", "domain.rs", 92, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "7452e6fabc372266aff8da99c28baec02005ef77d3e1d5f034eb10953c7e9dba", "e333275aa88ae0e499b8935e3ba063beefa794c31eac5d08b82800556bc32fce", 3 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); tx.world.public_lane_stake_shares.insert( (LaneId::SINGLE, account_id.clone(), authority.clone()), iroha_data_model::nexus::PublicLaneStakeShare { lane_id: LaneId::new(1), validator: account_id.clone(), staker: authority.clone(), bonded: Quantity::from(1_u32), pending_unbonds: std::collections::BTreeMap::new(), metadata: Metadata::default(), }, ); tx.world.public_lane_rewards.insert( (LaneId::SINGLE, 1), iroha_data_model::nexus::PublicLaneRewardRecord { lane_id: LaneId::new(1), epoch: 1, asset: AssetId::new( AssetDefinitionId::derive_from_components( domain_id.clone(), "fee".parse().unwrap(), ), account_id.clone(), ), total_reward: Quantity::from(1_u32), shares: vec![iroha_data_model::nexus::PublicLaneRewardShare { account: account_id.clone(), role: iroha_data_model::nexus::PublicLaneRewardRole::Validator, amount: Quantity::from(1_u32), }], metadata: Metadata::default(), }, ); Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect("mismatched public-lane economic rows must not block account unregister"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_none(), "account should be unregistered when only malformed economic rows reference it"); domain_isi_exact_check!(bool => tx.world .public_lane_stake_shares .get(&(LaneId::SINGLE, account_id.clone(), authority)) .is_some(), "malformed stake-share row remains as stored"); domain_isi_exact_check!(bool => tx.world .public_lane_rewards .get(&(LaneId::SINGLE, 1)) .is_some(), "malformed reward row remains as stored"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0087, "unregister_account_rejects_when_account_has_repo_agreement_state", "domain.rs", 93, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "0422585d930c0c4ffc559a94150d27d2002c61f8b5f6a624be198d1510dde670", "1753edb6d73e2d25dc64e060524cb7f3d17fe29b5fd4cc086d74af7af6cdff82", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let repo_id: iroha_data_model::repo::RepoAgreementId = "repoguard".parse().expect("repo agreement id"); let agreement = iroha_data_model::repo::RepoAgreement::new( repo_id.clone(), account_id.clone(), authority.clone(), iroha_data_model::repo::RepoCashLeg { asset_definition_id: AssetDefinitionId::derive_from_components( domain_id.clone(), "usd".parse().unwrap(), ), quantity: Quantity::from(10_u32), }, AssetId::new( AssetDefinitionId::derive_from_components( domain_id.clone(), "usd".parse().unwrap(), ), authority.clone(), ), iroha_data_model::repo::RepoCollateralLeg::new( AssetDefinitionId::derive_from_components( domain_id.clone(), "bond".parse().unwrap(), ), Quantity::from(12_u32), ), AssetId::new( AssetDefinitionId::derive_from_components( domain_id.clone(), "bond".parse().unwrap(), ), authority.clone(), ), 250, 1000, 1, iroha_data_model::repo::RepoGovernance::with_defaults(1_000, 60), None, ); tx.world.insert_repo_agreement_entry(agreement); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with repo agreement state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("repo agreement state"), "error should explain repo-state conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0088, "unregister_account_rejects_when_account_has_committed_settlement_receipt", "domain.rs", 94, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "318920e0de982d62a37196130e11422e635be3b10ee02ad4590a9af8d9d48323", "50a3e47383467956dc2299def79da0b14da602e67791f506ccfce313e7a3bfe3", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let settlement_id: iroha_data_model::isi::SettlementId = "settleguard".parse().expect("settlement id"); let receipt = iroha_data_model::isi::SettlementReceipt { kind: iroha_data_model::isi::SettlementKind::Dvp, authority: account_id.clone(), plan: iroha_data_model::isi::SettlementPlan::default(), metadata: Metadata::default(), block_height: 1, block_hash: iroha_crypto::HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked( Hash::prehashed([0; Hash::LENGTH]), ), executed_at_ms: 1, legs: [ iroha_data_model::isi::SettlementLegSnapshot { role: iroha_data_model::isi::SettlementLegRole::Delivery, leg: iroha_data_model::isi::SettlementLeg::new( AssetDefinitionId::derive_from_components( domain_id.clone(), "usd".parse().unwrap(), ), Quantity::one(), account_id.clone(), authority.clone(), ), }, iroha_data_model::isi::SettlementLegSnapshot { role: iroha_data_model::isi::SettlementLegRole::Payment, leg: iroha_data_model::isi::SettlementLeg::new( AssetDefinitionId::derive_from_components( domain_id.clone(), "eur".parse().unwrap(), ), Quantity::one(), authority.clone(), account_id.clone(), ), }, ], fx_corridor: None, }; tx.world.settlement_receipts.insert(settlement_id, receipt); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with a committed settlement receipt must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("committed settlement receipt"), "error should explain settlement-state conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0089, "unregister_account_rejects_when_account_has_oracle_feed_provider_state", "domain.rs", 95, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e44448e501ce66c4d2b665c8a6bd0e48b428bbe08fe17869f7f8771bafbf3a7d", "5209171f8f3457ff850920aa9ef448908f5bd397829a14f65c19b941e84e3250", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let mut feed = iroha_data_model::oracle::kits::price_xor_usd().feed_config; feed.providers = vec![account_id.clone()]; tx.world.oracle_feeds.insert(feed.feed_id.clone(), feed); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with oracle provider state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("active oracle feed provider state"), "error should explain oracle-state conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0090, "unregister_account_rejects_when_account_has_oracle_feed_history_state", "domain.rs", 96, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "1c5102c59eedc633b8bcee446a470bd8a28fd5abe9bf2d08f3410d3486411c28", "863a84b167062bf1a04c81bc5a7e28a91bab0cd3d189d8a3abf7365d7f4e49e7", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let kit = iroha_data_model::oracle::kits::price_xor_usd(); let feed = kit.feed_config; let feed_id = feed.feed_id.clone(); let request_hash = kit.connector_request.request_hash(); tx.world.oracle_history.insert( feed_id.clone(), vec![iroha_data_model::events::data::oracle::FeedEventRecord { event: iroha_data_model::oracle::FeedEvent { feed_id: feed_id.clone(), feed_config_version: feed.feed_config_version, slot: 1, request_hash, outcome: iroha_data_model::oracle::FeedEventOutcome::Success( iroha_data_model::oracle::FeedSuccess { value: iroha_data_model::oracle::ObservationValue::new(1_000, 2), entries: vec![iroha_data_model::oracle::ReportEntry { oracle_id: account_id.clone(), observation_hash: iroha_crypto::HashOf::from_untyped_unchecked( Hash::new(b"oracle-history-account-guard"), ), value: iroha_data_model::oracle::ObservationValue::new(1_000, 2), outlier: false, }], }, ), }, recorded_at_ms: 1, evidence_hashes: Vec::new(), }], ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with oracle history state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("active oracle feed history state"), "error should explain oracle-history conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0091, "unregister_account_rejects_when_account_has_governance_proposal_state", "domain.rs", 97, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "96eee091c87760d2608541905dd1a0e3235695424797172566b772cc039d02d6", "f9ee47054e56b981c6ce72991694b810990f482e5a66c3ddaa5c3595e090433b", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let proposal_id = [0xA5; 32]; let kind = iroha_data_model::governance::types::ProposalKind::DeployContract( iroha_data_model::governance::types::DeployContractProposal { contract_address: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw" .parse() .expect("contract address"), code_hash_hex: iroha_data_model::governance::types::ContractCodeHash::new( [0x11; 32], ), abi_hash_hex: iroha_data_model::governance::types::ContractAbiHash::new([0x22; 32]), abi_version: iroha_data_model::governance::types::AbiVersion::new(1), manifest_provenance: None, }, ); tx.world.put_governance_proposal( proposal_id, crate::state::GovernanceProposalRecord { proposer: account_id.clone(), kind, created_height: 1, status: crate::state::GovernanceProposalStatus::Proposed, pipeline: crate::state::GovernancePipeline::default(), parliament_snapshot: None, finalization_evidence: None, enacted_at_height: None, }, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with governance proposal state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("active governance proposal state"), "error should explain governance proposal conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0092, "unregister_account_rejects_when_account_has_content_bundle_state", "domain.rs", 98, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "a95c8c91b75b8e82f74124b534a6a84c0aa06c2710da36e76bd6e88db51d4c3b", "a9c33c063d425f55c4831b59c2332b3e287e22ceed7beece3794776478ac51cc", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let bundle_id = Hash::new(b"content-bundle-account-guard"); let stripe_layout = iroha_data_model::da::prelude::DaStripeLayout::default(); let manifest = iroha_data_model::content::ContentBundleManifest { bundle_id, index_hash: [0x44; 32], dataspace: DataSpaceId::UNIVERSAL, lane: LaneId::SINGLE, blob_class: iroha_data_model::da::types::BlobClass::GovernanceArtifact, retention: iroha_data_model::da::types::RetentionPolicy::default(), cache: iroha_data_model::content::ContentCachePolicy { max_age_seconds: 60, immutable: false, }, auth: iroha_data_model::content::ContentAuthMode::Public, stripe_layout, mime_overrides: std::collections::BTreeMap::new(), }; tx.world.content_bundles.insert( bundle_id, iroha_data_model::content::ContentBundleRecord { bundle_id, manifest, total_bytes: 0, chunk_size: 1, chunk_hashes: Vec::new(), chunk_root: [0; 32], stripe_layout, pdp_commitment: None, files: Vec::new(), created_by: account_id.clone(), created_height: 1, expires_at_height: None, }, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with content bundle state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("content bundle state"), "error should explain content-bundle conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0093, "unregister_account_rejects_when_account_has_runtime_upgrade_state", "domain.rs", 99, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "5da740dc82125985344ddcb187c52fa4b5bd7d81cd9015545a8ecc7d6c40bd22", "e0488f111e869b97db919b51bcd0e20f67452c6cc124f7334b51e6dd45e5bc47", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let manifest = iroha_data_model::runtime::RuntimeUpgradeManifest { name: "runtime-guard".to_string(), description: "guard".to_string(), abi_version: 1, abi_hash: [0x51; 32], added_syscalls: Vec::new(), added_pointer_types: Vec::new(), start_height: 1, end_height: 2, sbom_digests: Vec::new(), slsa_attestation: Vec::new(), provenance: Vec::new(), }; let upgrade_id = manifest.id(); tx.world.runtime_upgrades.insert( upgrade_id, iroha_data_model::runtime::RuntimeUpgradeRecord { manifest, status: iroha_data_model::runtime::RuntimeUpgradeStatus::Proposed, proposer: account_id.clone(), created_height: 1, }, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with runtime upgrade state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("active runtime upgrade proposal state"), "error should explain runtime-upgrade conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0094, "unregister_account_rejects_when_account_has_viral_escrow_state", "domain.rs", 100, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "46a0652b1995244f4e9d3a0b964ebca6b7c5aab1ff2fb37cfd858ddd342e6b21", "94d0d6dc02287345fff51a0dfeb0a49ff9d29be3b768851602d71ab9d44f8aca", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let binding_digest = Hash::new(b"viral-escrow-account-guard"); tx.world.viral_escrows.insert( binding_digest, iroha_data_model::social::ViralEscrowRecord { binding_hash: iroha_data_model::oracle::KeyedHash { pepper_id: "pepper".to_string(), digest: binding_digest, }, sender: account_id.clone(), amount: iroha_primitives::numeric::Quantity::from(1_u32), created_at_ms: 1, }, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with viral escrow state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("active viral escrow state"), "error should explain viral-escrow conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0095, "unregister_account_rejects_when_account_has_sorafs_pin_manifest_state", "domain.rs", 101, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "6ebdf4a67312437f9db14a8381d6b131bb29ac9ae6d438a2de2d5123ab06275e", "4bf62ae02fdc702dd3a777175b7db72dac978311c933d6313def5a8f4f9bddac", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let digest = iroha_data_model::sorafs::pin_registry::ManifestDigest::new([0xAB; 32]); tx.world.pin_manifests.insert( digest, iroha_data_model::sorafs::pin_registry::PinManifestRecord::new( digest, iroha_data_model::sorafs::pin_registry::ManifestRootCid::from_blake3_digest( [0xBC; 32], ) .expect("canonical manifest root CID"), iroha_data_model::sorafs::pin_registry::ChunkerProfileHandle { profile_id: 1, namespace: "sorafs".to_string(), name: "sf1".to_string(), semver: "1.0.0".to_string(), multihash_code: 0x1E, }, [0xCD; 32], [0; 32], 0, iroha_data_model::sorafs::pin_registry::PinPolicy::default(), account_id.clone(), 1, None, None, Metadata::default(), ), ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with SoraFS pin manifest state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("active SoraFS pin manifest state"), "error should explain SoraFS pin-manifest conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0096, "unregister_account_rejects_when_account_has_da_pin_intent_owner_state", "domain.rs", 102, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "c275ec315dfccda20ffe4d675a718e4878dbe78bb4f9b32af0a37c5ffbbe889f", "3302192d2771026b68561f87996c356f6781556eae9732eab982221a2ee2d92a", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let network_id = *state.network_id_ref(); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let ticket_id = iroha_data_model::da::types::StorageTicketId::new([0xD1; 32]); tx.world.da_pin_intents_by_ticket.insert( ticket_id, iroha_data_model::da::pin_intent::DaPinIntentWithLocation { intent: iroha_data_model::da::pin_intent::DaPinIntent { lane_id: LaneId::new(1), epoch: 1, sequence: 1, storage_ticket: ticket_id, manifest_hash: iroha_data_model::sorafs::pin_registry::ManifestDigest::new( [0xE2; 32], ), alias: None, authorization: crate::da::signed_test_ingest_authorization( network_id, &keypair, LaneId::new(1), 1, 1, 1, ), }, location: iroha_data_model::da::commitment::DaCommitmentLocation { block_height: 1, index_in_bundle: 0, }, }, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account with DA pin intent owner state must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("active DA pin intent owner state"), "error should explain DA pin intent owner conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0097, "unregister_account_allows_peer_based_lane_relay_emergency_state", "domain.rs", 103, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "0e902ec2148714c0a19d4491eaf0a564a35d7b4971baf6124935c25856d50551", "ef7b9b912741e7386ad2a300ef3c344010be4fca74f0b144b6580e8bbc60390e", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let peer = PeerId::new( checked_keypair_with_algorithm(iroha_crypto::Algorithm::BlsNormal) .public_key() .clone(), ); tx.world.lane_relay_emergency_validators.insert( LaneId::new(0), iroha_data_model::nexus::LaneRelayEmergencyValidatorSet { peers: vec![peer], expires_at_height: 10, metadata: Metadata::default(), }, ); domain_isi_exact_check!(bool => Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .is_ok(), "peer-based emergency override state should not block account unregister"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_none(), "account should be removed when lane-relay override stores peers instead"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0098, "unregister_account_rejects_when_account_in_governance_parliament_snapshot_state", "domain.rs", 104, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "0a7eb205d25f56790f6b061bf38b1479177741c9611fd7d71b28044232f3aefc", "a9d4962bb7c5d25a1a37199591e40722e19ea880cdc14d9bd88e9c85625db6df", 2 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("owner", "world").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(account_id.clone())) .execute(&authority, &mut tx) .expect("register account"); let proposal_id = [0xC5; 32]; let kind = iroha_data_model::governance::types::ProposalKind::DeployContract( iroha_data_model::governance::types::DeployContractProposal { contract_address: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw" .parse() .expect("contract address"), code_hash_hex: iroha_data_model::governance::types::ContractCodeHash::new( [0x51; 32], ), abi_hash_hex: iroha_data_model::governance::types::ContractAbiHash::new([0x61; 32]), abi_version: iroha_data_model::governance::types::AbiVersion::new(1), manifest_provenance: None, }, ); let roster = iroha_data_model::governance::types::ParliamentRoster { body: iroha_data_model::governance::types::ParliamentBody::AgendaCouncil, epoch: 1, members: vec![account_id.clone()], alternates: Vec::new(), candidate_count: 0, derived_by: Default::default(), }; tx.world.put_governance_proposal( proposal_id, crate::state::GovernanceProposalRecord { proposer: authority.clone(), kind, created_height: 1, status: crate::state::GovernanceProposalStatus::Proposed, pipeline: crate::state::GovernancePipeline::default(), parliament_snapshot: Some(crate::state::GovernanceParliamentSnapshot { selection_epoch: 1, beacon: [0x71; 32], roster_root: [0x72; 32], bodies: iroha_data_model::governance::types::ParliamentBodies { selection_epoch: 1, rosters: std::collections::BTreeMap::from([( iroha_data_model::governance::types::ParliamentBody::AgendaCouncil, roster, )]), }, }), finalization_evidence: None, enacted_at_height: None, }, ); let err = Unregister::account(account_id.clone()) .execute(&authority, &mut tx) .expect_err("account in governance parliament snapshot must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("governance proposal parliament snapshot state"), "error should explain governance parliament snapshot conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world.accounts.get(&account_id).is_some(), "account should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0099, "space_directory_events_drive_bindings", "domain.rs", 105, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "69cf5b6737bfbffa9b42129133729cd388d77cd2e60ec0791831d7c35917bb5e", "f2c872e50963c2f79135ea3e684db3f11113f87fa649cb5f6dd142ea41fbead7", 6 => { let mut state = test_state(); let domain_id: DomainId = DomainId::try_new("spaces", "events").expect("domain id"); let authority = (*ALICE_ID).clone(); seed_domain(&mut state, &domain_id, &authority); let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::events")); let dataspace = DataSpaceId::new(33); let manifest_hash = seed_manifest_record(&mut state.world, uaid, dataspace, |_| {}); let keypair = checked_keypair(); let account_id = AccountId::new(keypair.public_key().clone()); let new_account = NewAccount::new(account_id.clone()).with_uaid(Some(uaid)); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(new_account) .execute(&authority, &mut tx) .expect("register account"); domain_isi_exact_check!(bool => tx.world.uaid_dataspaces.get(&uaid).is_none(), "inactive manifest should not bind accounts"); tx.world .emit_events(Some(SpaceDirectoryEvent::ManifestActivated( SpaceDirectoryManifestActivated { dataspace, uaid, manifest_hash, activation_epoch: 10, expiry_epoch: None, }, ))); let bindings = tx .world .uaid_dataspaces .get(&uaid) .expect("bindings must exist after activation"); domain_isi_exact_check!(bool => bindings .iter() .any(|(id, accounts)| *id == dataspace && accounts.contains(&account_id))); let manifest_record = tx .world .space_directory_manifests .get(&uaid) .and_then(|set| set.get(&dataspace)) .expect("manifest record present"); domain_isi_exact_check!(eq => manifest_record.lifecycle.activated_epoch, Some(10), "activation epoch recorded"); tx.world .emit_events(Some(SpaceDirectoryEvent::ManifestRevoked( SpaceDirectoryManifestRevoked { dataspace, uaid, manifest_hash, revoked_epoch: 25, reason: Some("operator request".to_string()), }, ))); domain_isi_exact_check!(bool => tx.world.uaid_dataspaces.get(&uaid).is_none(), "bindings cleared after revocation"); let manifest_record = tx .world .space_directory_manifests .get(&uaid) .and_then(|set| set.get(&dataspace)) .expect("manifest record still present"); domain_isi_exact_check!(bool => manifest_record.lifecycle.revocation.is_some(), "revocation metadata recorded"); domain_isi_exact_check!(eq => manifest_record.lifecycle.revocation.as_ref().unwrap().epoch, 25); tx.apply(); block.commit().unwrap(); });

    core_domain_logical_case!(#[test] sync core_domain_case_0100, "asset_registration_is_independent_of_legacy_offline_metadata", "domain.rs", 106, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "c0fafd27e0ac1e411b9004244646cca5674cd98404fddd7d20ad9fa598348516", "7f366cdc56fd5cf57ba30d21d08ebcbb0ffb69a14a11477274352c9b902e6b85", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("offline", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let asset_name: Name = "usd".parse().expect("asset name"); let definition_id = AssetDefinitionId::derive_from_components(domain_id.clone(), asset_name); let mut metadata = Metadata::default(); metadata.insert( "offline.enabled".parse().expect("legacy metadata key"), Json::new(true), ); let new_definition = NewAssetDefinition { id: definition_id.clone(), name: "USD".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata, balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect("register asset definition"); domain_isi_exact_check!(bool => tx.settlement .offline .escrow_accounts .get(&definition_id) .is_none(), "ordinary registration must not materialize offline state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0101, "register_asset_definition_defers_offline_state_until_offline_use", "domain.rs", 107, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "f2d737a18a928c182668d5a9c416229967128c642bf0d176125ea509e19b7e9c", "fc002c41acfb160dfe21269738607150460b83335fe510124a870a9ce59dd4f8", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("offline2", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let asset_name: Name = "eur".parse().expect("asset name"); let definition_id = AssetDefinitionId::derive_from_components(domain_id.clone(), asset_name); let new_definition = NewAssetDefinition { id: definition_id.clone(), name: "EUR".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect("register asset definition"); domain_isi_exact_check!(bool => tx.settlement .offline .escrow_accounts .get(&definition_id) .is_none(), "escrow mapping should not be created"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0102, "register_global_asset_definition_rejects_restricted_dataspace_home", "domain.rs", 108, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "b72eba38e646afb19a7d61d6f56242e80723cb846750e324fb03bc01895e67b0", "815720d0f4ee8b91dd6c40f6df0ea821660fab0a5708b0964a576c4d49511b30", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let paynet = DataSpaceId::new(7); let domain_id: DomainId = DomainId::try_new("private-unit", "paynet").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id, "unit".parse().expect("asset definition name"), ); let new_definition = NewAssetDefinition { id: definition_id, name: "Private Unit".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let dataspace_catalog = DataSpaceCatalog::new(vec![ DataSpaceMetadata::default(), DataSpaceMetadata { id: paynet, alias: "paynet".to_owned(), description: None, fault_tolerance: 1, }, ]) .expect("dataspace catalog"); tx.nexus.dataspace_catalog = dataspace_catalog.clone(); tx.world.dataspace_catalog = dataspace_catalog; tx.nexus.lane_catalog = LaneCatalog::new( nonzero!(2_u32), vec![ LaneConfig::default(), LaneConfig { id: LaneId::new(1), dataspace_id: paynet, alias: "paynet".to_owned(), visibility: LaneVisibility::Restricted, ..LaneConfig::default() }, ], ) .expect("lane catalog"); tx.current_dataspace_id = Some(paynet); tx.world.current_dataspace_id = Some(paynet); let err = Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect_err("restricted dataspaces must not register global asset definitions"); match err { InstructionExecutionError::InvariantViolation(message) => { domain_isi_exact_check!(bool => message.contains("restricted dataspace"), "unexpected invariant message: {message}"); } other => panic!("unexpected error: {other:?}"), } });

    core_domain_logical_case!(#[test] sync core_domain_case_0103, "replay_allows_legacy_global_asset_definition_in_restricted_dataspace", "domain.rs", 109, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "12166c3f6d72dd0ab092c8c8d013c07817a20c3769f331608bf3406fdeaa66a4", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let paynet = DataSpaceId::new(7); let domain_id: DomainId = DomainId::try_new("private-unit", "paynet").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id, "unit".parse().expect("asset definition name"), ); let new_definition = NewAssetDefinition { id: definition_id, name: "Private Unit".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted); tx.current_dataspace_id = Some(paynet); tx.world.current_dataspace_id = Some(paynet); tx.replay_compatibility = true; Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect("replay must preserve legacy committed registration"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0104, "register_global_asset_definition_allows_public_alias_home_on_authoritative_route", "domain.rs", 110, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e1af7a0d02b39719ff832a9392ecea62238543eb450cf0bb004f45a120065416", "67bf6f1072a55fe10b2bff39eccdd0f080fda5c3731a77c4d8161c8566ce931a", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let paynet = DataSpaceId::new(7); let domain_id: DomainId = DomainId::try_new("private-unit", "universal").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id.clone(), "unit".parse().expect("name"), ); let alias: AssetDefinitionAlias = "unit#paynet".parse().expect("alias"); let new_definition = NewAssetDefinition { id: definition_id.clone(), name: "unit".to_owned(), description: None, alias: Some(alias.clone()), spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Public); tx.current_dataspace_id = Some(paynet); tx.world.current_dataspace_id = Some(paynet); Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect("public dataspace may home a global asset"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0105, "register_global_asset_definition_rejects_public_alias_home_on_wrong_route", "domain.rs", 111, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "8d05ba428ca8f30fbf9ce7ecc46f30912ef101f4fbbf2cac18dd999f05f7a023", "61bdaed29f2eebdd04047d5530855f8b71cfc586ec3a950871c5ba227240ddd9", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let paynet = DataSpaceId::new(7); let domain_id: DomainId = DomainId::try_new("private-unit", "universal").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id.clone(), "unit".parse().expect("name"), ); let alias: AssetDefinitionAlias = "unit#paynet".parse().expect("alias"); let new_definition = NewAssetDefinition { id: definition_id, name: "unit".to_owned(), description: None, alias: Some(alias), spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Public); tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL); tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL); let err = Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect_err("global definition must be registered on its alias home route"); domain_isi_exact_check!(bool => err.to_string().contains("authoritative dataspace"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0106, "asset_home_extra_coverage_register_global_allows_universal_alias_home", "domain.rs", 112, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "26822690c07be47c920a25eac6dd5433f67e4b250d33396147a662bf17779b2a", "67bf6f1072a55fe10b2bff39eccdd0f080fda5c3731a77c4d8161c8566ce931a", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let paynet = DataSpaceId::new(7); let domain_id: DomainId = DomainId::try_new("private-unit", "paynet").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id.clone(), "unit".parse().expect("name"), ); let alias: AssetDefinitionAlias = "unit#universal".parse().expect("alias"); let new_definition = NewAssetDefinition { id: definition_id.clone(), name: "unit".to_owned(), description: None, alias: Some(alias.clone()), spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: Some(domain_id), }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted); tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL); tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL); Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect("universal alias may home a global asset"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0107, "asset_home_more_coverage_register_restricted_policy_allows_restricted_alias_home", "domain.rs", 113, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "5371079dad76188ecee615856e879147b45b3adb452ae869a44ae0cf8a4bc21c", "03852a3e083a240998e150713426401380bbb8126a9e7397b0261eed72a8ed58", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let paynet = DataSpaceId::new(7); let domain_id: DomainId = DomainId::try_new("restricted-unit", "paynet").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id.clone(), "unit".parse().expect("name"), ); let alias: AssetDefinitionAlias = "unit#restricted-unit.paynet".parse().expect("alias"); let new_definition = NewAssetDefinition { id: definition_id.clone(), name: "unit".to_owned(), description: None, alias: Some(alias.clone()), spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted, owning_domain: Some(domain_id), }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted); tx.current_dataspace_id = Some(paynet); tx.world.current_dataspace_id = Some(paynet); Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect("restricted-policy definition may use a restricted alias home"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); domain_isi_exact_check!(eq => tx.world .asset_definition(&definition_id) .expect("definition exists") .balance_scope_policy(), iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted); });

    core_domain_logical_case!(#[test] sync core_domain_case_0108, "register_asset_definition_rejects_missing_explicit_name", "domain.rs", 114, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "75d2cd8d024af70ec6e103efbd4c25455bd56b579cd5ca997328a837267ea143", "24554c5657e1f62f768d41edb3fa4018c1d12cd91b7d64a0a54658e194c8827e", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("missing-name", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id, "usd".parse().expect("asset definition name"), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); let err = Register::asset_definition(AssetDefinition::numeric( definition_id, "   ".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, )) .execute(&authority, &mut tx) .expect_err("registration without explicit name must fail"); domain_isi_exact_check!(bool => err.to_string().contains("invalid asset definition name"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0109, "register_asset_definition_rejects_duplicate_alias", "domain.rs", 115, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "901768cac289e73445dc2619119696f35b9fa2e5f563a80a6d6da33962445224", "c6fbbf1f2e40579e74e5d71b790e6ecea915223e12c9c57956eb2447de6544ff", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-test", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let id1 = AssetDefinitionId::derive_from_components( domain_id.clone(), "usd1".parse().expect("asset name"), ); let id2 = AssetDefinitionId::derive_from_components( domain_id, "usd2".parse().expect("asset name"), ); let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias"); let first = NewAssetDefinition { id: id1, name: "USD".to_owned(), description: None, alias: Some(alias.clone()), spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let second = NewAssetDefinition { id: id2, name: "USD".to_owned(), description: None, alias: Some(alias), spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(first) .execute(&authority, &mut tx) .expect("first registration should succeed"); let err = Register::asset_definition(second) .execute(&authority, &mut tx) .expect_err("duplicate alias must fail"); domain_isi_exact_check!(bool => err.to_string().contains("already bound"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0110, "asset_alias_requires_asset_owner_and_independent_domain_namespace_scope", "domain.rs", 116, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "176807174784afa383705d0660f76719e1f1531e3bf90189d19510098c51f762", "e53cf19c15ce0d25325232c031bedb596cfc7beb2f52906f2144308a48b41675", 10 => { let attacker = (*ALICE_ID).clone(); let namespace_owner = (*BOB_ID).clone(); let mut state = test_state_with_authority(&attacker); let issuer_domain = DomainId::try_new("attacker-issuer", "universal").expect("issuer domain"); let victim_domain = DomainId::try_new("victim", "universal").expect("victim namespace domain"); seed_domain(&mut state, &issuer_domain, &attacker); seed_domain(&mut state, &victim_domain, &namespace_owner); seed_account(&mut state, &namespace_owner, &victim_domain); let definition_id = AssetDefinitionId::derive_from_components( issuer_domain.clone(), "usd".parse().expect("asset name"), ); let other_definition_id = AssetDefinitionId::derive_from_components( issuer_domain, "usd_shadow".parse().expect("asset name"), ); let alias: AssetDefinitionAlias = "usd#victim.universal".parse().expect("alias"); let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world.add_account_permission( &attacker, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Domain(victim_domain.clone()), }), ); let error = Register::asset_definition( AssetDefinition::numeric( definition_id.clone(), "usd".to_owned(), AssetBalancePolicy::Global, None, ) .with_alias(Some(alias.clone())), ) .execute(&attacker, &mut tx) .expect_err("account-alias permission must not confer an asset alias"); assert!(error.to_string().contains("CanManageAssetDefinitionAlias")); assert!(tx.world.asset_definitions.get(&definition_id).is_none()); assert!(tx.world.asset_definition_aliases.get(&alias).is_none()); Register::asset_definition(AssetDefinition::numeric( definition_id.clone(), "usd".to_owned(), AssetBalancePolicy::Global, None, )) .execute(&attacker, &mut tx) .expect("register unaliased attacker-owned definition"); Register::asset_definition(AssetDefinition::numeric( other_definition_id.clone(), "usd".to_owned(), AssetBalancePolicy::Global, None, )) .execute(&attacker, &mut tx) .expect("register second unaliased attacker-owned definition"); let error = SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&attacker, &mut tx) .expect_err("asset owner still needs exact victim-domain namespace scope"); assert!(error.to_string().contains("CanManageAssetDefinitionAlias")); domain_isi_exact_check!(bool => tx.world .asset_definition_alias_bindings .get(&definition_id) .is_none()); tx.world.add_account_permission( &namespace_owner, Permission::from(CanManageAssetDefinitionAlias { scope: AssetDefinitionAliasPermissionScope::Domain(victim_domain.clone()), }), ); let error = SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&namespace_owner, &mut tx) .expect_err("namespace authority must not replace asset-owner authority"); assert!(error.to_string().contains("only asset-definition owner")); domain_isi_exact_check!(bool => tx.world .asset_definition_alias_bindings .get(&definition_id) .is_none()); let domain_asset_alias_permission = Permission::from(CanManageAssetDefinitionAlias { scope: AssetDefinitionAliasPermissionScope::Domain(victim_domain), }); tx.world .add_account_permission(&attacker, domain_asset_alias_permission.clone()); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&attacker, &mut tx) .expect("delegated exact domain scope and asset ownership authorize binding"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); domain_isi_exact_check!(bool => tx.world .remove_account_permission(&attacker, &domain_asset_alias_permission), "domain-scoped asset alias permission must be removable"); tx.world.add_account_permission( &attacker, Permission::from(CanManageAssetDefinitionAlias { scope: AssetDefinitionAliasPermissionScope::Alias( ResolvedAssetDefinitionAliasV1::new( alias.clone(), DataSpaceId::UNIVERSAL, definition_id.clone(), ), ), }), ); SetAssetDefinitionAlias::clear(definition_id.clone()) .execute(&attacker, &mut tx) .expect("exact asset alias permission authorizes clearing its binding"); SetAssetDefinitionAlias::bind(other_definition_id, alias.clone(), None) .execute(&attacker, &mut tx) .expect_err("an exact alias capability must not migrate to another definition"); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&attacker, &mut tx) .expect("exact asset alias permission authorizes restoring its binding"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0111, "domainless_asset_alias_requires_exact_dataspace_namespace_scope", "domain.rs", 117, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e13b3e774848aa2e7269a7b8a3d2eeec5c40a005f05a1e9b1ecab8b0b8063d3b", "5c60c57ad3ba0869b9c08939a44a9f12badd550312ff0c4d41448af2b7f65335", 4 => { let authority = (*ALICE_ID).clone(); let mut state = test_state_with_authority(&authority); let issuer_domain = DomainId::try_new("dataspace-issuer", "universal").expect("issuer domain"); seed_domain(&mut state, &issuer_domain, &authority); let definition_id = AssetDefinitionId::derive_from_components( issuer_domain, "cash".parse().expect("asset name"), ); let alias: AssetDefinitionAlias = "cash#paynet".parse().expect("dataspace-root alias"); let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); let paynet = DataSpaceId::new(7); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Public); Register::asset_definition(AssetDefinition::numeric( definition_id.clone(), "cash".to_owned(), AssetBalancePolicy::Global, None, )) .execute(&authority, &mut tx) .expect("register unaliased definition"); tx.world.add_account_permission( &authority, Permission::from(CanManageAssetDefinitionAlias { scope: AssetDefinitionAliasPermissionScope::Domain( DomainId::try_new("unrelated", "paynet").expect("unrelated domain scope"), ), }), ); let error = SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&authority, &mut tx) .expect_err("domain permission must not authorize a dataspace-root alias"); assert!(error.to_string().contains("CanManageAssetDefinitionAlias")); domain_isi_exact_check!(bool => tx.world .asset_definition_alias_bindings .get(&definition_id) .is_none()); tx.world.add_account_permission( &authority, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Dataspace(paynet), }), ); let error = SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&authority, &mut tx) .expect_err("account-alias dataspace permission must not authorize asset aliases"); assert!(error.to_string().contains("CanManageAssetDefinitionAlias")); tx.world.add_account_permission( &authority, Permission::from(CanManageAssetDefinitionAlias { scope: AssetDefinitionAliasPermissionScope::Dataspace(paynet), }), ); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&authority, &mut tx) .expect("delegated exact dataspace scope authorizes domainless binding"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0112, "set_asset_definition_alias_updates_world_indexes", "domain.rs", 118, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "3e90e357a9ca12c5d9a761338d4cfe149107069e9c7ccc49b420e380845d2ec7", "dbf43a45ff6dce0b77e6dc586af9c261ea5e8de4d93885d7c37bca628cabac8c", 5 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-update", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components(domain_id, "usd".parse().expect("name")); let definition = NewAssetDefinition { id: definition_id.clone(), name: "USD".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register asset definition"); let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias"); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), Some(11_000)) .execute(&authority, &mut tx) .expect("bind alias"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id), "alias index must resolve to definition id"); let binding = tx .world .asset_definition_alias_bindings .get(&definition_id) .expect("binding should be present"); assert_eq!(binding.alias, alias); assert_eq!(binding.lease_expiry_ms, Some(11_000)); domain_isi_exact_check!(eq => binding.grace_until_ms, Some(11_000 + 369u64 * 60 * 60 * 1_000)); let updated = tx .world .asset_definition(&definition_id) .expect("definition should exist"); assert_eq!(updated.alias().as_ref(), Some(&binding.alias)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0113, "set_asset_definition_alias_clear_removes_indexes", "domain.rs", 119, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "8b9c2e4c447aa78bff55f8226a41d2701359eafc7e830a2fa5809e19fd76d68f", "3f7f645393a22242bf458d0a78dcd4f5dc81f8a677a971538875fe8de6214c5b", 3 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-clear", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components(domain_id, "usd".parse().expect("name")); let definition = NewAssetDefinition { id: definition_id.clone(), name: "USD".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register asset definition"); let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias"); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&authority, &mut tx) .expect("bind alias"); SetAssetDefinitionAlias::clear(definition_id.clone()) .execute(&authority, &mut tx) .expect("clear alias"); domain_isi_exact_check!(bool => tx.world.asset_definition_aliases.get(&alias).is_none(), "alias index should be removed"); domain_isi_exact_check!(bool => tx.world .asset_definition_alias_bindings .get(&definition_id) .is_none(), "binding index should be removed"); let updated = tx .world .asset_definition(&definition_id) .expect("definition should exist"); domain_isi_exact_check!(bool => updated.alias().is_none(), "definition alias should be cleared"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0114, "set_asset_definition_alias_rejects_global_move_to_restricted_dataspace", "domain.rs", 120, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "6bb7fc71f10674e94a9e64d1120ed357b48274a6471d236a9768da0d9225141a", "3bc52cfcd74fae72730f356970276d0e0ebf453084a0b7e1f09e9848ee581bb3", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-global", "universal").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id.clone(), "unit".parse().expect("name"), ); let definition = NewAssetDefinition { id: definition_id.clone(), name: "unit".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); let paynet = DataSpaceId::new(7); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register global definition"); let alias: AssetDefinitionAlias = "unit#paynet".parse().expect("alias"); let err = SetAssetDefinitionAlias::bind(definition_id, alias, None) .execute(&authority, &mut tx) .expect_err("global alias must not move home to restricted dataspace"); domain_isi_exact_check!(bool => err.to_string().contains("restricted dataspace"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0115, "set_asset_definition_alias_allows_global_move_to_public_dataspace", "domain.rs", 121, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "f19cb2c5e3e28a9afd34240ef814ad9d81fc17d4eee74b1a9c7e28ecd3212cba", "67bf6f1072a55fe10b2bff39eccdd0f080fda5c3731a77c4d8161c8566ce931a", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-public", "universal").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components(domain_id, "unit".parse().expect("name")); let definition = NewAssetDefinition { id: definition_id.clone(), name: "unit".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); let paynet = DataSpaceId::new(7); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Public); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register global definition"); let alias: AssetDefinitionAlias = "unit#paynet".parse().expect("alias"); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&authority, &mut tx) .expect("public dataspace may home a global asset alias"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0116, "asset_home_extra_coverage_set_alias_allows_global_move_to_universal", "domain.rs", 122, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "391b5b87523389da6a6121817e5de5660146abfb48c073c58137bb3d3512d4b7", "67bf6f1072a55fe10b2bff39eccdd0f080fda5c3731a77c4d8161c8566ce931a", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-universal", "paynet").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id.clone(), "unit".parse().expect("name"), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); let paynet = DataSpaceId::new(7); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted); tx.world.insert_asset_definition_entry( definition_id.clone(), AssetDefinition::numeric( definition_id.clone(), "unit".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, Some(domain_id), ) .build(&authority), ); let alias: AssetDefinitionAlias = "unit#universal".parse().expect("alias"); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&authority, &mut tx) .expect("universal dataspace may home a global asset alias"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0117, "asset_home_extra_coverage_clear_alias_keeps_global_home_universal", "domain.rs", 123, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "5c39755a925e7768db69e78a6272460ed48ba8b66a0244d4db0458d99dd1788c", "22bea43ed18267f72ecae9aaaae3c951e7622f1a34a3e7d8295f2f6d881f4953", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-clear-universal", "universal").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components(domain_id, "unit".parse().expect("name")); let definition = NewAssetDefinition { id: definition_id.clone(), name: "unit".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register global definition"); let alias: AssetDefinitionAlias = "unit#universal".parse().expect("alias"); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&authority, &mut tx) .expect("bind universal alias"); SetAssetDefinitionAlias::clear(definition_id.clone()) .execute(&authority, &mut tx) .expect("clearing alias should leave universal domain fallback"); assert!(tx.world.asset_definition_aliases.get(&alias).is_none()); domain_isi_exact_check!(bool => tx.world .asset_definition_alias_bindings .get(&definition_id) .is_none()); });

    core_domain_logical_case!(#[test] sync core_domain_case_0118, "set_asset_definition_alias_clear_rejects_restricted_domain_fallback_for_global_asset", "domain.rs", 124, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "a38f25af8f570315cc373fa8d7a2a78262259c5f1f4a2b440d2a4bcad4e4f705", "3bc52cfcd74fae72730f356970276d0e0ebf453084a0b7e1f09e9848ee581bb3", 1 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let paynet = DataSpaceId::new(7); let domain_id: DomainId = DomainId::try_new("cash", "paynet").expect("domain"); let definition_id = AssetDefinitionId::derive_from_components(domain_id, "unit".parse().expect("name")); let definition = AssetDefinition::numeric( definition_id.clone(), "unit".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) .build(&authority); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted); tx.world .asset_definitions .insert(definition_id.clone(), definition); tx.world .bind_asset_definition_alias( &definition_id, "unit#universal".parse().expect("alias"), None, None, 10_000, ) .expect("seed public alias"); let err = SetAssetDefinitionAlias::clear(definition_id) .execute(&authority, &mut tx) .expect_err("clearing alias would expose restricted domain fallback"); domain_isi_exact_check!(bool => err.to_string().contains("restricted dataspace"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0119, "set_asset_definition_alias_allows_restricted_policy_in_restricted_dataspace", "domain.rs", 125, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "375b58398292a890202dd56cefb0b0ec47f10332646d686061faee1f3df1a7e1", "67bf6f1072a55fe10b2bff39eccdd0f080fda5c3731a77c4d8161c8566ce931a", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-restricted", "universal").expect("domain"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components(domain_id, "unit".parse().expect("name")); let definition = NewAssetDefinition { id: definition_id.clone(), name: "unit".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); let paynet = DataSpaceId::new(7); install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register restricted definition"); let alias: AssetDefinitionAlias = "unit#paynet".parse().expect("alias"); SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None) .execute(&authority, &mut tx) .expect("restricted asset alias may use restricted dataspace"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0120, "set_contract_alias_updates_world_indexes", "domain.rs", 126, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "d3b6511e8f0d98e9d438f8bdb5c7247e94533827dd20cc55d8e124b1d79623d1", "580fd0f0389f7edf42ac6ba41778d5eef120ffc8bc3e87ad9c25b8fdbe0c0835", 4 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, DataSpaceId::UNIVERSAL, ) .expect("address"); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world .contract_instances .insert(contract_address.clone(), Hash::new("contract-alias")); let alias: ContractAlias = "router::universal".parse().expect("alias"); seed_contract_alias_manage_permissions(&mut tx, &authority, &alias); SetContractAlias::bind(contract_address.clone(), alias.clone(), Some(11_000)) .execute(&authority, &mut tx) .expect("bind contract alias"); domain_isi_exact_check!(eq => tx.world.contract_aliases.get(&alias), Some(&contract_address), "alias index must resolve to contract address"); let binding = tx .world .contract_alias_bindings .get(&contract_address) .expect("binding should be present"); assert_eq!(binding.alias, alias); assert_eq!(binding.lease_expiry_ms, Some(11_000)); domain_isi_exact_check!(eq => binding.grace_until_ms, Some(11_000 + 369u64 * 60 * 60 * 1_000)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0121, "unprivileged_authority_cannot_bind_privileged_benefit_alias", "domain.rs", 127, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "05eaa061e7180c45fcaa1d2d818967d83895078d2513f0949b5ff93959e54809", "04b87eae823ee79035c1a8c02a79738b8c8f5b04df8788e0c59fd5976cae45d3", 1 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let benefit_dataspace = DataSpaceId::new(42); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, benefit_dataspace, ) .expect("address"); let alias: ContractAlias = "benefit::benefit".parse().expect("benefit alias"); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); install_dataspace_catalog_with_lane( &mut tx, benefit_dataspace, "benefit", LaneVisibility::Public, ); tx.world.contract_instances.insert( contract_address.clone(), Hash::new("malicious-benefit-lookalike"), ); let error = SetContractAlias::bind(contract_address, alias, None) .execute(&authority, &mut tx) .expect_err("unprivileged alias binding must fail closed"); domain_isi_exact_check!(bool => error .to_string() .contains("not permitted to manage contract alias"), "unexpected alias authorization error: {error}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0122, "set_contract_alias_allows_active_dynamic_sns_dataspace", "domain.rs", 128, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "3b7848a185bfaa873d3c049d618a92718404e289b283f301d62e9ad41c2630a3", "aa98f043570e5e65b66ceaa533cd135a29f5e715602524ec31d9ad3393719d06", 2 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let dynamic_dataspace = crate::sns::dataspace_id_for_sns_alias("is").expect("dynamic dataspace id"); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, dynamic_dataspace, ) .expect("address"); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); seed_dataspace_alias_lease(&mut tx, &authority, "is"); tx.world.contract_instances.insert( contract_address.clone(), Hash::new("dynamic-contract-alias"), ); let alias: ContractAlias = "router::is".parse().expect("alias"); seed_contract_alias_manage_permissions(&mut tx, &authority, &alias); SetContractAlias::bind(contract_address.clone(), alias.clone(), Some(11_000)) .execute(&authority, &mut tx) .expect("bind dynamic dataspace contract alias"); domain_isi_exact_check!(eq => tx.world.contract_aliases.get(&alias), Some(&contract_address)); domain_isi_exact_check!(eq => tx.world .contract_alias_bindings .get(&contract_address) .map(|record| record.alias.clone()), Some(alias)); });

    core_domain_logical_case!(#[test] sync core_domain_case_0123, "set_contract_alias_rejects_unknown_dynamic_dataspace_alias", "domain.rs", 129, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "c861b6f85002937b8ac1a7a946f81da842a0d67d553911f3f66bc0d8199d9276", "0145162915141b3993f75e1763ab11ae720b0f1fa376030a38fe5905e4d76418", 1 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let dynamic_dataspace = DataSpaceId::new(4_242); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, dynamic_dataspace, ) .expect("address"); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world.contract_instances.insert( contract_address.clone(), Hash::new("dynamic-contract-alias"), ); let err = SetContractAlias::bind( contract_address, "router::missing".parse().expect("alias"), Some(11_000), ) .execute(&authority, &mut tx) .expect_err("unknown dynamic dataspace must fail closed"); let err_debug = format!("{err:?}"); domain_isi_exact_check!(bool => err_debug.contains("unknown or inactive dataspace alias `missing`"), "unexpected error: {err_debug}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0124, "set_contract_alias_clear_allows_stale_undeployed_binding", "domain.rs", 130, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "f429bbb41e4671390dc676bf55ebb92d1feba5dcee4841240a579af5aa877bbe", "f46f00c31314cd155dc2d3cb91b1de9e81eb5a195e08920ec01be0139c55818a", 2 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, DataSpaceId::UNIVERSAL, ) .expect("address"); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world .bind_contract_alias( &contract_address, "router::universal".parse().expect("alias"), None, None, 10_000, ) .expect("seed stale contract alias"); seed_contract_alias_manage_permissions( &mut tx, &authority, &"router::universal".parse().expect("alias"), ); SetContractAlias::clear(contract_address.clone()) .execute(&authority, &mut tx) .expect("clear should tolerate undeployed stale alias"); domain_isi_exact_check!(bool => tx.world .contract_alias_bindings .get(&contract_address) .is_none(), "binding index should be removed"); domain_isi_exact_check!(bool => tx.world .contract_aliases .get(&"router::universal".parse::<ContractAlias>().expect("alias")) .is_none(), "alias index should be removed"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0125, "set_contract_alias_clear_allows_stale_dynamic_dataspace_binding", "domain.rs", 131, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "6601325fd4c8e2053f6bec6348f13c41c4c3847a3492adf13436af991bf1ab47", "5c7b76ec5c10294f1b0c602062a0f2606c3e96d875375957ccc2425621026b7f", 2 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let dynamic_dataspace = crate::sns::dataspace_id_for_sns_alias("is").expect("dynamic dataspace id"); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, dynamic_dataspace, ) .expect("address"); let alias: ContractAlias = "router::is".parse().expect("alias"); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world .bind_contract_alias(&contract_address, alias.clone(), None, None, 10_000) .expect("seed stale dynamic contract alias"); seed_contract_alias_manage_permissions_in_dataspace( &mut tx, &authority, alias.name_segment().parse().expect("alias label"), alias .domain_segment() .map(|name| AccountAliasDomain::new(name.parse().expect("alias domain"))), dynamic_dataspace, ); SetContractAlias::clear(contract_address.clone()) .execute(&authority, &mut tx) .expect("clear should tolerate undeployed dynamic alias"); domain_isi_exact_check!(bool => tx.world .contract_alias_bindings .get(&contract_address) .is_none(), "binding index should be removed"); domain_isi_exact_check!(bool => tx.world.contract_aliases.get(&alias).is_none(), "alias index should be removed"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0126, "set_contract_alias_clear_allows_unknown_dynamic_dataspace_without_binding", "domain.rs", 132, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "833f029c8de047939c711aef94bfaeef3169bd448eb9ae95061e20b4822c1305", "e7afc6aa90c0fb9ae21d7266d1c1567cdbe1f17e1ac35b14068744036695baef", 1 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, DataSpaceId::new(4_242), ) .expect("address"); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); SetContractAlias::clear(contract_address.clone()) .execute(&authority, &mut tx) .expect("clear should be a no-op for unknown undeployed dynamic address"); domain_isi_exact_check!(bool => tx.world .contract_alias_bindings .get(&contract_address) .is_none(), "clear should not create a binding"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0127, "set_contract_alias_clear_rejects_lease_without_alias", "domain.rs", 133, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "dc415733ad14ed30dfce84b470762fbf96f24143494679a9c3e928b3a0972cb1", "2c1717782a8e8d5fd2c8cd84ca69e59359831ab30f4888991c11c124e7527e69", 1 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, DataSpaceId::new(4_242), ) .expect("address"); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); let err = SetContractAlias { contract_address, alias: None, lease_expiry_ms: Some(11_000), } .execute(&authority, &mut tx) .expect_err("lease metadata without alias must fail"); let err_debug = format!("{err:?}"); domain_isi_exact_check!(bool => err_debug.contains("lease_expiry_ms requires alias binding"), "unexpected error: {err_debug}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0128, "set_contract_alias_rejects_account_alias_collision", "domain.rs", 134, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "7ba23d181a1c24806e3910817949ac2c26656c416c9126d47d3d26126ea5983d", "14288d380bb89ef3f888bd27670b8cb691de0d5e0ebd4169c2f84ccd919c7ee6", 1 => { let state = test_state(); let authority = (*ALICE_ID).clone(); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, DataSpaceId::UNIVERSAL, ) .expect("address"); let label = AccountAlias::domainless("router".parse().expect("label"), DataSpaceId::UNIVERSAL); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world .contract_instances .insert(contract_address.clone(), Hash::new("contract-alias")); seed_account_alias_lease(&mut tx, &authority, &label); seed_contract_alias_manage_permissions( &mut tx, &authority, &"router::universal".parse().expect("alias"), ); let err = SetContractAlias::bind( contract_address, "router::universal".parse().expect("alias"), Some(11_000), ) .execute(&authority, &mut tx) .expect_err("account alias collision must fail"); domain_isi_exact_check!(bool => err.to_string() .contains("collides with an active account alias"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0129, "bind_account_alias_rejects_contract_alias_collision", "domain.rs", 135, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "44d29889a060035253718c4f63f2197478590d0c15f11772ae7a61fbbdee6917", "d58012a81014b8862eb95b615367c114b99dfc3efc377a4c6262254adaf0c36c", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let contract_address = ContractAddress::derive( &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E" .parse() .expect("canonical test network id"), &authority, 0, DataSpaceId::UNIVERSAL, ) .expect("address"); let label = AccountAlias::domainless("router".parse().expect("label"), DataSpaceId::UNIVERSAL); let account = Account { id: authority.clone(), metadata: Metadata::default(), label: None, uaid: None, opaque_ids: Vec::new(), }; let (account_id, account_value) = account.into_key_value(); state.world.accounts.insert(account_id, account_value); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); tx.world.add_account_permission( &authority, Permission::from(CanManageAccountAlias { scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL), }), ); seed_account_alias_lease(&mut tx, &authority, &label); tx.world .contract_instances .insert(contract_address.clone(), Hash::new("contract-alias")); tx.world .bind_contract_alias( &contract_address, "router::universal".parse().expect("alias"), Some(11_000), Some(11_000 + 369u64 * 60 * 60 * 1_000), 10_000, ) .expect("seed contract alias"); let err = EnsureTestAccountAliasBinding { account: authority.clone(), alias: Some(label), lease_expiry_ms: None, } .execute(&authority, &mut tx) .expect_err("contract alias collision must fail"); domain_isi_exact_check!(bool => err.to_string() .contains("collides with an active contract alias"), "unexpected error: {err}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0130, "set_asset_definition_alias_grace_window_sweeps_after_expiry", "domain.rs", 136, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "76c4f2b491b7a5738ba606062a548cc1d1a1bb819d5acb61e23737f42157f270", "771a6379bc3b4f98101a035421f46d51cb406b18bd6dfa8b6435c0d77e24be04", 5 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-grace", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components(domain_id, "usd".parse().expect("name")); let definition = NewAssetDefinition { id: definition_id.clone(), name: "USD".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register asset definition"); let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias"); let lease_expiry = 11_000_u64; let grace_until = lease_expiry + 369u64 * 60 * 60 * 1_000; SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), Some(lease_expiry)) .execute(&authority, &mut tx) .expect("bind alias"); let swept_at_grace = tx.world.sweep_expired_asset_definition_aliases(grace_until); domain_isi_exact_check!(bool => swept_at_grace.is_empty(), "alias must remain bound while still inside grace window"); domain_isi_exact_check!(eq => tx.world.asset_definition_aliases.get(&alias), Some(&definition_id), "alias should still resolve during grace window"); let swept_after_grace = tx .world .sweep_expired_asset_definition_aliases(grace_until + 1); domain_isi_exact_check!(eq => swept_after_grace, vec![definition_id.clone()], "sweep should unbind alias after grace window"); domain_isi_exact_check!(bool => tx.world.asset_definition_aliases.get(&alias).is_none(), "alias index should be removed after grace expiry"); domain_isi_exact_check!(bool => tx.world .asset_definition_alias_bindings .get(&definition_id) .is_none(), "binding record should be removed after grace expiry"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0131, "set_asset_definition_alias_rejects_expired_lease_at_bind_time", "domain.rs", 137, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "6bdb867c8e79e7a8043fd17956276cf1f70579e35f95752d2489bf0e394f41f6", "a5335493fddf3a38a0d16bb69ebc954a312860cef5d4929add0c3a7dc4f61ead", 1 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("alias-past-expiry", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components(domain_id, "usd".parse().expect("name")); let definition = NewAssetDefinition { id: definition_id.clone(), name: "USD".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 10_000, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register asset definition"); let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias"); let err = SetAssetDefinitionAlias::bind(definition_id, alias, Some(10_000)) .execute(&authority, &mut tx) .expect_err("expired lease should be rejected"); let debug = format!("{err:?}"); domain_isi_exact_check!(bool => debug.contains("lease_expiry_ms must be greater than the current block timestamp"), "unexpected error: {debug}"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0132, "legacy_offline_metadata_is_ordinary_metadata", "domain.rs", 138, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "b303e69d9e90741d96833c1af3490cfe1eda028690c0039f83850af8664c47b9", "61726c85d116fa80de51c66828b13e070eab605dc28fbba12a53061bbe542f79", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("offline3", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let asset_name: Name = "gbp".parse().expect("asset name"); let definition_id = AssetDefinitionId::derive_from_components(domain_id.clone(), asset_name); let new_definition = NewAssetDefinition { id: definition_id.clone(), name: "GBP".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(new_definition) .execute(&authority, &mut tx) .expect("register asset definition"); domain_isi_exact_check!(bool => tx.settlement .offline .escrow_accounts .get(&definition_id) .is_none(), "escrow mapping should not be created before metadata update"); SetKeyValue::asset_definition( definition_id.clone(), "offline.enabled".parse().expect("legacy metadata key"), Json::new(true), ) .execute(&authority, &mut tx) .expect("set ordinary metadata"); domain_isi_exact_check!(bool => tx.settlement .offline .escrow_accounts .get(&definition_id) .is_none(), "metadata must not create offline runtime state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0133, "legacy_offline_false_metadata_does_not_change_runtime_state", "domain.rs", 139, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "39c36f1fae35a7f9a587edada0951c055c924eef38dfb3cd94398f91ee4b00d5", "7d8878e7f2ad346d5de1e9ef1dd940cc0b4651291fbf8555524f78756a52fd10", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id = DomainId::try_new("offline-disable", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id, "cash".parse().expect("asset name"), ); let definition = NewAssetDefinition { id: definition_id.clone(), name: "Offline cash".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register asset definition"); let metadata_key: Name = "offline.enabled".parse().expect("legacy metadata key"); SetKeyValue::asset_definition( definition_id.clone(), metadata_key.clone(), Json::new(false), ) .execute(&authority, &mut tx) .expect("store ordinary metadata"); domain_isi_exact_check!(eq => tx.world .asset_definition(&definition_id) .expect("asset definition remains registered") .metadata() .get(&metadata_key), Some(&Json::new(false))); domain_isi_exact_check!(bool => tx.settlement.offline.escrow_accounts.is_empty(), "legacy-looking metadata must not materialize offline state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0134, "removing_legacy_offline_metadata_does_not_change_runtime_state", "domain.rs", 140, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "8a5a04a9ca44884c8f1e21951f6b37a01cf6b144fba8a7c2738ac43a8b75e615", "3a8a60237ac1727b90c50a79e78d11656d52191d9f295afc72501964f8570dc8", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id = DomainId::try_new("offline-remove", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id, "cash".parse().expect("asset name"), ); let definition = NewAssetDefinition { id: definition_id.clone(), name: "Offline cash".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register asset definition"); let metadata_key: Name = "offline.enabled".parse().expect("legacy metadata key"); SetKeyValue::asset_definition(definition_id.clone(), metadata_key.clone(), Json::new(true)) .execute(&authority, &mut tx) .expect("store ordinary metadata"); RemoveKeyValue::asset_definition(definition_id.clone(), metadata_key.clone()) .execute(&authority, &mut tx) .expect("remove offline opt-in metadata"); domain_isi_exact_check!(bool => tx.world .asset_definition(&definition_id) .expect("asset definition remains registered") .metadata() .get(&metadata_key) .is_none(), "metadata must be removed"); domain_isi_exact_check!(bool => tx.settlement.offline.escrow_accounts.is_empty(), "metadata removal must not materialize offline state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0135, "legacy_offline_true_metadata_does_not_change_runtime_state", "domain.rs", 141, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "0b104e4e97b88901a43dbd6ebd4f52a4083f072b1740c3d7e0f8ac9f71741a3b", "5755a2eaec71245041c496528fb9ba6a062f843a6c166b4453e4771d7af5f704", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("offline-metadata-disabled", "universal").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let definition_id = AssetDefinitionId::derive_from_components( domain_id, "gbp".parse().expect("asset name"), ); let definition = NewAssetDefinition { id: definition_id.clone(), name: "GBP".to_owned(), description: None, alias: None, spec: NumericSpec::integer(), mintable: Mintable::Infinitely, logo: None, metadata: Metadata::default(), balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global, owning_domain: None, }; let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition(definition) .execute(&authority, &mut tx) .expect("register baseline asset definition"); let metadata_key: Name = "offline.enabled".parse().expect("legacy metadata key"); SetKeyValue::asset_definition(definition_id.clone(), metadata_key.clone(), Json::new(true)) .execute(&authority, &mut tx) .expect("store ordinary metadata"); domain_isi_exact_check!(eq => tx.world .asset_definition(&definition_id) .expect("baseline definition remains registered") .metadata() .get(&metadata_key), Some(&Json::new(true)), "metadata should be stored unchanged"); domain_isi_exact_check!(bool => tx.settlement.offline.escrow_accounts.is_empty(), "legacy-looking metadata must not materialize offline state"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0136, "unregister_asset_definition_rejects_when_definition_has_repo_agreement_state", "domain.rs", 142, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "c95aa2e57e113c95fb2dc2bf3d5fe02354a42ea9d3b6c249e99933b7f4448be3", "22e602c7a4d6492772817fe7b9ff1dcbeade96ba2803f2cce00635e1ab558d67", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); let counterparty_domain: DomainId = DomainId::try_new("counter", "guard").expect("counterparty domain"); seed_domain(&mut state, &asset_domain, &authority); seed_domain(&mut state, &counterparty_domain, &authority); let initiator = AccountId::new(checked_keypair().public_key().clone()); let counterparty = AccountId::new(checked_keypair().public_key().clone()); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain.clone(), "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); let repo_id: iroha_data_model::repo::RepoAgreementId = "repo_asset_guard".parse().expect("repo agreement id"); tx.world .insert_repo_agreement_entry(iroha_data_model::repo::RepoAgreement::new( repo_id, initiator.clone(), counterparty.clone(), iroha_data_model::repo::RepoCashLeg { asset_definition_id: asset_definition_id.clone(), quantity: Quantity::from(10_u32), }, AssetId::new(asset_definition_id.clone(), counterparty.clone()), iroha_data_model::repo::RepoCollateralLeg::new( AssetDefinitionId::derive_from_components( asset_domain.clone(), "bond".parse().unwrap(), ), Quantity::from(12_u32), ), AssetId::new( AssetDefinitionId::derive_from_components( asset_domain, "bond".parse().unwrap(), ), counterparty, ), 250, 1_000, 1, iroha_data_model::repo::RepoGovernance::with_defaults(1_000, 60), None, )); let err = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect_err("asset definition with repo agreement reference must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("repo agreement state"), "error should explain repo agreement conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_some(), "asset definition should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0137, "unregister_asset_definition_rejects_when_definition_is_governance_voting_asset", "domain.rs", 143, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "e7a941f154338192109715e1a191f6579a35aaa18a0a8fda913fa93260fcf7d3", "5002967d7569a042178e7cc2a2cc51cd10001d9f7aabc173ff1a4896f300f2de", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); seed_domain(&mut state, &asset_domain, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain, "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.gov.voting_asset_id = asset_definition_id.clone(); let err = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect_err("governance voting asset definition must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("governance voting asset definition"), "error should explain governance voting-asset conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_some(), "asset definition should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0138, "unregister_asset_definition_rejects_immutable_governance_lock_custody_after_config_change", "domain.rs", 144, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "05e1cc0f45af60550b7a9d574c53da93838ebcf0c07812ea4c605458ceaca72d", "5f224b31cb2aec4feb4c11d9c784189356dc76cb20be57ed3c5f45acebd7a1d0", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); seed_domain(&mut state, &asset_domain, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components( asset_domain.clone(), "locked".parse().unwrap(), ); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "locked".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register retained custody asset definition"); let owner = (*BOB_ID).clone(); let mut locks = GovernanceLocksForReferendum::default(); locks.locks.insert( owner.clone(), GovernanceLockRecord { owner, amount: Quantity::from(150_u32), slashed: Quantity::zero(), expiry_height: 10, direction: 0, duration_blocks: 3_600, custody: Some(GovernanceLockCustody { escrowed: true, asset_definition_id: asset_definition_id.clone(), bond_escrow_account: authority.clone(), slash_receiver_account: authority.clone(), }), }, ); tx.world .put_governance_locks("retained-asset-custody".to_owned(), locks); tx.gov.voting_asset_id = AssetDefinitionId::derive_from_components(asset_domain, "replacement".parse().unwrap()); let err = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect_err("immutable lock custody asset definition must remain registered"); domain_isi_exact_check!(bool => err.to_string() .contains("retained by immutable governance lock custody"), "error should identify retained lock custody: {err}"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_some(), "custody asset definition must remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0139, "unregister_asset_definition_rejects_when_definition_is_governance_viral_reward_asset", "domain.rs", 145, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "8d4511395e95444150fe5e6437f51746b22de642d82f5a5ffeb449021c0c57d8", "06e4d3bf50adce9f5302be57637a0ec16f6ff320b2f9316041f8f20b991d00ab", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); seed_domain(&mut state, &asset_domain, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain, "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.gov.viral_incentives.reward_asset_definition_id = asset_definition_id.clone(); let err = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect_err("governance viral reward asset definition must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("governance viral reward asset definition"), "error should explain governance viral reward-asset conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_some(), "asset definition should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0140, "unregister_asset_definition_rejects_when_definition_is_oracle_reward_asset", "domain.rs", 146, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "ad40c52502e57d80562e8687f53b5eb7c16b1c9b108c924a38a882dc3857c3e5", "d5a3c5215681b4dc4970815540ca929697cbb03cf4a40f1bf31c6dc0438e2096", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); seed_domain(&mut state, &asset_domain, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain, "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.oracle.economics.reward_asset = asset_definition_id.clone(); let err = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect_err("oracle reward asset definition must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("oracle reward asset definition"), "error should explain oracle reward-asset conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_some(), "asset definition should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0141, "unregister_asset_definition_rejects_when_definition_is_nexus_fee_asset", "domain.rs", 147, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "2a16ae23048ea5da7f988d8c720e0afe63ba7fda64be379aa11f2e20104d77d5", "4b7d87264b0301fdc5ec9e9f62202788df01226d0b63e1124a5c4ed4a764dd62", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); seed_domain(&mut state, &asset_domain, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain, "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.nexus.fees.fee_asset_id = asset_definition_id.to_string(); let err = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect_err("nexus fee asset definition must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("nexus fee asset definition"), "error should explain nexus fee-asset conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_some(), "asset definition should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0142, "unregister_asset_definition_rejects_when_definition_is_nexus_staking_asset", "domain.rs", 148, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "2172a3d25bd9d810e405a756441e2b0490699c032f79d0f1e833c4bba82e8350", "2c25463071d8712df329745e13d4d13bc74b6c288d468f8c453dff9566d1a009", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); seed_domain(&mut state, &asset_domain, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain, "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.nexus.staking.stake_asset_id = asset_definition_id.to_string(); let err = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect_err("nexus staking asset definition must not be unregistered"); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("nexus staking asset definition"), "error should explain nexus staking-asset conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_some(), "asset definition should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0143, "unregister_asset_definition_removes_associated_permissions_from_accounts_and_roles", "domain.rs", 149, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "609a7017feb9a699653c9fbdb1723ac79ab0793c689652d5760bd6564ac26aa0", "c1328fa530606ce8588620b5035f2f7ecaf59e932d0881ea8a23b188bf4d6dc6", 14 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); let holder_domain: DomainId = DomainId::try_new("holder", "guard").expect("holder domain id"); seed_domain(&mut state, &asset_domain, &authority); seed_domain(&mut state, &holder_domain, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain.clone(), "usd".parse().unwrap()); let asset_account = AccountId::new(checked_keypair().public_key().clone()); let holder_id = AccountId::new(checked_keypair().public_key().clone()); let asset_id = AssetId::new(asset_definition_id.clone(), asset_account.clone()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::account(NewAccount::new(asset_account.clone())) .execute(&authority, &mut tx) .expect("register asset account"); Register::account(NewAccount::new(holder_id.clone())) .execute(&authority, &mut tx) .expect("register holder account"); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); let alias: AssetDefinitionAlias = "usd#universal".parse().expect("asset alias"); let bound_at_ms = tx.block_unix_timestamp_ms(); tx.world .bind_asset_definition_alias( &asset_definition_id, alias.clone(), None, None, bound_at_ms, ) .expect("bind exact-permission fixture alias"); let permission_with_definition: Permission = iroha_executor_data_model::permission::asset_definition::CanModifyAssetDefinitionMetadata { asset_definition: asset_definition_id.clone(), } .into(); let permission_with_confidential_policy: Permission = iroha_executor_data_model::permission::asset_definition::CanManageAssetDefinitionConfidentialPolicy { asset_definition: asset_definition_id.clone(), } .into(); let permission_with_exact_alias: Permission = CanManageAssetDefinitionAlias { scope: AssetDefinitionAliasPermissionScope::Alias(ResolvedAssetDefinitionAliasV1::new( alias, DataSpaceId::UNIVERSAL, asset_definition_id.clone(), )), } .into(); let permission_with_asset: Permission = iroha_executor_data_model::permission::asset::CanModifyAssetMetadata { asset: asset_id, } .into(); Grant::account_permission(permission_with_definition.clone(), holder_id.clone()) .execute(&authority, &mut tx) .expect("grant definition permission to holder"); Grant::account_permission( permission_with_confidential_policy.clone(), holder_id.clone(), ) .execute(&authority, &mut tx) .expect("grant confidential policy permission to holder"); Grant::account_permission(permission_with_asset.clone(), holder_id.clone()) .execute(&authority, &mut tx) .expect("grant asset permission to holder"); Grant::account_permission(permission_with_exact_alias.clone(), holder_id.clone()) .execute(&authority, &mut tx) .expect("grant exact alias permission to holder"); let role_id: RoleId = "ASSET_CLEANUP".parse().expect("role id"); Register::role(Role::new(role_id.clone(), holder_id.clone())) .execute(&authority, &mut tx) .expect("register role"); Grant::role_permission(permission_with_definition.clone(), role_id.clone()) .execute(&authority, &mut tx) .expect("grant definition permission to role"); Grant::role_permission(permission_with_confidential_policy.clone(), role_id.clone()) .execute(&authority, &mut tx) .expect("grant confidential policy permission to role"); Grant::role_permission(permission_with_asset.clone(), role_id.clone()) .execute(&authority, &mut tx) .expect("grant asset permission to role"); Grant::role_permission(permission_with_exact_alias.clone(), role_id.clone()) .execute(&authority, &mut tx) .expect("grant exact alias permission to role"); domain_isi_exact_check!(bool => tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| { perms.contains(&permission_with_definition) && perms.contains(&permission_with_confidential_policy) && perms.contains(&permission_with_asset) && perms.contains(&permission_with_exact_alias) }), "holder should have permissions before unregister"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => role.permissions() .any(|perm| perm == &permission_with_definition), "role should include definition permission before unregister"); domain_isi_exact_check!(bool => role.permissions() .any(|perm| perm == &permission_with_confidential_policy), "role should include confidential policy permission before unregister"); domain_isi_exact_check!(bool => role.permissions() .any(|perm| perm == &permission_with_asset), "role should include asset permission before unregister"); domain_isi_exact_check!(bool => role.permissions() .any(|perm| perm == &permission_with_exact_alias), "role should include exact alias permission before unregister"); Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect("unregister asset definition"); domain_isi_exact_check!(bool => !tx.world .account_permissions .get(&holder_id) .is_some_and(|perms| { perms.contains(&permission_with_definition) || perms.contains(&permission_with_confidential_policy) || perms.contains(&permission_with_asset) || perms.contains(&permission_with_exact_alias) }), "holder permissions should be removed"); let role = tx.world.roles.get(&role_id).expect("role should exist"); domain_isi_exact_check!(bool => !role .permissions() .any(|perm| perm == &permission_with_confidential_policy), "role confidential policy permission should be removed"); domain_isi_exact_check!(bool => !role .permissions() .any(|perm| perm == &permission_with_definition), "role definition permission should be removed"); domain_isi_exact_check!(bool => !role .permissions() .any(|perm| perm == &permission_with_asset), "role asset permission should be removed"); domain_isi_exact_check!(bool => !role .permissions() .any(|perm| perm == &permission_with_exact_alias), "role exact alias permission should be removed"); domain_isi_exact_check!(bool => !role .permission_epochs() .contains_key(&permission_with_confidential_policy), "confidential policy permission epoch should be pruned"); domain_isi_exact_check!(bool => !role .permission_epochs() .contains_key(&permission_with_definition), "definition permission epoch should be pruned"); domain_isi_exact_check!(bool => !role .permission_epochs() .contains_key(&permission_with_asset), "asset permission epoch should be pruned"); domain_isi_exact_check!(bool => !role .permission_epochs() .contains_key(&permission_with_exact_alias), "exact alias permission epoch should be pruned"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0144, "unregister_asset_definition_removes_offline_escrow_mapping", "domain.rs", 150, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "643e50e9c74d366918b69a9cb18e402ceacd503a0075b744b5f6d8d36311ee6e", "4a14c41941e997f7bacc7de83cb980970732526ed64d27708d99a5c2d2e0d890", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); seed_domain(&mut state, &asset_domain, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain, "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.settlement .offline .escrow_accounts .insert(asset_definition_id.clone(), ALICE_ID.clone()); domain_isi_exact_check!(bool => tx.settlement .offline .escrow_accounts .get(&asset_definition_id) .is_some(), "escrow mapping should exist before unregister"); Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect("unregister asset definition"); domain_isi_exact_check!(bool => tx.settlement .offline .escrow_accounts .get(&asset_definition_id) .is_none(), "escrow mapping should be removed with asset definition"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0145, "unregister_asset_definition_rejects_when_definition_has_committed_settlement_receipt", "domain.rs", 151, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "ef660095b25d8c3283fb134ee24068ccad8e7bdfa27d08065b854f321c1880e2", "6977db95d35bad2a69d29f20c5972b4b2bcefdf7a4f2a4baeca0aa3dedbd3021", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); let counterparty_domain: DomainId = DomainId::try_new("counter", "guard").expect("counterparty domain"); seed_domain(&mut state, &asset_domain, &authority); seed_domain(&mut state, &counterparty_domain, &authority); let from = AccountId::new(checked_keypair().public_key().clone()); let to = AccountId::new(checked_keypair().public_key().clone()); let asset_definition_id = AssetDefinitionId::derive_from_components(asset_domain, "usd".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "usd".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); let settlement_id: iroha_data_model::isi::SettlementId = "settle_asset_guard".parse().expect("settlement id"); let receipt = iroha_data_model::isi::SettlementReceipt { kind: iroha_data_model::isi::SettlementKind::Dvp, authority: from.clone(), plan: iroha_data_model::isi::SettlementPlan::default(), metadata: Metadata::default(), block_height: 1, block_hash: iroha_crypto::HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked( Hash::prehashed([0; Hash::LENGTH]), ), executed_at_ms: 1, legs: [ iroha_data_model::isi::SettlementLegSnapshot { role: iroha_data_model::isi::SettlementLegRole::Delivery, leg: iroha_data_model::isi::SettlementLeg::new( asset_definition_id.clone(), Quantity::one(), from.clone(), to.clone(), ), }, iroha_data_model::isi::SettlementLegSnapshot { role: iroha_data_model::isi::SettlementLegRole::Payment, leg: iroha_data_model::isi::SettlementLeg::new( AssetDefinitionId::derive_from_components( counterparty_domain, "eur".parse().expect("asset name"), ), Quantity::one(), to, from, ), }, ], fx_corridor: None, }; tx.world.settlement_receipts.insert(settlement_id, receipt); let err = Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect_err( "asset definition with a committed settlement receipt must not be unregistered", ); let err_string = err.to_string(); domain_isi_exact_check!(bool => err_string.contains("committed settlement receipt"), "error should explain settlement receipt conflict: {err_string}"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_some(), "asset definition should remain after rejected unregister"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0146, "unregister_asset_definition_ignores_mismatched_public_lane_reward_record", "domain.rs", 152, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "4d15329ed60fc914f7c00ce70bdbe3b4a0295ca3bf17832768d7afd4d2069bdc", "1904d46d0162e0258cb3d364679033b96cac21296dcd7bc4e3fe6cc4e1ef5ab5", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id"); seed_domain(&mut state, &domain_id, &authority); let account_id = AccountId::new(checked_keypair().public_key().clone()); let asset_definition_id = AssetDefinitionId::derive_from_components(domain_id, "fee".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "fee".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.world.public_lane_rewards.insert( (LaneId::SINGLE, 1), iroha_data_model::nexus::PublicLaneRewardRecord { lane_id: LaneId::new(1), epoch: 1, asset: AssetId::new(asset_definition_id.clone(), account_id.clone()), total_reward: Quantity::from(1_u32), shares: vec![iroha_data_model::nexus::PublicLaneRewardShare { account: account_id, role: iroha_data_model::nexus::PublicLaneRewardRole::Validator, amount: Quantity::from(1_u32), }], metadata: Metadata::default(), }, ); Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect("mismatched public-lane reward row must not block asset definition unregister"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_none(), "asset definition should be removed when only malformed rewards reference it"); domain_isi_exact_check!(bool => tx.world .public_lane_rewards .get(&(LaneId::SINGLE, 1)) .is_some(), "malformed reward row remains as stored"); });

    core_domain_logical_case!(#[test] sync core_domain_case_0147, "unregister_asset_definition_removes_confidential_state", "domain.rs", 153, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "c4901099b9a80ecf0a43b6ddecb94b1ae4e707054a27dd93e687075815d4dd70", "8fa83fa95d032ae023d04e9c518498ccf94a6d687488a8b5db939faf525eae42", 2 => { let mut state = test_state(); let authority = (*ALICE_ID).clone(); let domain_id: DomainId = DomainId::try_new("zk", "guard").expect("domain id"); seed_domain(&mut state, &domain_id, &authority); let asset_definition_id = AssetDefinitionId::derive_from_components(domain_id, "shield".parse().unwrap()); let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0); let mut block = state.block(header); let mut tx = block.transaction(); Register::asset_definition({ let __asset_definition_id = asset_definition_id.clone(); AssetDefinition::numeric( __asset_definition_id.clone(), "shield".to_owned(), iroha_data_model::asset::AssetBalancePolicy::Global, None, ) }) .execute(&authority, &mut tx) .expect("register asset definition"); tx.world.zk_assets.insert( asset_definition_id.clone(), crate::state::ZkAssetState::default(), ); Unregister::asset_definition(asset_definition_id.clone()) .execute(&authority, &mut tx) .expect("unregister asset definition"); domain_isi_exact_check!(bool => tx.world .asset_definitions .get(&asset_definition_id) .is_none(), "asset definition should be removed"); domain_isi_exact_check!(bool => tx.world.zk_assets.get(&asset_definition_id).is_none(), "confidential state should be removed with asset definition"); });
}
