//! One-time, lossless migration of a transparent issue. The caller authenticates
//! the source before using it and reads the target independently after staging.
//! An image is not a grant of authority or a snapshot of the entire World.

/// Materialize and independently read a migrated issue in current storage order.
pub mod producer;

use super::{InventoryError, IssuedDefinition, IssuedHolding, IssuedInventory};
use crate::{AdoptionRekey, retired_controller};
use iroha_data_model::{
    account::{AccountController, AccountId},
    asset::{AssetBalancePolicy, AssetDefinitionId, AssetId},
};
use iroha_primitives::numeric::{NumericSpec, Quantity};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// Scoped financial evidence that must accompany the migrated balance keys.
/// The same commitments must be reproduced from the target records.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_adoption_import::RetainedControlsV1")]
pub struct RetainedControlsV1 {
    /// All monetary actions in their original execution order.
    pub movements: [u8; 32],
    /// Exact issuer grants, reserve registrations and administrative permissions.
    pub authorities: [u8; 32],
    /// Complete retained wallet ledger, including proofs and spent claims.
    pub wallet_rows: [u8; 32],
    /// Number of original wallet keys. Empty ledgers require an explicit empty-set digest.
    pub wallet_count: u64,
    /// Signed wallet actions and their original receipts.
    pub wallet_actions: [u8; 32],
}

impl RetainedControlsV1 {
    /// Canonical commitment to the distinct retained evidence classes.
    ///
    /// # Errors
    /// Refuses missing commitments and encoding errors.
    pub fn digest(&self) -> Result<[u8; 32], MigrationRefusal> {
        if [
            self.movements,
            self.authorities,
            self.wallet_rows,
            self.wallet_actions,
        ]
        .contains(&[0; 32])
        {
            return Err(MigrationRefusal::Controls);
        }
        let bytes = norito::encode_canonical(self).map_err(|_| MigrationRefusal::Encoding)?;
        Ok(Sha256::new()
            .chain_update(b"iroha:taira:financial-controls:v1\0")
            .chain_update(bytes)
            .finalize()
            .into())
    }
}

/// Explicitly separate restricted reserves from ordinary holdings. The
/// controller is preserved even for a zero-balance issuer or delegate.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::MigratedControllerV1")]
pub struct MigratedControllerV1 {
    /// Canonical predecessor bytes for historical lookup.
    pub retired: Vec<u8>,
    /// Target ID derived from the complete controller.
    pub account: AccountId,
    /// Exact signing key or weighted policy to store in the controller table.
    pub controller: AccountController,
    /// True only for the application's segregated reserve accounts.
    pub reserve: bool,
}

/// A current-format inventory suitable for independent construction and read-back.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::MigratedIssueV1")]
pub struct MigratedIssueV1 {
    /// Immutable definition.
    pub id: AssetDefinitionId,
    /// Target issuer.
    pub owner: AccountId,
    /// Original precision.
    pub spec: NumericSpec,
    /// Original scope policy.
    pub policy: AssetBalancePolicy,
    /// Exact recorded supply.
    pub supply: Quantity,
    /// Canonical target accounts, sorted by current ID.
    pub accounts: Vec<MigratedControllerV1>,
    /// Canonical full balance keys, sorted by current ID and scope.
    pub holdings: Vec<(AssetId, Quantity)>,
    /// Authenticated read-back commitments of the protected stores.
    pub controls: RetainedControlsV1,
}

/// A refusal never discloses any account or amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum MigrationRefusal {
    /// Source/target ledger discrepancy.
    #[error(transparent)]
    Balance(#[from] InventoryError),
    /// A controller is ambiguous, lost or misclassified.
    #[error("controller map differs from the authenticated predecessor")]
    Controller,
    /// A reserve is not bound to its evidence.
    #[error("missing or changed protected state")]
    Controls,
    /// Canonical wire encoding failed.
    #[error("invalid issued-asset migration encoding")]
    Encoding,
}

/// A validated one-to-one image, constructible only from a full independent source.
#[derive(Debug)]
pub struct IssueMigration {
    image: MigratedIssueV1,
    expected: IssuedInventory,
}

