#[test]
fn lane_limits_respect_metadata_overrides() {
    let fallback = LaneSchedulingLimits::new(6_000, 120);
    let mut lane = LaneConfig {
        id: LaneId::new(3),
        alias: "custom".to_string(),
        metadata: BTreeMap::from([
            ("scheduler.teu_capacity".to_string(), "8192".to_string()),
            (
                "scheduler.starvation_bound_slots".to_string(),
                "42".to_string(),
            ),
        ]),
        ..LaneConfig::default()
    };
    let limits = QueueLimits::lane_limits_from_metadata(&lane, fallback);
    assert_eq!(limits.teu_capacity, 8_192);
    assert_eq!(limits.starvation_bound_slots, 42);

    lane.metadata.insert(
        "scheduler.teu_capacity".to_string(),
        "not-a-number".to_string(),
    );
    lane.metadata.insert(
        "scheduler.starvation_bound_slots".to_string(),
        "NaN".to_string(),
    );
    let limits = QueueLimits::lane_limits_from_metadata(&lane, fallback);
    assert_eq!(limits, fallback);
}

#[tokio::test]
async fn overweight_tx_not_starved_by_lane_teu_limit() {
    let state = shared_test_state();
    let time_source = TimeSource::new_system();

    let tx = accepted_tx_by_someone(&time_source);
    let teu = Queue::compute_teu_weight(&tx);
    assert!(
        teu > 1,
        "baseline transaction should carry a non-trivial TEU weight (got {teu})"
    );
    let lane_cap = teu.saturating_sub(1);
    let limits = QueueLimits {
        fallback: LaneSchedulingLimits::new(lane_cap, 0),
        per_lane: BTreeMap::new(),
    };
    let queue = Queue::test(config_factory(), &time_source);
    *queue.nexus_limits.write() = limits;
    let queue = Arc::new(queue);

    queue
        .push(tx, state.view())
        .expect("overweight tx should still be enqueued");

    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut guards);
    assert_eq!(
        guards.len(),
        1,
        "first overweight transaction must not be indefinitely deferred"
    );
}

#[tokio::test]
async fn backpressure_state_tracks_queue_load() {
    let capacity = nonzero!(2_usize);
    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Arc::new(Queue::test(
        Config {
            capacity,
            ..config_factory()
        },
        &time_source,
    ));
    let mut rx = queue.backpressure_handle().subscribe();

    assert!(!rx.borrow().is_saturated());

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("first push succeeds");
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("second push reaches capacity");

    rx.changed().await.expect("backpressure update to saturate");
    assert!(rx.borrow().is_saturated());

    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("transaction available");
    drop(guard);

    rx.changed().await.expect("backpressure update to healthy");
    assert!(!rx.borrow().is_saturated());
}

#[tokio::test]
async fn queue_pressure_snapshot_tracks_oldest_age_across_enqueue_and_dequeue() {
    let state = shared_test_state();
    let (time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("first push succeeds");
    time_handle.advance(Duration::from_millis(10));
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("second push succeeds");

    let initial = queue.pressure_snapshot();
    assert_eq!(initial.tracked_tx_count, 2);
    assert_eq!(initial.queued_tx_count, 2);
    assert_eq!(initial.oldest_queued_tx_age_ms, 10);

    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("transaction available");
    let inflight = queue.pressure_snapshot();
    assert_eq!(inflight.tracked_tx_count, 2);
    assert_eq!(inflight.queued_tx_count, 1);
    assert_eq!(inflight.oldest_queued_tx_age_ms, 0);

    drop(guard);

    let after_drop = queue.pressure_snapshot();
    assert_eq!(after_drop.tracked_tx_count, 1);
    assert_eq!(after_drop.queued_tx_count, 1);
    assert_eq!(after_drop.oldest_queued_tx_age_ms, 0);
}

#[tokio::test]
async fn queue_pressure_snapshot_clears_oldest_age_after_expiry() {
    let state = shared_test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_millis(1),
            expired_cull_interval: Duration::from_millis(1),
            ..config_factory()
        },
        &time_source,
    );

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");
    assert_eq!(queue.pressure_snapshot().oldest_queued_tx_age_ms, 0);

    time_handle.advance(Duration::from_millis(2));
    assert_eq!(queue.cull_expired_entries_if_due(), 1);

    let snapshot = queue.pressure_snapshot();
    assert_eq!(snapshot.tracked_tx_count, 0);
    assert_eq!(snapshot.queued_tx_count, 0);
    assert_eq!(snapshot.oldest_queued_tx_age_ms, 0);
}

