#[test]
fn bounded_pending_snapshot_charges_stale_front_pruning_to_scan_budget() {
    let state = test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let first = accepted_tx_by_someone(&time_source);
    let first_hash = first.hash();
    let second = accepted_tx_by_someone(&time_source);
    let second_hash = second.hash();
    let third = accepted_tx_by_someone(&time_source);
    let third_hash = third.hash();
    queue.push(first, state.view()).expect("push first");
    queue.push(second, state.view()).expect("push second");
    queue.push(third, state.view()).expect("push third");

    // Observe the intermediate stale-ring state before the ordinary pop path publishes
    // backpressure and lazily prunes these entries while measuring queue age.
    assert_eq!(queue.pop_queued_hash(), Some(first_hash));
    assert_eq!(queue.pop_queued_hash(), Some(second_hash));

    let one = NonZeroUsize::new(1).expect("non-zero bound");
    assert!(
        queue
            .bounded_pending_snapshot(&state.view(), one)
            .expect("queue selection must remain healthy")
            .0
            .is_empty(),
        "first call spends its only scan slot pruning the first stale entry"
    );
    assert!(
        queue
            .bounded_pending_snapshot(&state.view(), one)
            .expect("queue selection must remain healthy")
            .0
            .is_empty(),
        "second call spends its only scan slot pruning the second stale entry"
    );
    let (snapshot, _lease) = queue
        .bounded_pending_snapshot(&state.view(), one)
        .expect("queue selection must remain healthy");
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].hash(), third_hash);
}

#[test]
fn queued_tx_metadata_cached_in_guard_and_cleared_on_drop() {
    let state = test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let encoded_len = tx.entrypoint_bytes().len();
    let expected_gas = match tx.as_ref().instructions() {
        iroha_data_model::transaction::Executable::Instructions(batch) => {
            crate::gas::meter_instructions(batch.as_ref())
        }
        iroha_data_model::transaction::Executable::ContractCall(_) => {
            panic!("expected ISI transaction for gas test")
        }
        iroha_data_model::transaction::Executable::Batch(_) => {
            panic!("expected legacy ISI transaction for gas test")
        }
        iroha_data_model::transaction::Executable::Ivm(_) => {
            panic!("expected ISI transaction for gas test")
        }
        iroha_data_model::transaction::Executable::IvmProved(_) => {
            panic!("expected ISI transaction for gas test")
        }
    };

    queue.push(tx, state.view()).expect("push tx");

    let state_view = state.view();
    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state_view, &mut expired)
        .expect("guard");
    assert_eq!(guard.encoded_len(), encoded_len);
    assert_eq!(guard.gas_cost(), expected_gas);
    drop(guard);

    assert!(
        queue.tx_encoded_len.is_empty(),
        "encoded length cache should clear after guard drop"
    );
    assert!(
        queue.tx_gas_cost.is_empty(),
        "gas cost cache should clear after guard drop"
    );
}

#[test]
fn proposal_gas_cost_fails_closed_and_charges_signed_runtime_limit() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let chain_id = ChainId::from("proposal-gas-accounting");
    let (authority, keypair) = gen_account_in("wonderland");
    let build_unchecked =
        |executable: Executable, gas_limit: Option<NonZeroU64>| -> AcceptedTransaction<'static> {
            let signed = TransactionBuilder::new_with_time_source(
                chain_id.clone(),
                authority.clone(),
                &time_source,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), gas_limit),
            )
            .with_executable(executable)
            .sign(keypair.private_key());
            AcceptedTransaction::new_unchecked(Cow::Owned(signed))
        };

    let missing_limit = build_unchecked(Executable::Ivm(IvmBytecode::from_compiled(vec![0])), None);
    assert_eq!(
        Queue::compute_proposal_gas_cost(&missing_limit),
        Err(ProposalGasCostError::MissingSignedGasLimit),
        "an invariant violation must not become zero-cost proposal work"
    );

    let invocation = iroha_data_model::transaction::executable::ContractInvocation {
        contract_address: "tairac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjqddcyq8"
            .parse()
            .expect("contract address"),
        expected_code_hash: Hash::new(b"proposal-gas-contract-code"),
        entrypoint: "run".to_owned(),
        arguments: None,
    };
    let signed_limit = NonZeroU64::new(77).expect("non-zero gas fixture");
    let runtime_executables = [
        Executable::ContractCall(invocation.clone()),
        Executable::Ivm(IvmBytecode::from_compiled(vec![0])),
        Executable::IvmProved(iroha_data_model::transaction::IvmProved {
            bytecode: IvmBytecode::from_compiled(vec![0]),
            overlay: vec![sample_unregister_instruction()].into(),
            events_commitment: Hash::new(b"proposal-gas-events"),
            gas_policy_commitment: Hash::new(b"proposal-gas-policy"),
        }),
        Executable::Batch(
            vec![
                ExecutableBatchItem::Instruction(sample_unregister_instruction()),
                ExecutableBatchItem::ContractCall(invocation),
            ]
            .into(),
        ),
    ];
    for executable in runtime_executables {
        let accepted = build_unchecked(executable, Some(signed_limit));
        assert_eq!(
            Queue::compute_proposal_gas_cost(&accepted),
            Ok(signed_limit.get()),
            "every runtime-dependent executable must consume its signed upper bound"
        );
    }

    let native_instruction = sample_unregister_instruction();
    let native_expected = gas::meter_instruction(&native_instruction);
    let native = build_unchecked(
        Executable::Instructions(vec![native_instruction].into()),
        Some(NonZeroU64::new(999).expect("non-zero ignored native limit")),
    );
    assert_eq!(
        Queue::compute_proposal_gas_cost(&native),
        Ok(native_expected),
        "deterministic native work remains charged by the instruction meter"
    );
}

