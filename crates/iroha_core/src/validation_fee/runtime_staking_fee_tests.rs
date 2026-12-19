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
        RETAIL_FEE_ASSESSMENT_METADATA_KEY, RetailFeeAssessmentV1, RetailFeePaymentLegV1,
        RetailFeeQuoteRequestV1,
    },
};
use iroha_model_base::metadata::Metadata;

#[inline(never)]
fn paid_chain() -> CertifiedTestChain {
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
    // The first nominator pays for two rejected payments and a success.
    // The second pays for one rejected bond and one successful bond.
    for (seed, amount) in [
        (5, 20),
        (3, NOMINATIONS[0].1 + 3),
        (4, NOMINATIONS[1].1 + 2),
    ] {
        config
            .genesis_instructions
            .push(Mint::asset_quantity(amount, AssetId::new(xor_asset(), account(seed))).into());
    }
    config.genesis_instructions.push(
        Mint::asset_quantity(
            "1.10".parse::<Quantity>().unwrap(),
            AssetId::new(fee_asset(), account(3)),
        )
        .into(),
    );
    let (mut chain, deployer, code, code_hash) =
        signed_original_fixtures::signed_fee_registry_root_fixture_with_config(config);
    // Only the enacted governance and contract bindings are component
    // prestate. The fixture policy starts charging after height 20.
    while chain.height() < 21 {
        let at = chain.committed(chain.height()).block_time_ms();
        if chain.height() == 20 {
            chain.setup_world_at(at + 1, |tx| {
                install_retail_policy_fixture(tx, &deployer, &code, code_hash);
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
    let bond = prepared_nomination(chain, seed, principal);
    let transfer = Transfer::asset_quantity(
        AssetId::new(fee_asset(), account(seed)),
        quantity_from_minor_units_u128(u128::from(payment), 2).unwrap(),
        account(NOMINATIONS[1].0),
    );
    let signed = builder
        .with_instructions([InstructionBox::from(bond), transfer.into()])
        .with_metadata(metadata)
        .sign(key_pair(seed).private_key());
    (signed, assessment)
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
    let mut chain = paid_chain();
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
