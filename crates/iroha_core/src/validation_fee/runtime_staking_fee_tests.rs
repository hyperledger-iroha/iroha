//! Signed nominations, Global inclusion burns and separately assessed payments.

use super::*;
use crate::retail_fee_tests::{START, install_retail_policy_fixture};
use iroha_data_model::{
    block::consensus::NexusFeeSettlementV1,
    isi::{Log, Transfer, error::InstructionExecutionError},
    level::Level,
    nexus::FeeDebitSource,
    parameter::Parameter,
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
    validation_fee::{
        RETAIL_FEE_ASSESSMENT_METADATA_KEY, RetailFeeAccountStateV1, RetailFeeAssessmentV1,
        RetailFeePaymentLegV1, RetailFeeQuoteRequestV1,
    },
};
use iroha_model_base::metadata::Metadata;

// Leave exactly one included payment to exercise with the first nomination.
const PRIOR_PAYMENTS: u32 = 49;

#[inline(never)]
fn paid_chain(enroll_nominator: bool) -> CertifiedTestChain {
    const OPENING_BALANCE_MINOR: u64 = 110;
    let deployer = account(55);
    let mut config = reward_stake_config(&deployer, START, false, 0);
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = xor_asset();
    fees.fee_sink_account_id = deployer.clone();
    fees.base_fee = Quantity::one();
    fees.per_byte_fee = Quantity::zero();
    fees.per_instruction_fee = Quantity::zero();
    fees.per_gas_unit_fee = Quantity::zero();
    config
        .genesis_parameters
        .push(Parameter::Custom(fees.into_custom_parameter().unwrap()));
    // Each setup payment also needs its own inclusion fee. Leave exactly
    // three burns for the first nominator and two for the second.
    let setup_fees = if enroll_nominator { PRIOR_PAYMENTS } else { 0 };
    for (seed, amount) in [
        (5, 20),
        (3, NOMINATIONS[0].1 + 3 + setup_fees),
        (4, NOMINATIONS[1].1 + 2),
    ] {
        config
            .genesis_instructions
            .push(Mint::asset_quantity(amount, AssetId::new(xor_asset(), account(seed))).into());
    }
    config.genesis_instructions.push(
        Mint::asset_quantity(
            quantity_from_minor_units_u128(u128::from(OPENING_BALANCE_MINOR), 2).unwrap(),
            AssetId::new(fee_asset(), account(3)),
        )
        .into(),
    );
    let (mut chain, deployer, code, code_hash) =
        signed_original_fixtures::signed_fee_registry_root_fixture_with_config(config);
    // Governance, contract bindings and optional enrollment are component
    // prestate. All payment usage comes from the signed transactions below.
    while chain.height() < 21 {
        let at = chain.committed(chain.height()).block_time_ms();
        if chain.height() == 20 {
            chain.setup_world_at(at + 1, |tx| {
                install_retail_policy_fixture(tx, &deployer, &code, code_hash);
                if enroll_nominator {
                    let wallet =
                        RetailFeeAccountStateV1::enroll(account(3), at + 1, OPENING_BALANCE_MINOR)
                            .unwrap();
                    crate::retail_fee::write_account(&mut tx.world, &wallet).unwrap();
                }
            });
        }
        let work = sign_payout_fixture_work(
            &chain,
            &key_pair(5),
            [Log::new(Level::INFO, "advance to fee activation".to_owned()).into()],
            at,
        );
        assert_eq!(chain.commit(vec![work]), [true]);
    }
    chain
}

