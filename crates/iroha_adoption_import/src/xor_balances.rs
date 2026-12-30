//! Offline remapping of Minamoto's transparent XOR holdings at the adoption checkpoint.
//!
//! The checkpoint reader supplies the authenticated XOR definition, the independent
//! total and the complete set of XOR holdings. Each State key includes a balance
//! scope. A global balance and a balance in a data space remain distinct even
//! when the same account owns both. Claim entitlements are accounted for separately.

use std::collections::{BTreeMap, btree_map::Entry};

use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
};
use iroha_primitives::numeric::{Numeric, Quantity, XorQuantity};
use thiserror::Error;

use crate::{AccountTable, RekeyRefusal};

/// One predecessor holding from the checkpoint's XOR inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetiredXorBalance {
    /// Canonical predecessor account ID bytes from the holding key.
    pub retired: Vec<u8>,
    /// Exact asset definition from the holding key.
    pub definition: AssetDefinitionId,
    /// Original balance bucket, including its data space when restricted.
    pub scope: AssetBalanceScope,
    /// Exact decimal XOR amount in the checkpoint, before enforcing the target scale.
    pub amount: Numeric,
}

/// A complete remapped inventory in canonical State key order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XorBalances {
    definition: AssetDefinitionId,
    balances: BTreeMap<AssetId, XorQuantity>,
    total: XorQuantity,
}

/// A refusal to remap or reconcile an XOR inventory.
#[derive(Debug, Error)]
pub enum XorBalanceError {
    /// A supplied holding belongs to a different asset definition.
    #[error("expected XOR definition {expected}, found {found}")]
    WrongDefinition {
        /// Authenticated checkpoint definition.
        expected: AssetDefinitionId,
        /// Definition found in the holding.
        found: AssetDefinitionId,
    },
    /// A retired account is missing, a scoped key repeats or two accounts collide.
    #[error("XOR account mapping refused: {0:?}")]
    Accounts(Vec<RekeyRefusal>),
    /// A stored balance must be strictly positive.
    #[error("XOR holding {asset} has nonpositive quantity {amount}")]
    NonPositive {
        /// Affected holding.
        asset: Box<AssetId>,
        /// Original checkpoint value.
        amount: Numeric,
    },
    /// The exact source quantity cannot be represented at the network's XOR scale.
    #[error("XOR holding {asset} exceeds the network precision with quantity {amount}")]
    Precision {
        /// Affected holding.
        asset: Box<AssetId>,
        /// Original quantity, including every fractional digit.
        amount: Numeric,
    },
    /// An exact sum exceeds the bounded ledger decimal domain.
    #[error("XOR total overflow while adding {0}")]
    Overflow(AssetId),
    /// The independently supplied checkpoint total disagrees with the holdings.
    #[error("expected checkpoint XOR total {expected}, reconstructed {actual}")]
    TotalMismatch {
        /// Independently supplied total.
        expected: XorQuantity,
        /// Exact sum across the remapped holdings.
        actual: XorQuantity,
    },
    /// Two rows attempt to occupy the same imported holding.
    #[error("duplicate imported XOR holding {0}")]
    Duplicate(AssetId),
    /// A remapped holding is absent from the imported State.
    #[error("missing imported XOR holding {0}")]
    Missing(AssetId),
    /// An imported holding has no source holding.
    #[error("unexpected imported XOR holding {0}")]
    Unexpected(AssetId),
    /// An imported holding has a different exact amount.
    #[error("imported XOR holding {asset} has a different quantity {amount}")]
    Changed {
        /// Affected holding.
        asset: Box<AssetId>,
        /// Exact quantity observed in the imported State.
        amount: Quantity,
    },
}

