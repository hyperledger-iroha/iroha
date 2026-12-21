//! Synthetic certified ledger-time windows for fee provenance, without live-network claims.

use super::*;
use iroha_data_model::{
    NetworkId,
    governance::types::{ProposalKind, ValidationFeePolicyProposal},
    isi::Transfer,
    validation_fee::*,
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::json::Json;

#[path = "staking_fee_tests.rs"]
mod staking_fee_tests;
use staking_fee_tests::BondCase;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Revenue {
    Maintenance,
    EarlyMaintenance,
    DelayedMaintenance,
    Payment,
    Bond(BondCase),
    RetailOverage,
    WrongAccountCommitment,
    MissingPayment,
    DifferentAssessment,
    ShortNotice,
    FutureNotice,
    WrongNetwork,
    WrongReceiptId,
    WrongReceiptHead,
    MissingReceiptHead,
}

fn payment(
    network: NetworkId,
    policy: &ValidationFeePolicyRegistryEntryV1,
    at: u64,
    revenue: Revenue,
) -> (SignedTransaction, RetailFeeAssessmentV1) {
    let source = account(6);
    let asset = policy.policy.ds_asset_id.clone();
    let retail = matches!(
        revenue,
        Revenue::RetailOverage | Revenue::Bond(BondCase::Overage | BondCase::Included)
    );
    // Ten ten-cent overage charges or one one-dollar institutional payment fee.
    let count = if retail { 10 } else { 1 };
    let mut state = RetailFeeAccountStateV1::enroll(source.clone(), at, 0).unwrap();
    if retail && revenue != Revenue::Bond(BondCase::Included) {
        state.payments_used = 50;
    }
    let mut commitment = state.state_commitment(policy.policy_hash, retail).unwrap();
    if revenue == Revenue::WrongAccountCommitment {
        commitment[0] ^= 1;
    }
    let request = RetailFeeQuoteRequestV1 {
        account_id: source.clone(),
        asset_definition_id: asset.clone(),
        transfers: vec![
            RetailFeePaymentLegV1 {
                destination_account_id: account(7),
                amount_minor_units: 100,
            };
            count
        ],
    };
    let assessment = RetailFeeAssessmentV1 {
        account_id: source.clone(),
        retail_enrolled: retail,
        billing_month_start_ms: policy.policy.effective_from_ms,
        policy_revision: 1,
        payments_used_before: state.payments_used,
        qualifying_payments: request.qualifying_payments(),
        fee_minor: 100,
        state_commitment: commitment,
        intent_hash: request.intent_hash().unwrap(),
        expires_at_ms: at + 10_000,
    };
    if let Revenue::Bond(case) = revenue {
        return staking_fee_tests::payment_with_bond(case, &policy.policy, at, request, assessment);
    }
    let mut metadata = Metadata::default();
    metadata.insert(
        RETAIL_FEE_ASSESSMENT_METADATA_KEY.parse().unwrap(),
        Json::new(assessment.clone()),
    );
    let mut tx = TransactionBuilder::new(
        network,
        source.clone(),
        FeePaymentIntent::authority(vec![], None),
    );
    tx.set_creation_time(Duration::from_millis(at - 1));
    let tx = tx
        .with_metadata(metadata)
        .with_instructions(request.transfers.iter().map(|leg| {
            Transfer::asset_quantity(
                AssetId::new(asset.clone(), source.clone()),
                Quantity::one(),
                leg.destination_account_id.clone(),
            )
        }))
        .sign(keypair(6).private_key());
    (tx, assessment)
}

fn funded_window(
    revenue: Revenue,
    fees: Fees,
) -> (FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1) {
    let prefix = fixture::prefix_at(13);
    let binding = fixture::binding(&prefix.network_id());
    funded_window_for(prefix, binding, revenue, fees)
}

fn funded_window_for(
    prefix: NativeFinalityFixture,
    binding: ValidationFeeTreasuryPayoutBindingV1,
    revenue: Revenue,
    fees: Fees,
) -> (FeeEvidenceWindowProofV1, FeeEvidenceTrustAnchorV1) {
    let network = prefix.network_id();
    let mut rows = claim_records(&binding);
    let (month, end) = honiara_month_bounds(fixture::NOW - 40 * 86_400_000).unwrap();
    let notice = month - RETAIL_FEE_NOTICE_MS;
    let enacted = match revenue {
        Revenue::ShortNotice => notice + 1,
        Revenue::FutureNotice => notice - 1,
        _ => notice,
    };
    let policy = ValidationFeePolicyV1 {
        schema_version: VALIDATION_FEE_POLICY_SCHEMA_VERSION,
        network_id: if revenue == Revenue::WrongNetwork {
            NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"other pricing network"),
            ))
        } else {
            network
        },
        policy_version: 1,
        previous_policy_hash: None,
        ds_asset_id: binding.ds_asset_id.clone(),
        ds_scale: VALIDATION_FEE_DS_SCALE,
        retail_schedule: RetailFeeScheduleV1::default(),
        effective_from_ms: month,
        notice_published_at_ms: notice,
        fee: Quantity::one(),
        treasury_account_id: binding.treasury_account_id.clone(),
        charging_mode: ValidationFeeChargingMode::RetailMonthlyAllowance,
        exemption_classes: vec![VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS.to_owned()],
        reward_custody: binding.custody(),
    };
    let proposal = ProposalKind::ValidationFeePolicy(ValidationFeePolicyProposal {
        proposal_operator: account(7),
        policy: policy.clone(),
    });
    let pricing = ValidationFeePolicyRegistryEntryV1::from_enactment(
        policy,
        fixture::authorization(account(7), &proposal, 15),
    )
    .unwrap();
    let opening = fixture::registry(&binding, 14);
    let mut registry = opening.clone();
    registry.registered_policies.push(pricing.clone());
    registry.validate().unwrap();

    let mut tx = None;
    let mut receipt = RetailFeeReceiptV1 {
        wallet_id: account(6),
        sequence: 1,
        previous_receipt_hash: None,
        receipt_id: [0; 32],
        account_id: account(6),
        kind: RetailFeeReceiptKindV1::Maintenance,
        billing_month_start_ms: month,
        policy_revision: 1,
        policy_hash: pricing.policy_hash,
        scheduled_minor: 100,
        collected_minor: 100,
        waived_minor: 0,
        payment_count: 0,
        source_transaction_hash: None,
        effective_at_ms: Some(end),
        recorded_at_height: 16,
        assessment: None,
    };
    let mut collection_time = end;
    match revenue {
        Revenue::EarlyMaintenance => receipt.effective_at_ms = Some(end - 1),
        Revenue::DelayedMaintenance => collection_time += 86_400_000,
        _ => {}
    }
    if matches!(
        revenue,
        Revenue::Payment
            | Revenue::Bond(_)
            | Revenue::RetailOverage
            | Revenue::WrongAccountCommitment
            | Revenue::MissingPayment
            | Revenue::DifferentAssessment
    ) {
        collection_time = if revenue == Revenue::Bond(BondCase::InactivePrice) {
            month - 1
        } else {
            month + 1_000
        };
        let (source, mut assessment) = payment(network, &pricing, collection_time, revenue);
        if matches!(
            revenue,
            Revenue::DifferentAssessment | Revenue::Bond(BondCase::DifferentAssessment)
        ) {
            assessment.intent_hash[0] ^= 1;
        }
        if let Revenue::Bond(case) = revenue {
            // Only the combined qualification needs a conversion or subsequent claims.
            if case != BondCase::Paid {
                rows.truncate(1);
            }
            if case == BondCase::Included {
                receipt.scheduled_minor = 0;
                receipt.collected_minor = 0;
                rows[0] = vec![fixture::custody(&binding, 16, Default::default())];
            }
        }
        receipt.kind = RetailFeeReceiptKindV1::Payment;
        receipt.payment_count = assessment.qualifying_payments;
        receipt.source_transaction_hash = Some(*source.hash().as_ref());
        receipt.effective_at_ms = None;
        receipt.assessment = Some(assessment);
        if revenue != Revenue::MissingPayment {
            tx = Some(source);
        }
    }
    receipt.receipt_id = retail_fee_receipt_id_v1(
        &receipt.account_id,
        receipt.kind,
        month,
        receipt.source_transaction_hash,
        receipt.effective_at_ms,
    )
    .unwrap();
    if revenue == Revenue::WrongReceiptId {
        receipt.receipt_id[0] ^= 1;
    }
    if revenue != Revenue::MissingReceiptHead {
        let mut hash = retail_fee_receipt_chain_hash_v1(&receipt).unwrap();
        if revenue == Revenue::WrongReceiptHead {
            hash[0] ^= 1;
        }
        let head = RetailFeeReceiptHeadV1 {
            wallet_id: receipt.wallet_id.clone(),
            current_account_id: receipt.account_id.clone(),
            sequence: receipt.sequence,
            last_receipt_hash: Some(hash),
            updated_at_height: 16,
        };
        rows[0].push(fixture::record(
            16,
            retail_fee_receipt_head_state_key_v1(&head.wallet_id).unwrap(),
            FeeEvidencePayloadV1::RetailReceiptHead(head),
        ));
    }
    rows[0].push(fixture::record(
        16,
        retail_fee_receipt_state_key_v1(&receipt).unwrap(),
        FeeEvidencePayloadV1::RetailReceipt(receipt),
    ));

    // Payment collection is in the earning month. Maintenance is settled at its
    // close. Both are retained before the original height-17 conversion.
    let mut history = vec![
        (
            enacted - 1,
            opening,
            vec![fixture::custody(&binding, 14, Default::default())],
        ),
        (
            enacted,
            registry.clone(),
            vec![fixture::custody(&binding, 15, Default::default())],
        ),
    ];
    history.extend(rows.into_iter().enumerate().map(|(index, rows)| {
        let at = if index == 0 {
            collection_time
        } else {
            fixture::NOW + index as u64
        };
        (at, registry.clone(), rows)
    }));
    fixture::prove_history(prefix, history, |chain, header| {
        if header.height().get() == 16
            && let Some(tx) = tx.take()
        {
            let mut builder = BlockBuilder::new(header);
            let result = if let Revenue::Bond(case) = revenue {
                staking_fee_tests::payment_result(&tx, &binding, case)
            } else {
                TransactionResult::from(Ok(vec![]))
            };
            builder.push_transaction(tx);
            let mut block = builder.build(BlockSignatures::default());
            NativeFinalityFixture::install_transaction_results(&mut block, [result]);
            return block;
        }
        claim_block(chain, header, &binding, Case::Valid, fees)
    })
}

