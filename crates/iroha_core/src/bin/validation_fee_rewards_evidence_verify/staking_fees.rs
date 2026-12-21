//! Qualify a direct bond and a separately charged payment in one certified transaction.
//! The complete window authenticates policy history, receipt identity and custody.

use super::funding::{payment_matches, signed_payment_matches};
use iroha_data_model::{
    NetworkId,
    account::Account,
    asset::{Asset, AssetId},
    fastpq::normalized_numeric_to_u64,
    fee_evidence::{FeeEvidenceFinalizedBlockV1, FeeEvidencePayloadV1},
    isi::{Transfer, TransferBox, staking::BondPublicLaneStake},
    nexus::{
        DelegationTerms, FeeDebitSource, PublicLaneMonetaryPreconditionV1,
        PublicLaneMonetaryScopeV1,
    },
    sumeragi_finality::VerifiedSumeragiBlock,
    transaction::{Executable, SignedTransaction, TransactionEntrypoint},
    validation_fee::{
        RetailFeeAssessmentV1, RetailFeePaymentLegV1, RetailFeeQuoteRequestV1,
        RetailFeeReceiptKindV1, ValidationFeePolicyV1, honiara_month_bounds,
    },
};
use iroha_model_base::topology::DataSpaceId;
use iroha_primitives::numeric::{Quantity, XOR_QUANTITY_SCALE};
use std::collections::BTreeMap;

/// Pricing can predate the trusted opening. Only new payments qualify.
pub(super) fn qualifies(
    block: &FeeEvidenceFinalizedBlockV1,
    verified: &VerifiedSumeragiBlock,
    network: &NetworkId,
) -> Result<bool, String> {
    let height = verified.height();
    let at_ms = block.header().creation_time_ms;
    let Some(entry) = block
        .registry
        .as_ref()
        .and_then(|registry| registry.effective_entry_at(height, at_ms))
    else {
        return Ok(false);
    };
    let policy = &entry.policy;
    let custody = &policy.reward_custody;
    let (month, end) = honiara_month_bounds(at_ms)?;
    let mut payments = BTreeMap::new();
    for record in &block.evidence.records {
        let FeeEvidencePayloadV1::RetailReceipt(receipt) = &record.payload else {
            continue;
        };
        if receipt.kind == RetailFeeReceiptKindV1::Payment
            && receipt.collected_minor > 0
            && receipt.policy_hash == entry.policy_hash
            && receipt.policy_revision == policy.policy_version
            && receipt.billing_month_start_ms == month
            && let Some(hash) = receipt.source_transaction_hash
            && let Some(assessment) = &receipt.assessment
            && assessment.expires_at_ms <= end
            && payment_matches(receipt, policy, at_ms)?
            && payments.insert(hash, (receipt, assessment)).is_some()
        {
            return Err("duplicate payment source in staking fee evidence".into());
        }
    }
    if payments.is_empty() {
        return Ok(false);
    }
    let at = block.header().creation_time();
    for (index, input) in verified.block().network_entrypoints().enumerate() {
        let TransactionEntrypoint::External(tx) = input else {
            continue;
        };
        let hash: [u8; 32] = *tx.hash().as_ref();
        let Some((receipt, assessment)) = payments.remove(&hash) else {
            continue;
        };
        let index = u32::try_from(index).map_err(|_| "staking fee index overflow")?;
        let (_, output) = verified
            .block()
            .network_output_at(index)
            .ok_or("missing certified staking payment outcome")?;
        let Some(fee) = output.result.nexus_fee_receipt() else {
            continue;
        };
        if output.result.is_ok()
            && tx.creation_time() < at
            && tx
                .time_to_live()
                .and_then(|ttl| tx.creation_time().checked_add(ttl))
                .is_some_and(|expiry| at <= expiry)
            && tx
                .expires_at_height()
                .is_ok_and(|expiry| expiry.is_none_or(|expiry| height < expiry))
            && tx.payload().validate_fee_payment_intent().is_ok()
            && signed_payment_matches(tx, receipt, network)
            && fee.dataspace_id == DataSpaceId::UNIVERSAL
            && fee.lane_id == custody.validator_lane_id
            && fee.fee_asset_id == custody.xor_asset_id
            && fee.fee_amount.scale() <= XOR_QUANTITY_SCALE
            && matches!(&fee.debit_source, FeeDebitSource::Account(id) if id == tx.authority())
            && actions_match(
                tx,
                policy,
                assessment,
                height,
                fee.schedule.instruction_count,
            )?
        {
            // Binds the actual positive burn, signed limit, metered bytes, payer,
            // height and entrypoint hash. The retail receipt uses the signed tx hash.
            fee.validate_for_network_input(input, height)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Restrict the witness to one explicit bond and direct payment legs. Rebuild
/// the request in execution order, preserving destinations and exact minor units.
fn actions_match(
    tx: &SignedTransaction,
    policy: &ValidationFeePolicyV1,
    assessment: &RetailFeeAssessmentV1,
    height: u64,
    instruction_count: u64,
) -> Result<bool, String> {
    let Executable::Instructions(instructions) = tx.instructions() else {
        return Ok(false);
    };
    if !(2..=1001).contains(&instructions.len()) || instructions.len() as u64 != instruction_count {
        return Ok(false);
    }
    let custody = &policy.reward_custody;
    let source = AssetId::new(policy.ds_asset_id.clone(), tx.authority().clone());
    let mut request = RetailFeeQuoteRequestV1 {
        account_id: tx.authority().clone(),
        asset_definition_id: policy.ds_asset_id.clone(),
        transfers: Vec::with_capacity(instructions.len() - 1),
    };
    let mut bonded = false;
    for instruction in instructions.iter() {
        let any = instruction.as_any();
        if let Some(bond) = any.downcast_ref::<BondPublicLaneStake>() {
            let plan = &bond.monetary_plan;
            if bonded
                || bond.lane_id != custody.validator_lane_id
                || &bond.staker != tx.authority()
                || plan.network_scope != PublicLaneMonetaryScopeV1::Network(policy.network_id)
                || plan.valid_until_height < height
                || !plan.has_canonical_shape()
                || !matches!(plan.precondition, PublicLaneMonetaryPreconditionV1::Bond(_))
                || plan.source_asset.account() != tx.authority()
                || plan.source_asset.definition() != &custody.xor_asset_id
                || plan.source_asset == plan.destination_asset
                || plan.amount != bond.amount
                || (bond.staker != bond.validator
                    && !matches!(
                        DelegationTerms::read(&bond.metadata),
                        Ok(Some(terms)) if terms.covers(&bond.amount)
                    ))
            {
                return Ok(false);
            }
            bonded = true;
            continue;
        }
        let payment = match any.downcast_ref::<TransferBox>() {
            Some(TransferBox::Asset(payment)) => payment,
            _ => {
                let Some(payment) = any.downcast_ref::<Transfer<Asset, Quantity, Account>>() else {
                    return Ok(false);
                };
                payment
            }
        };
        let Some(amount_minor_units) =
            normalized_numeric_to_u64(payment.object.as_numeric(), u32::from(policy.ds_scale))
        else {
            return Ok(false);
        };
        if payment.source != source || amount_minor_units == 0 {
            return Ok(false);
        }
        request.transfers.push(RetailFeePaymentLegV1 {
            destination_account_id: payment.destination.clone(),
            amount_minor_units,
        });
    }
    Ok(bonded
        && request.qualifying_payments() == assessment.qualifying_payments
        && request.intent_hash()? == assessment.intent_hash)
}
