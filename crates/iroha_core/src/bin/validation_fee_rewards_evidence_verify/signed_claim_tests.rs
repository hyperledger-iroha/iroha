//! Pinned CLI proofs using real transaction signatures and synthetic certified outcomes.

use super::{
    fixture::{self, account, keypair},
    tests::{pinned_chain, pinned_inputs},
    *,
};
use iroha_data_model::{
    ValidationFail,
    asset::{AssetDefinitionId, AssetId},
    block::{
        BlockHeader, BlockSignatures, SignedBlock,
        builder::BlockBuilder,
        consensus::{NexusFeeReceipt, NexusFeeScheduleInputs, NexusFeeSettlementV1},
    },
    fee_evidence::FeeEvidencePayloadV1,
    isi::{error::InstructionExecutionError, staking::ClaimPublicLaneRewards},
    nexus::{
        FeeDebitSource, PublicLaneFeeRewardClaimV1, PublicLaneMonetaryScopeV1,
        PublicLaneRewardClaimPlanV1,
    },
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
    transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction, TransactionBuilder,
        TransactionResult, error::TransactionRejectionReason, fee_metered_bytes,
    },
    validation_fee::ValidationFeeTreasuryPayoutBindingV1,
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_primitives::numeric::Quantity;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Valid,
    WrongRejection,
    ChangedSequence,
    Expired,
    WrongOwnerRevision,
    WrongAmount,
    SameTransaction,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fees {
    None,
    All,
    MissingValidator,
    MissingRetry,
    WrongCurrency,
}

fn window(
    prefix: NativeFinalityFixture,
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    case: Case,
) -> (FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1) {
    fixture::prove_with_blocks(prefix, claim_records(binding), binding, |chain, header| {
        claim_block(chain, header, binding, case, Fees::None)
    })
}

fn claim_records(binding: &ValidationFeeTreasuryPayoutBindingV1) -> Vec<Vec<FeeEvidenceRecordV1>> {
    let mut records = fixture::two_page_vectors(binding);
    let mut after_retry = records[3]
        .iter()
        .find(|r| matches!(r.payload, FeeEvidencePayloadV1::RewardCustody(_)))
        .unwrap()
        .clone();
    after_retry.recorded_at_height = 20;
    records.push(vec![after_retry]);
    records
}

fn authority_burn(
    tx: &SignedTransaction,
    currency: AssetDefinitionId,
    lane_id: LaneId,
    height: u64,
) -> NexusFeeReceipt {
    NexusFeeReceipt {
        version: NexusFeeReceipt::VERSION,
        source_id: *tx.hash_as_entrypoint().as_ref(),
        dataspace_id: DataSpaceId::UNIVERSAL,
        lane_id,
        block_height: height,
        debit_source: FeeDebitSource::Account(tx.authority().clone()),
        fee_asset_id: currency,
        program_revision: None,
        lease_id: None,
        fee_amount: Quantity::one(),
        settlement: NexusFeeSettlementV1::Burn,
        schedule: NexusFeeScheduleInputs {
            tx_bytes_len: fee_metered_bytes(tx).unwrap().try_into().unwrap(),
            instruction_count: tx
                .instructions()
                .explicit_instructions()
                .count()
                .try_into()
                .unwrap(),
            gas_used: 0,
            base_fee: Quantity::one(),
            per_byte_fee: Quantity::zero(),
            per_instruction_fee: Quantity::zero(),
            per_gas_unit_fee: Quantity::zero(),
        },
    }
}