#[tokio::test]
async fn backpressure_state_ignores_oldest_queue_age_without_capacity_pressure() {
    let state = shared_test_state();
    let (time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    queue.set_pressure_age_budget_for_tests(Duration::from_millis(5));

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");
    time_handle.advance(Duration::from_millis(6));

    let snapshot = queue.pressure_snapshot();
    assert!(!snapshot.saturated_by_count);
    assert!(snapshot.saturated_by_age);
    assert!(!queue.current_backpressure().is_saturated());
}

#[tokio::test]
async fn backdate_queued_transactions_for_tests_updates_age_pressure() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::from_millis(10));
    queue.set_pressure_age_budget_for_tests(Duration::from_millis(5));
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");

    let snapshot = queue.backdate_queued_transactions_for_tests(Duration::from_millis(6));

    assert_eq!(snapshot.oldest_queued_tx_age_ms, 6);
    assert!(snapshot.saturated_by_age);
    assert!(!queue.current_backpressure().is_saturated());
}

#[tokio::test]
async fn backpressure_state_excludes_inflight_transactions_from_age_and_depth() {
    let state = shared_test_state();
    let (time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    queue.set_pressure_age_budget_for_tests(Duration::from_millis(5));

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");

    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut guards);
    assert_eq!(guards.len(), 1, "queue should return an in-flight guard");

    time_handle.advance(Duration::from_millis(6));
    let snapshot = queue.pressure_snapshot();
    assert_eq!(snapshot.tracked_tx_count, 1);
    assert_eq!(snapshot.queued_tx_count, 0);
    assert_eq!(snapshot.oldest_queued_tx_age_ms, 0);
    assert!(!snapshot.saturated_by_age);
    assert_eq!(queue.current_backpressure().queued(), 0);

    drop(guards);
    assert_eq!(queue.current_backpressure().queued(), 0);
}

#[tokio::test]
async fn queue_pressure_counters_track_committed_removal_before_hash_drain() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let first = accepted_tx_by_someone(&time_source);
    let first_hash = first.as_ref().hash();
    queue
        .push(first, state.view())
        .expect("first push succeeds");
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("second push succeeds");

    assert_eq!(queue.active_len(), 2);
    assert_eq!(queue.queued_len(), 2);
    queue.assert_pressure_counters_consistent_for_tests();

    assert_eq!(queue.remove_committed_hashes([first_hash], None), 1);

    let snapshot = queue.pressure_snapshot();
    assert_eq!(snapshot.tracked_tx_count, 1);
    assert_eq!(snapshot.queued_tx_count, 1);
    assert_eq!(queue.active_len(), queue.txs.len());
    assert_eq!(queue.queued_len(), queue.queued_tx_enqueued_at_ms.len());
    queue.assert_pressure_counters_consistent_for_tests();
}

#[tokio::test]
async fn queue_pressure_counters_restore_age_after_enqueue_compaction_retry() {
    let capacity = nonzero!(1_usize);
    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Arc::new(Queue::test(
        Config {
            capacity,
            ..config_factory()
        },
        &time_source,
    ));
    let first = accepted_tx_by_someone(&time_source);
    let first_hash = first.as_ref().hash();
    queue
        .push(first, state.view())
        .expect("first push succeeds");
    assert_eq!(queue.remove_committed_hashes([first_hash], None), 1);
    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
    queue.assert_pressure_counters_consistent_for_tests();

    let second = accepted_tx_by_someone(&time_source);
    let second_hash = second.as_ref().hash();
    queue
        .push(second, state.view())
        .expect("second push compacts stale hash and succeeds");

    assert_eq!(queue.active_len(), 1);
    assert_eq!(queue.queued_len(), 1);
    assert!(queue.queued_tx_enqueued_at_ms.contains_key(&second_hash));
    assert_eq!(queue.pressure_snapshot().queued_tx_count, 1);
    queue.assert_pressure_counters_consistent_for_tests();
}

