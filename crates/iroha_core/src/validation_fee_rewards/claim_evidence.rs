//! Match signed direct reward claims to their authenticated payments and replay outcomes.

use super::minor_units;
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId, ValidationFail,
    asset::AssetId,
    fee_evidence::{FeeEvidencePayloadV1, FeeEvidenceRecordV1},
    isi::{error::InstructionExecutionError, staking::ClaimPublicLaneRewards},
    nexus::{FeeDebitSource, PublicLaneMonetaryScopeV1, PublicLaneRewardClaimPlanV1},
    sumeragi_finality::VerifiedSumeragiBlock,
    transaction::{Executable, TransactionEntrypoint, error::TransactionRejectionReason},
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_primitives::numeric::XOR_QUANTITY_SCALE;
use std::collections::{BTreeMap, BTreeSet};

// Pin the two executed instruction failures independently of the runtime.
const NO_CLAIM_CREDIT: &str = "signed fee reward claim has no eligible reserved credit";
const STALE_CLAIM_PLAN: &str =
    "fee reward claim differs from its exact current signed monetary plan";

struct Payment {
    transaction: Hash,
    lane: LaneId,
    height: u64,
    receipt: u64,
}

/// Evidence for one verified chain of fee windows. Receipt numbers are global, whereas the
/// signed plan's next-claim counter belongs to the original beneficiary.
#[derive(Default)]
pub struct SignedClaims {
    require_xor_burn: bool,
    /// Paid plans by their signed expiry height. A replay counts only while its plan is
    /// still valid, so an expired plan is released.
    payments: BTreeMap<u64, BTreeMap<PublicLaneRewardClaimPlanV1, Payment>>,
    paid: BTreeSet<u64>,
    replayed: BTreeSet<u64>,
}

impl SignedClaims {
    /// Count only claims and retries with an actual, separately assessed
    /// authority-paid network XOR burn on the validator lane.
    #[must_use]
    pub fn with_authority_fees() -> Self {
        Self {
            require_xor_burn: true,
            ..Self::default()
        }
    }