#[test]
fn queued_tx_metadata_cleared_on_batch_guard_release() {
    let state = test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let first = accepted_tx_by_someone(&time_source);
    let second = accepted_tx_by_someone(&time_source);
    let first_hash = first.as_ref().hash();
    let second_hash = second.as_ref().hash();
    queue.push(first, state.view()).expect("push first tx");
    queue.push(second, state.view()).expect("push second tx");

    let state_view = state.view();
    let mut expired = Vec::new();
    let mut guards = vec![
        queue
            .pop_from_queue(&state_view, &mut expired)
            .expect("first guard"),
        queue
            .pop_from_queue(&state_view, &mut expired)
            .expect("second guard"),
    ];
    assert!(expired.is_empty());
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 2);

    queue.release_transaction_guards(&mut guards);

    assert!(guards.is_empty());
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 0);
    assert!(!queue.txs.contains_key(&first_hash));
    assert!(!queue.txs.contains_key(&second_hash));
    assert!(queue.tx_encoded_len.is_empty());
    assert!(queue.tx_gas_cost.is_empty());
}

#[test]
#[allow(clippy::too_many_lines)]
fn returned_transaction_guards_preserve_order_accounting_and_durable_metadata() {
    let (_dir, journal_path) = temp_plan_journal("queue_guard_return_journal.norito");
    let state = test_state();
    install_single_validator_topology_for_queue_test(&state, 0xC2);
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let mut cfg = config_factory();
    cfg.capacity = nonzero!(8_usize);
    cfg.capacity_per_user = nonzero!(8_usize);
    let mut queue = Queue::test(cfg, &time_source);
    let (event_sender, mut event_receiver) = tokio::sync::broadcast::channel(16);
    queue.events_sender = event_sender;
    open_plan_journal(&queue, &journal_path, true, "install queue plan journal");
    let queue = Arc::new(queue);

    let transactions = (0..4)
        .map(|_| accepted_tx_by_someone(&time_source))
        .collect::<Vec<_>>();
    let hashes = transactions
        .iter()
        .map(|tx| tx.as_ref().hash())
        .collect::<Vec<_>>();
    for tx in transactions {
        queue.push(tx, state.view()).expect("push transaction");
    }
    while event_receiver.try_recv().is_ok() {}

    let retained_bytes_before = queue.retained_bytes();
    let per_user_before = queue
        .txs_per_user
        .iter()
        .map(|entry| (entry.key().clone(), *entry.value()))
        .collect::<BTreeMap<_, _>>();
    let routing_before = hashes
        .iter()
        .map(|hash| {
            (
                *hash,
                queue
                    .routing_plans
                    .get(hash)
                    .map(|entry| entry.value().clone())
                    .expect("routing plan"),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let enqueue_times_before = hashes
        .iter()
        .map(|hash| {
            (
                *hash,
                queue
                    .tx_enqueued_at_ms
                    .get(hash)
                    .map(|entry| *entry.value())
                    .expect("enqueue timestamp"),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let expiry_before = hashes
        .iter()
        .filter(|hash| queue.expiry_ring_members.contains_key(hash))
        .copied()
        .collect::<BTreeSet<_>>();
    let gossip_len_before = queue.tx_gossip.len();
    let journal_before = std::fs::read(&journal_path).expect("read journal before return");
    #[cfg(feature = "telemetry")]
    let teu_before = queue
        .tx_teu
        .iter()
        .map(|entry| {
            (
                *entry.key(),
                (
                    entry.value().lane_id,
                    entry.value().dataspace_id,
                    entry.value().teu,
                ),
            )
        })
        .collect::<BTreeMap<_, _>>();

    let state_view = state.view();
    let mut expired = Vec::new();
    let mut guards = (0..3)
        .map(|_| {
            queue
                .pop_from_queue(&state_view, &mut expired)
                .expect("popped guard")
        })
        .collect::<Vec<_>>();
    assert!(expired.is_empty());
    assert_eq!(queue.queued_len(), 1);
    guards.swap(0, 2);

    let report = queue
        .return_transaction_guards(&mut guards, &state)
        .expect("return guards");
    assert_eq!(
        report,
        TransactionGuardReturnReport {
            returned: 3,
            ..TransactionGuardReturnReport::default()
        }
    );
    assert!(guards.is_empty());
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 0);
    assert_eq!(queue.active_len(), 4);
    assert_eq!(queue.queued_len(), 4);
    assert_eq!(queue.retained_bytes(), retained_bytes_before);
    assert_eq!(
        queue
            .txs_per_user
            .iter()
            .map(|entry| (entry.key().clone(), *entry.value()))
            .collect::<BTreeMap<_, _>>(),
        per_user_before
    );
    assert_eq!(
        hashes
            .iter()
            .map(|hash| {
                (
                    *hash,
                    queue
                        .routing_plans
                        .get(hash)
                        .map(|entry| entry.value().clone())
                        .expect("routing plan after return"),
                )
            })
            .collect::<BTreeMap<_, _>>(),
        routing_before
    );
    assert_eq!(
        hashes
            .iter()
            .map(|hash| {
                (
                    *hash,
                    queue
                        .tx_enqueued_at_ms
                        .get(hash)
                        .map(|entry| *entry.value())
                        .expect("enqueue timestamp after return"),
                )
            })
            .collect::<BTreeMap<_, _>>(),
        enqueue_times_before
    );
    assert_eq!(
        hashes
            .iter()
            .filter(|hash| queue.expiry_ring_members.contains_key(hash))
            .copied()
            .collect::<BTreeSet<_>>(),
        expiry_before
    );
    assert_eq!(queue.tx_gossip.len(), gossip_len_before);
    assert!(
        matches!(
            event_receiver.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ),
        "guard return must not emit a duplicate Queued event"
    );
    assert_eq!(
        std::fs::read(&journal_path).expect("read journal after return"),
        journal_before,
        "guard return must not rewrite the durable routing-plan journal"
    );
    #[cfg(feature = "telemetry")]
    assert_eq!(
        queue
            .tx_teu
            .iter()
            .map(|entry| {
                (
                    *entry.key(),
                    (
                        entry.value().lane_id,
                        entry.value().dataspace_id,
                        entry.value().teu,
                    ),
                )
            })
            .collect::<BTreeMap<_, _>>(),
        teu_before
    );

    let mut replayed = Vec::new();
    for _ in 0..4 {
        let guard = queue
            .pop_from_queue(&state_view, &mut expired)
            .expect("returned queue entry");
        replayed.push(guard.tx.hash());
        guards.push(guard);
    }
    assert_eq!(
        replayed,
        vec![hashes[3], hashes[0], hashes[1], hashes[2]],
        "existing work stays ahead and the returned batch follows original pop order"
    );
    queue.release_transaction_guards(&mut guards);
}

#[test]
fn repeated_guard_returns_keep_one_age_entry_and_original_age() {
    let state = test_state();
    let (time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push transaction");
    let original_enqueued_at_ms = queue
        .tx_enqueued_at_ms
        .get(&hash)
        .map(|entry| *entry.value())
        .expect("original enqueue timestamp");
    time_handle.advance(Duration::from_millis(37));

    for _ in 0..128 {
        let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(1_usize));
        assert_eq!(guards.len(), 1);
        assert_eq!(
            queue
                .return_transaction_guards(&mut guards, &state)
                .expect("return guard")
                .returned,
            1
        );
        assert_eq!(queue.queued_len(), 1);
        assert_eq!(queue.queued_tx_enqueued_at_ms.len(), 1);
        assert_eq!(
            queue.queued_age_ring.lock().len(),
            1,
            "pop/return retries must not accumulate duplicate live age entries"
        );
    }

    assert_eq!(
        queue
            .queued_tx_enqueued_at_ms
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(original_enqueued_at_ms)
    );
    assert_eq!(
        queue.oldest_queued_tx_age_ms(),
        37,
        "return retries must preserve the original queue residence age"
    );
    assert_eq!(
        queue
            .queued_age_ring
            .lock()
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![(hash, original_enqueued_at_ms)]
    );
}

#[test]
fn guard_return_keeps_capacity_reserved_against_concurrent_admission() {
    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let mut cfg = config_factory();
    cfg.capacity = nonzero!(2_usize);
    cfg.capacity_per_user = nonzero!(2_usize);
    let queue = Arc::new(Queue::test(cfg, &time_source));
    let originals = [
        accepted_tx_by_someone(&time_source),
        accepted_tx_by_someone(&time_source),
    ];
    let original_hashes = originals
        .iter()
        .map(|tx| tx.as_ref().hash())
        .collect::<BTreeSet<_>>();
    for tx in originals {
        queue.push(tx, state.view()).expect("fill queue");
    }
    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2_usize));
    assert_eq!(guards.len(), 2);
    assert_eq!(queue.active_len(), 2, "guards retain count reservations");

    let contender_count = 8usize;
    let barrier = Arc::new(std::sync::Barrier::new(contender_count + 1));
    let contenders = (0..contender_count)
        .map(|_| {
            let queue = Arc::clone(&queue);
            let state = Arc::clone(&state);
            let barrier = Arc::clone(&barrier);
            let tx = accepted_tx_by_someone(&time_source);
            thread::spawn(move || {
                barrier.wait();
                queue.push(tx, state.view())
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let report = queue
        .return_transaction_guards(&mut guards, state.as_ref())
        .expect("atomically return reserved guards");
    assert_eq!(report.returned, 2);
    for contender in contenders {
        let failure = contender
            .join()
            .expect("contender thread")
            .expect_err("in-flight reservations must prevent capacity stealing");
        assert!(matches!(failure.err, Error::Full));
    }
    assert_eq!(queue.active_len(), 2);
    assert_eq!(queue.queued_len(), 2);
    assert_eq!(
        queue
            .txs
            .iter()
            .map(|entry| *entry.key())
            .collect::<BTreeSet<_>>(),
        original_hashes
    );
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 0);
}

#[test]
#[allow(clippy::too_many_lines)]
fn guard_return_committed_disposition_clears_accounting_and_durable_metadata() {
    let (_dir, journal_path) = temp_plan_journal("committed_guard_return_journal.norito");
    let state = test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    open_plan_journal(&queue, &journal_path, true, "install queue plan journal");

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    let authority = tx.as_ref().authority().clone();
    queue.push(tx, state.view()).expect("push committed tx");
    let retained_bytes_before = queue.retained_bytes();
    assert_live_guard_metadata(&queue, hash, &authority, retained_bytes_before);
    #[cfg(feature = "telemetry")]
    let terminal_teu = queue
        .tx_teu
        .get(&hash)
        .map(|entry| *entry.value())
        .expect("committed transaction TEU metadata");

    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(1_usize));
    assert_eq!(guards.len(), 1);
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 1);
    assert_eq!(queue.retained_bytes(), retained_bytes_before);
    assert_eq!(queue.queued_tx_count_for_user(&authority), 1);
    assert!(queue.expiry_ring_members.contains_key(&hash));

    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(hash, nonzero!(1_usize));
        transactions.commit().expect("commit transaction index");
    }
    let report = queue
        .return_transaction_guards(&mut guards, &state)
        .expect("settle committed guard");
    assert_eq!(
        report,
        TransactionGuardReturnReport {
            committed: 1,
            ..TransactionGuardReturnReport::default()
        }
    );

    assert!(guards.is_empty());
    assert_terminal_guard_metadata_cleared(
        &queue,
        hash,
        &authority,
        "committed guard return must remove its lazy age entry",
        "committed guard return must tombstone its durable routing plan",
    );
    #[cfg(feature = "telemetry")]
    assert_terminal_teu_metadata_cleared(&queue, hash, terminal_teu);
}

#[test]
fn guard_return_is_idempotent_across_committed_and_already_queued_races() {
    let state = test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let committed_tx = accepted_tx_by_someone(&time_source);
    let committed_hash = committed_tx.as_ref().hash();
    let already_queued_tx = accepted_tx_by_someone(&time_source);
    let already_queued_hash = already_queued_tx.as_ref().hash();
    queue
        .push(committed_tx, state.view())
        .expect("push committed-race tx");
    queue
        .push(already_queued_tx, state.view())
        .expect("push already-queued tx");
    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2_usize));
    assert_eq!(guards.len(), 2);

    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(committed_hash, nonzero!(1_usize));
        transactions.commit().expect("commit transaction index");
    }
    assert_eq!(
        queue.remove_committed_hashes(std::iter::once(committed_hash), None),
        1
    );
    let already_queued_at = queue
        .tx_enqueued_at_ms
        .get(&already_queued_hash)
        .map(|entry| *entry.value())
        .expect("already-queued timestamp");
    assert!(queue.push_queued_hash(already_queued_hash, already_queued_at));

    let report = queue
        .return_transaction_guards(&mut guards, &state)
        .expect("settle committed and already-queued guards");
    assert_eq!(report.committed, 1);
    assert_eq!(report.already_queued, 1);
    assert_eq!(report.returned, 0);
    assert!(!queue.txs.contains_key(&committed_hash));
    assert!(queue.txs.contains_key(&already_queued_hash));
    assert_eq!(queue.queued_len(), 1);
    assert_eq!(queue.queued_tx_enqueued_at_ms.len(), 1);
    assert_eq!(
        queue
            .queued_age_ring
            .lock()
            .iter()
            .filter(|(hash, _)| *hash == already_queued_hash)
            .count(),
        1,
        "idempotent already-queued return must canonicalize duplicate age entries"
    );
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 0);
    let mut expired = Vec::new();
    let only = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("single idempotently queued guard");
    assert_eq!(only.tx.hash(), already_queued_hash);
    drop(only);

    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue
        .push(tx, state.view())
        .expect("push return-before-commit tx");
    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(1_usize));
    assert_eq!(
        queue
            .return_transaction_guards(&mut guards, &state)
            .expect("return before commit")
            .returned,
        1
    );
    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(hash, nonzero!(2_usize));
        transactions.commit().expect("commit returned transaction");
    }
    assert_eq!(
        queue.remove_committed_hashes(std::iter::once(hash), None),
        1
    );
    assert!(!queue.txs.contains_key(&hash));
    assert_eq!(queue.queued_len(), 0);
}