#[tokio::test]
async fn queue_pressure_counters_stay_consistent_under_sustained_backlog() {
    let state = shared_test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Arc::new(Queue::test(
        Config {
            capacity: nonzero!(64_usize),
            ..config_factory()
        },
        &time_source,
    ));
    let target_backlog = 8usize;

    for _ in 0..target_backlog {
        queue
            .push(accepted_tx_by_someone(&time_source), state.view())
            .expect("prefill push succeeds");
        time_handle.advance(Duration::from_millis(1));
    }
    queue.assert_pressure_counters_consistent_for_tests();
    assert_eq!(queue.pressure_snapshot().queued_tx_count, target_backlog);

    for _ in 0..32 {
        queue
            .push(accepted_tx_by_someone(&time_source), state.view())
            .expect("sustained push succeeds");
        queue.assert_pressure_counters_consistent_for_tests();

        let mut guards = Vec::new();
        queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut guards);
        assert_eq!(guards.len(), 1, "one transaction should leave the queue");

        let inflight = queue.pressure_snapshot();
        assert_eq!(inflight.tracked_tx_count, target_backlog + 1);
        assert_eq!(inflight.queued_tx_count, target_backlog);
        queue.assert_pressure_counters_consistent_for_tests();

        drop(guards);
        let after_drop = queue.pressure_snapshot();
        assert_eq!(after_drop.tracked_tx_count, target_backlog);
        assert_eq!(after_drop.queued_tx_count, target_backlog);
        queue.assert_pressure_counters_consistent_for_tests();

        time_handle.advance(Duration::from_millis(1));
    }
}

#[tokio::test]
async fn resync_rebuilds_hash_queue_when_empty() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let mut admitted_hashes = Vec::new();
    for _ in 0..3 {
        let tx = accepted_tx_by_someone(&time_source);
        admitted_hashes.push(tx.as_ref().hash());
        queue.push(tx, state.view()).expect("push succeeds");
    }

    while queue.tx_hashes.pop().is_some() {}
    assert_eq!(queue.queued_len(), 0, "hash queue should be empty");
    assert_eq!(queue.txs.len(), 3, "tx map retains queued entries");

    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state.view(), nonzero!(2_usize), &mut guards);
    assert_eq!(guards.len(), 2, "resync should repopulate hashes");
    assert_eq!(
        guards
            .iter()
            .map(|guard| guard.as_ref().hash())
            .collect::<Vec<_>>(),
        admitted_hashes[..2],
        "empty-index recovery must preserve admitted FIFO order"
    );
    drop(guards);

    assert_eq!(
        queue.queued_len(),
        1,
        "remaining queue size should be tracked"
    );
    queue.assert_pressure_counters_consistent_for_tests();
}

#[test]
fn resync_fails_closed_without_a_complete_unique_durable_fifo_index() {
    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    for corrupt in ["missing", "duplicate"] {
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let first = accepted_tx_by_someone(&time_source);
        let first_hash = first.as_ref().hash();
        queue.push(first, state.view()).expect("push first");
        let second = accepted_tx_by_someone(&time_source);
        let second_hash = second.as_ref().hash();
        queue.push(second, state.view()).expect("push second");

        match corrupt {
            "missing" => {
                queue.fifo_order_by_hash.remove(&second_hash);
            }
            "duplicate" => {
                let first_order = *queue
                    .fifo_order_by_hash
                    .get(&first_hash)
                    .expect("first FIFO order");
                queue.fifo_order_by_hash.insert(second_hash, first_order);
            }
            _ => unreachable!(),
        }
        while queue.tx_hashes.pop().is_some() {}

        let mut guards = Vec::new();
        queue.get_transactions_for_block(&state.view(), nonzero!(2_usize), &mut guards);

        assert!(guards.is_empty(), "{corrupt} FIFO index admitted work");
        assert_eq!(queue.active_len(), 2, "{corrupt} FIFO index lost ownership");
        assert!(queue.txs.contains_key(&first_hash));
        assert!(queue.txs.contains_key(&second_hash));
        assert!(
            queue.accepted_work_validation_faulted(),
            "{corrupt} FIFO index did not latch a fail-closed fault"
        );
        assert!(
            queue.tx_hashes.is_empty(),
            "{corrupt} FIFO index caused a partial rebuild"
        );
    }
}