fn signed_nomination_and_payment(
    chain: &CertifiedTestChain,
    currency: AssetDefinitionId,
    cap: &str,
    payment: u64,
    signed_fee: u64,
) -> (SignedTransaction, RetailFeeAssessmentV1) {
    let (seed, principal) = NOMINATIONS[0];
    let at = chain.committed(chain.height()).block_time_ms();
    let request = RetailFeeQuoteRequestV1 {
        account_id: account(seed),
        asset_definition_id: fee_asset(),
        transfers: vec![RetailFeePaymentLegV1 {
            destination_account_id: account(NOMINATIONS[1].0),
            amount_minor_units: payment,
        }],
    };
    let mut assessment =
        crate::retail_fee::quote(chain.state().view().world(), chain.height(), at, &request)
            .unwrap();
    assert_eq!(assessment.fee_minor, 10);
    assessment.fee_minor = signed_fee;
    let transfer = Transfer::asset_quantity(
        AssetId::new(fee_asset(), account(seed)),
        quantity_from_minor_units_u128(u128::from(payment), 2).unwrap(),
        account(NOMINATIONS[1].0),
    );
    let signed = sign_assessed_payment(
        chain,
        Some(principal),
        currency,
        cap,
        transfer.into(),
        &assessment,
    );
    (signed, assessment)
}

fn sign_assessed_payment(
    chain: &CertifiedTestChain,
    nomination: Option<u32>,
    currency: AssetDefinitionId,
    cap: &str,
    payment: InstructionBox,
    assessment: &RetailFeeAssessmentV1,
) -> SignedTransaction {
    let seed = NOMINATIONS[0].0;
    let at = chain.committed(chain.height()).block_time_ms();
    let mut metadata = Metadata::default();
    metadata.insert(
        RETAIL_FEE_ASSESSMENT_METADATA_KEY.parse().unwrap(),
        Json::new(assessment.clone()),
    );
    let mut builder = TransactionBuilder::new(
        chain.network_id(),
        account(seed),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                currency,
                cap.parse().unwrap(),
            )],
            None,
        ),
    );
    builder.set_creation_time(std::time::Duration::from_millis(at));
    let bond =
        nomination.map(|amount| InstructionBox::from(prepared_nomination(chain, seed, amount)));
    builder
        .with_instructions(bond.into_iter().chain([payment]))
        .with_metadata(metadata)
        .sign(key_pair(seed).private_key())
}

// The prepared bond may cover the entire balance. The separate inclusion
// burn must then fail, undo the bond and charge only the rejected execution.
fn reject_bond_without_free_inclusion_fee(chain: &mut CertifiedTestChain) {
    let (seed, amount) = NOMINATIONS[1];
    let bond = prepared_nomination(chain, seed, amount + 2);
    let signed = sign_payout_fixture_work(
        chain,
        &key_pair(seed),
        [bond.into()],
        chain.committed(chain.height()).block_time_ms(),
    );
    let result = chain.commit(vec![signed]);
    let block = chain.committed(chain.height());
    let (_, output) = block.block().network_output_at(0).unwrap();
    assert_eq!(result, [false], "{:?}", output.result);
    let Err(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
        InstructionExecutionError::InvariantViolation(message),
    ))) = output.result.as_ref()
    else {
        panic!("unexpected rejection {:?}", output.result);
    };
    assert!(
        message.contains("insufficient fee custody balance"),
        "{message}"
    );
    let receipt = output.result.nexus_fee_receipt().unwrap();
    assert_eq!(receipt.debit_source, FeeDebitSource::Account(account(seed)));
    assert_eq!(receipt.fee_amount, Quantity::one());
    let view = chain.state().view();
    let world = view.world();
    assert_eq!(
        world
            .assets()
            .get(&AssetId::new(xor_asset(), account(seed)))
            .unwrap()
            .as_ref(),
        &Quantity::from(amount + 1)
    );
    assert!(
        world
            .public_lane_stake_shares()
            .get(&(LaneId::SINGLE, account(2), account(seed)))
            .is_none()
    );
    assert_eq!(
        world
            .public_lane_stake_reserves()
            .get(&AssetId::new(xor_asset(), account(7))),
        Some(&Quantity::from(SELF_BOND))
    );
}