#[test]
fn observed_maintenance_or_signed_payment_funds_the_same_paid_claim_and_retry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for revenue in [
        Revenue::Maintenance,
        Revenue::DelayedMaintenance,
        Revenue::Payment,
        Revenue::RetailOverage,
    ] {
        let (proof, anchor) = funded_window(revenue, Fees::All);
        let mut args = pinned_inputs(&root, &proof, &anchor);
        args.push("--require-staking-funding".into());
        let value: norito::json::Value = norito::json::from_str(&run(args).unwrap()).unwrap();
        for check in [
            STAKING_CLAIMS_CHECK,
            STAKING_REPLAY_CHECK,
            STAKING_FUNDING_CHECK,
            STAKING_BURNS_CHECK,
        ] {
            assert_eq!(value["checks"][check].as_bool(), Some(true), "{revenue:?}");
        }
    }
}

#[test]
fn funding_requires_observed_pricing_actual_collection_and_each_xor_charge() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for (revenue, fees) in [
        (Revenue::ShortNotice, Fees::All),
        (Revenue::FutureNotice, Fees::All),
        (Revenue::WrongNetwork, Fees::All),
        (Revenue::EarlyMaintenance, Fees::All),
        (Revenue::WrongReceiptId, Fees::All),
        (Revenue::WrongReceiptHead, Fees::All),
        (Revenue::MissingReceiptHead, Fees::All),
        (Revenue::WrongAccountCommitment, Fees::All),
        (Revenue::MissingPayment, Fees::All),
        (Revenue::DifferentAssessment, Fees::All),
        (Revenue::Maintenance, Fees::MissingValidator),
        (Revenue::Maintenance, Fees::MissingRetry),
        (Revenue::Maintenance, Fees::WrongCurrency),
    ] {
        let (proof, anchor) = funded_window(revenue, fees);
        let mut args = pinned_inputs(&root, &proof, &anchor);
        args.push("--require-staking-replay".into());
        let expected = match revenue {
            Revenue::ShortNotice => "at least 30 calendar days",
            Revenue::FutureNotice => "pricing enactment or notice",
            Revenue::WrongNetwork => "pricing policy belongs to another network",
            Revenue::WrongReceiptId => "receipt ID differs from its billing context",
            Revenue::WrongReceiptHead => "receipt head differs from its wallet history",
            Revenue::MissingReceiptHead => "no closing wallet head",
            _ => {
                assert!(!run(args.clone()).unwrap().contains(STAKING_FUNDING_CHECK));
                if fees == Fees::All {
                    "verified collections"
                } else {
                    "authority-paid XOR burns"
                }
            }
        };
        args.push("--require-staking-funding".into());
        let error = run(args).unwrap_err();
        assert!(error.contains(expected), "{revenue:?}, {fees:?}: {error}");
    }
}