#[tokio::test]
async fn get_transactions_for_block_with_state_rebuilds_hash_queue_when_empty() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    for _ in 0..3 {
        queue
            .push(accepted_tx_by_someone(&time_source), state.view())
            .expect("push succeeds");
    }

    while queue.tx_hashes.pop().is_some() {}
    assert_eq!(queue.queued_len(), 0, "hash queue should be empty");
    assert_eq!(queue.txs.len(), 3, "tx map retains queued entries");

    let mut guards = Vec::new();
    queue.get_transactions_for_block_with_state(state.as_ref(), nonzero!(2_usize), &mut guards);
    assert_eq!(guards.len(), 2, "resync should repopulate hashes");
    drop(guards);

    assert_eq!(
        queue.queued_len(),
        1,
        "remaining queue size should be tracked"
    );
    queue.assert_pressure_counters_consistent_for_tests();
}

#[tokio::test]
async fn resync_skips_when_guards_inflight() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");

    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut guards);
    assert_eq!(guards.len(), 1, "expected one in-flight guard");
    assert_eq!(
        queue.queued_len(),
        0,
        "hash queue should be empty while guard is held"
    );

    let mut extra = Vec::new();
    queue.get_transactions_for_block(&state.view(), nonzero!(1_usize), &mut extra);
    assert!(
        extra.is_empty(),
        "resync should be skipped while guard is in flight"
    );

    drop(guards);
}

#[tokio::test]
async fn get_available_txs() {
    let max_txs_in_block = nonzero!(2_usize);
    let state = shared_test_state();

    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(100),
            ..config_factory()
        },
        &time_source,
    );
    let queue = Arc::new(queue);
    for _ in 0..5 {
        queue
            .push(accepted_tx_by_someone(&time_source), state.view())
            .expect("Failed to push tx into queue");
        time_handle.advance(Duration::from_millis(10));
    }

    let available = queue.collect_transactions_for_block(&state.view(), max_txs_in_block);
    assert_eq!(available.len(), max_txs_in_block.get());
}

#[tokio::test]
async fn transaction_guard_clone_accepted_returns_owned_transaction() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let tx = accepted_tx_by_someone(&time_source);
    let expected_hash = tx.as_ref().hash();
    queue
        .push(tx, state.view())
        .expect("Failed to push tx into queue");

    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("Expected guard from queue");
    assert!(expired.is_empty());

    let guard_hash = guard.as_ref().hash();
    assert_eq!(guard_hash, expected_hash);

    let cloned = guard.clone_accepted();
    assert_eq!(cloned.as_ref().hash(), guard_hash);

    drop(guard);

    assert_eq!(queue.queued_len(), 0);
    assert_eq!(cloned.as_ref().hash(), guard_hash);
}

#[tokio::test]
async fn push_tx_already_in_blockchain() {
    let state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    insert_committed_transaction_for_queue_test(&state, tx.as_ref().hash());
    let queue = Queue::test(config_factory(), &time_source);
    assert!(matches!(
        queue.push(tx, state.view()),
        Err(Failure {
            err: Error::InBlockchain,
            ..
        })
    ));
    assert_eq!(queue.txs.len(), 0);
}

