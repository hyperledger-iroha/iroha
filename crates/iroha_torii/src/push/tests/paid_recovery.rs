//! Follow the same signed fees, principal, delivery jobs and cursor through restart.

// Share the existing test-only driver, journal reader and exact-quorum fixture.
#[path = "../../../../iroha_core/tests/sumeragi_driver_replay/joined.rs"]
mod joined;
#[path = "../../../../iroha_core/tests/sumeragi_driver_replay/publication.rs"]
mod publication;

use super::*;
use iroha_core::{
    state::{StateReadOnlyWithTransactions as _, World, WorldReadOnly as _},
    sumeragi::test_chain::{
        CertifiedTestChain, Signers,
        native_payment::{PaymentKind, asset, fee_asset, payment_config, recipient},
    },
};
use iroha_data_model::{
    asset::AssetId,
    isi::Transfer,
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
};
use mv::storage::StorageReadOnly as _;

fn funded_chain() -> (CertifiedTestChain, iroha_crypto::KeyPair) {
    let mut world = World::new();
    iroha_core::runtime::keyed_state::install_for_test(&mut world);
    let mut config = payment_config(world, PaymentKind::Applied, 10, 10);
    config.clock_bootstrap_in_genesis = true;
    let signer = config.genesis_key.clone();
    (CertifiedTestChain::start(config).unwrap(), signer)
}

fn transfer(
    chain: &CertifiedTestChain,
    signer: &iroha_crypto::KeyPair,
    created_ms: u64,
) -> SignedTransaction {
    let payer = chain.genesis_account().clone();
    let mut builder = TransactionBuilder::new(
        chain.network_id(),
        payer.clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fee_asset(),
                1_u32.into(),
            )],
            None,
        ),
    );
    builder.set_creation_time(Duration::from_millis(created_ms));
    builder
        .with_instructions([Transfer::asset_quantity(
            AssetId::of(asset("cash"), payer),
            1_u32,
            recipient(),
        )])
        .sign(signer.private_key())
}

fn check_funds(state: &State, payer: &AccountId, paid: u32) {
    check_payment_totals(state, payer, 10, paid);
}

fn check_payment_totals(state: &State, payer: &AccountId, funding: u32, paid: u32) {
    let view = state.view();
    let world = view.world();
    for (key, amount) in [
        (AssetId::of(asset("cash"), payer.clone()), funding - paid),
        (AssetId::of(asset("cash"), recipient()), paid),
        (AssetId::of(fee_asset(), payer.clone()), funding - paid),
    ] {
        assert_eq!(world.assets().get(&key).unwrap().as_ref(), &amount.into());
    }
    assert!(
        world
            .assets()
            .get(&AssetId::of(fee_asset(), recipient()))
            .is_none()
    );
    assert_eq!(
        world
            .asset_definition(&asset("cash"))
            .unwrap()
            .total_quantity(),
        &funding.into()
    );
    assert_eq!(
        world
            .asset_definition(&fee_asset())
            .unwrap()
            .total_quantity(),
        &(funding - paid).into()
    );
}

/// Authenticate a restarted, nonzero cursor under the fresh State's finite pool.
fn catch_up(bridge: &PushBridge, state: &State) {
    let mut read = PushReplayRead::new(state);
    for _ in 0..=state.committed_height() {
        match read.reconcile(bridge, PushReplayTarget::Authoritative) {
            Ok(()) => return,
            Err(PushReplayError::Continue) => {}
            other => panic!("unexpected paid replay result {other:?}"),
        }
    }
    panic!("bounded paid replay did not reach its fixed tip");
}

#[test]
fn parked_worker_retries_the_retained_frame_after_a_one_byte_refund() {
    let retirement = crossbeam_epoch::pin();
    let (mut chain, signer) = funded_chain();
    let temp = tempfile::tempdir().unwrap();
    let open = || PushBridge::new_in(test_bridge_config(), temp.path()).unwrap();
    let bridge = open();
    let initial = transfer(&chain, &signer, 10_099);
    assert_eq!(chain.commit_at(10_100, vec![initial]), [true]);
    catch_up(&bridge, chain.state());
    let mut request = register_request("paid-recipient");
    request.account_id = recipient().to_string();
    bridge.register_device(request).unwrap();
    let payment = transfer(&chain, &signer, 10_199);
    assert_eq!(chain.commit_at(10_200, vec![payment]), [true]);
    let blocker = bridge
        .applied_block_cursor_path()
        .with_extension("json.tmp");
    fs::create_dir(&blocker).unwrap();
    let mut read = PushReplayRead::new(chain.state());
    assert!(matches!(
        read.reconcile(&bridge, PushReplayTarget::Authoritative),
        Err(PushReplayError::Fatal(PushError::Storage(_)))
    ));
    fs::remove_dir(blocker).unwrap();
    drop(read);
    drop(bridge);
    let probe = || parked_worker::verify_parked_push_worker(Arc::clone(chain.state()), temp.path());
    probe().unwrap();
    let recovered = open();
    assert_eq!(recovered.applied_block_cursor.lock().height, 2);
    assert_eq!(recovered.mutation_guard.lock().len(), 1);
    catch_up(&recovered, chain.state());
    assert_eq!(recovered.applied_block_cursor.lock().height, 3);
    assert!(recovered.mutation_guard.lock().is_empty());
    assert_eq!(recovered.queue.len(), 1);
    assert!(probe().is_err(), "published job is not a parked successor");
    check_funds(chain.state(), chain.genesis_account(), 2);
    retirement.flush();
}

#[tokio::test]
async fn paid_push_keeps_the_original_across_queue_drain_and_cursor_loss() {
    // The two full-pool cuts must include every generation published by this fixture.
    let retirement = crossbeam_epoch::pin();
    let (mut chain, signer) = funded_chain();
    let payer = chain.genesis_account().clone();
    let state = Arc::clone(chain.state());
    let temp = tempfile::tempdir().unwrap();
    let dispatcher = Arc::new(MockDispatcher::new(Vec::new()));
    let open = || {
        PushBridge::with_dispatcher_and_limits_in(
            test_bridge_config(),
            dispatcher.clone(),
            test_storage_limits(1, 1),
            temp.path(),
        )
        .unwrap()
    };
    let bridge = open();
    let initial = transfer(&chain, &signer, 10_099);
    assert_eq!(chain.commit_at(10_100, vec![initial]), [true]);
    catch_up(&bridge, &state);
    assert_eq!(bridge.queued_count(), 0);
    let mut request = register_request("paid-recipient");
    request.account_id = recipient().to_string();
    bridge.register_device(request).unwrap();

    let first = transfer(&chain, &signer, 10_199);
    let first_id = first.hash_as_entrypoint();
    assert_eq!(chain.commit_at(10_200, vec![first]), [true]);
    catch_up(&bridge, &state);
    let cursor = bridge.applied_block_cursor.lock().clone();
    assert_eq!(cursor.height, 3);
    assert_eq!(bridge.queued_count(), 1);
    assert_eq!(
        bridge.queue.iter().next().unwrap().payload.tx_hash,
        first_id.to_string()
    );

    // Pause after append but before State publication. Kura height alone cannot
    // cause either a balance change or a delivery.
    let last = transfer(&chain, &signer, 10_299);
    let id = last.hash_as_entrypoint();
    let proposal = chain.proposal(Some(10_300), vec![last]);
    let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
    pending.prepare(Signers::Quorum).unwrap();
    pending.append_prepared().unwrap();
    assert_eq!(state.exact_durable_block_count().unwrap(), 4);
    assert_eq!(state.committed_height(), 3);
    assert!(!state.view().has_entrypoint(id));
    check_funds(&state, &payer, 2);
    catch_up(&bridge, &state);
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    let committed = pending.publish(Signers::Quorum).unwrap();
    let again = pending.publish(Signers::Quorum).unwrap();
    assert_eq!(committed.block_hash(), again.block_hash());
    assert_eq!(committed.result(), again.result());
    drop(pending);
    assert!(state.view().has_entrypoint(id));
    check_funds(&state, &payer, 3);

    // The payment is already final. Its first delivery attempt cannot acquire
    // the frame, and its second cannot insert the job into the full queue.
    let pool = state.ivm_execution_budget();
    let mut read = PushReplayRead::new(&state);
    let hold = || {
        pool.try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
            .unwrap()
    };
    let held = hold();
    assert!(matches!(
        read.reconcile(&bridge, PushReplayTarget::Authoritative),
        Err(PushReplayError::Deferred(reason))
            if matches!(reason.allocation_refusal(), Some(AllocationRefusal::Capacity { .. }))
    ));
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    drop(held);
    assert!(matches!(
        read.reconcile(&bridge, PushReplayTarget::Authoritative),
        Err(PushReplayError::Continue)
    ));
    assert!(matches!(
        read.reconcile(&bridge, PushReplayTarget::Authoritative),
        Err(PushReplayError::Backpressure {
            height: 4,
            queued: 1,
            required: 1,
            maximum: 1
        })
    ));
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.queued_count(), 0);
    assert_eq!(dispatcher.calls.lock().unwrap().len(), 1);

    // Only the cursor write fails. The original authenticated carrier must
    // reach job persistence even with no spare capacity for a second read.
    let tmp = bridge
        .applied_block_cursor_path()
        .with_extension("json.tmp");
    fs::create_dir(&tmp).unwrap();
    let held = hold();
    let result = read.reconcile(&bridge, PushReplayTarget::Authoritative);
    drop(held);
    drop(retirement);
    if !matches!(result, Err(PushReplayError::Fatal(PushError::Storage(_)))) {
        panic!("a drained push queue must reuse its authenticated paid carrier");
    }
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 1);
    let key = bridge
        .mutation_guard
        .lock()
        .first_key_value()
        .unwrap()
        .0
        .clone();
    assert!(bridge.job_path(&key).is_file());
    drop(read);
    drop(bridge);
    fs::remove_dir(tmp).unwrap();

    // A new executor, State, allocation pool and bridge must authenticate the
    // original certified suffix and deduplicate the already durable job.
    let (mut restarted, _) = funded_chain();
    restarted.replay_from(&chain).unwrap();
    let restored = restarted.state();
    assert_eq!(restarted.committed(4).block_hash(), committed.block_hash());
    assert_eq!(restarted.committed(4).result(), committed.result());
    assert!(restored.view().has_entrypoint(id));
    let bridge = open();
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert!(bridge.mutation_guard.lock().contains_key(&key));
    catch_up(&bridge, restored);
    assert_eq!(bridge.applied_block_cursor.lock().height, 4);
    assert_eq!(
        bridge.applied_block_cursor.lock().block_hash,
        Some(committed.block_hash())
    );
    assert_eq!(bridge.queued_count(), 1);
    assert!(bridge.queue.contains_key(&key));
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.queued_count(), 0);
    drop(bridge);
    let bridge = open();
    catch_up(&bridge, restored);
    assert_eq!(bridge.queued_count(), 0);
    let calls = dispatcher.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    for (delivery, height, expected) in [(&calls[0], 3, first_id), (&calls[1], 4, id)] {
        assert_eq!(delivery.payload.block_height, height);
        assert_eq!(delivery.payload.tx_hash, expected.to_string());
        assert_eq!(delivery.payload.account_id, recipient().to_string());
        assert_eq!(delivery.payload.direction, "incoming");
        assert_eq!(delivery.payload.activity_kind, "Transfer");
    }
    check_funds(restored, &payer, 3);
}

#[test]
fn queued_carrier_rechecks_the_requested_height_and_current_publication() {
    let _retirement = crossbeam_epoch::pin();
    let chain = native_push_chain(false);
    let state = chain.state();
    let other_hash = chain.committed(1).block_hash();
    let pool = state.ivm_execution_budget();
    let baseline = pool.reserved_bytes();
    let mut operation = PushReplayRead::new(state);
    let block = operation.block(2).unwrap();
    let authenticated = block.hash();
    operation.awaiting_queue = Some(block);
    let charged = pool.reserved_bytes();
    assert!(charged > baseline);
    let refused = |result| {
        assert!(matches!(
            result,
            Err(PushReplayError::Fatal(PushError::Storage(reason)))
                if reason == "push replay's queued carrier binding changed"
        ));
    };
    refused(operation.block(1));
    assert_eq!(pool.reserved_bytes(), charged);
    assert_eq!(
        operation.awaiting_queue.as_ref().unwrap().hash(),
        authenticated
    );

    // Substitute only the published hash of the target. The cursor and
    // retained charge still refer to their own originals.
    let mut replacement = state.block_hashes.block_and_revert();
    replacement.push_for_tests(other_hash);
    replacement.commit_for_tests();
    assert_eq!(state.committed_height(), 2);
    refused(operation.block(2));
    assert_eq!(pool.reserved_bytes(), charged);
    assert_eq!(
        operation.awaiting_queue.as_ref().unwrap().hash(),
        authenticated
    );
    drop(operation);
    assert_eq!(pool.reserved_bytes(), baseline);
}

