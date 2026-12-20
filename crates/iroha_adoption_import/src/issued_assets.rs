//! Exact offline reconciliation of transparent issued assets across account adoption.
//!
//! The checkpoint reader authenticates the source and inventories the target separately.
//! This module covers the definition's monetary fields and all balance keys. It does
//! not infer ownership from aliases, issue assets, or authorize a state transition.

use std::collections::BTreeMap;

use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinitionId, AssetId},
};
use iroha_primitives::numeric::{Numeric, NumericSpec, Quantity};
use thiserror::Error;

use crate::AccountTable;

pub mod migration;

/// Monetary fields read from the definition independently of the holdings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedDefinition<Owner> {
    /// Immutable asset identifier.
    pub id: AssetDefinitionId,
    /// Owner of the definition, who need not hold a balance.
    pub owner: Owner,
    /// Decimal precision of this asset.
    pub spec: NumericSpec,
    /// Rule for partitioning ownership by dataspace.
    pub policy: AssetBalancePolicy,
    /// Independently recorded outstanding supply.
    pub supply: Quantity,
}

/// A complete predecessor balance key and its exact decimal value.
#[derive(Clone, Debug)]
pub struct IssuedHolding {
    /// Definition in the predecessor key.
    pub definition: AssetDefinitionId,
    /// Canonical predecessor controller ID.
    pub holder: Vec<u8>,
    /// Original balance bucket.
    pub scope: AssetBalanceScope,
    /// Exact predecessor amount.
    pub amount: Numeric,
}

/// Failure to preserve the monetary inventory. Errors omit account identifiers and amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InventoryError {
    /// Definition or definition owner differs.
    #[error("issued asset definition mismatch")]
    Definition,
    /// The validated rekey table lacks a controller.
    #[error("unmapped asset controller")]
    Controller,
    /// The original policy forbids this bucket.
    #[error("incorrect holding scope")]
    Scope,
    /// A complete key occurs twice.
    #[error("duplicate holding")]
    Duplicate,
    /// A quantity is nonpositive or outside the asset's exact precision.
    #[error("invalid holding or supply precision")]
    Quantity,
    /// Checked decimal addition failed or the supply does not match.
    #[error("issued supply mismatch or overflow")]
    Supply,
    /// A target key is missing, unexpected or has a different amount.
    #[error("target inventory differs from the checkpoint")]
    Holdings,
}

/// Expected target state after a one-to-one account remapping.
#[derive(Debug)]
pub struct IssuedInventory {
    definition: IssuedDefinition<AccountId>,
    holdings: BTreeMap<AssetId, Quantity>,
}

impl IssuedInventory {
    /// Remap the entire transparent inventory without merging buckets or rounding.
    ///
    /// # Errors
    /// Refuses unmapped owners, duplicates, foreign assets, invalid scope or
    /// precision, overflow and discrepancies with the source supply.
    pub fn remap(
        table: &AccountTable,
        source: IssuedDefinition<Vec<u8>>,
        rows: impl IntoIterator<Item = IssuedHolding>,
    ) -> Result<Self, InventoryError> {
        let account = |old: &[u8]| {
            table
                .new_id(old)
                .map(AccountId::from_id_bytes)
                .map_err(|_| InventoryError::Controller)
        };
        let owner = account(&source.owner)?;
        let exact = |n: &Numeric| source.spec.check(n).map_err(|_| InventoryError::Quantity);
        exact(source.supply.as_numeric())?;
        let mut total = Quantity::zero();
        let mut holdings = BTreeMap::new();
        for row in rows {
            if row.definition != source.id {
                return Err(InventoryError::Definition);
            }
            if !matches!(
                (source.policy, row.scope),
                (AssetBalancePolicy::Global, AssetBalanceScope::Global)
                    | (
                        AssetBalancePolicy::DataspaceRestricted,
                        AssetBalanceScope::Dataspace(_)
                    )
            ) {
                return Err(InventoryError::Scope);
            }
            exact(&row.amount)?;
            let amount = Quantity::from_canonical_numeric(row.amount)
                .ok()
                .filter(|q| !q.is_zero())
                .ok_or(InventoryError::Quantity)?;
            let key = AssetId::with_scope(row.definition, account(&row.holder)?, row.scope);
            total = total
                .checked_add(&amount)
                .map_err(|_| InventoryError::Supply)?;
            if holdings.insert(key, amount).is_some() {
                return Err(InventoryError::Duplicate);
            }
        }
        if total != source.supply {
            return Err(InventoryError::Supply);
        }
        Ok(Self {
            definition: IssuedDefinition {
                id: source.id,
                owner,
                spec: source.spec,
                policy: source.policy,
                supply: total,
            },
            holdings,
        })
    }

    /// Expected definition with the independently remapped issuer.
    #[must_use]
    pub fn definition(&self) -> &IssuedDefinition<AccountId> {
        &self.definition
    }

    /// Expected exact quantities in target key order.
    #[must_use]
    pub fn holdings(&self) -> &BTreeMap<AssetId, Quantity> {
        &self.holdings
    }

    /// Compare against an independently read target definition and complete target inventory.
    ///
    /// # Errors
    /// Rejects changed definition fields and any difference in scoped holdings,
    /// including repeated rows and offsetting changes that conserve total supply.
    pub fn reconcile(
        &self,
        definition: &IssuedDefinition<AccountId>,
        rows: impl IntoIterator<Item = (AssetId, Quantity)>,
    ) -> Result<(), InventoryError> {
        if definition != &self.definition {
            return Err(InventoryError::Definition);
        }
        let mut remaining = self.holdings.clone();
        for (id, amount) in rows {
            if remaining.remove(&id).as_ref() != Some(&amount) {
                return Err(InventoryError::Holdings);
            }
        }
        if !remaining.is_empty() {
            return Err(InventoryError::Holdings);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