fn claim_block(
    chain: &NativeFinalityFixture,
    header: BlockHeader,
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    case: Case,
    fees: Fees,
) -> SignedBlock {
    let height = header.height().get();
    if height < 19 {
        return chain.block_with_submitted_work(header);
    }
    let retry = height == 20;
    let mut builder = BlockBuilder::new(header);
    let mut results = Vec::new();
    // The second payment goes to a recovered owner. Its receipt has
    // global sequence 1 while the original beneficiary has claimed zero times.
    for (beneficiary, owner, amount) in [
        (1, 1, "0.00000002"),
        (2, 8, "0.00000003"),
        (3, 3, "0.00000005"),
    ] {
        if retry && owner != 8 {
            continue;
        }
        let account_id = account(owner);
        let mut payment = PublicLaneFeeRewardClaimV1 {
            lifecycle_seal: binding.lifecycle_seal().unwrap(),
            beneficiary_id: account(beneficiary),
            beneficiary_revision: u64::from(owner == 8),
            source_asset: AssetId::new(
                binding.xor_asset_id.clone(),
                binding.reward_pool_account_id.clone(),
            ),
            destination_asset: AssetId::new(binding.xor_asset_id.clone(), account_id.clone()),
            amount: amount.parse().unwrap(),
            expected_claim_sequence: 0,
        };
        match case {
            Case::ChangedSequence if retry => payment.expected_claim_sequence += 1,
            Case::WrongOwnerRevision if owner == 8 => payment.beneficiary_revision = 0,
            Case::WrongAmount if owner == 8 => payment.amount = "0.00000004".parse().unwrap(),
            _ => (),
        }
        let claim = ClaimPublicLaneRewards {
            lane_id: binding.validator_lane_id,
            account: account_id.clone(),
            claim_plan: PublicLaneRewardClaimPlanV1 {
                network_scope: PublicLaneMonetaryScopeV1::Network(chain.network_id()),
                valid_until_height: if case == Case::Expired { 19 } else { 20 },
                fee_claim: payment,
            },
        };
        let charge = match fees {
            Fees::None => false,
            Fees::MissingValidator => owner != 1,
            Fees::MissingRetry => !retry,
            _ => true,
        };
        let currency = if fees == Fees::WrongCurrency && retry {
            binding.ds_asset_id.clone()
        } else {
            binding.xor_asset_id.clone()
        };
        let limits = if charge {
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                currency.clone(),
                Quantity::one(),
            )]
        } else {
            Vec::new()
        };
        let mut tx = TransactionBuilder::new(
            chain.network_id(),
            account_id.clone(),
            FeePaymentIntent::authority(limits, None),
        );
        let time = fixture::NOW + 2 + u64::from(retry && case != Case::SameTransaction);
        tx.set_creation_time(Duration::from_millis(time));
        let tx = tx
            .with_instructions([claim])
            .sign(keypair(owner).private_key());
        let mut result = TransactionResult::from(if retry {
            let reason = if case == Case::WrongRejection {
                "unrelated instruction failure"
            } else {
                "signed fee reward claim has no eligible reserved credit"
            };
            Err(TransactionRejectionReason::Validation(
                ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(
                    reason.into(),
                )),
            ))
        } else {
            Ok(Vec::new())
        });
        if charge {
            result.set_nexus_fee_receipt(Some(authority_burn(
                &tx,
                currency,
                binding.validator_lane_id,
                height,
            )));
        }
        builder.push_transaction(tx);
        results.push(result);
    }
    let mut block = builder.build(BlockSignatures::default());
    NativeFinalityFixture::install_transaction_results(&mut block, results);
    block
}

fn pinned_contracts(
    root: &Path,
    binding: &mut ValidationFeeTreasuryPayoutBindingV1,
) -> Vec<String> {
    let mut artifacts = Vec::new();
    for (role, hash, value) in [
        ("pool", &mut binding.pool_code_hash, 7),
        ("wrapper", &mut binding.code_hash, 8),
    ] {
        let bytes = kotodama_lang::compiler::Compiler::new().compile_source(
            &format!("seiyaku ReleaseContract {{ view fn value() authorize(anyone) -> int {{ return {value}; }} }}")
        ).unwrap();
        *hash = ivm::contract_code_hash(&bytes).into();
        let file = root.join(format!("{role}.to"));
        fs::write(&file, &bytes).unwrap();
        artifacts.extend([
            format!("--{role}-artifact"),
            file.to_str().unwrap().to_owned(),
            format!("--{role}-sha256"),
            hex::encode(Sha256::digest(&bytes)),
        ]);
    }
    artifacts
}

#[test]
fn pinned_release_authenticates_signed_staking_claims_and_recovered_replay() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let prefix = fixture::prefix();
    let mut binding = fixture::binding(&prefix.network_id());
    let artifacts = pinned_contracts(&root, &mut binding);
    let (proof, anchor) = window(prefix, &binding, Case::Valid);
    let mut args = pinned_inputs(&root, &proof, &anchor);
    args.push("--require-staking-replay".into());
    let output = run(args.clone()).unwrap();
    assert!(output.contains(STAKING_REPLAY_CHECK));
    let mut opening_only = args.clone();
    opening_only.push("--require-staking-funding".into());
    assert!(
        run(opening_only)
            .unwrap_err()
            .contains("verified collections")
    );
    args.push("--require-staking-claims".into());
    args.extend(artifacts);
    let verified: norito::json::Value = norito::json::from_str(&run(args).unwrap()).unwrap();
    assert_eq!(
        verified["schema"].as_str(),
        Some("iroha.validation_fee_rewards.release_verified.v1")
    );
    for check in [STAKING_CLAIMS_CHECK, STAKING_REPLAY_CHECK] {
        assert_eq!(verified["checks"][check].as_bool(), Some(true));
    }
}

#[test]
fn replay_requires_the_same_paid_plan_in_a_fresh_eligible_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for case in [
        Case::WrongRejection,
        Case::ChangedSequence,
        Case::Expired,
        Case::SameTransaction,
        Case::WrongOwnerRevision,
        Case::WrongAmount,
    ] {
        let prefix = fixture::prefix();
        let binding = fixture::binding(&prefix.network_id());
        let (proof, anchor) = window(prefix, &binding, case);
        let mut args = pinned_inputs(&root, &proof, &anchor);
        args.push("--require-staking-claims".into());
        let accounting = run(args.clone()).unwrap();
        assert!(!accounting.contains(STAKING_REPLAY_CHECK));
        args.push("--require-staking-replay".into());
        let error = run(args).unwrap_err();
        let expected = match case {
            Case::WrongOwnerRevision | Case::WrongAmount => "differs from its funded receipt",
            _ => "rejected replay",
        };
        assert!(error.contains(expected), "{case:?}: {error}");
    }
}

#[path = "staking_funding_tests.rs"]
mod staking_funding_tests;