#[test]
#[allow(clippy::too_many_lines)]
fn guard_return_expires_inflight_transaction_with_explicit_event() {
    let (_dir, journal_path) = temp_plan_journal("expired_guard_return_journal.norito");
    let state = test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let mut cfg = config_factory();
    cfg.transaction_time_to_live = Duration::from_millis(10);
    let mut queue = Queue::test(cfg, &time_source);
    let (event_sender, mut event_receiver) = tokio::sync::broadcast::channel(8);
    queue.events_sender = event_sender;
    open_plan_journal(&queue, &journal_path, true, "install queue plan journal");
    let queue = Arc::new(queue);
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    let authority = tx.as_ref().authority().clone();
    queue.push(tx, state.view()).expect("push expiring tx");
    let retained_bytes_before = queue.retained_bytes();
    assert_live_guard_metadata(&queue, hash, &authority, retained_bytes_before);
    #[cfg(feature = "telemetry")]
    let terminal_teu = queue
        .tx_teu
        .get(&hash)
        .map(|entry| *entry.value())
        .expect("expiring transaction TEU metadata");
    while event_receiver.try_recv().is_ok() {}
    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(1_usize));
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 1);
    assert_eq!(queue.retained_bytes(), retained_bytes_before);
    assert_eq!(queue.queued_tx_count_for_user(&authority), 1);
    assert!(queue.expiry_ring_members.contains_key(&hash));
    time_handle.advance(Duration::from_millis(11));

    let report = queue
        .return_transaction_guards(&mut guards, &state)
        .expect("settle expired guard");
    assert_eq!(report.expired, 1);
    assert_eq!(report.returned, 0);
    assert_terminal_guard_metadata_cleared(
        &queue,
        hash,
        &authority,
        "expired guard return must remove its lazy age entry",
        "expired guard return must tombstone its durable routing plan",
    );
    #[cfg(feature = "telemetry")]
    assert_terminal_teu_metadata_cleared(&queue, hash, terminal_teu);
    let event = event_receiver.try_recv().expect("expired event");
    let EventBox::Pipeline(PipelineEventBox::Transaction(event)) = event else {
        panic!("expected transaction event");
    };
    assert_eq!(event.hash, hash);
    assert!(matches!(event.status, TransactionStatus::Expired));
    assert!(matches!(
        event_receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}

#[test]
fn guard_return_capacity_invariant_is_batch_atomic() {
    let state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let mut cfg = config_factory();
    cfg.capacity = nonzero!(2_usize);
    cfg.capacity_per_user = nonzero!(2_usize);
    let queue = Arc::new(Queue::test(cfg, &time_source));
    for _ in 0..2 {
        queue
            .push(accepted_tx_by_someone(&time_source), state.view())
            .expect("fill queue");
    }
    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(2_usize));
    let guarded_hashes = guards
        .iter()
        .map(|guard| guard.tx.hash())
        .collect::<BTreeSet<_>>();

    // Corrupt the private index with a tracked foreign entry to exercise the fail-closed
    // capacity preflight. No returned guard may be partially released or appended.
    let foreign = accepted_tx_by_someone(&time_source);
    let foreign_hash = foreign.as_ref().hash();
    queue.txs.insert(
        foreign_hash,
        Arc::new(CheckedTransaction::new_unchecked(foreign)),
    );
    queue.tx_enqueued_at_ms.insert(foreign_hash, 0);
    assert!(queue.push_queued_hash(foreign_hash, 0));

    let err = queue
        .return_transaction_guards(&mut guards, &state)
        .expect_err("corrupt live hash index must fail closed");
    assert!(matches!(
        err,
        TransactionGuardReturnError::HashIndexCapacity {
            queued: 1,
            returning: 2,
            capacity: 2
        }
    ));
    assert_eq!(guards.len(), 2);
    assert!(guards.iter().all(|guard| !guard.released));
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 2);
    assert_eq!(
        guarded_hashes
            .iter()
            .filter(|hash| queue.queued_tx_enqueued_at_ms.contains_key(hash))
            .count(),
        0,
        "capacity failure must not append a partial returned batch"
    );

    assert_eq!(queue.pop_queued_hash(), Some(foreign_hash));
    queue.txs.remove(&foreign_hash);
    queue.tx_enqueued_at_ms.remove(&foreign_hash);
    let report = queue
        .return_transaction_guards(&mut guards, &state)
        .expect("return after repairing index");
    assert_eq!(report.returned, 2);
    assert_eq!(queue.queued_len(), 2);
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 0);
}