/// A direct native settlement has two public endpoints. Neither a torn job
/// write nor a failed cursor publication can turn its retry into a second payment.
#[tokio::test]
async fn applied_atomic_payment_replays_torn_jobs_before_the_cursor() {
    use iroha_data_model::isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettleAtomic,
        SettlementId,
    };

    let (mut chain, signer) = funded_chain();
    let payer = chain.genesis_account().clone();
    let temp = tempfile::tempdir().unwrap();
    let dispatcher = Arc::new(MockDispatcher::new(Vec::new()));
    let open = || {
        PushBridge::with_dispatcher_and_limits_in(
            test_bridge_config(),
            dispatcher.clone(),
            test_storage_limits(2, 2),
            temp.path(),
        )
    };
    let bridge = open().unwrap();
    let bootstrap = transfer(&chain, &signer, 10_099);
    assert_eq!(chain.commit_at(10_100, vec![bootstrap]), [true]);
    catch_up(&bridge, chain.state());
    let cursor = bridge.applied_block_cursor.lock().clone();
    assert_eq!(cursor.height, 2);

    let (mut prefix, _) = funded_chain();
    prefix.replay_from(&chain).unwrap();
    assert_eq!(prefix.state().committed_height(), 2);
    assert_eq!(Some(prefix.committed(2).block_hash()), cursor.block_hash);

    let network = chain.network_id();
    let settlement_id = SettlementId::new(payer.clone(), "push_payment".parse().unwrap());
    let payment = SettleAtomic::new(
        network,
        settlement_id.clone(),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::of(asset("cash"), payer.clone()),
            recipient: recipient(),
            quantity: 1_u32.into(),
        }])
        .unwrap(),
        AtomicSettlementEscrows::empty(),
        std::num::NonZeroU64::new(101).unwrap(),
        Default::default(),
    );
    let sign = |created_ms| {
        let mut builder = TransactionBuilder::new(
            network,
            payer.clone(),
            FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    fee_asset(),
                    1_u32.into(),
                )],
                None,
            ),
        );
        builder.set_creation_time(Duration::from_millis(created_ms));
        builder
            .with_instructions([payment.clone()])
            .sign(signer.private_key())
    };
    let signed = sign(10_199);
    let id = signed.hash_as_entrypoint();
    let participants = [
        ("push-sender", payer.to_string(), "outgoing"),
        ("push-receiver", recipient().to_string(), "incoming"),
    ];
    let mut keys = Vec::new();
    for (token, account_id, direction) in &participants {
        let mut request = register_request(token);
        request.account_id = account_id.clone();
        bridge.register_device(request).unwrap();
        let payload = PushActivityPayload {
            account_id: account_id.clone(),
            activity_kind: "Transfer".to_owned(),
            tx_hash: id.to_string(),
            block_height: 3,
            instruction_index: 0,
            direction: (*direction).to_owned(),
        };
        keys.push(delivery_dedupe_key(
            &payload,
            &fingerprint(token.as_bytes()),
        ));
    }
    keys.sort();
    assert_eq!(chain.commit_at(10_200, vec![signed]), [true]);
    check_funds(chain.state(), &payer, 2);
    let receipt = |state: &State| {
        let view = state.view();
        let receipts = view.world().settlement_receipts();
        assert_eq!(receipts.len(), 1);
        receipts.get(&settlement_id).unwrap().clone()
    };
    assert!(!prefix.state().view().has_entrypoint(id));
    assert!(chain.state().view().has_entrypoint(id));
    let original = receipt(chain.state());
    assert_eq!(original.authority, payer);
    assert_eq!(original.block_height, 3);
    assert_eq!(original.block_hash, chain.committed(3).block_hash());
    assert_eq!(original.details.movements().count(), 1);

    // Ordered insertion writes the first job before the second writer fails.
    let first = bridge.job_path(&keys[0]);
    let second = bridge.job_path(&keys[1]);
    let job_tmp = second.with_extension("json.tmp");
    fs::create_dir_all(&job_tmp).unwrap();
    assert!(matches!(
        bridge.reconcile_to_authoritative_height(chain.state()),
        Err(PushReplayError::Fatal(PushError::Storage(_)))
    ));
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 1);
    bridge.dispatch_due_once().await;
    assert!(dispatcher.calls.lock().unwrap().is_empty());
    let first_bytes = fs::read(&first).unwrap();
    assert!(!second.exists());
    drop(bridge);
    fs::remove_dir(&job_tmp).unwrap();
    fs::write(&job_tmp, b"{").unwrap();
    // An incomplete final record is corruption. Only a writer temp is disposable.
    fs::write(&first, b"{").unwrap();
    assert!(matches!(open(), Err(PushError::Storage(_))));
    fs::write(&first, &first_bytes).unwrap();

    let (mut restarted, _) = funded_chain();
    restarted.replay_from(&chain).unwrap();
    let restored = restarted.state();
    assert_eq!(receipt(restored), original);
    assert_eq!(restarted.committed(3).result(), chain.committed(3).result());
    let bridge = open().unwrap();
    assert!(!job_tmp.exists());
    assert_eq!(bridge.queued_count(), 1);
    let cursor_tmp = bridge
        .applied_block_cursor_path()
        .with_extension("json.tmp");
    fs::create_dir(&cursor_tmp).unwrap();
    assert!(matches!(
        bridge.reconcile_to_authoritative_height(restored),
        Err(PushReplayError::Fatal(PushError::Storage(_)))
    ));
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 2);
    assert_eq!(fs::read(&first).unwrap(), first_bytes);
    bridge.dispatch_due_once().await;
    assert!(dispatcher.calls.lock().unwrap().is_empty());
    let second_bytes = fs::read(&second).unwrap();
    drop(bridge);
    fs::remove_dir(&cursor_tmp).unwrap();
    fs::write(&cursor_tmp, b"{").unwrap();

    let bridge = open().unwrap();
    assert!(!cursor_tmp.exists());
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    // The node may restore only H2 before publishing the certified H3
    // carrier again. Job files alone must not trigger provider calls.
    catch_up(&bridge, prefix.state());
    bridge.dispatch_due_once().await;
    assert!(dispatcher.calls.lock().unwrap().is_empty());
    assert_eq!(bridge.queued_count(), 2);
    assert_eq!(fs::read(&first).unwrap(), first_bytes);
    assert_eq!(fs::read(&second).unwrap(), second_bytes);

    // A well-formed record with a recomputed file key can still disagree
    // with the actual signed transaction. Refuse it without publishing H3.
    let mut wrong = bridge.mutation_guard.lock()[&keys[0]].clone();
    fs::remove_file(&first).unwrap();
    for height in [0, 4] {
        wrong.payload.block_height = height;
        wrong.dedupe_key = delivery_dedupe_key(&wrong.payload, &wrong.token_fingerprint);
        bridge.persist_job(&wrong).unwrap();
        assert!(
            matches!(open(), Err(PushError::Storage(message)) if message.contains("outside the applied prefix"))
        );
        fs::remove_file(bridge.job_path(&wrong.dedupe_key)).unwrap();
    }
    wrong.payload.block_height = 3;
    wrong.payload.instruction_index += 1;
    wrong.dedupe_key = delivery_dedupe_key(&wrong.payload, &wrong.token_fingerprint);
    bridge.persist_job(&wrong).unwrap();
    drop(bridge);
    let bridge = open().unwrap();
    assert!(matches!(
        bridge.reconcile_to_authoritative_height(restored),
        Err(PushReplayError::Fatal(PushError::Storage(message)))
            if message.contains("does not match applied block 3")
    ));
    bridge.dispatch_due_once().await;
    assert!(dispatcher.calls.lock().unwrap().is_empty());
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 2);
    fs::remove_file(bridge.job_path(&wrong.dedupe_key)).unwrap();
    fs::write(&first, &first_bytes).unwrap();
    drop(bridge);

    let bridge = open().unwrap();
    // A retry must not publish the cursor using an in-memory copy after the
    // durable record has changed or disappeared since startup.
    let mut changed = bridge.mutation_guard.lock()[&keys[0]].clone();
    changed.next_attempt_ms = u64::MAX;
    bridge.persist_job(&changed).unwrap();
    assert!(matches!(
        bridge.reconcile_to_authoritative_height(restored),
        Err(PushReplayError::Fatal(PushError::Storage(message)))
            if message.contains("changed during replay")
    ));
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    fs::write(&first, b"{").unwrap();
    assert!(matches!(
        bridge.reconcile_to_authoritative_height(restored),
        Err(PushReplayError::Fatal(PushError::Storage(_)))
    ));
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    bridge.dispatch_due_once().await;
    assert!(dispatcher.calls.lock().unwrap().is_empty());
    fs::remove_file(&first).unwrap();
    catch_up(&bridge, restored);
    assert_eq!(
        bridge.applied_block_cursor.lock().block_hash,
        Some(original.block_hash)
    );
    assert_eq!(fs::read(&first).unwrap(), first_bytes);
    assert_eq!(fs::read(&second).unwrap(), second_bytes);
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.queued_count(), 0);
    assert!(!first.exists() && !second.exists());
    check_funds(restored, &payer, 2);
    drop(bridge);

    // A separately signed retry of the same business intent is included but
    // rejected. Its output can never be a second public payment notification.
    let retry = sign(10_299);
    assert_ne!(retry.hash_as_entrypoint(), id);
    assert_eq!(chain.commit_at(10_300, vec![retry]), [false]);
    let bridge = open().unwrap();
    catch_up(&bridge, chain.state());
    assert_eq!(bridge.applied_block_cursor.lock().height, 4);
    assert_eq!(bridge.queued_count(), 0);
    assert_eq!(receipt(chain.state()), original);
    check_funds(chain.state(), &payer, 2);
    let calls = dispatcher.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    for (token, account_id, direction) in participants {
        let delivery = calls
            .iter()
            .find(|delivery| delivery.token == token)
            .unwrap();
        assert_eq!(delivery.payload.account_id, account_id);
        assert_eq!(delivery.payload.direction, direction);
        assert_eq!(delivery.payload.tx_hash, id.to_string());
        assert_eq!(delivery.payload.block_height, original.block_height);
        assert_eq!(delivery.payload.instruction_index, 0);
        assert_eq!(delivery.payload.activity_kind, "Transfer");
    }
}

