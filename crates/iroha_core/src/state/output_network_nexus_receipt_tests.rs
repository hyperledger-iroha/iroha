//! Native executed charges retained in their exact consensus result leaves.
//! Component execution is real; these tests grant no finality or release authority.

use super::*;
use iroha_data_model::{
    asset::{AssetDefinitionId, AssetId},
    block::consensus::NexusFeeSettlementV1,
    nexus::FeeDebitSource,
    transaction::{FeeChargeKind, FeeChargeLimit},
};
use iroha_primitives::numeric::Quantity;

fn priced(row_bytes: u64, callback_bytes: Option<usize>) -> (State, AssetDefinitionId) {
    let asset = AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap();
    (
        fixture_with_fee_asset(row_bytes, callback_bytes, Some(asset.clone())),
        asset,
    )
}
fn payment(asset: &AssetDefinitionId) -> FeePaymentIntent {
    FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            asset.clone(),
            Quantity::from(1_u32),
        )],
        None,
    )
}
fn balance(block: &StateBlock<'_>, asset: &AssetDefinitionId) -> Quantity {
    block
        .world
        .assets()
        .get(&AssetId::of(asset.clone(), ALICE_ID.clone()))
        .map_or_else(Quantity::zero, |value| value.0.clone())
}

#[test]
fn success_and_business_rejection_publish_only_their_actual_charge_once() {
    let _guard = crate::status::operator_status_test_guard();
    for reject in [false, true] {
        let (state, asset) = priced(65_536, None);
        let body = if reject {
            vec![Unregister::trigger("missing_fee_receipt_trigger".parse().unwrap()).into()]
        } else {
            vec![Log::new(Level::INFO, "actual paid receipt".to_owned()).into()]
        };
        let source = carrier(&state, vec![input(&state, body, payment(&asset), false)]);
        let original = source.network_entrypoint_at(0).unwrap();
        let (mut block, _recording) = recorded_network_block(&state, &source);
        execute(&mut block, &source).unwrap();
        let result = &network_row(&block, 0).result;
        assert_eq!(result.is_err(), reject);
        let receipt = result
            .nexus_fee_receipt()
            .expect("actual charge in exact result");
        receipt.validate_for_network_input(original, 2).unwrap();
        assert_eq!(receipt.fee_amount, Quantity::from(1_u32));
        assert_eq!(receipt.fee_asset_id, asset);
        assert_eq!(
            receipt.debit_source,
            FeeDebitSource::Account(ALICE_ID.clone())
        );
        assert_eq!(receipt.settlement, NexusFeeSettlementV1::Burn);
        assert_eq!(
            receipt.dataspace_id,
            iroha_model_base::topology::DataSpaceId::UNIVERSAL
        );
        assert_eq!(receipt.lane_id, iroha_model_base::topology::LaneId::SINGLE);
        assert_eq!(balance(&block, &asset), Quantity::from(9_u32));
        assert_eq!(
            block
                .world
                .asset_definition(&asset)
                .unwrap()
                .total_quantity(),
            &Quantity::from(9_u32)
        );
        assert!(execute(&mut block, &source).is_err());
        assert_eq!(balance(&block, &asset), Quantity::from(9_u32));
    }
}

#[test]
fn healthy_output_overflow_discards_the_unpaid_receipt_and_actual_burn() {
    let _guard = crate::status::operator_status_test_guard();
    let (state, asset) = priced(16_384, Some(32_768));
    let source = carrier(
        &state,
        vec![input(
            &state,
            vec![ExecuteTrigger::new("network_callback".parse().unwrap()).into()],
            payment(&asset),
            false,
        )],
    );
    let (mut block, _recording) = recorded_network_block(&state, &source);
    execute(&mut block, &source).unwrap();
    assert!(retained(&block).rows[0].is_output_limit_rejection());
    assert!(network_row(&block, 0).result.nexus_fee_receipt().is_none());
    assert_eq!(balance(&block, &asset), Quantity::from(10_u32));
    assert_eq!(
        block
            .world
            .asset_definition(&asset)
            .unwrap()
            .total_quantity(),
        &Quantity::from(10_u32)
    );
}