#[test]
fn guard_return_missing_transaction_is_explicit_and_does_not_release_batch() {
    let state = test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push tx");
    let mut guards = queue.collect_transactions_for_block(&state.view(), nonzero!(1_usize));
    let hash = guards[0].tx.hash();
    let (_, tracked) = queue.txs.remove(&hash).expect("remove tracked entry");

    let err = queue
        .return_transaction_guards(&mut guards, &state)
        .expect_err("unowned missing transaction must fail explicitly");
    assert_eq!(
        err,
        TransactionGuardReturnError::MissingTrackedTransactions { hashes: vec![hash] }
    );
    assert_eq!(guards.len(), 1);
    assert!(!guards[0].released);
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 1);
    assert_eq!(queue.queued_len(), 0);

    queue.txs.insert(hash, tracked);
    let report = queue
        .return_transaction_guards(&mut guards, &state)
        .expect("return after restoring invariant");
    assert_eq!(report.returned, 1);
    assert_eq!(queue.inflight_guards.load(Ordering::Relaxed), 0);
}

#[test]
fn queue_metadata_cleared_on_commit_and_clear_all() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push tx");
    let _ = queue.gossip_batch(1, &state.view());

    let removed = queue.remove_committed_hashes(std::iter::once(hash), None);
    assert_eq!(removed, 1);
    assert!(queue.tx_encoded_len.is_empty());
    assert!(queue.tx_gas_cost.is_empty());

    let tx = accepted_tx_by_someone(&time_source);
    queue.push(tx, state.view()).expect("push tx");
    assert!(!queue.tx_encoded_len.is_empty());
    let _ = queue.gossip_batch(1, &state.view());
    queue.clear_all();
    assert!(queue.tx_encoded_len.is_empty());
    assert!(queue.tx_gas_cost.is_empty());
}

