//! Minamoto's one-time XOR import at the certified adoption height.
//!
//! The checkpoint reader supplies authenticated holdings, supply, derived
//! inventory and applied mints. The claim service supplies its reservations
//! and the verified SORA 2 burn history. This module neither trusts a claim
//! request to describe a burn nor issues a payment. It checks the target
//! holdings and claim inventory independently before the issuer resumes.

pub mod publication;

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
};

use iroha_claim_issuer::CLAIM_CHAIN_DISCRIMINANT;
use iroha_data_model::{
    HasMetadata, Identifiable,
    account::{AccountController, AccountIdBytes},
    asset::{
        ASSET_ISSUER_USAGE_POLICY_METADATA_KEY, AssetBalancePolicy, AssetBalanceScope,
        AssetDefinition, AssetDefinitionId, AssetId, AssetIssuerUsagePolicyV1, Mintable,
        definition::ConfidentialPolicyMode,
    },
};
use iroha_primitives::numeric::{Quantity, XOR_QUANTITY_SCALE, XorQuantity};
use thiserror::Error;

use crate::{
    AccountTable, AdoptionRekey, RekeyRefusal, retired_controller,
    sora2_claim::{
        ClaimRekey, ClaimStoreRecord, CommittedClaim, ConsumedBurns, DerivedInventory,
        DerivedInventoryMismatch, PaymentExclusions, RecipientTableEntry, VerifiedBurns,
        recipient_table, unexpected_authorities,
    },
    xor_balances::{RetiredXorBalance, XorBalanceError, XorBalances, remap_xor_balances},
};

/// Inputs from a single paused checkpoint, supplied independently of the target.
pub struct XorSource<'a> {
    /// Height of the certified Minamoto checkpoint.
    pub height: NonZeroU64,
    /// Network XOR definition from the checkpoint's selected policy.
    pub definition: &'a AssetDefinitionId,
    /// Canonical predecessor ID of the definition owner, even if it holds no XOR.
    pub definition_owner: &'a [u8],
    /// Certified outstanding XOR, independent of the holdings export.
    pub total: &'a XorQuantity,
    /// All live XOR holdings, including protocol custody and data space scopes.
    pub holdings: Vec<RetiredXorBalance>,
    /// Reviewed inventory of derived accounts at this height.
    pub derived: &'a DerivedInventory,
    /// Verified SORA 2 burn records, including unpaid recipients without a balance.
    pub burns: &'a VerifiedBurns,
    /// Every mint through this height whose transaction carries a burn hash, of
    /// any asset, with its committed execution status. Only applied mints of
    /// `definition` are payments.
    pub mints: &'a [CommittedClaim],
    /// Retired IDs approved to sign claims on the predecessor. Used only to
    /// report the XOR mints of any other authority, which stay payments.
    pub claim_authorities: &'a BTreeSet<Vec<u8>>,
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
    /// A different account would gain control of the definition after adoption.
    #[error("imported XOR definition owner differs from the checkpoint mapping")]
    DefinitionOwner,
    /// The imported definition carries a different supply from the certified total.
    #[error("expected checkpoint XOR supply {expected}, imported definition stores {actual}")]
    StoredSupply {
        /// Certified supply, checked against all source holdings.
        expected: XorQuantity,
        /// Independently observed ledger supply.
        actual: Quantity,
    },
    /// Core requires the network currency to be global and exact at scale nine.
    #[error("network XOR requires a global definition with scale nine")]
    CurrencyShape,
    /// A scoped bucket would be unreachable through the global network asset.
    #[error("scoped XOR holding cannot be activated as global network XOR")]
    ScopedHolding,
    /// A finite number of mint operations cannot support ongoing burn claims.
    #[error("network XOR mint policy would strand ongoing claims")]
    MintPolicy,
    /// Transparent holdings or claims would be unusable at or after adoption.
    #[error("network XOR must permit transparent holdings and mints")]
    ConfidentialPolicy,
    /// The issuer's rules cannot guarantee access to every mapped subject.
    #[error("network XOR has malformed or restrictive issuer usage rules")]
    UsagePolicy,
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
    /// Applied mint history and unresolved payment reservations, with the
    /// mints of other assets that carried a burn hash.
    pub exclusions: PaymentExclusions,
    /// Rejected attempts retained for audit only. These never consume a burn.
    pub rejected: Vec<CommittedClaim>,
    /// Applied XOR mints by an authority outside the approved claim signers.
    /// Reported for review. Each still consumes its burn.
    pub unexpected: Vec<CommittedClaim>,
}

