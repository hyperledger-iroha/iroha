//! Follow one conversion to paid claims by a validator and two of its nominators.
//! Only consume blocks already authenticated by the chain verifier, in chain order.

use iroha_core::validation_fee_rewards::claim_evidence::SignedClaims;
use iroha_data_model::{
    account::AccountId,
    fee_evidence::{FeeEvidencePayloadV1, FeeEvidenceRecordV1, MAX_FEE_EVIDENCE_CHAIN_RECORDS_V1},
    validation_fee::{ValidationFeePolicyRegistryV1, ValidationFeeTreasuryPayoutBindingV1},
};
use std::collections::{BTreeMap, BTreeSet};

/// Governed pool and wrapper code of one conversion.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ConversionCode {
    pool: [u8; 32],
    wrapper: [u8; 32],
}

impl From<&ValidationFeeTreasuryPayoutBindingV1> for ConversionCode {
    fn from(binding: &ValidationFeeTreasuryPayoutBindingV1) -> Self {
        Self {
            pool: binding.pool_code_hash,
            wrapper: binding.code_hash,
        }
    }
}

/// Conversion sequence and the interned validator whose exposure it paid.
type Group = (u64, u32);

/// Every credit that the beneficiary's next full claim must cover.
#[derive(Default)]
struct Credit {
    amount: u128,
    roles: BTreeSet<(Group, bool)>,
}

/// Beneficiaries of one group that received their full claims.
#[derive(Default)]
struct Paid {
    validator: Option<AccountId>,
    /// Up to three distinct beneficiaries, which suffice for the conclusion.
    nominators: BTreeSet<AccountId>,
    receipts: BTreeSet<u64>,
}

impl Paid {
    fn qualifies(&self, signed: Option<&SignedClaims>) -> bool {
        self.validator.as_ref().is_some_and(|validator| {
            let distinct = self.nominators.iter().filter(|id| *id != validator);
            distinct.count() >= 2
                && signed.is_none_or(|claims| {
                    self.receipts
                        .iter()
                        .any(|sequence| claims.replayed(*sequence))
                })
        })
    }
}

/// A witnessed conversion followed by full claims for one validator and two of its
/// nominators. The conversion, the claims and the replay can lie in different windows.
///
/// The opening checkpoint establishes balances. It cannot witness new funding, so it is
/// never observed here. The retained state is what later claims and replays can still
/// complete: outstanding credits, unfinished groups and the code of each conversion. Once a
/// conversion has qualified, further groups with the same code cannot change the conclusion
/// and are no longer followed.
#[derive(Default)]
pub(super) struct StakingClaims {
    validators: BTreeMap<AccountId, u32>,
    converted: BTreeMap<u64, Option<ConversionCode>>,
    pending: BTreeMap<AccountId, Credit>,
    paid: BTreeMap<Group, Paid>,
    qualified: BTreeSet<Option<ConversionCode>>,
    shares: usize,
}