#[test]
fn queue_reuses_gossip_payload_without_side_cache() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let entrypoint = tx.entrypoint().clone();
    let entrypoint_hash = tx.hash_as_entrypoint();
    let payload = tx.entrypoint_bytes();
    let tx_limits = queue_test_transaction_limits();
    let crypto_cfg = iroha_config::parameters::actual::Crypto::default();
    let tx = AcceptedTransaction::accept_gossip_entrypoint_with_payload(
        entrypoint,
        Arc::clone(&payload),
        entrypoint_hash,
        &ChainId::from("00000000-0000-0000-0000-000000000000"),
        Duration::from_millis(10),
        tx_limits,
        &crypto_cfg,
    )
    .expect("accept gossip entrypoint with cached payload");
    let hash = tx.as_ref().hash();
    assert!(
        Arc::ptr_eq(&tx.entrypoint_bytes(), &payload),
        "accepted gossip transaction should reuse inbound entrypoint bytes"
    );

    queue
        .push_with_gossip_payload(tx, state.view(), Some(Arc::clone(&payload)))
        .expect("push tx with payload");

    let encoded_len = queue
        .tx_encoded_len
        .get(&hash)
        .map(|entry| *entry.value())
        .expect("encoded len stored");
    assert_eq!(encoded_len, payload.len());

    let batch = queue.gossip_batch_with_state(1, &state);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].payload.as_slice(), payload.as_slice());
    assert!(
        Arc::ptr_eq(&batch[0].payload, &payload),
        "gossip should reuse inbound entrypoint bytes"
    );
}

