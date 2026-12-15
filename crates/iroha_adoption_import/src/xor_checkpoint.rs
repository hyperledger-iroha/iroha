//! Minamoto's one-time XOR import at the certified adoption height.
//!
//! The checkpoint reader supplies authenticated holdings, supply, derived
//! inventory and applied mints. The claim service supplies its reservations
//! and the verified SORA 2 burn history. This module neither trusts a claim
//! request to describe a burn nor issues a payment. It checks the target
//! holdings and claim inventory independently before the issuer resumes.

use std::{collections::BTreeMap, num::NonZeroU64};

use iroha_data_model::{
    Identifiable,
    account::{AccountController, AccountIdBytes},
    asset::{AssetDefinition, AssetDefinitionId, AssetId},
};
use iroha_primitives::numeric::{Quantity, XorQuantity};
use thiserror::Error;

use crate::{
    AccountTable, AdoptionRekey, RekeyRefusal, retired_controller,
    sora2_claim::{
        CLAIM_CHAIN_DISCRIMINANT, ClaimRekey, ClaimStoreRecord, CommittedClaim, ConsumedBurns,
        DerivedInventory, DerivedInventoryMismatch, PaymentExclusions, RecipientTableEntry,
        VerifiedBurns, recipient_table,
    },
    xor_balances::{RetiredXorBalance, XorBalanceError, XorBalances, remap_xor_balances},
};

/// Inputs from a single paused checkpoint, supplied independently of the target.
pub struct XorSource<'a> {
    /// Height of the certified Minamoto checkpoint.
    pub height: NonZeroU64,
    /// Network XOR definition from the checkpoint's selected policy.
    pub definition: &'a AssetDefinitionId,
    /// Certified outstanding XOR, independent of the holdings export.
    pub total: &'a XorQuantity,
    /// All live XOR holdings, including protocol custody and data space scopes.
    pub holdings: Vec<RetiredXorBalance>,
    /// Reviewed inventory of derived accounts at this height.
    pub derived: &'a DerivedInventory,
    /// Verified SORA 2 burn records, including unpaid recipients without a balance.
    pub burns: &'a VerifiedBurns,
    /// Claim mints through this height, with their committed execution status.
    pub mints: &'a [CommittedClaim],
    /// Payment reservations from the claim application at the pause.
    pub reservations: &'a [ClaimStoreRecord],
}

/// Why a source or a read-back cannot authorize the economic cutover.
#[derive(Debug, Error)]
pub enum XorCheckpointError {
    /// The table of derived accounts does not match the checkpoint evidence.
    #[error(transparent)]
    Inventory(#[from] DerivedInventoryMismatch),
    /// A claim record is outside the certified prefix.
    #[error("claim height {0} outside the certified prefix")]
    ClaimHeight(u64),
    /// Payment evidence is unreadable or does not match exactly one verified burn.
    #[error("unreconciled applied claim or claim-service reservation")]
    UnresolvedPayment,
    /// Retired subjects do not map injectively to eligible controllers.
    #[error("XOR checkpoint account mapping refused: {0:?}")]
    Accounts(Vec<RekeyRefusal>),
    /// Balance conservation or an individual holding check failed.
    #[error(transparent)]
    Balance(#[from] XorBalanceError),
    /// The imported definition carries a different supply from the certified total.
    #[error("expected checkpoint XOR supply {expected}, imported definition stores {actual}")]
    StoredSupply {
        /// Certified supply, checked against all source holdings.
        expected: XorQuantity,
        /// Independently observed ledger supply.
        actual: Quantity,
    },
    /// A target controller record is absent, changed or unexpected.
    #[error("imported XOR controller records differ from the checkpoint")]
    Controllers,
    /// A burn, payment exclusion or derived account binding changed.
    #[error("imported XOR claim rights differ from the checkpoint")]
    Claims,
}

/// Claim-service inventory, including reconciled mints and reservations
/// in the service that have not yet appeared on chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XorClaimInventory {
    /// The independently attested mapping of protocol subjects.
    pub derived: DerivedInventory,
    /// Every certified burn, including those held for review.
    pub burns: VerifiedBurns,
    /// Applied mint history and unresolved payment reservations.
    pub exclusions: PaymentExclusions,
}

/// A checked remap. The reader must still verify the checkpoint proof and the
/// authority for each protocol custody account before certifying this result.
pub struct XorCheckpoint {
    accounts: AccountTable,
    controllers: BTreeMap<AccountIdBytes, AccountController>,
    balances: XorBalances,
    claims: XorClaimInventory,
}

impl XorCheckpoint {
    /// Account bindings for holdings, applied mints and resolved claim recipients.
    #[must_use]
    pub fn accounts(&self) -> &AccountTable {
        &self.accounts
    }

    /// Explicit controller records for the imported signing accounts.
    #[must_use]
    pub fn controllers(&self) -> &BTreeMap<AccountIdBytes, AccountController> {
        &self.controllers
    }

    /// Exact amounts by account, XOR definition and original scope.
    #[must_use]
    pub fn balances(&self) -> &XorBalances {
        &self.balances
    }

    /// Evidence the claim service must carry across the cutover.
    #[must_use]
    pub fn claims(&self) -> &XorClaimInventory {
        &self.claims
    }

