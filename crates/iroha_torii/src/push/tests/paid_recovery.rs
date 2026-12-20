//! Follow signed fees, principal, delivery jobs and the cursor through restart.
use super::*;
use iroha_core::{
    state::{StateReadOnlyWithTransactions as _, WorldReadOnly as _},
    sumeragi::test_chain::{
        CertifiedTestChain,
        native_payment::{PaymentKind, asset, fee_asset, payment_chain, recipient},
    },
};
use iroha_data_model::{
    asset::AssetId,
    isi::Transfer,
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
};
use mv::storage::StorageReadOnly as _;

fn funded_chain() -> (CertifiedTestChain, iroha_crypto::KeyPair) {
    payment_chain(PaymentKind::Applied, 10)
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
    let funding = 10_u32;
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
    assert!(matches!(
        read.reconcile(&bridge, PushReplayTarget::Authoritative),
        Err(PushReplayError::Continue)
    ));
    assert!(bridge.restored_jobs_pending.load(Ordering::Acquire));
    assert!(!bridge.queue.contains_key(&acknowledged.dedupe_key));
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
