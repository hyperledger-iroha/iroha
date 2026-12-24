//! Trace newly collected fees through the exact earning month to a paid conversion.
//! Only consume blocks already authenticated by the chain verifier, in chain order.

use iroha_data_model::{
    NetworkId,
    fee_evidence::{FeeEvidenceFinalizedBlockV1, FeeEvidencePayloadV1, FeeEvidenceTrustAnchorV1},
    sumeragi_finality::VerifiedSumeragiBlock,
    transaction::{SignedTransaction, TransactionEntrypoint},
    validation_fee::{
        RETAIL_FEE_ASSESSMENT_METADATA_KEY, RETAIL_FEE_QUOTE_TTL_MS, RetailFeeAccountStateV1,
        RetailFeeAssessmentV1, RetailFeeReceiptKindV1, RetailFeeReceiptV1, ValidationFeePolicyV1,
        honiara_month_bounds,
    },
};
use std::collections::{BTreeMap, BTreeSet};

/// The opening balances are never counted as observed revenue. A price already
/// retained at opening cannot supply its actual enactment timestamp.
#[derive(Default)]
pub(super) struct Funding {
    collected: BTreeMap<u64, u64>,
    pub(super) conversions: BTreeSet<u64>,
}

impl Funding {
    pub(super) fn observe(
        &mut self,
        block: &FeeEvidenceFinalizedBlockV1,
        verified: &VerifiedSumeragiBlock,
        anchor: &FeeEvidenceTrustAnchorV1,
    ) -> Result<(), String> {
        let Some(registry) = block.registry.as_ref() else {
            return Ok(());
        };
        let height = verified.height();
        let at_ms = block.header().creation_time_ms;
        let payout = registry.payout_policies.effective_entry_at_height(height);
        // A payment needs its actual successful signed carrier. A maintenance
        // charge instead has a logical settlement time, possibly in the past.
        let mut payments = BTreeMap::new();
        for record in &block.evidence.records {
            let FeeEvidencePayloadV1::RetailReceipt(receipt) = &record.payload else {
                continue;
            };
            let month = receipt.billing_month_start_ms;
            let Some(entry) = registry.effective_entry_at(height, month) else {
                continue;
            };
            // Only a revision enacted after opening has its actual notice
            // interval checked by the authenticated registry history.
            if entry.parliament_authorization.enacted_at_height <= anchor.opening_height()
                || receipt.collected_minor == 0
                || receipt.policy_hash != entry.policy_hash
                || receipt.policy_revision != entry.policy.policy_version
                || !payout
                    .is_some_and(|p| p.payout_binding.custody() == entry.policy.reward_custody)
            {
                continue;
            }
            let (start, end) = honiara_month_bounds(month)?;
            if start != month || start > at_ms {
                continue;
            }
            match receipt.kind {
                RetailFeeReceiptKindV1::Maintenance => {
                    if receipt.source_transaction_hash.is_none()
                        && receipt.assessment.is_none()
                        && receipt.payment_count == 0
                        && receipt.effective_at_ms == Some(end)
                        && end <= at_ms
                        && entry
                            .policy
                            .retail_schedule
                            .maintenance_tiers
                            .last()
                            .is_some_and(|tier| receipt.scheduled_minor <= tier.monthly_fee_minor)
                    {
                        self.credit(receipt)?;
                    }
                }
                RetailFeeReceiptKindV1::Payment => {
                    if let Some(hash) = receipt.source_transaction_hash
                        && at_ms < end
                        && payment_matches(receipt, &entry.policy, at_ms)?
                        && payments.insert(hash, receipt).is_some()
                    {
                        return Err("duplicate payment source in staking fee evidence".into());
                    }
                }
            }
        }
        if !payments.is_empty() {
            for (index, input) in verified.block().network_entrypoints().enumerate() {
                let TransactionEntrypoint::External(tx) = input else {
                    continue;
                };
                let hash: [u8; 32] = *tx.hash().as_ref();
                let Some(receipt) = payments.remove(&hash) else {
                    continue;
                };
                let index = u32::try_from(index).map_err(|_| "payment index overflow")?;
                if signed_payment_matches(tx, receipt, &anchor.network_id)
                    && verified
                        .block()
                        .network_output_at(index)
                        .is_some_and(|(_, output)| output.result.is_ok())
                {
                    self.credit(receipt)?;
                }
            }
        }
        // Collections precede the scheduled conversion. Charge every conversion,
        // including ones made with different code or funding unrelated claims.
        for record in &block.evidence.records {
            if let FeeEvidencePayloadV1::RewardAllocation(allocation) = &record.payload {
                let remaining = self
                    .collected
                    .entry(allocation.earning_period_start_ms)
                    .or_default();
                if *remaining >= allocation.sbd_minor {
                    self.conversions.insert(allocation.sequence);
                }
                *remaining = remaining.saturating_sub(allocation.sbd_minor);
            }
        }
        Ok(())
    }