#[test]
fn queue_reuses_gossip_payload_without_side_cache_in_shared_view() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let payload = tx.entrypoint_bytes();
    let state_view = state.view();

    queue
        .push_with_gossip_payload_in_view(tx, &state_view, Some(Arc::clone(&payload)))
        .expect("push tx with payload through shared view");

    let batch = queue.gossip_batch(1, &state_view);
    assert_eq!(batch.len(), 1);
    assert!(Arc::ptr_eq(&batch[0].payload, &payload));
}

#[test]
fn queue_reuses_gossip_payload_without_side_cache_with_state() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let payload = tx.entrypoint_bytes();

    queue
        .push_with_gossip_payload_with_state(tx, &state, Some(Arc::clone(&payload)))
        .expect("push tx with payload through state");

    let batch = queue.gossip_batch_with_state(1, &state);
    assert_eq!(batch.len(), 1);
    assert!(Arc::ptr_eq(&batch[0].payload, &payload));
}

#[test]
fn queue_generated_gossip_payload_uses_framed_entrypoint_wire() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let cached_payload = tx.entrypoint_bytes();
    let expected_payload = ncore::to_bytes(tx.entrypoint()).expect("encode transaction entrypoint");

    queue.push(tx, state.view()).expect("push tx");

    let batch = queue.gossip_batch(1, &state.view());
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].payload.as_slice(), expected_payload.as_slice());
    assert!(
        Arc::ptr_eq(&batch[0].payload, &cached_payload),
        "queue gossip should reuse accepted transaction entrypoint bytes"
    );
}