#[test]
fn failed_charge_has_no_fee_receipt_or_balance_supply_effect() {
    let _guard = crate::status::operator_status_test_guard();
    let (state, asset) = priced(65_536, None);
    // Sign a valid nonzero cap, then reject it against the actual configured fee.
    {
        let mut fees = state
            .world
            .parameters
            .view()
            .get()
            .root_fees()
            .expect("explicit fixture root fee policy")
            .clone();
        fees.base_fee = Quantity::from(2_u32);
        {
            let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world)
                .expect("fund original parameter Cell acquisition");
            crate::state::set_parameter_cell_for_testing(
                &mut parameters,
                iroha_data_model::parameter::Parameter::Custom(
                    fees.clone()
                        .into_custom_parameter()
                        .expect("explicit fixture policy"),
                ),
                state.world.sccp_committee_generations.allocation_budget(),
            )
            .expect("valid fixture monetary projection");
            parameters.commit();
        }
    }
    let source = carrier(
        &state,
        vec![input(
            &state,
            vec![Log::new(Level::INFO, "unfunded signed limit".to_owned()).into()],
            FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    asset.clone(),
                    Quantity::from(1_u32),
                )],
                None,
            ),
            false,
        )],
    );
    let (mut block, _recording) = recorded_network_block(&state, &source);
    execute(&mut block, &source).unwrap();
    assert!(network_row(&block, 0).result.is_err());
    assert!(network_row(&block, 0).result.nexus_fee_receipt().is_none());
    assert_eq!(balance(&block, &asset), Quantity::from(10_u32));
    assert_eq!(
        block
            .world
            .asset_definition(&asset)
            .unwrap()
            .total_quantity(),
        &Quantity::from(10_u32)
    );
}

#[test]
fn repeated_paid_transfers_match_metered_execution_across_rollback_and_exhaustion() {
    use iroha_data_model::isi::Transfer;
    use iroha_test_samples::BOB_ID;
    use norito::codec::Encode as _;

    let _guard = crate::status::operator_status_test_guard();
    let (state, asset) = priced(65_536, None);
    let payer = AssetId::of(asset.clone(), ALICE_ID.clone());
    let recipient = AssetId::of(asset.clone(), BOB_ID.clone());
    let inputs = (1..=12)
        .map(|nonce| {
            let mut tx =
                TransactionBuilder::new(state.network_id, ALICE_ID.clone(), payment(&asset));
            tx.set_creation_time(output_fixture_input_time(&state));
            tx.set_nonce(NonZeroU32::new(nonce).unwrap());
            let transfer = |amount: u128| {
                InstructionBox::from(Transfer::asset_quantity(
                    payer.clone(),
                    Quantity::from(amount),
                    BOB_ID.clone(),
                ))
            };
            let body = match nonce {
                2 => vec![
                    transfer(1),
                    Unregister::trigger("rollback_after_credit".parse().unwrap()).into(),
                ],
                3 => vec![transfer(1_u128 << 127)],
                4 => vec![Log::new(Level::INFO, "interleaved".to_owned()).into()],
                _ => vec![transfer(1)],
            };
            TransactionEntrypoint::External(
                tx.with_instructions(body).sign(ALICE_KEYPAIR.private_key()),
            )
        })
        .collect();
    let source = carrier(&state, inputs);
    let replay = || {
        let (mut block, _recording) = recorded_network_block(&state, &source);
        execute(&mut block, &source).unwrap();
        let mut charged = 0;
        for index in 0..12 {
            let result = &network_row(&block, index).result;
            if let Some(receipt) = result.nexus_fee_receipt() {
                receipt
                    .validate_for_network_input(source.network_entrypoint_at(index).unwrap(), 2)
                    .unwrap();
                charged += 1;
            }
        }
        assert!(charged > 0 && charged < 12);
        assert!(!network_row(&block, 0).result.is_err());
        assert!(network_row(&block, 1).result.is_err());
        assert!(network_row(&block, 2).result.is_err());
        assert!(!network_row(&block, 3).result.is_err());
        assert!(network_row(&block, 11).result.is_err());
        (
            retained(&block)
                .rows
                .iter()
                .map(|row| row.encode())
                .collect::<Vec<_>>(),
            exec_witness::snapshot_exec_witness(),
            balance(&block, &asset),
            block.world.assets().get(&recipient).unwrap().0.clone(),
            block
                .world
                .asset_definition(&asset)
                .unwrap()
                .total_quantity()
                .clone(),
        )
    };
    // An active decoder meter excludes all optional unmetered projections.
    // Both executions start from the same authenticated World and signed carrier.
    let scalar = norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
        replay,
    );
    assert_eq!(replay(), scalar);
}