#[tokio::test]
async fn push_requeued_with_routing_plan_accepts_pending_transaction() {
    let state = test_state();
    install_active_single_lane_nexus(&state);
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    let routing = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);

    queue
        .push_requeued_with_routing_plan(tx, RoutingPlan::single(routing), &state)
        .expect("requeue push succeeds");

    assert_eq!(queue.txs.len(), 1);
    assert_eq!(
        queue
            .routing_decisions
            .get(&hash)
            .map(|entry| *entry.value()),
        Some(routing)
    );
    assert!(
        queue.tx_gossip.pop().is_none(),
        "the batch owner must enqueue consensus-requeue gossip exactly once"
    );
    queue.requeue_gossip_hashes([hash]);
    assert_eq!(queue.tx_gossip.pop(), Some(hash));

    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("queued tx should be available");
    assert!(expired.is_empty());
    assert_eq!(guard.as_ref().hash(), hash);
    assert_eq!(guard.routing(), routing);
    drop(guard);
}

#[test]
fn push_requeued_with_routing_plan_rejects_native_amx_participant_drift() {
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let fixture = native_amx_participant_drift_fixture(&time_source, true);
    assert_eq!(
        fixture.stale_plan.coordinator_route(),
        fixture.current_plan.coordinator_route()
    );
    assert_ne!(fixture.stale_plan.digest(), fixture.current_plan.digest());

    let queue = Queue::test(config_factory(), &time_source);
    let hash = fixture.tx.hash();
    let err = queue
        .push_requeued_with_routing_plan(fixture.tx.clone(), fixture.stale_plan, &fixture.state)
        .expect_err("requeue must reject stale Native AMX participant legs");

    assert_native_amx_drift_rejection(
        &err,
        &queue,
        &fixture.tx,
        &fixture.state,
        &fixture.current_plan,
        hash,
        "unexpected requeue rejection",
        "rejected requeue must not publish gossip notifications",
        true,
    );
}

#[tokio::test]
async fn push_requeued_with_routing_plan_rejects_committed_transaction() {
    let state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    insert_committed_transaction_for_queue_test(&state, tx.as_ref().hash());
    let queue = Queue::test(config_factory(), &time_source);
    let routing = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);

    assert!(matches!(
        queue.push_requeued_with_routing_plan(tx, RoutingPlan::single(routing), &state),
        Err(Failure {
            err: Error::InBlockchain,
            ..
        })
    ));
    assert_eq!(queue.txs.len(), 0);
}

#[tokio::test]
async fn push_expired_tx_already_in_blockchain() {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");

    let (alice_id, alice_keypair) = gen_account_in("wonderland");

    let state = test_state();
    let (max_clock_drift, tx_limits) = {
        let state_view = state.world.view();
        let params = state_view.parameters();
        (params.sumeragi().max_clock_drift(), params.transaction())
    };
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let ok_instruction = Log::new(iroha_logger::Level::INFO, "pass".into());
    let mut tx = TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        alice_id,
        &time_source,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([ok_instruction]);
    tx.set_ttl(Duration::from_millis(100));
    let tx = tx.sign(alice_keypair.private_key());
    let tx = {
        let crypto_cfg = state.crypto();
        AcceptedTransaction::accept_with_time_source(
            tx,
            &chain_id,
            max_clock_drift,
            tx_limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("Failed to accept Transaction.")
    };

    insert_committed_transaction_for_queue_test(&state, tx.as_ref().hash());
    let queue = Queue::test(config_factory(), &time_source);
    time_handle.advance(Duration::from_secs(100));
    assert!(matches!(
        queue.push(tx, state.view()),
        Err(Failure {
            err: Error::InBlockchain,
            ..
        })
    ));
    assert_eq!(queue.txs.len(), 0);
}

#[tokio::test]
async fn get_tx_drop_if_in_blockchain() {
    let max_txs_in_block = nonzero!(2_usize);
    let state = test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let tx_hash = tx.as_ref().hash();
    let queue = Queue::test(config_factory(), &time_source);
    let queue = Arc::new(queue);
    queue.push(tx, state.view()).unwrap();
    insert_committed_transaction_for_queue_test(&state, tx_hash);
    assert_eq!(
        queue
            .collect_transactions_for_block(&state.view(), max_txs_in_block)
            .len(),
        0
    );
    assert_eq!(queue.txs.len(), 0);
}

#[tokio::test]
async fn get_available_txs_with_timeout() {
    let max_txs_in_block = nonzero!(6_usize);
    let state = shared_test_state();

    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_millis(200),
            ..config_factory()
        },
        &time_source,
    );
    let queue = Arc::new(queue);
    for _ in 0..(max_txs_in_block.get() - 1) {
        queue
            .push(accepted_tx_by_someone(&time_source), state.view())
            .expect("Failed to push tx into queue");
        time_handle.advance(Duration::from_millis(100));
    }

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("Failed to push tx into queue");
    time_handle.advance(Duration::from_millis(101));
    assert_eq!(
        queue
            .collect_transactions_for_block(&state.view(), max_txs_in_block)
            .len(),
        1
    );

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("Failed to push tx into queue");
    time_handle.advance(Duration::from_millis(210));
    assert_eq!(
        queue
            .collect_transactions_for_block(&state.view(), max_txs_in_block)
            .len(),
        0
    );
}