/// A provider reply belongs to the registration that started its request.
/// A replacement registered during the await must survive both cleanup and restart.
#[tokio::test]
async fn late_invalid_token_preserves_reassigned_paid_delivery_after_cursor_retry() {
    struct LateInvalidToken;
    #[async_trait]
    impl PushDispatcher for LateInvalidToken {
        async fn send(
            &self,
            delivery: &PushDelivery,
            _: &DispatchSettings,
            _: &ProviderCredentials,
        ) -> DispatchOutcome {
            assert_eq!(delivery.payload.direction, "outgoing");
            tokio::task::yield_now().await;
            DispatchOutcome::InvalidToken("late provider response".to_owned())
        }
    }

    let (mut chain, signer) = funded_chain();
    let payer = chain.genesis_account().clone();
    let temp = tempfile::tempdir().unwrap();
    let open = |dispatcher: Arc<dyn PushDispatcher>| {
        PushBridge::with_dispatcher_and_limits_in(
            test_bridge_config(),
            dispatcher,
            test_storage_limits(1, 1),
            temp.path(),
        )
        .unwrap()
    };
    let token = "reassigned-payment";
    let bridge = open(Arc::new(LateInvalidToken));
    let bootstrap = transfer(&chain, &signer, 10_099);
    assert_eq!(chain.commit_at(10_100, vec![bootstrap]), [true]);
    catch_up(&bridge, chain.state());
    let mut request = register_request(token);
    request.account_id = payer.to_string();
    bridge.register_device(request).unwrap();

    let outgoing = transfer(&chain, &signer, 10_199);
    let first = outgoing.hash_as_entrypoint();
    assert_eq!(chain.commit_at(10_200, vec![outgoing]), [true]);
    let obstruction = bridge
        .applied_block_cursor_path()
        .with_extension("json.tmp");
    fs::create_dir(&obstruction).unwrap();
    assert!(matches!(
        bridge.reconcile_to_authoritative_height(chain.state()),
        Err(PushReplayError::Fatal(PushError::Storage(_)))
    ));
    assert_eq!(bridge.applied_block_cursor.lock().height, 2);
    assert_eq!(bridge.queued_count(), 1);
    let job = bridge
        .mutation_guard
        .lock()
        .first_key_value()
        .unwrap()
        .1
        .clone();
    assert_eq!(job.payload.account_id, payer.to_string());
    assert_eq!(job.payload.tx_hash, first.to_string());
    assert_eq!(job.payload.direction, "outgoing");
    let original = fs::read(bridge.job_path(&job.dedupe_key)).unwrap();
    drop(bridge);
    fs::remove_dir(obstruction).unwrap();

    let bridge = open(Arc::new(LateInvalidToken));
    catch_up(&bridge, chain.state());
    assert_eq!(bridge.applied_block_cursor.lock().height, 3);
    assert_eq!(bridge.queued_count(), 1);
    assert_eq!(
        fs::read(bridge.job_path(&job.dedupe_key)).unwrap(),
        original
    );
    {
        // Pause after dispatch has captured the original registration.
        let dispatch = bridge.dispatch_due_once();
        tokio::pin!(dispatch);
        assert!(futures_util::poll!(&mut dispatch).is_pending());
        let mut replacement = register_request(token);
        replacement.account_id = recipient().to_string();
        bridge.register_device(replacement).unwrap();
        dispatch.await;
    }
    assert_eq!(bridge.queued_count(), 0);
    assert!(!bridge.job_path(&job.dedupe_key).exists());
    assert_eq!(
        bridge.registered_device(token).unwrap().account_id,
        recipient().to_string()
    );
    drop(bridge);

    let dispatcher = Arc::new(MockDispatcher::new(Vec::new()));
    let bridge = open(dispatcher.clone());
    assert_eq!(bridge.queued_count(), 0);
    let incoming = transfer(&chain, &signer, 10_299);
    let second = incoming.hash_as_entrypoint();
    assert_eq!(chain.commit_at(10_300, vec![incoming]), [true]);
    catch_up(&bridge, chain.state());
    assert_eq!(bridge.applied_block_cursor.lock().height, 4);
    assert_eq!(bridge.queued_count(), 1);
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.queued_count(), 0);
    check_funds(chain.state(), &payer, 3);
    let calls = dispatcher.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].token, token);
    assert_eq!(calls[0].payload.account_id, recipient().to_string());
    assert_eq!(calls[0].payload.direction, "incoming");
    assert_eq!(calls[0].payload.tx_hash, second.to_string());
}

/// A valid local record and cursor do not establish that they came from the
/// same applied history. Check both the cursor height and an earlier height.
#[tokio::test]
async fn restart_checks_every_covered_payment_before_dispatch() {
    let (mut chain, signer) = funded_chain();
    let root = tempfile::tempdir().unwrap();
    let dispatcher = Arc::new(MockDispatcher::new(Vec::new()));
    let open = || {
        PushBridge::with_dispatcher_and_limits_in(
            test_bridge_config(),
            dispatcher.clone(),
            test_storage_limits(1, 3),
            root.path(),
        )
        .unwrap()
    };
    let bridge = open();
    for at in [10_100, 10_200, 10_300] {
        let tx = transfer(&chain, &signer, at - 1);
        assert_eq!(chain.commit_at(at, vec![tx]), [true]);
    }
    // The recipient is registered at genesis. Deliver only payment events
    // to the device, which joins after the H1 cursor has been persisted.
    bridge.reconcile_through_height(chain.state(), 1).unwrap();
    assert_eq!(bridge.queued_count(), 0);
    let mut device = register_request("covered-payments");
    device.account_id = recipient().to_string();
    bridge.register_device(device).unwrap();
    catch_up(&bridge, chain.state());
    assert_eq!(bridge.queued_count(), 3);
    // H3 was acknowledged before the restart. Keep H2 and H4 on disk.
    let acknowledged = bridge
        .queue
        .iter()
        .find(|job| job.payload.block_height == 3)
        .unwrap()
        .value()
        .clone();
    bridge.remove_job(&acknowledged, None);
    assert_eq!(bridge.queued_count(), 2);
    let cursor = bridge.applied_block_cursor.lock().clone();
    assert_eq!(cursor.height, 4);
    let mut originals: Vec<_> = bridge.queue.iter().map(|j| j.value().clone()).collect();
    originals.sort_by_key(|job| job.payload.block_height);
    assert_eq!(originals[0].payload.block_height, 2);
    assert_eq!(originals[1].payload.block_height, 4);
    drop(bridge);
    for original in &originals {
        let bridge = open();
        let file = bridge.job_path(&original.dedupe_key);
        let bytes = fs::read(&file).unwrap();
        fs::remove_file(&file).unwrap();
        let mut other = (**original).clone();
        let alternate = transfer(&chain, &signer, 10_098);
        other.payload.tx_hash = alternate.hash_as_entrypoint().to_string();
        other.dedupe_key = delivery_dedupe_key(&other.payload, &other.token_fingerprint);
        assert_ne!(other.dedupe_key, original.dedupe_key);
        bridge.persist_job(&other).unwrap();
        drop(bridge);

        let bridge = open();
        let mut read = PushReplayRead::new(chain.state());
        let mut refused = false;
        for _ in 0..=cursor.height {
            bridge.dispatch_due_once().await;
            assert!(dispatcher.calls.lock().unwrap().is_empty());
            match read.reconcile(&bridge, PushReplayTarget::Authoritative) {
                Err(PushReplayError::Continue) => {}
                Err(PushReplayError::Fatal(PushError::Storage(message))) => {
                    assert!(
                        message.contains(&format!(
                            "does not match applied block {}",
                            original.payload.block_height
                        )),
                        "{message}"
                    );
                    refused = true;
                    break;
                }
                other => panic!("unexpected restored payment result {other:?}"),
            }
        }
        assert!(refused);
        bridge.dispatch_due_once().await;
        assert!(dispatcher.calls.lock().unwrap().is_empty());
        assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
        assert_eq!(bridge.queued_count(), 2);
        fs::remove_file(bridge.job_path(&other.dedupe_key)).unwrap();
        fs::write(&file, bytes).unwrap();
    }
    let bridge = open();
    let mut read = PushReplayRead::new(chain.state());
    for next in [3, 4] {
        assert!(matches!(
            read.reconcile(&bridge, PushReplayTarget::Authoritative),
            Err(PushReplayError::Continue)
        ));
        assert_eq!(read.restored_next, Some(next));
        assert!(bridge.restored_jobs_pending.load(Ordering::Acquire));
        assert!(!bridge.queue.contains_key(&acknowledged.dedupe_key));
    }
    read.reconcile(&bridge, PushReplayTarget::Authoritative)
        .unwrap();
    assert!(!bridge.restored_jobs_pending.load(Ordering::Acquire));
    assert_eq!(bridge.queued_count(), 2);
    for original in &originals {
        assert_eq!(
            bridge.queue.get(&original.dedupe_key).unwrap().value(),
            original
        );
    }
    bridge.dispatch_due_once().await;
    bridge.dispatch_due_once().await;
    assert_eq!(dispatcher.calls.lock().unwrap().len(), 2);
    assert_eq!(bridge.queued_count(), 0);
    drop(bridge);
    let bridge = open();
    catch_up(&bridge, chain.state());
    assert_eq!(bridge.queued_count(), 0);
    check_funds(chain.state(), chain.genesis_account(), 3);
}

/// A full queue with two heights must drain only the published prefix. The same
/// token can change owners before replay of the interrupted height resumes.
#[tokio::test]
async fn restart_drains_published_jobs_and_rechecks_pending_ownership() {
    let (mut chain, signer) = funded_chain();
    let payer = chain.genesis_account().clone();
    let temp = tempfile::tempdir().unwrap();
    let dispatcher = Arc::new(MockDispatcher::new(Vec::new()));
    let open = || {
        PushBridge::with_dispatcher_and_limits_in(
            test_bridge_config(),
            dispatcher.clone(),
            test_storage_limits(1, 2),
            temp.path(),
        )
        .unwrap()
    };
    let bridge = open();
    let bootstrap = transfer(&chain, &signer, 10_099);
    assert_eq!(chain.commit_at(10_100, vec![bootstrap]), [true]);
    catch_up(&bridge, chain.state());
    let mut device = register_request("mixed-heights");
    device.account_id = recipient().to_string();
    bridge.register_device(device.clone()).unwrap();
    let first = transfer(&chain, &signer, 10_199);
    assert_eq!(chain.commit_at(10_200, vec![first]), [true]);
    catch_up(&bridge, chain.state());
    let ready = bridge.queue.iter().next().unwrap().value().clone();

    // Recreate the durable files left just before publishing the H4 cursor.
    let next = transfer(&chain, &signer, 10_299);
    let next_id = next.hash_as_entrypoint().to_string();
    let staged = bridge
        .activity_jobs(PushActivityPayload {
            account_id: recipient().to_string(),
            tx_hash: next_id.clone(),
            block_height: 4,
            instruction_index: 0,
            activity_kind: "Transfer".to_string(),
            direction: AccountActivityRole::Incoming.as_str().to_string(),
        })
        .next()
        .unwrap();
    let staged_path = bridge.job_path(&staged.dedupe_key);
    bridge.persist_job(&staged).unwrap();
    drop(bridge);

    let bridge = open();
    catch_up(&bridge, chain.state());
    assert_eq!(bridge.queued_count(), 2);
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.queued_count(), 1);
    assert!(staged_path.is_file());
    assert_eq!(dispatcher.calls.lock().unwrap().len(), 1);
    assert_eq!(dispatcher.calls.lock().unwrap()[0].payload, ready.payload);
    bridge.reschedule_job(&ready);
    assert!(!bridge.job_path(&ready.dedupe_key).exists());

    device.account_id = payer.to_string();
    bridge.register_device(device).unwrap();
    // The last stale file was unlinked but the queue directory did not
    // sync. Retain its reservation until a retry confirms the unlink.
    fs::remove_file(&staged_path).unwrap();
    let failed_sync = Err(AtomicRemovalError {
        source: io::Error::other("queue directory sync failed"),
        target_absent: true,
    });
    assert!(
        PushBridge::retire_unpublished_job(
            &mut bridge.mutation_guard.lock(),
            &staged.dedupe_key,
            failed_sync,
        )
        .is_err()
    );
    assert_eq!(bridge.queued_count(), 1);
    assert_eq!(bridge.applied_block_cursor.lock().height, 3);
    bridge.dispatch_due_once().await;
    assert_eq!(dispatcher.calls.lock().unwrap().len(), 1);
    assert_eq!(chain.commit_at(10_300, vec![next]), [true]);
    catch_up(&bridge, chain.state());
    assert!(!staged_path.exists());
    assert_eq!(bridge.queued_count(), 1);
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.queued_count(), 0);
    let calls = dispatcher.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].payload.tx_hash, next_id);
    assert_eq!(calls[1].payload.account_id, payer.to_string());
    assert_eq!(calls[1].payload.direction, "outgoing");
    check_funds(chain.state(), &payer, 3);
}

const EXPIRY_DEADLINE: u64 = 11;
const EXPIRY_RELEASE: u64 = EXPIRY_DEADLINE + 1;
const EXPIRY_REFERENCE: &str = "expiry_payment";
const EXPIRY_FUNDING: u32 = 20;