#[test]
fn staking_principal_and_distinct_retail_payment_enforce_signed_payer_bounds() {
    let mut chain = paid_chain(false);
    reject_bond_without_free_inclusion_fee(&mut chain);
    let (seed, principal) = NOMINATIONS[0];
    let payer = account(seed);
    let receiver = account(NOMINATIONS[1].0);
    let source = AssetId::new(fee_asset(), payer.clone());
    let escrow = AssetId::new(xor_asset(), account(7));
    let now = chain.committed(chain.height()).block_time_ms();
    let policy = crate::retail_fee::policy_at(chain.state().view().world(), chain.height(), now)
        .unwrap()
        .unwrap();
    assert_eq!(policy.ds_asset_id, fee_asset());
    assert_ne!(policy.ds_asset_id, xor_asset());
    let treasury = AssetId::new(fee_asset(), policy.treasury_account_id.clone());
    let mut burned = 0_u32;
    // The cap is one XOR. A mismatched currency or a one-nanounit
    // shortfall fails admission. Business failures still pay inclusion.
    for (currency, cap, payment, signed_fee, reason, charged) in [
        (fee_asset(), "1", 100, 10, "does not match required", false),
        (
            xor_asset(),
            "0.999999999",
            100,
            10,
            "exceeds signed maximum",
            false,
        ),
        (xor_asset(), "1", 100, 9, "fee assessment is stale", true),
        (
            xor_asset(),
            "1",
            101,
            10,
            "insufficient fee custody balance",
            true,
        ),
        (xor_asset(), "1", 100, 10, "", true),
    ] {
        let (signed, assessment) =
            signed_nomination_and_payment(&chain, currency, cap, payment, signed_fee);
        let entrypoint = *signed.hash_as_entrypoint().as_ref();
        let hash = *signed.hash().as_ref();
        let success = reason.is_empty();
        let results = chain.commit(vec![signed]);
        let block = chain.committed(chain.height());
        let (_, output) = block.block().network_output_at(0).unwrap();
        assert_eq!(results, [success], "{:?}", output.result);
        if !success {
            let Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message))) =
                output.result.as_ref()
            else {
                panic!("unexpected rejection {:?}", output.result);
            };
            assert!(message.contains(reason), "{message}");
        }
        let receipt = output.result.nexus_fee_receipt();
        assert_eq!(receipt.is_some(), charged);
        if let Some(receipt) = receipt {
            assert_eq!(receipt.source_id, entrypoint);
            assert_eq!(receipt.block_height, chain.height());
            assert_eq!(receipt.fee_amount, Quantity::one());
            assert_eq!(receipt.fee_asset_id, xor_asset());
            assert_eq!(receipt.debit_source, FeeDebitSource::Account(payer.clone()));
            assert_eq!(receipt.settlement, NexusFeeSettlementV1::Burn);
            burned += 1;
        }
        let view = chain.state().view();
        let world = view.world();
        let balance = |id: &AssetId| {
            world
                .assets()
                .get(id)
                .map_or_else(Quantity::zero, |value| value.as_ref().clone())
        };
        let deposited = if success { principal } else { 0 };
        let total = Quantity::from(SELF_BOND + deposited);
        crate::state::validate_public_lane_stake_reserves_for_restore(world).unwrap();
        let share =
            world
                .public_lane_stake_shares()
                .get(&(LaneId::SINGLE, account(2), payer.clone()));
        assert_eq!(
            share.map(|record| record.bonded.clone()),
            success.then(|| Quantity::from(principal))
        );
        assert_eq!(balance(&escrow), total);
        assert_eq!(
            world.public_lane_stake_reserves().get(&escrow),
            Some(&total)
        );
        assert_eq!(
            world
                .public_lane_stake_custody()
                .get(&(LaneId::SINGLE, account(2))),
            Some(&(escrow.clone(), total))
        );
        assert_eq!(
            balance(&AssetId::new(xor_asset(), payer.clone())),
            Quantity::from(principal + 3 - burned - deposited)
        );
        assert_eq!(
            world.asset_total_amount(&xor_asset()).unwrap(),
            Quantity::from(STAKE_PER_VALIDATOR + 4 - burned)
        );
        let collected = if success {
            policy.fee.clone()
        } else {
            Quantity::zero()
        };
        assert_eq!(balance(&treasury), collected);
        assert_eq!(
            crate::validation_fee_rewards::reserved_fee_custody(world, &treasury).unwrap(),
            collected
        );
        assert_eq!(
            balance(&source),
            if success {
                Quantity::zero()
            } else {
                "1.10".parse().unwrap()
            }
        );
        assert_eq!(
            balance(&AssetId::new(fee_asset(), receiver.clone())),
            Quantity::from(u32::from(success))
        );
        assert_eq!(
            world.asset_total_amount(&fee_asset()).unwrap(),
            "1.10".parse::<Quantity>().unwrap()
        );
        let payments = crate::retail_fee::receipts(world, &payer, None, 10).unwrap();
        assert_eq!(payments.len(), usize::from(success));
        if success {
            assert_eq!(payments[0].assessment, Some(assessment));
            assert_eq!(payments[0].source_transaction_hash, Some(hash));
            assert_eq!(payments[0].collected_minor, 10);
        }
    }
    let (seed, amount) = NOMINATIONS[1];
    let bond = prepared_nomination(&chain, seed, amount);
    let signed = sign_payout_fixture_work(
        &chain,
        &key_pair(seed),
        [bond.into()],
        chain.committed(chain.height()).block_time_ms(),
    );
    assert_eq!(chain.commit(vec![signed]), [true]);
    let view = chain.state().view();
    let world = view.world();
    assert_reward_stake(world, false);
    assert_eq!(
        crate::validation_fee_rewards::reserved_fee_custody(world, &treasury).unwrap(),
        policy.fee
    );
    assert_eq!(
        world
            .assets()
            .get(&AssetId::new(fee_asset(), receiver.clone()))
            .unwrap()
            .as_ref(),
        &Quantity::one()
    );
    assert_eq!(
        world.asset_total_amount(&xor_asset()).unwrap(),
        Quantity::from(STAKE_PER_VALIDATOR)
    );
    assert!(
        crate::retail_fee::receipts(world, &receiver, None, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn retail_nomination_rejects_stale_included_quote_and_replays_paid_overage() {
    use crate::{retail_fee, snapshot::canonical_state_snapshot_hash};
    use iroha_model_base::topology::DataSpaceId;

    let mut chain = paid_chain(true);
    let prefix = canonical_state_snapshot_hash(chain.state()).unwrap();
    let opening_checkpoint =
        crate::sumeragi::finality::build_checkpoint(&chain.state().view(), chain.height()).unwrap();
    let (seed, principal) = NOMINATIONS[0];
    let payer = account(seed);
    let receiver = account(NOMINATIONS[1].0);
    let escrow = AssetId::new(xor_asset(), account(7));
    let now = chain.committed(chain.height()).block_time_ms();
    let policy = retail_fee::policy_at(chain.state().view().world(), chain.height(), now)
        .unwrap()
        .unwrap();
    let treasury = AssetId::new(fee_asset(), policy.treasury_account_id);
    let request = |amount_minor_units| RetailFeeQuoteRequestV1 {
        account_id: payer.clone(),
        asset_definition_id: fee_asset(),
        transfers: vec![RetailFeePaymentLegV1 {
            destination_account_id: receiver.clone(),
            amount_minor_units,
        }],
    };
    let quote = |chain: &CertifiedTestChain, request: &RetailFeeQuoteRequestV1| {
        let at = chain.committed(chain.height()).block_time_ms();
        retail_fee::quote(chain.state().view().world(), chain.height(), at, request).unwrap()
    };
    let payment = |request: &RetailFeeQuoteRequestV1| {
        let leg = &request.transfers[0];
        Transfer::asset_quantity(
            AssetId::new(fee_asset(), payer.clone()),
            quantity_from_minor_units_u128(u128::from(leg.amount_minor_units), 2).unwrap(),
            leg.destination_account_id.clone(),
        )
        .into()
    };
    // One signed transfer per source stays within the production proof
    // limits. Each quote observes the counter from the certified parent.
    let included = request(1);
    for used in 0..PRIOR_PAYMENTS {
        let assessment = quote(&chain, &included);
        assert!(assessment.retail_enrolled);
        assert_eq!(
            (assessment.payments_used_before, assessment.fee_minor),
            (u64::from(used), 0)
        );
        let signed = sign_assessed_payment(
            &chain,
            None,
            xor_asset(),
            "1",
            payment(&included),
            &assessment,
        );
        let entrypoint = *signed.hash_as_entrypoint().as_ref();
        let results = chain.commit(vec![signed]);
        let block = chain.committed(chain.height());
        let (_, output) = block.block().network_output_at(0).unwrap();
        assert_eq!(results, [true], "payment {used}: {:?}", output.result);
        let fee = output.result.nexus_fee_receipt().unwrap();
        assert_eq!(fee.source_id, entrypoint);
        assert_eq!(fee.block_height, chain.height());
        assert_eq!(fee.dataspace_id, DataSpaceId::UNIVERSAL);
        assert_eq!(fee.lane_id, LaneId::SINGLE);
        assert_eq!(fee.debit_source, FeeDebitSource::Account(payer.clone()));
        assert_eq!(fee.fee_asset_id, xor_asset());
        assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
        assert_eq!(fee.fee_amount, Quantity::one());
    }
    // Both intents are free at this parent. The next one-cent payment
    // consumes the last included payment before the fifty-cent retry.
    let single = request(50);
    let original = quote(&chain, &single);
    assert!(original.retail_enrolled);
    assert_eq!(
        (original.payments_used_before, original.fee_minor),
        (u64::from(PRIOR_PAYMENTS), 0)
    );
    let mut lots = BTreeMap::new();
    let mut accepted = Vec::new();
    for (burned, (request, stale, expected_fee)) in (1_u32..).zip([
        (&included, false, 0),
        (&single, true, 0),
        (&single, false, 10),
    ]) {
        let assessment = if stale {
            original.clone()
        } else {
            quote(&chain, request)
        };
        let overage = expected_fee > 0;
        assert!(assessment.retail_enrolled);
        assert_eq!(assessment.fee_minor, expected_fee);
        if overage {
            assert_eq!(assessment.payments_used_before, 50);
            assert_eq!(assessment.intent_hash, original.intent_hash);
            assert_ne!(assessment.state_commitment, original.state_commitment);
        }
        // Every submission has a fresh one-block bond plan. Only the retail
        // assessment is reused on the rejected attempt.
        let signed = sign_assessed_payment(
            &chain,
            Some(principal / 2),
            xor_asset(),
            "1",
            payment(request),
            &assessment,
        );
        let entrypoint = *signed.hash_as_entrypoint().as_ref();
        let hash = *signed.hash().as_ref();
        let results = chain.commit(vec![signed]);
        let block = chain.committed(chain.height());
        let (_, output) = block.block().network_output_at(0).unwrap();
        assert_eq!(results, [!stale], "{:?}", output.result);
        let fee = output.result.nexus_fee_receipt().unwrap();
        assert_eq!(fee.source_id, entrypoint);
        assert_eq!(fee.block_height, chain.height());
        assert_eq!(fee.dataspace_id, DataSpaceId::UNIVERSAL);
        assert_eq!(fee.lane_id, LaneId::SINGLE);
        assert_eq!(fee.debit_source, FeeDebitSource::Account(payer.clone()));
        assert_eq!(fee.fee_asset_id, xor_asset());
        assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
        assert_eq!(fee.fee_amount, Quantity::one());
        if stale {
            assert!(block.block_time_ms() < assessment.expires_at_ms);
            assert_eq!(
                output.result.as_ref().unwrap_err(),
                &TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fee assessment is stale or differs from executed payments; review a fresh quote"
                        .into(),
                ))
            );
        } else {
            lots.insert(chain.height() + 1, Quantity::from(principal / 2));
            accepted.push((chain.height(), hash, assessment));
        }

        let view = chain.state().view();
        let world = view.world();
        let balance = |id: &AssetId| {
            world
                .assets()
                .get(id)
                .map_or_else(Quantity::zero, |value| value.as_ref().clone())
        };
        let bonded = if overage { principal } else { principal / 2 };
        let total = Quantity::from(SELF_BOND + bonded);
        let share = world
            .public_lane_stake_shares()
            .get(&(LaneId::SINGLE, account(2), payer.clone()))
            .unwrap();
        assert_eq!(share.bonded, Quantity::from(bonded));
        assert_eq!(share.lots, lots);
        assert_eq!(balance(&escrow), total);
        assert_eq!(
            world.public_lane_stake_reserves().get(&escrow),
            Some(&total)
        );
        crate::state::validate_public_lane_stake_reserves_for_restore(world).unwrap();
        assert_eq!(
            balance(&AssetId::new(xor_asset(), payer.clone())),
            Quantity::from(principal + 3 - burned - bonded)
        );
        assert_eq!(
            world.asset_total_amount(&xor_asset()).unwrap(),
            Quantity::from(STAKE_PER_VALIDATOR + 5 - burned)
        );

        let wallet = retail_fee::account_state(world, &payer).unwrap().unwrap();
        assert_eq!(wallet.payments_used, if overage { 51 } else { 50 });
        assert_eq!(wallet.balance_minor, if overage { 0 } else { 60 });
        assert_eq!(
            balance(&AssetId::new(fee_asset(), payer.clone())),
            quantity_from_minor_units_u128(u128::from(wallet.balance_minor), 2).unwrap()
        );
        assert_eq!(
            balance(&AssetId::new(fee_asset(), receiver.clone())),
            if overage {
                Quantity::one()
            } else {
                "0.50".parse().unwrap()
            }
        );
        let collected = quantity_from_minor_units_u128(u128::from(expected_fee), 2).unwrap();
        assert_eq!(balance(&treasury), collected);
        assert_eq!(
            crate::validation_fee_rewards::reserved_fee_custody(world, &treasury).unwrap(),
            collected
        );
        assert_eq!(
            world.asset_total_amount(&fee_asset()).unwrap(),
            "1.10".parse::<Quantity>().unwrap()
        );
        let receipts =
            retail_fee::receipt_sequence(world, &payer, u64::from(PRIOR_PAYMENTS), 3).unwrap();
        assert_eq!(receipts.len(), accepted.len());
        assert_eq!(
            retail_fee::receipt_head(world, &payer)
                .unwrap()
                .unwrap()
                .sequence,
            u64::from(PRIOR_PAYMENTS) + u64::try_from(accepted.len()).unwrap()
        );
        for (receipt, (height, hash, quoted)) in receipts.iter().zip(&accepted) {
            assert_eq!(receipt.recorded_at_height, *height);
            assert_eq!(receipt.source_transaction_hash, Some(*hash));
            assert_eq!(receipt.assessment.as_ref(), Some(quoted));
            assert_eq!(receipt.payment_count, quoted.qualifying_payments);
            assert_eq!(receipt.collected_minor, quoted.fee_minor);
        }
    }

    // Reconstruct the same component prefix before replaying the certified
    // successes and the intervening paid rejection from the original chain.
    let mut recovered = paid_chain(true);
    assert_eq!(
        canonical_state_snapshot_hash(recovered.state()).unwrap(),
        prefix
    );
    recovered.replay_from(&chain).unwrap();
    assert_eq!(
        canonical_state_snapshot_hash(recovered.state()).unwrap(),
        canonical_state_snapshot_hash(chain.state()).unwrap()
    );

    // Pin both ends on the original chain. The recovering node must reproduce
    // the certified wallet history, including the gap for the paid rejection.
    let anchor = FeeEvidenceTrustAnchorV1 {
        network_id: chain.network_id(),
        opening_checkpoint,
        closing_height: chain.height(),
        closing_block_hash: chain.committed(chain.height()).block_hash(),
    };
    let window = crate::query::native_receipts::fee_evidence_window_proof(
        &recovered.state().view(),
        &anchor,
    )
    .expect("recovered payment archive verifies against the original decisions");
    let receipts =
        retail_fee::receipt_sequence(chain.state().view().world(), &payer, 0, 100).unwrap();
    assert_eq!(receipts.len(), 51);
    let archived = window.blocks.iter().flat_map(|block| {
        block
            .evidence
            .records
            .iter()
            .filter_map(|record| match &record.payload {
                FeeEvidencePayloadV1::RetailReceipt(r) if r.wallet_id == payer => Some(r),
                _ => None,
            })
    });
    assert!(archived.eq(receipts.iter()));
    assert_eq!(receipts[49].recorded_at_height, chain.height() - 2);
    assert_eq!(receipts[50].recorded_at_height, chain.height());
    assert_eq!(receipts.iter().map(|r| r.collected_minor).sum::<u64>(), 10);
}