#[tokio::test]
async fn custom_expired_transaction_is_rejected() {
    const TTL_MS: u64 = 200;

    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");

    let max_txs_in_block = nonzero!(2_usize);
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let state = shared_test_state();
    let (max_clock_drift, tx_limits) = {
        let state_view = state.world.view();
        let params = state_view.parameters();
        (params.sumeragi().max_clock_drift(), params.transaction())
    };

    let (time_handle, time_source, mut queue) = queue_fixture(Duration::default());
    let (event_sender, mut event_receiver) = tokio::sync::broadcast::channel(1);
    queue.events_sender = event_sender;
    // Use a simple instruction to avoid exercising heavy decode paths
    // unrelated to queue TTL behavior.
    let instructions = [Log::new(iroha_logger::Level::INFO, "ttl".into())];
    let mut tx = TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        alice_id,
        &time_source,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions);
    tx.set_ttl(Duration::from_millis(TTL_MS));
    let tx = tx.sign(alice_keypair.private_key());
    let tx_hash = tx.hash();
    let tx = {
        let crypto_cfg = state.crypto();
        AcceptedTransaction::accept_with_time_source(
            tx,
            &chain_id,
            max_clock_drift,
            tx_limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("Failed to accept Transaction.")
    };
    queue
        .push(tx, state.view())
        .expect("Failed to push tx into queue");
    // Avoid indefinite hang if events are not delivered
    let queued_tx_event = tokio::time::timeout(Duration::from_secs(2), event_receiver.recv())
        .await
        .expect("timed out waiting for queued event")
        .unwrap();

    assert_eq!(
        queued_tx_event,
        TransactionEvent {
            hash: tx_hash,
            block_height: None,
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
            status: TransactionStatus::Queued,
        }
        .into()
    );

    let mut txs = Vec::new();
    time_handle.advance(Duration::from_millis(TTL_MS + 1));
    let queue = Arc::new(queue);
    queue.get_transactions_for_block(&state.view(), max_txs_in_block, &mut txs);
    let expired_tx_event = tokio::time::timeout(Duration::from_secs(2), event_receiver.recv())
        .await
        .expect("timed out waiting for expired event")
        .unwrap();
    assert!(txs.is_empty());

    assert_eq!(
        expired_tx_event,
        TransactionEvent {
            hash: tx_hash,
            block_height: None,
            lane_id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
            status: TransactionStatus::Expired,
        }
        .into()
    )
}

#[test]
fn expired_cull_sweeps_reduce_active_len() {
    let state = shared_test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(1),
            expired_cull_interval: Duration::from_secs(1),
            ..config_factory()
        },
        &time_source,
    );

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");
    assert_eq!(queue.active_len(), 1, "tx tracked before expiration");
    queue.assert_pressure_counters_consistent_for_tests();

    time_handle.advance(Duration::from_secs(2));
    let culled = queue.cull_expired_entries_if_due();
    assert_eq!(culled, 1, "expired transaction should be culled");
    assert_eq!(
        queue.active_len(),
        0,
        "expired tx removed from active count"
    );
    queue.assert_pressure_counters_consistent_for_tests();
}