fn expiry_config(
    registration: &iroha_core::private_settlement::PreparedRegistration,
) -> iroha_core::sumeragi::test_chain::TestChainConfig {
    let mut world = registration.world();
    iroha_core::runtime::keyed_state::install_for_test(&mut world);
    let mut config = payment_config(world, PaymentKind::Applied, EXPIRY_FUNDING, EXPIRY_FUNDING);
    config.clock_bootstrap_in_genesis = true;
    config
}

fn expiry_bridge(storage: &Path, dispatcher: &Arc<MockDispatcher>) -> PushBridge {
    PushBridge::with_dispatcher_and_limits_in(
        test_bridge_config(),
        dispatcher.clone(),
        test_storage_limits(1, 1),
        storage,
    )
    .unwrap()
}

fn expiry_block_time(height: u64) -> u64 {
    10_000 + 100 * height
}

fn prepare_expiry_payment(
    registration: &iroha_core::private_settlement::PreparedRegistration,
    bridge: &PushBridge,
) -> (CertifiedTestChain, SignedTransaction) {
    use iroha_core::sumeragi::test_chain::native_payment::signed_payment;

    let config = expiry_config(registration);
    let signer = config.genesis_key.clone();
    let mut chain = CertifiedTestChain::start(config).unwrap();
    for height in 2..=EXPIRY_DEADLINE {
        let payment = signed_payment(
            &chain,
            &signer,
            &format!("expiry_control_{height}"),
            expiry_block_time(height) - 1,
            0,
            PaymentKind::Applied,
        );
        assert_eq!(
            chain.commit_at(expiry_block_time(height), vec![payment]),
            [true]
        );
        registration.assert_custody(chain.state());
    }
    catch_up(bridge, chain.state());
    let cursor = bridge.applied_block_cursor.lock().clone();
    assert_eq!(cursor.height, EXPIRY_DEADLINE);
    assert_eq!(
        cursor.block_hash,
        Some(chain.committed(EXPIRY_DEADLINE).block_hash())
    );
    let mut request = register_request("paid-recipient");
    request.account_id = recipient().to_string();
    bridge.register_device(request).unwrap();
    let payment = signed_payment(
        &chain,
        &signer,
        EXPIRY_REFERENCE,
        expiry_block_time(EXPIRY_RELEASE) - 1,
        0,
        PaymentKind::Applied,
    );
    (chain, payment)
}

fn expiry_receipt(
    state: &State,
    registration: &iroha_core::private_settlement::PreparedRegistration,
    payer: &AccountId,
    id: HashOf<iroha_data_model::transaction::TransactionEntrypoint>,
) -> iroha_data_model::isi::SettlementReceipt {
    use iroha_data_model::isi::SettlementId;
    let settlement = SettlementId::new(payer.clone(), EXPIRY_REFERENCE.parse().unwrap());
    assert_eq!(
        state.committed_height(),
        usize::try_from(EXPIRY_RELEASE).unwrap()
    );
    registration.assert_custody(state);
    check_payment_totals(
        state,
        payer,
        EXPIRY_FUNDING,
        u32::try_from(EXPIRY_RELEASE - 1).unwrap(),
    );
    let view = state.view();
    assert!(view.has_entrypoint(id));
    let receipts = view.world().settlement_receipts();
    assert_eq!(receipts.len(), usize::try_from(EXPIRY_RELEASE - 1).unwrap());
    receipts.get(&settlement).unwrap().clone()
}

/// The deadline is already authenticated. Exhaust the ordinary State pool
/// immediately after funding the actual successor body, before a push job exists.
#[tokio::test]
async fn expiry_payment_first_delivery_retains_the_paid_successor() {
    let retirement = crossbeam_epoch::pin();
    let registration = iroha_core::private_settlement::PreparedRegistration::new(EXPIRY_DEADLINE);
    let storage = tempfile::tempdir().unwrap();
    let dispatcher = Arc::new(MockDispatcher::new(Vec::new()));
    let bridge = expiry_bridge(storage.path(), &dispatcher);
    let (mut chain, payment) = prepare_expiry_payment(&registration, &bridge);
    let id = payment.hash_as_entrypoint();
    assert_eq!(
        chain.commit_at(expiry_block_time(EXPIRY_RELEASE), vec![payment]),
        [true]
    );
    let state = chain.state();
    let receipt = || expiry_receipt(state, &registration, chain.genesis_account(), id);
    let paid = receipt();
    let cursor = bridge.applied_block_cursor.lock().clone();
    let persisted = || fs::read(bridge.applied_block_cursor_path()).unwrap();
    let previous = persisted();
    let mut read = PushReplayRead::new(state);
    for _ in 0..=EXPIRY_DEADLINE {
        match bridge.validate_applied_block_cursor_against_state(EXPIRY_RELEASE, &mut read) {
            Ok(()) => break,
            Err(PushReplayError::Continue) => {}
            other => panic!("unexpected deadline read {other:?}"),
        }
    }
    assert!(read.cursor_is_verified(&cursor).unwrap());
    assert!(read.predecessor.is_some() && read.pending.is_none());

    let committed = chain.committed(EXPIRY_RELEASE);
    let frame = committed.block().encode_wire().unwrap().len();
    let pool = state.ivm_execution_budget();
    let mut control = pool
        .try_reserve(ReleaseRegistration::allocation_layout())
        .unwrap();
    let mut waiter = ReleaseRegistration::from_reservation(&mut control).unwrap();
    drop(control);
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes() - frame)
        .unwrap();
    state.kura().reset_canonical_query_reads_for_test();
    let counts = (1, u64::try_from(frame).unwrap());
    let Err(PushReplayError::Deferred(reason)) =
        read.reconcile(&bridge, PushReplayTarget::Authoritative)
    else {
        panic!("the payment itself should be waiting for its block owner");
    };
    let Some(AllocationRefusal::Capacity {
        requested_bytes,
        reserved_bytes,
        limit_bytes,
        release,
    }) = reason.allocation_refusal()
    else {
        panic!("expected a reversible State capacity refusal");
    };
    assert!(pool.is_source_of(release));
    assert_eq!(
        *requested_bytes,
        SharedSignedBlock::allocation_layout().size()
    );
    assert_eq!(*reserved_bytes, pool.limit_bytes());
    assert_eq!(reserved_bytes, limit_bytes);
    assert_eq!(
        read.pending.as_ref().unwrap().height().get(),
        state.committed_height()
    );
    assert_eq!(state.kura().canonical_query_reads_for_test(), counts);
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(persisted(), previous);
    assert_eq!(bridge.queued_count(), 0);
    assert!(!bridge.data_dir.join(QUEUE_DIR).exists());
    assert!(dispatcher.calls.lock().unwrap().is_empty());
    let shutdown = ShutdownSignal::new();
    let retry = wait_for_push_history_retry(&reason, &shutdown, &mut waiter);
    tokio::pin!(retry);
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(retry.as_mut().poll(cx).is_pending()))
            .await
    );
    drop(held);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), retry)
            .await
            .unwrap()
    );

    read.reconcile(&bridge, PushReplayTarget::Authoritative)
        .unwrap();
    assert_eq!(state.kura().canonical_query_reads_for_test(), counts);
    assert_eq!(
        bridge.applied_block_cursor.lock().block_hash,
        Some(committed.block_hash())
    );
    assert_eq!(bridge.queued_count(), 1);
    assert_eq!(receipt(), paid);
    retirement.flush();
    drop(retirement);
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.queued_count(), 0);
    drop(read);
    drop(bridge);
    let reopened = expiry_bridge(storage.path(), &dispatcher);
    catch_up(&reopened, state);
    reopened.dispatch_due_once().await;
    assert_eq!(reopened.queued_count(), 0);
    assert_eq!(receipt(), paid);
    let calls = dispatcher.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].payload.block_height, EXPIRY_RELEASE);
    assert_eq!(calls[0].payload.tx_hash, id.to_string());
    assert_eq!(calls[0].payload.account_id, recipient().to_string());
    assert_eq!(calls[0].payload.direction, "incoming");
}

/// A durable H12 job must survive a refusal while the fresh operation authenticates H11.
/// A different State can return credits without waking this replay.
#[tokio::test]
async fn parked_expiry_job_resumes_only_on_its_original_state_release() {
    // Pin before either chain exists. A later pin permits a collector to
    // refund an already retired generation during the exact byte checks.
    let retirement = crossbeam_epoch::pin();
    let registration = iroha_core::private_settlement::PreparedRegistration::new(EXPIRY_DEADLINE);
    let temp = tempfile::tempdir().unwrap();
    let dispatcher = Arc::new(MockDispatcher::new(Vec::new()));
    let open = || expiry_bridge(temp.path(), &dispatcher);
    let bridge = open();
    let (mut chain, payment) = prepare_expiry_payment(&registration, &bridge);
    let id = payment.hash_as_entrypoint();
    assert_eq!(
        chain.commit_at(expiry_block_time(EXPIRY_RELEASE), vec![payment]),
        [true]
    );
    let cursor = bridge.applied_block_cursor.lock().clone();
    let receipt = |state: &State| expiry_receipt(state, &registration, chain.genesis_account(), id);
    let original = receipt(chain.state());

    // Fail exactly the cursor write after the job is durable, then open a fresh
    // bridge and a separately replayed State with independent refund ownership.
    let tmp = bridge
        .applied_block_cursor_path()
        .with_extension("json.tmp");
    fs::create_dir(&tmp).unwrap();
    // A cold H11 reader only authenticates two frames per advance. Keep
    // its verified prefix until H12 reaches the obstructed cursor write.
    let mut read = PushReplayRead::new(chain.state());
    let result = (0..=EXPIRY_RELEASE)
        .map(|_| read.reconcile(&bridge, PushReplayTarget::Authoritative))
        .find(|outcome| !matches!(outcome, Err(PushReplayError::Continue)));
    assert!(
        matches!(
            result,
            Some(Err(PushReplayError::Fatal(PushError::Storage(_))))
        ),
        "expected failed cursor publication, got {result:?}"
    );
    drop(read);
    let key = bridge
        .mutation_guard
        .lock()
        .first_key_value()
        .unwrap()
        .0
        .clone();
    let job = bridge.job_path(&key);
    let parked = fs::read(&job).unwrap();
    drop(bridge);
    fs::remove_dir(tmp).unwrap();
    let mut recovered = CertifiedTestChain::start(expiry_config(&registration)).unwrap();
    recovered.replay_from(&chain).unwrap();
    let restored = recovered.state();
    assert_eq!(
        recovered.committed(EXPIRY_RELEASE).result(),
        chain.committed(EXPIRY_RELEASE).result()
    );
    assert_eq!(receipt(restored), original);
    let bridge = open();
    let check_parked = || {
        assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
        assert_eq!(
            read_json::<AppliedBlockCursor>(
                &bridge.applied_block_cursor_path(),
                MAX_PUSH_APPLIED_BLOCK_CURSOR_BYTES
            )
            .unwrap(),
            cursor
        );
        assert_eq!(bridge.queued_count(), 1);
        assert!(bridge.mutation_guard.lock().contains_key(&key));
        assert!(bridge.queue.is_empty());
        assert_eq!(fs::read(&job).unwrap(), parked);
        assert!(dispatcher.calls.lock().unwrap().is_empty());
    };
    check_parked();
    bridge.dispatch_due_once().await;
    resume_parked_expiry(&bridge, restored, chain.state(), &retirement, check_parked);
    drop(retirement);
    assert_eq!(bridge.applied_block_cursor.lock().height, EXPIRY_RELEASE);
    assert_eq!(
        bridge.applied_block_cursor.lock().block_hash,
        Some(recovered.committed(EXPIRY_RELEASE).block_hash())
    );
    assert_eq!(bridge.queued_count(), 1);
    assert!(bridge.queue.contains_key(&key));
    assert!(!bridge.mutation_guard.lock().contains_key(&key));
    assert_eq!(fs::read(&job).unwrap(), parked);
    assert_eq!(receipt(restored), original);
    bridge.dispatch_due_once().await;
    assert!(!job.exists());
    drop(bridge);
    let bridge = open();
    assert_eq!(bridge.queued_count(), 0);
    assert_eq!(bridge.applied_block_cursor.lock().height, EXPIRY_RELEASE);
    assert_eq!(
        bridge.applied_block_cursor.lock().block_hash,
        Some(recovered.committed(EXPIRY_RELEASE).block_hash())
    );
    catch_up(&bridge, restored);
    bridge.dispatch_due_once().await;
    let calls = dispatcher.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].payload.tx_hash, id.to_string());
    assert_eq!(calls[0].payload.block_height, EXPIRY_RELEASE);
    assert_eq!(calls[0].payload.direction, "incoming");
    assert_eq!(calls[0].payload.activity_kind, "Transfer");
    assert_eq!(calls[0].payload.instruction_index, 0);
    assert_eq!(calls[0].payload.account_id, recipient().to_string());
    assert_eq!(calls[0].token, "paid-recipient");
    assert_eq!(receipt(restored), original);
}