/// Re-key an independently inventoried XOR balance set through the validated account table.
///
/// The caller supplies the checkpoint's XOR definition independently of the rows.
/// Quantities remain decimal XOR throughout. No rounding, unit conversion or
/// summing of coincident keys is permitted.
///
/// # Errors
///
/// Returns a typed refusal for a different definition, a failed account mapping,
/// a repeated key, a nonpositive or over-precision amount, arithmetic overflow
/// or a difference from the checkpoint total. No partial inventory is returned.
pub fn remap_xor_balances(
    accounts: &AccountTable,
    xor: &AssetDefinitionId,
    expected_total: &XorQuantity,
    rows: impl IntoIterator<Item = RetiredXorBalance>,
) -> Result<XorBalances, XorBalanceError> {
    let mut holdings = Vec::new();
    for row in rows {
        if &row.definition != xor {
            return Err(XorBalanceError::WrongDefinition {
                expected: xor.clone(),
                found: row.definition,
            });
        }
        holdings.push(((row.retired, row.scope), row.amount));
    }
    let mapped = accounts
        .rekey_account_part_keyed(holdings, Ok)
        .map_err(XorBalanceError::Accounts)?;
    let mut balances = BTreeMap::new();
    let mut total = XorQuantity::zero();
    for ((owner, scope), amount) in mapped {
        let asset = AssetId::with_scope(xor.clone(), AccountId::from_id_bytes(owner), scope);
        let quantity = Quantity::from_canonical_numeric(amount.clone())
            .ok()
            .filter(|quantity| !quantity.is_zero())
            .ok_or_else(|| XorBalanceError::NonPositive {
                asset: Box::new(asset.clone()),
                amount: amount.clone(),
            })?;
        let exact =
            XorQuantity::try_from_quantity(quantity).map_err(|_| XorBalanceError::Precision {
                asset: Box::new(asset.clone()),
                amount,
            })?;
        total = total
            .checked_add(&exact)
            .map_err(|_| XorBalanceError::Overflow(asset.clone()))?;
        match balances.entry(asset) {
            Entry::Vacant(slot) => {
                slot.insert(exact);
            }
            Entry::Occupied(slot) => return Err(XorBalanceError::Duplicate(slot.key().clone())),
        }
    }
    if &total != expected_total {
        return Err(XorBalanceError::TotalMismatch {
            expected: expected_total.clone(),
            actual: total,
        });
    }
    Ok(XorBalances {
        definition: xor.clone(),
        balances,
        total,
    })
}

impl XorBalances {
    /// The independently selected XOR asset definition.
    #[must_use]
    pub fn definition(&self) -> &AssetDefinitionId {
        &self.definition
    }

    /// Exact quantities keyed by full target holding ID, including the original scope.
    #[must_use]
    pub fn balances(&self) -> &BTreeMap<AssetId, XorQuantity> {
        &self.balances
    }

    /// Exact sum across every retained bucket, checked against the checkpoint.
    #[must_use]
    pub fn total(&self) -> &XorQuantity {
        &self.total
    }

    /// Compare the complete imported XOR store against the validated inventory.
    ///
    /// Pass the underlying quantities from the imported State's asset rows.
    /// Equality of every key and amount also proves equality of the checked
    /// total, even when offsetting changes would leave that total unchanged.
    ///
    /// # Errors
    ///
    /// Refuses any foreign asset, duplicate, missing or additional holding,
    /// or change in the quantity credited to a holding.
    pub fn reconcile(
        &self,
        imported: impl IntoIterator<Item = (AssetId, Quantity)>,
    ) -> Result<(), XorBalanceError> {
        let mut actual = BTreeMap::new();
        for (asset, amount) in imported {
            if asset.definition() != &self.definition {
                return Err(XorBalanceError::WrongDefinition {
                    expected: self.definition.clone(),
                    found: asset.definition().clone(),
                });
            }
            match actual.entry(asset) {
                Entry::Vacant(slot) => {
                    slot.insert(amount);
                }
                Entry::Occupied(slot) => {
                    return Err(XorBalanceError::Duplicate(slot.key().clone()));
                }
            }
        }
        for (asset, expected) in &self.balances {
            let amount = actual
                .remove(asset)
                .ok_or_else(|| XorBalanceError::Missing(asset.clone()))?;
            if &amount != expected.as_quantity() {
                return Err(XorBalanceError::Changed {
                    asset: Box::new(asset.clone()),
                    amount,
                });
            }
        }
        if let Some((asset, _)) = actual.pop_first() {
            return Err(XorBalanceError::Unexpected(asset));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