#[test]
fn zero_expired_cull_interval_runs_on_every_call() {
    let state = shared_test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(1),
            expired_cull_interval: Duration::ZERO,
            ..config_factory()
        },
        &time_source,
    );

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");
    time_handle.advance(Duration::from_secs(2));

    assert_eq!(
        queue.cull_expired_entries_if_due(),
        1,
        "a zero interval must mean unthrottled reclamation"
    );
    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
    queue.assert_pressure_counters_consistent_for_tests();
}

#[test]
fn v2_pending_snapshot_runs_bounded_expiry_sweep() {
    let state = test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());
    let queue = Arc::new(Queue::test(
        Config {
            transaction_time_to_live: Duration::from_secs(1),
            expired_cull_interval: Duration::from_secs(1),
            ..config_factory()
        },
        &time_source,
    ));
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push transaction");
    time_handle.advance(Duration::from_secs(2));

    let (pending, _lease) = queue
        .bounded_pending_snapshot(&state.view(), nonzero!(1_usize))
        .expect("selection remains healthy");
    assert!(pending.is_empty());
    assert_eq!(queue.active_len(), 0);
    assert_eq!(queue.queued_len(), 0);
}

#[test]
fn block_selection_culls_expired_inflight_entry_while_fifo_has_live_work() {
    let state = shared_test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let queue = Arc::new(Queue::test(
        Config {
            transaction_time_to_live: Duration::from_millis(5),
            expired_cull_interval: Duration::from_millis(1),
            ..config_factory()
        },
        &time_source,
    ));
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("old transaction push succeeds");
    let mut expired_on_pop = Vec::new();
    let old_guard = queue
        .pop_from_queue(&state.view(), &mut expired_on_pop)
        .expect("old transaction is in flight before expiry");
    assert!(expired_on_pop.is_empty());

    time_handle.advance(Duration::from_millis(6));
    let live_tx = accepted_tx_by_someone(&time_source);
    let live_hash = live_tx.as_ref().hash();
    queue
        .push(live_tx, state.view())
        .expect("live transaction push succeeds");
    assert_eq!(queue.active_len(), 2);

    let mut selected = Vec::new();
    queue.get_transactions_for_block_with_state(state.as_ref(), nonzero!(1_usize), &mut selected);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].as_ref().hash(), live_hash);
    assert_eq!(
        queue.active_len(),
        1,
        "the cadence sweep must cull the expired in-flight reservation even while the FIFO returns live work"
    );
    queue.assert_pressure_counters_consistent_for_tests();

    drop(old_guard);
    assert_eq!(
        queue.active_len(),
        1,
        "dropping an already-culled guard must be idempotent"
    );
    drop(selected);
    assert_eq!(queue.active_len(), 0);
    queue.assert_pressure_counters_consistent_for_tests();
}

#[test]
fn expired_cull_compacts_hash_queue() {
    let state = shared_test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let mut cfg = config_factory();
    cfg.capacity = nonzero!(2_usize);
    cfg.capacity_per_user = nonzero!(2_usize);
    cfg.transaction_time_to_live = Duration::from_secs(1);
    cfg.expired_cull_interval = Duration::from_secs(1);

    let queue = Queue::test(cfg, &time_source);
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");
    assert_eq!(queue.queued_len(), 2, "hash queue tracks queued txs");
    queue.assert_pressure_counters_consistent_for_tests();

    time_handle.advance(Duration::from_secs(2));
    let culled = queue.cull_expired_entries_if_due();
    assert_eq!(culled, 2, "expired transactions should be culled");
    assert_eq!(queue.queued_len(), 0, "hash queue compacted after cull");
    queue.assert_pressure_counters_consistent_for_tests();

    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push after compaction succeeds");
    assert_eq!(queue.queued_len(), 1, "hash queue accepts new txs");
    queue.assert_pressure_counters_consistent_for_tests();
}