fn resume_parked_expiry(
    bridge: &PushBridge,
    state: &State,
    previous: &State,
    retirement: &crossbeam_epoch::Guard,
    check_parked: impl Fn(),
) {
    use std::{
        future::Future,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        task::{Context, Poll, Wake, Waker},
    };
    struct ReplayWake(AtomicBool);
    impl Wake for ReplayWake {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let pool = state.ivm_execution_budget();
    let foreign = previous.ivm_execution_budget();
    assert!(!pool.same_pool(&foreign));
    let initial = pool.reserved_bytes();
    let old = foreign.reserved_bytes();
    let mut prepaid = pool
        .try_reserve(ReleaseRegistration::allocation_layout())
        .unwrap();
    let mut registration = ReleaseRegistration::from_reservation(&mut prepaid).unwrap();
    drop(prepaid);
    let unrelated = foreign.try_reserve_bytes(1).unwrap();
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    let refusals = AtomicUsize::new(0);
    let mut observe = |reason: &ExecutionDeferred| {
        assert!(matches!(
            reason.allocation_refusal(),
            Some(AllocationRefusal::Capacity { release, .. })
                if pool.is_source_of(release) && !foreign.is_source_of(release)
        ));
        assert_eq!(refusals.fetch_add(1, Ordering::SeqCst), 0);
    };
    let shutdown = ShutdownSignal::new();
    let mut replay = Box::pin(replay_with_queue_drain_observed(
        bridge,
        state,
        PushReplayTarget::Authoritative,
        &shutdown,
        &mut registration,
        Some(&mut observe),
    ));
    let signal = Arc::new(ReplayWake(AtomicBool::new(false)));
    let waker = Waker::from(Arc::clone(&signal));
    let mut context = Context::from_waker(&waker);
    assert!(replay.as_mut().poll(&mut context).is_pending());
    assert_eq!(refusals.load(Ordering::SeqCst), 1);
    check_parked();
    drop(unrelated);
    // Exercise collection while the original refusal is still parked.
    retirement.flush();
    assert_eq!(foreign.reserved_bytes(), old);
    assert!(!signal.0.load(Ordering::SeqCst));
    assert!(replay.as_mut().poll(&mut context).is_pending());
    assert_eq!(refusals.load(Ordering::SeqCst), 1);
    assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
    check_parked();
    drop(held);
    assert!(signal.0.load(Ordering::SeqCst));
    // The matching refund wakes this exact future. Authentication can
    // still yield between pairs of frames. Allow one poll per height and
    // keep checking the parked record through each cooperative yield.
    let completion =
        (0..=state.committed_height()).find_map(|_| match replay.as_mut().poll(&mut context) {
            Poll::Ready(outcome) => Some(outcome),
            Poll::Pending => {
                check_parked();
                None
            }
        });
    assert!(matches!(completion, Some(Ok(PushReplayOutcome::Complete))));
    drop(replay);
    drop(registration);
    assert_eq!(refusals.load(Ordering::SeqCst), 1);
    retirement.flush();
    assert_eq!(foreign.reserved_bytes(), old);
    assert_eq!(pool.reserved_bytes(), initial);
}

/// Start the actual worker with a prepaid witness on its restored State pool.
/// The queued payment must not move until the owner of the refused read refunds.
async fn start_expiry_worker_under_pressure(
    bridge: &PushBridge,
    state: &Arc<State>,
    pool: &iroha_allocation::AllocationBudget,
    events: &EventsSender,
    shutdown: &ShutdownSignal,
    mut check_pending: impl FnMut() + Send,
) -> (
    tokio::task::JoinHandle<crate::ToriiCriticalWorkerExit>,
    tokio::sync::mpsc::Receiver<WorkerReplay>,
) {
    let expected_height = usize::try_from(bridge.applied_block_cursor.lock().height).unwrap();
    let mut bridge = bridge.clone();
    let (probe, mut observations) = tokio::sync::mpsc::channel(1);
    bridge.replay_probe = Some(probe);
    // Bound the competing reservation to this recovered State. Leave the
    // real worker its control and first frame, but no shared block shell.
    let frame = state
        .block_by_height(NonZeroUsize::MIN)
        .unwrap()
        .unwrap()
        .encode_wire()
        .unwrap()
        .len();
    let restored_pool = state.ivm_execution_budget();
    assert!(!restored_pool.same_pool(pool));
    let unrelated = pool.try_reserve_bytes(1).unwrap();
    let layout = ReleaseRegistration::allocation_layout();
    let mut prepaid = restored_pool.try_reserve(layout).unwrap();
    let mut witness = ReleaseRegistration::from_reservation(&mut prepaid).unwrap();
    drop(prepaid);
    let held = restored_pool
        .try_reserve_bytes(
            restored_pool.limit_bytes() - restored_pool.reserved_bytes() - layout.size() - frame,
        )
        .unwrap();
    let worker = bridge
        .start_event_worker(Arc::clone(state), events, shutdown.clone())
        .unwrap()
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(90), observations.recv())
        .await
        .expect("the spawned worker should report its own history refusal")
        .expect("worker observation");
    let WorkerReplay::Waiting(
        task,
        target,
        AllocationRefusal::Capacity {
            requested_bytes,
            reserved_bytes,
            limit_bytes,
            release,
        },
    ) = first
    else {
        panic!("expected a reversible refusal during cursor authentication");
    };
    assert_eq!(task, worker.id());
    assert_eq!(target.get(), expected_height);
    assert_eq!(
        requested_bytes,
        SharedSignedBlock::allocation_layout().size()
    );
    assert_eq!(reserved_bytes, limit_bytes);
    assert_eq!(limit_bytes, restored_pool.limit_bytes());
    assert!(restored_pool.is_source_of(&release));
    assert!(!pool.is_source_of(&release));
    // Poll the exact captured release sequence independently. No timing
    // observation or unrelated allocation stands in for the worker wait.
    let mut poll_release = || {
        witness.poll_wait(
            &release,
            &mut std::task::Context::from_waker(std::task::Waker::noop()),
        )
    };
    assert!(poll_release().is_pending());
    check_pending();
    drop(unrelated);
    tokio::task::yield_now().await;
    assert!(poll_release().is_pending());
    assert_eq!(restored_pool.reserved_bytes(), limit_bytes);
    assert!(!worker.is_finished());
    assert!(observations.try_recv().is_err());
    check_pending();
    drop(held);
    assert!(poll_release().is_ready());
    let next = tokio::time::timeout(Duration::from_secs(90), observations.recv())
        .await
        .expect("the original State release must wake the spawned worker")
        .expect("worker observation");
    assert!(matches!(next, WorkerReplay::Resumed(id, height) if id == task && height == target));
    (worker, observations)
}

/// Re-enter exactly this test in a fresh process. Only its parent chooses a directory.
/// A libtest filter matching zero tests exits successfully, so require the child's PID too.
fn run_expiry_producer(root: &Path) {
    let (_, name) = concat!(
        module_path!(),
        "::parked_expiry_job_resumes_after_producer_process_exit"
    )
    .split_once("::")
    .unwrap();
    // Only the parent libtest summary belongs on the archive worker's stdout.
    // Drain the producer separately and retain its diagnostics on failure.
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--test-threads=1"])
        .current_dir(root)
        .env(EXPIRY_PRODUCER, root.file_name().unwrap())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    assert_ne!(pid, std::process::id());
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "expiry producer exited with {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(fs::read(root.join("case/producer.pid")).unwrap() == pid.to_le_bytes());
}

/// Recreate the fixture's pristine World and pin genesis independently. Startup must
/// use the stored original bodies and certificates, including H1. No network starts.
fn replay_expiry_frames(
    storage: &Path,
    registration: &iroha_core::private_settlement::PreparedRegistration,
    through: u64,
) -> (Arc<State>, AccountId) {
    use iroha_core::sumeragi::{certified_chain::committed_block, node};
    use iroha_data_model::{
        account::address::ChainDiscriminantGuard, block::decode_framed_signed_block,
    };
    let prepared = CertifiedTestChain::prepare(expiry_config(registration)).unwrap();
    let _context = ChainDiscriminantGuard::enter(prepared.manifest.chain_discriminant());
    let payer = AccountId::new(prepared.genesis.public_key().clone());
    let state = prepared.state;
    let frame = |height| fs::read(storage.join(format!("{height}.block"))).unwrap();
    for height in 1..=through {
        let block = decode_framed_signed_block(&frame(height)).unwrap();
        if height == 1 {
            assert_eq!(block.hash(), prepared.genesis.expected_hash());
        }
        prepared
            .kura
            .store_block(SharedSignedBlock::try_new(block, &state.ivm_execution_budget()).unwrap())
            .unwrap();
    }
    assert_eq!(state.committed_height(), 0);
    assert_eq!(
        state.exact_durable_block_count().unwrap(),
        usize::try_from(through).unwrap()
    );
    let (events, _) = tokio::sync::broadcast::channel(4096);
    let _replayed = node::prepare(node::PrepareInputs {
        state: Arc::clone(&state),
        events,
        genesis: None,
        genesis_account: payer.clone(),
        consensus_mode: prepared.genesis.consensus_metadata().mode.into(),
    })
    .unwrap();
    for height in 1..=through {
        let committed = committed_block(&state.view(), height).unwrap();
        assert!(
            committed.block().encode_wire().unwrap() == frame(height),
            "replayed block differs from original at height {height}"
        );
    }
    assert_eq!(state.committed_height(), usize::try_from(through).unwrap());
    registration.assert_custody(&state);
    (state, payer)
}

const EXPIRY_PRODUCER: &str = "IROHA_TEST_PAID_EXPIRY_PRODUCER";