#[test]
fn sealed_commitment_uses_local_queue_residence_ttl() {
    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_secs(3600));
    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(1),
            expired_cull_interval: Duration::from_secs(1),
            ..config_factory()
        },
        &time_source,
    );
    let state = test_state();
    let chain_id = ChainId::from("sealed-queue-expiry");
    let (authority, keypair) = gen_account_in("wonderland");
    let inner_tx = TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        authority.clone(),
        &time_source,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(
        Level::INFO,
        "sealed queue expiry inner".to_owned(),
    )])
    .sign(keypair.private_key());
    let salt = [0xD4; 32];
    let reveal_deadline_height = 10;
    let commitment_hash =
        compute_sealed_transaction_commitment(&chain_id, &inner_tx, salt, reveal_deadline_height);
    let payload = SealedTransactionCommitmentPayload::new(
        chain_id,
        authority,
        commitment_hash,
        2,
        reveal_deadline_height,
        None,
    );
    let commitment = SignedSealedTransactionCommitment::sign(payload, keypair.private_key());
    let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
        TransactionEntrypoint::SealedCommitment(commitment),
    ));

    assert!(
        !queue.is_expired(&accepted),
        "a commitment has no queue residence before admission"
    );
    queue
        .push(accepted, state.view())
        .expect("sealed commitment admission");
    time_handle.advance(Duration::from_secs(2));
    assert_eq!(
        queue.cull_expired_entries_if_due(),
        1,
        "a commitment that never reaches a block must not become a permanent queue entry"
    );
    assert_eq!(queue.active_len(), 0);
}