#[test]
fn expired_cull_respects_batch_limit() {
    let state = shared_test_state();
    let (time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let mut cfg = config_factory();
    cfg.transaction_time_to_live = Duration::from_millis(1);
    cfg.expired_cull_interval = Duration::from_millis(1);
    cfg.expired_cull_batch = nonzero!(1_usize);

    let queue = Queue::test(cfg, &time_source);
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");

    time_handle.advance(Duration::from_millis(2));
    let culled = queue.cull_expired_entries_if_due();
    assert_eq!(culled, 1, "batch-limited sweep culls one tx");
    assert_eq!(queue.active_len(), 1, "one tx remains after first sweep");
    queue.assert_pressure_counters_consistent_for_tests();

    time_handle.advance(Duration::from_millis(2));
    let culled = queue.cull_expired_entries_if_due();
    assert_eq!(culled, 1, "second sweep culls remaining tx");
    assert_eq!(queue.active_len(), 0, "all expired txs removed");
    queue.assert_pressure_counters_consistent_for_tests();
}

#[test]
fn remove_committed_hashes_clears_expiry_tracking() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    queue.push(tx, state.view()).expect("push succeeds");
    assert!(
        queue.expiry_ring_members.contains_key(&hash),
        "expiry tracking is set on push"
    );

    let removed = queue.remove_committed_hashes([hash], None);
    assert_eq!(removed, 1, "committed hash should be removed");
    assert_eq!(queue.active_len(), 0, "queue no longer tracks tx");
    queue.assert_pressure_counters_consistent_for_tests();
    assert!(
        !queue.expiry_ring_members.contains_key(&hash),
        "expiry tracking cleared on commit removal"
    );
    assert!(
        queue.removed_hashes.contains_key(&hash),
        "removed hash marker set for committed tx"
    );
}

#[test]
fn remove_committed_hashes_tolerates_missing_per_user_counter() {
    let state = shared_test_state();
    let (_time_handle, time_source, queue) = queue_fixture(Duration::default());
    let tx = accepted_tx_by_someone(&time_source);
    let hash = tx.as_ref().hash();
    let authority = tx.as_ref().authority().clone();
    queue.push(tx, state.view()).expect("push succeeds");
    assert_eq!(queue.queued_tx_count_for_user(&authority), 1);

    queue.txs_per_user.clear();
    let removed = queue.remove_committed_hashes([hash], None);

    assert_eq!(removed, 1, "committed hash should still be removed");
    assert_eq!(queue.active_len(), 0, "queue no longer tracks tx");
    assert_eq!(queue.queued_tx_count_for_user(&authority), 0);
    queue.assert_pressure_counters_consistent_for_tests();
}

#[test]
fn queued_len_excludes_inflight_transactions() {
    let state = shared_test_state();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let mut cfg = config_factory();
    cfg.capacity = nonzero!(2_usize);
    cfg.capacity_per_user = nonzero!(2_usize);
    cfg.transaction_time_to_live = Duration::from_secs(100);

    let queue = Arc::new(Queue::test(cfg, &time_source));
    queue
        .push(accepted_tx_by_someone(&time_source), state.view())
        .expect("push succeeds");
    assert_eq!(queue.queued_len(), 1, "queued count before pop");
    queue.assert_pressure_counters_consistent_for_tests();

    let mut expired = Vec::new();
    let guard = queue
        .pop_from_queue(&state.view(), &mut expired)
        .expect("pop should return a transaction guard");
    assert!(expired.is_empty());
    assert_eq!(queue.queued_len(), 0, "hash queue empty after pop");
    assert_eq!(queue.active_len(), 1, "active count includes in-flight");
    assert_eq!(queue.queued_len(), 0, "queued count excludes in-flight");
    queue.assert_pressure_counters_consistent_for_tests();
    drop(guard);
    assert_eq!(
        queue.active_len(),
        0,
        "active count clears after guard drop"
    );
    queue.assert_pressure_counters_consistent_for_tests();
}