/// The producer exits with the H12 job parked at H11. The parent has neither its
/// worker nor its State. This exercises a process boundary, not daemon or disk Kura startup.
#[tokio::test]
async fn parked_expiry_job_resumes_after_producer_process_exit() {
    use iroha_core::{
        private_settlement::PreparedRegistration, sumeragi::certified_chain::committed_block,
    };
    use iroha_data_model::{block::consensus::NexusFeeSettlementV1, nexus::FeeDebitSource};

    let dispatcher = Arc::new(MockDispatcher::new(Vec::new()));
    let (events, _) = tokio::sync::broadcast::channel(4);
    let timeout = Duration::from_secs(90);
    if let Some(marker) = std::env::var_os(EXPIRY_PRODUCER) {
        // The marker is never interpreted as a path. Refuse an existing case.
        let root = std::env::current_dir().unwrap();
        assert_eq!(root.file_name(), Some(marker.as_os_str()));
        let storage = root.join("case");
        fs::create_dir(&storage).unwrap();
        let registration = PreparedRegistration::new(EXPIRY_DEADLINE);
        // A fresh registration would bind different audit material into the
        // initial World even when the signed genesis header is identical.
        fs::write(
            storage.join("original.registration"),
            norito::to_bytes(&registration).unwrap(),
        )
        .unwrap();
        let bridge = expiry_bridge(&storage, &dispatcher);
        let retirement = crossbeam_epoch::pin();
        let (mut chain, payment) = prepare_expiry_payment(&registration, &bridge);
        let id = payment.hash_as_entrypoint();
        let cursor = bridge.applied_block_cursor.lock().clone();
        let payer = chain.genesis_account().clone();
        let proposal = chain.proposal(Some(expiry_block_time(EXPIRY_RELEASE)), vec![payment]);
        {
            // Release the pre-construction guard after the synchronous capacity check.
            let _retirement = retirement;
            publication::drive_publication(&mut chain, proposal, true, |state, published| {
                assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
                assert_eq!(bridge.queued_count(), 0);
                assert!(dispatcher.calls.lock().unwrap().is_empty());
                if published {
                    let receipt = expiry_receipt(state, &registration, &payer, id);
                    assert_eq!(receipt.executed_at_ms, expiry_block_time(EXPIRY_RELEASE));
                } else {
                    // Prepare refused, append busy, then durable but still unpublished.
                    assert_eq!(
                        state.committed_height(),
                        usize::try_from(EXPIRY_DEADLINE).unwrap()
                    );
                    registration.assert_custody(state);
                    check_payment_totals(
                        state,
                        &payer,
                        EXPIRY_FUNDING,
                        u32::try_from(EXPIRY_DEADLINE - 1).unwrap(),
                    );
                    let view = state.view();
                    assert!(!view.has_entrypoint(id));
                    let settlement = iroha_data_model::isi::SettlementId::new(
                        payer.clone(),
                        EXPIRY_REFERENCE.parse().unwrap(),
                    );
                    assert!(
                        view.world()
                            .settlement_receipts()
                            .get(&settlement)
                            .is_none()
                    );
                }
            });
        }
        let committed = chain.committed(EXPIRY_RELEASE);
        let block = committed.block();
        assert_eq!(block.network_entrypoint_count(), 1);
        assert_eq!(block.network_entrypoint_at(0).unwrap().hash(), id);
        assert!(
            block
                .network_execution_output_at(0)
                .unwrap()
                .1
                .result()
                .is_ok()
        );
        let original = expiry_receipt(chain.state(), &registration, &payer, id);
        assert_eq!(original.block_hash, committed.block_hash());
        let tmp = bridge
            .applied_block_cursor_path()
            .with_extension("json.tmp");
        fs::create_dir(&tmp).unwrap();
        let worker = bridge
            .start_event_worker(Arc::clone(chain.state()), &events, ShutdownSignal::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            tokio::time::timeout(timeout, worker)
                .await
                .unwrap()
                .unwrap(),
            crate::ToriiCriticalWorkerExit::UnexpectedExit
        );
        assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
        assert_eq!(bridge.queued_count(), 1);
        assert!(bridge.queue.is_empty());
        assert!(dispatcher.calls.lock().unwrap().is_empty());
        let key = bridge
            .mutation_guard
            .lock()
            .first_key_value()
            .unwrap()
            .0
            .clone();
        let parked = fs::read(bridge.job_path(&key)).unwrap();
        fs::remove_dir(tmp).unwrap();
        for height in 1..=EXPIRY_RELEASE {
            fs::write(
                storage.join(format!("{height}.block")),
                chain.committed(height).block().encode_wire().unwrap(),
            )
            .unwrap();
        }
        fs::write(
            storage.join("original.receipt"),
            norito::to_bytes(&original).unwrap(),
        )
        .unwrap();
        fs::write(storage.join("original.job"), parked).unwrap();
        fs::write(
            storage.join("producer.pid"),
            std::process::id().to_le_bytes(),
        )
        .unwrap();
        return;
    }

    let mut private = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        private.permissions(fs::Permissions::from_mode(0o700));
    }
    let temp = private.tempdir().unwrap();
    run_expiry_producer(temp.path());
    let storage = temp.path().join("case");
    let frame = fs::read(storage.join("original.registration")).unwrap();
    let registration: PreparedRegistration = norito::decode_canonical(&frame).unwrap();
    assert!(norito::to_bytes(&registration).unwrap() == frame);
    assert_eq!(registration.expiry_height(), EXPIRY_DEADLINE);

    // Independently authenticate both cuts. The first State still holds the
    // original locks and supplies a distinct pool for the unrelated refund.
    let retirement = crossbeam_epoch::pin();
    let (deadline, prior_payer) = replay_expiry_frames(&storage, &registration, EXPIRY_DEADLINE);
    check_payment_totals(
        &deadline,
        &prior_payer,
        EXPIRY_FUNDING,
        u32::try_from(EXPIRY_DEADLINE - 1).unwrap(),
    );
    let (state, payer) = replay_expiry_frames(&storage, &registration, EXPIRY_RELEASE);
    assert_eq!(prior_payer, payer);
    let previous = committed_block(&state.view(), EXPIRY_DEADLINE).unwrap();
    let tip = committed_block(&state.view(), EXPIRY_RELEASE).unwrap();
    let block = tip.block();
    assert_eq!(block.network_entrypoint_count(), 1);
    let input = block.network_entrypoint_at(0).unwrap();
    let id = input.hash();
    assert!(!deadline.view().has_entrypoint(id));
    let settlement =
        iroha_data_model::isi::SettlementId::new(payer.clone(), EXPIRY_REFERENCE.parse().unwrap());
    assert!(
        deadline
            .view()
            .world()
            .settlement_receipts()
            .get(&settlement)
            .is_none()
    );
    assert!(
        block
            .network_execution_proof(&id)
            .unwrap()
            .verify(&tip.entry_anchor(&id).unwrap())
    );
    let (_, output) = block.network_execution_output_at(0).unwrap();
    assert!(output.result().is_ok());
    let fee = output.result().nexus_fee_receipt().unwrap();
    fee.validate_for_network_input(input, EXPIRY_RELEASE)
        .unwrap();
    assert_eq!(fee.debit_source, FeeDebitSource::Account(payer.clone()));
    assert_eq!(fee.fee_asset_id, fee_asset());
    assert_eq!(fee.fee_amount, 1_u32.into());
    assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
    let original_frame = fs::read(storage.join("original.receipt")).unwrap();
    let original: iroha_data_model::isi::SettlementReceipt =
        norito::decode_canonical(&original_frame).unwrap();
    let check_receipt = || {
        let receipt = expiry_receipt(&state, &registration, &payer, id);
        assert_eq!(receipt.block_hash, tip.block_hash());
        assert_eq!(receipt.block_height, EXPIRY_RELEASE);
        assert_eq!(receipt.authority, payer);
        assert!(receipt == original, "replayed receipt changed");
        assert!(norito::to_bytes(&receipt).unwrap() == original_frame);
    };
    check_receipt();

    let open = || expiry_bridge(&storage, &dispatcher);
    let bridge = open();
    let expected = PushActivityPayload {
        account_id: recipient().to_string(),
        activity_kind: "Transfer".to_owned(),
        tx_hash: id.to_string(),
        block_height: EXPIRY_RELEASE,
        instruction_index: 0,
        direction: "incoming".to_owned(),
    };
    let key = delivery_dedupe_key(&expected, &fingerprint(b"paid-recipient"));
    let job = bridge.job_path(&key);
    let parked = fs::read(storage.join("original.job")).unwrap();
    let cursor = bridge.applied_block_cursor.lock().clone();
    assert_eq!(cursor.height, EXPIRY_DEADLINE);
    assert_eq!(cursor.block_hash, Some(previous.block_hash()));
    let check_parked = || {
        assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
        assert_eq!(
            read_json::<AppliedBlockCursor>(
                &bridge.applied_block_cursor_path(),
                MAX_PUSH_APPLIED_BLOCK_CURSOR_BYTES
            )
            .unwrap(),
            cursor
        );
        assert_eq!(bridge.queued_count(), 1);
        assert!(bridge.queue.is_empty());
        assert!(bridge.mutation_guard.lock().contains_key(&key));
        assert!(fs::read(&job).unwrap() == parked, "parked delivery changed");
        assert!(dispatcher.calls.lock().unwrap().is_empty());
    };
    check_parked();
    catch_up(&bridge, &deadline);
    bridge.dispatch_due_once().await;
    check_parked();
    resume_parked_expiry(&bridge, &state, &deadline, &retirement, check_parked);
    assert!(bridge.queue.contains_key(&key));
    assert!(bridge.mutation_guard.lock().is_empty());
    assert!(fs::read(&job).unwrap() == parked, "parked delivery changed");
    let published = read_json::<AppliedBlockCursor>(
        &bridge.applied_block_cursor_path(),
        MAX_PUSH_APPLIED_BLOCK_CURSOR_BYTES,
    )
    .unwrap();
    assert_eq!(published.height, EXPIRY_RELEASE);
    assert_eq!(published.block_hash, Some(tip.block_hash()));
    check_receipt();

    // The previous read has completed. The new task must authenticate H12
    // independently before it can dispatch even this already published job.
    let shutdown = ShutdownSignal::new();
    let (worker, mut observations) = {
        // The current-thread test owns this guard until the worker resumes.
        let _retirement = retirement;
        start_expiry_worker_under_pressure(
            &bridge,
            &state,
            &deadline.ivm_execution_budget(),
            &events,
            &shutdown,
            || {
                assert_eq!(*bridge.applied_block_cursor.lock(), published);
                assert_eq!(
                    read_json::<AppliedBlockCursor>(
                        &bridge.applied_block_cursor_path(),
                        MAX_PUSH_APPLIED_BLOCK_CURSOR_BYTES
                    )
                    .unwrap(),
                    published
                );
                assert_eq!(bridge.queued_count(), 1);
                assert!(bridge.queue.contains_key(&key));
                assert!(bridge.mutation_guard.lock().is_empty());
                assert_eq!(fs::read(&job).unwrap(), parked);
                assert!(dispatcher.calls.lock().unwrap().is_empty());
            },
        )
        .await
    };
    tokio::time::timeout(timeout, async {
        while bridge.queued_count() != 0 {
            assert!(!worker.is_finished());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    shutdown.send();
    assert_eq!(
        tokio::time::timeout(timeout, worker)
            .await
            .unwrap()
            .unwrap(),
        crate::ToriiCriticalWorkerExit::StoppedByShutdown
    );
    assert!(
        observations.try_recv().is_err(),
        "unexpected second replay wait"
    );
    assert!(!job.exists());
    drop(bridge);
    let bridge = open();
    assert_eq!(*bridge.applied_block_cursor.lock(), published);
    assert_eq!(bridge.queued_count(), 0);
    catch_up(&bridge, &state);
    bridge.dispatch_due_once().await;
    let calls = dispatcher.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].payload, expected);
    assert_eq!(calls[0].token, "paid-recipient");
    check_receipt();
}

fn loopback_apns_config(listener: &TcpListener, storage: &Path) -> actual::Push {
    let private_key = storage.join("fixture.pem");
    fs::write(
        &private_key,
        include_bytes!("../jwt/fixtures/ec-p256-pkcs8.pem"),
    )
    .unwrap();
    actual::Push {
        enabled: true,
        apns_topic: Some("tech.iroha.wallet".to_owned()),
        apns_team_id: Some("team-id".to_owned()),
        apns_key_id: Some("key-id".to_owned()),
        apns_private_key_path: Some(private_key),
        apns_endpoint: Some(
            format!("http://{}", listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        ),
        ..Default::default()
    }
}

/// Consume and record a complete loopback request before optionally replying.
/// The first connection models a provider that accepted the message but lost its ACK.
async fn deliver_to_loopback(
    bridge: &PushBridge,
    listener: &TcpListener,
    token: &str,
    acknowledge: bool,
) -> Vec<u8> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let receive = async {
        let (mut stream, address) = listener.accept().await.unwrap();
        assert!(address.ip().is_loopback());
        let mut request = [0_u8; 8192];
        let mut used = 0;
        let start = loop {
            let n = stream.read(&mut request[used..]).await.unwrap();
            assert_ne!(n, 0, "incomplete or oversized push request");
            used += n;
            if let Some(end) = request[..used]
                .windows(4)
                .position(|part| part == b"\r\n\r\n")
            {
                break end + 4;
            }
        };
        let headers = std::str::from_utf8(&request[..start]).unwrap();
        assert!(
            headers.lines().next() == Some(format!("POST /3/device/{token} HTTP/1.1").as_str())
        );
        let field = |name: &str| {
            headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim())
        };
        assert_eq!(field("apns-topic"), Some("tech.iroha.wallet"));
        assert_eq!(field("apns-push-type"), Some("background"));
        assert!(field("authorization").is_some_and(|v| v.starts_with("Bearer ")));
        let len = field("content-length").unwrap().parse::<usize>().unwrap();
        assert!(len <= request.len() - start && used <= start + len);
        stream
            .read_exact(&mut request[used..start + len])
            .await
            .unwrap();
        let accepted = request[start..start + len].to_vec();
        if acknowledge {
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        }
        stream.shutdown().await.unwrap();
        accepted
    };
    let ((), accepted) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::join!(bridge.dispatch_due_once(), receive)
    })
    .await
    .expect("one complete loopback delivery");
    accepted
}