#[test]
fn push_in_view_accepts_multiple_transactions_with_shared_snapshot() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let state_view = state.view();
    queue
        .push_in_view(accepted_tx_by_someone(&time_source), &state_view)
        .expect("first push");
    queue
        .push_in_view(accepted_tx_by_someone(&time_source), &state_view)
        .expect("second push");

    assert_eq!(queue.queued_len(), 2);
}

#[test]
fn push_with_lane_with_state_accepts_multiple_transactions() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    queue
        .push_with_lane_with_state(accepted_tx_by_someone(&time_source), &state)
        .expect("first push");
    queue
        .push_with_lane_with_state(accepted_tx_by_someone(&time_source), &state)
        .expect("second push");

    assert_eq!(queue.queued_len(), 2);
}

#[test]
fn push_with_lane_with_state_rejects_committed_transaction() {
    let state = test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let tx_hash = tx.as_ref().hash();
    {
        let mut transactions = state.transactions.block();
        transactions.insert_block_with_single_tx(tx_hash, nonzero!(1_usize));
        transactions
            .commit()
            .expect("transactions block should commit");
    }

    let err = queue
        .push_with_lane_with_state(tx, &state)
        .expect_err("committed transaction must be rejected");
    assert!(matches!(err.err, Error::InBlockchain));
    assert_eq!(err.tx.as_ref().as_ref().hash(), tx_hash);
}

#[test]
fn push_with_lane_with_state_rejects_unresolved_route() {
    struct UnresolvedRouter;

    impl LaneRouter for UnresolvedRouter {
        fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
            RoutingDecision::new(LaneId::new(99), DataSpaceId::new(77))
        }
    }

    let state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Queue::test_with_router(config_factory(), &time_source, Arc::new(UnresolvedRouter));
    let tx = accepted_tx_by_someone(&time_source);

    let err = queue
        .push_with_lane_with_state(tx, &state)
        .expect_err("unresolved route must be rejected");
    assert!(matches!(err.err, Error::UnresolvedRoute { .. }));
    if let Error::UnresolvedRoute { reason } = &err.err {
        assert!(
            reason.contains("lane"),
            "route rejection reason should include lane lookup failure"
        );
    }
}

#[test]
fn push_with_lane_with_state_rejects_confidential_policy_before_enqueue() {
    let (authority_id, authority_keypair) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id.clone()).build(&authority_id);
    let account = Account::new(authority_id.clone()).build(&authority_id);
    let asset_def_id =
        AssetDefinitionId::new(domain_id, "zkqueuepolicy".parse().expect("asset name"));
    let asset_definition = AssetDefinition::numeric(asset_def_id.clone())
        .with_name(asset_def_id.name().to_string())
        .confidential_policy(
            iroha_data_model::asset::definition::AssetConfidentialPolicy::convertible(),
        )
        .build(&authority_id);
    let mut world = World::with([domain], [account], [asset_definition]);
    let mut zk_state = crate::state::ZkAssetState::default();
    zk_state.mode = iroha_data_model::isi::zk::ZkAssetMode::Hybrid;
    zk_state.allow_shield = false;
    zk_state.allow_unshield = true;
    world.zk_assets.insert(asset_def_id.clone(), zk_state);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_with(
        authority_id.clone(),
        &authority_keypair,
        &time_source,
        vec![InstructionBox::from(
            iroha_data_model::isi::zk::Shield::new(
                asset_def_id,
                authority_id,
                10_u128,
                [3; 32],
                iroha_data_model::confidential::ConfidentialEncryptedPayload::default(),
            ),
        )],
        Metadata::default(),
    );

    let err = queue
        .push_with_lane_with_state(tx, &state)
        .expect_err("disabled shield must be rejected before enqueue");

    assert!(matches!(
        err.err,
        Error::ConfidentialPolicyAdmissionRejected { .. }
    ));
    if let Error::ConfidentialPolicyAdmissionRejected { detail, reason } = &err.err {
        assert_eq!(detail, "shield not permitted by policy");
        assert!(matches!(
            reason,
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message))
                if message == "shield not permitted by policy"
        ));
    }
    assert_eq!(queue.queued_len(), 0);
}
