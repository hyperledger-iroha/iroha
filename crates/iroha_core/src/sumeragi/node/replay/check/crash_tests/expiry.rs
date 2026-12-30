//! A paid settlement crosses the expiry of an independently registered Prepare.
//! No private spend or abort is authorized by expiry. A crash leaves only those
//! effects whose certified block reached the durable store.

use super::{
    CapturedStateSnapshot, ReplayCheckOutcome, ReplayCheckReport, ReplayCheckStart, Signers,
    assert_same_state, check_replay, complete, crash_image, index, inputs, restored_destination,
    run,
};
use crate::{
    private_settlement::global_state::tests::prepared_world_expiring_at,
    state::{State, StateReadOnlyWithTransactions as _, WorldReadOnly as _},
    sumeragi::{
        certified_chain::CertifiedChain,
        node::replay::tests::chain_with_seeds,
        test_chain::native_payment::{
            PaymentKind, asset, fee_asset, payment_config, recipient, signed_payment,
        },
    },
};
use iroha_data_model::{
    asset::AssetId,
    block::consensus::NexusFeeSettlementV1,
    isi::{SettlementDetails, SettlementId},
    nexus::FeeDebitSource,
};
use mv::storage::StorageReadOnly as _;
use std::sync::Arc;

const SNAPSHOT: u64 = 10;
const DEADLINE: u64 = SNAPSHOT + 1;
const RELEASE: u64 = DEADLINE + 1;
const FUNDING: u32 = 20;
const REFERENCE: &str = "expiry_payment";

fn block_time(height: u64) -> u64 {
    10_000 + 100 * height
}

/// Recover the exact original H12 carrier after reclaiming local capacity.
/// The first five cooperative steps cover the H10 snapshot's entire prefix.
fn reauthenticate_after_expiry(
    state: &State,
    expected: &iroha_data_model::block::SharedSignedBlock,
) {
    use crate::{execution_attempt::ExecutionAttemptError, state::FinalizedEventReadError};
    use iroha_allocation::AllocationRefusal;
    use std::task::{Context, Waker};

    let pool = state.ivm_execution_budget();
    let baseline = pool.reserved_bytes();
    let mut waiter = crate::unit_test_support::release_registration(&pool);
    let mut read = state
        .begin_finalized_execution_carrier_read(index(RELEASE))
        .unwrap();
    for _ in 0..SNAPSHOT / 2 {
        assert!(read.advance().unwrap().is_none());
    }
    let prefix = pool.reserved_bytes();
    let held = pool.try_reserve_bytes(pool.limit_bytes() - prefix).unwrap();
    let Err(FinalizedEventReadError::Execution(ExecutionAttemptError::Deferred(reason))) =
        read.advance()
    else {
        panic!("an exhausted reader cannot authenticate the final two blocks");
    };
    let Some(AllocationRefusal::Capacity { release, .. }) = reason.allocation_refusal() else {
        panic!("the recovered State must retain the original capacity wait");
    };
    let mut cx = Context::from_waker(Waker::noop());
    assert!(waiter.poll_wait(release, &mut cx).is_pending());
    drop(held);
    assert!(waiter.poll_wait(release, &mut cx).is_ready());
    assert_eq!(pool.reserved_bytes(), prefix);
    drop(waiter);

    let carrier = read
        .advance()
        .unwrap()
        .expect("H11 and H12 finish without rereading the snapshot prefix");
    assert!(carrier.block().belongs_to(&pool));
    // Both stores belong to this same peer, including its exact certificate.
    assert_eq!(
        carrier.block().encode_wire().unwrap(),
        expected.encode_wire().unwrap()
    );
    drop(read);
    assert!(pool.reserved_bytes() > baseline);
    drop(carrier);
    assert_eq!(pool.reserved_bytes(), baseline);
}