    /// Derive all retained economic obligations through the same re-keying table.
    ///
    /// # Errors
    /// Refuses mixed checkpoints, unreadable payment exclusions, ambiguous account
    /// mappings, and any balance that cannot be preserved exactly.
    pub fn prepare(
        source: XorSource<'_>,
        rekey: &AdoptionRekey,
    ) -> Result<Self, XorCheckpointError> {
        let height = source.height.get();
        let mapping = ClaimRekey::attested(rekey, source.derived, height)?;
        if let Some(invalid) = source
            .mints
            .iter()
            .map(|mint| mint.height)
            .filter(|&h| h == 0 || h > height)
            .min()
        {
            return Err(XorCheckpointError::ClaimHeight(invalid));
        }
        let consumed = ConsumedBurns::at_checkpoint(source.mints, height)
            .carry(rekey)
            .map_err(XorCheckpointError::Accounts)?;
        let exclusions = PaymentExclusions::new(consumed, &[], source.reservations);
        if !exclusions.consumed().unreadable_claims().is_empty()
            || !exclusions.unresolved_store_records().is_empty()
        {
            return Err(XorCheckpointError::UnresolvedPayment);
        }
        let recipients = recipient_table(source.burns, &exclusions, &mapping);
        // A normalized hash alone cannot establish that the rightful recipient
        // was paid. Keep all such hashes excluded, but refuse a checkpoint that
        // cannot account for the exact mint behind every exclusion.
        let mut matched = 0;
        for row in recipients.iter().filter(|row| row.consumed) {
            let [paid] = exclusions.consumed().claims(&row.burn.sora2_tx_hash) else {
                return Err(XorCheckpointError::UnresolvedPayment);
            };
            let recipient = row
                .resolution
                .as_ref()
                .map_err(|_| XorCheckpointError::UnresolvedPayment)?;
            if paid.carried_destination != Some(recipient.recipient.id())
                || paid.amount != row.burn.amount
            {
                return Err(XorCheckpointError::UnresolvedPayment);
            }
            matched += 1;
        }
        // The table contains only verified burns. An applied hash missing
        // from that history would otherwise escape the comparisons above.
        if matched != exclusions.consumed().len() {
            return Err(XorCheckpointError::UnresolvedPayment);
        }
        let holders = source.holdings.iter().map(|row| &row.retired);
        let paid = source
            .mints
            .iter()
            .filter(|mint| mint.applied)
            .map(|mint| &mint.destination);
        let mapped = recipients
            .iter()
            .filter_map(|entry| entry.resolution.as_ref().ok()?.retired.as_ref());
        let accounts = rekey
            .account_table(
                holders.chain(paid).chain(mapped).cloned(),
                CLAIM_CHAIN_DISCRIMINANT,
            )
            .map_err(XorCheckpointError::Accounts)?;
        let balances =
            remap_xor_balances(&accounts, source.definition, source.total, source.holdings)?;
        let mut controllers = BTreeMap::new();
        for row in accounts.rows().iter().filter(|row| row.derived.is_none()) {
            let controller = retired_controller(&row.retired).map_err(|error| {
                XorCheckpointError::Accounts(vec![RekeyRefusal::Controller {
                    retired: row.retired.clone(),
                    error,
                }])
            })?;
            controllers.insert(row.new_id, controller);
        }
        Ok(Self {
            accounts,
            controllers,
            balances,
            claims: XorClaimInventory {
                derived: *source.derived,
                burns: source.burns.clone(),
                exclusions,
            },
        })
    }

    /// Compare a fresh read-back before accepting the imported checkpoint.
    /// Read the XOR definition, including its stored total, from the same
    /// target State as the holdings. Recomputing it from the rows would
    /// conceal disagreement between those two parts of the ledger.
    ///
    /// # Errors
    /// Rejects a different XOR definition ID, stored total, holding, controller or claim input.
    pub fn reconcile(
        &self,
        definition: &AssetDefinition,
        holdings: impl IntoIterator<Item = (AssetId, Quantity)>,
        controllers: &BTreeMap<AccountIdBytes, AccountController>,
        claims: &XorClaimInventory,
    ) -> Result<(), XorCheckpointError> {
        if definition.id() != self.balances.definition() {
            return Err(XorBalanceError::WrongDefinition {
                expected: self.balances.definition().clone(),
                found: definition.id().clone(),
            }
            .into());
        }
        let expected = self.balances.total();
        if definition.total_quantity() != expected.as_quantity() {
            return Err(XorCheckpointError::StoredSupply {
                expected: expected.clone(),
                actual: definition.total_quantity().clone(),
            });
        }
        self.balances.reconcile(holdings)?;
        if controllers != &self.controllers {
            return Err(XorCheckpointError::Controllers);
        }
        if claims != &self.claims {
            return Err(XorCheckpointError::Claims);
        }
        Ok(())
    }

    /// Reconstruct the claim-service table at the pause, including review rows.
    /// Later issuance still requires a current payment-exclusion check.
    ///
    /// # Errors
    /// Rejects a different inventory of derived recipients.
    pub fn recipients(
        &self,
        rekey: &AdoptionRekey,
    ) -> Result<Vec<RecipientTableEntry>, DerivedInventoryMismatch> {
        let mapping =
            ClaimRekey::attested(rekey, &self.claims.derived, self.claims.derived.height)?;
        Ok(recipient_table(
            &self.claims.burns,
            &self.claims.exclusions,
            &mapping,
        ))
    }
}

#[cfg(test)]
mod tests;