    fn credit(&mut self, receipt: &RetailFeeReceiptV1) -> Result<(), String> {
        let amount = self
            .collected
            .entry(receipt.billing_month_start_ms)
            .or_default();
        *amount = amount
            .checked_add(receipt.collected_minor)
            .ok_or("monthly staking fee collection overflow")?;
        Ok(())
    }
}

/// The caller joins this signed carrier to the payment receipt by transaction hash.
pub(super) fn signed_payment_matches(
    tx: &SignedTransaction,
    receipt: &RetailFeeReceiptV1,
    network: &NetworkId,
) -> bool {
    tx.network_id() == Some(network)
        && tx.authority() == &receipt.account_id
        && tx.verify_signature().is_ok()
        && tx
            .metadata()
            .get(RETAIL_FEE_ASSESSMENT_METADATA_KEY)
            .and_then(|value| norito::json::from_str::<RetailFeeAssessmentV1>(value.get()).ok())
            .as_ref()
            == receipt.assessment.as_ref()
}

pub(super) fn payment_matches(
    receipt: &RetailFeeReceiptV1,
    policy: &ValidationFeePolicyV1,
    at_ms: u64,
) -> Result<bool, String> {
    let Some(assessment) = receipt.assessment.as_ref() else {
        return Ok(false);
    };
    let count = receipt.payment_count;
    if !(1..=1000).contains(&count)
        || (!assessment.retail_enrolled && assessment.payments_used_before != 0)
    {
        return Ok(false);
    }
    let expected = if assessment.retail_enrolled {
        policy
            .retail_schedule
            .payment_fee(assessment.payments_used_before, count)?
    } else {
        iroha_data_model::fastpq::normalized_numeric_to_u64(
            policy.fee.as_numeric(),
            u32::from(policy.ds_scale),
        )
        .and_then(|n| n.checked_mul(count))
        .ok_or("institutional fee amount overflow")?
    };
    // The account commitment only uses the payer, month, prior payment
    // count, enrollment and policy hash. A balance is not part of the quote.
    let mut state = RetailFeeAccountStateV1::enroll(receipt.account_id.clone(), at_ms, 0)?;
    state.payments_used = assessment.payments_used_before;
    Ok(assessment.state_commitment
        == state.state_commitment(receipt.policy_hash, assessment.retail_enrolled)?
        && receipt.effective_at_ms.is_none()
        && receipt.waived_minor == 0
        && receipt.collected_minor == expected
        && assessment.fee_minor == expected
        && assessment.qualifying_payments == count
        && assessment.account_id == receipt.account_id
        && assessment.billing_month_start_ms == receipt.billing_month_start_ms
        && assessment.policy_revision == receipt.policy_revision
        && at_ms < assessment.expires_at_ms
        && assessment.expires_at_ms <= at_ms.saturating_add(RETAIL_FEE_QUOTE_TTL_MS))
}