impl IssueMigration {
    /// Rebuild all keys, controllers, balance scopes and supply from the
    /// locally authenticated source projection. A byte comparison alone
    /// could accept the same malformed image exported on both sides.
    ///
    /// # Errors
    /// Refuses inconsistent, noncanonical or ambiguous source projections.
    pub fn from_projection(source: &MigratedIssueV1) -> Result<Self, MigrationRefusal> {
        let by_id: BTreeMap<_, _> = source
            .accounts
            .iter()
            .map(|row| (&row.account, &row.retired))
            .collect();
        if by_id.len() != source.accounts.len() {
            return Err(MigrationRefusal::Controller);
        }
        let original = |id: &AccountId| {
            by_id
                .get(id)
                .map(|old| old.to_vec())
                .ok_or(MigrationRefusal::Controller)
        };
        let definition = IssuedDefinition {
            id: source.id.clone(),
            owner: original(&source.owner)?,
            spec: source.spec,
            policy: source.policy,
            supply: source.supply.clone(),
        };
        let holdings = source
            .holdings
            .iter()
            .map(|(asset, amount)| {
                Ok(IssuedHolding {
                    holder: original(asset.account())?,
                    definition: asset.definition().clone(),
                    scope: *asset.scope(),
                    amount: amount.as_numeric().clone(),
                })
            })
            .collect::<Result<Vec<_>, MigrationRefusal>>()?;
        let reserves = source
            .accounts
            .iter()
            .filter(|row| row.reserve)
            .map(|row| row.retired.clone())
            .collect();
        let expected = Self::stage(
            definition,
            holdings,
            source.accounts.iter().map(|row| row.retired.clone()),
            &reserves,
            source.controls,
        )?;
        expected.compare(source)?;
        Ok(expected)
    }

    /// Map every signing controller, including historical counterparties and
    /// currently unfunded authorities. Protocol custody needs its own typed
    /// owner adapter and must not be passed as a signing controller.
    ///
    /// # Errors
    /// Refuses unmapped or duplicate controllers, missing reserve protections,
    /// or a change in ownership, scope, quantity or total.
    pub fn stage(
        definition: IssuedDefinition<Vec<u8>>,
        holdings: impl IntoIterator<Item = IssuedHolding>,
        controllers: impl IntoIterator<Item = Vec<u8>>,
        reserves: &BTreeSet<Vec<u8>>,
        controls: RetainedControlsV1,
    ) -> Result<Self, MigrationRefusal> {
        controls.digest()?;
        let mut ids = BTreeSet::new();
        for id in controllers {
            if !ids.insert(id) {
                return Err(MigrationRefusal::Controller);
            }
        }
        if !reserves.is_subset(&ids) || (reserves.is_empty() != (controls.wallet_count == 0)) {
            return Err(MigrationRefusal::Controls);
        }
        let table = AdoptionRekey::new()
            .account_table(ids, 0x0171)
            .map_err(|_| MigrationRefusal::Controller)?;
        let expected = IssuedInventory::remap(&table, definition, holdings)?;
        let mut accounts = Vec::with_capacity(table.rows().len());
        for row in table.rows() {
            let controller =
                retired_controller(&row.retired).map_err(|_| MigrationRefusal::Controller)?;
            let account = AccountId::from_id_bytes(row.new_id);
            if !account.is_bound_to(&controller) || row.derived.is_some() {
                return Err(MigrationRefusal::Controller);
            }
            accounts.push(MigratedControllerV1 {
                retired: row.retired.clone(),
                account,
                controller,
                reserve: reserves.contains(&row.retired),
            });
        }
        let d = expected.definition();
        let image = MigratedIssueV1 {
            id: d.id.clone(),
            owner: d.owner.clone(),
            spec: d.spec,
            policy: d.policy,
            supply: d.supply.clone(),
            accounts,
            holdings: expected.holdings().clone().into_iter().collect(),
            controls,
        };
        Ok(Self { image, expected })
    }

    /// Exact one-time staged rows. These must stay separate from live storage.
    #[must_use]
    pub fn staged(&self) -> &MigratedIssueV1 {
        &self.image
    }

    /// Compare the independent storage export and compute the row digest used
    /// in the four-validator migration statement. No deposited balance can
    /// become an unrestricted reserve or inherit a different signing policy.
    ///
    /// # Errors
    /// Refuses any difference, including duplicate keys or removed unfunded authorities.
    pub fn compare(&self, target: &MigratedIssueV1) -> Result<[u8; 32], MigrationRefusal> {
        if target.controls != self.image.controls {
            return Err(MigrationRefusal::Controls);
        }
        if target.accounts != self.image.accounts {
            return Err(MigrationRefusal::Controller);
        }
        self.expected.reconcile(
            &IssuedDefinition {
                id: target.id.clone(),
                owner: target.owner.clone(),
                spec: target.spec,
                policy: target.policy,
                supply: target.supply.clone(),
            },
            target.holdings.clone(),
        )?;
        let ordered: BTreeMap<_, _> = target.holdings.iter().cloned().collect();
        if !ordered.into_iter().eq(target.holdings.iter().cloned()) {
            return Err(MigrationRefusal::Encoding);
        }
        let bytes = norito::encode_canonical(target).map_err(|_| MigrationRefusal::Encoding)?;
        Ok(Sha256::digest(bytes).into())
    }
}

#[cfg(test)]
mod tests;