impl StakingClaims {
    /// Follow one block's native records. `signed` and `funded` must already include it.
    pub(super) fn observe(
        &mut self,
        registry: Option<&ValidationFeePolicyRegistryV1>,
        records: &[FeeEvidenceRecordV1],
        signed: Option<&SignedClaims>,
        funded: Option<&BTreeSet<u64>>,
    ) -> Result<(), String> {
        // Core accrues an older allocation's exposure page before transactions.
        // The current block's scheduled conversion follows them. Record key
        // order alone cannot recover either of these execution boundaries.
        for record in records {
            let FeeEvidencePayloadV1::RewardEntitlement(page) = &record.payload else {
                continue;
            };
            let group = if self.follows(page.allocation_sequence) {
                let next = u32::try_from(self.validators.len())
                    .map_err(|_| "staking claim validator overflow")?;
                let validator = self
                    .validators
                    .entry(page.validator.clone())
                    .or_insert(next);
                Some((page.allocation_sequence, *validator))
            } else {
                None
            };
            for (historical, amount) in &page.shares {
                if *amount == 0 {
                    continue;
                }
                let beneficiary = page
                    .beneficiaries
                    .get(historical)
                    .ok_or("missing historical reward beneficiary")?;
                let credit = self.pending.entry(beneficiary.clone()).or_default();
                credit.amount = credit
                    .amount
                    .checked_add(*amount)
                    .ok_or("staking claim credit overflow")?;
                if let Some(group) = group
                    && credit.roles.insert((group, historical == &page.validator))
                {
                    self.shares += 1;
                    if self.shares > MAX_FEE_EVIDENCE_CHAIN_RECORDS_V1 {
                        return Err("staking claim evidence follows too many shares".into());
                    }
                }
            }
        }
        for record in records {
            let FeeEvidencePayloadV1::RewardClaim(claim) = &record.payload else {
                continue;
            };
            // Recovery changes the payee, never the original beneficiary. A
            // native claim drains all credits, including unrelated allocations.
            // Window verification charges any excess to the opening reserve.
            let Some(credit) = self.pending.remove(&claim.beneficiary_id) else {
                continue;
            };
            if claim.xor_minor < credit.amount {
                return Err("claim does not cover the beneficiary's full accrued credit".into());
            }
            if signed.is_some_and(|claims| !claims.paid(claim.sequence)) {
                continue;
            }
            for (group, is_validator) in credit.roles {
                if !self.follows(group.0) {
                    continue;
                }
                let recipients = self.paid.entry(group).or_default();
                recipients.receipts.insert(claim.sequence);
                if is_validator {
                    recipients.validator = Some(claim.beneficiary_id.clone());
                } else if recipients.nominators.len() < 3 {
                    // At most one of three can be the validator's own beneficiary.
                    recipients.nominators.insert(claim.beneficiary_id.clone());
                }
            }
        }
        for record in records {
            // Policy revisions may change code without changing custody. A
            // closing artifact pin must also cover the funding conversion.
            if let FeeEvidencePayloadV1::RewardAllocation(allocation) = &record.payload
                && funded.is_none_or(|sequences| sequences.contains(&allocation.sequence))
            {
                let code = registry
                    .and_then(|registry| {
                        registry
                            .payout_policies
                            .effective_entry_at_height(allocation.converted_at_height)
                    })
                    .map(|entry| ConversionCode::from(&entry.payout_binding));
                self.converted.insert(allocation.sequence, code);
            }
        }
        Ok(())
    }

    /// Whether claims funded by this conversion can still change the conclusion.
    fn follows(&self, sequence: u64) -> bool {
        self.converted
            .get(&sequence)
            .is_some_and(|code| !self.qualified.contains(code))
    }

    /// Conclude every complete group and release what is no longer needed.
    pub(super) fn settle(&mut self, signed: Option<&SignedClaims>) {
        for (group, paid) in &self.paid {
            if paid.qualifies(signed)
                && let Some(code) = self.converted.get(&group.0)
            {
                self.qualified.insert(*code);
            }
        }
        let mut paid = std::mem::take(&mut self.paid);
        paid.retain(|group, _| self.follows(group.0));
        self.paid = paid;
    }

    /// Require one complete group, funded by the pinned code when a release is selected.
    pub(super) fn require(
        mut self,
        release: Option<ConversionCode>,
        signed: Option<&SignedClaims>,
        funded: bool,
    ) -> Result<(), String> {
        self.settle(signed);
        if release.map_or(!self.qualified.is_empty(), |code| {
            self.qualified.contains(&Some(code))
        }) {
            return Ok(());
        }
        let mut message = String::from(
            "missing funded claims by one validator and two distinct nominators from the same conversion",
        );
        if release.is_some() {
            message.push_str(" using the pinned pool and wrapper");
        }
        if signed.is_some() {
            message.push_str(
                " with direct signed payments and a rejected replay of one of those plans",
            );
        }
        if funded {
            message.push_str(
                " funded by observed post-enactment collections with authority-paid XOR burns",
            );
        }
        Err(message)
    }
}