    /// Inspect one block after the opening checkpoint, in certificate order.
    /// The caller must first authenticate this block in the chain and supply exactly
    /// its authenticated records. The result is a conclusion only once the complete
    /// chain is verified. Only direct, single-instruction claims qualify. Other ways
    /// of executing claims remain in the accounting.
    ///
    /// # Errors
    /// Returns an error for a missing or inconsistent outcome, a bad fee receipt
    /// or a successful direct claim without a unique matching payment.
    pub fn observe(
        &mut self,
        verified: &VerifiedSumeragiBlock,
        records: &[FeeEvidenceRecordV1],
        network: &NetworkId,
    ) -> Result<(), String> {
        self.release_expired(verified.height());
        let Some(custody) = records.iter().find_map(|record| match &record.payload {
            FeeEvidencePayloadV1::RewardCustody(c) => Some(c),
            _ => None,
        }) else {
            return Ok(());
        };
        if custody.xor_scale != XOR_QUANTITY_SCALE {
            return Err("staking claims require canonical network XOR precision".into());
        }
        let binding = &custody.binding;
        let source = AssetId::new(
            binding.xor_asset_id.clone(),
            binding.reward_pool_account_id.clone(),
        );
        let mut receipts = BTreeMap::new();
        for record in records {
            if let FeeEvidencePayloadV1::RewardClaim(receipt) = &record.payload
                && receipts.insert(&receipt.beneficiary_id, receipt).is_some()
            {
                return Err("multiple full payments for one beneficiary in one block".into());
            }
        }

        let block = verified.block();
        let height = verified.height();
        for (index, entry) in block.network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(input) = entry else {
                continue;
            };
            let Executable::Instructions(instructions) = input.instructions() else {
                continue;
            };
            let [instruction] = instructions.as_ref() else {
                continue;
            };
            let Some(claim) = instruction
                .as_any()
                .downcast_ref::<ClaimPublicLaneRewards>()
            else {
                continue;
            };
            let (_, output) = block
                .network_output_at(u32::try_from(index).map_err(|_| "claim index overflow")?)
                .ok_or("missing certified reward claim outcome")?;
            let plan = &claim.claim_plan;
            let payment = &plan.fee_claim;
            let valid = input.network_id() == Some(network)
                && input.authority() == &claim.account
                && claim.lane_id == binding.validator_lane_id
                && plan.network_scope == PublicLaneMonetaryScopeV1::Network(*network)
                && plan.valid_until_height >= height
                && plan.has_canonical_shape(&claim.account)
                && payment.source_asset == source
                && input.verify_signature().is_ok();
            if !valid {
                if output.result.is_ok() {
                    return Err("paid claim lacks a valid direct signed staking plan".into());
                }
                continue;
            }
            let fee = output.result.nexus_fee_receipt();
            if let Some(fee) = fee {
                fee.validate_for_network_input(entry, height)?;
            }
            // The native receipt check above verifies a positive burn, signed
            // cap, payer, source hash, schedule and exact metered byte count.
            // Exclude sponsored or free work from both sides of the replay.
            if self.require_xor_burn && !fee.is_some_and(|fee| {
                fee.dataspace_id == DataSpaceId::UNIVERSAL
                    && fee.lane_id == claim.lane_id
                    && fee.fee_asset_id == binding.xor_asset_id
                    && fee.fee_amount.scale() <= XOR_QUANTITY_SCALE
                    && matches!(&fee.debit_source, FeeDebitSource::Account(id) if id == input.authority())
            }) {
                continue;
            }
            let transaction = Hash::from(input.hash());
            match output.result.as_ref() {
                Ok(_) => {
                    let receipt = receipts
                        .remove(&payment.beneficiary_id)
                        .ok_or("missing receipt for a successful signed reward claim")?;
                    let recipient = &claim.account;
                    if &receipt.account_id != recipient
                        || receipt.beneficiary_revision != payment.beneficiary_revision
                        || receipt.lifecycle_seal != payment.lifecycle_seal
                        || receipt.claimed_at_height != height
                        || minor_units(&payment.amount, XOR_QUANTITY_SCALE)
                            .map_err(|e| e.to_string())?
                            != receipt.xor_minor
                    {
                        return Err("signed staking payment differs from its funded receipt".into());
                    }
                    let paid = Payment {
                        transaction,
                        lane: claim.lane_id,
                        height,
                        receipt: receipt.sequence,
                    };
                    if !self.paid.insert(receipt.sequence)
                        || self
                            .payments
                            .entry(plan.valid_until_height)
                            .or_default()
                            .insert(plan.clone(), paid)
                            .is_some()
                    {
                        return Err("duplicate successful staking claim or receipt".into());
                    }
                }
                Err(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                    InstructionExecutionError::InvariantViolation(reason),
                ))) if matches!(reason.as_ref(), NO_CLAIM_CREDIT | STALE_CLAIM_PLAN) => {
                    // Lookup uses the entire plan, including expiry, recipient,
                    // beneficiary revision and per-beneficiary sequence.
                    if let Some(paid) = self
                        .payments
                        .get(&plan.valid_until_height)
                        .and_then(|plans| plans.get(plan))
                        && paid.height < height
                        && paid.lane == claim.lane_id
                        && paid.transaction != transaction
                    {
                        self.replayed.insert(paid.receipt);
                    }
                }
                Err(_) => (),
            }
        }
        Ok(())
    }

    /// Release plans that no later block can validly submit again.
    fn release_expired(&mut self, height: u64) {
        while let Some(plans) = self.payments.first_entry()
            && *plans.key() < height
        {
            plans.remove();
        }
    }

    /// Whether this receipt has a matching successful direct signed payment.
    #[must_use]
    pub fn paid(&self, sequence: u64) -> bool {
        self.paid.contains(&sequence)
    }

    /// Whether this payment's still-valid plan was rejected in a later block
    /// when submitted in a different signed transaction.
    #[must_use]
    pub fn replayed(&self, sequence: u64) -> bool {
        self.replayed.contains(&sequence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paid_plans_are_retained_through_their_signed_expiry() {
        let mut claims = SignedClaims::default();
        for height in [19, 20, 21] {
            claims.payments.entry(height).or_default();
        }
        claims.release_expired(20);
        assert_eq!(
            claims.payments.keys().copied().collect::<Vec<_>>(),
            [20, 21]
        );
        claims.release_expired(22);
        assert!(claims.payments.is_empty());
    }
}