#[test]
fn pricing_at_the_opening_checkpoint_cannot_prove_the_notice_interval() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (proof, anchor) = funded_window(Revenue::Payment, Fees::All);
    // The same signed collection, conversion, claims and replay are still visible.
    // The block that first added the price is now the trusted starting snapshot.
    let (proof, anchor) = fixture::advance_opening(&proof, &anchor);
    let mut args = pinned_inputs(&root, &proof, &anchor);
    args.push("--require-staking-replay".into());
    assert!(run(args.clone()).is_ok());
    args.push("--require-staking-funding".into());
    assert!(run(args).unwrap_err().contains("verified collections"));
}

#[test]
fn release_pins_match_the_funded_conversion_and_paid_staking_replay() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let prefix = fixture::prefix_at(13);
    let mut binding = fixture::binding(&prefix.network_id());
    let artifacts = pinned_contracts(&root, &mut binding);
    let expected = [
        ("soraswap_pool", hex::encode(binding.pool_code_hash)),
        ("soraswap_wrapper", hex::encode(binding.code_hash)),
    ];
    let (proof, anchor) = funded_window_for(prefix, binding, Revenue::Payment, Fees::All);
    let mut args = pinned_inputs(&root, &proof, &anchor);
    args.push("--require-staking-funding".into());
    args.extend(artifacts);
    let verified: norito::json::Value = norito::json::from_str(&run(args).unwrap()).unwrap();
    assert_eq!(
        verified["schema"].as_str(),
        Some("iroha.validation_fee_rewards.release_verified.v1")
    );
    for (role, hash) in expected {
        assert_eq!(
            verified["verified_contract_artifacts"][role]["code_hash_hex"].as_str(),
            Some(hash.as_str())
        );
    }
    for check in [
        STAKING_CLAIMS_CHECK,
        STAKING_REPLAY_CHECK,
        STAKING_FUNDING_CHECK,
        STAKING_BURNS_CHECK,
    ] {
        assert_eq!(verified["checks"][check].as_bool(), Some(true));
    }
}