// Match Core's network currency and the issuer's global AssetId. Re-keying
// cannot change a bucket or silently grant permission to mint.
fn validate_network_currency(
    definition: &AssetDefinition,
    height: u64,
) -> Result<(), XorCheckpointError> {
    if definition.spec().scale() != Some(XOR_QUANTITY_SCALE)
        || definition.balance_scope_policy() != AssetBalancePolicy::Global
    {
        return Err(XorCheckpointError::CurrencyShape);
    }
    if definition.mintable() != Mintable::Infinitely {
        return Err(XorCheckpointError::MintPolicy);
    }
    // A valid policy has at most one scheduled transition. Inspect both
    // endpoints so a future conversion cannot strand unpaid recipients.
    let policy = definition.confidential_policy();
    if !policy.pending_transition_is_valid()
        || [height, u64::MAX]
            .into_iter()
            .any(|at| policy.effective_mode(at) == ConfidentialPolicyMode::ShieldedOnly)
    {
        return Err(XorCheckpointError::ConfidentialPolicy);
    }
    if let Some(raw) = definition
        .metadata()
        .get(ASSET_ISSUER_USAGE_POLICY_METADATA_KEY)
    {
        let usage = raw
            .try_into_any_norito::<AssetIssuerUsagePolicyV1>()
            .map_err(|_| XorCheckpointError::UsagePolicy)?;
        if usage.require_subject_binding
            || usage.subject_bindings.values().any(|binding| {
                !binding.allowed_domains.is_empty() || !binding.allowed_dataspaces.is_empty()
            })
        {
            return Err(XorCheckpointError::UsagePolicy);
        }
    }
    Ok(())
}

/// A checked remap. The reader must still verify the checkpoint proof and the
/// authority for each protocol custody account before certifying this result.
pub struct XorCheckpoint {
    accounts: AccountTable,
    definition_owner: AccountIdBytes,
    controllers: BTreeMap<AccountIdBytes, AccountController>,
    balances: XorBalances,
    claims: XorClaimInventory,
}

impl XorCheckpoint {
    /// Account bindings for the definition owner, holdings, applied XOR mints and resolved claim recipients.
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
        let mut rejected: Vec<_> = source
            .mints
            .iter()
            .filter(|mint| !mint.applied)
            .cloned()
            .collect();
        rejected.sort();
        let consumed = ConsumedBurns::at_checkpoint(source.mints, height, source.definition)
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
        if !crate::sora2_claim::verify_consumed(&recipients, &exclusions) {
            return Err(XorCheckpointError::UnresolvedPayment);
        }
        let holders = source.holdings.iter().map(|row| &row.retired);
        // Any account can attach a burn hash to a mint of its own asset. Such a
        // mint's accounts never enter the mapping, so they cannot refuse it.
        let paid = source
            .mints
            .iter()
            .filter(|mint| mint.applied && mint.definition == *source.definition)
            .map(|mint| &mint.destination);
        let mapped = recipients
            .iter()
            .filter_map(|entry| entry.resolution.as_ref().ok()?.retired.as_ref());
        let accounts = rekey
            .account_table(
                holders
                    .chain(paid)
                    .chain(mapped)
                    .cloned()
                    .chain(std::iter::once(source.definition_owner.to_vec())),
                CLAIM_CHAIN_DISCRIMINANT,
            )
            .map_err(XorCheckpointError::Accounts)?;
        let definition_owner = accounts
            .new_id(source.definition_owner)
            .map_err(|error| XorCheckpointError::Accounts(vec![error]))?;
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
            definition_owner,
            controllers,
            balances,
            claims: XorClaimInventory {
                derived: *source.derived,
                burns: source.burns.clone(),
                exclusions,
                rejected,
                unexpected: unexpected_authorities(
                    source.mints,
                    source.definition,
                    source.claim_authorities,
                ),
            },
        })
    }

    /// Compare a fresh read-back before accepting the imported checkpoint.
    /// Read the XOR definition, including its stored total, from the same
    /// target State as the holdings. Recomputing it from the rows would
    /// conceal disagreement between those two parts of the ledger.
    ///
    /// # Errors
    /// Rejects an unusable network currency or a different definition ID, stored total,
    /// holding, controller or claim input.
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
        if *definition.owned_by().id_bytes() != self.definition_owner {
            return Err(XorCheckpointError::DefinitionOwner);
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
        // Keep every original bucket in the audit. No staged target or
        // authorization may activate scoped balances as global network XOR.
        if self
            .balances
            .balances()
            .keys()
            .any(|asset| *asset.scope() != AssetBalanceScope::Global)
        {
            return Err(XorCheckpointError::ScopedHolding);
        }
        validate_network_currency(definition, self.claims.derived.height)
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