#[test]
fn keyed_paid_settlement_retries_and_releases_expired_reservations_once() {
    run(|| {
        let mut world = prepared_world_expiring_at(DEADLINE);
        let (bundle, locks) = {
            let owners = world.private_settlement_lock_counts.view();
            assert_eq!(owners.len(), 1);
            let (&id, &count) = owners.first_key_value().unwrap();
            assert!(count > 1);
            (id, count)
        };
        crate::runtime::keyed_state::install_for_test(&mut world);
        let mut config = payment_config(world, PaymentKind::Applied, FUNDING, FUNDING);
        config.clock_bootstrap_in_genesis = true;
        let signer = config.genesis_key.clone();
        let (mut chain, mut seeds) = chain_with_seeds(config, 1);
        let seed = seeds.pop().unwrap();
        let payer = chain.genesis_account().clone();
        let source = AssetId::of(asset("cash"), payer.clone());
        let destination = AssetId::of(asset("cash"), recipient());
        let fees = AssetId::of(fee_asset(), payer.clone());
        let sink = AssetId::of(fee_asset(), recipient());
        let id = SettlementId::new(payer.clone(), REFERENCE.parse().unwrap());

        // Each height has a distinct signed, funded instruction. The H11 successor
        // authenticates this H10 cut. Registration remains live through H11 itself.
        let advance = |chain: &mut crate::sumeragi::test_chain::CertifiedTestChain, height| {
            let work = signed_payment(
                chain,
                &signer,
                &format!("expiry_control_{height}"),
                block_time(height) - 1,
                0,
                PaymentKind::Applied,
            );
            assert_eq!(chain.commit_at(block_time(height), vec![work]), [true]);
        };
        for height in 2..=SNAPSHOT {
            advance(&mut chain, height);
        }
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        advance(&mut chain, DEADLINE);
        let state = Arc::clone(chain.state());
        let kura = Arc::clone(chain.kura());
        let payment = signed_payment(
            &chain,
            &signer,
            REFERENCE,
            block_time(RELEASE) - 1,
            0,
            PaymentKind::Applied,
        );
        let entrypoint = payment.hash_as_entrypoint();

        let inspect = |state: &State, height: u64| {
            let view = state.view();
            let world = view.world();
            let paid = height == RELEASE;
            let count = u32::try_from(height - 1).unwrap();
            assert_eq!(state.committed_height(), index(height).get());
            assert_eq!(view.has_entrypoint(entrypoint), paid);
            assert_eq!(
                world.settlement_receipts.len(),
                usize::try_from(count).unwrap()
            );
            assert_eq!(world.settlement_receipts.get(&id).is_some(), paid);
            let balance = |key: &AssetId| world.assets().get(key).unwrap().as_ref().clone();
            assert_eq!(balance(&source), (FUNDING - count).into());
            assert_eq!(balance(&destination), count.into());
            assert_eq!(balance(&fees), (FUNDING - count).into());
            assert!(world.assets().get(&sink).is_none());
            assert_eq!(
                world
                    .asset_definition(&asset("cash"))
                    .unwrap()
                    .total_quantity(),
                &FUNDING.into()
            );
            assert_eq!(
                world
                    .asset_definition(&fee_asset())
                    .unwrap()
                    .total_quantity(),
                &(FUNDING - count).into()
            );
            if paid {
                assert_eq!(world.private_settlement_lock_counts.len(), 0);
                assert_eq!(world.private_settlement_lock_expiries.len(), 0);
                assert_eq!(world.private_settlement_staged_locks.len(), 0);
            } else {
                assert_eq!(world.private_settlement_lock_counts.len(), 1);
                assert_eq!(
                    world.private_settlement_lock_counts.get(&bundle),
                    Some(&locks)
                );
                assert_eq!(world.private_settlement_lock_expiries.len(), 1);
                assert_eq!(
                    world
                        .private_settlement_lock_expiries
                        .get(&(DEADLINE, bundle)),
                    Some(&())
                );
                assert_eq!(world.private_settlement_staged_locks.len(), locks);
            }
            assert_eq!(world.private_settlement_receipts.len(), 0);
            assert_eq!(world.private_settlement_aborts.len(), 0);
            assert_eq!(world.private_settlement_nullifiers.len(), 0);
            assert_eq!(world.private_settlement_outputs.len(), 0);
            assert_eq!(world.private_settlement_recipient_index.len(), 0);
            let heads = world
                .private_settlement_pools
                .iter()
                .map(|(key, pool)| (*key, pool.clone()))
                .collect::<Vec<_>>();
            let roots = world
                .private_settlement_roots
                .iter()
                .map(|(key, _)| *key)
                .collect::<Vec<_>>();
            assert_eq!(heads.len(), 2);
            assert_eq!(roots.len(), 2);
            (heads, roots)
        };
        let original = inspect(&state, DEADLINE);
        let parent = complete(&state);
        let proposal = chain.proposal(Some(block_time(RELEASE)), vec![payment]);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        let executed_id = id.clone();
        let executed_receipt = pending
            .inspect(move |executed| {
                let world = &executed.state.world;
                assert_eq!(world.private_settlement_staged_locks.len(), 0);
                assert_eq!(world.private_settlement_lock_counts.len(), 0);
                assert_eq!(world.private_settlement_lock_expiries.len(), 0);
                world.settlement_receipts.get(&executed_id).unwrap().clone()
            })
            .expect("the original worker retains the executed overlay");
        pending.prepare(Signers::Quorum).unwrap();

        // A local storage refusal cannot publish either side of this transition.
        kura.fail_next_store_for_tests();
        assert!(pending.append_prepared().is_err());
        assert_eq!(
            kura.exact_durable_blocks_count().unwrap(),
            index(DEADLINE).get()
        );
        assert_eq!(inspect(&state, DEADLINE), original);
        let refused = crash_image(&kura, &seed);
        // The immutable publication overlay becomes inspectable only after
        // the exact append retry and State event preparation, before visibility.
        pending
            .prepare_publication_for_inspection(Signers::Quorum)
            .expect("retry the same certified owner and defer publication");
        let prepared_id = id.clone();
        let receipt = pending
            .inspect_prepared(move |prepared| {
                let world = &prepared.state.world;
                assert_eq!(world.private_settlement_staged_locks.len(), 0);
                assert_eq!(world.private_settlement_lock_counts.len(), 0);
                assert_eq!(world.private_settlement_lock_expiries.len(), 0);
                world.settlement_receipts.get(&prepared_id).unwrap().clone()
            })
            .expect("the worker retains the certified publication overlay");
        assert_eq!(receipt, executed_receipt);
        assert_eq!(
            kura.exact_durable_blocks_count().unwrap(),
            index(RELEASE).get()
        );
        assert_eq!(inspect(&state, DEADLINE), original);
        let appended = crash_image(&kura, &seed);
        let committed = pending.publish(Signers::Quorum).unwrap();
        let again = pending.publish(Signers::Quorum).unwrap();
        assert_eq!(again.block_hash(), committed.block_hash());
        assert_eq!(again.result(), committed.result());
        drop(pending);
        assert_eq!(inspect(&state, RELEASE), original);
        assert_eq!(receipt.authority, payer);
        assert_eq!(receipt.block_height, RELEASE);
        assert_eq!(receipt.block_hash, committed.block_hash());
        assert_eq!(receipt.executed_at_ms, block_time(RELEASE));
        assert!(matches!(receipt.details, SettlementDetails::Atomic(_)));
        let mut movements = receipt.details.movements();
        let movement = movements.next().unwrap();
        assert_eq!(movement.source, source);
        assert_eq!(movement.destination, destination);
        assert_eq!(movement.quantity, 1_u32.into());
        assert!(movements.next().is_none());
        assert_eq!(
            state.view().world().settlement_receipts.get(&id),
            Some(&receipt)
        );
        let published = complete(&state);
        drop((state, chain));

        let recover = |image: &Arc<crate::kura::Kura>, height| {
            let recovered = restored_destination(&seed, snapshot.as_json(), image);
            let report =
                check_replay(inputs(&seed, Arc::clone(&recovered)), &mut |_, _| {}).unwrap();
            assert_eq!(
                report,
                ReplayCheckReport {
                    start: ReplayCheckStart::Snapshot(SNAPSHOT),
                    replayed_to: height,
                    outcome: ReplayCheckOutcome::Matched,
                }
            );
            assert_eq!(inspect(&recovered, height), original);
            let expected = if height == DEADLINE {
                &parent
            } else {
                &published
            };
            let restored = complete(&recovered);
            assert_eq!(restored.0, expected.0);
            assert_same_state(&restored.1, &expected.1, "paid expiry crash cut");
            recovered
        };

        // A crash after the refused append restores the live H11 registration.
        // Catch up with the exact certified H12, without a replacement payment.
        drop(recover(&refused, DEADLINE));
        let synced = crash_image(&refused, &seed);
        synced.store_block(committed.block().clone()).unwrap();
        for image in [&synced, &appended] {
            // Pin before restore so reclamation of earlier World generations
            // cannot hide a leaked reader charge or wake its waiter.
            let _retirement = crossbeam_epoch::pin();
            let recovered = recover(image, RELEASE);
            reauthenticate_after_expiry(&recovered, committed.block());
            assert_eq!(inspect(&recovered, RELEASE), original);
            let view = recovered.view();
            assert_eq!(view.world().settlement_receipts.get(&id), Some(&receipt));
            let proof = CertifiedChain::new(&view)
                .unwrap()
                .authenticated_execution(RELEASE)
                .unwrap();
            let block = proof.committed();
            assert_eq!(block.block_hash(), committed.block_hash());
            assert_eq!(block.result(), committed.result());
            let body = block.block();
            assert_eq!(body.network_entrypoint_count(), 1);
            let input = body.network_entrypoint_at(0).unwrap();
            assert_eq!(input.hash(), entrypoint);
            let anchor = block.entry_anchor(&entrypoint).unwrap();
            assert!(
                body.network_execution_proof(&entrypoint)
                    .unwrap()
                    .verify(&anchor)
            );
            let (_, output) = body.network_execution_output_at(0).unwrap();
            assert!(output.result().is_ok());
            let fee = output
                .result()
                .nexus_fee_receipt()
                .expect("signed one-unit fee");
            fee.validate_for_network_input(input, RELEASE).unwrap();
            assert_eq!(fee.debit_source, FeeDebitSource::Account(payer.clone()));
            assert_eq!(fee.fee_asset_id, fee_asset());
            assert_eq!(fee.fee_amount, 1_u32.into());
            assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
        }
    });
}
