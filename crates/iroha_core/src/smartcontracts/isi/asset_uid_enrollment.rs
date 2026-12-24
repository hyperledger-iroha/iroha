//! Exact issuer enrollment and atomic activation after retained-state reconciliation.

use super::*;
use crate::state::{asset_fi, asset_uid, asset_uid_enrollment};
use iroha_data_model::{
    asset::{AssetBalancePolicy, uid_enrollment::AssetUidEnrollmentV1},
    isi::asset_uid_enrollment::{ActivateAssetUidEnrollmentV1, SetAssetUidSystemAccountV1},
};

fn owner(
    tx: &StateTransaction<'_, '_>,
    definition: &AssetDefinitionId,
    authority: &AccountId,
) -> Result<(), Error> {
    let value = tx.world.asset_definition(definition)?;
    if value.owned_by() != authority || value.balance_scope_policy() != AssetBalancePolicy::Global {
        return Err(asset_fi::reject(
            "asset enrollment requires the exact Global asset owner",
        ));
    }
    Ok(())
}

/// Accounts through which a due slash moves the staking currency: the escrow and sink of the
/// executing and pending policies, and every escrow that still holds bonded stake.
fn staking_custody<'a>(
    tx: &'a StateTransaction<'_, '_>,
    definition: &'a AssetDefinitionId,
) -> impl Iterator<Item = &'a AccountId> {
    let cuts = &tx.world.parameters;
    [cuts.get_before_block(), cuts.get()]
        .into_iter()
        .filter_map(|parameters| parameters.staking_policy())
        .filter(move |policy| &policy.stake_asset_id == definition)
        .flat_map(|policy| {
            [
                &policy.stake_escrow_account_id,
                &policy.slash_sink_account_id,
            ]
        })
        .chain(
            tx.world
                .public_lane_stake_reserves
                .iter()
                .filter(move |(asset, amount)| {
                    asset.definition() == definition && !amount.is_zero()
                })
                .map(|(asset, _)| asset.account()),
        )
}

/// A due slash runs inside block execution, where nobody can repair a disabled enrollment.
/// Its accounts therefore stay enrolled for as long as enrollment governs their currency.
pub(crate) fn ensure_staking_custody_stays_enabled(
    tx: &StateTransaction<'_, '_>,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> Result<(), Error> {
    if asset_uid_enrollment::enrollment_with_owner(tx.world(), definition, Some(tx.world()))?
        .is_some()
        && staking_custody(tx, definition).any(|custody| custody == account)
    {
        return Err(asset_fi::reject(
            "enrollment of staking custody cannot be disabled",
        ));
    }
    Ok(())
}

impl Execute for SetAssetUidSystemAccountV1 {
    fn execute(
        self,
        authority: &AccountId,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let value = self.account;
        owner(tx, &value.asset_definition_id, authority)?;
        tx.world.account(&value.account_id)?;
        let (world, owner) = (tx.world(), Some(tx.world()));
        let (definition, account) = (&value.asset_definition_id, &value.account_id);
        if asset_uid::binding_with_owner(world, definition, account, owner)?.is_some()
            || asset_fi::fi_with_owner(world, definition, account, owner)?.is_some()
            || tx
                .world
                .asset_escrows
                .iter()
                .any(|(_, record)| record.custody == value.account_id)
        {
            return Err(asset_fi::reject(
                "system enrollment cannot overlap retail, FI or native custody",
            ));
        }
        let old = asset_uid_enrollment::system_with_owner(world, definition, account, owner)?;
        if old.map_or(Some(1), |old| old.revision.checked_add(1)) != Some(value.revision) {
            return Err(asset_fi::reject(
                "system enrollment revision must advance exactly once",
            ));
        }
        if !value.enabled {
            ensure_staking_custody_stays_enabled(
                tx,
                &value.asset_definition_id,
                &value.account_id,
            )?;
        }
        let bytes = asset_uid::encode(&value)?;
        tx.world.smart_contract_state.insert(
            asset_uid_enrollment::system_key(&value.asset_definition_id, &value.account_id),
            bytes,
        );
        Ok(())
    }
}

impl Execute for ActivateAssetUidEnrollmentV1 {
    fn execute(
        self,
        authority: &AccountId,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        owner(tx, &self.asset_definition_id, authority)?;
        let (world, owner) = (tx.world(), Some(tx.world()));
        let definition = &self.asset_definition_id;
        if asset_uid_enrollment::enrollment_with_owner(world, definition, owner)?.is_some() {
            return Err(asset_fi::reject(
                "mandatory asset enrollment is already active",
            ));
        }
        asset_uid_enrollment::validate_reconciliation(world, definition, owner)?;
        for account in staking_custody(tx, definition) {
            use asset_uid_enrollment::BeneficialEnrollment::{Fi, Retail, System};
            if !matches!(
                asset_uid_enrollment::beneficial_with_owner(world, definition, account, owner)?,
                Some(Retail | Fi { enabled: true } | System { enabled: true })
            ) {
                return Err(asset_fi::reject(
                    "staking escrow and slash sink require an enabled enrollment",
                ));
            }
        }
        let value = AssetUidEnrollmentV1 {
            asset_definition_id: self.asset_definition_id,
            activated_at_height: tx.block_height(),
        };
        let bytes = asset_uid::encode(&value)?;
        tx.world.smart_contract_state.insert(
            asset_uid_enrollment::enrollment_key(&value.asset_definition_id),
            bytes,
        );
        Ok(())
    }
}

impl crate::smartcontracts::ValidQuery
    for iroha_data_model::query::asset_uid_enrollment::FindAssetUidEnrollmentV1
{
    fn execute(
        self,
        filter: iroha_data_model::query::dsl::CompoundPredicate<
            iroha_data_model::asset::uid_enrollment::AssetUidEnrollmentViewV1,
        >,
        state: &impl crate::state::StateReadOnly,
    ) -> Result<
        impl Iterator<Item = iroha_data_model::asset::uid_enrollment::AssetUidEnrollmentViewV1>,
        iroha_data_model::query::error::QueryExecutionFail,
    > {
        use iroha_data_model::query::{dsl::EvaluatePredicate, error::QueryExecutionFail};
        let ledger_time_ms = state.authenticated_query_ledger_time_ms().ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "enrollment query requires authenticated ledger time".into(),
            )
        })?;
        let as_of_height =
            u64::try_from(state.height()).map_err(|_| QueryExecutionFail::CapacityLimit)?;
        state
            .world()
            .asset_definition(&self.asset_definition_id)
            .map_err(|error| QueryExecutionFail::Conversion(error.to_string()))?;
        let enrollment = asset_uid_enrollment::enrollment(state.world(), &self.asset_definition_id)
            .map_err(|error| QueryExecutionFail::Conversion(error.to_string()))?;
        let row = iroha_data_model::asset::uid_enrollment::AssetUidEnrollmentViewV1 {
            asset_definition_id: self.asset_definition_id,
            enrollment,
            ledger_time_ms,
            as_of_height,
        };
        Ok(core::iter::once(row).filter(move |row| filter.applies(row)))
    }
}