#[test]
fn ordered_paid_windows_match_scalar_receipts_witness_and_supply_through_exhaustion() {
    use crate::state::fastpq_quantity_capture::ordered::HITS;
    use iroha_data_model::isi::Transfer;
    use iroha_test_samples::BOB_ID;
    use norito::codec::Encode as _;

    let _guard = crate::status::operator_status_test_guard();
    let (state, asset) = priced(65_536, None);
    let payer = AssetId::of(asset.clone(), ALICE_ID.clone());
    let recipient = AssetId::of(asset.clone(), BOB_ID.clone());
    let source = carrier(
        &state,
        (1..=8)
            .map(|nonce| {
                let mut tx =
                    TransactionBuilder::new(state.network_id, ALICE_ID.clone(), payment(&asset));
                tx.set_creation_time(output_fixture_input_time(&state));
                tx.set_nonce(NonZeroU32::new(nonce).unwrap());
                TransactionEntrypoint::External(
                    tx.with_instructions([Transfer::asset_quantity(
                        payer.clone(),
                        Quantity::one(),
                        BOB_ID.clone(),
                    )])
                    .sign(ALICE_KEYPAIR.private_key()),
                )
            })
            .collect(),
    );
    let replay = || {
        HITS.set([0; 2]);
        let (mut block, _recording) = recorded_network_block(&state, &source);
        execute(&mut block, &source).unwrap();
        for index in 0..8 {
            let result = &network_row(&block, index).result;
            assert_eq!(result.is_err(), index >= 5);
            assert_eq!(result.nexus_fee_receipt().is_some(), index < 5);
        }
        assert_eq!(balance(&block, &asset), Quantity::zero());
        assert_eq!(
            block.world.assets().get(&recipient).unwrap().0,
            Quantity::from(5_u32)
        );
        assert_eq!(
            block
                .world
                .asset_definition(&asset)
                .unwrap()
                .total_quantity(),
            &Quantity::from(5_u32)
        );
        (
            retained(&block)
                .rows
                .iter()
                .map(|row| row.encode())
                .collect::<Vec<_>>(),
            exec_witness::snapshot_exec_witness(),
        )
    };
    let reference = norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
        replay,
    );
    assert_eq!(HITS.get(), [0; 2]);
    assert_eq!(replay(), reference);
    // Four applied inputs seed the plan. One more succeeds before the
    // shared principal and fee bucket is exhausted.
    assert_eq!(HITS.get(), [1, 1]);
}

#[test]
fn ordered_paid_windows_resume_from_actual_burns_across_parallel_and_window_boundaries() {
    use crate::state::fastpq_quantity_capture::ordered::WINDOW;
    // A complete lead window and its resumed scan run while the digest
    // worker owns the suffix. The charged rejection follows the join.
    assert_paid_window_replay(6 * WINDOW + 65, 128, 128 + 32, 128 + WINDOW);
}

#[test]
fn ordered_paid_windows_short_blocks_match_at_both_worker_boundaries() {
    // Exercise the last serial and first parallel envelope/digest sizes.
    // The log after the ready numeric prefix forces a fresh scan from a
    // real fee burn. A rejection at the end must keep its original receipt.
    for count in [62, 63, 64, 65, 127, 128] {
        let prefix = count / 2;
        assert_paid_window_replay(count, prefix, prefix + 3, count - 1);
    }
}