/// Two accepted notifications are possible. The signed settlement and fee stay unique.
#[tokio::test]
async fn lost_ack_retries_one_durable_push_without_charging_again() {
    use futures_util::FutureExt as _;
    use iroha_core::sumeragi::test_chain::native_payment::signed_payment;
    use iroha_data_model::{
        block::consensus::NexusFeeSettlementV1, isi::SettlementId, nexus::FeeDebitSource,
    };

    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = loopback_apns_config(&listener, temp.path());
    let open = || {
        PushBridge::with_dispatcher_and_limits_in(
            config.clone(),
            Arc::new(RealPushDispatcher),
            test_storage_limits(1, 1),
            temp.path(),
        )
        .unwrap()
    };
    let token = "ab".repeat(32);
    let (mut chain, signer) = funded_chain();
    let payer = chain.genesis_account().clone();
    let bridge = open();
    // Native genesis requires its authenticated successor before cursor publication.
    assert!(matches!(
        PushReplayRead::new(chain.state()).reconcile(&bridge, PushReplayTarget::Authoritative),
        Err(PushReplayError::AwaitingGenesisSuccessor)
    ));
    let payment = signed_payment(&chain, &signer, "lost_ack", 10_099, 0, PaymentKind::Applied);
    let id = payment.hash_as_entrypoint();
    let settlement = SettlementId::new(payer.clone(), "lost_ack".parse().unwrap());
    assert_eq!(chain.commit_at(10_100, vec![payment]), [true]);
    let inspect = |chain: &CertifiedTestChain| {
        let state = chain.state();
        assert_eq!(state.committed_height(), 2);
        check_funds(state, &payer, 1);
        let view = state.view();
        assert!(view.has_entrypoint(id));
        let receipts = view.world().settlement_receipts();
        assert_eq!(receipts.len(), 1);
        let committed = chain.committed(2);
        let receipt = receipts.get(&settlement).unwrap();
        assert_eq!(receipt.block_hash, committed.block_hash());
        let block = committed.block();
        assert_eq!(block.network_entrypoint_count(), 1);
        let input = block.network_entrypoint_at(0).unwrap();
        assert_eq!(input.hash(), id);
        let (_, output) = block.network_execution_output_at(0).unwrap();
        assert!(output.result().is_ok());
        let fee = output.result().nexus_fee_receipt().unwrap();
        fee.validate_for_network_input(input, 2).unwrap();
        assert_eq!(fee.debit_source, FeeDebitSource::Account(payer.clone()));
        assert_eq!(fee.fee_asset_id, fee_asset());
        assert_eq!(fee.fee_amount, 1_u32.into());
        assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
        receipt.clone()
    };
    let receipt = inspect(&chain);
    // Handle the genesis event after its successor is available. Register
    // before processing the payment event, so only it targets this device.
    bridge.reconcile_through_height(chain.state(), 1).unwrap();
    assert_eq!(bridge.applied_block_cursor.lock().height, 1);
    assert_eq!(bridge.queued_count(), 0);
    let mut registration = register_request(&token);
    registration.platform = "APNS".to_owned();
    registration.account_id = recipient().to_string();
    bridge.register_device(registration).unwrap();

    catch_up(&bridge, chain.state());
    let cursor = bridge.applied_block_cursor.lock().clone();
    assert_eq!(cursor.height, 2);
    assert_eq!(cursor.block_hash, Some(receipt.block_hash));
    assert_eq!(bridge.queued_count(), 1);
    let original = bridge.queue.iter().next().unwrap().value().as_ref().clone();
    assert_eq!(original.attempts, 0);
    let key = &original.dedupe_key;
    let path = bridge.job_path(key);
    let persisted =
        || read_json::<DeliveryJob>(&path, test_storage_limits(1, 1).max_queue_job_bytes).unwrap();
    assert_eq!(persisted(), original);
    let before = now_ms();
    let first = deliver_to_loopback(&bridge, &listener, &token, false).await;
    let after = now_ms();
    assert_eq!(
        norito::json::from_slice::<norito::json::Value>(&first).unwrap(),
        norito::json!({
            "aps": { "content-available": 1 },
            "iroha": {
                "account_id": (recipient().to_string()), "activity_kind": "Transfer",
                "tx_hash": (id.to_string()), "block_height": "2", "instruction_index": "0",
                "direction": "incoming"
            }
        })
    );
    let retry = persisted();
    assert_eq!(
        retry,
        DeliveryJob {
            attempts: 1,
            updated_at_ms: retry.updated_at_ms,
            next_attempt_ms: retry.next_attempt_ms,
            ..original.clone()
        }
    );
    assert!((before..=after).contains(&retry.updated_at_ms));
    let delay = duration_ms(retry_backoff(1));
    assert_eq!(delay, 60_000);
    assert!((before + delay..=after + delay).contains(&retry.next_attempt_ms));
    assert_eq!(bridge.queued_count(), 1);
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    bridge.dispatch_due_once().await;
    assert!(listener.accept().now_or_never().is_none());
    assert_eq!(persisted(), retry);
    assert_eq!(inspect(&chain), receipt);
    drop(bridge);

    let (mut restarted, _) = funded_chain();
    restarted.replay_from(&chain).unwrap();
    assert_eq!(restarted.committed(2).result(), chain.committed(2).result());
    drop(chain);
    let bridge = open();
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(persisted(), retry);
    assert_eq!(bridge.queued_count(), 1);
    catch_up(&bridge, restarted.state());
    assert_eq!(bridge.queue.get(key).unwrap().value().as_ref(), &retry);
    assert_eq!(inspect(&restarted), receipt);

    // Respect the persisted production backoff. Never edit a job to force a retry.
    let remaining = retry.next_attempt_ms.saturating_sub(now_ms());
    assert!(remaining <= delay);
    tokio::time::sleep(Duration::from_millis(remaining)).await;
    assert!(now_ms() >= retry.next_attempt_ms);
    let second = deliver_to_loopback(&bridge, &listener, &token, true).await;
    assert_eq!(second, first);
    assert_eq!(bridge.queued_count(), 0);
    assert!(!path.exists());
    drop(bridge);
    let bridge = open();
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 0);
    catch_up(&bridge, restarted.state());
    bridge.dispatch_due_once().await;
    assert!(listener.accept().now_or_never().is_none());
    assert!(!path.exists());
    assert_eq!(inspect(&restarted), receipt);
}

/// Cancel the restarted worker while its saved job awaits an authenticated cursor.
fn cancel_parked_paid_replay(bridge: &PushBridge, state: &Arc<State>) {
    use std::{
        future::Future,
        sync::atomic::{AtomicBool, Ordering},
        task::{Context, Poll},
    };
    let pool = state.ivm_execution_budget();
    let initial = pool.reserved_bytes();
    let mut prepaid = pool
        .try_reserve(ReleaseRegistration::allocation_layout())
        .unwrap();
    let mut registration = ReleaseRegistration::from_reservation(&mut prepaid).unwrap();
    drop(prepaid);
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    let (events, _) = tokio::sync::broadcast::channel(4);
    assert!(matches!(
        bridge.start_event_worker(Arc::clone(state), &events, ShutdownSignal::new()),
        Err(PushWorkerStartError::Admission(AllocationRefusal::Capacity { release, .. }))
            if pool.is_source_of(&release)
    ));

    // A loop that already owns its wakeup reservation reaches a distinct
    // refusal while authenticating the cursor. Neither may dispatch the job.
    let observed = AtomicBool::new(false);
    let mut probe = |reason: &ExecutionDeferred| {
        assert!(matches!(
            reason.allocation_refusal(),
            Some(AllocationRefusal::Capacity { release, .. }) if pool.is_source_of(release)
        ));
        observed.store(true, Ordering::Relaxed);
    };
    let shutdown = ShutdownSignal::new();
    let mut replay = Box::pin(replay_with_queue_drain_observed(
        bridge,
        state,
        PushReplayTarget::Authoritative,
        &shutdown,
        &mut registration,
        Some(&mut probe),
    ));
    let mut context = Context::from_waker(std::task::Waker::noop());
    assert!(replay.as_mut().poll(&mut context).is_pending());
    assert!(observed.load(Ordering::Relaxed));
    assert_eq!(bridge.queued_count(), 1);
    assert!(bridge.queue.is_empty());
    shutdown.send();
    assert!(matches!(
        replay.as_mut().poll(&mut context),
        Poll::Ready(Ok(PushReplayOutcome::StoppedByShutdown))
    ));
    drop(replay);
    drop(registration);
    drop(held);
    assert_eq!(pool.reserved_bytes(), initial);
}