fn assert_paid_window_replay(count: usize, prefix: usize, log: usize, rejection: usize) {
    use crate::state::{
        fastpq_quantity_capture::ordered::HITS,
        output_capacity::producer::network::payment_run_probe::RUNS,
    };
    use iroha_data_model::isi::{Mint, Transfer};
    use iroha_test_samples::BOB_ID;
    use norito::codec::Encode as _;

    let _guard = crate::status::operator_status_test_guard();
    let (mut state, asset) = priced(65_536, None);
    state.edit_pipeline_for_testing(|pipeline| pipeline.workers = 3);
    assert_eq!(
        state
            .pipeline_parallelism()
            .pool()
            .unwrap()
            .current_num_threads(),
        3
    );
    let payer = AssetId::of(asset.clone(), ALICE_ID.clone());
    let recipient = AssetId::of(asset.clone(), BOB_ID.clone());
    // A charged log and a charged rejection each change the principal
    // bucket and supply without changing the recipient.
    let n = u32::try_from(count).unwrap();
    // The bootstrap source budget fits the earlier, smaller fixture.
    // Fund every original source and its ordinary mandatory reserve.
    {
        let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world).unwrap();
        let previous = parameters.get().block().fastpq_source();
        let profile = iroha_data_model::parameter::FastpqSourcePolicyV1::from_sizing(
            parameters.get().block().execution_output(),
            previous.intrinsic,
            previous.mandatory,
            n,
        )
        .unwrap();
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Block(BlockParameter::FastpqSource(profile)),
            state.world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap();
        parameters.commit();
    }
    {
        let (mut setup, _recording) = output_fixture_setup(&state);
        let mut tx = setup.transaction_for_callback_testing();
        Mint::asset_quantity(Quantity::from(2 * n - 10), payer.clone())
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
        tx.apply();
        setup.commit_world_overlay_for_testing().unwrap();
    }
    let source = carrier(
        &state,
        (0..count)
            .map(|index| {
                let mut tx =
                    TransactionBuilder::new(state.network_id, ALICE_ID.clone(), payment(&asset));
                tx.set_creation_time(output_fixture_input_time(&state));
                tx.set_nonce(NonZeroU32::new(u32::try_from(index + 1).unwrap()).unwrap());
                let instruction: InstructionBox = if index == log {
                    Log::new(Level::INFO, "interleaved payment window".to_owned()).into()
                } else if index == rejection {
                    Unregister::trigger("missing_ordered_trigger".parse().unwrap()).into()
                } else {
                    Transfer::asset_quantity(payer.clone(), Quantity::one(), BOB_ID.clone()).into()
                };
                TransactionEntrypoint::External(
                    tx.with_instructions([instruction])
                        .sign(ALICE_KEYPAIR.private_key()),
                )
            })
            .collect(),
    );
    // Real static-verification receipts let the unmetered execution recheck
    // every envelope on the pool. Two displaced receipts must still take the
    // signature verification path and agree with scalar execution without receipts.
    let mut receipts: Vec<_> = source
        .network_entrypoints()
        .map(|input| {
            let TransactionEntrypoint::External(tx) = input else {
                unreachable!()
            };
            crate::block::valid::VerifiedSignature::verify_for_test(tx)
        })
        .collect();
    receipts.swap(log, rejection);
    let replay = |checks| {
        HITS.set([0; 2]);
        RUNS.set(0);
        let (mut block, _recording) = recorded_network_block(&state, &source);
        block.retain_network_signatures(checks);
        execute(&mut block, &source).unwrap();
        for index in 0..count {
            let result = &network_row(&block, index).result;
            assert_eq!(result.is_err(), index == rejection, "input {index}");
            let receipt = result
                .nexus_fee_receipt()
                .expect("one actual burn per input");
            receipt
                .validate_for_network_input(source.network_entrypoint_at(index).unwrap(), 2)
                .unwrap();
            assert_eq!(receipt.fee_amount, Quantity::one());
            assert_eq!(receipt.settlement, NexusFeeSettlementV1::Burn);
        }
        assert_eq!(balance(&block, &asset), Quantity::from(2_u32));
        assert_eq!(
            block.world.assets().get(&recipient).unwrap().0,
            Quantity::from(n - 2)
        );
        assert_eq!(
            block
                .world
                .asset_definition(&asset)
                .unwrap()
                .total_quantity(),
            &Quantity::from(n)
        );
        (
            retained(&block)
                .rows
                .iter()
                .map(|row| row.encode())
                .collect::<Vec<_>>(),
            exec_witness::snapshot_exec_witness(),
            block.world.external_event_buf.clone(),
        )
    };
    let scalar = norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
        || replay(Vec::new()),
    );
    assert_eq!(HITS.get(), [0; 2]);
    let parallel = replay(receipts);
    // Each payment after the prefix uses a prepared step or belongs to a run.
    let runs = RUNS.get();
    assert_eq!(HITS.get().map(|hits| hits + runs), [count - prefix - 2; 2]);
    assert_eq!(parallel.0.len(), scalar.0.len());
    for (index, (actual, expected)) in parallel.0.iter().zip(&scalar.0).enumerate() {
        assert_eq!(actual, expected, "output {index}");
    }
    assert_eq!(parallel.1, scalar.1);
    assert_eq!(parallel.2, scalar.2);
}

#[path = "output_payment_run_tests.rs"]
mod payment_runs;