/// At the first height after a private Prepare expires, publish a paid public
/// settlement. Replay the original certificate into fresh keyed State and
/// deliver only the public payment through the real worker and HTTP client.
#[tokio::test]
async fn joined_paid_expiry_restarts_under_cursor_pressure_and_delivers_once() {
    use axum::{
        Router,
        body::Bytes,
        http::{HeaderMap, StatusCode},
        routing::post,
    };
    use iroha_core::{
        private_settlement::PreparedRegistration,
        sumeragi::test_chain::native_payment::signed_payment,
    };
    use iroha_data_model::{
        block::consensus::NexusFeeSettlementV1,
        isi::{SettlementDetails, SettlementId},
        nexus::FeeDebitSource,
    };

    const DEADLINE: u64 = 11;
    const RELEASE: u64 = DEADLINE + 1;
    const FUNDING: u32 = 20;
    const REFERENCE: &str = "expiry_payment";

    let registration = PreparedRegistration::new(DEADLINE);
    let start = || {
        let mut world = registration.world();
        iroha_core::runtime::keyed_state::install_for_test(&mut world);
        let mut config = payment_config(world, PaymentKind::Applied, FUNDING, FUNDING);
        config.clock_bootstrap_in_genesis = true;
        let signer = config.genesis_key.clone();
        (CertifiedTestChain::start(config).unwrap(), signer)
    };
    // Both the original publication and the replay exhaust their own pool.
    let retirement = crossbeam_epoch::pin();
    let (mut chain, signer) = start();
    let payer = chain.genesis_account().clone();
    let block_time = |height: u64| 10_000 + 100 * height;
    for height in 2..=DEADLINE {
        let payment = signed_payment(
            &chain,
            &signer,
            &format!("expiry_control_{height}"),
            block_time(height) - 1,
            0,
            PaymentKind::Applied,
        );
        assert_eq!(chain.commit_at(block_time(height), vec![payment]), [true]);
        registration.assert_custody(chain.state());
    }
    let state = Arc::clone(chain.state());
    let payment = signed_payment(
        &chain,
        &signer,
        REFERENCE,
        block_time(RELEASE) - 1,
        0,
        PaymentKind::Applied,
    );
    let id = payment.hash_as_entrypoint();
    let settlement = SettlementId::new(payer.clone(), REFERENCE.parse().unwrap());
    let inspect = |state: &State, height: u64| {
        assert_eq!(state.committed_height(), usize::try_from(height).unwrap());
        registration.assert_custody(state);
        check_payment_totals(state, &payer, FUNDING, u32::try_from(height - 1).unwrap());
        let view = state.view();
        assert_eq!(view.has_entrypoint(id), height == RELEASE);
        let receipts = view.world().settlement_receipts();
        assert_eq!(receipts.len(), usize::try_from(height - 1).unwrap());
        let receipt = receipts.get(&settlement).cloned();
        assert_eq!(receipt.is_some(), height == RELEASE);
        receipt
    };
    assert!(inspect(&state, DEADLINE).is_none());
    let (mut recovered, _) = start();
    recovered.replay_from(&chain).unwrap();
    assert!(inspect(recovered.state(), DEADLINE).is_none());

    // Only a loopback endpoint and the repository's disposable APNs key.
    let temp = tempfile::tempdir().unwrap();
    let token = "ab".repeat(32);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = loopback_apns_config(&listener, temp.path());
    let (requests, mut deliveries) = tokio::sync::mpsc::channel(2);
    let reply_gate = Arc::new(tokio::sync::Mutex::new(()));
    let gate = Arc::clone(&reply_gate);
    let receiver = Router::new().route(
        &format!("/3/device/{token}"),
        post(move |headers: HeaderMap, body: Bytes| {
            let requests = requests.clone();
            let gate = Arc::clone(&gate);
            async move {
                // Count every request before inspecting it in the test task.
                // A detached request handler panic cannot fail the test directly.
                requests.try_send((headers, body)).unwrap();
                let _reply = gate.lock().await;
                StatusCode::OK
            }
        }),
    );
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, receiver)
            .with_graceful_shutdown(async move {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    let open = || {
        PushBridge::with_dispatcher_and_limits_in(
            config.clone(),
            Arc::new(RealPushDispatcher),
            test_storage_limits(1, 1),
            temp.path(),
        )
        .unwrap()
    };
    let bridge = open();
    catch_up(&bridge, &state);
    let cursor = bridge.applied_block_cursor.lock().clone();
    assert_eq!(cursor.height, DEADLINE);
    assert_eq!(
        cursor.block_hash,
        Some(recovered.committed(DEADLINE).block_hash())
    );
    let mut request = register_request(&token);
    request.platform = "APNS".to_owned();
    request.account_id = recipient().to_string();
    bridge.register_device(request).unwrap();
    let key = delivery_dedupe_key(
        &PushActivityPayload {
            account_id: recipient().to_string(),
            activity_kind: "Transfer".to_owned(),
            tx_hash: id.to_string(),
            block_height: RELEASE,
            instruction_index: 0,
            direction: "incoming".to_owned(),
        },
        &fingerprint(token.as_bytes()),
    );
    let job = bridge.job_path(&key);

    // H12 is durable before either the debit or the release is visible.
    let proposal = chain.proposal(Some(block_time(RELEASE)), vec![payment]);
    let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
    let result = pending.result();
    // Pin the receipt before any retry or publication can alter the observation.
    let executed_id = settlement.clone();
    let original = pending
        .inspect(move |executed| {
            executed
                .state
                .world()
                .settlement_receipts()
                .get(&executed_id)
                .cloned()
        })
        .expect("inspect the admitted execution")
        .expect("the admitted payment produced a settlement receipt");

    // The paid execution is already admitted. Exhaust only its original pool
    // before preparing the certificate and retry the exact same pending owner.
    let pool = state.ivm_execution_budget();
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    let mut exhausted_original = false;
    let refusal = pending
        .prepare_observing_allocation(Signers::Quorum, |refusal| {
            exhausted_original = matches!(
                refusal,
                AllocationRefusal::Capacity { release, .. } if pool.is_source_of(release)
            );
        })
        .unwrap_err();
    drop(held);
    assert!(
        exhausted_original && refusal.starts_with("deferred original publication: "),
        "{refusal}"
    );
    assert_eq!(pending.result(), result);
    assert_eq!(
        state.exact_durable_block_count().unwrap(),
        usize::try_from(DEADLINE).unwrap()
    );
    assert!(inspect(&state, DEADLINE).is_none());
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert!(!job.exists());
    pending.prepare(Signers::Quorum).unwrap();
    pending.append_prepared().unwrap();
    assert_eq!(
        state.exact_durable_block_count().unwrap(),
        usize::try_from(RELEASE).unwrap()
    );
    assert!(inspect(&state, DEADLINE).is_none());
    catch_up(&bridge, &state);
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 0);
    assert!(!job.exists());
    let committed = pending.publish(Signers::Quorum).unwrap();
    assert_eq!(inspect(&state, RELEASE).unwrap(), original);
    let again = pending.publish(Signers::Quorum).unwrap();
    assert_eq!(again.block_hash(), committed.block_hash());
    assert_eq!(committed.result(), result);
    assert_eq!(again.result(), result);
    drop(pending);
    assert_eq!(inspect(&state, RELEASE).unwrap(), original);
    assert_eq!(original.authority, payer);
    assert_eq!(original.block_hash, committed.block_hash());
    assert_eq!(original.block_height, RELEASE);
    assert_eq!(original.executed_at_ms, block_time(RELEASE));
    assert!(matches!(original.details, SettlementDetails::Atomic(_)));
    {
        let mut movements = original.details.movements();
        let movement = movements.next().unwrap();
        assert_eq!(movement.source, AssetId::of(asset("cash"), payer.clone()));
        assert_eq!(
            movement.destination,
            AssetId::of(asset("cash"), recipient())
        );
        assert_eq!(movement.quantity, 1_u32.into());
        assert!(movements.next().is_none());
    }

    // An occupied execution pool cannot turn an applied payment into a rejection.
    let pool = state.ivm_execution_budget();
    let held = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    assert!(matches!(
        PushReplayRead::new(&state).reconcile(&bridge, PushReplayTarget::Authoritative),
        Err(PushReplayError::Deferred(reason))
            if matches!(reason.allocation_refusal(), Some(AllocationRefusal::Capacity { release, .. })
                if pool.is_source_of(release))
    ));
    drop(held);
    assert_eq!(inspect(&state, RELEASE).unwrap(), original);
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 0);
    assert!(!job.exists());

    // Let the actual worker persist the job, then refuse only the cursor write.
    let tmp = bridge
        .applied_block_cursor_path()
        .with_extension("json.tmp");
    fs::create_dir(&tmp).unwrap();
    let (events, _) = tokio::sync::broadcast::channel(4);
    let worker = bridge
        .start_event_worker(Arc::clone(&state), &events, ShutdownSignal::new())
        .unwrap()
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(90), worker)
            .await
            .unwrap()
            .unwrap(),
        crate::ToriiCriticalWorkerExit::UnexpectedExit,
    );
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 1);
    assert!(bridge.mutation_guard.lock().contains_key(&key));
    assert!(bridge.queue.is_empty());
    let parked = fs::read(&job).unwrap();
    bridge.dispatch_due_once().await;
    assert!(deliveries.try_recv().is_err());
    assert_eq!(inspect(&state, RELEASE).unwrap(), original);
    drop(bridge);
    fs::remove_dir(&tmp).unwrap();

    // A restarted bridge with only H11 authenticated must keep the job parked.
    let bridge = open();
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(bridge.queued_count(), 1);
    assert!(bridge.mutation_guard.lock().contains_key(&key));
    assert!(bridge.queue.is_empty());
    catch_up(&bridge, recovered.state());
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.queued_count(), 1);
    assert_eq!(fs::read(&job).unwrap(), parked);
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert!(deliveries.try_recv().is_err());
    recovered.replay_from(&chain).unwrap();
    drop((chain, state));
    assert_eq!(inspect(recovered.state(), RELEASE).unwrap(), original);
    let restored = recovered.committed(RELEASE);
    assert_eq!(restored.result(), result);
    let block = restored.block();
    assert_eq!(
        block.encode_wire().unwrap(),
        committed.block().encode_wire().unwrap()
    );
    assert_eq!(block.network_entrypoint_count(), 1);
    let input = block.network_entrypoint_at(0).unwrap();
    assert_eq!(input.hash(), id);
    let anchor = restored.entry_anchor(&id).unwrap();
    assert!(block.network_execution_proof(&id).unwrap().verify(&anchor));
    let (_, output) = block.network_execution_output_at(0).unwrap();
    assert!(output.result().is_ok());
    let fee = output.result().nexus_fee_receipt().unwrap();
    fee.validate_for_network_input(input, RELEASE).unwrap();
    assert_eq!(fee.debit_source, FeeDebitSource::Account(payer.clone()));
    assert_eq!(fee.fee_asset_id, fee_asset());
    assert_eq!(fee.fee_amount, 1_u32.into());
    assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);

    // H12 is fully applied but the previous H11 cursor still requires
    // authentication. Cancel at the full-pool cut and reopen the same job.
    cancel_parked_paid_replay(&bridge, recovered.state());
    assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
    assert_eq!(fs::read(&job).unwrap(), parked);
    assert!(bridge.mutation_guard.lock().contains_key(&key));
    assert!(bridge.queue.is_empty());
    bridge.dispatch_due_once().await;
    assert!(deliveries.try_recv().is_err());
    drop(bridge);
    let bridge = open();
    let check_parked = || {
        assert_eq!(*bridge.applied_block_cursor.lock(), cursor);
        assert_eq!(
            read_json::<AppliedBlockCursor>(
                &bridge.applied_block_cursor_path(),
                MAX_PUSH_APPLIED_BLOCK_CURSOR_BYTES,
            )
            .unwrap(),
            cursor
        );
        assert_eq!(bridge.queued_count(), 1);
        assert!(bridge.mutation_guard.lock().contains_key(&key));
        assert!(bridge.queue.is_empty());
        assert_eq!(fs::read(&job).unwrap(), parked);
    };
    check_parked();
    assert_eq!(inspect(recovered.state(), RELEASE).unwrap(), original);

    // Hold only the recovered delivery's response, never its request.
    let hold_reply = reply_gate.lock().await;
    let shutdown = ShutdownSignal::new();
    let (worker, mut observations) = {
        // The current-thread test owns this guard until the worker resumes.
        let _retirement = retirement;
        start_expiry_worker_under_pressure(
            &bridge,
            recovered.state(),
            &pool,
            &events,
            &shutdown,
            || {
                check_parked();
                assert!(deliveries.try_recv().is_err());
            },
        )
        .await
    };
    let (headers, body) = tokio::time::timeout(Duration::from_secs(90), async {
        let delivered = deliveries.recv().await.unwrap();
        // The persisted cursor covers the payment, but the original job must
        // remain recoverable until the provider acknowledges this request.
        let persisted = read_json::<AppliedBlockCursor>(
            &bridge.applied_block_cursor_path(),
            MAX_PUSH_APPLIED_BLOCK_CURSOR_BYTES,
        )
        .unwrap();
        assert_eq!(persisted.height, RELEASE);
        assert_eq!(persisted.block_hash, Some(restored.block_hash()));
        assert_eq!(*bridge.applied_block_cursor.lock(), persisted);
        assert_eq!(bridge.queued_count(), 1);
        assert!(bridge.queue.contains_key(&key));
        assert_eq!(fs::read(&job).unwrap(), parked);
        assert_eq!(inspect(recovered.state(), RELEASE).unwrap(), original);
        drop(hold_reply);
        while bridge.queued_count() != 0 {
            tokio::task::yield_now().await;
        }
        delivered
    })
    .await
    .expect("acknowledge the recovered job");
    assert_eq!(headers["apns-topic"], "tech.iroha.wallet");
    assert_eq!(headers["apns-push-type"], "background");
    assert!(headers.contains_key("authorization"));
    let payload = norito::json::from_slice::<norito::json::Value>(&body).unwrap();
    assert_eq!(
        payload,
        norito::json!({
            "aps": { "content-available": 1 },
            "iroha": {
                "account_id": (recipient().to_string()),
                "activity_kind": "Transfer",
                "tx_hash": (id.to_string()),
                "block_height": (RELEASE.to_string()),
                "instruction_index": "0",
                "direction": "incoming"
            }
        })
    );
    shutdown.send();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(90), worker)
            .await
            .expect("push worker stops after acknowledgement")
            .unwrap(),
        crate::ToriiCriticalWorkerExit::StoppedByShutdown
    );
    assert!(
        observations.try_recv().is_err(),
        "unexpected second replay wait"
    );
    drop((bridge, events));
    let bridge = open();
    // Inspect the durable cut before replay or dispatch could repair it.
    assert_eq!(bridge.applied_block_cursor.lock().height, RELEASE);
    assert_eq!(
        bridge.applied_block_cursor.lock().block_hash,
        Some(restored.block_hash())
    );
    assert_eq!(bridge.queued_count(), 0);
    assert!(!job.exists());
    catch_up(&bridge, recovered.state());
    bridge.dispatch_due_once().await;
    assert_eq!(bridge.applied_block_cursor.lock().height, RELEASE);
    assert_eq!(
        bridge.applied_block_cursor.lock().block_hash,
        Some(restored.block_hash())
    );
    assert_eq!(bridge.queued_count(), 0);
    assert!(!job.exists());
    assert_eq!(inspect(recovered.state(), RELEASE).unwrap(), original);
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(90), server)
        .await
        .expect("loopback receiver shuts down")
        .unwrap();
    assert!(deliveries.try_recv().is_err());
}
